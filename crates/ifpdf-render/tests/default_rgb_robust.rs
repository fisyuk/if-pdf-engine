//! Robustness and determinism on random inputs — `/DefaultRGB` with random values, free xref
//! entries with a random generation, a Widget without `/AP`, an MMType1 with random program bytes.
//! The outcome of each input is `Ok` or `Err`, no panic; two renders — equal hashes; every
//! hundredth input in four threads — the same hashes. 100,000 inputs of each kind — `#[ignore]`,
//! release:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test default_rgb_robust -- --ignored --nocapture --test-threads=1
//! ```
//!
//! 200 inputs of each kind — in every run.

mod common;

use std::path::PathBuf;

use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, render};

/// A render of the first page: opening and render may refuse but not crash.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

/// An object numbered `5 + objects.len()`.
fn add(pdf: &mut Pdf, body: Vec<u8>) -> usize {
    pdf.objects.push(body);
    4 + pdf.objects.len()
}

fn pick<'a>(rng: &mut Lcg, list: &[&'a str]) -> &'a str {
    list[rng.below(list.len() as u64) as usize]
}

/// A number: usually in [0, 1], sometimes out of range, negative or huge.
fn value(rng: &mut Lcg) -> String {
    match rng.below(10) {
        0 => rng.decimal(-2.0, 0.0),
        1 => rng.decimal(1.0, 3.0),
        2 => pick(
            rng,
            &["0", "1", "1e3", "99999999", "-99999999", ".5", "0.0000001"],
        )
        .into(),
        _ => rng.decimal(0.0, 1.0),
    }
}

fn values(rng: &mut Lcg, n: usize) -> String {
    (0..n).map(|_| value(rng)).collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------- /DefaultRGB

/// A function with `m` inputs and `n` outputs (sometimes of the wrong size or broken).
fn function(pdf: &mut Pdf, rng: &mut Lcg, m: usize, n: usize) -> String {
    let domain = vec!["0 1"; m].join(" ");
    let range = vec!["0 1"; n].join(" ");
    match rng.below(6) {
        0 => format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {} >>",
            values(rng, n),
            values(rng, n),
            rng.decimal(0.0, 3.0)
        ),
        1 | 2 => {
            let mut program = String::from("{ ");
            for _ in 0..m {
                program.push_str(pick(rng, &["pop ", "pop ", "abs pop ", "dup pop pop "]));
            }
            for _ in 0..n {
                program.push_str(&format!("{} ", value(rng)));
            }
            if rng.below(8) == 0 {
                program.push_str(pick(rng, &["add ", "pop ", "exch ", "foo ", "1 0 div "]));
            }
            program.push('}');
            let id = add(
                pdf,
                stream(
                    &format!("/FunctionType 4 /Domain [{domain}] /Range [{range}]"),
                    program.as_bytes(),
                ),
            );
            format!("{id} 0 R")
        }
        3 => {
            let size = vec!["2"; m].join(" ");
            let count = (1usize << m.min(8)) * n;
            let data: Vec<u8> = (0..count).map(|_| rng.below(256) as u8).collect();
            let id = add(
                pdf,
                stream(
                    &format!(
                        "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{size}] \
                         /BitsPerSample 8"
                    ),
                    &data,
                ),
            );
            format!("{id} 0 R")
        }
        4 => pick(rng, &["<< >>", "5", "/Identity", "[]", "999 0 R"]).into(),
        _ => {
            let size = n + rng.below(2) as usize;
            format!(
                "<< /FunctionType 2 /Domain [0 1] /C1 [{}] /N 1 >>",
                values(rng, size)
            )
        }
    }
}

