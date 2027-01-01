//!
//!
//!
//!
//! A row is told as `C+* M0* Spot?`: the ink (`C M Y K` for the process inks), then its facts on
//! page 1: `+` above, `0` zero, `?` unknown, `*` set. In a file `~` paints the page, `@FX` is the
//! reference of the stream `FX`, and `$IM` the colour space `IM` itself.

use ifpdf_content::ColorSpace;
use ifpdf_info::{Extent, InkKind, InkValues, Request, White};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Object, Value};

use super::{Doc, Page, sep, stream};

/// Every process ink not known, and set.
pub const FOUR: &str = "C?* M?* Y?* K?*";

pub struct Row {
    pub name: String,
    pub bytes: Vec<u8>,
    /// Asked with `Request::output_profile`.
    pub output: bool,
    /// Asked with `Request::extent`.
    pub hook: bool,
    /// Asked with `Request::white`.
    pub white: bool,
    pub told: &'static str,
}

impl Row {
    /// The row asked with `Request::white` too.
    fn with_white(mut self) -> Row {
        self.name.push_str(" white");
        self.white = true;
        self
    }

    /// The request of the row; `output`: the output profile, the first argument of the rows.
    pub fn request<'a>(&self, output: &'a [u8], extent: Extent, white: White) -> Request<'a> {
        let mut request = Request::default();
        request.ink_values = InkValues::Colors;
        request.output_profile = self.output.then_some(output);
        request.extent = self.hook.then_some(extent);
        request.white = self.white.then_some(white);
        request
    }
}

/// What `Data::ink_values` tells of page 1, as [`Row::told`].
pub fn told(data: &ifpdf_info::Data) -> String {
    let values = data.ink_values.as_ref().expect("asked");
    assert!(values.missing.is_empty(), "{:?}", values.missing);
    let on = |pages: &ifpdf_info::Pages| pages.iter().any(|&[from, to]| from <= 1 && 1 <= to);
    let mut inks: Vec<(usize, String)> = (values.inks.iter())
        .map(|ink| {
            let place = ["Cyan", "Magenta", "Yellow", "Black"]
                .iter()
                .position(|name| ink.kind == InkKind::Process && ink.name == *name);
            let name = place.map_or(ink.name.as_str(), |at| &"CMYK"[at..=at]);
            let mut text = name.to_string();
            for (mark, pages) in [("+", &ink.above), ("0", &ink.zero), ("?", &ink.unknown)] {
                text.push_str(if on(pages) { mark } else { "" });
            }
            text.push_str(if ink.set.as_ref().is_some_and(on) {
                "*"
            } else {
                ""
            });
            (place.unwrap_or(4), text)
        })
        .collect();
    inks.sort();
    let inks: Vec<String> = inks.into_iter().map(|(_, text)| text).collect();
    inks.join(" ")
}

/// The extent of a type 2 function over 0 to 1, whose ends it reaches; no other function.
pub fn ends(
    _: &Document,
    function: &Value,
    interval: &[[f64; 2]],
    _: &mut Work,
) -> Option<Vec<Option<[f32; 2]>>> {
    assert_eq!(interval, [[0.0, 1.0]]);
    let numbers = |key: &[u8]| -> Option<Vec<f32>> {
        let Object::Array(items) = function.dict()?.get(key)? else {
            return None;
        };
        (items.iter())
            .map(|item| match item {
                Object::Int(number) => Some(*number as f32),
                _ => None,
            })
            .collect()
    };
    let (from, to) = (numbers(b"C0")?, numbers(b"C1")?);
    let pairs = from.into_iter().zip(to);
    Some(pairs.map(|(a, b)| Some([a.min(b), a.max(b)])).collect())
}

/// The white of a space as no ink; that of CalGray leaves something on Black.
pub fn whites(
    _: &Document,
    _: &[u8],
    space: &ColorSpace,
    components: &[f64],
    _: &mut Work,
) -> Option<[bool; 4]> {
    let white: &[f64] = match space {
        ColorSpace::Lab(_) => &[100.0, 0.0, 0.0],
        // Never asked: were it, the row of `/OT` would be told zero.
        ColorSpace::IccBased { .. } => components,
        space => &[1.0; 3][..space.components()],
    };
    assert_eq!(components, white, "only a white is asked");
    Some([true, true, true, !matches!(space, ColorSpace::CalGray(_))])
}

/// A one-page file: the resources named in it are put into object 10, which every stream has.
pub(super) struct File<'a> {
    content: &'a str,
    page: &'a str,
    catalog: &'a str,
    /// The name, the dictionary and the body of each stream.
    streams: Vec<(&'a str, &'a str, &'a str)>,
}

pub(super) const CELL: &str = "/PaintType 1";
pub(super) const BARE: &str = "/PaintType 2";
pub(super) const ISO_GRAY: &str = "/Group <</S /Transparency /I true /CS /DeviceGray>>";
pub(super) const ISO_RGB: &str = "/Group <</S /Transparency /I true /CS /DeviceRGB>>";
pub(super) const ISO_CMYK: &str = "/Group <</S /Transparency /I true /CS /DeviceCMYK>>";
pub(super) const PLAIN: &str = "/Group <</S /Transparency>>";

pub(super) fn file(content: &str) -> File<'_> {
    File {
        content,
        page: "",
        catalog: "",
        streams: Vec::new(),
    }
}

/// A function of one input from `c0` to `c1`.
fn ramp(c0: &str, c1: &str) -> String {
    format!("<</FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1>>")
}

fn axial(space: &str, c0: &str, c1: &str, extra: &str) -> String {
    format!(
        "<</ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Extend [true true]{extra} /Function {}>>",
        ramp(c0, c1)
    )
}

