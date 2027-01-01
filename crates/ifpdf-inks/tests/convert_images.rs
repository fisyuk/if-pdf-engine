//! Replacing a spot ink with process: images and Indexed. The relation without overprint — output =
//! input on a device without the ink (`unavailable`), class ±1 (quantization of the table and
//! samples); under overprint — the channels not identically zero = the reference, the others — a
//! page without the image.
//!
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Ticket};
use ifpdf_model::Object;
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";
type Plates = Vec<Vec<(String, Vec<u8>)>>;
/// Other objects of the document: number and body.
type Objects = Vec<(u32, Vec<u8>)>;

fn convert(inks: &[&str]) -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: inks.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }),
    }
}

fn close(got: &Plates, want: &Plates, tol: u8) {
    assert_eq!(got.len(), want.len());
    for (a, b) in got.iter().zip(want) {
        assert_eq!(
            a.iter().map(|p| &p.0).collect::<Vec<_>>(),
            b.iter().map(|p| &p.0).collect::<Vec<_>>()
        );
        for ((name, x), (_, y)) in a.iter().zip(b) {
            let worst = x
                .iter()
                .zip(y)
                .map(|(p, q)| p.abs_diff(*q))
                .max()
                .unwrap_or(0);
            assert!(worst <= tol, "{name}: difference {worst}");
        }
    }
}

fn ink_names(bytes: &[u8]) -> Vec<String> {
    ifpdf_info::inks_with(&open(bytes), &ifpdf_info::Limits::default(), None)
        .unwrap()
        .inks
        .into_iter()
        .map(|ink| ink.name)
        .collect()
}

/// A page with the image `/Im` (object 30) and other objects; `op` — under overprint.
fn page_doc(op: bool, image: &[u8], extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    doc_with(op, "/Im Do", image, extra)
}

fn doc_with(op: bool, draw: &str, image: &[u8], extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let gs = if op { "/OP gs " } else { "" };
    let page = Page::new(
        format!("{BACK}{gs}q 80 0 0 40 10 30 cm {draw} Q").as_bytes(),
        &format!("<</XObject <</Im 30 0 R>> {GS}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(30, image);
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

/// The image a second time, beside the first, under another intent: a definition over an alternate
/// other than DeviceCMYK then stays in it.
const TWICE: &str = "/Im Do Q q /Perceptual ri 80 0 0 20 10 75 cm /Im Do";

fn image(cs: &str, extra: &str, data: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Image /Height 1 /ColorSpace {cs} {extra}"),
        data,
    )
}

/// Dump for comparison with gs: `S143_DUMP=<directory>` — pairs
/// `c_<kind><number>_<in|out>.pdf`.
fn dump(kind: &str, input: &[u8], output: &[u8]) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    for (side, bytes) in [("in", input), ("out", output)] {
        let path = std::path::Path::new(&dir).join(format!("c_{kind}{n}_{side}.pdf"));
        std::fs::write(path, bytes).expect("entry");
    }
}

/// Output = the reference `unavailable` (±1), X is not in `inks`; return the output.
fn like_unavailable(input: &[u8], unavailable: &[&str]) -> Vec<u8> {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump("img", input, &edited.bytes);
    close(
        &plates(&edited.bytes),
        &plates_device(input, unavailable),
        1,
    );
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    edited.bytes
}

/// V5: Separation 8 and 1 bit, `/Decode [1 0]`, `/SMask`, `/SMask` with `/Matte` (Indexed,
/// `/Matte′` — an index; through one reference and through two), Indexed over X, alternate Lab — ±1; the stream data — byte for byte.
#[test]
fn b5_separation_images() {
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[255, 128, 64, 255],
    );
    let matte = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0.25]",
        &[255, 128, 64, 255],
    );
    let lab = "[/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089] /Range [-90 90 -90 90]>>] \
               <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 100 -30] /N 1>>]";
    let cases: Vec<(String, Objects)> = vec![
        ("/Width 4 /BitsPerComponent 8".into(), vec![]),
        ("/Width 4 /BitsPerComponent 8 /Decode [1 0]".into(), vec![]),
        ("/Width 8 /BitsPerComponent 1 /Decode [1 0]".into(), vec![]),
        (
            "/Width 4 /BitsPerComponent 8 /SMask 31 0 R".into(),
            vec![(31, smask)],
        ),
        (
            "/Width 4 /BitsPerComponent 8 /Decode [0.2 1] /SMask 31 0 R".into(),
            vec![(31, matte)],
        ),
    ];
    for (extra, objects) in cases.iter().filter(|(e, _)| !e.contains("Decode [0.2 1]")) {
        let input = page_doc(false, &image(X, extra, &[0, 85, 170, 255]), objects);
        let output = like_unavailable(&input, &["X"]);
        // Stream data byte for byte (R13): the raw bytes of the object end with the same samples.
        let tail = |bytes: &[u8]| {
            raws(bytes)
                .get(&30)
                .is_some_and(|raw| raw.windows(4).any(|w| w == [0, 0x55, 0xaa, 0xff]))
        };
        assert!(tail(&input) && tail(&output), "{extra}");
    }
    // `/SMask` with `/Matte` — refusal (gs(output) with `/Matte′` an index is not equal to gs(twin
    // in DeviceCMYK)).
    //
    let (extra, objects) = &cases[4];
    assert!(extra.contains("Decode [0.2 1]"));
    let mut twice = objects.clone();
    twice.push((32, b"31 0 R".to_vec()));
    for (extra, objects) in [
        (extra, objects),
        (&extra.replace("31 0 R", "32 0 R"), &twice),
    ] {
        let input = page_doc(false, &image(X, extra, &[0, 85, 170, 255]), objects);
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported",
            "{extra}"
        );
    }
    let indexed = format!("[/Indexed {X} 2 <00 80 FF>]");
    like_unavailable(
        &page_doc(
            false,
            &image(&indexed, "/Width 4 /BitsPerComponent 8", &[0, 1, 2, 1]),
            &[],
        ),
        &["X"],
    );
    let output = like_unavailable(
        &doc_with(
            false,
            TWICE,
            &image(lab, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]),
            &[],
        ),
        &["X"],
    );
    let text = String::from_utf8_lossy(&output).to_string();
    assert!(text.contains("/Range [-128 127 -128 127]"), "Lab base");
}

