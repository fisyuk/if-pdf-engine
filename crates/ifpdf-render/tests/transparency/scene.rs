//! Transparency scenes → PDF: the same §15 notation as the `ifpdf-blend` model
//! (`ifpdf_blend::scene::parse`), and its own extensions of the A3 families (RGB, ICCBased,
//! Indexed, `/TR` of types 0, 3, 4, images: step 5). A 10 × 10 pt tile, the operation is 8 × 8 pt,
//! the first page operation is a white 1 × 1 pt fill outside the tile, `ExtGState /ca 0.999` in the
//! resources (the compositor is switched on, §1), unless said otherwise.
//!

use ifpdf_blend::scene::{self, ColorKind, Item as BItem, Transfer};

/// Colour: device bytes (b → b/255 with 6 digits, as `lib.byte_value`).
#[derive(Clone, Debug)]
pub enum Col {
    Cmyk([u8; 4]),
    /// DeviceN [C M Y K SpotA SpotB].
    N([u8; 6]),
    SepA(u8),
    SepB(u8),
    Gray(u8),
    Rgb([u8; 3]),
    /// ICCBased sRGB (`/CSI`).
    Icc([u8; 3]),
    /// Indexed DeviceCMYK, 4 entries (`/CSX`): the index and the table.
    Indexed(u8),
    /// CalRGB (`/CSC`, white point D65).
    CalRgb([u8; 3]),
    /// Lab (`/CSL`, D50, `/Range [-100 100 -100 100]`): L, a, b as numbers.
    Lab([i16; 3]),
}

#[derive(Clone, Debug, Default)]
pub struct Fill {
    pub ca: Option<String>,
    pub ais: bool,
    pub op: bool,
    pub opm: Option<u8>,
    pub mode: Option<String>,
    /// The `/BM` array as is (`[/Foo /Multiply]`).
    pub mode_array: Option<String>,
    pub out: bool,
    /// `ExtGState` entries beyond the others (`/SA false` for text with a stroke in a glyph, step
    /// 5v).
    pub extra: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Group {
    pub isolated: bool,
    pub knockout: bool,
    pub ca: Option<String>,
    pub ais: bool,
    pub mode: Option<String>,
    pub cs: Option<String>,
    /// The `/S` key of the group dictionary; `None` is `/Transparency`.
    pub subtype: Option<String>,
    /// The `/Matrix` of the form (A6: degenerate matrices).
    pub matrix: Option<String>,
    /// `/BBox` instead of the tile frame (A6: empty frames).
    pub bbox: Option<String>,
}

/// The mask `/TR`.
#[derive(Clone, Copy, Debug, Default)]
pub enum Tr {
    #[default]
    None,
    Identity,
    /// Type 2, N 2.
    Square,
    /// Type 2, C0 1 C1 0.
    Invert,
    /// Type 0: 5 samples of 8 bits.
    Sampled,
    /// Type 3: two power halves.
    Stitched,
    /// Type 4: `{ dup mul }`.
    Calculator,
}

#[derive(Clone, Debug, Default)]
pub struct Mask {
    pub alpha: bool,
    pub bc: Vec<String>,
    pub tr: Tr,
    pub out: bool,
    pub cs: Option<String>,
    /// A mask form without `/Group` (a broken input: gs ignores the mask).
    pub no_group: bool,
    /// The `/S` of the mask group: `None` is `/Transparency`, `Some("-")` is without `/S`.
    pub group_subtype: Option<String>,
    /// `/ColorSpace` instead of `/CS` in the mask group.
    pub color_space_key: bool,
    /// Entries of the same `ExtGState` as `/SMask` (`/SM 0.2`, `/RI /Perceptual`).
    ///
    pub extra: Option<String>,
}

/// The image space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImgSpace {
    Gray,
    Rgb,
    Cmyk,
    /// `[/Separation /SpotA /DeviceCMYK …]`, as `/CSA`.
    SepA,
    /// ICCBased sRGB.
    Icc,
    /// Indexed DeviceCMYK, 4 entries, as `/CSX`.
    Indexed,
    /// `[/DeviceN [/SpotA /SpotB] /DeviceCMYK …]` (images in a mask).
    ///
    SpotsAb,
}

impl ImgSpace {
    pub fn components(self) -> usize {
        match self {
            ImgSpace::Gray | ImgSpace::SepA | ImgSpace::Indexed => 1,
            ImgSpace::SpotsAb => 2,
            ImgSpace::Rgb | ImgSpace::Icc => 3,
            ImgSpace::Cmyk => 4,
        }
    }
}

/// The image's own mask `/SMask` (DeviceGray).
#[derive(Clone, Debug, Default)]
pub struct Smask {
    pub width: u32,
    pub height: u32,
    pub bits: u8,
    pub data: Vec<u8>,
    /// `/Matte` as is (`[0 0 0 0]`).
    pub matte: Option<String>,
    pub decode: Option<String>,
    /// Dictionary keys beyond the others (`/ImageMask false`).
    pub extra: Option<String>,
}

/// An image (step 5): the unit square is the 8 × 8 pt operation of the tile, if `cm` is not given.
#[derive(Clone, Debug, Default)]
pub struct Img {
    /// `None` is `/ImageMask true` with the colour `stencil`.
    pub space: Option<ImgSpace>,
    pub stencil: Option<Col>,
    pub width: u32,
    pub height: u32,
    pub bits: u8,
    pub data: Vec<u8>,
    pub smask: Option<Smask>,
    /// `/Mask` as a stream: 1 bit: width, height, data.
    pub mask: Option<(u32, u32, Vec<u8>)>,
    /// `/Mask` as an array, as is.
    pub color_key: Option<String>,
    pub decode: Option<String>,
    pub interpolate: bool,
    /// The matrix after the shift to the operation corner (`8 0 0 8 0 0` by default).
    pub cm: Option<String>,
    /// A clip before `Do` (coordinates from the operation corner): `0 0 4 8 re`.
    pub clip: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Fill(Col, Fill),
    Group(Vec<Item>, Group),
    Mask(Vec<Item>, Mask),
    NoMask,
    Image(Box<Img>, Fill),
    /// Text with the colour `Col` (step 5b).
    Text(Box<Text>, Col, Fill),
    /// A path with a stroke (step 5v).
    Stroke(Box<Stroke>),
    /// A shading (step 5g): `sh` under a clip by a path, or a path fill with a shading pattern.
    Shade(Box<Shading>, Fill),
    /// `gs` without `q` with an `ExtGState` body as is: it acts on the following operations (step
    /// 6, M6 (a), (b)).
    State(String),
    /// Operators as is, without `q` (step 6: a colour before `gs` with a mask, a fill without a
    /// colour in the mask, a stroke with a pattern).
    Raw(String),
}

