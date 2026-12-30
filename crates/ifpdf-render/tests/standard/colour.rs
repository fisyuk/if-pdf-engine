//! The colour cells: every member in every place that takes a space, the shading types, the
//! `/Default*` places, the inline image forms and the broken member dictionaries of the fill
//! place.
use ifpdf_content::ColorSpace;

use crate::common::{GREY, ISOCOATED, PSO, SRGB, stream};
use crate::{Objs, Page, SQUARE, page};

/// A member of the colour axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum M {
    Gray,
    Rgb,
    Cmyk,
    CalGray,
    CalRgb,
    CalCmyk,
    Lab,
    IccGray,
    IccRgb,
    IccCmyk,
    IccLab,
    IccLabNarrow,
    Indexed,
    PatCol,
    PatUnc,
    Sep,
    SepAll,
    SepNone,
    SepAllBad,
    DevN,
    DevNNone,
    NChannel,
}

pub const MEMBERS: [M; 22] = [
    M::Gray,
    M::Rgb,
    M::Cmyk,
    M::CalGray,
    M::CalRgb,
    M::CalCmyk,
    M::Lab,
    M::IccGray,
    M::IccRgb,
    M::IccCmyk,
    M::IccLab,
    M::IccLabNarrow,
    M::Indexed,
    M::PatCol,
    M::PatUnc,
    M::Sep,
    M::SepAll,
    M::SepNone,
    M::SepAllBad,
    M::DevN,
    M::DevNNone,
    M::NChannel,
];

impl M {
    pub fn id(self) -> &'static str {
        match self {
            M::Gray => "gray",
            M::Rgb => "rgb",
            M::Cmyk => "cmyk",
            M::CalGray => "calgray",
            M::CalRgb => "calrgb",
            M::CalCmyk => "calcmyk",
            M::Lab => "lab",
            M::IccGray => "iccgray",
            M::IccRgb => "iccrgb",
            M::IccCmyk => "icccmyk",
            M::IccLab => "icclab",
            M::IccLabNarrow => "icclab_narrow",
            M::Indexed => "indexed",
            M::PatCol => "pat_col",
            M::PatUnc => "pat_unc",
            M::Sep => "sep",
            M::SepAll => "sep_all",
            M::SepNone => "sep_none",
            M::SepAllBad => "sep_all_bad",
            M::DevN => "devn",
            M::DevNNone => "devn_none",
            M::NChannel => "nchannel",
        }
    }
}

/// The members of each variant of the engine's `ColorSpace`, an exhaustive match without a
/// wildcard: a new variant fails to compile until it has its members, and so its rows.
pub fn members_of(space: &ColorSpace) -> &'static [M] {
    match space {
        ColorSpace::DeviceGray => &[M::Gray],
        ColorSpace::DeviceRGB => &[M::Rgb],
        ColorSpace::DeviceCMYK => &[M::Cmyk],
        ColorSpace::CalGray(_) => &[M::CalGray],
        ColorSpace::CalRGB(_) => &[M::CalRgb],
        ColorSpace::CalCMYK(_) => &[M::CalCmyk],
        ColorSpace::Lab(_) => &[M::Lab],
        ColorSpace::IccBased { .. } => &[
            M::IccGray,
            M::IccRgb,
            M::IccCmyk,
            M::IccLab,
            M::IccLabNarrow,
        ],
        ColorSpace::Indexed { .. } => &[M::Indexed],
        ColorSpace::Pattern { .. } => &[M::PatCol, M::PatUnc],
        ColorSpace::Separation { .. } => &[M::Sep, M::SepAll, M::SepNone, M::SepAllBad],
        ColorSpace::DeviceN { .. } => &[M::DevN, M::DevNNone, M::NChannel],
    }
}

/// The places crossed with every member.
pub const PLACES: [&str; 16] = [
    "fill",
    "image",
    "idxbase",
    "sepalt",
    "devnalt",
    "nchproc",
    "iccalt",
    "shade2",
    "shade4",
    "shpat",
    "tilebase",
    "pagegroup",
    "formgroup",
    "maskcs",
    "maskpaint",
    "masknested",
];

/// The members whose NChannel `/Process` row has a twin without `/Process` (`col.twin.nch_<m>`).
pub const NCH_TWINS: [M; 11] = [
    M::Lab,
    M::Indexed,
    M::PatCol,
    M::PatUnc,
    M::Sep,
    M::SepAll,
    M::SepNone,
    M::SepAllBad,
    M::DevN,
    M::DevNNone,
    M::NChannel,
];

/// The members of `/DefaultGray`, `/DefaultRGB` (with one of a mismatched count, DeviceCMYK) and
/// `/DefaultCMYK` (D5).
pub const DEFAULTS: [(&str, &str, &[M]); 3] = [
    (
        "defgray",
        "DefaultGray",
        &[
            M::Gray,
            M::CalGray,
            M::IccGray,
            M::Indexed,
            M::Sep,
            M::SepAll,
            M::SepNone,
            M::PatCol,
        ],
    ),
    (
        "defrgb",
        "DefaultRGB",
        &[
            M::Rgb,
            M::CalRgb,
            M::Lab,
            M::IccRgb,
            M::IccLab,
            M::IccLabNarrow,
            M::PatUnc,
            M::Cmyk,
        ],
    ),
    ("defcmyk", "DefaultCMYK", &[M::Cmyk, M::CalCmyk, M::IccCmyk]),
];

const WP: &str = "/WhitePoint [0.9505 1 1.089]";
const CAL_RGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8] \
    /Matrix [0.4497 0.2446 0.0252 0.3163 0.672 0.1412 0.1845 0.0833 0.9227] >>]";
const SPOT_FN: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>";

/// A member made concrete: its space value, the colour operands, the component ranges (the 8-bit
/// samples map onto them) and the pattern it names.
pub struct Space {
    pub cs: String,
    pub comps: Vec<f64>,
    pub ranges: Vec<(f64, f64)>,
    pub pattern: Option<String>,
}

impl Space {
    fn plain(cs: &str, comps: &[f64]) -> Space {
        Space {
            cs: cs.into(),
            comps: comps.to_vec(),
            ranges: vec![(0.0, 1.0); comps.len()],
            pattern: None,
        }
    }

    pub fn n(&self) -> usize {
        self.ranges.len()
    }

    /// The colour components, a dummy 0.5 for a coloured pattern.
    pub fn values(&self) -> Vec<f64> {
        if self.comps.is_empty() {
            vec![0.5; self.n()]
        } else {
            self.comps.clone()
        }
    }

    pub fn comps_text(&self) -> String {
        nums(&self.values())
    }

    /// The operands of `scn`.
    pub fn op(&self) -> String {
        let mut words: Vec<String> = self.comps.iter().map(|v| fmt(*v)).collect();
        if self.pattern.is_some() {
            words.push("/P0".into());
        }
        words.join(" ")
    }