/// V5: DeviceN 8 bit — the samples are converted and written anew (DeviceN `[/X /Y]` as a whole);
/// 16 bit and JPX — `inks.convert_unsupported`.
#[test]
fn b5_devicen_and_refusals() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch dup 0.8 mul exch 0.2 mul 3 -1 roll dup 0.3 mul exch 0.9 mul 3 -1 roll }",
    );
    let input = page_doc(
        false,
        &image(
            devicen,
            "/Width 4 /BitsPerComponent 8",
            &[0, 255, 85, 170, 170, 85, 255, 0],
        ),
        &[(40, function.clone())],
    );
    like_unavailable(&input, &["X", "Y"]);
    for extra in [
        "/Width 4 /BitsPerComponent 16",
        "/Width 4 /BitsPerComponent 8 /Filter /JPXDecode",
    ] {
        let input = page_doc(false, &image(X, extra, &[0; 8]), &[]);
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported",
            "{extra}"
        );
    }
}

/// The colour key `/Mask` of a Separation (→ Indexed) and of an Indexed over X — the data is as
/// before, the key is valid (§8.9.6.4): conversion, output = the reference ±1, `/Mask` as
/// before; for DeviceN — `inks.convert_unsupported`.
#[test]
fn color_key_mask_kept_unless_devicen() {
    let data = [0u8, 255, 85, 170];
    for (space, mask) in [
        (X.to_string(), "[80 90]"),
        (X.to_string(), "[0 0]"),
        (format!("[/Indexed {X} 3 <00 55 AA FF>]"), "[1 1]"),
    ] {
        let bpc = if space.starts_with("[/Indexed") { 2 } else { 8 };
        let bytes: Vec<u8> = if bpc == 2 {
            vec![0b0001_1011]
        } else {
            data.to_vec()
        };
        let input = page_doc(
            false,
            &image(
                &space,
                &format!("/Width 4 /BitsPerComponent {bpc} /Mask {mask}"),
                &bytes,
            ),
            &[],
        );
        let output = like_unavailable(&input, &["X"]);
        let mask_of = |bytes: &[u8]| match open(bytes).get(ifpdf_model::ObjId::new(30, 0)) {
            Ok(Some(parsed)) => match &parsed.body {
                ifpdf_model::Body::Stream(s) => s.dict.get(b"Mask").cloned(),
                _ => None,
            },
            _ => None,
        };
        assert!(mask_of(&output).is_some(), "{space} {mask}");
        assert_eq!(mask_of(&output), mask_of(&input), "{space} {mask}");
    }
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]",
            "/Width 2 /BitsPerComponent 8 /Mask [0 0 0 0]",
            &[0, 0, 200, 50],
        ),
        &[(40, function)],
    );
    assert_eq!(
        refused(&input, &convert(&["X", "Y"])),
        "inks.convert_unsupported"
    );
}

