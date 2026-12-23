//! The inputs of the gs measurements of S1-57 in Rust (brief S1-57, 'Principle', (b)): the same
//! objects that are built by `docs/tasks/S1-57/method/s157_gs_probe.py` (`types`, `flags`,
//! `widgets`, `needapp`, `oc`, `geom`, `order`, `hidden`, `preshid`) and `s157_gs_probe_review.py`
//! (`popup`, `pairs`, `acro`, `zero`): the same object numbers, subtypes, flags and appearances.
//! Object 1 is the catalog, 2 the tree, 3 the page, 4 the content, then in the order of `add`. Each
//! annotation has its own appearance: the fill `R 0.5 0.25 rg`, R = the appearance number / 64.
//!
//! The module is included by the tests `edit_annots.rs`, `ifpdf-model/tests/annots_purpose.rs` and
//! `ifpdf-render/tests/annots_stamp.rs` (`#[path]`); it has no tests of its own, and it lies as
//! `mod.rs` in a folder so that Cargo does not make an empty target of it.
#![allow(dead_code)]

/// An input annotation.
#[derive(Clone, Debug)]
pub struct Annot {
    /// The object number.
    pub id: u32,
    pub subtype: String,
    /// The appearance number (R = number / 64); `None`: without an appearance.
    pub view: Option<u32>,
    /// Stands in the `/Annots` of the page.
    pub listed: bool,
}

/// An input: the bytes and its annotations in creation order.
#[derive(Clone, Debug)]
pub struct Input {
    pub bytes: Vec<u8>,
    pub annots: Vec<Annot>,
}

impl Input {
    /// The numbers of the `/Annots` annotations in order.
    pub fn listed(&self) -> Vec<u32> {
        self.annots
            .iter()
            .filter(|a| a.listed)
            .map(|a| a.id)
            .collect()
    }

    /// The number of the annotation with the appearance `view`.
    pub fn by_view(&self, view: u32) -> u32 {
        self.annots
            .iter()
            .find(|a| a.view == Some(view))
            .map(|a| a.id)
            .unwrap_or_else(|| panic!("no annotation with the appearance {view}"))
    }

    /// The number of the first annotation of the subtype `subtype`.
    pub fn by_subtype(&self, subtype: &str) -> u32 {
        self.annots
            .iter()
            .find(|a| a.subtype == subtype)
            .map(|a| a.id)
            .unwrap_or_else(|| panic!("no annotation {subtype}"))
    }
}