/// The resources by category and name.
fn resources() -> Vec<(&'static str, &'static str, String)> {
    let spot = sep("Spot");
    let white = "/WhitePoint [0.9505 1 1.089]";
    let many: String = (0..32).map(|i| format!("/G{i} ")).collect();
    let mut all: Vec<(&str, &str, String)> = Vec::new();
    for (name, space) in [
        ("S", spot.clone()),
        ("SA", sep("SpotA")),
        ("SB", sep("SpotB")),
        ("SP", sep("SpotP")),
        ("CY", sep("Cyan")),
        ("AL", sep("All")),
        ("NO", sep("None")),
        ("NC", sep("None#00X")),
        ("DN", "[/DeviceN [/Cyan /Spot] /DeviceCMYK 104 0 R]".into()),
        (
            "XN",
            "[/Indexed [/DeviceN [/Cyan /Spot] /DeviceCMYK 104 0 R] 1 <0000FFFF>]".into(),
        ),
        (
            "PD",
            "[/Pattern [/DeviceN [/Cyan /Spot] /DeviceCMYK 104 0 R]]".into(),
        ),
        ("DA", "[/DeviceN [/All /SpotB] /DeviceCMYK 104 0 R]".into()),
        ("DX", format!("[/DeviceN [{many}] /DeviceCMYK 105 0 R]")),
        ("CC", format!("[/CalCMYK <<{white}>>]")),
        ("CG", format!("[/CalGray <<{white}>>]")),
        ("DefaultGray", format!("[/CalGray <<{white}>>]")),
        ("CR", format!("[/CalRGB <<{white}>>]")),
        ("LB", format!("[/Lab <<{white}>>]")),
        ("OU", "[/ICCBased 100 0 R]".into()),
        ("OT", "[/ICCBased 101 0 R]".into()),
        ("OR", "[/ICCBased 102 0 R]".into()),
        ("OH", "[/ICCBased 103 0 R]".into()),
        ("I0", "[/Indexed /DeviceCMYK 1 <0000000000000000>]".into()),
        ("IM", "[/Indexed /DeviceCMYK 1 <0000000000FF0000>]".into()),
        ("IA", "[/Indexed /DeviceCMYK 1 <00FF000000800000>]".into()),
        (
            "I3",
            "[/Indexed /DeviceCMYK 2 <0000000000FF000000000000>]".into(),
        ),
        ("IG", "[/Indexed /DeviceGray 1 <FF>]".into()),
        ("IW", "[/Indexed /DeviceGray 1 <FFFF>]".into()),
        ("IR", "[/Indexed /DeviceRGB 1 <FFFFFFFFFFFF>]".into()),
        ("IS", format!("[/Indexed {spot} 1 <00FF>]")),
        ("IZ", format!("[/Indexed {} 1 106 0 R]", sep("SpotA"))),
        (
            "IO",
            "[/Indexed [/ICCBased 100 0 R] 1 <0000000000FF0000>]".into(),
        ),
        ("PU", "[/Pattern /DeviceCMYK]".into()),
        ("PS", format!("[/Pattern {spot}]")),
    ] {
        all.push(("ColorSpace", name, space));
    }
    for (name, state) in [
        ("OP", "/OP true /op true /OPM 1"),
        ("OF", "/OP true /op false"),
        ("OS", "/OP false /op true"),
        ("OM", "/OPM 0"),
        ("ND", "/BM /Normal"),
        ("MU", "/BM /Multiply"),
        ("DF", "/BM /Difference"),
        ("EX", "/BM /Exclusion"),
        ("HU", "/BM /Hue"),
        ("AR", "/BM [/Normal /Difference]"),
        ("AM", "/BM [/Multiply /Normal]"),
        ("BP", "/UseBlackPtComp /ON"),
        ("SM", "/SMask <</S /Luminosity /G @FM>>"),
    ] {
        all.push(("ExtGState", name, format!("<<{state}>>")));
    }
    let back = " /Background [0 0 1 0]";
    for (sh, pattern, shading) in [
        ("H0", "Q0", axial("/DeviceCMYK", "0 0 0 0", "0 1 0 0", "")),
        ("HB", "QB", axial("/DeviceCMYK", "0 0 0 0", "0 1 0 0", back)),
        (
            "HL",
            "QL",
            axial("/DeviceCMYK", "0 0 0 0", "0 0 0 0", " /Background [0 0 0]"),
        ),
        ("HS", "QS", axial(&spot, "0", "1", "")),
        (
            "HD",
            "QD",
            axial(
                "[/DeviceN [/Cyan /Spot] /DeviceCMYK 104 0 R]",
                "0 0",
                "1 1",
                "",
            ),
        ),
        ("H2", "Q2", axial(&sep("SpotB"), "0", "0", "")),
        (
            "HO",
            "QO",
            axial("[/ICCBased 100 0 R]", "0 0 0 0", "0 1 0 0", ""),
        ),
        (
            "HT",
            "QT",
            axial("[/ICCBased 101 0 R]", "0 0 0 0", "0 1 0 0", ""),
        ),
        (
            "HH",
            "QH",
            axial("[/ICCBased 103 0 R]", "0 0 0 0", "0 1 0 0", ""),
        ),
    ] {
        all.push((
            "Pattern",
            pattern,
            format!("<</PatternType 2 /Shading {shading}>>"),
        ));
        all.push(("Shading", sh, shading));
    }
    all.push((
        "Font",
        "T",
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [0.01 0 0 0.01 0 0] /CharProcs <</a @GL>> /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [100] /Resources 10 0 R>>".into(),
    ));
    all
}

/// The names `text` refers to.
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split('/')
        .skip(1)
        .filter_map(|part| part.split([' ', '\n', '[', ']', '<', '>', '(', ')']).next())
}

impl<'a> File<'a> {
    pub(super) fn page(mut self, extra: &'a str) -> Self {
        self.page = extra;
        self
    }

    pub(super) fn catalog(mut self, extra: &'a str) -> Self {
        self.catalog = extra;
        self
    }

    /// A stream; the first letter of the name is its kind: `F` a form, `C` a pattern cell, `I` an
    /// image, `H` a mesh, `G` a glyph.
    pub(super) fn with(mut self, name: &'a str, dict: &'a str, body: &'a str) -> Self {
        self.streams.push((name, dict, body));
        self
    }

