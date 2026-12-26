//! `Options::icc_cmyk`: under `IccCmyk::Device` a page over an ICCBased CMYK space is the page with
//! DeviceCMYK in its place (ISO 32000-2 8.6.5.7), one row per code path that reads the space.
//!

mod common;

use std::sync::Arc;

use common::{GREY, ISOCOATED, PSO, Pdf, SRGB, open, stream, without_tags};
use ifpdf_render::{IccCmyk, Options, Process, Rendered};

/// Object 5: the profile of the ICCBased space, another CMYK one than the output.
const ICC: &str = "[/ICCBased 5 0 R]";
const DEVICE: &str = "/DeviceCMYK";
const GROUND: &str = "/C cs 0.2 0.4 0.6 0.1 scn 0 0 72 72 re f";
const OPM: &str = "/ExtGState << /G << /op true /OP true /OPM 1 >> >>";

/// A page 72 × 72 with `@` for the space in its keys, resources and objects (from number 6), and
/// `~` for a default colour space of the page that the twin does not have.
struct Page {
    keys: String,
    /// The profile's stream.
    profile: Vec<u8>,
    spaces: String,
    resources: String,
    content: String,
    objects: Vec<(String, Vec<u8>)>,
}

impl Page {
    fn new(resources: &str, content: &str) -> Page {
        Page {
            keys: String::new(),
            profile: stream("/N 4", PSO),
            spaces: "/C @".into(),
            resources: resources.into(),
            content: content.into(),
            objects: Vec::new(),
        }
    }

    fn keys(mut self, keys: &str) -> Page {
        self.keys = keys.into();
        self
    }

    fn spaces(mut self, spaces: &str) -> Page {
        self.spaces = spaces.into();
        self
    }

    fn object(mut self, dict: &str, data: impl Into<Vec<u8>>) -> Page {
        self.objects.push((dict.into(), data.into()));
        self
    }

    fn over(&self, space: &str) -> Pdf {
        let default = match space {
            ICC => "/DefaultCMYK [/ICCBased 5 0 R]",
            _ => "",
        };
        let put = |text: &str| text.replace('@', space).replace('~', default);
        let mut pdf = Pdf::new("0 0 72 72", &self.content);
        pdf.page.push_str(&put(&self.keys));
        pdf.resources = put(&format!(
            "/ColorSpace << {} >> {}",
            self.spaces, self.resources
        ));
        pdf.objects = vec![self.profile.clone()];
        for (dict, data) in &self.objects {
            pdf.objects.push(stream(&put(dict), data));
        }
        pdf
    }
}

fn options() -> Options {
    let mut options = Options::new(72);
    options.threads = 2;
    options
}

fn under_rgb(mut options: Options) -> Options {
    options.process = Process::Rgb;
    options.profiles = ifpdf_render::Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(ISOCOATED),
        Arc::from(SRGB),
    );
    options
}

fn render(pdf: &Pdf, options: &Options, icc_cmyk: IccCmyk) -> Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = options.clone();
    options.icc_cmyk = icc_cmyk;
    ifpdf_render::render(&doc, &page, &options).unwrap_or_else(|error| panic!("{error:?}"))
}

/// The relation of the file; and the profile of the row does decide its plates by default.
fn twins(row: &str, page: &Page, options: &Options) {
    let icc = render(&page.over(ICC), options, IccCmyk::Device);
    let twin = render(&page.over(DEVICE), options, IccCmyk::Convert);
    assert!(icc.plates == twin.plates, "{row}: the plates");
    let text = |r: &Rendered| format!("{:?} {:?} {:?}", r.warnings, r.repairs, r.omitted);
    assert_eq!(text(&icc), text(&twin), "{row}");
    let converted = render(&page.over(ICC), options, IccCmyk::Convert);
    assert!(converted.plates != twin.plates, "{row}: proves nothing");
}

fn samples(count: usize) -> Vec<u8> {
    (0..count).map(|k| (k * 37 % 251) as u8).collect()
}

fn image(side: usize, bits: usize, keys: &str) -> String {
    format!(
        "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent {bits} {keys}"
    )
}

const DRAW: &str = "/C cs 0.2 0.4 0.6 0.1 scn 0 0 72 72 re f /G gs q 60 0 0 60 6 6 cm /Im Do Q";
const FUNCTION: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.5 1 0.2] /N 1 >>";