/// The sample cache of a DeviceN image — a u64 key up to 8 components and bytes for 9; repeats and
/// new samples mixed — output = the reference `unavailable` (±1) by both paths. A repeat in a row —
/// runs, a zero sample after a nonzero one, a return to the earlier one.
///
///
#[test]
fn devicen_image_cache_paths() {
    let four = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 4 1 roll 0.5 mul }",
    );
    let pixels: Vec<u8> = [
        [0, 10, 20, 30],
        [255, 0, 128, 64],
        [0, 10, 20, 30],
        [7, 7, 7, 7],
    ]
    .concat();
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y /Z /W] /DeviceCMYK 40 0 R]",
            "/Width 4 /BitsPerComponent 8",
            &pixels,
        ),
        &[(40, four)],
    );
    like_unavailable(&input, &["X", "Y", "Z", "W"]);
    let nine = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 8 -1 roll pop 7 -1 roll pop 6 -1 roll pop 5 -1 roll pop 4 -1 roll pop }",
    );
    let pixels: Vec<u8> = [
        [1, 2, 3, 4, 5, 200, 0, 90, 30],
        [9, 9, 9, 9, 9, 0, 255, 0, 255],
        [1, 2, 3, 4, 5, 200, 0, 90, 30],
        [1, 2, 3, 4, 6, 200, 0, 90, 30],
    ]
    .concat();
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y /Z /A /B /C /D /E /F] /DeviceCMYK 40 0 R]",
            "/Width 4 /BitsPerComponent 8",
            &pixels,
        ),
        &[(40, nine)],
    );
    like_unavailable(&input, &["X", "Y", "Z", "A", "B", "C", "D", "E", "F"]);
    let two = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    let pixels: Vec<u8> = [
        [200, 50],
        [200, 50],
        [0, 0],
        [0, 0],
        [9, 9],
        [0, 0],
        [200, 50],
        [200, 51],
    ]
    .concat();
    let input = page_doc(
        false,
        &image(
            "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]",
            "/Width 8 /BitsPerComponent 8",
            &pixels,
        ),
        &[(40, two)],
    );
    like_unavailable(&input, &["X", "Y"]);
}

/// Samples are set by the author of the file — 100,000 different samples of eight components for
/// which the former fixed cache hash (`x = k·0x9E3779B97F4A7C15`, `h = x ^ (x >> 29)`) gives one
/// bucket and one tag (the low 32 and high 7 bits of `h` are equal): with it — quadratic time; with
/// the `RandomState` hash — the edit is within the time limit.
#[test]
fn bomb_image_cache_collisions() {
    const C: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut inverse = C;
    for _ in 0..6 {
        inverse = inverse.wrapping_mul(2u64.wrapping_sub(C.wrapping_mul(inverse)));
    }
    let count = 100_000u64;
    let mut data = Vec::with_capacity(count as usize * 8);
    for j in 0..count {
        let h = (0x55u64 << 57) | (j << 32) | 0x1234_5678;
        let mut x = h;
        for _ in 0..3 {
            x = h ^ (x >> 29);
        }
        data.extend_from_slice(&x.wrapping_mul(inverse).to_be_bytes());
    }
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1000 /Height 100 /BitsPerComponent 8 /ColorSpace [/DeviceN [/A /B /C /D /E /F /G /H] /DeviceCMYK 40 0 R]",
        &data,
    );
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop pop }",
    );
    let input = page_doc(false, &image, &[(40, function)]);
    let edited = within(60, move || {
        edit(&input, &convert(&["*"])).map(|e| e.bytes.len())
    });
    assert!(edited.is_ok(), "{:?}", edited.err());
}

/// An access to the sample cache is from the `function_ops` budget. The function is expensive
/// (8·10⁵ operators in a non-executed branch): the largest number u of different samples at which
/// the edit passes — by search; u different ones and as many repeats of one sample as two
/// evaluations cost (no new evaluations) — `pdf.limit`.
#[test]
fn bomb_image_cache_budget() {
    let mut program = String::from("{ 0 1 eq {");
    for _ in 0..400_000 {
        program.push_str(" 1 pop");
    }
    program.push_str(" } if pop pop 0 0 0 0 }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let run = |unique: u32, repeats: u32| -> Result<(), String> {
        let mut data = Vec::new();
        for k in 0..unique {
            data.extend_from_slice(&[(k >> 8) as u8, k as u8]);
        }
        data.resize(data.len() + 2 * repeats as usize, 0);
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {} /Height 1 /BitsPerComponent 8 /ColorSpace [/DeviceN [/X /Y] /DeviceCMYK 40 0 R]",
                unique + repeats
            ),
            &data,
        );
        let input = page_doc(false, &image, &[(40, function.clone())]);
        edit(&input, &convert(&["X"]))
            .map(|_| ())
            .map_err(|error| error.code.to_string())
    };
    let (mut pass, mut fail) = (1u32, 65_536u32);
    assert!(run(pass, 0).is_ok());
    assert_eq!(run(fail, 0), Err("pdf.limit".to_string()));
    while fail - pass > 1 {
        let mid = (pass + fail) / 2;
        if run(mid, 0).is_ok() {
            pass = mid;
        } else {
            fail = mid;
        }
    }
    // An access is 4 units: two evaluations are half their cost in accesses.
    let cost = ((1u64 << 34) / u64::from(pass)) as u32;
    assert_eq!(run(pass, 2 * cost / 4), Err("pdf.limit".to_string()));
}

/// Under overprint (answer (B)): the `nonzero` channels = the reference `unavailable` (±1), the
/// others — as a page without the image (the Magenta background is not knocked out).
fn overprint(input: &[u8], without: &[u8], nonzero: &[&str]) -> Vec<u8> {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump("op", input, &edited.bytes);
    let got = plates(&edited.bytes);
    let want = plates_device(input, &["X", "Y"]);
    let bare = plates(without);
    for ((page, reference), clean) in got.iter().zip(&want).zip(&bare) {
        for (((name, a), (_, b)), (_, c)) in page.iter().zip(reference).zip(clean) {
            if nonzero.contains(&name.as_str()) {
                let worst = a
                    .iter()
                    .zip(b)
                    .map(|(p, q)| p.abs_diff(*q))
                    .max()
                    .unwrap_or(0);
                assert!(worst <= 1, "{name}: difference from the reference {worst}");
            } else {
                assert_eq!(a, c, "{name}: not like a page without an image");
            }
        }
    }
    edited.bytes
}