    /// What tells the file from the others.
    pub(super) fn name(&self) -> String {
        format!(
            "{} | {} {} {:?}",
            self.content, self.page, self.catalog, self.streams
        )
    }

    pub(super) fn bytes(&self, output: &[u8], other: &[u8]) -> Vec<u8> {
        let mut text = self.content.to_string();
        for (_, dict, body) in &self.streams {
            text.push_str(&format!(" {dict} {body}"));
        }
        let mut table = resources();
        table.retain(|(_, name, _)| names(&text).any(|used| used == *name));
        for (at, (name, ..)) in self.streams.iter().enumerate() {
            let category = match name.as_bytes().first() {
                Some(b'F' | b'I') => "XObject",
                Some(b'C') => "Pattern",
                Some(b'H') => "Shading",
                _ => continue,
            };
            table.push((category, name, format!("{} 0 R", 20 + at)));
        }
        let mut shared = String::from("<<");
        for category in [
            "ColorSpace",
            "ExtGState",
            "Pattern",
            "Shading",
            "XObject",
            "Font",
        ] {
            let entries: String = (table.iter())
                .filter(|(kind, ..)| *kind == category)
                .map(|(_, name, value)| format!("/{name} {value} "))
                .collect();
            shared.push_str(&format!("/{category} <<{entries}>> "));
        }
        shared.push_str(">>");
        let paint = |text: &str| text.replace('~', " 0 0 100 100 re f ");
        let all = resources();
        let link = |text: &str| {
            let mut text = text.to_string();
            for (_, name, value) in &all {
                text = text.replace(&format!("${name}"), value);
            }
            for (at, (name, ..)) in self.streams.iter().enumerate() {
                text = text.replace(&format!("@{name}"), &format!("{} 0 R", 20 + at));
            }
            text
        };
        let page = format!(" /MediaBox [0 0 100 100] {}", link(self.page));
        let mut doc = Doc::new(vec![
            Page::new(paint(self.content).as_bytes(), "10 0 R").extra(&page),
        ])
        .catalog(&format!(" {}", self.catalog));
        let mut used = format!("{shared} {page} {}", self.catalog);
        doc = doc.obj(10, link(&shared).as_bytes());
        for (at, (name, dict, body)) in self.streams.iter().enumerate() {
            let own = match name.as_bytes().first() {
                Some(b'F') => "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                Some(b'C') => {
                    "/Type /Pattern /PatternType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100"
                }
                Some(b'I') => "/Type /XObject /Subtype /Image /Width 1 /Height 1",
                _ => "",
            };
            let shared = match name.as_bytes().first() {
                Some(b'F' | b'C') if !dict.contains("/Resources") => " /Resources 10 0 R",
                _ => "",
            };
            let dict = link(&format!("{own}{shared} {dict}"));
            used.push_str(&dict);
            doc = doc.obj(20 + at as u32, &stream(&dict, paint(body).as_bytes()));
        }
        let pops = |count: usize| {
            stream(
                &format!(
                    "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                    "0 1 ".repeat(count)
                ),
                format!("{{{}0 0 0 0.5}}", "pop ".repeat(count)).as_bytes(),
            )
        };
        let objects: [(u32, &dyn Fn() -> Vec<u8>); 7] = [
            (100, &|| stream("/N 4", output)),
            (101, &|| stream("/N 4", other)),
            (102, &|| stream("/N 4 /Range [0 1 0 1 0 1 0 1]", output)),
            (103, &|| {
                stream("/N 4 /Range [0.5 1 0.5 1 0.5 1 0.5 1]", output)
            }),
            (104, &|| pops(2)),
            (105, &|| pops(32)),
            (106, &|| stream("", b"\0\0")),
        ];
        for (number, body) in objects {
            if used.contains(&format!("{number} 0 R")) {
                doc = doc.obj(number, &body());
            }
        }
        doc.bytes()
    }

    fn row(self, told: &'static str, output: &[u8], other: &[u8]) -> Row {
        Row {
            name: self.name(),
            bytes: self.bytes(output, other),
            output: true,
            hook: true,
            white: false,
            told,
        }
    }
}