/// A stream as in the scripts.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A PDF from bodies in order (the number = the place + 1), a classic table.
pub fn pdf(objects: &[Vec<u8>], version: &str) -> Vec<u8> {
    let mut out = format!("%PDF-{version}\n").into_bytes();
    out.extend_from_slice(b"%\xe2\xe3\xcf\xd3\n");
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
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

/// A builder like the `Doc` of the scripts.
pub struct Doc {
    pub objs: Vec<Vec<u8>>,
    pub page_extra: String,
    pub cat_extra: String,
    pub annots: Vec<u32>,
    pub fields: Vec<u32>,
    pub made: Vec<Annot>,
    pub version: String,
}

impl Doc {
    pub fn new() -> Doc {
        Doc::with_content(b"0 g 0 190 200 2 re f\n")
    }

    pub fn with_content(content: &[u8]) -> Doc {
        Doc {
            objs: vec![Vec::new(), Vec::new(), Vec::new(), stream("", content)],
            page_extra: String::new(),
            cat_extra: String::new(),
            annots: Vec::new(),
            fields: Vec::new(),
            made: Vec::new(),
            version: String::from("1.7"),
        }
    }

    pub fn add(&mut self, body: Vec<u8>) -> u32 {
        self.objs.push(body);
        self.objs.len() as u32
    }

    /// A number for a body that will be written later.
    pub fn reserve(&mut self) -> u32 {
        self.add(Vec::new())
    }

    pub fn set(&mut self, id: u32, body: Vec<u8>) {
        self.objs[id as usize - 1] = body;
    }

    /// The appearance number `number`: a square of the colour `number / 64 0.5 0.25`.
    pub fn ap(&mut self, number: u32, extra: &str) -> u32 {
        self.ap_bbox(number, "[0 0 20 20]", extra)
    }

    pub fn ap_bbox(&mut self, number: u32, bbox: &str, extra: &str) -> u32 {
        let data = format!("{} 0.5 0.25 rg 2 2 16 16 re f", f64::from(number) / 64.0);
        self.add(stream(
            &format!("/Type /XObject /Subtype /Form /BBox {bbox} /Resources << >> {extra}"),
            data.as_bytes(),
        ))
    }

    /// An annotation: the body, the subtype, the appearance number; `listed`: in `/Annots`.
    pub fn annot(&mut self, body: String, subtype: &str, view: Option<u32>, listed: bool) -> u32 {
        let id = self.add(body.into_bytes());
        if listed {
            self.annots.push(id);
        }
        self.made.push(Annot {
            id,
            subtype: subtype.to_string(),
            view,
            listed,
        });
        id
    }

    pub fn build(mut self, acro_extra: &str) -> Input {
        let refs = |ids: &[u32]| {
            ids.iter()
                .map(|n| format!("{n} 0 R"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let annots = if self.annots.is_empty() {
            String::new()
        } else {
            format!("/Annots [{}]", refs(&self.annots))
        };
        let acro = if !self.fields.is_empty() || !acro_extra.is_empty() {
            format!(
                "/AcroForm << /Fields [{}] {acro_extra} >>",
                refs(&self.fields)
            )
        } else {
            String::new()
        };
        self.objs[0] = format!(
            "<< /Type /Catalog /Pages 2 0 R {acro} {} >>",
            self.cat_extra
        )
        .into_bytes();
        self.objs[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
        self.objs[2] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
             /Contents 4 0 R {annots} {} >>",
            self.page_extra
        )
        .into_bytes();
        Input {
            bytes: pdf(&self.objs, &self.version),
            annots: self.made,
        }
    }
}

impl Default for Doc {
    fn default() -> Self {
        Doc::new()
    }
}

/// The `/Rect` of the place `i` (as the `rect` of the scripts).
pub fn rect(i: u32) -> String {
    let x = 10 + (i % 8) * 22;
    let y = 10 + (i / 8) * 22;
    format!("[{x} {y} {} {}]", x + 20, y + 20)
}

/// The subtypes `types` in order (the appearance number is the place from 1).
pub const TYPES: [&str; 29] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "Polygon",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Caret",
    "Ink",
    "FileAttachment",
    "Sound",
    "Screen",
    "PrinterMark",
    "Watermark",
    "Redact",
    "Popup",
    "Widget",
    "Movie",
    "TrapNet",
    "Unknown1",
    "3D",
    "Projection",
    "RichMedia",
];

/// `types` with the `/F` of a subtype by `flag` and without the subtypes `skip`.
fn typed(flag: &dyn Fn(&str) -> u32, skip: &[&str]) -> Input {
    let mut d = Doc::new();
    for (i, t) in TYPES.iter().enumerate() {
        let i = i as u32 + 1;
        if skip.contains(t) {
            continue;
        }
        let ap = d.ap(i, "");
        let extra = match *t {
            "Widget" => format!("/FT /Tx /T (w{i}) "),
            "Popup" => String::from("/Open true "),
            "Link" => String::from("/Border [0 0 0] "),
            _ => String::new(),
        };
        let n = d.annot(
            format!(
                "<< /Type /Annot /Subtype /{t} /Rect {} /F {} {extra}/AP << /N {ap} 0 R >> >>",
                rect(i),
                flag(t)
            ),
            t,
            Some(i),
            true,
        );
        if *t == "Widget" {
            d.fields.push(n);
        }
    }
    d.build("")
}

/// All types with an appearance and `/F 4`; the widget is a field of `/AcroForm`.
pub fn types() -> Input {
    typed(&|_| 4, &[])
}

/// `types` without the subtypes `skip`.
pub fn types_without(skip: &[&str]) -> Input {
    typed(&|_| 4, skip)
}

/// Set D (measurement §1 item 1): for the input `hidden`; the test expectations hold their own
/// copy.
const D_INPUT: [&str; 18] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Sound",
    "Popup",
    "Movie",
    "TrapNet",
];

/// Outside D everything is invisible: D is `/F 4`, the others (and the widget) are `/F 0`.
pub fn hidden() -> Input {
    typed(&|t| if D_INPUT.contains(&t) { 4 } else { 0 }, &[])
}

/// Only `Square`, `Link`, `Text` are visible; the others (and the widget) are `/F 0`.
pub fn preshid() -> Input {
    typed(
        &|t| {
            if ["Square", "Link", "Text"].contains(&t) {
                4
            } else {
                0
            }
        },
        &[],
    )
}

/// The `/F` of the `flags` cases in order: `/F 4`, `0`, `6`, `36`, none, `5`, `260`.
pub const FLAGS: [Option<u32>; 7] = [
    Some(4),
    Some(0),
    Some(6),
    Some(36),
    None,
    Some(5),
    Some(260),
];

/// `Square` and `Widget` with different `/F`; a `Link` without an appearance with `/F 4` (if
/// `link`).
pub fn flags_with(link: bool) -> Input {
    let mut d = Doc::new();
    let mut i = 0;
    for kind in ["Square", "Widget"] {
        for f in FLAGS {
            i += 1;
            let ap = d.ap(i, "");
            let f = f.map(|f| format!("/F {f}")).unwrap_or_default();
            let extra = if kind == "Widget" {
                format!("/FT /Tx /T (w{i}) ")
            } else {
                String::new()
            };
            let n = d.annot(
                format!(
                    "<< /Type /Annot /Subtype /{kind} /Rect {} {f} {extra}/AP << /N {ap} 0 R >> >>",
                    rect(i)
                ),
                kind,
                Some(i),
                true,
            );
            if kind == "Widget" {
                d.fields.push(n);
            }
        }
    }
    i += 1;
    if link {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Link /Rect {} /F 4 /A << /S /URI /URI (http://e.x) >> >>",
                rect(i)
            ),
            "Link",
            None,
            true,
        );
    }
    d.build("")
}

pub fn flags() -> Input {
    flags_with(true)
}

/// Fields: a checkbox `/AS`, a field without an appearance with `/V` and `/DA` (if `noap`), an
/// orphan, a field with two widgets, a font only in `/DR`.
pub fn widgets_with(noap: bool) -> Input {
    let mut d = Doc::new();
    let (on, off) = (d.ap(1, ""), d.ap(2, ""));
    let n = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /V /Off /AS /Off /F 4 \
             /Rect {} /AP << /N << /On {on} 0 R /Off {off} 0 R >> >> >>",
            rect(1)
        ),
        "Widget",
        Some(2),
        true,
    );
    d.fields.push(n);
    if noap {
        let n = d.annot(
            String::from(
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (noap) /V (Hello) \
                 /DA (/Helv 10 Tf 0 g) /F 4 /Rect [10 60 100 80] >>",
            ),
            "Widget",
            None,
            true,
        );
        d.fields.push(n);
    }
    let ap = d.ap(4, "");
    let n = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (orphan) /F 4 /P 3 0 R \
             /Rect {} /AP << /N {ap} 0 R >> >>",
            rect(4)
        ),
        "Widget",
        Some(4),
        false,
    );
    d.fields.push(n);
    let base = d.objs.len() as u32;
    let parent = d.add(
        format!(
            "<< /FT /Tx /T (two) /Kids [{} 0 R {} 0 R] >>",
            base + 4,
            base + 5
        )
        .into_bytes(),
    );
    let (a5, a6) = (d.ap(5, ""), d.ap(6, ""));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /Parent {parent} 0 R /F 4 /Rect {} \
             /AP << /N {a5} 0 R >> >>",
            rect(5)
        ),
        "Widget",
        Some(5),
        true,
    );
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /Parent {parent} 0 R /F 4 /Rect {} \
             /AP << /N {a6} 0 R >> >>",
            rect(6)
        ),
        "Widget",
        Some(6),
        true,
    );
    d.fields.push(parent);
    let font = d.add(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    let ap7 = d.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 60 20] /Resources << >>",
        b"0.109375 0.5 0.25 rg 2 2 4 4 re f BT /Helv 10 Tf 2 6 Td (DRfont) Tj ET",
    ));
    let n = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (dr) /V (DRfont) /F 4 \
             /Rect [100 100 160 120] /AP << /N {ap7} 0 R >> >>"
        ),
        "Widget",
        Some(7),
        true,
    );
    d.fields.push(n);
    d.build(&format!(
        "/DR << /Font << /Helv {font} 0 R >> >> /DA (/Helv 0 Tf 0 g)"
    ))
}