/// R13 under overprint: Separation and Indexed over X — the base DeviceN `[/Cyan /Yellow /Black]`;
/// a DeviceN image — the samples into a DeviceN of the nonzero ones.
#[test]
fn b5_overprint_devicen_of_nonzero() {
    let without = doc_with(
        true,
        "",
        &image(X, "/Width 4 /BitsPerComponent 8", &[0; 4]),
        &[],
    );
    let input = page_doc(
        true,
        &image(X, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]),
        &[],
    );
    let output = overprint(&input, &without, &["Cyan", "Yellow", "Black"]);
    assert!(String::from_utf8_lossy(&output).contains("/DeviceN [/Cyan /Yellow /Black]"));
    let indexed = format!("[/Indexed {X} 2 <00 80 FF>]");
    let input = page_doc(
        true,
        &image(&indexed, "/Width 4 /BitsPerComponent 8", &[0, 1, 2, 1]),
        &[],
    );
    overprint(&input, &without, &["Cyan", "Yellow", "Black"]);
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop 0 exch 0 exch 0.5 mul 0 }",
    );
    let input = page_doc(
        true,
        &image(
            devicen,
            "/Width 4 /BitsPerComponent 8",
            &[0, 255, 85, 170, 170, 85, 255, 0],
        ),
        &[(40, function)],
    );
    overprint(&input, &without, &["Yellow"]);
}

/// R13: all channels zero under overprint — `Do` is removed (`inks.convert_paints_nothing`);
/// without overprint — DeviceCMYK (knocks out); a form painted both ways — `inks.convert_context`.
#[test]
fn b5_paints_nothing() {
    let zero = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 0] /N 1>>]";
    let im = image(zero, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]);
    let without = doc_with(true, "", &im, &[]);
    let input = page_doc(true, &im, &[]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates(&without));
    assert!(codes(&edited.applied).contains(&"inks.convert_paints_nothing"));
    like_unavailable(&page_doc(false, &im, &[]), &["X"]);
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources <</XObject <</Im 30 0 R>>>>",
        b"/Im Do",
    );
    let page = Page::new(
        format!("{BACK}q 80 0 0 40 10 30 cm /F Do Q /OP gs q 80 0 0 40 10 30 cm /F Do Q")
            .as_bytes(),
        &format!("<</XObject <</F 31 0 R>> {GS}>>"),
    );
    let input = Doc::new(vec![page]).obj(30, &im).obj(31, &form).bytes();
    assert_eq!(refused(&input, &convert(&["X"])), "inks.convert_context");
}

/// An inline image under overprint that needs a DeviceN of process inks (one nonzero channel or
/// several) — `inks.convert_unsupported`.
#[test]
fn b6_inline_overprint() {
    let yellow = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0.7 0] /N 1>>]";
    let body = |cs: &str| {
        Page::new(
            format!("{BACK}/OP gs q 80 0 0 40 10 30 cm BI /W 4 /H 1 /CS /S /BPC 8 /F /AHx ID 0055AAFF> EI Q").as_bytes(),
            &format!("<</ColorSpace <</S {cs}>> {GS}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]")
    };
    // One process ink (Yellow) and several — a DeviceN is needed, and a special space is not
    // written in `BI` (§8.9.7) — refusal.
    for cs in [yellow, X] {
        let input = Doc::new(vec![body(cs)]).bytes();
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported"
        );
    }
}

/// Bomb (R15): DeviceN 20,000 × 20,000 — `pdf.limit` before unpacking and allocation.
#[test]
fn bomb_devicen_image_limited() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop 0 0 0 0 }",
    );
    let input = doc_with(
        false,
        "/Im Do",
        &stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 20000 /Height 20000 /ColorSpace {devicen} /BitsPerComponent 8"
            ),
            &[0; 16],
        ),
        &[(40, function)],
    );
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The plan and the edit run on the calling
    // thread.
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, code) = cpu_time::spent(|| refused(&input, &convert(&["X"])));
        last = Some(code);
        spent
    });
    let code = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(code, "pdf.limit");
    assert!(elapsed.as_secs() < 30);
}

/// Bomb (R15): the new image data beyond the `file_bytes` of the document — `pdf.limit`.
#[test]
fn bomb_new_image_bytes_limited() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop 0 0 0 0 }",
    );
    let input = page_doc(
        false,
        &image(devicen, "/Width 4096 /BitsPerComponent 8", &vec![7u8; 8192]),
        &[(40, function)],
    );
    let limits = ifpdf_model::Limits {
        file_bytes: input.len() + 1024,
        ..ifpdf_model::Limits::default()
    };
    let doc = ifpdf_model::Document::open(ifpdf_model::Bytes::from(input), &limits).unwrap();
    // New data 4,096 × 4 = 16,384 bytes > `file_bytes` (input + 1,024).
    let code = match ifpdf_inks::plan(&doc, &convert(&["X"])) {
        Err(error) => error.code.to_string(),
        Ok(_) => "принят".to_string(),
    };
    assert_eq!(code, "pdf.limit");
}