/// The rows of T1: every rule of D2 to D6, one painting or two to a file. `output` and `other`
/// are two CMYK profiles.
pub fn rule_rows(output: &[u8], other: &[u8]) -> Vec<Row> {
    let mut files: Vec<(File<'_>, &'static str)> = Vec::new();
    let mut plain = |content: &'static str, told: &'static str| files.push((file(content), told));

    // D2, the spaces.
    plain("~", "K+*");
    plain("1 0 0 0 k ~", "C+* M0* Y0* K0*");
    plain("-1 2 0 0 k ~", "C0* M+* Y0* K0*");
    plain("/CC cs 1 0 0 0 scn ~", "C+* M0* Y0* K0*");
    plain("0 g ~", "K+*");
    plain("1 g ~", "K0*");
    plain("/S cs 1 scn ~", "Spot+");
    plain("/S cs 0 scn ~", "Spot0");
    plain("/CY cs 0 scn ~", "C0*");
    plain("/NO cs 1 scn ~", "");
    plain("/NC cs 1 scn ~", FOUR);
    plain("/AL cs 1 scn ~", "All+");
    plain("/AL cs 0 scn ~", "All0");
    plain("/DN cs 1 0 scn ~", "C+* Spot0");
    plain("/DN cs 0 1 scn ~", "C0* Spot+");
    plain(
        "/DX cs 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 scn ~",
        "C? M? Y? K? G0? G10? G11? G12? G13? G14? G15? G16? G17? G18? G19? G1? G20? G21? G22? G23? G24? G25? G26? G27? G28? G29? G2? G30? G31? G3? G4? G5? G6? G7? G8? G9?",
    );
    plain("1 1 1 rg ~", FOUR);
    plain("/CG cs 1 scn ~", FOUR);
    plain("/CR cs 1 1 1 scn ~", FOUR);
    plain("/LB cs 100 0 0 scn ~", FOUR);
    // Too few operands: the operator is skipped, and the colour before it paints.
    plain("1 0 0 0 k 0 1 0 k ~", "C+* M0* Y0* K0*");
    // Overprint mode 1.
    plain("/OP gs 0 0 0 1 k ~", "C* M* Y* K+*");
    // D3.3: a spot ink without a plate.
    plain("/DA cs 0 0 scn ~", "C? M? Y? K? All0 SpotB0");

    // D5, an Indexed space: the current colour.
    plain("/I0 cs 1 scn ~", "C0* M0* Y0* K0*");
    plain("/IM cs 0 scn ~", "C0* M?* Y0* K0*");
    plain("/IA cs 0 scn ~", "C0* M+* Y0* K0*");
    plain("/I3 cs 0 scn ~", "C0* M?* Y0* K0*");
    plain("/IG cs 1 scn ~", "K?*");
    plain("/IW cs 1 scn ~", "K0*");
    plain("/IR cs 1 scn ~", FOUR);
    plain("/IS cs 0 scn ~", "Spot?");
    plain("/IZ cs 1 scn ~", "SpotA0");
    // Shadings; `/Background` for a pattern and for `sh`.
    plain("/H0 sh", "C0* M+* Y0* K0*");
    plain("/HB sh", "C0* M+* Y0* K0*");
    plain("/Pattern cs /Q0 scn ~", "C0* M+* Y0* K0*");
    plain("/Pattern cs /QB scn ~", "C0* M+* Y+* K0*");
    // A background without its last component: not known.
    plain("/Pattern cs /QL scn ~", FOUR);
    plain("/HS sh", "Spot+");

    // D6: set, not painted.
    plain("0 0 0 1 k", "C* M* Y* K*");
    plain("0 G", "K*");
    plain("0 0 0 RG", "C* M* Y* K*");
    plain("/DeviceCMYK CS", "C* M* Y* K*");
    plain("/S cs 1 scn", "");
    plain("/CY cs", "C*");
    plain("/DN cs", "C*");
    plain("/AL cs", "");
    plain("/IM cs", "C* M* Y* K*");
    plain("/PU cs", "C* M* Y* K*");
    plain("/Pattern cs /Q0 scn", "C* M* Y* K*");
    plain("/OP gs 0 0 0 0 k ~", "C* M* Y* K*");

    // D3.1, the modes that do not keep white.
    plain("/DF gs /S cs 0 scn ~", "C?* M?* Y?* K?* Spot0");
    plain("/EX gs /S cs 0 scn ~", "C?* M?* Y?* K?* Spot0");
    plain("/HU gs /S cs 0 scn ~", "C?* M?* Y?* K?* Spot0");
    plain("/AR gs /S cs 0 scn ~", "C?* M?* Y?* K?* Spot0");
    plain("/DF gs 1 0 0 0 k ~", "C+* M?* Y?* K?*");
    plain("/EX gs 1 0 0 0 k ~", "C+* M?* Y?* K?*");
    plain("/HU gs 1 0 0 0 k ~", "C+* M?* Y?* K?*");
    plain("/AM gs 1 0 0 0 k ~", "C+* M0* Y0* K0*");

    let image = "q 100 0 0 100 0 0 cm /IX Do Q";
    let own = "1 0 0 0 k ~";
    let mut push = |file: File<'static>, told: &'static str| files.push((file, told));
    push(
        file("/DF gs /FX Do").with("FX", PLAIN, own),
        "C+* M?* Y?* K?*",
    );
    push(
        file("").page("/Annots [<</Type /Annot /Subtype /Stamp /F 4 /Rect [0 0 100 100] /BM /Difference /AP <</N @FX>>>>]").with("FX", "", own),
        "C+* M?* Y?* K?*",
    );
    push(
        file("/DF gs /Pattern cs /CK scn ~").with("CK", CELL, own),
        "C+* M?* Y?* K?*",
    );

    // Patterns with a cell.
    push(
        file("/Pattern cs /CK scn ~").with("CK", CELL, own),
        "C+* M0* Y0* K0*",
    );
    push(
        file("/PU cs 0 1 0 0 /CU scn ~").with("CU", BARE, "~"),
        "C0* M+* Y0* K0*",
    );
    push(file("/PS cs 0 /CU scn ~").with("CU", BARE, "~"), "Spot0");

    // Images: samples tell nothing, whatever `/Decode`; a table tells what it holds.
    for (dict, body, told) in [
        (
            "/BitsPerComponent 8 /ColorSpace /DeviceCMYK",
            "\0\0\0\0",
            FOUR,
        ),
        (
            "/BitsPerComponent 8 /ColorSpace /DeviceCMYK /Decode [0 0 0 0 0 0 0 0]",
            "\0\0\0\0",
            FOUR,
        ),
        ("/BitsPerComponent 8 /ColorSpace /DeviceGray", "\0", "K?*"),
        (
            "/BitsPerComponent 1 /ColorSpace $IM",
            "\0",
            "C0* M?* Y0* K0*",
        ),
        (
            "/BitsPerComponent 1 /ColorSpace $IO",
            "\0",
            "C0* M?* Y0* K0*",
        ),
        (
            "/BitsPerComponent 1 /ColorSpace $I3",
            "\0",
            "C0* M?* Y0* K0*",
        ),
        ("/BitsPerComponent 1 /ColorSpace $IG", "\0", "K?*"),
        (
            "/BitsPerComponent 1 /ColorSpace $IA",
            "\0",
            "C0* M+* Y0* K0*",
        ),
        ("/BitsPerComponent 1 /ImageMask true", "\0", "K+*"),
    ] {
        push(file(image).with("IX", dict, body), told);
    }

    // Meshes: the `/Decode` pair, or the function over that of the parameter.
    push(
        file("/HX sh").with(
            "HX",
            "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 200 0 200 0 0 0 1 0 0 0 0]",
            "\0\0\0\0\0\0\0\0\x7f\0\0\x7f\0\0\0\0\x7f\0\0\0\0",
        ),
        "C0* M?* Y0* K0*",
    );
    push(
        file("/HX sh").with(
            "HX",
            "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 200 0 200 0 1] /Function <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
            "\0\0\0\0\0\x7f\0\x7f\0\0\x7f\0",
        ),
        "C0* M?* Y0* K0*",
    );

    // D6: a `d1` glyph under the initial colour does not set its `rg`; a soft mask sets nothing.
    push(
        file("BT /T 100 Tf (a) Tj ET").with("GL", "", "100 0 0 0 100 100 d1 1 0 0 rg ~"),
        "K+*",
    );
    // The procedure of a Type 3 glyph in `Tr 3` sets and does not paint, as for `plates`.
    push(
        file("BT /T 100 Tf 3 Tr (a) Tj ET").with("GL", "", "100 0 d0 /DN cs 1 1 scn ~"),
        "C*",
    );
    push(
        file("/SM gs ~").with(
            "FM",
            "/Group <</S /Transparency /CS /DeviceRGB>>",
            "1 0 0 rg ~",
        ),
        "K+*",
    );

    // D3.2: the group of the page.
    for (page, cmyk, cyan, spot) in [
        (
            "/Group <</S /Transparency /CS /DeviceCMYK>>",
            "C+* M0* Y0* K0*",
            "C+*",
            "Spot+",
        ),
        (
            "/Group <</S /Transparency /CS /DeviceGray>>",
            "C0* M0* Y0* K?*",
            "C0* K?*",
            "K? Spot+",
        ),
        (
            "/Group <</S /Transparency /CS /DeviceRGB>>",
            FOUR,
            FOUR,
            "C? M? Y? K? Spot+",
        ),
        ("/Group <</CS /DeviceRGB>>", FOUR, FOUR, "C? M? Y? K? Spot+"),
        (
            "/Group <</S /Transparency /ColorSpace /DeviceRGB>>",
            FOUR,
            FOUR,
            "C? M? Y? K? Spot+",
        ),
    ] {
        push(file(own).page(page), cmyk);
        push(file("/CY cs 1 scn ~").page(page), cyan);
        push(file("/S cs 1 scn ~").page(page), spot);
    }
    push(
        file("1 0 0 0 k ~ % /DefaultGray").page("/Group <</S /Transparency /CS /DeviceGray>>"),
        FOUR,
    );

    // The group of a form.
    let not_isolated = "/Group <</S /Transparency /CS /DeviceRGB>>";
    for (group, told) in [
        (not_isolated, "C+* M0* Y0* K0*"),
        ("/Group <</S /Transparency /I true>>", "C+* M0* Y0* K0*"),
        (ISO_CMYK, "C+* M0* Y0* K0*"),
        (ISO_GRAY, "C0* M0* Y0* K?*"),
        (ISO_RGB, FOUR),
        (
            "/Group <</S /Transparency /I true /CS [/ICCBased 100 0 R]>>",
            "C+* M0* Y0* K0*",
        ),
        (
            "/Group <</S /Transparency /I true /CS [/ICCBased 101 0 R]>>",
            FOUR,
        ),
    ] {
        push(file("/FX Do").with("FX", group, own), told);
    }
    // Overprint mode 1 holds in a group that is not isolated.
    push(
        file("/FX Do").with("FX", not_isolated, "/OP gs 0 0 0 1 k ~"),
        "C* M* Y* K+*",
    );
    for (outer, inner, told) in [
        (ISO_RGB, ISO_GRAY, FOUR),
        (ISO_GRAY, ISO_RGB, "C0* M0* Y0* K?*"),
    ] {
        push(
            file("/FY Do")
                .with("FX", inner, own)
                .with("FY", outer, "/FX Do"),
            told,
        );
    }
    push(
        file("/Pattern cs /CK scn ~")
            .with("CK", CELL, "/FX Do")
            .with("FX", ISO_RGB, own),
        FOUR,
    );
    push(
        file("BT /T 100 Tf (a) Tj ET")
            .with("GL", "", "100 0 d0 /FX Do")
            .with("FX", ISO_RGB, own),
        FOUR,
    );
    // A mode inside a DeviceGray group is gray; the one the group is composed with is not.
    push(
        file("/FX Do").with("FX", ISO_GRAY, "/DF gs 1 0 0 0 k ~"),
        "C0* M0* Y0* K?*",
    );
    push(file("/DF gs /FX Do").with("FX", ISO_GRAY, own), FOUR);

    // The output profile, in a file whose intents name another profile first, none, or it second.
    const FIRST: &str = "/OutputIntents [<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 101 0 R>>]";
    const SECOND: &str = "/OutputIntents [<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 101 0 R>> <</Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (Y) /DestOutputProfile 100 0 R>>]";
    for catalog in [FIRST, "", SECOND] {
        push(
            file("/OU cs 1 0 0 0 scn ~").catalog(catalog),
            "C+* M0* Y0* K0*",
        );
        push(
            file("1 0 0 0 k ~ /OP gs /OU cs 0 0 0 1 scn ~").catalog(catalog),
            "C+* M0* Y0* K+*",
        );
        push(
            file("/FX Do")
                .with(
                    "FX",
                    "/Group <</S /Transparency /I true /CS [/ICCBased 100 0 R]>>",
                    own,
                )
                .catalog(catalog),
            "C+* M0* Y0* K0*",
        );
        push(file("/OT cs 1 0 0 0 scn ~").catalog(catalog), FOUR);
        // `painted` leaves out what overprint mode 1 does by the first intent; the plates do not.
        push(file("/OP gs /OT cs 0 0 0 1 scn ~").catalog(catalog), FOUR);
    }
    push(file("/HO sh"), "C0* M+* Y0* K0*");
    push(file("/HT sh"), FOUR);
    // `/Range`: a value is clamped to it, so one above 0 makes ink of a zero.
    push(file("/OR cs 0 0 0 0 scn ~"), "C0* M0* Y0* K0*");
    push(file("/OH cs 0 0 0 0 scn ~"), FOUR);
    push(file("/HH sh"), FOUR);

    let mut rows: Vec<Row> = (files.into_iter())
        .map(|(file, told)| file.row(told, output, other))
        .collect();
    // Without the field, and without the hook.
    for (content, told, with_output, with_hook) in [
        ("/OU cs 1 0 0 0 scn ~", FOUR, false, true),
        ("/OP gs /OU cs 0 0 0 1 scn ~", FOUR, false, true),
        ("/H0 sh", FOUR, true, false),
    ] {
        let mut row = file(content).row(told, output, other);
        row.name
            .push_str(&format!(" output {with_output} hook {with_hook}"));
        (row.output, row.hook) = (with_output, with_hook);
        rows.push(row);
    }
    // G1: the white of a converted space under the initial intent and `/UseBlackPtComp`.
    let empty = "C0* M0* Y0* K0*";
    for (content, told) in [
        ("1 1 1 rg ~", empty),
        ("/CR cs 1 1 1 scn ~", empty),
        ("/LB cs 100 0 0 scn ~", empty),
        ("/OT cs 0 0 0 0 scn ~", FOUR),
        ("/CG cs 1 scn ~", "C0* M0* Y0* K?*"),
        ("0.999 1 1 rg ~", FOUR),
        ("1 1 1 rg /Perceptual ri ~", FOUR),
        ("1 1 1 rg /BP gs ~", FOUR),
    ] {
        rows.push(file(content).row(told, output, other).with_white());
    }
    rows
}