pub fn widgets() -> Input {
    widgets_with(true)
}

/// `/NeedAppearances true`: the field appearance and the `/V` differ.
pub fn needapp() -> Input {
    let mut d = Doc::new();
    let font = d.add(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    let ap = d.ap(1, "");
    let n = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (na) /V (NewValue) \
             /DA (/Helv 10 Tf 0 g) /F 4 /Rect [10 10 120 30] /AP << /N {ap} 0 R >> >>"
        ),
        "Widget",
        Some(1),
        true,
    );
    d.fields.push(n);
    d.build(&format!(
        "/NeedAppearances true /DR << /Font << /Helv {font} 0 R >> >>"
    ))
}

/// The `/OC` of an annotation (the layer is off) and the `/OC` of the appearance stream.
pub fn oc() -> Input {
    let mut d = Doc::new();
    let ocg = d.add(b"<< /Type /OCG /Name (off) >>".to_vec());
    d.cat_extra = format!("/OCProperties << /OCGs [{ocg} 0 R] /D << /OFF [{ocg} 0 R] >> >>");
    let ap1 = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect {} /F 4 /OC {ocg} 0 R /AP << /N {ap1} 0 R >> >>",
            rect(1)
        ),
        "Square",
        Some(1),
        true,
    );
    let ap2 = d.ap(2, &format!("/OC {ocg} 0 R"));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect {} /F 4 /AP << /N {ap2} 0 R >> >>",
            rect(2)
        ),
        "Square",
        Some(2),
        true,
    );
    let ap3 = d.ap(3, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect {} /F 4 /AP << /N {ap3} 0 R >> >>",
            rect(3)
        ),
        "Square",
        Some(3),
        true,
    );
    d.build("")
}