/// An ICC profile: sRGB, gray or garbage, `/N` right or random.
fn icc(pdf: &mut Pdf, rng: &mut Lcg) -> String {
    let (data, n): (Vec<u8>, u32) = match rng.below(5) {
        0 | 1 => (SRGB.to_vec(), 3),
        2 => (GREY.to_vec(), 1),
        3 => {
            let mut data = SRGB.to_vec();
            for _ in 0..1 + rng.below(8) {
                let at = rng.below(data.len() as u64) as usize;
                data[at] = rng.below(256) as u8;
            }
            (data, 3)
        }
        _ => (
            (0..rng.below(300)).map(|_| rng.below(256) as u8).collect(),
            3,
        ),
    };
    let n = if rng.below(6) == 0 {
        rng.below(6) as u32
    } else {
        n
    };
    let mut dict = format!("/N {n}");
    if rng.below(4) == 0 {
        dict.push_str(&format!(" /Range [{}]", values(rng, 2 * n as usize)));
    }
    if rng.below(5) == 0 {
        dict.push_str(&format!(
            " /Alternate {}",
            pick(
                rng,
                &["/DeviceRGB", "/DeviceGray", "/DeviceCMYK", "/Lab", "5 0 R"]
            )
        ));
    }
    let id = add(pdf, stream(&dict, &data));
    format!("{id} 0 R")
}

const INKS: [&str; 9] = [
    "/DA", "/DB", "/DC", "/Cyan", "/Black", "/None", "/All", "/Magenta", "/DA",
];

/// A colour space: everything that can stand in `/DefaultRGB`, valid and invalid.
fn space(pdf: &mut Pdf, rng: &mut Lcg, depth: u32) -> String {
    let alternate = |pdf: &mut Pdf, rng: &mut Lcg| -> String {
        if depth < 2 && rng.below(4) == 0 {
            space(pdf, rng, depth + 1)
        } else {
            pick(
                rng,
                &[
                    "/DeviceRGB",
                    "/DeviceCMYK",
                    "/DeviceGray",
                    "/DeviceRGB",
                    "5 0 R",
                ],
            )
            .into()
        }
    };
    match rng.below(16) {
        0 => pick(
            rng,
            &[
                "/DeviceRGB",
                "/DeviceGray",
                "/DeviceCMYK",
                "/Pattern",
                "/Foo",
                "/Lab",
                "/CalRGB",
                "/Indexed",
            ],
        )
        .into(),
        1..=3 => format!("[/ICCBased {}]", icc(pdf, rng)),
        4 => format!(
            "[/CalRGB << /WhitePoint [{}] /Gamma [{}] /Matrix [{}] >>]",
            pick(rng, &["0.9505 1 1.089", "0.9642 1 0.8249", "0 0 0", "1 2"]),
            values(rng, 3),
            values(rng, 9)
        ),
        5 => format!(
            "[/{} << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]",
            pick(rng, &["CalGray", "Lab"])
        ),
        6 => {
            let hival = rng.below(4);
            let data: String = (0..3 * (hival + 1))
                .map(|_| format!("{:02x}", rng.below(256)))
                .collect();
            format!(
                "[/Indexed {} {hival} <{data}>]",
                pick(rng, &["/DeviceRGB", "/DeviceCMYK", "/Foo"])
            )
        }
        7 | 8 => {
            let alt = alternate(pdf, rng);
            let outputs = 3 + rng.below(2) as usize;
            let f = function(pdf, rng, 1, outputs);
            format!(
                "[/Separation {} {alt} {f}]",
                pick(rng, &["/SA", "/None", "/All", "/Cyan", "/SA"])
            )
        }
        9..=11 => {
            let k = 1 + rng.below(5) as usize;
            let names: Vec<&str> = (0..k).map(|_| pick(rng, &INKS)).collect();
            let alt = alternate(pdf, rng);
            let outputs = 3 + rng.below(2) as usize;
            let f = function(pdf, rng, k, outputs);
            let attrs = if rng.below(5) == 0 {
                " << /Subtype /NChannel >>"
            } else {
                ""
            };
            format!("[/DeviceN [{}] {alt} {f}{attrs}]", names.join(" "))
        }
        12 => format!("[/Pattern {}]", alternate(pdf, rng)),
        13 => pick(
            rng,
            &[
                "5",
                "(RGB)",
                "<< >>",
                "true",
                "null",
                "[]",
                "[/ICCBased]",
                "[/DeviceRGB 1]",
            ],
        )
        .into(),
        14 => pick(rng, &["99999 0 R", "5 0 R", "3 0 R"]).into(),
        _ => {
            let inner = space(pdf, rng, depth + 1);
            let id = add(pdf, inner.into_bytes());
            if rng.below(3) == 0 {
                let outer = add(pdf, format!("{id} 0 R").into_bytes());
                format!("{outer} 0 R")
            } else {
                format!("{id} 0 R")
            }
        }
    }
}