/// The rows of T2: one region under a value and then under another.
pub fn repeat_rows(output: &[u8], other: &[u8]) -> Vec<Row> {
    let own = "1 0 0 0 k ~";
    let inherit = "~";
    let mut files: Vec<(File<'static>, &'static str)> = Vec::new();
    let mut push = |file: File<'static>, told: &'static str| files.push((file, told));
    let magenta = "C0* M+* Y0* K0*";

    push(
        file("0 0 0 0 k /FX Do 0 1 0 0 k /FX Do").with("FX", "", inherit),
        magenta,
    );
    push(
        file("0 0 0 0 K /FX Do 0 1 0 0 K /FX Do").with("FX", "", "20 w 20 20 50 50 re S"),
        magenta,
    );
    push(
        file("0 0 0 0 k /FY Do 0 1 0 0 k /FY Do")
            .with("FX", "", inherit)
            .with("FY", "", "/FX Do"),
        magenta,
    );
    push(
        file("0 0 0 0 k BT /T 100 Tf (a) Tj ET 0 1 0 0 k BT /T 100 Tf (a) Tj ET").with(
            "GL",
            "",
            "100 0 0 0 100 100 d1 ~",
        ),
        magenta,
    );
    push(
        file("/PU cs 0 0 0 0 /CU scn ~ 0 1 0 0 /CU scn ~").with("CU", BARE, inherit),
        magenta,
    );
    // A cell that paints with the colour of its start, and a form that inherits such a pattern.
    push(
        file("0 0 0 0 k /FY Do 0 1 0 0 k /FY Do")
            .with("CX", CELL, inherit)
            .with("FY", "", "/Pattern cs /CX scn ~"),
        magenta,
    );
    push(
        file("0 0 0 0 k /FY Do 0 1 0 0 k /FY Do")
            .with("CX", CELL, inherit)
            .with("FX", "", inherit)
            .with("FY", "", "/Pattern cs /CX scn /FX Do"),
        magenta,
    );
    push(
        file("/PU cs 0 0 0 0 /CU scn /FX Do 0 1 0 0 /CU scn /FX Do")
            .with("CU", BARE, inherit)
            .with("FX", "", inherit),
        magenta,
    );
    // Two Indexed spaces, one index, a table of zeros and one with Magenta.
    push(
        file("/I0 cs 1 scn /FX Do /IM cs 1 scn /FX Do").with("FX", "", inherit),
        "C0* M?* Y0* K0*",
    );

    // The modes.
    let mode = "C+* M?* Y?* K?*";
    push(file("/FX Do /DF gs /FX Do").with("FX", "", own), mode);
    push(
        file("/FY Do /DF gs /FY Do")
            .with("CK", CELL, own)
            .with("FY", "", "/Pattern cs /CK scn ~"),
        mode,
    );
    push(
        file("/FY Do /DF gs /FY Do")
            .with("FX", "", own)
            .with("FY", PLAIN, "/FX Do"),
        mode,
    );
    push(
        file("0 0 0 0 k ~ /DF gs /FX Do /FY Do")
            .with("FX", "", "/ND gs 1 0 0 0 k ~")
            .with("FY", PLAIN, "/FX Do"),
        mode,
    );

    // The inherited colours are zero: the black that a page begins with has bits of its own
    // outside, beside the place.
    for (content, told) in [
        ("0 0 0 0 k 0 0 0 0 K /FG Do /FX Do", "C+* M0* Y0* K?*"),
        ("0 0 0 0 k 0 0 0 0 K /FX Do /FG Do", "C+* M0* Y0* K?*"),
        ("0 0 0 0 k 0 0 0 0 K /FX Do /FR Do", mode),
        ("0 0 0 0 k 0 0 0 0 K /FR Do /FX Do", mode),
        ("0 0 0 0 k 0 0 0 0 K /FG Do /FR Do", FOUR),
        ("0 0 0 0 k 0 0 0 0 K /FR Do /FG Do", FOUR),
    ] {
        push(
            file(content)
                .with("FX", "", own)
                .with("FG", ISO_GRAY, "/FX Do")
                .with("FR", ISO_RGB, "/FX Do"),
            told,
        );
    }
    // The space of the form's own group comes from the stream that calls it.
    const CAL: &str = "/Resources <</ColorSpace <</DefaultGray [/CalGray <</WhitePoint [0.9505 1 1.089]>>]>> /XObject <</FX @FX>>>>";
    const ICC: &str =
        "/Resources <</ColorSpace <</DefaultCMYK [/ICCBased 101 0 R]>> /XObject <</FX @FX>>>>";
    for content in [
        "0 0 0 0 k 0 0 0 0 K /FX Do /FY Do",
        "0 0 0 0 k 0 0 0 0 K /FY Do /FX Do",
    ] {
        push(
            file(content)
                .with("FX", ISO_GRAY, own)
                .with("FY", CAL, "/FX Do"),
            FOUR,
        );
        push(
            file(content)
                .with("FX", ISO_CMYK, "0 g ~")
                .with("FY", ICC, "/FX Do"),
            "C?* M?* Y?* K+*",
        );
    }
    push(file("/FX Do /DF gs /FX Do").with("FX", ISO_GRAY, own), FOUR);
    push(
        file("0 0 0 0 k /FX Do 1 0 0 0 k /FG Do /FX Do")
            .with("FX", "", inherit)
            .with("FG", ISO_GRAY, "/FX Do"),
        "C+* M0* Y0* K?*",
    );
    let mut rows: Vec<Row> = (files.into_iter())
        .map(|(file, told)| file.row(told, output, other))
        .collect();
    rows.push(links_row(output, other));
    let under = file("/OP gs 0 0 0 1 k /FX Do 1 0 0 0 k /FX Do").with("FX", "", inherit);
    rows.push(under.row("C+* M* Y* K+*", output, other));
    // G1: what a white depends on is in the word of a state too.
    for (content, form) in [
        ("1 1 1 rg /FX Do 1 0 0 rg /FX Do", inherit),
        ("/FX Do /Perceptual ri /FX Do", "1 1 1 rg ~"),
        ("/FX Do /BP gs /FX Do", "1 1 1 rg ~"),
        (
            "q /Perceptual ri /FX Do Q /BP gs /FX Do",
            "/RelativeColorimetric ri 1 1 1 rg ~",
        ),
        (
            "/Perceptual ri 1 1 1 rg /FX Do 1 0 0 rg /FX Do",
            "/RelativeColorimetric ri ~",
        ),
    ] {
        let file = file(content).with("FX", "", form);
        rows.push(file.row(FOUR, output, other).with_white());
    }
    rows
}

