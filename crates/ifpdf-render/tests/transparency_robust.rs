//! A6 of transparency: no panic, the outcome is `Ok` or `Err`. Random scenes R15 (modes, `ca`
//! out of range, degenerate matrices, empty frames, nesting, masks) and byte replacements of
//! the A3 synthetics. 100 000 scenes: `#[ignore]`, release:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test transparency_robust -- --ignored
//! ```

mod common;
// The common scene builder: part of it is needed only by test A3.
#[allow(dead_code)]
#[path = "transparency/scene.rs"]
mod scene;

use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, render};
use scene::{Col, Face, Fill, Group, Item, Mask, Page, Scene, Shade, Shading, Text, Tr};

/// The render of the first page: opening and rendering may fail, but must not crash.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

/// `ca` and `/BC`: in range, at the edges and outside it.
fn alpha(rng: &mut Lcg) -> String {
    match rng.below(8) {
        0 => "0".into(),
        1 => "1".into(),
        2 => "1.5".into(),
        3 => "-1".into(),
        4 => "100000".into(),
        5 => "0.0000001".into(),
        _ => format!("{:.3}", rng.unit()),
    }
}

const MODES: [&str; 20] = [
    "Normal",
    "Compatible",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "ColorDodge",
    "ColorBurn",
    "HardLight",
    "SoftLight",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
    "CompatibleOverprint",
    "Foo",
    "Normal",
];

fn byte(rng: &mut Lcg) -> u8 {
    rng.below(256) as u8
}

fn color(rng: &mut Lcg) -> Col {
    match rng.below(9) {
        0 => Col::Gray(byte(rng)),
        1 => Col::Rgb([byte(rng), byte(rng), byte(rng)]),
        2 => Col::Icc([byte(rng), byte(rng), byte(rng)]),
        3 => Col::Indexed(rng.below(6) as u8),
        4 => Col::SepA(byte(rng)),
        5 => Col::SepB(byte(rng)),
        6 => Col::N([
            byte(rng),
            byte(rng),
            byte(rng),
            byte(rng),
            byte(rng),
            byte(rng),
        ]),
        _ => Col::Cmyk([byte(rng), byte(rng), byte(rng), byte(rng)]),
    }
}

fn maybe(rng: &mut Lcg, n: u64) -> bool {
    rng.below(n) == 0
}

fn mode(rng: &mut Lcg) -> Option<String> {
    maybe(rng, 2).then(|| MODES[rng.below(MODES.len() as u64) as usize].to_string())
}

fn matrix(rng: &mut Lcg) -> Option<String> {
    match rng.below(8) {
        0 => Some("[0 0 0 0 0 0]".into()),
        1 => Some("[1000000000 0 0 1000000000 0 0]".into()),
        2 => Some("[0.000001 0 0 0.000001 5 5]".into()),
        3 => Some("[0 1 1 0 0 0]".into()),
        _ => None,
    }
}

fn bbox(rng: &mut Lcg) -> Option<String> {
    match rng.below(8) {
        0 => Some("[0 0 0 0]".into()),
        1 => Some("[5 5 5 20]".into()),
        2 => Some("[10 10 0 0]".into()),
        3 => Some("[-1000000000 -1000000000 1000000000 1000000000]".into()),
        _ => None,
    }
}

/// The state entries for a mask: `/SM` (also outside [0, 1]), `/RI`.
///
fn state_keys(rng: &mut Lcg) -> String {
    match rng.below(5) {
        0 => "/SM 0.2".into(),
        1 => "/SM 0.001".into(),
        2 => "/SM 7".into(),
        3 => "/RI /Perceptual".into(),
        _ => "/RI /Saturation /SM 0.05".into(),
    }
}