/// The scene shading (step 5g): the coordinates are from the operation corner, for a pattern the
/// `/Matrix` of the corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shade {
    /// Axial K 100 % → K 100 % (solid).
    FlatK,
    /// Axial K 0 → 100 % from left to right over the operation.
    RampK,
    /// Axial C 0 → 100 %.
    RampC,
    /// Radial M 100 % at the centre → 0 at radius 4.
    RadialM,
    /// Axial Separation SpotB 0 → 100 %.
    RampB,
    /// Axial Separation SpotB 100 % → 100 %.
    FlatB,
    /// Axial ICCBased sRGB (the set profile) red → blue; in the resources only for the scenes that
    /// have it (the former A3 inputs do not change).
    RampIcc,
    /// Axial DeviceCMYK `[0 0 0 0]` → `[1 0.5 0 0.3]`; like `RampIcc` only for the scenes that
    /// have it (and the others below).
    RampCmyk,
    /// Axial DeviceGray 0 → 1 (G2).
    RampGray,
    /// Axial DeviceRGB red → blue (G3).
    RampRgb,
    /// Axial Separation SpotB 0 → 1, alternate DeviceCMYK with the tint `[0 0 t² 0]` (G7).
    RampB2,
    /// `RampC` without extension (`/Extend [false false]`) with `/Background [0 0 1 0]` (the
    /// background is only for a pattern, ISO 32000-1 §8.7.4.3).
    RampCBackground,
    /// `RampC` with `/BBox [3 2 7 6]` (smaller than the operation clip; item 5).
    RampCBBox,
    /// Axial DeviceCMYK `[0 0 0 0]` → `[0.6 0 0 0.6]`: the kink `C + K = 1` of the mask CMYK table
    /// near t ≈ 0.83.
    KneeCmyk,
    /// Axial ICCBased RGB with a foreign profile (`WideGamutCompat-v4.icc`, the `ifpdf-color`
    /// fixture) red → blue (M3).
    RampIccWide,
    /// Axial ICCBased CMYK (`ISOcoated_v2_bas.ICC` of the set) as `KneeCmyk` (M3).
    RampIccCmyk,
    /// Axial DeviceGray, a stitching function: 0 → 0.7 on [0; 0.4], 0.7 → 1 on [0.4; 1] (M4).
    StitchedGray,
    /// Axial Separation SpotB 0 → 1, alternate DeviceCMYK with the tint `[0 0 0 t²]` (M8).
    RampB3,
}

impl Shade {
    /// The kinds 'only for their scenes' (the resources of the former A3 scenes do not change).
    pub const OWN: [Shade; 12] = [
        Shade::RampIcc,
        Shade::RampCmyk,
        Shade::RampGray,
        Shade::RampRgb,
        Shade::RampB2,
        Shade::RampCBackground,
        Shade::RampCBBox,
        Shade::KneeCmyk,
        Shade::RampIccWide,
        Shade::RampIccCmyk,
        Shade::StitchedGray,
        Shade::RampB3,
    ];

    pub const ALL: [Shade; 6] = [
        Shade::FlatK,
        Shade::RampK,
        Shade::RampC,
        Shade::RadialM,
        Shade::RampB,
        Shade::FlatB,
    ];

    fn name(self) -> &'static str {
        match self {
            Shade::FlatK => "FlatK",
            Shade::RampK => "RampK",
            Shade::RampC => "RampC",
            Shade::RadialM => "RadialM",
            Shade::RampB => "RampB",
            Shade::FlatB => "FlatB",
            Shade::RampIcc => "RampIcc",
            Shade::RampCmyk => "RampCmyk",
            Shade::RampGray => "RampGray",
            Shade::RampRgb => "RampRgb",
            Shade::RampB2 => "RampB2",
            Shade::RampCBackground => "RampCBackground",
            Shade::RampCBBox => "RampCBBox",
            Shade::KneeCmyk => "KneeCmyk",
            Shade::RampIccWide => "RampIccWide",
            Shade::RampIccCmyk => "RampIccCmyk",
            Shade::StitchedGray => "StitchedGray",
            Shade::RampB3 => "RampB3",
        }
    }

    fn dict(self) -> String {
        let cmyk = |c0: &str, c1: &str| {
            format!(
                "/ColorSpace /DeviceCMYK /Function << /FunctionType 2 /Domain [0 1] /C0 [{c0}] \
                 /C1 [{c1}] /N 1 >>"
            )
        };
        let spot = |c0: &str| {
            format!(
                "/ColorSpace [/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [{c0}] /C1 [1] /N 1 >>"
            )
        };
        let axial = "/ShadingType 2 /Coords [1 0 9 0] /Extend [true true]";
        match self {
            Shade::FlatK => format!("<< {axial} {} >>", cmyk("0 0 0 1", "0 0 0 1")),
            Shade::RampK => format!("<< {axial} {} >>", cmyk("0 0 0 0", "0 0 0 1")),
            Shade::RampC => format!("<< {axial} {} >>", cmyk("0 0 0 0", "1 0 0 0")),
            Shade::RadialM => format!(
                "<< /ShadingType 3 /Coords [5 5 0 5 5 4] /Extend [false true] {} >>",
                cmyk("0 1 0 0", "0 0 0 0")
            ),
            Shade::RampB => format!("<< {axial} {} >>", spot("0")),
            Shade::FlatB => format!("<< {axial} {} >>", spot("1")),
            Shade::RampIcc => format!(
                "<< {axial} /ColorSpace [/ICCBased {{icc}} 0 R] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
            ),
            Shade::RampCmyk => format!("<< {axial} {} >>", cmyk("0 0 0 0", "1 0.5 0 0.3")),
            Shade::RampGray => format!(
                "<< {axial} /ColorSpace /DeviceGray /Function << /FunctionType 2 /Domain [0 1] \
                 /C0 [0] /C1 [1] /N 1 >> >>"
            ),
            Shade::RampRgb => format!(
                "<< {axial} /ColorSpace /DeviceRGB /Function << /FunctionType 2 /Domain [0 1] \
                 /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
            ),
            Shade::RampCBackground => format!(
                "<< /ShadingType 2 /Coords [3 0 7 0] /Extend [false false] \
                 /Background [0 0 1 0] {} >>",
                cmyk("0 0 0 0", "1 0 0 0")
            ),
            Shade::RampCBBox => format!(
                "<< {axial} /BBox [3 2 7 6] {} >>",
                cmyk("0 0 0 0", "1 0 0 0")
            ),
            Shade::RampB2 => format!(
                "<< {axial} /ColorSpace [/Separation /SpotB /DeviceCMYK << /FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 2 >>] /Function << \
                 /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>"
            ),
            Shade::KneeCmyk => format!("<< {axial} {} >>", cmyk("0 0 0 0", "0.6 0 0 0.6")),
            Shade::RampIccWide => format!(
                "<< {axial} /ColorSpace [/ICCBased {{wide}} 0 R] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
            ),
            Shade::RampIccCmyk => format!(
                "<< {axial} /ColorSpace [/ICCBased {{icc_cmyk}} 0 R] /Function << \
                 /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.6 0 0 0.6] /N 1 >> >>"
            ),
            Shade::StitchedGray => format!(
                "<< {axial} /ColorSpace /DeviceGray /Function << /FunctionType 3 \
                 /Domain [0 1] /Bounds [0.4] /Encode [0 1 0 1] /Functions [\
                 << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.7] /N 1 >> \
                 << /FunctionType 2 /Domain [0 1] /C0 [0.7] /C1 [1] /N 1 >>] >> >>"
            ),
            Shade::RampB3 => format!(
                "<< {axial} /ColorSpace [/Separation /SpotB /DeviceCMYK << /FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 2 >>] /Function << \
                 /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>"
            ),
        }
    }
}

/// A shading as an operation: a path (from the operation corner; `1 1 8 8 re` by default): the clip
/// of `sh` or a pattern fill; `stroke` is the stroke operators for `B` with a pattern fill.
#[derive(Clone, Debug)]
pub struct Shading {
    pub shade: Shade,
    pub pattern: bool,
    pub path: Option<String>,
    pub stroke: Option<String>,
}

/// A stroke (step 5v): a path from the tile corner, the operator (`S`, `B`, `b*` …), the stroke
/// colour, the fill colour (`B`, `b`), the line parameters (`2 w 0 J …`) and the `ExtGState` body
/// (`/CA 0.5 /OP true`; empty means no `gs`).
#[derive(Clone, Debug)]
pub struct Stroke {
    pub path: String,
    pub op: String,
    pub color: Col,
    pub fill: Option<Col>,
    pub line: String,
    pub gs: String,
}