//
//
//
fn links_row(output: &[u8], other: &[u8]) -> Row {
    let outer = "/Pattern cs /CA scn /Pattern CS /CQ SCN";
    let (x, y) = (format!("{outer} /FA Do"), format!("{outer} /FB Do"));
    file("/SB cs 1 scn /FX Do /FY Do")
        .with("FX", "", &x)
        .with("FY", "", &y)
        .with("FA", "", "/Pattern cs /CP scn /Pattern CS /CQ SCN /FG Do")
        .with("FB", "", "/Pattern cs /CP scn /FG Do")
        .with("FG", "", "20 w 20 20 50 50 re S")
        .with("CA", CELL, "/SA cs 1 scn ~")
        .with("CP", CELL, "/SP cs 1 scn ~")
        .with("CQ", CELL, "~")
        .row("SpotA+ SpotB+", output, other)
}

/// T6: an ink through a function, one through a second function, one through a table in a stream,
/// and a colour in the output profile, in this order; the last three paint nothing but zeros.
pub fn budget_file(output: &[u8]) -> Vec<u8> {
    file("/HS sh /H2 sh /IZ cs 0 scn ~ /OU cs 0 0 0 0 scn ~").bytes(output, output)
}

/// Black through `count` images, each with a table of its own over DeviceGray, all white: 256 bytes
/// to look at for each.
pub fn tables_file(count: usize) -> Vec<u8> {
    let table = "FF".repeat(256);
    let image =
        format!("q 9 0 0 9 0 0 cm BI /W 1 /H 1 /BPC 8 /CS [/I /G 255 <{table}>] ID \0\nEI Q ");
    file(&image.repeat(count)).bytes(&[], &[])
}

