//! Process names in Separation and DeviceN, `/All`, the profiles sRGB, WideGamut, sGrey, PSO,
//! ISOcoated in the `/CS` of groups and masks, Cal in a mask.
//!
//!
//!
//!
//! The file layout: 1 — the catalog, 2 — the pages, 3 — the page, 4 — the content, 5 — the shared
//! resource dictionary (the page and all forms refer to it; one space — one entry), from 6 —
//! profiles, functions, forms, images — as needed.

use std::collections::{BTreeMap, BTreeSet};

use crate::common::{GREY, ISOCOATED, PSO, SRGB, stream};

const WIDE: &[u8] = include_bytes!("../../../ifpdf-color/src/group/WideGamutCompat-v4.icc");

pub const TILE: u32 = 20;
pub const STEP: u32 = 30;
/// Registration of the spot colourant `SpotA`.
pub const SPOT_REG: &str = "q /SpA cs 0.3 scn 0 0 2 2 re f Q";

/// A type 2 function, N 1.
pub fn f2(c0: &str, c1: &str) -> String {
    format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
}

const CAL_RGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] /Matrix \
                       [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]";
const CAL_GRAY: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>]";

/// A one-page document.
#[derive(Default)]
pub struct Doc {
    /// Objects from number 6.
    objects: Vec<Vec<u8>>,
    named: BTreeMap<&'static str, u32>,
    spaces: BTreeSet<&'static str>,
    /// Spaces outside the catalog: the resource name → an array (bombs A5).
    custom: BTreeMap<String, String>,
    xobjects: BTreeMap<String, u32>,
    extg: BTreeMap<String, String>,
    shadings: BTreeMap<String, u32>,
}

impl Doc {
    pub fn new() -> Doc {
        Doc::default()
    }

    /// A new object; its number.
    pub fn obj(&mut self, body: Vec<u8>) -> u32 {
        self.objects.push(body);
        5 + self.objects.len() as u32
    }

    fn once(&mut self, key: &'static str, make: impl FnOnce() -> Vec<u8>) -> u32 {
        if let Some(&id) = self.named.get(key) {
            return id;
        }
        let id = self.obj(make());
        self.named.insert(key, id);
        id
    }

    /// `[/ICCBased N 0 R]` of a fixture profile: S — sRGB, W — WideGamut, P — PSO, G — sGrey, I —
    /// ISOcoated (the output).
    pub fn icc(&mut self, key: &'static str) -> String {
        let (n, data): (u8, &[u8]) = match key {
            "S" => (3, SRGB),
            "W" => (3, WIDE),
            "P" => (4, PSO),
            "G" => (1, GREY),
            "I" => (4, ISOCOATED),
            other => panic!("profile {other}"),
        };
        let id = self.once(key, || stream(&format!("/N {n}"), data));
        format!("[/ICCBased {id} 0 R]")
    }

    fn calc(&mut self, key: &'static str, domain: &str, body: &str) -> u32 {
        let dict = format!("/FunctionType 4 /Domain {domain} /Range [0 1 0 1 0 1 0 1]");
        self.once(key, || stream(&dict, body.as_bytes()))
    }

