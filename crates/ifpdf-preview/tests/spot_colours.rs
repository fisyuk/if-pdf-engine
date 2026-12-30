//! The spot colours of a page for the 16-bit composite: against links built here from the
//! file's definitions, and against the renders whose options and store they share.
//!

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

#[path = "../../ifpdf-icc/tests/common/inks.rs"]
mod made;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{PSO, Pdf, stream};
use ifpdf_icc::{Intent, Model, Options as LinkOptions, Precalc, Profile, Transform};
use ifpdf_model::{Bytes, Document, LayerChoice, Limits, Name, Page};
use ifpdf_preview::{
    PreviewOptions, PreviewPlates, ScreenLink, SpotColour, SpotColours, preview_plates_max_k,
    spot_colours, wide_profile,
};
use ifpdf_render::{Bits, KeptDocument, Options, Profiles};

const PAPER: [u16; 3] = [65535; 3];
const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";

fn open(pdf: &Pdf) -> Arc<Document> {
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("opens"))
}

fn first(doc: &Document) -> Page<'_> {
    doc.page(1).expect("a page").expect("reads")
}

fn options() -> PreviewOptions {
    PreviewOptions {
        render: Options::new(72),
        ..PreviewOptions::default()
    }
}

fn colour<'a>(colours: &'a SpotColours, name: &str) -> &'a SpotColour {
    let found = colours
        .colours
        .iter()
        .find(|(own, _)| *own == Name::new(name.as_bytes()));
    let (_, colour) = found.unwrap_or_else(|| panic!("{name} is not among the inks"));
    colour
        .as_ref()
        .unwrap_or_else(|| panic!("{name} has no colour"))
}