/// An appearance with a rotated `/Matrix`; a page with an unclosed `q` and `cm`.
pub fn geom() -> Input {
    let mut d = Doc::with_content(b"q 2 0 0 2 0 0 cm 0 g 0 90 100 1 re f\n");
    let ap = d.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Matrix [0 1 -1 0 0 0] \
         /Resources << >>",
        b"0.015625 0.5 0.25 rg -10 -10 60 40 re f",
    ));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [20 20 40 60] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    d.build("")
}

/// A `Square` under a `Stamp`, they intersect.
pub fn order() -> Input {
    let mut d = Doc::new();
    let (a1, a2) = (d.ap(1, ""), d.ap(2, ""));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N {a1} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [30 30 70 70] /F 4 /AP << /N {a2} 0 R >> >>"
        ),
        "Stamp",
        Some(2),
        true,
    );
    d.build("")
}

/// Popups without a parent, with an appearance: 1 without `/Open`, 2 `/Open false`, 3 `/Open true`,
/// 4 `/F 0 /Open true`; `skip` is which ones are absent.
pub fn popup_without(skip: &[u32]) -> Input {
    let mut d = Doc::new();
    for (k, extra) in [
        (1, ""),
        (2, "/Open false"),
        (3, "/Open true"),
        (4, "/Open true"),
    ] {
        if skip.contains(&k) {
            continue;
        }
        let f = if k == 4 { "/F 0" } else { "/F 4" };
        let ap = d.ap(k, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Popup /Rect {} {f} {extra} /AP << /N {ap} 0 R >> >>",
                rect(k)
            ),
            "Popup",
            Some(k),
            true,
        );
    }
    d.build("")
}

pub fn popup() -> Input {
    popup_without(&[])
}

/// A 'parent, popup' pair (`/Popup` and `/Parent` pointing at each other).
fn pair(d: &mut Doc, parent: &str, k_parent: u32, k_popup: u32, extra: &str) {
    let pop = d.reserve();
    let ap = d.ap(k_parent, "");
    let par = d.annot(
        format!(
            "<< /Type /Annot /Subtype /{parent} /Rect {} /F 4 {extra} /Popup {pop} 0 R \
             /AP << /N {ap} 0 R >> >>",
            rect(k_parent)
        ),
        parent,
        Some(k_parent),
        true,
    );
    let ap = d.ap(k_popup, "");
    d.set(
        pop,
        format!(
            "<< /Type /Annot /Subtype /Popup /Rect {} /F 4 /Open true /Parent {par} 0 R \
             /AP << /N {ap} 0 R >> >>",
            rect(k_popup)
        )
        .into_bytes(),
    );
    d.annots.push(pop);
    d.made.push(Annot {
        id: pop,
        subtype: String::from("Popup"),
        view: Some(k_popup),
        listed: true,
    });
}

/// Pairs: 5–6 is `Polygon` (outside D); 7–8 `Square`; 10–11 `Text`; 9 `Unknown1` with `/F 5`. The
/// `/Annots` order: the parent, the popup.
pub fn pairs() -> Input {
    let mut d = Doc::new();
    pair(&mut d, "Polygon", 5, 6, "/Vertices [0 0 1 1 2 0]");
    pair(&mut d, "Square", 7, 8, "");
    let ap = d.ap(9, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Unknown1 /Rect {} /F 5 /AP << /N {ap} 0 R >> >>",
            rect(9)
        ),
        "Unknown1",
        Some(9),
        true,
    );
    pair(&mut d, "Text", 10, 11, "");
    d.build("")
}

/// `/AcroForm << /Fields [] >>`, no widgets and no annotations.
pub fn acro() -> Input {
    let mut d = Doc::new();
    d.cat_extra = String::from("/AcroForm << /Fields [] >>");
    d.build("")
}

/// 12 is a `Square` with a `/Rect` of zero width; 13 has a `/BBox` of zero width. `skip` is which
/// ones are absent.
pub fn zero_without(skip: &[u32]) -> Input {
    let mut d = Doc::new();
    if !skip.contains(&12) {
        let ap = d.ap(12, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /F 4 /Rect [50 50 50 90] /AP << /N {ap} 0 R >> >>"
            ),
            "Square",
            Some(12),
            true,
        );
    }
    if !skip.contains(&13) {
        let ap = d.ap_bbox(13, "[0 0 0 20]", "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /F 4 /Rect [100 50 120 70] /AP << /N {ap} 0 R >> >>"
            ),
            "Square",
            Some(13),
            true,
        );
    }
    d.build("")
}

pub fn zero() -> Input {
    zero_without(&[])
}