/// The font of the scene text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Face {
    /// Type 3 `/T3`, FontMatrix 0.001: `a` is a square 700 with `d1`, width 400 (two `a` overlap);
    /// `b` is two strips 500 × 700 with an overlap in one glyph, `d1`; `c` is a square 700 with
    /// `d0`, width 400.
    #[default]
    Square,
    /// Liberation Sans 2.1.5 (TrueType, `/FontFile2`), WinAnsi, widths from the program.
    Sans,
    /// The Type 1 fixture of `ifpdf-font` `t1-dagger.pfb` (`/FontFile`): `A` is 0x41.
    Type1,
    /// Type 3 `/TN`, FontMatrix 0.001: `d` (`d0`, width 400) calls a form with `/Group`, inside it
    /// `BT /TS 700 Tf (H) Tj ET` (a nested `BT…ET`); `e` (`d0`) is two strips 500 × 700 with an
    /// overlap; `i` (`d0`) is a gray 2 × 2 image on a square 700 (item 5); `g` (`d1`, width 1000)
    /// is a form with `/Group`, inside two overlapping strips with `ca` 0.5; `m` (`d1`) is `gs`
    /// with a soft mask (the left half closed), then the same strips (item 9); `n` (`d1`) and `o`
    /// (`d0`) are the same mask and one strip 900 × 700.
    Nested,
    /// Type 3 `/TO`, FontMatrix 0.001, width 1000 (step 5v): `a` (`d1`) is a strip `f` 400 × 1000
    /// and a vertical `S` of thickness 150 at x = 600 (a stroke in a glyph is part of the glyph,
    /// measurement Z1–Z3); `b` is the same with `d0`.
    Stroked,
    /// Type 3 `/TL`, FontMatrix 0.001, width 1000: a slanted triangle `f` and a slanted stroke
    /// `S` of thickness 60 in the stroke colour; `a` is `d1`, `b` is `d0`.
    ///
    Slanted,
    /// Type 3 `/TU`, FontMatrix 0.001, width 1000: inside the glyph is its own Liberation Sans text
    /// 'H' 700 with a stroke `40 w`: `a` is `d1`, `1 Tr`; `b` is `d1`, `2 Tr` (gs skips the colours
    /// in `d1` with a complaint: there are none); `c` is `d0`, `1 Tr`, a K stroke.
    ///
    Outlined,
}

/// `BT…ET` at the operation corner: the shows are one `Tj` each (a PDF string without parentheses).
#[derive(Clone, Debug)]
pub struct Text {
    pub face: Face,
    pub shows: Vec<String>,
    /// Font size, pt.
    pub size: u32,
    /// `Tr`.
    pub render: u8,
    /// `/TK` in the `ExtGState` of the show; `None` is not set (true).
    pub tk: Option<bool>,
    /// `Tm` instead of `Td` to the operation corner (`a b c d e f Tm`, page coordinates).
    pub tm: Option<String>,
    /// After `ET`, under a text clip (`Tr` 4–7): a fill of the operation with this colour.
    pub clip_fill: Option<Col>,
    /// Operators before `BT` (width, dash, stroke colour: `0.6 w 0 0 0 1 K`).
    pub stroke: Option<String>,
}

