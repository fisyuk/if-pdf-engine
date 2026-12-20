//! Brief S1-49, part 2: `/DefaultGray`, `/DefaultCMYK` in the interpreter (ISO 32000-2 §8.6.5.6).
//! 'The replacement once' is a unit test (`Options::unavailable` of part 2 of S1-43 is not yet in
//! `main`; the render test with it is the first part of S1-49 after it).

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{ColorSpace, DefaultKey, Flow, Options, Paint, PaintKind, Sink};

/// A page: the resources `/ColorSpace << cs >>` and the content; the `extra` objects start from 10.
fn page(cs: &str, content: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.insert(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    objects.insert(
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /ColorSpace << \
             {cs} >> >> /Contents 4 0 R >>"
        )
        .into_bytes(),
    );
    objects.insert(4, common::stream(b"", content.as_bytes()));
    objects.insert(
        5,
        common::stream(
            b"/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{}",
        ),
    );
    for (n, body) in extra {
        objects.insert(*n, body.clone());
    }
    common::build(&objects, b"")
}

const DN4: &str = "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 5 0 R]";

/// The fill spaces of the drawn paths.
#[derive(Default)]
struct Fills(Vec<Arc<ColorSpace>>);

impl Sink for Fills {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { .. } = &paint.kind {
            self.0.push(paint.state.fill.space.clone());
        }
        Flow::Continue
    }
}

fn fills(bytes: &[u8]) -> (ifpdf_content::Outcome, Vec<Arc<ColorSpace>>) {
    let doc = common::open(bytes);
    let interpreter = ifpdf_content::Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page").expect("page");
    let mut sink = Fills::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    (outcome, sink.0)
}

#[test]
fn substitution_happens_once() {
    // `0 0 0 1 k` with `/DefaultCMYK` as a DeviceN with a DeviceCMYK alternate: the fill is that
    // DeviceN, and its alternate is DeviceCMYK: a space in the role of `/DefaultCMYK` is not
    // replaced a second time (Zh6 of the repeated review; the coordinator's decision 7): with the
    // alternate selected, DeviceCMYK is drawn, there is no loop.
    let (_, spaces) = fills(&page(
        &format!("/DefaultCMYK {DN4}"),
        "0 0 0 1 k 0 0 10 10 re f",
        &[],
    ));
    let [space] = spaces.as_slice() else {
        panic!("one fill: {spaces:?}");
    };
    match &**space {
        ColorSpace::DeviceN {
            names, alternate, ..
        } => {
            assert_eq!(names.len(), 4);
            assert!(
                matches!(**alternate, ColorSpace::DeviceCMYK),
                "{alternate:?}"
            );
        }
        other => panic!("not DeviceN: {other:?}"),
    }
    // `/DefaultGray` as a Separation: `0.5 g` is a tint, the DeviceCMYK alternate is untouched.
    let (_, spaces) = fills(&page(
        "/DefaultGray [/Separation /SpotA /DeviceCMYK 5 0 R]",
        "0.5 g 0 0 10 10 re f",
        &[],
    ));
    assert!(
        matches!(&*spaces[0], ColorSpace::Separation { alternate, .. }
            if matches!(**alternate, ColorSpace::DeviceCMYK)),
        "{spaces:?}"
    );
}

#[test]
fn explicit_device_n_default_alternate_as_written() {
    // The same DeviceN explicitly (`/X cs`) on a page with it also in `/DefaultCMYK`: gs does not
    // execute `cs` and complains (step 0, `k_dn4`); by the standard the alternate is used as
    // written (ISO 32000-2 §8.6.5.6, §8.6.6.4; the coordinator's ruling on the S1-263 P5 step 4
    // stop, item 2): a `pdf.by_standard` note, no repair.
    let (outcome, _) = fills(&page(
        &format!("/DefaultCMYK {DN4} /X {DN4}"),
        "/X cs 0.2 0.4 0.6 0.1 scn 0 0 10 10 re f",
        &[],
    ));
    let default = |text: &str| text.starts_with("default_space (/DefaultCMYK");
    assert!(
        outcome.warnings.iter().any(|w| w.code == "pdf.by_standard"
            && default(&w.text)
            && w.text.contains("§8.6.6.4")),
        "{:?}",
        outcome.warnings
    );
    assert!(
        !outcome.repairs.iter().any(|w| default(&w.text)),
        "{:?}",
        outcome.repairs
    );
}

#[test]
fn applied_profiles_listed() {
    // `Outcome::default_applied`: ICCBased and CalGray, once per space; Separation, DeviceN,
    // Device* not.
    let icc = (
        10,
        common::stream(
            b"/N 4",
            include_bytes!("../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
        ),
    );
    let (outcome, _) = fills(&page(
        "/DefaultCMYK [/ICCBased 10 0 R] /DefaultGray [/CalGray << /WhitePoint [0.9505 1 \
         1.089] >>]",
        "0 0 0 1 k 0 0 10 10 re f 0.2 0 0 0 k 0 0 10 10 re f 0.5 g 0 0 10 10 re f",
        &[icc],
    ));
    let keys: Vec<DefaultKey> = outcome.default_applied.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, [DefaultKey::Cmyk, DefaultKey::Gray]);
    for cs in [
        format!("/DefaultCMYK {DN4}"),
        "/DefaultGray [/Separation /SpotA /DeviceCMYK 5 0 R]".into(),
        "/DefaultCMYK /DeviceCMYK /DefaultGray /DeviceGray".into(),
    ] {
        let (outcome, _) = fills(&page(&cs, "0 0 0 1 k 0 0 10 10 re f 0 g 0 0 1 1 re f", &[]));
        assert!(outcome.default_applied.is_empty(), "{cs}");
    }
}

#[test]
fn broken_default_noted_and_drawn_as_without() {
    // A `/Default*` that is not a default space (Lab as `/DefaultGray`) or not a colour space at
    // all (`[/Separation /SpotA]` as `/DefaultCMYK`) is broken input that only informs (brief
    // S1-252, D2, D5): the Device space stays, one `pdf.content` note naming §8.6.5.6 per context
    // and key, no `pdf.gs_repair`. Catches the refusal kept, the note missing or repeated, the
    // default applied.
    for (cs, content) in [
        (
            "/DefaultGray [/Lab << /WhitePoint [0.9505 1 1.089] >>]",
            "0.5 g 0 0 10 10 re f 0.2 g 0 0 5 5 re f",
        ),
        (
            "/DefaultCMYK [/Separation /SpotA]",
            "0 0 0 1 k 0 0 10 10 re f 0 0 1 0 k 0 0 5 5 re f",
        ),
    ] {
        let (outcome, spaces) = fills(&page(cs, content, &[]));
        let (_, without) = fills(&page("", content, &[]));
        let notes: Vec<&str> = outcome
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.content" && w.text.starts_with("default_space (/Default"))
            .map(|w| w.text.as_str())
            .collect();
        assert!(
            matches!(notes.as_slice(), [text] if text.contains("8.6.5.6")),
            "{cs}: {notes:?}"
        );
        assert!(
            !outcome
                .repairs
                .iter()
                .any(|w| w.text.starts_with("default_space")),
            "{cs}: {:?}",
            outcome.repairs
        );
        assert_eq!(format!("{spaces:?}"), format!("{without:?}"), "{cs}");
    }
}