    /// One 8-bit sample of the colour, mapped onto the ranges (Table 88).
    pub fn bytes(&self) -> Vec<u8> {
        self.values()
            .iter()
            .zip(&self.ranges)
            .map(|(&v, &(lo, hi))| quant(v, lo, hi, 255) as u8)
            .collect()
    }

    pub fn ranges_text(&self) -> String {
        let flat: Vec<f64> = self.ranges.iter().flat_map(|&(a, b)| [a, b]).collect();
        nums(&flat)
    }

    /// The `/ColorSpace` resource `name` and the pattern of the member.
    pub fn resources(&self, name: &str) -> String {
        let mut out = format!("/ColorSpace << /{name} {} >>", self.cs);
        if let Some(pattern) = &self.pattern {
            out.push_str(&format!(" /Pattern << /P0 {pattern} >>"));
        }
        out
    }

    /// A type 2 function of one input with the member's colour at both ends.
    pub fn const_fn(&self) -> String {
        let c = self.comps_text();
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c}] /C1 [{c}] /N 1 >>")
    }
}

/// `v` on [lo, hi] as an integer sample of `max` levels.
pub fn quant(v: f64, lo: f64, hi: f64, max: u32) -> u32 {
    (((v - lo) / (hi - lo)).clamp(0.0, 1.0) * f64::from(max)).round() as u32
}

pub fn fmt(v: f64) -> String {
    let text = format!("{v:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

pub fn nums(values: &[f64]) -> String {
    values.iter().map(|v| fmt(*v)).collect::<Vec<_>>().join(" ")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// An ICC v2 profile with Lab data and PCS (class `spac`): `wtpt` D50 and an identity lut16
/// `A2B0` of grid 2, built by ICC.1:2001-04 (as the generator of parts 1–2). Its Lab range
/// is L* 0…100, a* and b* −128…127.
///
pub fn lab_profile() -> Vec<u8> {
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let d50: Vec<u8> = [0.9642, 1.0, 0.8249].iter().flat_map(|&v| s15(v)).collect();
    let mut wtpt = b"XYZ \0\0\0\0".to_vec();
    wtpt.extend(&d50);
    let mut lut = b"mft2\0\0\0\0".to_vec();
    lut.extend([3u8, 3, 2, 0]);
    for r in 0..3 {
        for c in 0..3 {
            lut.extend(s15(if r == c { 1.0 } else { 0.0 }));
        }
    }
    lut.extend(2u16.to_be_bytes());
    lut.extend(2u16.to_be_bytes());
    let ends: Vec<u8> = (0..3).flat_map(|_| [0u8, 0, 0xff, 0xff]).collect();
    lut.extend(&ends);
    for i in 0..8u32 {
        for k in [2u32, 1, 0] {
            lut.extend((65535 * (((i >> k) & 1) as u16)).to_be_bytes());
        }
    }
    lut.extend(&ends);
    let tags: [(&[u8; 4], &Vec<u8>); 2] = [(b"wtpt", &wtpt), (b"A2B0", &lut)];
    let offset = 128 + 4 + 12 * tags.len();
    let mut table = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    for (sig, data) in tags {
        table.extend(sig);
        table.extend(((offset + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data.iter());
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
    }
    let size = offset + body.len();
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend([0u8; 4]);
    out.extend(0x0210_0000u32.to_be_bytes());
    out.extend(b"spacLab Lab ");
    out.extend([0u8; 12]);
    out.extend(b"acsp");
    out.extend([0u8; 28]);
    out.extend(&d50);
    out.extend([0u8; 48]);
    out.extend((tags.len() as u32).to_be_bytes());
    out.extend(table);
    out.extend(body);
    out
}

/// [`lab_profile`] as an RGB input profile: `A2B0` alone, no way back from the PCS.
fn scanner_profile() -> Vec<u8> {
    let mut out = lab_profile();
    out[12..20].copy_from_slice(b"scnrRGB ");
    out
}

const LAB_ICC_RANGES: [(f64, f64); 3] = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];

/// The member `m`, its objects into `o`.
pub fn space(m: M, o: &mut Objs) -> Space {
    let rgb = [0.2, 0.5, 0.8];
    let cmyk = [0.6, 0.3, 0.1, 0.2];
    let lab = [50.0, 20.0, -30.0];
    let devn_fn = |o: &mut Objs| {
        o.add(stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 0 }",
        ))
    };
    match m {
        M::Gray => Space::plain("/DeviceGray", &[0.4]),
        M::Rgb => Space::plain("/DeviceRGB", &rgb),
        M::Cmyk => Space::plain("/DeviceCMYK", &cmyk),
        M::CalGray => Space::plain(&format!("[/CalGray << {WP} /Gamma 2.2 >>]"), &[0.4]),
        M::CalRgb => Space::plain(CAL_RGB, &rgb),
        M::CalCmyk => Space::plain(&format!("[/CalCMYK << {WP} >>]"), &cmyk),
        M::Lab => Space {
            cs: "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>]".into(),
            comps: lab.to_vec(),
            ranges: vec![(0.0, 100.0), (-100.0, 100.0), (-100.0, 100.0)],
            pattern: None,
        },
        M::IccGray => Space::plain(
            &format!("[/ICCBased {}]", o.add(stream("/N 1", GREY))),
            &[0.4],
        ),
        M::IccRgb => Space::plain(
            &format!("[/ICCBased {}]", o.add(stream("/N 3", SRGB))),
            &rgb,
        ),
        M::IccCmyk => Space::plain(
            &format!("[/ICCBased {}]", o.add(stream("/N 4", ISOCOATED))),
            &cmyk,
        ),
        M::IccLab | M::IccLabNarrow => {
            let keys = if m == M::IccLab {
                "/N 3"
            } else {
                "/N 3 /Range [0 100 -64 64 -64 64]"
            };
            Space {
                cs: format!("[/ICCBased {}]", o.add(stream(keys, &lab_profile()))),
                comps: lab.to_vec(),
                ranges: LAB_ICC_RANGES.to_vec(),
                pattern: None,
            }
        }
        M::Indexed => Space::plain("[/Indexed /DeviceRGB 1 <3380CCE6331A>]", &[0.0]),
        M::PatCol => Space {
            cs: "/Pattern".into(),
            comps: Vec::new(),
            ranges: vec![(0.0, 1.0)],
            pattern: Some(o.add(stream(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] \
                 /XStep 4 /YStep 4 /Resources << >>",
                b"0.2 0.5 0.8 rg 0 0 4 4 re f",
            ))),
        },
        M::PatUnc => Space {
            pattern: Some(o.add(uncoloured())),
            ..Space::plain("[/Pattern /DeviceRGB]", &rgb)
        },
        M::Sep => Space::plain(
            &format!("[/Separation /SpotA /DeviceCMYK {SPOT_FN}]"),
            &[0.7],
        ),
        M::SepAll => Space::plain(
            "[/Separation /All /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [1 1 1 1] /N 1 >>]",
            &[0.25],
        ),
        M::SepNone => Space::plain(
            &format!("[/Separation /None /DeviceCMYK {SPOT_FN}]"),
            &[0.7],
        ),
        M::SepAllBad => Space::plain(
            &format!(
                "[/Separation /All [/CalRGB << {WP} /Gamma [1.8 1.8] >>] << /FunctionType 2 \
                 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 0] /N 1 >>]"
            ),
            &[0.25],
        ),
        M::DevN => Space::plain(
            &format!("[/DeviceN [/SpotA /SpotB] /DeviceCMYK {}]", devn_fn(o)),
            &[0.6, 0.3],
        ),
        M::DevNNone => Space::plain(
            &format!("[/DeviceN [/SpotA /None] /DeviceCMYK {}]", devn_fn(o)),
            &[0.6, 0.3],
        ),
        M::NChannel => {
            let f = o.add(stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ pop }",
            ));
            Space::plain(
                &format!(
                    "[/DeviceN [/Cyan /Magenta /Yellow /Black /SpotA] /DeviceCMYK {f} \
                     << /Subtype /NChannel /Process << /ColorSpace /DeviceCMYK /Components \
                     [/Cyan /Magenta /Yellow /Black] >> /Colorants << /SpotA [/Separation \
                     /SpotA /DeviceCMYK {SPOT_FN}] >> >>]"
                ),
                &[0.2, 0.1, 0.0, 0.0, 0.6],
            )
        }
    }
}