fn off<A: AsRef<[u16]>, B: AsRef<[u16]>>(a: A, b: B) -> u16 {
    let pairs = a.as_ref().iter().zip(b.as_ref());
    pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

/// One colour of `source` in the wide RGB, by a link without a table.
fn wide(source: &Profile, model: Model, colour: &[u16]) -> [u16; 3] {
    let limits = ifpdf_icc::Limits::default();
    let target = Profile::from_bytes(wide_profile(), &limits).expect("the wide RGB");
    let options = LinkOptions {
        intent: Intent::RelativeColorimetric,
        black_point_compensation: true,
        precalc: Precalc::Off,
    };
    let link = Transform::new(source, model, &target, Model::Rgb, &options, &limits)
        .expect("the reference link");
    let mut out = [0; 3];
    link.apply(colour, &mut out).expect("converts");
    out
}

fn exponential(alternate: &str, c0: &str, c1: &str) -> String {
    format!("{alternate} << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
}

/// Test 2. A spot alone has the colour of the file's definition: a DeviceCMYK, a DeviceGray, a Lab
/// and an ICCBased alternate against reference links. Defects: compensation applied twice or not at
/// all, a gray read on the scale of a frac (half the black), the intent of the registration taken
/// (paper of an uncoated profile turns grey under AbsoluteColorimetric), a jump at tone 0, an ink
/// lost or black by a fault at tone 0 alone, on the way through the output's inks or straight to the
/// wide RGB.
#[test]
fn spots_alone_are_the_files_definition() {
    let inks = [
        (
            "Cmyk",
            exponential("/DeviceCMYK", "0 0 0 0", "0.1 0.5 1 0.2"),
        ),
        ("Gray", exponential("/DeviceGray", "1", "0")),
        ("Dark", exponential("/DeviceCMYK", "0 0 0 0", "0 0 0 1")),
        ("Fault", "/DeviceCMYK 6 0 R".to_string()),
        ("Lab", exponential(LAB, "100 0 0", "50 60 40")),
        ("LabFault", format!("{LAB} 7 0 R")),
        (
            "Icc",
            exponential("[/ICCBased 5 0 R]", "0 0 0 0", "0.1 0.5 1 0.2"),
        ),
        (
            "Paper",
            exponential("[/ICCBased 5 0 R]", "0 0 0 0", "0 0 0 0"),
        ),
        ("Tinted", exponential(LAB, "90 0 20", "40 10 30")),
    ];
    let spaces: String = (inks.iter())
        .map(|(name, rest)| format!("/{name} [/Separation /{name} {rest}] "))
        .collect();
    let paint: String = (inks.iter())
        .map(|(name, _)| format!("/{name} cs 1 scn 0 0 9 9 re f "))
        .collect();
    let mut pdf = Pdf::new("0 0 72 72", &format!("/AbsoluteColorimetric ri {paint}"));
    pdf.resources = format!("/ColorSpace << {spaces} >>");
    // Object 6: t → 0 0 0 t, by a division by zero at tone 0.
    let calculator = b"{ dup dup div mul 0 0 0 4 -1 roll }";
    // Object 7: the ramp of "Lab", with the same fault.
    let lab_calculator = b"{ dup dup div mul dup -50 mul 100 add exch dup 60 mul exch 40 mul }";
    pdf.objects = vec![
        stream("/N 4", PSO),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            calculator,
        ),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 100 -128 127 -128 127]",
            lab_calculator,
        ),
    ];
    let doc = open(&pdf);
    let colours = spot_colours(&doc, &first(&doc), &options()).expect("the colours");
    assert!(colours.warnings.is_empty(), "{:?}", colours.warnings);
    let profile = |bytes| Profile::from_bytes(bytes, &ifpdf_icc::Limits::default()).expect("ICC");
    let set = Profiles::default();
    let output = profile(set.bytes().output);
    let press = profile(PSO);
    let lab = Profile::lab_d50();

    // The page's own colours: the output's inks through the link of the plates, a word of rounding.
    let [half, full] = [128.0, 255.0].map(|node: f64| {
        [0.1, 0.5, 1.0, 0.2].map(|ink: f64| (ink * node / 255.0 * 65535.0) as u16)
    });
    let cmyk = colour(&colours, "Cmyk").tints();
    assert_eq!(cmyk[0], PAPER);
    for (node, ink) in [(128, half), (255, full)] {
        let reference = wide(&output, Model::Cmyk, &ink);
        assert!(
            off(cmyk[node], reference) <= 64,
            "Cmyk {node}: {:?} {reference:?}",
            cmyk[node]
        );
    }
    // One ramp of black defined in three ways, and one of Lab in two.
    for (name, same) in [("Gray", "Dark"), ("Fault", "Dark"), ("LabFault", "Lab")] {
        let same = colour(&colours, same).tints();
        for (node, (a, b)) in colour(&colours, name).tints().iter().zip(same).enumerate() {
            assert!(off(a, b) <= 64, "{name} {node}: {a:?} {b:?}");
        }
    }
    // Straight to the wide RGB. The engine's link interpolates in a table: 1 % at most here.
    let word = |v: f64, low: f64, range: f64| ((v - low) / range * 65535.0) as u16;
    let lab_words = |[l, a, b]: [f64; 3]| {
        [
            word(l, 0.0, 100.0),
            word(a, -128.0, 255.0),
            word(b, -128.0, 255.0),
        ]
    };
    for (name, node, reference) in [
        (
            "Lab",
            128,
            wide(&lab, Model::Lab, &lab_words([74.902, 30.118, 20.078])),
        ),
        (
            "Lab",
            255,
            wide(&lab, Model::Lab, &lab_words([50.0, 60.0, 40.0])),
        ),
        ("Icc", 128, wide(&press, Model::Cmyk, &half)),
        ("Icc", 255, wide(&press, Model::Cmyk, &full)),
        ("Paper", 255, PAPER),
        (
            "Tinted",
            255,
            wide(&lab, Model::Lab, &lab_words([40.0, 10.0, 30.0])),
        ),
    ] {
        let tint = colour(&colours, name).tints()[node];
        assert!(
            off(tint, reference) <= 655,
            "{name} {node}: {tint:?} {reference:?}"
        );
    }
    let tinted = colour(&colours, "Tinted").tints();
    assert_eq!(tinted[0], PAPER, "no ink is no change");
    assert!(
        off(tinted[1], PAPER) < 1000,
        "no jump at 0: {:?}",
        tinted[1]
    );
}

