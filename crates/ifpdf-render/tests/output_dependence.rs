//! `Rendered::output_dependence`: where a mark says "no", the samples stay under another output
//! profile; the CMYK profiles of the page and what the mode did to them.

mod common;

use std::sync::Arc;

use common::{GREY, ISOCOATED, PSO, Pdf, SRGB, stream, without_tags};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{
    IccCmyk, KeptDocument, Options, OutputDependence, Plates, Process, Profiles, Rendered, Samples,
    Window,
};

const ICC: &str = "[/ICCBased 5 0 R]";
const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
const FUNCTION: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.5 1 0.2] /N 1 >>";
const CMYK: &str = "0.2 0.4 0.6 0.1 k 10 10 40 40 re f";
const PAINT: &str = "/C cs 0.2 0.4 0.6 0.1 scn 10 10 40 40 re f";
const ALPHA: &str = "/ExtGState << /G << /ca 0.5 >> >>";

/// A page 72 × 72 with the colour space `/C`; object 5 is the profile PSO, the others from 6.
fn page(space: &str, resources: &str, content: &str, objects: &[(&str, &[u8])]) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", content);
    pdf.resources = resources.into();
    if !space.is_empty() {
        pdf.resources = format!("/ColorSpace << /C {space} >> {resources}");
    }
    pdf.objects = vec![stream("/N 4", PSO)];
    for (dict, data) in objects {
        pdf.objects.push(stream(dict, data));
    }
    pdf
}

fn keyed(mut pdf: Pdf, keys: &str) -> Pdf {
    pdf.page.push_str(keys);
    pdf
}

/// A page painted through a form with the group `/CS` of `space`.
fn grouped(space: &str) -> Pdf {
    let form = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Group << /S /Transparency /I true /CS \
         {space} >>"
    );
    let resources = format!("{ALPHA} /XObject << /Fm 6 0 R >>");
    page("", &resources, "/G gs /Fm Do", &[(&form, CMYK.as_bytes())])
}

/// A paint `op` under overprint in the space ICC, its `colour` set for the fill or the stroke.
fn overprinted(space: &str, colour: &str, op: &str) -> Pdf {
    let content = format!("/G gs /C {space} {colour} 10 10 40 40 re {op}");
    page(
        ICC,
        "/ExtGState << /G << /OP true /op true >> >>",
        &content,
        &[],
    )
}

/// DeviceCMYK under a luminosity mask whose group of the space `group` holds `content`.
fn masked(space: &str, group: &str, content: &str, objects: &[(&str, &[u8])]) -> Pdf {
    let form = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Group << /S /Transparency /CS {group} \
         >> /Resources << /ColorSpace << /C {space} >> >>"
    );
    let mut all = vec![(form.as_str(), content.as_bytes())];
    all.extend_from_slice(objects);
    let resources = "/ExtGState << /G << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    page("", resources, &format!("/G gs {CMYK}"), &all)
}

fn nchannel(space: &str) -> Pdf {
    let over = format!(
        "[/DeviceN [/Cyan /Magenta /Yellow /Black /Spot] {space} 6 0 R << /Subtype /NChannel \
         /Process << /ColorSpace {space} /Components [/Cyan /Magenta /Yellow /Black] >> \
         /Colorants << /Spot [/Separation /Spot {space} {FUNCTION}] >> >>]"
    );
    let tint = "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]";
    let content = "/C cs 0.2 0.4 0.6 0.1 0.8 scn 10 10 40 40 re f";
    page(&over, "", content, &[(tint, b"{pop}")])
}

fn image() -> Pdf {
    let samples: Vec<u8> = (0..64u32).map(|k| (k * 37 % 251) as u8).collect();
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /BitsPerComponent 8 /ColorSpace {ICC}"
    );
    let draw = "q 60 0 0 60 6 6 cm /Im Do Q";
    page("", "/XObject << /Im 6 0 R >>", draw, &[(&dict, &samples)])
}

fn options() -> Options {
    let mut options = Options::new(72);
    options.threads = 2;
    options
}

fn under_device(mut options: Options) -> Options {
    options.icc_cmyk = IccCmyk::Device;
    options
}

fn lacking() -> Options {
    let mut options = options();
    options.unavailable = vec![b"Spot".to_vec()];
    options
}

fn open(pdf: &Pdf) -> Arc<Document> {
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("the file opens"))
}

fn profiles(cmyk: &[u8], output: &[u8]) -> Profiles {
    Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(cmyk),
        Arc::from(output),
    )
}

fn render(pdf: &Pdf, options: &Options) -> Rendered {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    ifpdf_render::render(&doc, &page, options).unwrap_or_else(|error| panic!("{error:?}"))
}