    /// The space array by resource name.
    pub fn array(&mut self, name: &str) -> String {
        match name {
            "SepCm" => format!(
                "[/Separation /Cyan /DeviceCMYK {}]",
                f2("0 0 0 0", "0 1 0 0")
            ),
            "SepKg" => format!("[/Separation /Black /DeviceGray {}]", f2("1", "0")),
            "SepKk" => format!(
                "[/Separation /Black /DeviceCMYK {}]",
                f2("0 0 0 0", "0 0 0 1")
            ),
            "SepMr" => format!("[/Separation /Magenta /DeviceRGB {}]", f2("1 1 1", "1 0 1")),
            "SepYi" => format!(
                "[/Separation /Yellow {} {}]",
                self.icc("S"),
                f2("1 1 1", "0.2 0.4 1")
            ),
            "DnCMY" => {
                let f = self.calc("FN_CMY", "[0 1 0 1 0 1]", "{ 3 1 roll 0 }");
                format!("[/DeviceN [/Cyan /Magenta /Yellow] /DeviceCMYK {f} 0 R]")
            }
            "DnCA" => {
                let f = self.calc("FN_CA", "[0 1 0 1]", "{ exch 0 0 }");
                format!("[/DeviceN [/Cyan /SpotA] /DeviceCMYK {f} 0 R]")
            }
            "DnAll" => {
                let f = self.calc("FN_ALL", "[0 1]", "{ 0 exch 0 0 }");
                format!("[/DeviceN [/All] /DeviceCMYK {f} 0 R]")
            }
            "AllM" => format!(
                "[/Separation /All /DeviceCMYK {}]",
                f2("0 0 0 0", "0 1 0 0")
            ),
            "AllKi" => format!(
                "[/Separation /All /DeviceCMYK {}]",
                f2("0 0 0 1", "0 0 0 0")
            ),
            "AllG" => format!("[/Separation /All /DeviceGray {}]", f2("1", "0")),
            "AllCal" => format!("[/Separation /All {CAL_RGB} {}]", f2("1 1 1", "0 0.5 1")),
            "SpA" => format!(
                "[/Separation /SpotA /DeviceCMYK {}]",
                f2("0 0 0 0", "0 0 1 0")
            ),
            "SepCal" => format!("[/Separation /SpotA {CAL_RGB} {}]", f2("1 1 1", "0 0.5 1")),
            "IdxC" => format!(
                "[/Indexed [/Separation /Cyan /DeviceCMYK {}] 1 <00FF>]",
                f2("0 0 0 0", "0 1 0 0")
            ),
            "IdxCal" => format!("[/Indexed {CAL_RGB} 1 <000000FF8040>]"),
            "iccS" => self.icc("S"),
            "iccW" => self.icc("W"),
            "iccP" => self.icc("P"),
            "iccG" => self.icc("G"),
            "iccI" => self.icc("I"),
            "CalRGB" => CAL_RGB.into(),
            "CalGray" => CAL_GRAY.into(),
            "Lab" => LAB.into(),
            other => panic!("space {other}"),
        }
    }

    /// `/name cs` with a space entry in the resources.
    pub fn cs(&mut self, name: &'static str) -> String {
        self.spaces.insert(name);
        format!("/{name} cs")
    }

    /// A space outside the catalog under the name `name` (bombs A5); `/name cs`.
    #[allow(dead_code)] // only `group_color_robust.rs`
    pub fn custom(&mut self, name: &str, array: String) -> String {
        self.custom.insert(name.to_string(), array);
        format!("/{name} cs")
    }

    /// The `/CS` of a group: a Device family — by name, the rest — by array (a resource name in
    /// `/CS` is not allowed by the standard).
    pub fn group_cs(&mut self, cs: &str) -> String {
        if cs.starts_with("/Device") {
            cs.to_string()
        } else {
            self.array(cs)
        }
    }

    /// A transparency group dictionary.
    pub fn group(&mut self, cs: Option<&str>, isolated: bool, knockout: bool) -> String {
        let cs = cs.map(|cs| format!(" /CS {}", self.group_cs(cs)));
        format!(
            "<< /S /Transparency /I {isolated}{} {}>>",
            cs.unwrap_or_default(),
            if knockout { "/K true " } else { "" }
        )
    }