/// An uncoloured tiling pattern that covers its whole cell.
pub fn uncoloured() -> Vec<u8> {
    stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 4 \
         /YStep 4 /Resources << >>",
        b"0 0 4 4 re f",
    )
}

/// A form XObject over the page with a group dictionary `group` and resources `resources`.
pub fn form(group: &str, resources: &str, content: &str) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] {group} /Resources << {resources} >>"
        ),
        content.as_bytes(),
    )
}

/// The `/ExtGState` resource `/GS` with a luminosity soft mask of the group `group_cs`, whose form
/// has `resources` and `content`.
pub fn mask_gs(o: &mut Objs, group_cs: &str, bc: &str, resources: &str, content: &str) -> String {
    let fm = o.add(form(
        &format!("/Group << /S /Transparency /CS {group_cs} >>"),
        resources,
        content,
    ));
    format!("/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity /G {fm} /BC [{bc}] >> >> >>")
}

const FILL: &str = "0.2 0.5 0.8 rg 2 2 12 12 re f";

/// The page of `m` in the place `place`.
fn place(place: &str, m: M) -> Page {
    let mut o = Objs::default();
    let sp = space(m, &mut o);
    let cell = format!("col.{place}.{}", m.id());
    let (mut res, mut keys) = (String::new(), String::new());
    let content: String;
    match place {
        "fill" => {
            res = sp.resources("M");
            let op = sp.op();
            content =
                format!("/M cs {op} scn 2 2 12 6 re f /M CS {op} SCN 6 w 0 J 2 11 m 14 11 l S");
        }
        "image" => {
            let im = o.add(stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                     /ColorSpace {}",
                    sp.cs
                ),
                &sp.bytes().repeat(4),
            ));
            res = format!("/XObject << /Im {im} >>");
            content = "q 12 0 0 12 2 2 cm /Im Do Q".into();
        }
        "idxbase" => {
            res = format!(
                "/ColorSpace << /M [/Indexed {} 0 <{}>] >>",
                sp.cs,
                hex(&sp.bytes())
            );
            content = format!("/M cs 0 scn {SQUARE} f");
        }
        "sepalt" => {
            res = format!(
                "/ColorSpace << /M [/Separation /SpotA {} {}] >>",
                sp.cs,
                sp.const_fn()
            );
            // A visible colour before `cs`, no `scn` (Table 73: `cs` sets every tint to 1.0): a
            // skipped `cs` keeps the 0.6 grey (gs, measure `p3h_skipcs`).
            content = format!("0.6 g /M cs {SQUARE} f");
        }
        "devnalt" => {
            let f = o.add(stream(
                &format!(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [{}]",
                    sp.ranges_text()
                ),
                format!("{{ pop pop {} }}", sp.comps_text()).as_bytes(),
            ));
            res = format!(
                "/ColorSpace << /M [/DeviceN [/SpotA /SpotB] {} {f}] >>",
                sp.cs
            );
            // As `sepalt`.
            content = format!("0.6 g /M cs {SQUARE} f");
        }
        "nchproc" => {
            let (cs, op) = nchannel(&sp, &mut o, true);
            res = format!("/ColorSpace << /M {cs} >>");
            content = format!("/M cs {op} scn {SQUARE} f");
        }
        "iccalt" => {
            let icc = o.add(stream(
                &format!("/N {} /Alternate {}", sp.n(), sp.cs),
                b"not an ICC profile",
            ));
            let mut alt = Space {
                cs: format!("[/ICCBased {icc}]"),
                comps: sp.comps.clone(),
                ranges: sp.ranges.clone(),
                pattern: sp.pattern.clone(),
            };
            alt.ranges.truncate(sp.n());
            res = alt.resources("M");
            content = format!("/M cs {} scn {SQUARE} f", alt.op());
        }
        "shade2" => {
            res = format!("/Shading << /Sh {} >>", axial(&sp));
            content = format!("q {SQUARE} W n /Sh sh Q");
        }
        "shade4" => {
            let sh = o.add(mesh(4, &sp, None));
            res = format!("/Shading << /Sh {sh} >>");
            content = format!("q {SQUARE} W n /Sh sh Q");
        }
        "shpat" => {
            res = format!(
                "/Pattern << /SP << /PatternType 2 /Shading {} >> >>",
                axial(&sp)
            );
            content = format!("/Pattern cs /SP scn {SQUARE} f");
        }
        "tilebase" => {
            let t = o.add(uncoloured());
            res = format!(
                "/ColorSpace << /M [/Pattern {}] >> /Pattern << /T0 {t} {} >>",
                sp.cs,
                sp.pattern
                    .as_ref()
                    .map_or(String::new(), |p| format!("/P0 {p}"))
            );
            let mut words: Vec<String> = sp.comps.iter().map(|v| fmt(*v)).collect();
            words.push("/T0".into());
            content = format!("/M cs {} scn {SQUARE} f", words.join(" "));
        }
        "pagegroup" => {
            keys = format!("/Group << /S /Transparency /CS {} /I true >>", sp.cs);
            content = FILL.into();
        }
        "formgroup" => {
            let fm = o.add(form(
                &format!("/Group << /S /Transparency /I true /CS {} >>", sp.cs),
                "",
                FILL,
            ));
            res = format!("/XObject << /Fm {fm} >>");
            content = "/Fm Do".into();
        }
        "maskcs" => {
            let bc = nums(&vec![0.0; sp.n()]);
            res = mask_gs(&mut o, &sp.cs, &bc, "", "0.6 g 0 0 16 16 re f");
            content = format!("/GS gs {FILL}");
        }
        "maskpaint" => {
            let inner = format!("/M cs {} scn 0 0 16 16 re f", sp.op());
            res = mask_gs(&mut o, "/DeviceGray", "0", &sp.resources("M"), &inner);
            content = format!("/GS gs {FILL}");
        }
        "masknested" => {
            let inner = o.add(form(
                &format!("/Group << /S /Transparency /I true /CS {} >>", sp.cs),
                "",
                "0.6 g 0 0 16 16 re f",
            ));
            res = mask_gs(
                &mut o,
                "/DeviceGray",
                "0",
                &format!("/XObject << /In {inner} >>"),
                "/In Do",
            );
            content = format!("/GS gs {FILL}");
        }
        other => panic!("unknown place {other}"),
    }
    page(cell, &res, content.as_bytes(), o, &keys)
}