/// The resources `/ColorSpace`: `/DefaultRGB` random, absent, or together with `/DefaultGray`,
/// `/DefaultCMYK`.
fn color_spaces(pdf: &mut Pdf, rng: &mut Lcg) -> String {
    let mut out = String::new();
    if rng.below(5) != 0 {
        out.push_str(&format!("/DefaultRGB {} ", space(pdf, rng, 0)));
    }
    if rng.below(10) == 0 {
        out.push_str("/DefaultGray /DeviceGray ");
    }
    if rng.below(12) == 0 {
        out.push_str(&format!("/DefaultCMYK [/ICCBased {}] ", icc(pdf, rng)));
    }
    format!("/ColorSpace << {out}>>")
}

/// Painting resources: `/XObject`, `/Shading`, `/ExtGState` entries.
#[derive(Default)]
struct Res {
    xobjects: String,
    shadings: String,
    states: String,
}

impl Res {
    fn dict(&self) -> String {
        format!(
            "/XObject << {}>> /Shading << {}>> /ExtGState << {}>>",
            self.xobjects, self.shadings, self.states
        )
    }
}

/// DeviceRGB paintings in all replacement places.
fn paints(pdf: &mut Pdf, rng: &mut Lcg, depth: u32) -> (String, Res) {
    let mut content = String::new();
    let mut resources = Res::default();
    for _ in 0..1 + rng.below(6) {
        let (x, y) = (rng.below(40), rng.below(40));
        match rng.below(10) {
            0 | 1 => content.push_str(&format!("{} rg {x} {y} 8 8 re f\n", values(rng, 3))),
            2 => content.push_str(&format!("{} RG 2 w {x} {y} 8 8 re S\n", values(rng, 3))),
            3 => content.push_str(&format!(
                "/DeviceRGB cs {} sc {x} {y} 8 8 re f\n",
                values(rng, 3)
            )),
            4 => {
                let space = pick(
                    rng,
                    &[
                        "/DeviceRGB",
                        "[/Indexed /DeviceRGB 1 <ff000000ff00>]",
                        "/DeviceRGB",
                    ],
                );
                let data: Vec<u8> = if space.starts_with('[') {
                    vec![0, 1, 1, 0]
                } else {
                    (0..12).map(|_| rng.below(256) as u8).collect()
                };
                let id = add(
                    pdf,
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent \
                             8 /ColorSpace {space}"
                        ),
                        &data,
                    ),
                );
                resources.xobjects.push_str(&format!("/I{id} {id} 0 R "));
                content.push_str(&format!("q 10 0 0 10 {x} {y} cm /I{id} Do Q\n"));
            }
            5 => {
                content.push_str(&format!(
                    "q 10 0 0 10 {x} {y} cm BI /W 2 /H 1 /CS /{} /BPC 8 ID ",
                    pick(rng, &["RGB", "DeviceRGB"])
                ));
                content.push_str("\u{1}\u{2}\u{3}\u{4}\u{5}\u{6}\nEI Q\n");
            }
            6 => {
                let id = add(
                    pdf,
                    format!(
                        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 40 0] /Function \
                         << /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >> >>",
                        values(rng, 3),
                        values(rng, 3)
                    )
                    .into_bytes(),
                );
                resources.shadings.push_str(&format!("/Sh{id} {id} 0 R "));
                content.push_str(&format!("q {x} {y} 8 8 re W n /Sh{id} sh Q\n"));
            }
            7 if depth < 2 => {
                let (inner, inner_res) = paints(pdf, rng, depth + 1);
                let own = match rng.below(3) {
                    // Without `/Resources`: the names are from the caller (the decision of
                    // 2026-11-28); the form's own resources are then not visible, the outcome is
                    // any except a panic.
                    0 => String::new(),
                    1 => format!(
                        "/Resources << {} {} >>",
                        color_spaces(pdf, rng),
                        inner_res.dict()
                    ),
                    _ => format!("/Resources << {} >>", inner_res.dict()),
                };
                let group = if rng.below(4) == 0 {
                    format!(
                        "/Group << /S /Transparency /CS {} >>",
                        pick(rng, &["/DeviceRGB", "/DeviceCMYK", "/DeviceGray"])
                    )
                } else {
                    String::new()
                };
                let id = add(
                    pdf,
                    stream(
                        &format!("/Type /XObject /Subtype /Form /BBox [0 0 50 50] {own} {group}"),
                        inner.as_bytes(),
                    ),
                );
                resources.xobjects.push_str(&format!("/F{id} {id} 0 R "));
                content.push_str(&format!("/F{id} Do\n"));
            }
            8 if depth < 2 => {
                let (inner, inner_res) = paints(pdf, rng, depth + 1);
                let id = add(
                    pdf,
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 50 50] /Group << /S \
                             /Transparency /CS {} >> /Resources << {} >>",
                            pick(rng, &["/DeviceRGB", "/DeviceGray"]),
                            inner_res.dict()
                        ),
                        inner.as_bytes(),
                    ),
                );
                let gs = add(
                    pdf,
                    format!("<< /SMask << /S /Luminosity /G {id} 0 R >> >>").into_bytes(),
                );
                resources.states.push_str(&format!("/G{gs} {gs} 0 R "));
                content.push_str(&format!("q /G{gs} gs 0 0 1 rg {x} {y} 10 10 re f Q\n"));
            }
            _ => content.push_str(&format!(
                "/DeviceRGB CS {} SC 1 w {x} {y} m 40 40 l S\n",
                values(rng, 3)
            )),
        }
    }
    (content, resources)
}