fn items(rng: &mut Lcg, depth: u32) -> Vec<Item> {
    let mut out = Vec::new();
    for _ in 0..1 + rng.below(4) {
        match rng.below(if depth == 0 { 6 } else { 9 }) {
            0..=4 => {
                let col = color(rng);
                let mut p = Fill::default();
                if maybe(rng, 2) {
                    p.ca = Some(alpha(rng));
                }
                p.ais = maybe(rng, 5);
                p.op = maybe(rng, 4);
                p.opm = p.op.then(|| rng.below(2) as u8);
                p.mode = mode(rng);
                if maybe(rng, 10) {
                    p.mode_array = Some("[/Foo /Multiply]".into());
                }
                p.out = maybe(rng, 6);
                if maybe(rng, 4) {
                    out.push(Item::Text(Box::new(text(rng)), col, p));
                } else if maybe(rng, 3) {
                    out.push(Item::Shade(Box::new(shading(rng)), p));
                } else {
                    out.push(Item::Fill(col, p));
                }
            }
            // Step 6: `gs` without `q` (`/SM`, `/RI` before and after the mask: the mask state).
            5 => out.push(if maybe(rng, 2) {
                Item::NoMask
            } else {
                Item::State(state_keys(rng))
            }),
            6 | 7 => out.push(Item::Group(
                items(rng, depth - 1),
                Group {
                    isolated: maybe(rng, 2),
                    knockout: maybe(rng, 3),
                    ca: maybe(rng, 2).then(|| alpha(rng)),
                    ais: maybe(rng, 5),
                    mode: mode(rng),
                    cs: match rng.below(6) {
                        0 => Some("/DeviceRGB".into()),
                        1 => Some("/DeviceGray".into()),
                        2 => Some("/DeviceCMYK".into()),
                        3 => Some("/Foo".into()),
                        _ => None,
                    },
                    subtype: maybe(rng, 10).then(|| "Foo".into()),
                    matrix: matrix(rng),
                    bbox: bbox(rng),
                },
            )),
            _ => {
                let bc_len = rng.below(5) as usize;
                out.push(Item::Mask(
                    items(rng, depth - 1),
                    Mask {
                        alpha: maybe(rng, 3),
                        bc: (0..bc_len).map(|_| alpha(rng)).collect(),
                        tr: [
                            Tr::None,
                            Tr::Identity,
                            Tr::Square,
                            Tr::Invert,
                            Tr::Sampled,
                            Tr::Stitched,
                            Tr::Calculator,
                        ][rng.below(7) as usize],
                        out: maybe(rng, 4),
                        cs: match rng.below(5) {
                            0 => Some("/DeviceRGB".into()),
                            1 => Some("/DeviceCMYK".into()),
                            2 => Some("[/CalGray << /WhitePoint [0.9505 1 1.089] >>]".into()),
                            _ => None,
                        },
                        no_group: maybe(rng, 10),
                        group_subtype: None,
                        color_space_key: false,
                        extra: maybe(rng, 3).then(|| state_keys(rng)),
                    },
                ));
            }
        }
    }
    out
}

/// The shading of a scene: `sh` or a pattern of any kind of the scene, the path is the default
/// one, a skewed triangle or an empty one; for a pattern sometimes `B` with a stroke. The modes,
/// `ca`, `op`, the mask and the group depend on the state and the place in the scene.
///
fn shading(rng: &mut Lcg) -> Shading {
    let kinds: Vec<Shade> = Shade::ALL.into_iter().chain(Shade::OWN).collect();
    let shade = kinds[rng.below(kinds.len() as u64) as usize];
    let pattern = maybe(rng, 2);
    Shading {
        shade,
        pattern,
        path: match rng.below(4) {
            0 => Some("1.3 1.2 m 8.7 2.1 l 4.4 8.6 l h".into()),
            1 => Some("2 2 0 0 re".into()),
            _ => None,
        },
        stroke: (pattern && maybe(rng, 3)).then(|| "1.5 w 0 0 0 1 K".into()),
    }
}