/// The NChannel of the member's process space: names `/P1…/Pn` and `/SpotA`, a DeviceCMYK
/// alternate; with `process` false, the same space without `/Process` (its twin).
fn nchannel(sp: &Space, o: &mut Objs, process: bool) -> (String, String) {
    let n = sp.n();
    let names: Vec<String> = (1..=n).map(|i| format!("/P{i}")).collect();
    let names = names.join(" ");
    let pops = vec!["pop"; n + 1].join(" ");
    let f = o.add(stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
            vec!["0 1"; n + 1].join(" ")
        ),
        format!("{{ {pops} 0.1 0.2 0.3 0.4 }}").as_bytes(),
    ));
    let attrs = if process {
        format!(
            "<< /Subtype /NChannel /Process << /ColorSpace {} /Components [{names}] >> >>",
            sp.cs
        )
    } else {
        "<< /Subtype /NChannel >>".into()
    };
    let cs = format!("[/DeviceN [{names} /SpotA] /DeviceCMYK {f} {attrs}]");
    (cs, format!("{} 0.6", sp.comps_text()))
}

/// A type 2 shading over the square with the member's colour at both ends.
fn axial(sp: &Space) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace {} /Coords [2 0 14 0] /Function {} /Extend [true true] >>",
        sp.cs,
        sp.const_fn()
    )
}

/// A mesh shading of type `kind` (4–7) over the square; with `function`, each vertex carries t = 0
/// and the function gives the colour.
fn mesh(kind: u8, sp: &Space, function: Option<&str>) -> Vec<u8> {
    let (colour, ranges) = match function {
        Some(_) => (vec![0u8], "0 1".to_string()),
        None => (sp.bytes(), sp.ranges_text()),
    };
    let point = |x: u8, y: u8| vec![x, y];
    let mut data = Vec::new();
    match kind {
        4 => {
            for tri in [[(2, 2), (14, 2), (14, 14)], [(2, 2), (14, 14), (2, 14)]] {
                for (x, y) in tri {
                    data.push(0);
                    data.extend(point(x, y));
                    data.extend(&colour);
                }
            }
        }
        5 => {
            for (x, y) in [(2, 2), (14, 2), (2, 14), (14, 14)] {
                data.extend(point(x, y));
                data.extend(&colour);
            }
        }
        _ => {
            data.push(0);
            let boundary = [
                (2, 2),
                (2, 6),
                (2, 10),
                (2, 14),
                (6, 14),
                (10, 14),
                (14, 14),
                (14, 10),
                (14, 6),
                (14, 2),
                (10, 2),
                (6, 2),
            ];
            for (x, y) in boundary {
                data.extend(point(x, y));
            }
            if kind == 7 {
                for (x, y) in [(6, 6), (6, 10), (10, 10), (10, 6)] {
                    data.extend(point(x, y));
                }
            }
            for _ in 0..4 {
                data.extend(&colour);
            }
        }
    }
    let flag = if kind == 5 {
        "/VerticesPerRow 2"
    } else {
        "/BitsPerFlag 8"
    };
    let function = function.map_or(String::new(), |f| format!("/Function {f}"));
    stream(
        &format!(
            "/ShadingType {kind} /ColorSpace {} /BitsPerCoordinate 8 /BitsPerComponent 8 {flag} \
             /Decode [0 255 0 255 {ranges}] {function}",
            sp.cs
        ),
        &data,
    )
}

/// The shading type rows: types 1, 3, 5, 6 and 7 with DeviceRGB and Indexed, and types 4 to 7 with
/// Indexed and a `/Function`.
fn shading_types() -> Vec<Page> {
    let mut out = Vec::new();
    for kind in [1u8, 3, 5, 6, 7] {
        for m in [M::Rgb, M::Indexed] {
            let mut o = Objs::default();
            let sp = space(m, &mut o);
            let sh = match kind {
                1 => {
                    let f = o.add(stream(
                        &format!(
                            "/FunctionType 4 /Domain [0 16 0 16] /Range [{}]",
                            sp.ranges_text()
                        ),
                        format!("{{ pop pop {} }}", sp.comps_text()).as_bytes(),
                    ));
                    format!(
                        "<< /ShadingType 1 /ColorSpace {} /Domain [0 16 0 16] /Function {f} >>",
                        sp.cs
                    )
                }
                3 => format!(
                    "<< /ShadingType 3 /ColorSpace {} /Coords [8 8 0 8 8 12] /Function {} \
                     /Extend [true true] >>",
                    sp.cs,
                    sp.const_fn()
                ),
                _ => o.add(mesh(kind, &sp, None)),
            };
            out.push(page(
                format!("col.shade{kind}.{}", m.id()),
                &format!("/Shading << /Sh {sh} >>"),
                format!("q {SQUARE} W n /Sh sh Q").as_bytes(),
                o,
                "",
            ));
        }
    }
    for kind in [4u8, 5, 6, 7] {
        let mut o = Objs::default();
        let sp = space(M::Indexed, &mut o);
        let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1 >>";
        let sh = o.add(mesh(kind, &sp, Some(f)));
        out.push(page(
            format!("col.shade{kind}fn.indexed"),
            &format!("/Shading << /Sh {sh} >>"),
            format!("q {SQUARE} W n /Sh sh Q").as_bytes(),
            o,
            "",
        ));
    }
    out
}