/// Bomb: DeviceN samples are counted from the `function_ops` budget — 65,536 different pairs
/// with a function of 8·10⁵ operators in a non-executed branch — `pdf.limit`.
#[test]
fn bomb_image_function_work_limited() {
    let mut program = String::from("{ 0 1 eq {");
    for _ in 0..400_000 {
        program.push_str(" 1 pop");
    }
    program.push_str(" } if pop pop 0 0 0 0 }");
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let mut data = Vec::with_capacity(131_072);
    for a in 0..=255u8 {
        for b in 0..=255u8 {
            data.extend_from_slice(&[a, b]);
        }
    }
    let input = page_doc(
        false,
        &stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 256 /Height 256 /ColorSpace {devicen} /BitsPerComponent 8"
            ),
            &data,
        ),
        &[(
            40,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                program.as_bytes(),
            ),
        )],
    );
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The plan and the edit run on the calling
    // thread.
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, code) = cpu_time::spent(|| refused(&input, &convert(&["X"])));
        last = Some(code);
        spent
    });
    let code = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(code, "pdf.limit");
    assert!(elapsed.as_secs() < 60, "{elapsed:?}");
}

/// JPEG 8 × 8 of three components: `ycc` — `None` YCbCr (Adobe 1), `Some(false)` — without a
/// transform (Adobe 0).
fn jpeg3(ycc: Option<bool>) -> Vec<u8> {
    let pixels: Vec<u8> = (0..64u32)
        .flat_map(|i| [(i * 4) as u8, (255 - i * 3) as u8, ((i * 37) % 256) as u8])
        .collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 90,
            subsampling: ifpdf_jpeg::Subsampling::S444,
            ycc,
            ppi: None,
        },
    )
    .unwrap()
}

fn dct_image(devicen: &str, jpeg: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace {devicen} \
             /BitsPerComponent 8 /Filter /DCTDecode"
        ),
        jpeg,
    )
}

/// DeviceN `[/X /Y /Z]` with DCT: unpacking by `ifpdf-image` (YCbCr and without a transform), the
/// samples converted and written anew — output = the reference `unavailable` ±1, Flate and
/// DeviceCMYK in the output; under overprint — a DeviceN of the nonzero ones; never painted —
/// nothing to unpack with, `inks.convert_unsupported`.
#[test]
fn b5_devicen_dct() {
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.6 mul 3 1 roll 0.5 mul 3 1 roll 0.8 mul 3 1 roll 0.1 }",
    );
    for ycc in [Some(false), None] {
        let im = dct_image(devicen, &jpeg3(ycc));
        let input = page_doc(false, &im, &[(40, function.clone())]);
        let output = like_unavailable(&input, &["X", "Y", "Z"]);
        let Object::Dict(dict) = object(&output, 30) else {
            panic!("not a stream");
        };
        assert_eq!(
            dict.get(b"Filter"),
            Some(&Object::Name(ifpdf_model::Name::new("FlateDecode")))
        );
        assert_eq!(
            dict.get(b"ColorSpace"),
            Some(&Object::Name(ifpdf_model::Name::new("DeviceCMYK")))
        );
        let unused = doc_with(false, "", &im, &[(40, function.clone())]);
        assert_eq!(
            refused(&unused, &convert(&["X"])),
            "inks.convert_unsupported"
        );
    }
    let yellow = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.5 mul 3 1 roll pop pop 0 0 3 -1 roll 0 }",
    );
    let im = dct_image(devicen, &jpeg3(Some(false)));
    let input = page_doc(true, &im, &[(40, yellow.clone())]);
    let without = doc_with(true, "", &im, &[(40, yellow)]);
    overprint(&input, &without, &["Yellow"]);
}

/// DeviceN samples over an ICCBased alternate keep the scale of its `/Range`, and `/Decode` says
/// so, for a plain and for a DCT image: output = the reference ±1 over sRGB, which reads an image
/// without the key as [0 1], and over a profile that does not open with a CalRGB `/Alternate`,
/// which reads it by `/Range`. `/Range` [0 1]: no `/Decode`.
#[test]
fn devicen_samples_over_an_iccbased_range() {
    const SRGB: &[u8] = include_bytes!("../../ifpdf-icc/tests/fixtures/icc/sRGB.icc");
    let calrgb = "/Alternate [/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2]>>]";
    let half = "/Range [0 0.5 0 .5 0 0.5]";
    let devicen = "[/DeviceN [/X /Y /Z] [/ICCBased 41 0 R] 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ 3 1 roll }",
    );
    // Tints under, on and over the bound of `/Range`.
    let pixels = [51u8, 102, 26, 0, 128, 255, 200, 30, 90, 10, 20, 120];
    let plain = image(devicen, "/Width 4 /BitsPerComponent 8", &pixels);
    let dct = dct_image(devicen, &jpeg3(Some(false)));
    for (keys, profile, decode) in [
        (half.to_string(), SRGB, true),
        (format!("{half} {calrgb}"), b"not a profile", true),
        ("/Range [0 1 0 1.0 0 1]".to_string(), SRGB, false),
    ] {
        for im in [&plain, &dct] {
            let input = doc_with(
                false,
                TWICE,
                im,
                &[
                    (40, function.clone()),
                    (41, stream(&format!("/N 3 {keys}"), profile)),
                ],
            );
            let output = like_unavailable(&input, &["X", "Y", "Z"]);
            let Object::Dict(dict) = object(&output, 30) else {
                panic!("not a stream");
            };
            assert_eq!(dict.get(b"Decode").is_some(), decode, "{keys}");
            assert!(find(&output, b"ICCBased", &[]).hits > 0, "{keys}");
        }
    }
}