#[test]
fn a_replaced_space_paints_as_device_cmyk() {
    let plain = options();
    let mut contone = options();
    contone.contone_samples = true;
    let over = format!("{GROUND} /G gs 0.5 0 0 0 scn 10 10 40 40 re f");
    twins("OPM 1", &Page::new(OPM, &over), &plain);
    let multiply = OPM.replace("/OPM 1", "/OPM 1 /BM /Multiply");
    twins("OPM 1 under Multiply", &Page::new(&multiply, &over), &plain);

    let xobject = "/XObject << /Im 6 0 R >> /ExtGState << /G << /op true >> >>";
    let draw = || Page::new(xobject, DRAW);
    let eight = draw().object(&image(64, 8, "/ColorSpace @"), samples(64 * 64 * 4));
    twins("8-bit image", &eight, &plain);
    let sixteen = draw().object(&image(16, 16, "/ColorSpace @"), samples(16 * 16 * 8));
    twins("16-bit image", &sixteen, &contone);
    twins("16-bit image on RGB", &sixteen, &under_rgb(contone));
    let indexed = "/ColorSpace [/Indexed @ 3 <00FF000080000040FF10200000008000>] /Interpolate true";
    let indexed = draw().object(
        &image(4, 8, indexed),
        (0..16).map(|k| k % 4).collect::<Vec<u8>>(),
    );
    twins("Indexed image", &indexed, &plain);

    let masked = |matte: &str| {
        draw()
            .object(
                &image(8, 8, "/ColorSpace @ /SMask 7 0 R"),
                samples(8 * 8 * 4),
            )
            .object(
                &image(8, 8, &format!("/ColorSpace /DeviceGray {matte}")),
                samples(64),
            )
    };
    twins("image with op and /SMask", &masked(""), &plain);
    twins("image with /Matte", &masked("/Matte [0.1 0 0.2 0]"), &plain);

    let axial = format!(
        "/Shading << /Sh << /ShadingType 2 /ColorSpace @ /Coords [0 0 72 72] /Function {FUNCTION} \
         >> >>"
    );
    twins("axial shading", &Page::new(&axial, "/Sh sh"), &plain);
}

#[test]
fn a_replaced_space_is_an_alternate_and_a_process_space() {
    let plain = options();
    let spot = Page::new("", "/S cs 0.7 scn 10 10 40 40 re f")
        .spaces(&format!("/S [/Separation /Spot @ {FUNCTION}]"));
    twins("Separation", &spot, &plain);
    twins("Separation on RGB", &spot, &under_rgb(options()));
    let nchannel = Page::new("", "/S cs 0.2 0.4 0.6 0.1 0.8 scn 10 10 40 40 re f")
        .spaces(&nchannel("@"))
        .object(
            "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            "{pop}",
        );
    let mut lacking = options();
    lacking.unavailable = vec![b"Spot".to_vec()];
    twins("NChannel", &nchannel, &lacking);
}

/// An NChannel space `/S` over `space` with the colourant `/Spot` and the tint function 6 0 R.
fn nchannel(space: &str) -> String {
    format!(
        "/S [/DeviceN [/Cyan /Magenta /Yellow /Black /Spot] {space} 6 0 R << /Subtype /NChannel \
         /Process << /ColorSpace {space} /Components [/Cyan /Magenta /Yellow /Black] >> \
         /Colorants << /Spot [/Separation /Spot {space} {FUNCTION}] >> >>]"
    )
}

#[test]
fn a_replaced_space_is_a_group_space() {
    let plain = options();
    let alpha = "/ExtGState << /G << /ca 0.5 >> >>";
    let cyan = "[/Separation /Cyan /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>]";
    let form = Page::new(&format!("{alpha} /XObject << /Fm 6 0 R >>"), "/G gs /Fm Do")
        .spaces("")
        .object(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Group << /S /Transparency /I \
                 true /CS @ >> /Resources << /ColorSpace << /Y {cyan} >> >>"
            ),
            "/Y cs 0.7 scn 10 10 40 40 re f",
        );
    twins("form group", &form, &plain);
    let content = "0.2 0.4 0.6 0.1 k 0 0 72 72 re f /G gs 0.5 0 0.3 0 k 10 10 40 40 re f";
    let group = Page::new(alpha, content).keys("/Group << /S /Transparency /CS @ >>");
    twins("page group", &group, &plain);
    let device = Page::new(alpha, content)
        .keys("/Group << /S /Transparency /CS /DeviceCMYK >>")
        .spaces("~");
    twins("page group of DeviceCMYK under a default", &device, &plain);
}

/// The sources of a soft mask are read as by default in every mode. A mask takes the components of
/// a CMYK profile as DeviceCMYK does, so the page has one without a link: it paints through its
/// `/Alternate` by default, and as DeviceCMYK where it is replaced.
#[test]
fn a_soft_mask_keeps_its_reading() {
    let mut page = Page::new(
        "/ExtGState << /G << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
        "/G gs 0.2 0.4 0.6 0.1 k 0 0 72 72 re f",
    )
    .object(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Group << /S /Transparency /CS @ >> \
         /Resources << /ColorSpace << /C @ >> >>",
        GROUND,
    )
    .object(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        "{4 1 roll}",
    );
    page.profile = stream(
        "/N 4 /Alternate [/DeviceN [/A /B /C /D] /DeviceCMYK 7 0 R]",
        &without_tags(PSO, b"A2B"),
    );
    let options = options();
    let icc = render(&page.over(ICC), &options, IccCmyk::Device);
    let converted = render(&page.over(ICC), &options, IccCmyk::Convert);
    assert!(
        icc.plates == converted.plates,
        "the mask of an ICCBased group"
    );
    let device = render(&page.over(DEVICE), &options, IccCmyk::Convert);
    assert!(converted.plates != device.plates, "proves nothing");
}