/// The `/Default*` rows (D5), the group places of a CalRGB `/DefaultRGB` and the 11.7.2 row.
fn defaults() -> Vec<Page> {
    let mut out = Vec::new();
    for (place, key, members) in DEFAULTS {
        let fill = match key {
            "DefaultGray" => "0.4 g",
            "DefaultRGB" => "0.2 0.5 0.8 rg",
            _ => "0.6 0.3 0.1 0.2 k",
        };
        for &m in members {
            let mut o = Objs::default();
            let sp = space(m, &mut o);
            let mut res = format!("/ColorSpace << /{key} {} >>", sp.cs);
            if let Some(p) = &sp.pattern {
                res.push_str(&format!(" /Pattern << /P0 {p} >>"));
            }
            out.push(page(
                format!("col.{place}.{}", m.id()),
                &res,
                format!("{fill} {SQUARE} f").as_bytes(),
                o,
                "",
            ));
        }
    }
    // CalCMYK is DeviceCMYK (8.6.5.1), so it takes the `/DefaultCMYK`, here not the output
    // profile.
    for m in [M::Cmyk, M::CalCmyk] {
        let mut o = Objs::default();
        let sp = space(m, &mut o);
        let pso = o.add(stream("/N 4", PSO));
        out.push(page(
            format!("col.defcmyk_pso.{}", m.id()),
            &format!(
                "/ColorSpace << /M {} /DefaultCMYK [/ICCBased {pso}] >>",
                sp.cs
            ),
            format!("/M cs {} scn {SQUARE} f", sp.op()).as_bytes(),
            o,
            "",
        ));
    }
    let def = format!("/ColorSpace << /DefaultRGB {CAL_RGB} >>");
    out.push(page(
        "col.defrgb_pagegroup.calrgb".into(),
        &def,
        FILL.as_bytes(),
        Objs::default(),
        "/Group << /S /Transparency /CS /DeviceRGB /I true >>",
    ));
    let mut o = Objs::default();
    let fm = o.add(form(
        "/Group << /S /Transparency /I true /CS /DeviceRGB >>",
        &def,
        &format!("0.6 g {SQUARE} f"),
    ));
    out.push(page(
        "col.defrgb_formgroup.calrgb".into(),
        &format!("/XObject << /Fm {fm} >>"),
        b"/Fm Do",
        o,
        "",
    ));
    let mut o = Objs::default();
    let gs = mask_gs(&mut o, "/DeviceRGB", "0 0 0", &def, "0.6 g 0 0 16 16 re f");
    out.push(page(
        "col.defrgb_maskgroup.calrgb".into(),
        &gs,
        format!("/GS gs {FILL}").as_bytes(),
        o,
        "",
    ));
    let mut o = Objs::default();
    let fm = o.add(form(
        &format!("/Group << /S /Transparency /I true /CS {CAL_RGB} >>"),
        "",
        &format!("0.6 0.3 0.1 0.2 k {SQUARE} f"),
    ));
    out.push(page(
        "col.group1172.cmyk".into(),
        &format!("/XObject << /Fm {fm} >>"),
        b"/Fm Do",
        o,
        "",
    ));
    out
}

/// The inline image rows of 8.9.7: the three abbreviations, an inline Indexed, a named ICCBased
/// Lab resource (and its narrow `/Range`), and the forbidden CIE, special and Pattern spaces
/// written inline.
fn inline() -> Vec<Page> {
    let mut o = Objs::default();
    let lab = space(M::IccLab, &mut o);
    let mut on = Objs::default();
    let narrow = space(M::IccLabNarrow, &mut on);
    let rows: Vec<(&str, String, Vec<u8>, String, Objs)> = vec![
        ("g", "/G".into(), vec![102], String::new(), Objs::default()),
        (
            "rgb",
            "/RGB".into(),
            vec![51, 128, 204],
            String::new(),
            Objs::default(),
        ),
        (
            "cmyk",
            "/CMYK".into(),
            vec![153, 77, 26, 51],
            String::new(),
            Objs::default(),
        ),
        (
            "indexed",
            "[/I /RGB 1 <3380CCE6331A>]".into(),
            vec![0],
            String::new(),
            Objs::default(),
        ),
        (
            "named_icclab",
            "/M".into(),
            lab.bytes(),
            lab.resources("M"),
            o,
        ),
        (
            "named_icclab_narrow",
            "/M".into(),
            narrow.bytes(),
            narrow.resources("M"),
            on,
        ),
        (
            "cie",
            format!("[/CalRGB << {WP} >>]"),
            vec![51, 128, 204],
            String::new(),
            Objs::default(),
        ),
        // The twin of `cie`, the same CalRGB named in the resources (8.9.7).
        (
            "named_cie",
            "/M".into(),
            vec![51, 128, 204],
            format!("/ColorSpace << /M [/CalRGB << {WP} >>] >>"),
            Objs::default(),
        ),
        (
            "special",
            format!("[/Separation /SpotA /DeviceCMYK {SPOT_FN}]"),
            vec![179],
            String::new(),
            Objs::default(),
        ),
        (
            "pattern",
            "/Pattern".into(),
            vec![0],
            String::new(),
            Objs::default(),
        ),
    ];
    rows.into_iter()
        .map(|(id, cs, sample, res, o)| {
            let content = format!(
                "q 12 0 0 12 2 2 cm BI /W 2 /H 2 /BPC 8 /CS {cs} /F /AHx ID {}> EI Q",
                hex(&sample.repeat(4))
            );
            page(format!("col.inline.{id}"), &res, content.as_bytes(), o, "")
        })
        .collect()
}

/// The broken member dictionaries, rows of the fill place only.
fn broken() -> Vec<Page> {
    let rgb = "0.2 0.5 0.8";
    let mut rows: Vec<(&str, String, String, Objs)> = vec![
        (
            "calgray_nowp",
            "[/CalGray << /Gamma 2.2 >>]".into(),
            "0.4".into(),
            Objs::default(),
        ),
        (
            "calrgb_nowp",
            "[/CalRGB << /Gamma [1.8 1.8 1.8] >>]".into(),
            rgb.into(),
            Objs::default(),
        ),
        (
            "calrgb_gamma2",
            format!("[/CalRGB << {WP} /Gamma [1.8 1.8] >>]"),
            rgb.into(),
            Objs::default(),
        ),
        (
            "calrgb_matrix8",
            format!("[/CalRGB << {WP} /Matrix [1 0 0 0 1 0 0 0] >>]"),
            rgb.into(),
            Objs::default(),
        ),
        (
            "lab_nowp",
            "[/Lab << /Range [-100 100 -100 100] >>]".into(),
            "50 20 -30".into(),
            Objs::default(),
        ),
        (
            "indexed_hival",
            format!("[/Indexed /DeviceRGB 300 <{}>]", "3380CC".repeat(301)),
            "0".into(),
            Objs::default(),
        ),
        (
            "indexed_short",
            "[/Indexed /DeviceRGB 3 <3380CC>]".into(),
            "0".into(),
            Objs::default(),
        ),
        (
            "sep_fnout",
            "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] \
             /C1 [0 0.6 1] /N 1 >>]"
                .into(),
            "0.7".into(),
            Objs::default(),
        ),
    ];
    // A type 4 tint function holding an unknown operator (7.10.5).
    let mut o = Objs::default();
    let f = o.add(stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ foo 0 0 0 }",
    ));
    rows.push((
        "sep_fnop",
        format!("[/Separation /SpotA /DeviceCMYK {f}]"),
        "0.7".into(),
        o,
    ));
    let mut o = Objs::default();
    let icc = format!("[/ICCBased {}]", o.add(stream("/N 3", GREY)));
    rows.push(("icc_n", icc, rgb.into(), o));
    let mut o = Objs::default();
    let f = o.add(stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    ));
    rows.push((
        "devn_names",
        format!("[/DeviceN [/SpotA /SpotB /SpotC] /DeviceCMYK {f}]"),
        "0.6 0.3 0.2".into(),
        o,
    ));
    rows.into_iter()
        .map(|(id, cs, op, o)| {
            page(
                format!("col.fill.{id}"),
                &format!("/ColorSpace << /M {cs} >>"),
                format!("/M cs {op} scn {SQUARE} f").as_bytes(),
                o,
                "",
            )
        })
        .collect()
}