/// A DCT image whose output (8 rows) is shorter than its `/Height` (10) is drawn by the render as
/// gs draws it (E1 in `ifpdf_image::Notes::drawn`); for the conversion it stays damaged,
/// `inks.malformed`. Catches a missing `undrawn()`: the short image converted with its missing
/// rows made up.
#[test]
fn s196_short_dct_is_malformed() {
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.6 mul 3 1 roll 0.5 mul 3 1 roll 0.8 mul 3 1 roll 0.1 }",
    );
    let short = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 8 /Height 10 /ColorSpace {devicen} \
             /BitsPerComponent 8 /Filter /DCTDecode"
        ),
        &jpeg3(Some(false)),
    );
    let input = page_doc(false, &short, &[(40, function)]);
    assert_eq!(refused(&input, &convert(&["X"])), "inks.malformed");
}

/// Bomb (R15): a DeviceN with DCT, dictionary 8 × 8, JPEG header — 12,000 × 12,000 — `pdf.limit`
/// before decompression (`ifpdf-image`: the output by the header against `Limits::decoded`).
#[test]
fn bomb_devicen_dct_header() {
    let mut jpeg = jpeg3(Some(false));
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xFF, 0xC0])
        .expect("SOF0");
    // FF C0, length (2), precision (1), height (2), width (2).
    jpeg[sof + 5..sof + 9].copy_from_slice(&[0x2E, 0xE0, 0x2E, 0xE0]);
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop 0 0 0 0 }",
    );
    let input = page_doc(false, &dct_image(devicen, &jpeg), &[(40, function)]);
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The plan and the edit run on the calling
    // thread.
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, code) = cpu_time::spent(|| refused(&input, &convert(&["X"])));
        last = Some(code);
        spent
    });
    let code = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(code, "pdf.limit");
    assert!(elapsed.as_secs() < 30);
}

/// A9 (part 2): one replacement twice in one process — identical bytes (DCT and Separation, under
/// overprint and without; two CLI processes — `convert_corpus.py --twice`).
#[test]
fn a9_convert_twice_same_bytes() {
    let devicen = "[/DeviceN [/X /Y /Z] /DeviceCMYK 40 0 R]";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.5 mul 3 1 roll pop pop 0 0 3 -1 roll 0 }",
    );
    for op in [false, true] {
        for im in [
            dct_image(devicen, &jpeg3(None)),
            image(X, "/Width 4 /BitsPerComponent 8", &[0, 85, 170, 255]),
        ] {
            let input = page_doc(op, &im, &[(40, function.clone())]);
            let first = edit(&input, &convert(&["X"])).unwrap().bytes;
            let second = edit(&input, &convert(&["X"])).unwrap().bytes;
            assert_eq!(first, second);
        }
    }
}

/// The Indexed table of a converted image (256 × 4 bytes at 8 bits) — new data (R15): 60 images X
/// 1 × 1 at `file_bytes` 40,000 — 61,440 bytes of tables beyond the limit, `pdf.limit` on the
/// plan; at the default limit — a plan.
#[test]
fn indexed_tables_over_file_bytes() {
    let mut names = String::new();
    let mut doc = Doc::one(b"/I0 Do", "<</XObject 5 0 R>>");
    for i in 0..60u32 {
        names.push_str(&format!("/I{i} {} 0 R ", 100 + i));
        doc = doc.obj(
            100 + i,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {X} \
                     /BitsPerComponent 8"
                ),
                &[i as u8],
            ),
        );
    }
    let bytes = doc.obj(5, format!("<<{names}>>").as_bytes()).bytes();
    assert!(bytes.len() < 40_000, "{}", bytes.len());
    let small = ifpdf_model::Limits {
        file_bytes: 40_000,
        ..ifpdf_model::Limits::default()
    };
    let doc = ifpdf_model::Document::open(ifpdf_model::Bytes::from(bytes.clone()), &small).unwrap();
    let planned = ifpdf_inks::plan(&doc, &convert(&["X"]));
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
    assert!(ifpdf_inks::plan(&open(&bytes), &convert(&["X"])).is_ok());
}