/// A shading whose array of functions does not fit its space: `count` for four components.
pub fn array_file(count: usize) -> Vec<u8> {
    let functions = format!("{} ", ramp("0", "0")).repeat(count);
    let resources = format!(
        "<</Shading <</Sh <</ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function [{functions}]>>>>>>"
    );
    Doc::one(b"/Sh sh", &resources).bytes()
}

/// A DeviceN of 40 names, more than the plates take, and a shading in it: `painting` `count`
/// times under layer A.
pub fn wide_file(count: usize, painting: &str) -> Vec<u8> {
    let names: String = (0..40).map(|at| format!("/W{at} ")).collect();
    let content = format!("/W cs /OC /MA BDC {}EMC", painting.repeat(count));
    let function = format!(
        "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
        "0 1 ".repeat(40)
    );
    let program = format!("{{{} 0 0 0 0}}", "pop ".repeat(40));
    let resources = format!(
        "<</ColorSpace <</W [/DeviceN [{names}] /DeviceCMYK 101 0 R]>> /Shading <</Sh <</ShadingType 2 /ColorSpace /W /Coords [0 0 1 0]>>>> /Properties <</MA 100 0 R>>>>"
    );
    Doc::one(content.as_bytes(), &resources)
        .catalog(" /OCProperties <</OCGs [100 0 R] /D <<>>>>")
        .obj(100, b"<</Type /OCG /Name (A)>>")
        .obj(101, &stream(&function, program.as_bytes()))
        .bytes()
}

/// `count` forms that paint in one space of 2,000 names, each with an alternate `/X` of its own,
/// so that each has the space parsed anew. `indexed`: the names are the
/// `/Colorants` of the base of an Indexed space, all of whose entries are 0; else those of a DeviceN.
/// `tail`: the end of every name.
pub fn alternating_file(count: usize, indexed: bool, tail: &str) -> Vec<u8> {
    alternating_then(count, indexed, tail, "", "")
}