/// The form group spaces a page reaches that the engine cannot use as given (measure
/// `p5_gspace`): an ICCBased `/CS` whose profile has no tags (`/N 3`) or whose stream does not
/// decode (`/N 1`), no `/Alternate`, takes the Device space by `/N` (ISO 32000-2 8.6.5.5, Table
/// 65); a broken CalGray `/CS` (Table 62) leaves the form out.
///
///
/// The page group question takes the same fallback, on a page with no transparency.
fn group_space_rows() -> Vec<Page> {
    let mut tagless = vec![0u8; 132];
    tagless[0..4].copy_from_slice(&132u32.to_be_bytes());
    tagless[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    tagless[12..16].copy_from_slice(b"mntr");
    tagless[16..20].copy_from_slice(b"RGB ");
    tagless[20..24].copy_from_slice(b"XYZ ");
    tagless[36..40].copy_from_slice(b"acsp");
    tagless[68..72].copy_from_slice(&63190u32.to_be_bytes());
    tagless[72..76].copy_from_slice(&65536u32.to_be_bytes());
    tagless[76..80].copy_from_slice(&54061u32.to_be_bytes());
    let rows: Vec<(&str, Option<Vec<u8>>)> = vec![
        ("icc_tagless", Some(stream("/N 3", &tagless))),
        (
            "icc_nodecode",
            Some(stream("/N 1 /Filter /FlateDecode", b"not a zlib stream")),
        ),
        ("calgray_bad", None),
        // A scanner profile, "to CIE" alone (8.6.5.5: a blending space "shall have both").
        //
        ("icc_atob", Some(stream("/N 3", &scanner_profile()))),
    ];
    let mut o = Objs::default();
    let icc = o.add(stream("/N 3 /Filter /FlateDecode", b"not a zlib stream"));
    let page_group = page(
        "col.pagegroup.icc_nodecode".into(),
        "",
        FILL.as_bytes(),
        o,
        &format!("/Group << /S /Transparency /CS [/ICCBased {icc}] /I true >>"),
    );
    rows.into_iter()
        .map(|(id, profile)| {
            let mut o = Objs::default();
            let cs = match profile {
                Some(profile) => format!("[/ICCBased {}]", o.add(profile)),
                None => "[/CalGray << /WhitePoint [0.9505 1] >>]".into(),
            };
            let fm = o.add(form(
                &format!("/Group << /S /Transparency /I true /CS {cs} >>"),
                "",
                FILL,
            ));
            page(
                format!("col.formgroup.{id}"),
                &format!("/XObject << /Fm {fm} >>"),
                b"/Fm Do",
                o,
                "",
            )
        })
        .chain([page_group])
        .collect()
}

/// One ICCBased space over sRGB with `/Range` [0 0.5] three times (ISO 32000-2 8.6.5.5, Table
/// 65), for a white fill, a white image, the fill again and a white tint of a Separation image
/// over it: the fills and the tint are clamped, the image is not. The twin has no `/Range`, its
/// fills and tint at 0.5.
fn icc_range_rows() -> Vec<Page> {
    [
        ("half", "/Range [0 0.5 0 0.5 0 0.5]", "1 1 1"),
        ("half_twin", "", "0.5 0.5 0.5"),
    ]
    .into_iter()
    .map(|(id, range, color)| {
        let mut o = Objs::default();
        let icc = o.add(stream(&format!("/N 3 {range}"), SRGB));
        let cs = o.add(format!("[/ICCBased {icc}]").into_bytes());
        let image = |space: &str, data: &[u8]| {
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace {space}"
                ),
                data,
            )
        };
        let white = o.add(image(&cs, &[255; 3]));
        let tint = o.add(image(
            &format!(
                "[/Separation /SpotA {cs} << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] \
                 /C1 [{color}] /N 1 >>]"
            ),
            &[255],
        ));
        let content = format!(
            "/C cs {color} scn 2 2 3 12 re f q 3 0 0 12 5 2 cm /Im Do Q \
             {color} scn 8 2 3 12 re f q 3 0 0 12 11 2 cm /Sp Do Q"
        );
        page(
            format!("col.iccrange.{id}"),
            &format!("/ColorSpace << /C {cs} >> /XObject << /Im {white} /Sp {tint} >>"),
            content.as_bytes(),
            o,
            "",
        )
    })
    .collect()
}

/// The twins: the blank page and the plain fill (the twins of the gs measurement), `/All` at 0.25
/// against CMYK 0.25 on the plates and RGB 0.75 on the process target; the NChannel pages without
/// `/Process`.
fn twins() -> Vec<Page> {
    let mut out = vec![
        page("col.twin.blank".into(), "", b"", Objs::default(), ""),
        page(
            "col.twin.fill".into(),
            "",
            FILL.as_bytes(),
            Objs::default(),
            "",
        ),
        page(
            "col.twin.cmyk25".into(),
            "",
            format!("0.25 0.25 0.25 0.25 k {SQUARE} f").as_bytes(),
            Objs::default(),
            "",
        ),
        page(
            "col.twin.rgb75".into(),
            "",
            format!("0.75 0.75 0.75 rg {SQUARE} f").as_bytes(),
            Objs::default(),
            "",
        ),
    ];
    for m in NCH_TWINS {
        let mut o = Objs::default();
        let sp = space(m, &mut o);
        let (cs, op) = nchannel(&sp, &mut o, false);
        out.push(page(
            format!("col.twin.nch_{}", m.id()),
            &format!("/ColorSpace << /M {cs} >>"),
            format!("/M cs {op} scn {SQUARE} f").as_bytes(),
            o,
            "",
        ));
    }
    out
}