/// A shared indirect Indexed over X (object 901, base — Separation 900) at `n` resource
/// dictionaries and Separation 900 at `n` images. All dictionaries have `/I` — one reference to the
/// new object, all images have `/ColorSpace` — one reference; the output is no larger than the
/// input plus one value record and the rewrite of holders (by a copy into each holder — about 2 KB
/// per dictionary and per image); the source 900 and 901 — byte for byte; plates = the input
/// without X.
///
#[test]
fn shared_space_one_object() {
    let n = 200u32;
    let table: String = (0..=255u8).map(|v| format!("{v:02x}")).collect();
    let pages: Vec<Page> = (0..n)
        .map(|k| {
            Page::new(
                b"/I cs 200 sc 0 0 50 50 re f q 50 0 0 50 50 50 cm /Im Do Q",
                &format!(
                    "<</ColorSpace <</I 901 0 R>> /XObject <</Im {} 0 R>>>>",
                    1000 + k
                ),
            )
            .extra(" /MediaBox [0 0 100 100]")
        })
        .collect();
    let mut doc = Doc::new(pages)
        .obj(
            900,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0 1 0 0] /N 1>>]",
        )
        .obj(901, format!("[/Indexed 900 0 R 255 <{table}>]").as_bytes());
    for k in 0..n {
        doc = doc.obj(
            1000 + k,
            &stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace 900 0 R",
                &[0, 255],
            ),
        );
    }
    let input = doc.bytes();
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let out = &edited.bytes;
    eprintln!(
        "V-Zh2, {n} holders: input {}, output {}",
        input.len(),
        out.len()
    );
    let dict = |object: Object| match object {
        Object::Dict(dict) => dict,
        other => panic!("not a dictionary: {other:?}"),
    };
    let mut spaces = Vec::new();
    let mut images = Vec::new();
    for k in 0..n {
        let resources = dict(
            dict(object(out, 3 + 2 * k))
                .get(b"Resources")
                .cloned()
                .unwrap(),
        );
        spaces.push(
            dict(resources.get(b"ColorSpace").cloned().unwrap())
                .get(b"I")
                .cloned(),
        );
        images.push(dict(object(out, 1000 + k)).get(b"ColorSpace").cloned());
    }
    for (what, list) in [("словари", &spaces), ("изображения", &images)] {
        assert!(
            matches!(list[0], Some(Object::Ref(_))) && list.iter().all(|one| *one == list[0]),
            "{what}: {:?} … {:?}",
            list[0],
            list.last()
        );
    }
    // One value record (a table 256 × 4 — about 2 KB) and the rewrite of holders (a reference to
    // the new object; a dictionary record — up to 16 bytes longer); a copy per holder — 2 KB.
    assert!(
        out.len() <= input.len() + 4096 + 16 * 2 * n as usize,
        "input {}, output {}",
        input.len(),
        out.len()
    );
    let (before, after) = (raws(&input), raws(out));
    assert_eq!((&before[&900], &before[&901]), (&after[&900], &after[&901]));
    assert_eq!(plates(out), plates_device(&input, &["X"]));
}

/// A number by reference is the number. The file with the reference and the file with the value
/// convert to equal plates: `/Decode` of an image, `/N` of the profile of the alternate under an
/// image and under a fill. The fill is over the output profile, which is CMYK by its reference
/// too.
#[test]
fn numbers_by_reference() {
    const SRGB: &[u8] = include_bytes!("../../ifpdf-icc/tests/fixtures/icc/sRGB.icc");
    let icc = "[/Separation /X [/ICCBased 41 0 R] <</FunctionType 2 /Domain [0 1] /C0 [0 0 0] \
               /C1 [.4 .8 .2] /N 1>>]";
    let plain = "/Width 4 /BitsPerComponent 8";
    let decode = format!("{plain} /Decode [~1~ ~0~]");
    for (cs, extra, keys) in [(X, decode.as_str(), "/N 3"), (icc, plain, "/N ~3~")] {
        let (direct, referring, numbers) = by_reference(&format!("{extra}|{keys}"));
        let output = |body: &str| {
            let (extra, keys) = body.split_once('|').expect("two parts");
            let mut objects = numbers.clone();
            objects.push((41, stream(keys, SRGB)));
            let image = image(cs, extra, &[0, 51, 128, 255]);
            let input = page_doc(false, &image, &objects);
            let edited = edit(&input, &convert(&["X"])).expect("conversion");
            plates(&edited.bytes)
        };
        assert_eq!(output(&referring), output(&direct), "{extra} {keys}");
    }
    let output = |keys: &str| {
        let space = icc.replace("[0 0 0]", "[0 0 0 0]").replace(".2]", ".2 .1]");
        let page = Page::new(
            b"/CS0 cs .6 scn 0 0 100 50 re f",
            &format!("<</ColorSpace <</CS0 {space}>>>>"),
        );
        let input = Doc::new(vec![page])
            .obj(41, &stream(keys, ifpdf_color::builtin_cmyk_profile()))
            .obj(60, b"4")
            .bytes();
        let edited = edit(&input, &convert(&["X"])).expect("conversion");
        assert_eq!(codes(&edited.applied), [""; 0], "{keys}");
        plates(&edited.bytes)
    };
    assert_eq!(output("/N 60 0 R"), output("/N 4"));
}