    /// A form with shared resources; the name in `/XObject`.
    pub fn form(&mut self, content: &str, w: u32, h: u32, group: Option<&str>) -> String {
        let g = group.map(|g| format!(" /Group {g}")).unwrap_or_default();
        let id = self.obj(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 {w} {h}]{g} /Resources 5 0 R"),
            content.as_bytes(),
        ));
        let name = format!("Fm{id}");
        self.xobjects.insert(name.clone(), id);
        name
    }

    /// An 8-bit `w × h` image in the space `space` (array or name); the name in `/XObject`.
    pub fn image(&mut self, space: &str, w: u32, h: u32, data: &[u8]) -> String {
        let id = self.obj(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /BitsPerComponent 8 \
                 /ColorSpace {space}"
            ),
            data,
        ));
        let name = format!("Im{id}");
        self.xobjects.insert(name.clone(), id);
        name
    }

    /// An axial shading; the name in `/Shading`.
    pub fn shading(&mut self, dict: &str) -> String {
        let id = self.obj(dict.as_bytes().to_vec());
        let name = format!("Sh{id}");
        self.shadings.insert(name.clone(), id);
        name
    }

    /// An `ExtGState` entry; its name.
    pub fn extg(&mut self, name: &str, body: &str) -> String {
        self.extg.insert(name.to_string(), body.to_string());
        name.to_string()
    }

    /// A file: a `w × h` pt page, page keys `page` (group and the rest), content.
    pub fn finish(mut self, page: &str, content: &str, w: u32, h: u32) -> Vec<u8> {
        let mut spaces = String::new();
        for name in std::mem::take(&mut self.spaces) {
            let array = self.array(name);
            spaces.push_str(&format!("/{name} {array} "));
        }
        for (name, array) in &self.custom {
            spaces.push_str(&format!("/{name} {array} "));
        }
        let mut extg = String::from(
            "/Unused << /ca 0.5 >> /Half << /ca 0.5 >> /Op << /op true /OP true /OPM 1 >> \
             /Mul << /BM /Multiply >> /Dif << /BM /Difference >> ",
        );
        for (name, body) in &self.extg {
            extg.push_str(&format!("/{name} {body} "));
        }
        let xobjects: String = self
            .xobjects
            .iter()
            .map(|(name, id)| format!("/{name} {id} 0 R "))
            .collect();
        let shadings: String = self
            .shadings
            .iter()
            .map(|(name, id)| format!("/{name} {id} 0 R "))
            .collect();
        let resources = format!(
            "<< /ColorSpace << {spaces}>> /ExtGState << {extg}>> /XObject << {xobjects}>> \
             /Shading << {shadings}>> >>"
        );
        let mut objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] {page} /Resources 5 0 R \
                 /Contents 4 0 R >>"
            )
            .into_bytes(),
            stream("", content.as_bytes()),
            resources.into_bytes(),
        ];
        objects.extend(self.objects);
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

/// Tiles in a row: the painting `paint` of each — `q <paint> x 5 20 20 re f Q`.
pub fn tiles(paints: &[String]) -> String {
    paints
        .iter()
        .enumerate()
        .map(|(i, p)| format!("q {p} {} 5 {TILE} {TILE} re f Q\n", 5 + i as u32 * STEP))
        .collect()
}

/// The page width of a row of `n` tiles.
pub fn width(n: usize) -> u32 {
    10 + STEP * n as u32
}

/// A 16 × 16 grid of 5 × 5 pt cells.
pub fn grid(paints: &[String]) -> String {
    paints
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (x, y) = ((i % 16) * 5, (i / 16) * 5);
            format!("q {p} {x} {y} 5 5 re f Q\n")
        })
        .collect()
}