/// R3's Indexed mesh over an ICCBased Lab base (D3), the DeviceN `/All` (forbidden, 8.6.6.5) and
/// all-`/None` (allowed, no marks) fills, an ICCBased `/Alternate` of a three-name DeviceN under
/// `/N 3` (allowed, Table 65), and the natural twins of the forbidden alternates and Indexed bases
/// that gs draws.
fn review_rows() -> Vec<Page> {
    let mut out = Vec::new();
    let mut o = Objs::default();
    let lab = space(M::IccLab, &mut o);
    let sp = Space {
        cs: format!("[/Indexed {} 0 <{}>]", lab.cs, hex(&lab.bytes())),
        comps: vec![0.0],
        ranges: vec![(0.0, 1.0)],
        pattern: None,
    };
    let sh = o.add(mesh(4, &sp, None));
    out.push(page(
        "col.shade4.indexed_icclab".into(),
        &format!("/Shading << /Sh {sh} >>"),
        format!("q {SQUARE} W n /Sh sh Q").as_bytes(),
        o,
        "",
    ));
    let fill = |cell: &str, cs: String, op: &str, o: Objs| {
        page(
            cell.into(),
            &format!("/ColorSpace << /M {cs} >>"),
            format!("/M cs {op} scn {SQUARE} f").as_bytes(),
            o,
            "",
        )
    };
    let mut o = Objs::default();
    let f = o.add(stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup dup dup }",
    ));
    out.push(fill(
        "col.fill.devn_all",
        format!("[/DeviceN [/All] /DeviceCMYK {f}]"),
        "0.25",
        o,
    ));
    let mut o = Objs::default();
    let f = o.add(stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    ));
    out.push(fill(
        "col.fill.devn_allnone",
        format!("[/DeviceN [/None /None] /DeviceCMYK {f}]"),
        "0.6 0.3",
        o,
    ));
    let mut o = Objs::default();
    let f = o.add(stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 }",
    ));
    let icc = o.add(stream(
        &format!("/N 3 /Alternate [/DeviceN [/SpotA /SpotB /SpotC] /DeviceCMYK {f}]"),
        b"not an ICC profile",
    ));
    out.push(fill(
        "col.iccalt.devn3",
        format!("[/ICCBased {icc}]"),
        "0.6 0.3 0.2",
        o,
    ));
    // The natural twins. A forbidden Indexed base or ICCBased alternate leaves the space as
    // it was, DeviceGray, and `scn` takes its last operand; `gray7`: of
    // `col.fill.sep_fnout`, `col.fill.sep_fnop`.
    for (id, gray) in [
        ("gray0", "0"),
        ("gray3", "0.3"),
        ("gray6", "0.6"),
        ("gray7", "0.7"),
    ] {
        out.push(page(
            format!("col.twin.{id}"),
            "",
            format!("{gray} g {SQUARE} f").as_bytes(),
            Objs::default(),
            "",
        ));
    }
    // The twin of `col.fill.icc_n`, the same Gray profile under `/N 1` with the top operand
    // (measure `p3h_iccn`).
    let mut o = Objs::default();
    let icc = format!("[/ICCBased {}]", o.add(stream("/N 1", GREY)));
    out.push(fill("col.twin.icc_n1", icc, "0.8", o));
    // An uncoloured Pattern alternate: the initial colour of its underlying space.
    out.push(page(
        "col.twin.rgb0".into(),
        "",
        format!("0 0 0 rg {SQUARE} f").as_bytes(),
        Objs::default(),
        "",
    ));
    // A coloured Pattern alternate: the pattern.
    let mut o = Objs::default();
    let pat = space(M::PatCol, &mut o);
    out.push(page(
        "col.twin.pat_col".into(),
        &pat.resources("M"),
        format!("/M cs {} scn {SQUARE} f", pat.op()).as_bytes(),
        o,
        "",
    ));
    // A forbidden Separation or DeviceN alternate: the alternate set with the operand, SpotA or
    // `/All` at tint 1; the DeviceN `/All`: the Separation `/All`.
    let mut o = Objs::default();
    let spot = space(M::Sep, &mut o).cs;
    out.push(fill("col.twin.spot1", spot, "1", o));
    for (id, tint) in [("all1", "1"), ("all25", "0.25")] {
        let mut o = Objs::default();
        let all = space(M::SepAll, &mut o).cs;
        out.push(fill(&format!("col.twin.{id}"), all, tint, o));
    }
    out
}

/// A stroke in a Pattern space with no pattern (Table 73: the initial colour paints nothing), of
/// a path, of a text show (`1 Tr`, a non-embedded Helvetica), and `B` whose fill is DeviceGray 0;
/// and a stroke after an `SCN` skipped by Table 77 (a shading pattern whose shading space is a
/// Pattern space).
fn patinit() -> Vec<Page> {
    const LINE: &str = "6 w 0 J 2 8 m 14 8 l S";
    let mut out = vec![
        page(
            "col.patinit.stroke".into(),
            "",
            format!("/Pattern CS {LINE}").as_bytes(),
            Objs::default(),
            "",
        ),
        page(
            "col.patinit.text_stroke".into(),
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
            b"/Pattern CS BT 1 Tr /F 14 Tf 3 3 Td (H) Tj ET",
            Objs::default(),
            "",
        ),
        page(
            "col.patinit.fill_stroke".into(),
            "",
            format!("/Pattern CS 0 g 4 w {SQUARE} B").as_bytes(),
            Objs::default(),
            "",
        ),
    ];
    let mut o = Objs::default();
    let sp = space(M::PatCol, &mut o);
    out.push(page(
        "col.patgone.stroke".into(),
        &format!(
            "/Pattern << /SP << /PatternType 2 /Shading {} >> >>",
            axial(&sp)
        ),
        format!("/Pattern CS /SP SCN {LINE}").as_bytes(),
        o,
        "",
    ));
    out
}

/// A pattern refused at `scn`, then a fill: a shading pattern (as `shpat`) whose shading
/// space is a Separation (`shpatalt`) or a one-name DeviceN (`shpatdalt`) over the member as
/// its alternate (8.6.6.4, 8.6.6.5), and a broken pattern dictionary (`patdict`).
fn pattern_refused() -> Vec<Page> {
    const TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1 >>";
    let scn = format!("/Pattern cs /SP scn {SQUARE} f");
    let shading = |cs: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace {cs} /Coords [2 0 14 0] /Function {TINT} /Extend \
             [true true] >>"
        )
    };
    let mut out = Vec::new();
    for (place, members, special) in [
        (
            "shpatalt",
            &[M::Indexed, M::PatCol][..],
            "/Separation /SpotA",
        ),
        ("shpatdalt", &[M::Indexed][..], "/DeviceN [/SpotA]"),
    ] {
        for &m in members {
            let mut o = Objs::default();
            let sp = space(m, &mut o);
            let cs = format!("[{special} {} {}]", sp.cs, sp.const_fn());
            out.push(page(
                format!("col.{place}.{}", m.id()),
                &format!(
                    "/Pattern << /SP << /PatternType 2 /Shading {} >> >>",
                    shading(&cs)
                ),
                scn.as_bytes(),
                o,
                "",
            ));
        }
    }
    let tiling = "/PatternType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /Resources << >>";
    let patterns = [
        ("tile_nostream", format!("<< {tiling} /PaintType 1 >>")),
        ("paint3", String::new()),
        (
            "ptype3",
            format!("<< /PatternType 3 /Shading {} >>", shading("/DeviceGray")),
        ),
        ("noshading", "<< /PatternType 2 >>".into()),
    ];
    for (m, pattern) in patterns {
        let mut o = Objs::default();
        let pattern = if pattern.is_empty() {
            o.add(stream(
                &format!("/Type /Pattern {tiling} /PaintType 3"),
                b"0 0 4 4 re f",
            ))
        } else {
            pattern
        };
        out.push(page(
            format!("col.patdict.{m}"),
            &format!("/Pattern << /SP {pattern} >>"),
            scn.as_bytes(),
            o,
            "",
        ));
    }
    out
}