/// Through a link of a print profile a CMYK definition is the profile's own colour at the channels
/// of its process inks, a Lab one stays the file's; a link of [`ScreenLink::new`] gives what the
/// free function gives. Defects: CMYK taken as the first four channels, a Lab colour sent through
/// the press.
#[test]
fn spots_through_a_print_profile() {
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "/A cs 1 scn 0 0 9 9 re f /B cs 1 scn 0 0 9 9 re f",
    );
    pdf.resources = format!(
        "/ColorSpace << /A {} /B [/Separation /Lab {}] >>",
        sep("Cmyk", "0.1 0.5 1 0.2"),
        exponential(LAB, "100 0 0", "50 60 40")
    );
    let doc = open(&pdf);
    let (page, options) = (first(&doc), options());
    let bytes = made::Inks::new(7).bytes();
    let process = made::process(7);
    let link = ScreenLink::with_profile(&bytes, process, 1).expect("the link");
    let through = link.spot_colours(&doc, &page, &options).expect("colours");
    let free = spot_colours(&doc, &page, &options).expect("the colours");
    let limits = ifpdf_icc::Limits::default();
    let press = Profile::from_bytes(&bytes, &limits).expect("the made profile");
    let target = Profile::from_bytes(wide_profile(), &limits).expect("the wide RGB");
    let direct = LinkOptions {
        intent: Intent::RelativeColorimetric,
        black_point_compensation: true,
        precalc: Precalc::Off,
    };
    let direct = Transform::from_inks(&press, &target, Model::Rgb, &direct, &limits);
    let direct = direct.expect("the direct link");
    let printed = |cmyk: [f64; 4]| {
        let mut inks = [0; 7];
        for (at, ink) in process.into_iter().zip(cmyk) {
            inks[at] = (ink * 65535.0) as u16;
        }
        let mut out = [0; 3];
        direct.apply(&inks, &mut out).expect("converts");
        out
    };
    let solid = colour(&through, "Cmyk").tints()[255];
    let expected = printed([0.1, 0.5, 1.0, 0.2]);
    assert!(off(solid, expected) <= 64, "{solid:?} {expected:?}");
    assert_eq!(colour(&through, "Lab"), colour(&free, "Lab"));
    let magenta = link.recipe([0, 32760, 0, 0]).expect("a recipe").tints()[255];
    let expected = printed([0.0, 1.0, 0.0, 0.0]);
    assert!(off(magenta, expected) <= 64, "{magenta:?} {expected:?}");

    let cmyk = ScreenLink::new(&options.render.profiles, 1).expect("the link");
    let same = cmyk.spot_colours(&doc, &page, &options).expect("colours");
    assert_eq!(same.colours, free.colours);
}

/// The page of tests 7, 8, 11 and 12. The inks "Own" and "Marked" are set first in a form with a
/// cyan alternate and later on the page with a magenta one; the form of "Own" carries the layer
/// 5 0 R in its own `/OC` and is the only place of the ink "Lost", the form of "Marked" stands in
/// `BDC /OC`. "Entry" is the colourant of a DeviceN with `/Colorants`, "Note" the ink of an
/// annotation.
fn layered() -> Pdf {
    let cyan = |name: &str| sep(name, "1 0 0 0");
    let magenta = |name: &str| sep(name, "0 1 0 0");
    let square = "0 0 9 9 re f";
    let mut pdf = Pdf::new(
        "0 0 72 72",
        &format!(
            "/F1 Do /OC /L BDC /F2 Do EMC /A cs 1 scn {square} /B cs 1 scn {square} \
             /C cs 1 0 scn 20 20 9 9 re f 0.2 0.4 0.6 0.1 k 40 40 20 20 re f"
        ),
    );
    pdf.catalog = " /OCProperties << /OCGs [5 0 R] /D << /Order [] >> >>".into();
    pdf.page = format!("{} /Annots [8 0 R]", pdf.page);
    pdf.resources = format!(
        "/Properties << /L 5 0 R >> /XObject << /F1 6 0 R /F2 7 0 R >> /ColorSpace << \
         /A {} /B {} /C [/DeviceN [/Entry /Black] /DeviceCMYK 10 0 R \
         << /Subtype /DeviceN /Colorants << /Entry {} >> >>] >>",
        magenta("Own"),
        magenta("Marked"),
        sep("Entry", "0 0.3 0.9 0"),
    );
    let form = |keys: &str, spaces: &str, content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 72 72] {keys} \
                 /Resources << /ColorSpace << {spaces} >> >>"
            ),
            content.as_bytes(),
        )
    };
    pdf.objects = vec![
        b"<< /Type /OCG /Name (L) >>".to_vec(),
        form(
            "/OC 5 0 R",
            &format!("/A {} /D {}", cyan("Own"), cyan("Lost")),
            &format!("/A cs 1 scn {square} /D cs 1 scn {square}"),
        ),
        form(
            "",
            &format!("/B {}", cyan("Marked")),
            &format!("/B cs 1 scn {square}"),
        ),
        b"<< /Type /Annot /Subtype /Stamp /F 4 /Rect [50 0 60 9] /AP << /N 9 0 R >> >>".to_vec(),
        form(
            "",
            &format!("/E {}", sep("Note", "0.4 0 0.8 0")),
            &format!("/E cs 1 scn {square}"),
        ),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch pop 0 0 0 4 -1 roll }",
        ),
    ];
    pdf
}

fn sep(name: &str, solid: &str) -> String {
    format!(
        "[/Separation /{name} {}]",
        exponential("/DeviceCMYK", "0 0 0 0", solid)
    )
}

fn names(colours: &SpotColours) -> Vec<Name> {
    colours
        .colours
        .iter()
        .map(|(name, _)| name.clone())
        .collect()
}