/// Bomb: 600 numbers of a `/Decode`, each through an object of its own, lead in turn to six arrays
/// that together exceed the document's cache. Each array is parsed once for them, so the plan
/// costs about that of the same numbers where the six are referred to once each. The image is not
/// painted.
#[test]
fn bomb_decode_references_out_of_the_cache() {
    let long = format!("[{}]", "0 ".repeat(20_000)).into_bytes();
    let document = |references: u32| {
        let decode: String = (0..600)
            .map(|k| match k < references {
                true => format!("{} 0 R ", 100 + k),
                false => "0 ".into(),
            })
            .collect();
        let mut objects: Objects = (0..6).map(|k| (60 + k, long.clone())).collect();
        objects.extend((0..600).map(|k| (100 + k, format!("{} 0 R", 60 + k % 6).into_bytes())));
        let extra = format!("/Width 4 /BitsPerComponent 8 /Decode [0 1 {decode}]");
        let input = doc_with(false, "", &image(X, &extra, &[0, 51, 128, 255]), &objects);
        let limits = ifpdf_model::Limits {
            cache_items: 50_000,
            ..ifpdf_model::Limits::default()
        };
        ifpdf_model::Document::open(ifpdf_model::Bytes::from(input), &limits).unwrap()
    };
    let documents = [document(6), document(600)];
    cpu_time::assert_ratio_below([6, 600], 5.0, |k| {
        cpu_time::spent(|| ifpdf_inks::plan(&documents[k], &convert(&["X"])).expect("a plan")).0
    });
}

/// An image with the abbreviated keys converts to the object of its twin with the full names, the
/// abbreviations gone. A full name stands over the abbreviation beside it, as in the render; `/DP`
/// goes with `/DecodeParms`, where the data is written anew.
#[test]
fn abbreviated_keys() {
    let devicen = "[/DeviceN [/X /Y] /DeviceCMYK 40 0 R]";
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.8 mul exch 0.2 mul 0.1 0 }",
    );
    let size = "/Width 4 /Height 1";
    let table = "00112233445566778899AABBCCDDEEFF";
    for (short, full) in [
        (
            format!("/ColorSpace {devicen} {size} /BPC 4 /D [1 0 0 .5] /DP <</Predictor 1>>"),
            format!(
                "/ColorSpace {devicen} {size} /BitsPerComponent 4 /Decode [1 0 0 .5] \
                 /DecodeParms <</Predictor 1>>"
            ),
        ),
        (
            format!("/ColorSpace {devicen} {size} /BitsPerComponent 4 /BPC 8"),
            format!("/ColorSpace {devicen} {size} /BitsPerComponent 4"),
        ),
        (
            format!("/CS {X} /W 4 /H 1 /BPC 4 /D [1 0]"),
            format!("/ColorSpace {X} {size} /BitsPerComponent 4 /Decode [1 0]"),
        ),
        (
            format!("/CS [/Indexed {X} 15 <{table}>] {size} /BPC 4 /D [15 0]"),
            format!(
                "/ColorSpace [/Indexed {X} 15 <{table}>] {size} /BitsPerComponent 4 /Decode [15 0]"
            ),
        ),
    ] {
        let converted = |keys: &str| {
            let image = stream(
                &format!("/Type /XObject /Subtype /Image {keys}"),
                &[0x05, 0xAF, 0x3C, 0x81],
            );
            let input = page_doc(false, &image, &[(40, tint.clone())]);
            let edited = edit(&input, &convert(&["X", "Y"])).expect("conversion");
            let image = open(&edited.bytes).get(ifpdf_model::ObjId::new(30, 0));
            let image = image.expect("object").expect("the image");
            let ifpdf_model::Body::Stream(image) = &image.body else {
                panic!("not a stream");
            };
            let keys: std::collections::BTreeMap<_, _> = image
                .dict
                .iter()
                .map(|(key, value)| (key.as_bytes().to_vec(), value.clone()))
                .collect();
            (keys, image.data.to_vec())
        };
        assert_eq!(converted(&short), converted(&full), "{short}");
    }
}

/// A DeviceN image with two and a half rows of data of its four. The render leaves what has no
/// whole row undrawn; the converted image has no more rows, so the backdrop stays there too.
#[test]
fn short_devicen_data_keeps_the_undrawn_rows() {
    let program = b"{ 0 exch 0 }";
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        program,
    );
    let data = [255, 0, 128, 64, 0, 255, 90, 200, 255, 255];
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 4 /BitsPerComponent 8 \
         /ColorSpace [/DeviceN [/X /Y] /DeviceCMYK 31 0 R]",
        &data,
    );
    let input = page_doc(false, &image, &[(31, function)]);
    let output = like_unavailable(&input, &["X", "Y"]);
    let magenta = |bytes: &[u8]| {
        let all = plates(bytes).concat();
        let plate = all.into_iter().find(|(name, _)| name == "Magenta");
        plate.expect("Magenta").1
    };
    let marks = magenta(&output);
    // Rows of the page from the top: the image is 40 high from 30 above the bottom.
    let (first, last) = (marks[35 * 100 + 20], marks[65 * 100 + 20]);
    assert_eq!((first, last), (0, 255), "a drawn row, an undrawn one");
}