/// [`alternating_file`] whose page goes on with the content `then`; `/LN` is a DeviceN of LastA and
/// LastB, `/LS` a Separation LastC, and `spaces` are further colour spaces of the page.
pub fn alternating_then(
    count: usize,
    indexed: bool,
    tail: &str,
    then: &str,
    spaces: &str,
) -> Vec<u8> {
    const NAMES: usize = 2000;
    let (space, body) = match indexed {
        true => {
            let colorants: String = (0..NAMES)
                .map(|at| format!("/W{at}{tail} 101 0 R "))
                .collect();
            let base = format!("[/DeviceN [/A] /X 102 0 R <</Colorants <<{colorants}>>>>]");
            (
                format!("[/Indexed {base} 0 <00>]"),
                "/W cs 0 sc 0 0 9 9 re f",
            )
        }
        false => {
            let names: String = (0..NAMES).map(|at| format!("/W{at}{tail} ")).collect();
            (
                format!("[/DeviceN [{names}] /X 102 0 R]"),
                "/W cs 0 0 9 9 re f",
            )
        }
    };
    let names: String = (0..count)
        .map(|at| format!("/F{at} {} 0 R ", 200 + at))
        .collect();
    let content: String = (0..count).map(|at| format!("/F{at} Do ")).collect();
    let content = content + then;
    let resources = format!(
        "<</XObject <<{names}>> /ColorSpace <</LN [/DeviceN [/LastA /LastB] /DeviceCMYK 102 0 R] /LS [/Separation /LastC /DeviceCMYK 102 0 R] {spaces}>>>>"
    );
    let tint = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";
    let mut doc = Doc::one(content.as_bytes(), &resources)
        .obj(100, space.as_bytes())
        .obj(101, b"[/Separation /Z /DeviceCMYK 102 0 R]")
        .obj(102, tint.as_bytes());
    let number = |at: usize| u32::try_from(200 + at).expect("a number");
    for at in 0..count {
        // The alternates stand above the forms.
        let alternate = number(count + at);
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources <</ColorSpace <</W 100 0 R /X {alternate} 0 R>>>>"
        );
        doc = doc
            .obj(number(at), &stream(&dict, body.as_bytes()))
            .obj(alternate, b"[/DeviceCMYK]");
    }
    doc.bytes()
}

/// A form of 1,000 operators under `count` CMYK colours, the first of them all zeros.
pub fn colours_file(count: usize) -> Vec<u8> {
    let body = "0 0 1 1 re f ".repeat(500);
    let content: String = (0..count)
        .map(|at| {
            let digit = |place: usize| at / place % 10;
            format!(
                "0.{} 0.{} 0.{} 0.{} k /FX Do ",
                digit(1),
                digit(10),
                digit(100),
                digit(1000)
            )
        })
        .collect();
    file(&content).with("FX", "", &body).bytes(&[], &[])
}

/// A chain of 8 forms: each sets a pattern whose cell begins with the colours of its start, and
/// calls the next under 4 stroke colours.
pub fn chain_file() -> Vec<u8> {
    const NAMES: [&str; 8] = ["F0", "F1", "F2", "F3", "F4", "F5", "F6", "F7"];
    let next: Vec<String> = (NAMES.iter().skip(1))
        .map(|name| {
            let calls: String = ["1 0 0 0", "0 1 0 0", "0 0 1 0", "0 0 0 1"]
                .iter()
                .map(|colour| format!("{colour} K /{name} Do "))
                .collect();
            format!("/Pattern cs /CX scn {calls}")
        })
        .collect();
    let bodies = next
        .iter()
        .map(String::as_str)
        .chain(["20 w 20 20 50 50 re S ~"]);
    let mut chain = file("0 0 0 0 K /F0 Do").with("CX", CELL, "~");
    for (name, body) in NAMES.into_iter().zip(bodies) {
        chain = chain.with(name, "", body);
    }
    chain.bytes(&[], &[])
}

/// T3: ink `Spot` zero under layer A (0), above under B (1), not known outside; two forms that
/// their own `/OC` D (2, off) hides paint `Hid` by two definitions and `Else`, which page 2 prints.
pub fn layers_file() -> Vec<u8> {
    let other = sep("Hid").replace("[0 1 0 0]", "[1 0 0 0]");
    let spaces = format!(
        "<</S {} /IS [/Indexed {} 1 <00FF>] /E {}>>",
        sep("Spot"),
        sep("Spot"),
        sep("Else")
    );
    let hidden = |space: &str, body: &str| {
        super::form(
            body.as_bytes(),
            &format!("<</ColorSpace <</H {space} /E {}>>>>", sep("Else")),
            " /OC 102 0 R",
        )
    };
    let resources = format!(
        "<</ColorSpace {spaces} /Properties <</MA 100 0 R /MB 101 0 R>> /XObject <</FA 110 0 R /FB 111 0 R>>>>"
    );
    let page = |content: &[u8]| Page::new(content, &resources).extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![
        page(b"/S cs /OC /MA BDC 0 scn 0 0 9 9 re f EMC /OC /MB BDC 1 scn 0 0 9 9 re f EMC /IS cs 0 scn 0 0 9 9 re f /FA Do /FB Do"),
        page(b"/E cs 1 scn 0 0 9 9 re f"),
    ])
    .catalog(" /OCProperties <</OCGs [100 0 R 101 0 R 102 0 R] /D <</OFF [102 0 R]>>>>")
    .obj(100, b"<</Type /OCG /Name (A)>>")
    .obj(101, b"<</Type /OCG /Name (B)>>")
    .obj(102, b"<</Type /OCG /Name (D)>>")
    .obj(110, &hidden(&sep("Hid"), "/H cs 1 scn 0 0 9 9 re f 0 1 0 0 k"))
    .obj(
        111,
        &hidden(&other, "/H cs 1 scn 0 0 9 9 re f /E cs 1 scn 0 0 9 9 re f"),
    )
    .bytes()
}

/// A form painted under two colours, and one nested in it, by matrices that are no whole numbers.
pub fn nested_file() -> Vec<u8> {
    file("q 0.3 0.1 -0.2 0.7 3.3 1.1 cm 0 0 0 0 k /FX Do Q q 1.7 0.13 0.4 0.9 5.7 2.3 cm 0 1 0 0 k /FX Do Q")
        .with("FX", "", "q 0.37 0.11 0.19 1.3 0.7 0.1 cm /FY Do Q")
        .with("FY", "/Matrix [0.9 0.03 0.07 1.1 0.3 0.9]", "~")
        .bytes(&[], &[])
}