/// Test 8. The names are the render's spot planes, under either choice of the layer; and the colour
/// of an ink is that of the first place the content sets it: a form whose own `/OC` is off is not
/// run, content within `BDC /OC` is. Defects: the content read with other options than the
/// render's, the choice of layers lost on the way, the documentation wrong about it.
#[test]
fn names_and_colours_follow_the_layers() {
    let doc = open(&layered());
    let page = first(&doc);
    let [on, off] = [true, false].map(|state| {
        let mut options = options();
        options.render.layers = LayerChoice::States(BTreeMap::from([([5, 0], state)]));
        let colours = spot_colours(&doc, &page, &options).expect("the colours");
        let plates = preview_plates_max_k(&doc, &page, &options, 1)
            .expect("the plates")
            .plates;
        let planes: Vec<Name> = plates
            .planes
            .iter()
            .skip(4)
            .map(|plane| plane.name.clone())
            .collect();
        assert_eq!(names(&colours), planes, "layer {state}");
        assert!(planes.contains(&Name::new(b"Entry")) && planes.contains(&Name::new(b"Note")));
        assert_eq!(planes.contains(&Name::new(b"Lost")), state);
        colours
    });
    let (cyan, magenta) = (colour(&on, "Own"), colour(&off, "Own"));
    assert_ne!(cyan, magenta, "the form's own /OC");
    assert_eq!(colour(&on, "Marked"), cyan, "BDC /OC, on");
    assert_eq!(colour(&off, "Marked"), cyan, "BDC /OC, off");
    // Cyan takes the red light, magenta the green.
    let [solid, other] = [cyan, magenta].map(|colour| colour.tints()[255]);
    assert!(
        solid[0] < solid[1] && other[1] < other[0],
        "{solid:?} {other:?}"
    );
}

/// Test 7. A table belongs to the output profile it was made with, though the CMYK equivalents of
/// the plates do not depend on it. Defect: a table made once for all profiles.
#[test]
fn colours_follow_the_output_profile() {
    let doc = open(&layered());
    let page = first(&doc);
    let mut options = options();
    let own = spot_colours(&doc, &page, &options).expect("the colours");
    let plates = preview_plates_max_k(&doc, &page, &options, 1).expect("the plates");
    assert!(!plates.output_dependence.equivalents);
    let bytes = options.render.profiles.bytes();
    let [gray, rgb, cmyk, press]: [Arc<[u8]>; 4] =
        [bytes.gray, bytes.rgb, bytes.cmyk, PSO].map(Arc::from);
    options.render.profiles = Profiles::new(gray, rgb, cmyk, press);
    let other = spot_colours(&doc, &page, &options).expect("the colours");
    assert_eq!(names(&own), names(&other));
    assert_ne!(colour(&own, "Entry"), colour(&other, "Entry"));
}

/// Test 11. With one store the page's inks are read once, whichever comes first, and the answers
/// are those without a store. `bits` is sixteen, which the previews override: colours read under
/// `render` as given would be right and read the content twice.
#[test]
fn the_store_serves_colours_and_plates() {
    let doc = open(&layered());
    let page = first(&doc);
    let with = |kept: Option<KeptDocument>| {
        let mut options = options();
        options.render.bits = Bits::Sixteen;
        options.render.kept = kept;
        options
    };
    let colours = |options: &PreviewOptions| -> SpotColours {
        spot_colours(&doc, &page, options).expect("the colours")
    };
    let plates = |options: &PreviewOptions| -> PreviewPlates {
        preview_plates_max_k(&doc, &page, options, 4).expect("the plates")
    };
    let alone = (colours(&with(None)), plates(&with(None)));
    for colours_first in [true, false] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let options = with(Some(kept.clone()));
        let census = || (kept.stats().census, kept.stats().census_hits);
        let both = if colours_first {
            let colours = colours(&options);
            assert_eq!(census(), (1, 0), "colours first");
            (colours, plates(&options))
        } else {
            let plates = plates(&options);
            assert_eq!(census().0, 1, "plates first");
            let hits = census().1;
            let colours = colours(&options);
            assert_eq!(
                census().1,
                hits + 1,
                "plates first: the record serves the colours"
            );
            (colours, plates)
        };
        assert_eq!(census().0, 1, "one record, colours first: {colours_first}");
        assert!(census().1 > 0, "it served, colours first: {colours_first}");
        assert_eq!(both.0.colours, alone.0.colours);
        assert_eq!(
            format!("{:?}", both.1.plates),
            format!("{:?}", alone.1.plates)
        );
    }
}

/// Test 12. A cancelled call answers so also where the store serves it and no content runs.
#[test]
fn a_served_call_is_cancelled() {
    let doc = open(&layered());
    let page = first(&doc);
    let mut options = options();
    options.render.kept = Some(KeptDocument::new(doc.clone(), u64::MAX));
    spot_colours(&doc, &page, &options).expect("leaves the record");
    options.render.cancel.cancel();
    let error = spot_colours(&doc, &page, &options).expect_err("cancelled");
    assert_eq!(error.code(), "render.cancelled");
}