impl Default for Text {
    fn default() -> Self {
        Text {
            face: Face::Square,
            shows: vec!["a".into()],
            size: 8,
            render: 0,
            tk: None,
            tm: None,
            clip_fill: None,
            stroke: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub knockout: bool,
    pub cs: Option<String>,
    pub gfirst: bool,
    /// The `/S` key of the page group; `None` is `/Transparency`.
    pub subtype: Option<String>,
    /// `/ColorSpace` instead of `/CS`.
    pub color_space_key: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub page: Option<Page>,
    pub items: Vec<Item>,
    /// The feature `/ca 0.999` in the resources (§1); without it only what is in the scene.
    pub enabler: bool,
    /// Page `ExtGState` entries beyond the scene (the family VK).
    pub extra_gstates: String,
    /// Page `/XObject` entries beyond the scene: (name, object body).
    pub extra_xobjects: Vec<(String, Vec<u8>)>,
    /// Objects beyond the scene; in `extra_resources` and `extra_page` `{k}` is the number of the
    /// k-th.
    pub extra_objects: Vec<Vec<u8>>,
    /// Page resource categories beyond the scene (`/Pattern << … >>`, `/Font << … >>`).
    pub extra_resources: String,
    /// Page dictionary keys beyond the scene (`/Annots [...]`).
    pub extra_page: String,
    /// Catalog keys beyond the scene (`/OCProperties << … >>`).
    pub extra_catalog: String,
    /// The page size, pt; `None` is a tile by two (`TILE` × 2·`TILE`).
    pub size: Option<(u32, u32)>,
    /// Page `/ColorSpace` entries beyond the scene (`{k}` is the number of the k-th of
    /// `extra_objects`; an unused spot colourant of the O1 twin, a DeviceN of the O4 twin).
    ///
    pub extra_spaces: String,
}

pub const TILE: u32 = 10;

/// A scene from the notation of §15.
pub fn parse(text: &str) -> Scene {
    let parsed = scene::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
    Scene {
        page: parsed.page.map(|p| Page {
            knockout: p.knockout,
            cs: p.cs,
            gfirst: p.gfirst,
            ..Page::default()
        }),
        items: parsed.items.iter().map(item).collect(),
        enabler: true,
        ..Scene::default()
    }
}

fn number(v: f32) -> String {
    format!("{v}")
}

fn item(it: &BItem) -> Item {
    match it {
        BItem::Fill(c, p) => {
            let col = match c.kind {
                ColorKind::Cmyk => Col::Cmyk([c.v[0], c.v[1], c.v[2], c.v[3]]),
                ColorKind::DeviceN => Col::N([c.v[0], c.v[1], c.v[2], c.v[3], c.v[4], c.v[5]]),
                ColorKind::SepA => Col::SepA(c.v[0]),
                ColorKind::SepB => Col::SepB(c.v[0]),
                ColorKind::Gray => Col::Gray(c.v[0]),
            };
            Item::Fill(
                col,
                Fill {
                    ca: p.ca.map(number),
                    ais: p.ais,
                    op: p.op,
                    opm: p.op.then_some(p.opm),
                    mode: p.mode.as_ref().map(|m| m.0.clone()),
                    mode_array: None,
                    out: p.out,
                    extra: None,
                },
            )
        }
        BItem::Group(items, p) => Item::Group(
            items.iter().map(item).collect(),
            Group {
                isolated: p.isolated,
                knockout: p.knockout,
                ca: p.ca.map(number),
                ais: p.ais,
                mode: p.mode.as_ref().map(|m| m.0.clone()),
                cs: p.cs.clone(),
                subtype: None,
                matrix: None,
                bbox: None,
            },
        ),
        BItem::Mask(items, p) => Item::Mask(
            items.iter().map(item).collect(),
            Mask {
                alpha: p.alpha,
                bc: p.bc.iter().map(|v| number(*v)).collect(),
                tr: match p.tr {
                    Transfer::None => Tr::None,
                    Transfer::Identity => Tr::Identity,
                    Transfer::Square => Tr::Square,
                    Transfer::Invert => Tr::Invert,
                },
                out: p.out,
                cs: p.cs.clone(),
                no_group: false,
                group_subtype: None,
                color_space_key: false,
                extra: None,
            },
        ),
        BItem::NoMask => Item::NoMask,
    }
}

fn byte(b: u8) -> String {
    let s = format!("{:.6}", f64::from(b) / 255.0);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() { "0".into() } else { s }
}

fn bytes(v: &[u8]) -> String {
    v.iter().map(|&b| byte(b)).collect::<Vec<_>>().join(" ")
}

const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
/// A foreign RGB profile (CC0, a fixture of `ifpdf-color`, origin in `src/testing.rs`).
const WIDE: &[u8] = include_bytes!("../../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
/// The CMYK profile of the set (only for scenes with `RampIccCmyk`).
const ISOCOATED: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// The objects of the file: 1 is the catalog, 2 the tree, 3 the page, then in order.
struct Doc {
    objects: Vec<Option<Vec<u8>>>,
}

impl Doc {
    fn reserve(&mut self) -> usize {
        self.objects.push(None);
        self.objects.len()
    }

    fn set(&mut self, n: usize, body: Vec<u8>) {
        self.objects[n - 1] = Some(body);
    }

    fn obj(&mut self, body: impl Into<Vec<u8>>) -> usize {
        let n = self.reserve();
        self.set(n, body.into());
        n
    }

    fn stream(&mut self, dict: &str, data: &[u8]) -> usize {
        let n = self.reserve();
        self.set_stream(n, dict, data);
        n
    }

    fn set_stream(&mut self, n: usize, dict: &str, data: &[u8]) {
        let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        self.set(n, out);
    }

    fn build(self) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend_from_slice(body.as_deref().unwrap_or(b"null"));
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", self.objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

struct Builder {
    doc: Doc,
    gstates: Vec<(String, String)>,
    gs_num: usize,
    cs_num: usize,
    forms: usize,
    transfer: [Option<usize>; 7],
    images: usize,
    /// The `/CSA` function and the sRGB profile: by the first image that needs them.
    ta: Option<usize>,
    icc: Option<usize>,
    /// The `/Font` dictionary: only for scenes with text (the inputs of earlier scenes do not
    /// change).
    fonts: Option<usize>,
    /// Fonts: Type 3 and Liberation Sans, by the first text that needs them.
    square: Option<usize>,
    sans: Option<usize>,
    type1: Option<usize>,
    nested: Option<usize>,
    stroked: Option<usize>,
    slanted: Option<usize>,
    outlined: Option<usize>,
    /// The `/Shading` and `/Pattern` dictionaries: only for scenes with shading.
    shadings: Option<(usize, usize)>,
}

impl Builder {
    fn gstate(&mut self, body: &str, unique: bool) -> String {
        if !unique && let Some((name, _)) = self.gstates.iter().find(|(_, b)| b == body) {
            return name.clone();
        }
        let name = format!("E{}", self.gstates.len());
        self.gstates.push((name.clone(), body.to_string()));
        name
    }

    fn resources(&self, xobjects: &[(String, usize)]) -> String {
        let xo: Vec<String> = xobjects
            .iter()
            .map(|(n, o)| format!("/{n} {o} 0 R"))
            .collect();
        let mut fonts = self
            .fonts
            .map(|n| format!(" /Font {n} 0 R"))
            .unwrap_or_default();
        if let Some((sh, pat)) = self.shadings {
            fonts.push_str(&format!(" /Shading {sh} 0 R /Pattern {pat} 0 R"));
        }
        format!(
            "<< /ExtGState {} 0 R /ColorSpace {} 0 R /XObject << {} >>{fonts} >>",
            self.gs_num,
            self.cs_num,
            xo.join(" ")
        )
    }

    /// The font name in `/Font`; the object comes with the first text.
    fn font(&mut self, face: Face) -> &'static str {
        match face {
            Face::Square => {
                if self.square.is_none() {
                    let mut glyph = |body: &str| self.doc.stream("", body.as_bytes());
                    let a = glyph("700 0 0 0 700 700 d1 0 0 700 700 re f");
                    let b = glyph("700 0 0 0 700 700 d1 0 0 500 700 re f 200 0 500 700 re f");
                    let c = glyph("400 0 d0 0 0 700 700 re f");
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                             /FontMatrix [0.001 0 0 0.001 0 0] \
                             /CharProcs << /a {a} 0 R /b {b} 0 R /c {c} 0 R >> \
                             /Encoding << /Type /Encoding /Differences [97 /a /b /c] >> \
                             /FirstChar 97 /LastChar 99 /Widths [400 700 400] /Resources << >> >>"
                        )
                        .into_bytes(),
                    );
                    self.square = Some(n);
                }
                "T3"
            }
            Face::Sans => {
                if self.sans.is_none() {
                    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");
                    let program = std::fs::read(&path).expect("Liberation Sans");
                    let file = self
                        .doc
                        .stream(&format!("/Length1 {}", program.len()), &program);
                    let descriptor = self.doc.obj(
                        format!(
                            "<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 \
                             /FontBBox [-543 -303 1301 980] /ItalicAngle 0 /Ascent 905 \
                             /Descent -212 /CapHeight 729 /StemV 80 /FontFile2 {file} 0 R >>"
                        )
                        .into_bytes(),
                    );
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans \
                             /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >>"
                        )
                        .into_bytes(),
                    );
                    self.sans = Some(n);
                }
                "TS"
            }
            Face::Type1 => {
                if self.type1.is_none() {
                    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../ifpdf-font/tests/fixtures/t1-dagger.pfb");
                    let pfb = std::fs::read(&path).expect("t1-dagger.pfb");
                    // PFB: segments 0x80, type, length (LE); the body follows one after another,
                    // the lengths are Length1–3.
                    let (mut body, mut lengths, mut at) = (Vec::new(), Vec::new(), 0);
                    while at + 6 <= pfb.len() && pfb[at] == 0x80 && pfb[at + 1] != 3 {
                        let n = u32::from_le_bytes([
                            pfb[at + 2],
                            pfb[at + 3],
                            pfb[at + 4],
                            pfb[at + 5],
                        ]) as usize;
                        body.extend_from_slice(&pfb[at + 6..at + 6 + n]);
                        lengths.push(n);
                        at += 6 + n;
                    }
                    let length = |i: usize| lengths.get(i).copied().unwrap_or(0);
                    let file = self.doc.stream(
                        &format!(
                            "/Length1 {} /Length2 {} /Length3 {}",
                            length(0),
                            length(1),
                            length(2)
                        ),
                        &body,
                    );
                    let descriptor = self.doc.obj(
                        format!(
                            "<< /Type /FontDescriptor /FontName /Dagger /Flags 32 \
                             /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 900 \
                             /Descent -200 /CapHeight 700 /StemV 80 /FontFile {file} 0 R >>"
                        )
                        .into_bytes(),
                    );
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /Type1 /BaseFont /Dagger \
                             /FontDescriptor {descriptor} 0 R >>"
                        )
                        .into_bytes(),
                    );
                    self.type1 = Some(n);
                }
                "T1"
            }
            Face::Nested => {
                if self.nested.is_none() {
                    self.font(Face::Sans);
                    let sans = self.sans.expect("Liberation Sans");
                    let form = self.doc.stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] \
                             /Group << /S /Transparency >> \
                             /Resources << /Font << /TS {sans} 0 R >> >>"
                        ),
                        b"BT /TS 700 Tf 0 0 Td (H) Tj ET",
                    );
                    let d = self.doc.stream("", b"400 0 d0 /G Do");
                    let e = self
                        .doc
                        .stream("", b"400 0 d0 0 0 500 700 re f 200 0 500 700 re f");
                    let mut image =
                        b"400 0 d0 q 700 0 0 700 0 0 cm BI /W 2 /H 2 /CS /G /BPC 8 ID ".to_vec();
                    image.extend_from_slice(&[0x30, 0x90, 0xd0, 0x60]);
                    image.extend_from_slice(b" EI Q");
                    let i = self.doc.stream("", &image);
                    let bars = "0 0 600 700 re f 300 0 600 700 re f";
                    let group = self.doc.stream(
                        "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] \
                         /Group << /S /Transparency >> \
                         /Resources << /ExtGState << /A << /ca 0.5 >> >> >>",
                        format!("/A gs {bars}").as_bytes(),
                    );
                    let g = self.doc.stream("", b"1000 0 0 0 1000 1000 d1 /H Do");
                    let mask = self.doc.stream(
                        "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] \
                         /Group << /S /Transparency /CS /DeviceGray >>",
                        b"0 0 500 1000 re f",
                    );
                    let m = self.doc.stream(
                        "",
                        format!("1000 0 0 0 1000 1000 d1 /SM gs {bars}").as_bytes(),
                    );
                    let one = "/SM gs 0 0 900 700 re f";
                    let n1 = self
                        .doc
                        .stream("", format!("1000 0 0 0 1000 1000 d1 {one}").as_bytes());
                    let o = self.doc.stream("", format!("1000 0 d0 {one}").as_bytes());
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                             /FontMatrix [0.001 0 0 0.001 0 0] \
                             /CharProcs << /d {d} 0 R /e {e} 0 R /g {g} 0 R /i {i} 0 R \
                             /m {m} 0 R /n {n1} 0 R /o {o} 0 R >> \
                             /Encoding << /Type /Encoding \
                             /Differences [100 /d /e 103 /g 105 /i 109 /m /n /o] >> \
                             /FirstChar 100 /LastChar 111 \
                             /Widths [400 400 0 1000 0 400 0 0 0 1000 1000 1000] \
                             /Resources << /XObject << /G {form} 0 R /H {group} 0 R >> \
                             /ExtGState << /SM << /SMask << /S /Luminosity /G {mask} 0 R \
                             /BC [1] >> >> >> >> >>"
                        )
                        .into_bytes(),
                    );
                    self.nested = Some(n);
                }
                "TN"
            }
            Face::Stroked => {
                if self.stroked.is_none() {
                    let body = "0 0 400 1000 re f 150 w 600 0 m 600 1000 l S";
                    let a = self
                        .doc
                        .stream("", format!("1000 0 0 0 1000 1000 d1 {body}").as_bytes());
                    let b = self.doc.stream("", format!("1000 0 d0 {body}").as_bytes());
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                             /FontMatrix [0.001 0 0 0.001 0 0] \
                             /CharProcs << /a {a} 0 R /b {b} 0 R >> \
                             /Encoding << /Type /Encoding /Differences [97 /a /b] >> \
                             /FirstChar 97 /LastChar 98 /Widths [1000 1000] /Resources << >> >>"
                        )
                        .into_bytes(),
                    );
                    self.stroked = Some(n);
                }
                "TO"
            }
            Face::Slanted => {
                if self.slanted.is_none() {
                    let body = "100 50 m 900 350 l 350 950 l h f 60 w 50 950 m 950 80 l S";
                    let a = self
                        .doc
                        .stream("", format!("1000 0 0 0 1000 1000 d1 {body}").as_bytes());
                    let b = self.doc.stream("", format!("1000 0 d0 {body}").as_bytes());
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                             /FontMatrix [0.001 0 0 0.001 0 0] \
                             /CharProcs << /a {a} 0 R /b {b} 0 R >> \
                             /Encoding << /Type /Encoding /Differences [97 /a /b] >> \
                             /FirstChar 97 /LastChar 98 /Widths [1000 1000] /Resources << >> >>"
                        )
                        .into_bytes(),
                    );
                    self.slanted = Some(n);
                }
                "TL"
            }
            Face::Outlined => {
                if self.outlined.is_none() {
                    self.font(Face::Sans);
                    let sans = self.sans.expect("Liberation Sans");
                    let text = |head: &str, render: u8| {
                        format!("{head} 40 w BT /TS 700 Tf {render} Tr 120 120 Td (H) Tj ET")
                    };
                    let d1 = "1000 0 0 0 1000 1000 d1";
                    let a = self.doc.stream("", text(d1, 1).as_bytes());
                    let b = self.doc.stream("", text(d1, 2).as_bytes());
                    let c = self
                        .doc
                        .stream("", text("1000 0 d0 0 0 0 1 K", 1).as_bytes());
                    let n = self.doc.obj(
                        format!(
                            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                             /FontMatrix [0.001 0 0 0.001 0 0] \
                             /CharProcs << /a {a} 0 R /b {b} 0 R /c {c} 0 R >> \
                             /Encoding << /Type /Encoding /Differences [97 /a /b /c] >> \
                             /FirstChar 97 /LastChar 99 /Widths [1000 1000 1000] \
                             /Resources << /Font << /TS {sans} 0 R >> >> >>"
                        )
                        .into_bytes(),
                    );
                    self.outlined = Some(n);
                }
                "TU"
            }
        }
    }

    fn color_op(c: &Col) -> String {
        match c {
            Col::Cmyk(v) => format!("{} k", bytes(v)),
            Col::N(v) => format!("/CSN cs {} scn", bytes(v)),
            Col::SepA(t) => format!("/CSA cs {} scn", byte(*t)),
            Col::SepB(t) => format!("/CSB cs {} scn", byte(*t)),
            Col::Gray(g) => format!("{} g", byte(*g)),
            Col::Rgb(v) => format!("{} rg", bytes(v)),
            Col::Icc(v) => format!("/CSI cs {} scn", bytes(v)),
            Col::Indexed(i) => format!("/CSX cs {i} sc"),
            Col::CalRgb(v) => format!("/CSC cs {} scn", bytes(v)),
            Col::Lab([l, a, b]) => format!("/CSL cs {l} {a} {b} scn"),
        }
    }

    /// The stroke colour: stroke operators of the same space.
    fn stroke_color_op(c: &Col) -> String {
        match c {
            Col::Cmyk(v) => format!("{} K", bytes(v)),
            Col::N(v) => format!("/CSN CS {} SCN", bytes(v)),
            Col::SepA(t) => format!("/CSA CS {} SCN", byte(*t)),
            Col::SepB(t) => format!("/CSB CS {} SCN", byte(*t)),
            Col::Gray(g) => format!("{} G", byte(*g)),
            Col::Rgb(v) => format!("{} RG", bytes(v)),
            Col::Icc(v) => format!("/CSI CS {} SCN", bytes(v)),
            Col::Indexed(i) => format!("/CSX CS {i} SC"),
            Col::CalRgb(v) => format!("/CSC CS {} SCN", bytes(v)),
            Col::Lab([l, a, b]) => format!("/CSL CS {l} {a} {b} SCN"),
        }
    }

    fn fill_gs(p: &Fill) -> String {
        let mut parts = Vec::new();
        if let Some(ca) = &p.ca {
            parts.push(format!("/ca {ca}"));
        }
        if p.ais {
            parts.push("/AIS true".into());
        }
        if p.op {
            parts.push("/op true /OP true".into());
        }
        if let Some(opm) = p.opm {
            parts.push(format!("/OPM {opm}"));
        }
        if let Some(mode) = &p.mode {
            parts.push(format!("/BM /{mode}"));
        }
        if let Some(array) = &p.mode_array {
            parts.push(format!("/BM {array}"));
        }
        if let Some(extra) = &p.extra {
            parts.push(extra.clone());
        }
        parts.join(" ")
    }

    fn items(
        &mut self,
        items: &[Item],
        x: u32,
        y: u32,
        children: &mut Vec<(String, usize)>,
    ) -> String {
        let mut out = Vec::new();
        for it in items {
            match it {
                Item::Fill(c, p) => {
                    let g = Self::fill_gs(p);
                    let pre = if g.is_empty() {
                        String::new()
                    } else {
                        format!("/{} gs ", self.gstate(&g, false))
                    };
                    let r = if p.out {
                        format!("{} {} 2 2 re", x + 1, y + 1)
                    } else {
                        format!("{} {} 8 8 re", x + 1, y + 1)
                    };
                    out.push(format!("q {pre}{} {r} f Q", Self::color_op(c)));
                }
                Item::Group(inner, p) => {
                    let (name, num) = self.form(inner, p, x, y);
                    children.push((name.clone(), num));
                    let mut parts = Vec::new();
                    if let Some(ca) = &p.ca {
                        parts.push(format!("/ca {ca}"));
                    }
                    if p.ais {
                        parts.push("/AIS true".into());
                    }
                    if let Some(mode) = &p.mode {
                        parts.push(format!("/BM /{mode}"));
                    }
                    let g = parts.join(" ");
                    let pre = if g.is_empty() {
                        String::new()
                    } else {
                        format!("/{} gs ", self.gstate(&g, false))
                    };
                    out.push(format!("q {pre}/{name} Do Q"));
                }
                Item::Mask(inner, p) => {
                    let name = self.mask(inner, p, x, y);
                    out.push(format!("/{name} gs"));
                }
                Item::NoMask => {
                    let name = self.gstate("/SMask /None", false);
                    out.push(format!("/{name} gs"));
                }
                Item::State(body) => {
                    let name = self.gstate(body, false);
                    out.push(format!("/{name} gs"));
                }
                Item::Raw(ops) => out.push(ops.clone()),
                Item::Text(text, col, p) => {
                    let mut g = Self::fill_gs(p);
                    if let Some(tk) = text.tk {
                        if !g.is_empty() {
                            g.push(' ');
                        }
                        g.push_str(&format!("/TK {tk}"));
                    }
                    let pre = if g.is_empty() {
                        String::new()
                    } else {
                        format!("/{} gs ", self.gstate(&g, false))
                    };
                    let font = self.font(text.face);
                    let shows: Vec<String> =
                        text.shows.iter().map(|t| format!("({t}) Tj")).collect();
                    let clip = text
                        .clip_fill
                        .as_ref()
                        .map(|c| format!(" {} {} {} 8 8 re f", Self::color_op(c), x + 1, y + 1))
                        .unwrap_or_default();
                    let place = text
                        .tm
                        .clone()
                        .unwrap_or_else(|| format!("{} {} Td", x + 1, y + 1));
                    let stroke = text
                        .stroke
                        .as_ref()
                        .map(|s| format!("{s} "))
                        .unwrap_or_default();
                    out.push(format!(
                        "q {pre}{stroke}{} BT /{font} {} Tf {} Tr {place} {} ET{clip} Q",
                        Self::color_op(col),
                        text.size,
                        text.render,
                        shows.join(" ")
                    ));
                }
                Item::Stroke(st) => {
                    let pre = if st.gs.is_empty() {
                        String::new()
                    } else {
                        format!("/{} gs ", self.gstate(&st.gs, false))
                    };
                    let fill = st
                        .fill
                        .as_ref()
                        .map(|c| format!("{} ", Self::color_op(c)))
                        .unwrap_or_default();
                    out.push(format!(
                        "q {pre}1 0 0 1 {x} {y} cm {} {fill}{} {} {} Q",
                        st.line,
                        Self::stroke_color_op(&st.color),
                        st.path,
                        st.op
                    ));
                }
                Item::Shade(sh, p) => {
                    let g = Self::fill_gs(p);
                    let pre = if g.is_empty() {
                        String::new()
                    } else {
                        format!("/{} gs ", self.gstate(&g, false))
                    };
                    let path = sh.path.clone().unwrap_or_else(|| "1 1 8 8 re".into());
                    let name = sh.shade.name();
                    let paint = if sh.pattern {
                        match &sh.stroke {
                            Some(stroke) => format!("{stroke} /Pattern cs /P{name} scn {path} B"),
                            None => format!("/Pattern cs /P{name} scn {path} f"),
                        }
                    } else {
                        format!("{path} W n /S{name} sh")
                    };
                    out.push(format!("q {pre}1 0 0 1 {x} {y} cm {paint} Q"));
                }
                Item::Image(img, p) => {
                    let num = self.image(img);
                    self.images += 1;
                    let name = format!("Im{}", self.images);
                    children.push((name.clone(), num));
                    let g = Self::fill_gs(p);
                    let pre = if g.is_empty() {
                        String::new()
                    } else {
                        format!("/{} gs ", self.gstate(&g, false))
                    };
                    let color = img
                        .stencil
                        .as_ref()
                        .map(|c| format!("{} ", Self::color_op(c)))
                        .unwrap_or_default();
                    let clip = img
                        .clip
                        .as_ref()
                        .map(|c| format!("{c} W n "))
                        .unwrap_or_default();
                    let cm = img.cm.as_deref().unwrap_or("8 0 0 8 0 0");
                    out.push(format!(
                        "q {pre}{color}1 0 0 1 {} {} cm {clip}{cm} cm /{name} Do Q",
                        x + 1,
                        y + 1
                    ));
                }
            }
        }
        out.join("\n")
    }

    fn ta(&mut self) -> usize {
        match self.ta {
            Some(n) => n,
            None => {
                let n = self.doc.stream(
                    "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{0 exch 0 exch 0}",
                );
                self.ta = Some(n);
                n
            }
        }
    }

    fn icc(&mut self) -> usize {
        match self.icc {
            Some(n) => n,
            None => {
                let n = self.doc.stream("/N 3", SRGB);
                self.icc = Some(n);
                n
            }
        }
    }

    fn image(&mut self, img: &Img) -> usize {
        let mut dict = format!(
            "/Type /XObject /Subtype /Image /Width {} /Height {}",
            img.width, img.height
        );
        match img.space {
            None => dict.push_str(" /ImageMask true /BitsPerComponent 1"),
            Some(space) => {
                let cs = match space {
                    ImgSpace::Gray => "/DeviceGray".to_string(),
                    ImgSpace::Rgb => "/DeviceRGB".to_string(),
                    ImgSpace::Cmyk => "/DeviceCMYK".to_string(),
                    ImgSpace::SepA => {
                        format!("[/Separation /SpotA /DeviceCMYK {} 0 R]", self.ta())
                    }
                    ImgSpace::Icc => format!("[/ICCBased {} 0 R]", self.icc()),
                    ImgSpace::Indexed => {
                        "[/Indexed /DeviceCMYK 3 <00000000 00ff0000 ff800000 0000ff40>]".into()
                    }
                    ImgSpace::SpotsAb => {
                        let tint = self.doc.stream(
                            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                            b"{0 3 1 roll 0}",
                        );
                        format!("[/DeviceN [/SpotA /SpotB] /DeviceCMYK {tint} 0 R]")
                    }
                };
                dict.push_str(&format!(" /ColorSpace {cs} /BitsPerComponent {}", img.bits));
            }
        }
        if let Some(sm) = &img.smask {
            let mut d = format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray \
                 /BitsPerComponent {}",
                sm.width, sm.height, sm.bits
            );
            if let Some(m) = &sm.matte {
                d.push_str(&format!(" /Matte {m}"));
            }
            if let Some(decode) = &sm.decode {
                d.push_str(&format!(" /Decode {decode}"));
            }
            if let Some(extra) = &sm.extra {
                d.push_str(&format!(" {extra}"));
            }
            let n = self.doc.stream(&d, &sm.data);
            dict.push_str(&format!(" /SMask {n} 0 R"));
        }
        if let Some((w, h, data)) = &img.mask {
            let n = self.doc.stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ImageMask true \
                     /BitsPerComponent 1"
                ),
                data,
            );
            dict.push_str(&format!(" /Mask {n} 0 R"));
        }
        if let Some(key) = &img.color_key {
            dict.push_str(&format!(" /Mask {key}"));
        }
        if let Some(decode) = &img.decode {
            dict.push_str(&format!(" /Decode {decode}"));
        }
        if img.interpolate {
            dict.push_str(" /Interpolate true");
        }
        self.doc.stream(&dict, &img.data)
    }

    fn form(&mut self, items: &[Item], p: &Group, x: u32, y: u32) -> (String, usize) {
        self.forms += 1;
        let name = format!("F{}", self.forms);
        let num = self.doc.reserve();
        let mut children = Vec::new();
        let content = self.items(items, x, y, &mut children);
        let mut grp = format!("/S /{}", p.subtype.as_deref().unwrap_or("Transparency"));
        if p.isolated {
            grp.push_str(" /I true");
        }
        if p.knockout {
            grp.push_str(" /K true");
        }
        if let Some(cs) = &p.cs {
            grp.push_str(&format!(" /CS {cs}"));
        }
        let res = self.resources(&children);
        let bbox = p
            .bbox
            .clone()
            .unwrap_or_else(|| format!("[{x} {y} {} {}]", x + TILE, y + TILE));
        let matrix = p
            .matrix
            .as_ref()
            .map(|m| format!(" /Matrix {m}"))
            .unwrap_or_default();
        self.doc.set_stream(
            num,
            &format!(
                "/Type /XObject /Subtype /Form /BBox {bbox}{matrix} /Group << {grp} >> /Resources {res}"
            ),
            content.as_bytes(),
        );
        (name, num)
    }

    fn transfer(&mut self, tr: Tr) -> Option<String> {
        let index = tr as usize;
        let body: Vec<u8> = match tr {
            Tr::None => return None,
            Tr::Identity => return Some("/Identity".into()),
            Tr::Square => b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>".to_vec(),
            Tr::Invert => b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_vec(),
            Tr::Sampled => {
                let mut s = b"<< /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [5] \
                    /BitsPerSample 8 /Length 5 >>\nstream\n"
                    .to_vec();
                s.extend_from_slice(&[0, 20, 90, 200, 255]);
                s.extend_from_slice(b"\nendstream");
                s
            }
            Tr::Stitched => b"<< /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] \
                /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.3] /N 1 >> \
                << /FunctionType 2 /Domain [0 1] /C0 [0.6] /C1 [1] /N 1 >>] >>"
                .to_vec(),
            Tr::Calculator => {
                let program = b"{ dup mul }";
                let mut s = format!(
                    "<< /FunctionType 4 /Domain [0 1] /Range [0 1] /Length {} >>\nstream\n",
                    program.len()
                )
                .into_bytes();
                s.extend_from_slice(program);
                s.extend_from_slice(b"\nendstream");
                s
            }
        };
        let n = match self.transfer[index] {
            Some(n) => n,
            None => {
                let n = self.doc.obj(body);
                self.transfer[index] = Some(n);
                n
            }
        };
        Some(format!("{n} 0 R"))
    }

    fn mask(&mut self, items: &[Item], p: &Mask, x: u32, y: u32) -> String {
        self.forms += 1;
        let num = self.doc.reserve();
        let mut children = Vec::new();
        let content = self.items(items, x, y, &mut children);
        let bbox = if p.out {
            format!("[{x} {y} {} {}]", x + 3, y + TILE)
        } else {
            format!("[{x} {y} {} {}]", x + TILE, y + TILE)
        };
        let mut grp = match p.group_subtype.as_deref() {
            None => "/S /Transparency".to_string(),
            Some("-") => String::new(),
            Some(other) => format!("/S /{other}"),
        };
        let cs = p.cs.clone().or_else(|| match p.bc.len() {
            1 => Some("/DeviceGray".into()),
            3 => Some("/DeviceRGB".into()),
            4 => Some("/DeviceCMYK".into()),
            _ => None,
        });
        if let Some(cs) = cs {
            let cs = if cs.contains("{icc}") {
                cs.replace("{icc}", &self.icc().to_string())
            } else {
                cs
            };
            let key = if p.color_space_key {
                "ColorSpace"
            } else {
                "CS"
            };
            grp.push_str(&format!(" /{key} {cs}"));
        }
        let res = self.resources(&children);
        let group = if p.no_group {
            String::new()
        } else {
            format!("/Group << {grp} >>")
        };
        self.doc.set_stream(
            num,
            &format!("/Type /XObject /Subtype /Form /BBox {bbox} {group} /Resources {res}"),
            content.as_bytes(),
        );
        let mut sm = format!(
            "/Type /Mask /S /{} /G {num} 0 R",
            if p.alpha { "Alpha" } else { "Luminosity" }
        );
        if !p.bc.is_empty() {
            sm.push_str(&format!(" /BC [{}]", p.bc.join(" ")));
        }
        if let Some(tr) = self.transfer(p.tr) {
            sm.push_str(&format!(" /TR {tr}"));
        }
        let extra = p
            .extra
            .as_ref()
            .map(|e| format!(" {e}"))
            .unwrap_or_default();
        self.gstate(&format!("/SMask << {sm} >>{extra}"), true)
    }
}