/// Nested isolated groups in a luminosity mask (`/CS /DeviceGray`), the chain outermost first, and
/// the twins painting the converted colour in the same group: CMYK 0.974 0.315 0.134 0.651 in a
/// nested DeviceRGB group inside a nested DeviceCMYK group against the RGB 0 24/255 54/255 the link
/// of the chromatic forward table gives there (research 39 §2, §3; of research 38's `held` patches,
/// the one ISO 32000-2 10.4.2.5 moves most); Lab 75 20 −30 in a nested DeviceRGB group against the
/// same Lab straight in the mask group; RGB 0 0 1 and Lab 0 0 0 in a nested DeviceCMYK group
/// against CMYK 234/255 235/255 16/255 0 and 254/255 254/255 254/255 0 there (the inverse table,
/// §3, §5); a CMYK fill in a DeviceCMYK group inside a DeviceRGB group and a gray fill in a
/// DeviceGray group inside a DeviceCMYK group (the buffers, §2 step 4).
///
///
fn nested_mask_rows() -> Vec<Page> {
    let lab = "/ColorSpace << /L [/Lab << /WhitePoint [0.9642 1 0.8249] >>] >>";
    let paint_lab = "/L cs 75 20 -30 scn 0 0 16 16 re f";
    let bytes = |b: [u8; 4], op: &str| -> String {
        let n = if op == "k" { 4 } else { 3 };
        let v: Vec<String> = b
            .iter()
            .take(n)
            .map(|&b| format!("{:.6}", f64::from(b) / 255.0))
            .collect();
        format!("{} {op} 0 0 16 16 re f", v.join(" "))
    };
    let (cmyk, rgb, gray) = ("/DeviceCMYK", "/DeviceRGB", "/DeviceGray");
    let rows: Vec<(&str, Vec<&str>, String)> = vec![
        (
            "col.masknestobj.rgb_cmyk",
            vec![cmyk, rgb],
            "0.974 0.315 0.134 0.651 k 0 0 16 16 re f".into(),
        ),
        (
            "col.twin.masknest_rgb_link",
            vec![cmyk, rgb],
            bytes([0, 24, 54, 0], "rg"),
        ),
        ("col.masknestobj.rgb_lab", vec![rgb], paint_lab.into()),
        ("col.twin.masknest_lab", vec![], paint_lab.into()),
        (
            "col.masknestobj.cmyk_rgb",
            vec![cmyk],
            "0 0 1 rg 0 0 16 16 re f".into(),
        ),
        (
            "col.twin.masknest_cmyk_blue",
            vec![cmyk],
            bytes([234, 235, 16, 0], "k"),
        ),
        (
            "col.masknestobj.cmyk_lab",
            vec![cmyk],
            "/L cs 0 0 0 scn 0 0 16 16 re f".into(),
        ),
        (
            "col.twin.masknest_cmyk254",
            vec![cmyk],
            bytes([254, 254, 254, 0], "k"),
        ),
        (
            "col.masknestbuf.rgb_cmyk",
            vec![rgb, cmyk],
            "0.3 0.1 0.7 0.5 k 0 0 16 16 re f".into(),
        ),
        (
            "col.masknestbuf.cmyk_gray",
            vec![cmyk, gray],
            "0.5 g 0 0 16 16 re f".into(),
        ),
    ];
    rows.into_iter()
        .map(|(cell, chain, content)| {
            let mut o = Objs::default();
            // The innermost group first: each outer group calls the one inside it.
            let (mut resources, mut content) = (lab.to_string(), content);
            for cs in chain.iter().rev() {
                let inner = o.add(form(
                    &format!("/Group << /S /Transparency /I true /CS {cs} >>"),
                    &resources,
                    &content,
                ));
                resources = format!("/XObject << /In {inner} >>");
                content = "/In Do".to_string();
            }
            let res = mask_gs(&mut o, "/DeviceGray", "0", &resources, &content);
            page(
                cell.into(),
                &res,
                format!("/GS gs {FILL}").as_bytes(),
                o,
                "",
            )
        })
        .collect()
}

/// `/S /Alpha` soft mask groups with `/CS` excluded by §11.6.6, Table 145.
fn alpha_mask_rows() -> Vec<Page> {
    let cases = [
        M::Gray,
        M::Lab,
        M::IccLab,
        M::Indexed,
        M::PatCol,
        M::Sep,
        M::DevN,
        M::NChannel,
    ];
    cases
        .into_iter()
        .map(|m| {
            let mut o = Objs::default();
            let sp = space(m, &mut o);
            let fm = o.add(form(
                &format!("/Group << /S /Transparency /CS {} >>", sp.cs),
                "/ExtGState << /A << /ca 0.5 >> >>",
                "/A gs 0.6 g 0 0 16 16 re f",
            ));
            let res =
                format!("/ExtGState << /GS << /SMask << /Type /Mask /S /Alpha /G {fm} >> >> >>");
            page(
                format!("col.maskcs_alpha.{}", m.id()),
                &res,
                format!("/GS gs {FILL}").as_bytes(),
                o,
                "",
            )
        })
        .collect()
}

/// Soft mask group `/CS` as Separation with broken alternates (§8.6.6.4, §11.6.6).
fn sep_broken_alt_mask_rows() -> Vec<Page> {
    let mut out = Vec::new();
    let cases = [
        ("sep_bad_icc", true, true, "not_an_icc_profile".as_bytes()),
        ("sep_bad_lab", false, true, b""),
        ("sep_cal_nowp", false, false, b""),
    ];
    for (id, bad_icc, range3, icc_bytes) in cases {
        let mut o = Objs::default();
        let fn_body = if range3 {
            b"{ dup dup }".as_slice()
        } else {
            b"{ }"
        };
        let range = if range3 { "0 1 0 1 0 1" } else { "0 1" };
        let fn_id = o.add(stream(
            &format!("/FunctionType 4 /Domain [0 1] /Range [{range}]"),
            fn_body,
        ));
        let alt = if bad_icc {
            let icc = o.add(stream("/N 3", icc_bytes));
            format!("[/ICCBased {icc}]")
        } else if range3 {
            "[/Lab << >>]".to_string()
        } else {
            "[/CalGray << >>]".to_string()
        };
        let cs = format!("[/Separation /SpotA {alt} {fn_id}]");
        let res = mask_gs(&mut o, &cs, "0", "", "0.6 g 0 0 16 16 re f");
        out.push(page(
            format!("col.maskcs.{id}"),
            &res,
            format!("/GS gs {FILL}").as_bytes(),
            o,
            "",
        ));
    }
    out
}

pub fn pages() -> Vec<Page> {
    let mut out = Vec::new();
    for p in PLACES {
        for m in MEMBERS {
            out.push(place(p, m));
        }
    }
    out.extend(shading_types());
    out.extend(defaults());
    out.extend(inline());
    out.extend(broken());
    out.extend(group_space_rows());
    out.extend(icc_range_rows());
    out.extend(twins());
    out.extend(review_rows());
    out.extend(patinit());
    out.extend(pattern_refused());
    out.extend(nested_mask_rows());
    out.extend(alpha_mask_rows());
    out.extend(sep_broken_alt_mask_rows());
    out
}