/// The two runs of a page: `cmyk` and `output` of the set are each profile of `outputs`.
fn pair(pdf: &Pdf, options: &Options, outputs: [&[u8]; 2]) -> [Rendered; 2] {
    outputs.map(|output| {
        let mut options = options.clone();
        options.profiles = profiles(output, output);
        render(pdf, &options)
    })
}

fn samples(plates: &Plates) -> Vec<&Samples> {
    (plates.planes.iter().map(|plane| &plane.samples))
        .chain(&plates.shared)
        .collect()
}

fn equivalents(plates: &Plates) -> Vec<Option<[u16; 4]>> {
    plates.planes.iter().map(|plane| plane.equivalent).collect()
}

/// The relation of T2: "no" in either run means equal, and an expected "yes" does differ. The marks
/// are the expected ones in both runs.
fn check(row: &str, runs: &[Rendered; 2], (plates, equivalent): (bool, bool)) {
    let [first, second] = runs;
    let same = samples(&first.plates) == samples(&second.plates);
    let same_equivalents = equivalents(&first.plates) == equivalents(&second.plates);
    for (run, rendered) in runs.iter().enumerate() {
        let marks = &rendered.output_dependence;
        assert!(marks.plates || same, "{row}, run {run}: a false no");
        assert!(
            marks.equivalents || same_equivalents,
            "{row}, run {run}: a false no of the equivalents"
        );
        assert_eq!(
            (marks.plates, marks.equivalents),
            (plates, equivalent),
            "{row}, run {run}"
        );
    }
    assert!(!plates || !same, "{row}: proves nothing");
    assert!(
        !equivalent || !same_equivalents,
        "{row}: proves nothing of the equivalents"
    );
}

const TWO: [&[u8]; 2] = [ISOCOATED, PSO];

/// The rows whose colour is an ICCBased space of PSO.
fn icc_rows() -> [(&'static str, Pdf, Options); 5] {
    let group = keyed(
        page("", ALPHA, &format!("/G gs {CMYK}"), &[]),
        &format!("/Group << /S /Transparency /CS {ICC} >>"),
    );
    [
        ("ICC CMYK fill", page(ICC, "", PAINT, &[]), options()),
        ("ICC CMYK image", image(), options()),
        ("/Process of ICC CMYK", nchannel(ICC), lacking()),
        ("group of ICC CMYK", grouped(ICC), options()),
        ("page /CS of ICC CMYK", group, options()),
    ]
}

#[test]
fn a_colour_through_a_link_depends() {
    let fill = |space: &str, colour: &str| {
        let content = format!("/C cs {colour} scn 10 10 40 40 re f");
        page(space, "", &content, &[("/N 1", GREY)])
    };
    let cal = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8] >>]";
    for (row, pdf) in [
        ("DeviceRGB", fill("/DeviceRGB", "0.2 0.7 0.4")),
        ("CalRGB", fill(cal, "0.2 0.7 0.4")),
        ("Lab", fill(LAB, "50 40 -30")),
        ("ICC Gray", fill("[/ICCBased 6 0 R]", "0.4")),
        ("group of DeviceRGB", grouped("/DeviceRGB")),
    ] {
        check(row, &pair(&pdf, &options(), TWO), (true, false));
    }
    for (row, pdf, options) in icc_rows() {
        check(row, &pair(&pdf, &options, TWO), (true, false));
    }
}

#[test]
fn a_condition_on_the_render_depends() {
    let mut rgb = options();
    rgb.process = Process::Rgb;
    let gray = page("", "", "0.4 g 10 10 40 40 re f", &[]);
    let runs = [SRGB, ifpdf_color::builtin_romm_rgb_profile()].map(|output| {
        let mut options = rgb.clone();
        options.profiles = profiles(ISOCOATED, output);
        render(&gray, &options)
    });
    check("DeviceGray on RGB", &runs, (true, false));

    let device = page("", "", CMYK, &[]);
    let mut proof = ifpdf_color::Overrides::default();
    proof.proof = Some(Arc::from(ISOCOATED));
    let mut kind = ifpdf_color::Overrides::default();
    kind.kinds[ifpdf_color::Kind::Vector.index()].output = Some(Arc::from(ISOCOATED));
    for (row, keys) in [("proof", proof), ("output of a kind", kind)] {
        let mut options = options();
        options.keys.color = Some(Arc::new(keys));
        check(row, &pair(&device, &options, TWO), (true, false));
    }

    let mut options = options();
    options.profiles = profiles(PSO, ISOCOATED);
    let apart = render(&device, &options).output_dependence;
    assert!(apart.plates, "cmyk is not output: {apart:?}");
}