/// A 50 × 50 pt page with a random `/DefaultRGB` and DeviceRGB paintings.
fn default_rgb_page(rng: &mut Lcg) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 50 50", "");
    let spaces = color_spaces(&mut pdf, rng);
    let (content, resources) = paints(&mut pdf, rng, 0);
    pdf.resources = format!("{spaces} {}", resources.dict());
    if rng.below(5) == 0 {
        pdf.page.push_str(&format!(
            " /Group << /S /Transparency /CS {} >>",
            pick(rng, &["/DeviceRGB", "/DeviceCMYK"])
        ));
    }
    pdf.content = content.into_bytes();
    pdf.bytes()
}

// ---------------------------------------------------------------- xref

const XREF_BODY: [&str; 4] = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R >>",
    "<< /Length 26 >>\nstream\n0 0 1 0 k 10 10 20 20 re f\nendstream",
];

/// A classic table: free entries 0 and 5 have a random five-digit generation, the number of the
/// next free one is random.
fn xref_classic(rng: &mut Lcg) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in XREF_BODY.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let x = out.len();
    let free5 = rng.below(2) == 0;
    let size = if free5 { 6 } else { 5 };
    out.extend_from_slice(
        format!(
            "xref\n0 {size}\n{:010} {:05} f \n",
            rng.below(7),
            rng.below(100_000)
        )
        .as_bytes(),
    );
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    if free5 {
        out.extend_from_slice(
            format!("{:010} {:05} f \n", rng.below(7), rng.below(100_000)).as_bytes(),
        );
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n").as_bytes(),
    );
    out
}