/// The PDF of the scene: a 10 × 20 pt page, the tile at the bottom.
pub fn pdf(sc: &Scene) -> Vec<u8> {
    let mut doc = Doc {
        objects: vec![None, None, None],
    };
    let gs_num = doc.reserve();
    let cs_num = doc.reserve();
    let mut b = Builder {
        doc,
        gstates: Vec::new(),
        gs_num,
        cs_num,
        forms: 0,
        transfer: [None; 7],
        images: 0,
        ta: None,
        icc: None,
        fonts: None,
        square: None,
        sans: None,
        type1: None,
        nested: None,
        stroked: None,
        slanted: None,
        outlined: None,
        shadings: None,
    };
    if uses_text(&sc.items) {
        b.fonts = Some(b.doc.reserve());
    }
    if uses_shade(&sc.items) {
        b.shadings = Some((b.doc.reserve(), b.doc.reserve()));
    }
    let (w, h) = sc.size.unwrap_or((TILE, 2 * TILE));
    let mut parts = Vec::new();
    let mut page_xo: Vec<(String, usize)> = Vec::new();
    let gfirst = sc.page.as_ref().is_some_and(|p| p.gfirst);
    if gfirst {
        let num = b.doc.stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 {} 1 {h}] /Group << /S /Transparency /I true >>",
                h - 1
            ),
            format!("0 0 0 0 k 0 {} 1 1 re f", h - 1).as_bytes(),
        );
        page_xo.push(("Fst".into(), num));
        parts.push("/Fst Do".to_string());
    } else {
        parts.push(format!("q 0 0 0 0 k 0 {} 1 1 re f Q", h - 1));
    }
    if sc.enabler {
        b.gstate("/ca 0.999", false);
    }
    let mut children = Vec::new();
    let body = b.items(&sc.items, 0, 0, &mut children);
    page_xo.extend(children);
    parts.push(format!("q\n{body}\nQ"));
    for (name, body) in &sc.extra_xobjects {
        let n = b.doc.obj(body.clone());
        page_xo.push((name.clone(), n));
    }
    let numbers: Vec<usize> = sc.extra_objects.iter().map(|_| b.doc.reserve()).collect();
    let numbered = |text: &str| {
        let mut text = text.to_string();
        for (k, n) in numbers.iter().enumerate() {
            text = text.replace(&format!("{{{k}}}"), &n.to_string());
        }
        text
    };
    for (n, body) in numbers.iter().zip(&sc.extra_objects) {
        let body = match std::str::from_utf8(body) {
            Ok(text) => numbered(text).into_bytes(),
            Err(_) => body.clone(),
        };
        b.doc.set(*n, body);
    }
    // Resources.
    let mut gs: Vec<String> = b
        .gstates
        .iter()
        .map(|(n, body)| format!("/{n} << {body} >>"))
        .collect();
    gs.push(sc.extra_gstates.clone());
    let gs_body = format!("<< {} >>", gs.join(" "));
    b.doc.set(gs_num, gs_body.into_bytes());
    if let Some(fonts) = b.fonts {
        let mut dict = Vec::new();
        if let Some(n) = b.square {
            dict.push(format!("/T3 {n} 0 R"));
        }
        if let Some(n) = b.sans {
            dict.push(format!("/TS {n} 0 R"));
        }
        if let Some(n) = b.type1 {
            dict.push(format!("/T1 {n} 0 R"));
        }
        if let Some(n) = b.nested {
            dict.push(format!("/TN {n} 0 R"));
        }
        if let Some(n) = b.stroked {
            dict.push(format!("/TO {n} 0 R"));
        }
        if let Some(n) = b.slanted {
            dict.push(format!("/TL {n} 0 R"));
        }
        if let Some(n) = b.outlined {
            dict.push(format!("/TU {n} 0 R"));
        }
        b.doc
            .set(fonts, format!("<< {} >>", dict.join(" ")).into_bytes());
    }
    // Shadings of all kinds, patterns with the `/Matrix` of the corner of the operation (0, 0).
    if let Some((sh, pat)) = b.shadings {
        let mut shadings = Vec::new();
        let mut patterns = Vec::new();
        let extra: Vec<Shade> = Shade::OWN
            .into_iter()
            .filter(|&kind| uses_shade_kind(&sc.items, kind))
            .collect();
        for shade in Shade::ALL.into_iter().chain(extra) {
            let dict = match shade {
                Shade::RampIcc => shade.dict().replace("{icc}", &b.icc().to_string()),
                Shade::RampIccWide => {
                    let n = b.doc.stream("/N 3", WIDE);
                    shade.dict().replace("{wide}", &n.to_string())
                }
                Shade::RampIccCmyk => {
                    let n = b.doc.stream("/N 4", ISOCOATED);
                    shade.dict().replace("{icc_cmyk}", &n.to_string())
                }
                _ => shade.dict(),
            };
            let n = b.doc.obj(dict.into_bytes());
            shadings.push(format!("/S{} {n} 0 R", shade.name()));
            let p = b.doc.obj(
                format!("<< /PatternType 2 /Shading {n} 0 R /Matrix [1 0 0 1 0 0] >>").into_bytes(),
            );
            patterns.push(format!("/P{} {p} 0 R", shade.name()));
        }
        b.doc
            .set(sh, format!("<< {} >>", shadings.join(" ")).into_bytes());
        b.doc
            .set(pat, format!("<< {} >>", patterns.join(" ")).into_bytes());
    }
    let tint = b.doc.stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{pop pop}",
    );
    let ta = b.ta();
    let tb = b.doc.stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{0 0 3 -1 roll 0}",
    );
    let icc = b.icc();
    let uses_spots = uses(&sc.items, &|c| {
        matches!(c, Col::N(_) | Col::SepA(_) | Col::SepB(_))
    });
    let mut cs = String::new();
    if uses_spots {
        cs.push_str(&format!(
            "/CSN [/DeviceN [/Cyan /Magenta /Yellow /Black /SpotA /SpotB] /DeviceCMYK {tint} 0 R] \
             /CSA [/Separation /SpotA /DeviceCMYK {ta} 0 R] /CSB [/Separation /SpotB /DeviceCMYK {tb} 0 R] "
        ));
    }
    cs.push_str(&format!(
        "/CSI [/ICCBased {icc} 0 R] /CSX [/Indexed /DeviceCMYK 3 <00000000 00ff0000 ff800000 0000ff40>]"
    ));
    // CIE spaces only for scenes that have them: the inputs of earlier scenes do not change.
    if uses(&sc.items, &|c| matches!(c, Col::CalRgb(_))) {
        cs.push_str(" /CSC [/CalRGB << /WhitePoint [0.9505 1 1.089] >>]");
    }
    if uses(&sc.items, &|c| matches!(c, Col::Lab(_))) {
        cs.push_str(" /CSL [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>]");
    }
    if !sc.extra_spaces.is_empty() {
        cs.push(' ');
        cs.push_str(&numbered(&sc.extra_spaces));
    }
    b.doc.set(cs_num, format!("<< {cs} >>").into_bytes());
    let mut res = b.resources(&page_xo);
    if !sc.extra_resources.is_empty() {
        res.truncate(res.len() - 2);
        res.push_str(&format!("{} >>", numbered(&sc.extra_resources)));
    }
    let mut extra = numbered(&sc.extra_page);
    if let Some(page) = &sc.page
        && !(page.gfirst && !page.knockout && page.cs.is_none() && page.subtype.is_none())
    {
        let mut g = match page.subtype.as_deref() {
            Some("-") => "/I true".to_string(),
            other => format!("/S /{} /I true", other.unwrap_or("Transparency")),
        };
        if page.knockout {
            g.push_str(" /K true");
        }
        if let Some(cs) = &page.cs {
            let key = if page.color_space_key {
                "ColorSpace"
            } else {
                "CS"
            };
            g.push_str(&format!(" /{key} {cs}"));
        }
        if !extra.is_empty() {
            extra.push(' ');
        }
        extra.push_str(&format!("/Group << {g} >>"));
    }
    let contents = b.doc.stream("", parts.join("\n").as_bytes());
    let catalog = if sc.extra_catalog.is_empty() {
        String::new()
    } else {
        format!(" {}", numbered(&sc.extra_catalog))
    };
    b.doc.set(
        1,
        format!("<< /Type /Catalog /Pages 2 0 R{catalog} >>").into_bytes(),
    );
    b.doc
        .set(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    b.doc.set(
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources {res} {extra} /Contents {contents} 0 R >>"
        )
        .into_bytes(),
    );
    b.doc.build()
}