/// The text of a scene: Type 3 with an overlap, a nested `BT…ET`, an image, a group and a mask in
/// a Type 3 glyph, TrueType; a stroke in a Type 3 glyph and a text with a stroke in it (step 5g);
/// `TK`, `Tr`, the stroke colour and width, the clip are random.
///
fn text(rng: &mut Lcg) -> Text {
    let (face, glyphs): (Face, &[&str]) = match rng.below(11) {
        0 => (
            Face::Nested,
            &["d", "dd", "e", "g", "i", "m", "n", "o", "dg"],
        ),
        1 => (Face::Sans, &["AV", "Hg"]),
        2 => (Face::Stroked, &["a", "b", "ab"]),
        3 => (Face::Slanted, &["a", "b", "ab"]),
        4 => (Face::Outlined, &["a", "b", "c", "abc"]),
        _ => (Face::Square, &["a", "aa", "b", "cc", "abc"]),
    };
    let shows = (0..1 + rng.below(3))
        .map(|_| glyphs[rng.below(glyphs.len() as u64) as usize].to_string())
        .collect();
    let render = rng.below(8) as u8;
    Text {
        face,
        shows,
        size: 4 + rng.below(12) as u32,
        render,
        tk: match rng.below(3) {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        tm: maybe(rng, 6).then(|| "0.8 0.6 -0.6 0.8 3 1.5 Tm".into()),
        clip_fill: (render >= 4 && maybe(rng, 2)).then(|| color(rng)),
        stroke: match rng.below(5) {
            0 => Some("0.6 w 0 0 0 1 K".into()),
            1 => Some("2 w 0 1 0 0 K".into()),
            2 => Some("0 w 0.5 G".into()),
            3 => Some("1 w 1 0 0 RG [1 1] 0 d".into()),
            _ => None,
        },
    }
}

fn random_scene(rng: &mut Lcg) -> Scene {
    let page = maybe(rng, 3).then(|| Page {
        knockout: maybe(rng, 3),
        cs: match rng.below(4) {
            0 => Some("/DeviceRGB".into()),
            1 => Some("/DeviceGray".into()),
            _ => None,
        },
        gfirst: maybe(rng, 4),
        subtype: maybe(rng, 8).then(|| "Foo".into()),
        color_space_key: maybe(rng, 4),
    });
    Scene {
        page,
        items: items(rng, 4),
        enabler: !maybe(rng, 5),
        ..Scene::default()
    }
}

fn scenes(n: usize, seed: u64) {
    let mut rng = Lcg(seed);
    let mut options = Options::new(72);
    let mut results = [0usize; 3];
    for k in 0..n {
        let sc = random_scene(&mut rng);
        options.draft = k % 4 == 0;
        let pdf = scene::pdf(&sc);
        match exercise(&pdf, &options) {
            Some(Ok(_)) => results[0] += 1,
            Some(Err(_)) => results[1] += 1,
            None => results[2] += 1,
        }
    }
    eprintln!(
        "random scenes: {n}, Ok {}, Err {}, not opened {}",
        results[0], results[1], results[2]
    );
}

/// 5 000 random scenes in every run.
#[test]
fn random_scenes() {
    scenes(5_000, 0x5120_a6a6);
}

/// 100 000 random scenes: release.
#[test]
#[ignore]
fn random_scenes_100k() {
    scenes(100_000, 0x5120_a6a7);
}

const REPLACEMENTS: [u8; 6] = [0x00, b'(', b'[', b'<', b'9', b'/'];

/// Byte replacements of the file (the dictionaries of groups, masks, `/TR` functions, the content):
/// 10 000 positions per file for five scenes of the A3 synthetics.
#[test]
fn byte_replacements() {
    let texts = [
        "f(C); g[f(M, ca 0.5, Multiply); g[f(Y, ca 0.3); I K]; ¬I ca 0.7 Screen]",
        "s[f(G[127], ca 0.5); BC 0.5 TR x2]; f(K, ca 0.3)",
        "page[K]; f(X); g[f(Z, ca 0.6); f(M, ca 0.5, Multiply); ¬I K]",
        "f(A); f(M, op, OPM 1, ca 0.5, Multiply)",
        "s[s[f(G[200])]; f(G[100]); Alpha]; f(K, ca 0.5)",
    ];
    let mut rng = Lcg(0x5120_b17e);
    for text in texts {
        let pdf = scene::pdf(&scene::parse(text));
        let header = pdf.iter().position(|&b| b == b'\n').unwrap_or(0) + 1;
        for _ in 0..10_000 {
            let mut mutated = pdf.clone();
            let at = header + rng.below((mutated.len() - header) as u64) as usize;
            mutated[at] = REPLACEMENTS[rng.below(6) as usize];
            let _ = exercise(&mutated, &Options::new(72));
        }
    }
}