/// An xref stream `/W [1 4 w]`, w = 1…8: free entries 0 and 5 have a random generation filling the
/// whole field.
fn xref_stream(rng: &mut Lcg) -> Vec<u8> {
    let width = 1 + rng.below(8) as usize;
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in XREF_BODY.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let free5 = rng.below(2) == 0;
    let n = if free5 { 6 } else { 5 };
    let random = |rng: &mut Lcg| match rng.below(4) {
        0 => u64::MAX,
        1 => 65_535 + rng.below(3),
        _ => rng.next() | (rng.next() << 53),
    };
    let mut rows: Vec<(u8, u64, u64)> = vec![(0, rng.below(7), random(rng))];
    rows.extend(offsets.iter().map(|&o| (1, o as u64, 0)));
    if free5 {
        rows.push((0, rng.below(7), random(rng)));
    }
    let x = out.len();
    rows.push((1, x as u64, 0));
    let mut data = Vec::new();
    for (t, f2, g) in rows {
        data.push(t);
        data.extend_from_slice(&(f2 as u32).to_be_bytes());
        data.extend_from_slice(&g.to_be_bytes()[8 - width..]);
    }
    out.extend_from_slice(
        format!(
            "{n} 0 obj\n<< /Type /XRef /Size {} /W [1 4 {width}] /Root 1 0 R /Length {} >>\n\
             stream\n",
            n + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{x}\n%%EOF\n").as_bytes());
    out
}

fn xref_page(rng: &mut Lcg) -> Vec<u8> {
    if rng.below(2) == 0 {
        xref_classic(rng)
    } else {
        xref_stream(rng)
    }
}

// ---------------------------------------------------------------- Widget

/// A Widget dictionary without `/AP`: random `/FT`, `/F`, `/Rect`, `/MK`, `/V`, `/AS`, parent.
fn widget(rng: &mut Lcg, parent: Option<usize>) -> String {
    let mut out = String::from("<< /Type /Annot /Subtype /Widget");
    if rng.below(6) != 0 {
        out.push_str(&format!(
            " /FT /{}",
            pick(rng, &["Sig", "Btn", "Sig", "Btn", "Tx", "Ch", "Foo"])
        ));
    }
    if rng.below(5) != 0 {
        out.push_str(&format!(
            " /F {}",
            pick(rng, &["4", "0", "2", "132", "36", "-1"])
        ));
    }
    match rng.below(6) {
        0 => {}
        1 => out.push_str(" /Rect [-10 -10 -10 -10]"),
        2 => out.push_str(" /Rect [0 0 1000000000 1000000000]"),
        3 => out.push_str(" /Rect [1 2 3]"),
        _ => out.push_str(&format!(
            " /Rect [{} {} {} {}]",
            rng.below(60),
            rng.below(60),
            rng.below(120),
            rng.below(120)
        )),
    }
    match rng.below(5) {
        0 => {}
        1 => out.push_str(" /MK << >>"),
        2 => out.push_str(" /MK 5"),
        _ => {
            let mut mk = String::new();
            for key in ["BG", "BC"] {
                if rng.below(2) == 0 {
                    let n = rng.below(6) as usize;
                    mk.push_str(&format!(" /{key} [{}]", values(rng, n)));
                }
            }
            if rng.below(4) == 0 {
                mk.push_str(" /CA (4) /R 90");
            }
            out.push_str(&format!(" /MK <<{mk} >>"));
        }
    }
    if rng.below(3) == 0 {
        out.push_str(&format!(
            " /V {}",
            pick(
                rng,
                &[
                    "/Yes",
                    "/Off",
                    "(x)",
                    "<< /Type /Sig /Filter /Adobe.PPKLite /Contents <00> >>"
                ]
            )
        ));
    }
    if rng.below(3) == 0 {
        out.push_str(&format!(" /AS /{}", pick(rng, &["Yes", "Off", "Foo"])));
    }
    if rng.below(4) == 0 {
        out.push_str(" /BS << /W 3 /S /D >> /Border [0 0 2]");
    }
    if rng.below(4) == 0 {
        out.push_str(" /DA (/Helv 0 Tf 0 g)");
    }
    if let Some(p) = parent {
        out.push_str(&format!(" /Parent {p} 0 R"));
    } else if rng.below(3) == 0 {
        out.push_str(" /T (x)");
    }
    out.push_str(" >>");
    out
}

/// A 100 × 100 pt page with 1–4 Widgets without `/AP` (sometimes with a parent field).
fn widget_page(rng: &mut Lcg) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "0 0 1 0 k 10 10 30 30 re f");
    let parent = if rng.below(3) == 0 {
        let ft = pick(rng, &["Sig", "Btn", "Tx"]);
        let v = pick(rng, &["", "/V /Yes", "/V (x)"]);
        // The children are objects 6…; `/Kids` is filled in below.
        Some((5, format!("<< /T (p) /FT /{ft} {v} /Kids [KIDS] >>")))
    } else {
        None
    };
    if let Some((_, body)) = &parent {
        pdf.objects.push(body.clone().into_bytes());
    }
    let mut refs = Vec::new();
    for _ in 0..1 + rng.below(4) {
        let body = widget(rng, parent.as_ref().map(|(id, _)| *id));
        refs.push(format!("{} 0 R", add(&mut pdf, body.into_bytes())));
    }
    let refs = refs.join(" ");
    let fields = if let Some((id, body)) = &parent {
        pdf.objects[0] = body.replace("KIDS", &refs).into_bytes();
        format!("{id} 0 R")
    } else {
        refs.clone()
    };
    pdf.page.push_str(&format!(" /Annots [{refs}]"));
    if rng.below(4) != 0 {
        pdf.catalog = format!(
            " /AcroForm << /Fields [{fields}] /SigFlags {} {}>>",
            rng.below(4),
            pick(rng, &["", "/NeedAppearances true "])
        );
    }
    pdf.bytes()
}