fn uses_text(items: &[Item]) -> bool {
    items.iter().any(|it| match it {
        Item::Text(..) => true,
        Item::Group(i, _) | Item::Mask(i, _) => uses_text(i),
        _ => false,
    })
}

fn uses_shade_kind(items: &[Item], kind: Shade) -> bool {
    items.iter().any(|it| match it {
        Item::Shade(sh, _) => sh.shade == kind,
        Item::Group(i, _) | Item::Mask(i, _) => uses_shade_kind(i, kind),
        _ => false,
    })
}

fn uses_shade(items: &[Item]) -> bool {
    items.iter().any(|it| match it {
        Item::Shade(..) => true,
        Item::Group(i, _) | Item::Mask(i, _) => uses_shade(i),
        _ => false,
    })
}

fn uses(items: &[Item], f: &dyn Fn(&Col) -> bool) -> bool {
    items.iter().any(|it| match it {
        Item::Fill(c, _) => f(c),
        Item::Text(text, c, _) => f(c) || text.clip_fill.as_ref().is_some_and(f),
        Item::Group(i, _) | Item::Mask(i, _) => uses(i, f),
        Item::Image(img, _) => img.stencil.as_ref().is_some_and(f),
        Item::Stroke(st) => f(&st.color) || st.fill.as_ref().is_some_and(f),
        _ => false,
    })
}

/// The sample pixel at 72 ppi: (4, 14), the centre of the tile.
pub const SAMPLE: (usize, usize) = (4, 14);
