//! `/DefaultGray`, `/DefaultCMYK` in the interpreter (ISO 32000-2 §8.6.5.6). 'The replacement
//! once' is a unit test.
//!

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
    // replaced a second time: with the alternate selected, DeviceCMYK is drawn, there is no loop.
    //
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
    // written (ISO 32000-2 §8.6.5.6, §8.6.6.4): a `pdf.by_standard` note, no repair.
    //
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
    // all (`[/Separation /SpotA]` as `/DefaultCMYK`) is broken input that only informs: the
    // Device space stays, one `pdf.content` note naming §8.6.5.6 per context and key, no
    // `pdf.gs_repair`. Catches the refusal kept, the note missing or repeated, the default
    // applied.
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

/// A page with the `/ColorSpace` entries `cs` that paints under a luminosity mask of `content`; the
/// mask form has the `/Resources` entry `own` or none. Object 10 is a CMYK profile.
fn mask_page(cs: &str, own: Option<&str>, content: &str) -> Vec<u8> {
    let own = own.map_or(String::new(), |own| format!("/Resources << {own} >>"));
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.insert(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    objects.insert(
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << \
             /ColorSpace << /KK [/Separation /Black /DeviceCMYK 5 0 R] {cs} >> /ExtGState << /M \
             << /SMask << /S /Luminosity /G 6 0 R >> >> >> /Pattern << /P 7 0 R >> >> >>"
        )
        .into_bytes(),
    );
    let objs = [
        (
            4,
            common::stream(b"", b"/M gs /KK cs 1 scn 0 0 100 100 re f"),
        ),
        (
            5,
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 0 0 1] >>".to_vec(),
        ),
        (
            6,
            common::stream(
                format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /CS /DeviceGray >> {own}"
                )
                .as_bytes(),
                content.as_bytes(),
            ),
        ),
        (
            7,
            common::stream(
                b"/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
                  /XStep 10 /YStep 10 /Resources << >>",
                b"0 0 10 10 re f",
            ),
        ),
        (
            10,
            common::stream(
                b"/N 4",
                include_bytes!("../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
            ),
        ),
    ];
    objects.extend(objs);
    common::build(&objects, b"")
}

/// The fill space of each path and its mark [`ifpdf_content::Color::default_in_mask`].
#[derive(Default)]
struct Marks(Vec<(Arc<ColorSpace>, bool)>);

impl Sink for Marks {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { .. } = &paint.kind {
            let fill = &paint.state.fill;
            self.0.push((fill.space.clone(), fill.default_in_mask()));
        }
        Flow::Continue
    }
}

/// The content of a luminosity mask takes the default space of the resources of its own stream for
/// each key, and the colour is marked; the count is that of the paints whose default space
/// Ghostscript takes otherwise (measure `s458`): the caller's over empty resources, not an ICCBased
/// one of the mask form. A broken CalGray, itself or under a Separation, is no default space there:
/// the colour stays in the Device space with one note, and the stop variant refuses nothing
/// (`s458_alt`, `s458_stop`).
#[test]
fn defaults_in_a_mask() {
    const GRAY: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
    const RGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]";
    let run = |bytes: &[u8], stop: bool| {
        let doc = if stop {
            let bytes = ifpdf_model::Bytes::from(bytes.to_vec());
            let limits = ifpdf_model::Limits::default();
            ifpdf_model::Document::open_gs_reading_stop(bytes, &limits, ifpdf_model::Repair::off())
                .expect("the file opens")
        } else {
            common::open(bytes)
        };
        let interpreter = ifpdf_content::Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        let page = doc.page(1).expect("page").expect("page");
        let mut sink = Marks::default();
        let outcome = interpreter.run(&page, &mut sink).expect("run");
        (outcome, sink.0)
    };
    for (key, value, paint) in [
        ("Gray", GRAY, "0.4 g"),
        ("RGB", RGB, "0.4 0.2 0.1 rg"),
        ("CMYK", "[/ICCBased 10 0 R]", "0 0 0 0.5 k"),
    ] {
        let default = format!("/Default{key} {value}");
        let own = format!("/ColorSpace << {default} >>");
        let caller = format!("/Default{key} /Device{key}");
        let paint = format!("{paint} 0 0 100 100 re f");
        // The page's entries, the mask form's resources, replaced, counted.
        for (page, form, replaced, counted) in [
            (&default, None, true, 0),
            (&default, Some(""), false, 1),
            (&caller, Some(own.as_str()), true, u64::from(key == "CMYK")),
        ] {
            let (outcome, fills) = run(&mask_page(page, form, &paint), false);
            let name = format!("{key}, {form:?}");
            let (space, marked) = &fills[0];
            let device = matches!(
                **space,
                ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
            );
            assert_eq!(
                (!device, *marked),
                (replaced, replaced),
                "{name}: {space:?}"
            );
            assert_eq!(outcome.default_gs_differs, counted, "{name}");
            assert!(!fills[1].1, "{name}: the paint under the mask");
            // A mask has no plates for a pure K to leave.
            assert!(outcome.default_applied.is_empty(), "{name}");
        }
    }

    // The underlying space of an uncoloured pattern: Ghostscript applies no default space there in a
    // mask (measure `s458_inherit`).
    let spaces = format!("/DefaultGray {GRAY} /PG [/Pattern /DeviceGray]");
    let bytes = mask_page(&spaces, None, "/PG cs 0.4 /P scn 0 0 100 100 re f");
    let (outcome, fills) = run(&bytes, false);
    assert!(fills[0].1, "the underlying space");
    assert_eq!(outcome.default_gs_differs, 1, "the underlying space");

    const BROKEN: &str = "[/CalGray << /WhitePoint [0.9505 1] >>]";
    let tint = "<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 [0] >>";
    for value in [
        BROKEN.to_string(),
        format!("[/Separation /SpotA {BROKEN} {tint}]"),
    ] {
        let default = format!("/DefaultGray {value}");
        let content = "0.4 g 0 0 50 50 re f 0.6 g 50 50 50 50 re f";
        let bytes = mask_page(&default, None, content);
        let (outcome, fills) = run(&bytes, false);
        for (space, marked) in &fills[..2] {
            assert!(matches!(**space, ColorSpace::DeviceGray), "{space:?}");
            assert!(!marked, "{value}");
        }
        let notes: Vec<_> = (outcome.repairs.iter().chain(&outcome.warnings))
            .filter(|note| note.text.contains("soft mask group"))
            .collect();
        assert!(
            matches!(notes.as_slice(), [note] if note.text.contains("/DefaultGray")
                && note.code == "pdf.gs_repair"),
            "{value}: {notes:?}"
        );
        assert_eq!(outcome.default_gs_differs, 0, "{value}");
        let (outcome, stopped) = run(&bytes, true);
        assert!(
            !outcome.features.contains(&ifpdf_content::Feature::GsRepair),
            "{value}"
        );
        assert_eq!(stopped.len(), fills.len(), "{value}");
    }
}