// ---------------------------------------------------------------- MMType1

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// PFB parts: clear, encrypted, tail.
fn pfb(data: &[u8]) -> Vec<Vec<u8>> {
    let mut parts = Vec::new();
    let mut at = 0;
    while at + 6 <= data.len() && data[at] == 0x80 && matches!(data[at + 1], 1 | 2) {
        let n = u32::from_le_bytes(data[at + 2..at + 6].try_into().unwrap()) as usize;
        parts.push(data[at + 6..at + 6 + n].to_vec());
        at += 6 + n;
    }
    parts
}

/// The base programs: Type 1 (`t1.pfb`, parts and their lengths) and CFF (`cff-nomatrix.cff`).
struct Fonts {
    type1: Vec<u8>,
    lengths: [usize; 3],
    cff: Vec<u8>,
}

impl Fonts {
    fn load() -> Fonts {
        let parts = pfb(&fixture("t1.pfb"));
        Fonts {
            type1: parts.concat(),
            lengths: [
                parts[0].len(),
                parts[1].len(),
                parts.get(2).map_or(0, Vec::len),
            ],
            cff: fixture("cff-nomatrix.cff"),
        }
    }
}

/// Program bytes: the base with replaced bytes, truncated or random.
fn mangle(rng: &mut Lcg, base: &[u8]) -> Vec<u8> {
    match rng.below(4) {
        0 => (0..rng.below(4096)).map(|_| rng.below(256) as u8).collect(),
        1 => base[..rng.below(base.len() as u64 + 1) as usize].to_vec(),
        _ => {
            let mut data = base.to_vec();
            for _ in 0..1 + rng.below(32) {
                let at = rng.below(data.len() as u64) as usize;
                data[at] = rng.below(256) as u8;
            }
            data
        }
    }
}