/// The output without its B2A tags: it opens, and no link into it builds.
#[test]
fn a_link_that_is_not_built_depends() {
    let broken = without_tags(ISOCOATED, b"B2A");
    let outputs = [broken.as_slice(), ISOCOATED];
    let rgb = keyed(
        page("", ALPHA, &format!("/G gs {CMYK}"), &[]),
        "/Group << /S /Transparency /CS /DeviceRGB >>",
    );
    let lab = format!("/N 3 /Alternate {LAB}");
    let mask = masked(
        "[/ICCBased 7 0 R]",
        "/DeviceGray",
        "/C cs 0.9 0.8 0.7 scn 0 0 72 72 re f",
        &[(&lab, ifpdf_color::builtin_romm_rgb_profile())],
    );
    for (row, pdf) in [
        ("ICC CMYK fill", page(ICC, "", PAINT, &[])),
        ("page /CS /DeviceRGB", rgb),
        ("mask of ICC RGB over Lab", mask),
    ] {
        let runs = pair(&pdf, &options(), outputs);
        let [first, second] = &runs;
        assert!(
            samples(&first.plates) != samples(&second.plates),
            "{row}: proves nothing"
        );
        for (run, rendered) in runs.iter().enumerate() {
            let marks = &rendered.output_dependence;
            assert!(marks.plates, "{row}, run {run}: {marks:?}");
        }
    }
}

#[test]
fn the_numbers_of_the_file_do_not_depend() {
    let gray = page("", "", "0.4 g 10 10 40 40 re f", &[]);
    let mask = masked(ICC, ICC, "/C cs 0.2 0.4 0.6 0.1 scn 0 0 72 72 re f", &[]);
    for (row, pdf, options) in [
        ("DeviceCMYK", page("", "", CMYK, &[]), options()),
        ("DeviceGray", gray, options()),
        ("mask of ICC CMYK", mask, options()),
        ("the leaf of a mix", nchannel("/DeviceCMYK"), lacking()),
    ] {
        let runs = pair(&pdf, &options, TWO);
        check(row, &runs, (false, false));
        for run in runs {
            assert!(run.output_dependence.cmyk_sources.is_empty(), "{row}");
        }
    }
    for (row, pdf, options) in icc_rows() {
        let runs = pair(&pdf, &under_device(options), TWO);
        check(&format!("{row}, replaced"), &runs, (false, false));
        for run in runs {
            let sources = run.output_dependence.cmyk_sources;
            assert!(
                matches!(&sources[..], [source] if source.replaced),
                "{row}: {sources:?}"
            );
        }
    }
}

fn separation(name: &str, alternate: &str, function: &str) -> Pdf {
    let space = format!("[/Separation /{name} {alternate} {function}]");
    page(&space, "", "/C cs 0.7 scn 10 10 40 40 re f", &[])
}

#[test]
fn an_equivalent_depends_apart_from_the_plates() {
    let lab = "<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [40 60 -30] /N 1 >>";
    let over_lab = separation("Spot", LAB, lab);
    let runs = pair(&over_lab, &options(), TWO);
    check("spot over Lab", &runs, (false, true));
    let spot = separation("Spot", ICC, FUNCTION);
    let runs = pair(&spot, &options(), TWO);
    check("spot over ICC CMYK", &runs, (false, true));
    let replaced = pair(&spot, &under_device(options()), TWO);
    check("spot, replaced", &replaced, (false, false));
    let cyan = pair(&separation("Cyan", ICC, FUNCTION), &options(), TWO);
    check("Cyan over ICC CMYK", &cyan, (false, false));
    for (row, runs) in [("Spot", runs), ("Cyan", cyan)] {
        for (run, rendered) in runs.iter().enumerate() {
            let [source] = &rendered.output_dependence.cmyk_sources[..] else {
                panic!("{row}, run {run}: {:?}", rendered.output_dependence);
            };
            assert_eq!(source.equals_output, run == 1, "{row}, run {run}");
        }
    }
}

/// 72 × 72 pt at 200 ppi: 200 rows.
fn apart_options() -> Options {
    let mut options = options();
    options.ppi = 200;
    options
}

/// The answer of a render in passes, and their number.
fn in_passes(pdf: &Pdf, options: &Options) -> (OutputDependence, u32) {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut passes = 0;
    let mut sink = |_: u32, _: Plates| {
        passes += 1;
        Ok(())
    };
    let rendered = ifpdf_render::render_rows(&doc, &page, options, &mut sink).expect("renders");
    (rendered.output_dependence, passes)
}

/// `options` in passes by a share of the plates, served from one phase A, and by rows, each with
/// its own.
fn pass_options(options: &Options) -> [Options; 2] {
    let (mut served, mut rerun) = (options.clone(), options.clone());
    // A row is the four plates of 200 bytes twice: passes of at most 50 rows.
    served.pass_bytes = 80_000;
    rerun.pass_rows = 50;
    [served, rerun]
}