/// A PDF number for tone i/255: 6 decimal places (as `lib.byte_value`).
pub fn byte_tone(i: u32) -> String {
    let s = format!("{:.6}", f64::from(i) / 255.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() { "0".into() } else { s.into() }
}

/// The contexts of kinds P and A and own ones: `koRGB` — an isolated RGB knockout group, `niRGB` —
/// a non-isolated group without `/CS` inside an isolated RGB one.
pub const CONTEXTS: [&str; 12] = [
    "page", "pgRGB", "fRGB", "fGray", "ficcS", "ficcW", "ficcG", "ficcI", "fCMYK", "fRGBni",
    "fnone", "nest",
];

/// A page: the body `body` (`w × h` pt) in the context `ctx`; the spot colourant `SpotA` — in the
/// corner.
pub fn in_context(mut doc: Doc, ctx: &str, body: &str, w: u32, h: u32) -> Vec<u8> {
    doc.cs("SpA");
    let page_group = |cs: &str| format!("/Group << /S /Transparency /CS {cs} >>");
    match ctx {
        "page" => doc.finish("", &format!("{SPOT_REG}\n{body}"), w, h),
        "pgRGB" => doc.finish(
            &page_group("/DeviceRGB"),
            &format!("{SPOT_REG}\n{body}"),
            w,
            h,
        ),
        "pgGray" => doc.finish(
            &page_group("/DeviceGray"),
            &format!("{SPOT_REG}\n{body}"),
            w,
            h,
        ),
        _ => {
            let form = wrap(&mut doc, ctx, body, w, h);
            doc.finish("", &format!("{SPOT_REG}\n/{form} Do"), w, h)
        }
    }
}

/// A form of the context `ctx` with the body `body`; the form's name.
pub fn wrap(doc: &mut Doc, ctx: &str, body: &str, w: u32, h: u32) -> String {
    let (cs, isolated, knockout): (Option<&str>, bool, bool) = match ctx {
        "fRGB" => (Some("/DeviceRGB"), true, false),
        "fGray" => (Some("/DeviceGray"), true, false),
        "fCMYK" => (Some("/DeviceCMYK"), true, false),
        "ficcS" => (Some("iccS"), true, false),
        "ficcW" => (Some("iccW"), true, false),
        "ficcP" => (Some("iccP"), true, false),
        "ficcG" => (Some("iccG"), true, false),
        "ficcI" => (Some("iccI"), true, false),
        "fRGBni" => (Some("/DeviceRGB"), false, false),
        "fnone" => (None, true, false),
        "koRGB" => (Some("/DeviceRGB"), true, true),
        "nest" => {
            let inner = doc.group(Some("/DeviceCMYK"), true, false);
            let inner = doc.form(body, w, h, Some(&inner));
            let outer = doc.group(Some("/DeviceRGB"), true, false);
            return doc.form(&format!("/{inner} Do"), w, h, Some(&outer));
        }
        "niRGB" => {
            let inner = doc.form(body, w, h, Some("<< /S /Transparency >>"));
            let outer = doc.group(Some("/DeviceRGB"), true, false);
            return doc.form(&format!("/{inner} Do"), w, h, Some(&outer));
        }
        other => panic!("context {other}"),
    };
    let group = doc.group(cs, isolated, knockout);
    doc.form(body, w, h, Some(&group))
}

/// A soft mask over K 100 % over the whole page.
#[derive(Clone, Debug)]
pub struct MaskSpec {
    /// The `/CS` of a mask group (a Device family name or a resource name); `None` — no `/CS`.
    pub cs: Option<&'static str>,
    /// The space key: `CS` or `ColorSpace`.
    pub key: &'static str,
    pub bc: Option<&'static str>,
    /// The `/S` of a mask.
    pub subtype: &'static str,
    /// The `/S` of the mask's `/Group` dictionary: `Some("Transparency")`, `Some("Foo")`, `None` —
    /// no `/S`.
    pub group_s: Option<&'static str>,
}

impl MaskSpec {
    pub fn luminosity(cs: Option<&'static str>, bc: Option<&'static str>) -> MaskSpec {
        MaskSpec {
            cs,
            key: "CS",
            bc,
            subtype: "Luminosity",
            group_s: Some("Transparency"),
        }
    }
}

/// A page with a soft mask `mask` over K 100 %; the mask content — `body`.
pub fn mask_page(mut doc: Doc, mask: &MaskSpec, body: &str, w: u32, h: u32) -> Vec<u8> {
    let s = mask
        .group_s
        .map(|s| format!("/S /{s} "))
        .unwrap_or_default();
    let cs = mask
        .cs
        .map(|cs| format!("/{} {} ", mask.key, doc.group_cs(cs)))
        .unwrap_or_default();
    let group = format!("<< {s}{cs}>>");
    let form = doc.form(body, w, h, Some(&group));
    let id = doc.xobjects[&form];
    let bc = mask.bc.map(|bc| format!(" /BC {bc}")).unwrap_or_default();
    doc.extg(
        "SM",
        &format!(
            "<< /SMask << /Type /Mask /S /{} /G {id} 0 R{bc} >> >>",
            mask.subtype
        ),
    );
    doc.finish("", &format!("q /SM gs 0 0 0 1 k 0 0 {w} {h} re f Q"), w, h)
}