/// A page with an MMType1 (the embedded program is random bytes) and text.
fn mm_page(rng: &mut Lcg, fonts: &Fonts) -> Vec<u8> {
    let mut pdf = Pdf::new(
        "0 0 100 40",
        "BT /F1 20 Tf 5 10 Td (AB\\225) Tj 1 Tr (BA) Tj ET",
    );
    let cff = rng.below(2) == 0;
    let (key, dict, program) = if cff {
        (
            "FontFile3",
            "/Subtype /Type1C".to_string(),
            mangle(rng, &fonts.cff),
        )
    } else {
        let program = mangle(rng, &fonts.type1);
        let [l1, l2, l3] = if rng.below(3) == 0 {
            [
                rng.below(program.len() as u64 + 2) as usize,
                rng.below(program.len() as u64 + 2) as usize,
                rng.below(600) as usize,
            ]
        } else {
            fonts.lengths
        };
        (
            "FontFile",
            format!("/Length1 {l1} /Length2 {l2} /Length3 {l3}"),
            program,
        )
    };
    let program = add(&mut pdf, stream(&dict, &program));
    let descriptor = add(
        &mut pdf,
        format!(
            "<< /Type /FontDescriptor /FontName /PdfeTest /Flags 32 /FontBBox [-200 -300 1200 \
             1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /{key} \
             {program} 0 R >>"
        )
        .into_bytes(),
    );
    let widths = vec!["556"; 224].join(" ");
    let font = add(
        &mut pdf,
        format!(
            "<< /Type /Font /Subtype /MMType1 /BaseFont /{} /Encoding /WinAnsiEncoding \
             /FirstChar 32 /LastChar 255 /Widths [{widths}] /FontDescriptor {descriptor} 0 R >>",
            pick(
                rng,
                &["PdfeTest", "PdfeTest_400_600_", "PdfeTest_1_2", "Foo"]
            )
        )
        .into_bytes(),
    );
    pdf.resources = format!("/Font << /F1 {font} 0 R >>");
    pdf.bytes()
}

// ---------------------------------------------------------------- run

/// `n` inputs from `make`: no panic; two renders — equal hashes; every hundredth — the same hashes
/// in four threads. The render parameters alternate: 'draft' at every fourth, the gs mode at every
/// third.
fn inputs(name: &str, n: usize, seed: u64, mut make: impl FnMut(&mut Lcg) -> Vec<u8>) {
    let mut rng = Lcg(seed);
    let mut counts = [0usize; 3];
    for k in 0..n {
        let pdf = make(&mut rng);
        let mut options = Options::new(72);
        options.draft = k % 4 == 0;
        options.gs_mode = k % 3 == 0;
        let first = exercise(&pdf, &options);
        let second = exercise(&pdf, &options);
        assert_eq!(first, second, "{name}, input {k}: two renders");
        if k % 100 == 0 {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let pdf = pdf.clone();
                    let options = options.clone();
                    std::thread::spawn(move || exercise(&pdf, &options))
                })
                .collect();
            for t in threads {
                assert_eq!(t.join().unwrap(), first, "{name}, input {k}: four threads");
            }
        }
        match first {
            Some(Ok(_)) => counts[0] += 1,
            Some(Err(_)) => counts[1] += 1,
            None => counts[2] += 1,
        }
    }
    eprintln!(
        "{name}: {n} inputs — Ok {}, Err {}, did not open {}",
        counts[0], counts[1], counts[2]
    );
}

fn all(n: usize, seed: u64) {
    inputs("/DefaultRGB", n, seed, default_rgb_page);
    inputs("xref", n, seed ^ 0x1, xref_page);
    inputs("Widget без /AP", n, seed ^ 0x2, widget_page);
    let fonts = Fonts::load();
    inputs("MMType1", n, seed ^ 0x3, |rng| mm_page(rng, &fonts));
}

/// 200 inputs of each kind — in every run.
#[test]
fn random_inputs() {
    all(200, 0x5134_a7a7);
}

/// 100,000 inputs of each kind — release.
#[test]
#[ignore]
fn random_inputs_100k() {
    all(100_000, 0x5134_a7a8);
}