/// A DeviceRGB object in rows 5 to 34 and a DeviceCMYK one in rows 61 to 187 of 200.
#[test]
fn a_window_answers_for_itself() {
    let content = "0.2 0.7 0.4 rg 10 60 40 10 re f 0.2 0.4 0.6 0.1 k 10 5 40 45 re f";
    let pdf = page("", "", content, &[]);
    let options = apart_options();
    let window = |y: i32, height: u32| {
        let mut options = options.clone();
        options.window = Some(Window {
            x: 0,
            y,
            width: 200,
            height,
        });
        options
    };
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let draw = |mut options: Options, kept: Option<&KeptDocument>| {
        options.kept = kept.cloned();
        let rendered = ifpdf_render::render(&doc, &page, &options).expect("renders");
        rendered.output_dependence
    };
    let fresh = draw(window(90, 60), None);
    assert!(!fresh.plates, "marked by an object outside: {fresh:?}");
    draw(window(60, 40), Some(&kept));
    let before = kept.stats().prepared_hits;
    let served = draw(window(90, 60), Some(&kept));
    assert_eq!(kept.stats().prepared_hits, before + 1, "nothing replayed");
    assert_eq!(served, fresh, "the replay");
    let above = draw(window(0, 50), Some(&kept));
    assert!(above.plates, "the replay of the DeviceRGB object");
    assert!(draw(options.clone(), None).plates, "the whole page");
    for (row, options) in pass_options(&options).iter().enumerate() {
        let (marks, passes) = in_passes(&pdf, options);
        assert!(passes > 1, "row {row}: {passes}");
        assert!(marks.plates, "row {row}: lost in the sum over {passes}");
    }
}

/// T4: the digest and the description are those of the document's report, so a list made of the
/// report meets the space.
#[test]
fn a_source_is_the_profile_of_the_report() {
    let mut pdf = image();
    pdf.catalog = " /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX \
                   /OutputConditionIdentifier (Uncoated) /DestOutputProfile 5 0 R >>]"
        .into();
    let (intents, _) = ifpdf_info::output_intents(&open(&pdf)).expect("intents");
    let profile = intents[0].profile.as_ref().expect("a profile");
    let mut options = options();
    let marks = render(&pdf, &options).output_dependence;
    let [source] = &marks.cmyk_sources[..] else {
        panic!("{marks:?}");
    };
    let hex: String = source.sha256.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, profile.sha256);
    assert!(source.description.is_some());
    assert_eq!(source.description, profile.description);
    let digest = std::array::from_fn(|k| {
        u8::from_str_radix(&profile.sha256[2 * k..2 * k + 2], 16).expect("hex")
    });
    options.icc_cmyk = IccCmyk::listed([digest]);
    let listed = render(&pdf, &options).output_dependence;
    assert!(
        listed.cmyk_sources[0].replaced && !listed.plates,
        "{listed:?}"
    );
}

/// T5a.
#[test]
fn a_profile_is_replaced_where_every_space_was() {
    let replaced = |row: &str, marks: &OutputDependence, expected: bool| {
        let [source] = &marks.cmyk_sources[..] else {
            panic!("{row}: {marks:?}");
        };
        assert_eq!(source.replaced, expected, "{row}: {marks:?}");
    };
    for (row, pdf) in [
        ("group", grouped(ICC)),
        ("alternate", separation("Spot", ICC, FUNCTION)),
        (
            "overprint fill",
            overprinted("cs", "0.2 0.4 0.6 0.1 scn", "f"),
        ),
        (
            "overprint stroke",
            overprinted("CS", "0.2 0.4 0.6 0.1 SCN", "S"),
        ),
    ] {
        let marks = render(&pdf, &under_device(options())).output_dependence;
        replaced(row, &marks, true);
        replaced(row, &render(&pdf, &options()).output_dependence, false);
    }
    // The plain space and one of another `/Range`, in the first and the last pass.
    let options = under_device(apart_options());
    let spaces = format!("/C {ICC} /D [/ICCBased 6 0 R]");
    for (row, first, last) in [("plain first", "C", "D"), ("plain last", "D", "C")] {
        let content = format!(
            "/{first} cs 0.2 0.4 0.6 0.1 scn 10 60 40 10 re f \
             /{last} cs 0.2 0.4 0.6 0.1 scn 10 2 40 10 re f"
        );
        let mut pdf = page("", &format!("/ColorSpace << {spaces} >>"), &content, &[]);
        pdf.objects
            .push(stream("/N 4 /Range [0 1 0 1 0 1 0 0.9]", PSO));
        replaced(row, &render(&pdf, &options).output_dependence, false);
        for options in pass_options(&options) {
            let (marks, passes) = in_passes(&pdf, &options);
            assert!(passes > 1, "{row}: {passes}");
            replaced(&format!("{row}, {passes} passes"), &marks, false);
        }
    }
}
