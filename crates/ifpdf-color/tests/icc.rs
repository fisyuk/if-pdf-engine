//! ICC and the spaces other than Separation and DeviceN: 'two paths to one answer'
//! relations on the §10 resources.
mod common;

use common::cells::{BASE, Cell, PSO, cell, cell_of, gray_curve, options, resources};
use ifpdf_color::{IccCmyk, Painted, Profiles, Reading};

const PROCESS: [&str; 4] = ["C", "M", "Y", "K"];

fn run(content: &str) -> Cell {
    run_in(content, false)
}

fn run_in(content: &str, draft: bool) -> Cell {
    run_opts(content, options(Profiles::builtin(), draft, Reading::Gs))
}

/// A cell by the gs rule of kind Ts1 (`gray_curve`): the K curve by the intent, the link of
/// the 'first event', ICCBased with `gray` bytes as DeviceGray.
fn run_gs(content: &str) -> Cell {
    run_opts(
        content,
        gray_curve(options(Profiles::builtin(), false, Reading::Gs)),
    )
}

fn run_opts(content: &str, options: ifpdf_color::Options) -> Cell {
    let cell = cell(&format!("q {content} Q"), &options).expect("cell without an error");
    assert!(
        cell.mismatches.is_empty(),
        "{content}: {:?}",
        cell.mismatches
    );
    cell
}

/// Painting the cell.
const F: &str = " 0 0 1 1 re f";

fn process(cell: &Cell) -> [u16; 4] {
    PROCESS.map(|plate| cell.plate(plate))
}

const INTENTS: [&str; 4] = [
    "/Perceptual",
    "/RelativeColorimetric",
    "/Saturation",
    "/AbsoluteColorimetric",
];

/// An ICCBased profile byte-equal to the default of its space is that default (§4.5): sRGB = `rg`,
/// ISOcoated = `k` (identity) under all intents; sGrey = `g` (the K curve) under Relative, under
/// the others — the link of the page gray (measurement V1, [`gray_link_is_built_by_first_event`]).
/// The sGrey pair is the gs rule of kind Ts1 (`gray_curve`); by the standard sGrey goes by its own
/// profile (`color_standard.rs`, scene 3).
#[test]
fn default_profiles_are_device_spaces() {
    let values = [0.0, 0.003921569, 0.25, 0.5, 0.75, 0.999, 1.0];
    for intent in INTENTS {
        for (i, &a) in values.iter().enumerate() {
            let b = values[(i + 2) % values.len()];
            let c = values[(i + 5) % values.len()];
            let pairs = [
                (format!("/ISR cs {a} {b} {c} sc"), format!("{a} {b} {c} rg")),
                (
                    format!("/IIC cs {a} {b} {c} {a} sc"),
                    format!("{a} {b} {c} {a} k"),
                ),
                (format!("/ISG cs {a} sc"), format!("{a} g")),
            ];
            let gray = usize::from(intent != "/RelativeColorimetric");
            for (k, (icc, device)) in pairs.into_iter().take(3 - gray).enumerate() {
                let run = if k == 2 { run_gs } else { run };
                let icc = run(&format!("{intent} ri {icc}{F}"));
                let device = run(&format!("{intent} ri {device}{F}"));
                assert_eq!(process(&icc), process(&device), "{intent} {a} {b} {c}");
                assert!(icc.codes().is_empty(), "{:?}", icc.codes());
            }
        }
    }
}

/// The link of the page gray: with an intent other than Relative it is built by the first event —
/// painting DeviceGray (the K curve), painting ICCBased equal to `gray`, or registering a spot
/// colourant with a gray alternate (the link `gray` → `output`); further it is common to
/// DeviceGray, the Indexed base and the alternate, ICCBased and the spot colourant equivalent. The
/// expectations are relations: a painting after the first event equals the same painting when the
/// first event is the painting itself. The gs rule of kind Ts1 (`gray_curve`): by the standard
/// there is no event order.
///
#[test]
fn gray_link_is_built_by_first_event() {
    let process = |content: &str| process(&run_gs(content));
    for intent in ["/Perceptual", "/Saturation", "/AbsoluteColorimetric"] {
        let dev = format!("{intent} ri 0.5625 g{F}");
        let icc = format!("{intent} ri /ISG cs 0.5625 sc{F}");
        let curve = process(&dev);
        let link = process(&icc);
        assert_eq!(curve[..3], [0, 0, 0], "{intent}: the curve — K only");
        assert!(
            link[..3].iter().all(|&v| v > 0),
            "{intent}: the link — 4 colourants"
        );
        // Painting: the first decides for the second.
        assert_eq!(
            process(&format!("{dev} {icc}")),
            curve,
            "{intent}: g, then ICC"
        );
        assert_eq!(
            process(&format!("{icc} {dev}")),
            link,
            "{intent}: ICC, then g"
        );
        // The DeviceGray Indexed base and the DeviceGray alternate (path C) build the curve.
        for first in [
            format!("{intent} ri /IG cs 143 sc{F}"),
            format!("{intent} ri /XG cs 0.5 scn{F}"),
        ] {
            assert_eq!(process(&format!("{first} {icc}")), curve, "{first}");
        }
        // Registering a spot colourant with a DeviceGray alternate under an intent — a link, even
        // without painting; after painting DeviceGray — the curve.
        assert_eq!(
            process(&format!("{intent} ri /EqZ cs {dev}")),
            link,
            "{intent}: cs"
        );
        assert_eq!(
            process(&format!("{dev} /EqZ cs {icc}")),
            curve,
            "{intent}: g, cs"
        );
        // The registration intent — at the moment of `cs`: a different intent does not build this
        // link.
        let other = if intent == "/Perceptual" {
            "/Saturation"
        } else {
            "/Perceptual"
        };
        assert_eq!(
            process(&format!("{other} ri /EqZ cs {dev}")),
            curve,
            "{intent}: cs at {other}"
        );
    }
    // Relative — the curve everywhere, the registration builds nothing.
    let dev = "0.5625 g 0 0 1 1 re f";
    let curve = process(dev);
    assert_eq!(process(&format!("/ISG cs 0.5625 sc{F}")), curve);
    assert_eq!(process(&format!("/EqZ cs {dev}")), curve);
}

/// The equivalent of a spot colourant with a DeviceGray alternate — by the link of the gray at the
/// moment of registration (measurement V1, `%%SeparationColor`: `0 0 0 32646` after painting
/// `0.5625 g` under Perceptual, `27749 25496 23711 31089` without it). The gs rule of kind Ts1
/// (`gray_curve`).
#[test]
fn gray_equivalent_follows_page_link() {
    use ifpdf_color::Equivalent;
    let options = gray_curve(options(Profiles::builtin(), false, Reading::Gs));
    let run = |content: &str| {
        common::cells::equivalents(&format!("q {content} Q"), &options, &["EqZ"])
            .expect("cell")
            .1
    };
    assert_eq!(
        run(&format!("/Perceptual ri /EqZ cs 1 scn{F}")),
        [Equivalent::Frac([27749, 25496, 23711, 31089])]
    );
    assert_eq!(
        run(&format!("/Perceptual ri 0.5625 g{F} /EqZ cs 1 scn{F}")),
        [Equivalent::Frac([0, 0, 0, 32646])]
    );
}

/// The colour cache: 130 times ICCBased RGB with its own profile and 300 different `rg` each —
/// without a refusal, one link of the file; the cache memory is less than two links: the file link
/// is computed once (at the holder), the default link sRGB → ISOcoated is not computed (R7), `rg`
/// — one cache entry by the kind of the space, not by the address.
///
#[test]
fn color_cache_counts_links_once() {
    // sRGB with another creator signature (header bytes 80–83): the same profile, not equal to
    // `rgb` — the file link.
    let mut own = common::cells::SRGB.to_vec();
    own[80..84].copy_from_slice(b"PDFE");
    let mut content = String::new();
    let mut k = 0u32;
    for i in 0..130u32 {
        content.push_str(&format!(
            "/X cs {} 0.5 0.25 sc 0 0 1 1 re f\n",
            f64::from(i) / 130.0
        ));
        for _ in 0..300 {
            k += 1;
            let c = |m: u32| f64::from((k * m) % 1000) / 1000.0;
            content.push_str(&format!("{} {} {} rg 0 0 1 1 re f\n", c(7), c(13), c(31)));
        }
    }
    let bytes = common::file(
        content.as_bytes(),
        "<< /ColorSpace << /X [/ICCBased 10 0 R] >> >>",
        &[(10, common::stream("/N 3", &own))].into_iter().collect(),
    );
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let spent = common::cells::spent_of(bytes, &options).expect("without a refusal");
    assert_eq!(spent.links, 1);
    let limits = ifpdf_icc::Limits::default();
    let link = ifpdf_icc::Transform::new(
        &ifpdf_icc::Profile::from_bytes(&own, &limits).expect("profile"),
        ifpdf_icc::Model::Rgb,
        &ifpdf_icc::Profile::from_bytes(common::cells::ISOCOATED, &limits).expect("output"),
        ifpdf_icc::Model::Cmyk,
        &ifpdf_icc::Options::default(),
        &limits,
    )
    .expect("link");
    let one = (link.memory() + std::mem::size_of::<ifpdf_icc::Transform>()) as u64;
    assert!(
        spent.memory >= one && spent.memory < 2 * one,
        "memory {} at link {one}",
        spent.memory
    );
}

/// Lab and `/WhitePoint` (ISO 32000-2 §8.6.5.4). By the gs rule of kind Ts2 (the kind in the set)
/// the white is not taken into account — D65 and D50 give the same, no notes and no count. By the
/// standard the white D50 is the old path, and Lab D65 is relative to its own white (Bradford to
/// D50): the cell diverges from the gs rule at the depth (8 or 16 bit) where the Ts2 count > 0; the
/// `pdf.gs_reading` note is no more — the count took its place.
#[test]
fn lab_white_point_by_standard_and_gs_rule() {
    let gs = |content: &str| {
        let options = options(Profiles::builtin(), false, Reading::Gs);
        run_opts(
            content,
            ifpdf_color::Options {
                color_gs: options.color_gs.with(ifpdf_color::ColorKind::LabWhite),
                ..options
            },
        )
    };
    let mut moved = 0;
    for lab in [
        "0 0 0",
        "100 0 0",
        "50 0 0",
        "50 100 -100",
        "73.5 -20.25 40",
        "20 99 99",
    ] {
        let gs65 = gs(&format!("/L cs {lab} sc{F}"));
        let gs50 = gs(&format!("/L50 cs {lab} sc{F}"));
        assert_eq!(process(&gs65), process(&gs50), "{lab}");
        let std65 = run(&format!("/L cs {lab} sc{F}"));
        let std50 = run(&format!("/L50 cs {lab} sc{F}"));
        assert_eq!(process(&std50), process(&gs50), "{lab}");
        for cell in [&gs65, &gs50, &std65, &std50] {
            assert!(cell.codes().is_empty(), "{lab}: {:?}", cell.codes());
        }
        for cell in [&gs65, &gs50, &std50] {
            assert_eq!(cell.spent.lab_white, [0; 2], "{lab}");
        }
        let (a, b) = (process(&std65), process(&gs65));
        let depths = [a.iter().zip(&b).any(|(x, y)| x >> 8 != y >> 8), a != b];
        assert_eq!(
            depths.map(u64::from),
            std65.spent.lab_white.map(|n| n.min(1)),
            "{lab}: {a:?} against the gs rule {b:?}"
        );
        moved += usize::from(a != b);
    }
    assert!(
        moved > 0,
        "Lab D65 by the standard nowhere departed from the gs rule"
    );
}

/// Lab: a and b are clamped by `/Range` (§4.3); a range wider than the encoding [−128, 127] of the colour transform —
/// clamp into it and `pdf.gs_limit` (outside the reference).
#[test]
fn lab_range_clamps() {
    let narrow = run(&format!("/Lr cs 50 100 -100 sc{F}"));
    let edge = run(&format!("/Lr cs 50 50 -60 sc{F}"));
    assert_eq!(process(&narrow), process(&edge));
    let wide = run(&format!("/Lw cs 50 -150 180 sc{F}"));
    let encoded = run(&format!("/Lw cs 50 -128 127 sc{F}"));
    assert_eq!(process(&wide), process(&encoded));
    assert_eq!(wide.codes(), ["pdf.gs_limit"]);
    assert!(encoded.codes().is_empty(), "{:?}", encoded.codes());
}

/// Lab with an inverted `/Range` (§8.6.5.4 requires min ≤ max) — broken input, gs is silent: as gs,
/// `pdf.content`. Directly — a clamp by order: a value below the minimum — the minimum, otherwise
/// the maximum (12 gs cells of 12 equal Lab with the encoding `/Range` at these points); the
/// Indexed base — b/255 straight into the encoding (as gs, without S6).
///
#[test]
fn lab_reversed_range_as_gs() {
    let spaces = "/Lrev [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [50 -50 60 -60] >>] \
                  /Lfull [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] \
                  /ILrev [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [50 -50 60 -60] \
                  >>] 1 <000000 8033cc>] /ILfull [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] \
                  /Range [-128 127 -128 127] >>] 1 <000000 8033cc>]";
    // a ∈ [50 → −50]: 100 ≥ 50 — −50, 10 < 50 — 50; b ∈ [60 → −60]: −100 — 60, 70 — −60.
    for (given, want) in [("50 100 -100", "50 -50 60"), ("50 10 70", "50 50 -60")] {
        let reversed = run_with(spaces, &format!("/Lrev cs {given} sc{F}"));
        let full = run_with(spaces, &format!("/Lfull cs {want} sc{F}"));
        assert_eq!(process(&reversed), process(&full), "{given}");
        assert_eq!(reversed.codes(), ["pdf.content"], "{given}");
    }
    for index in 0..2 {
        let reversed = run_with(spaces, &format!("/ILrev cs {index} sc{F}"));
        let full = run_with(spaces, &format!("/ILfull cs {index} sc{F}"));
        assert_eq!(process(&reversed), process(&full), "index {index}");
        assert_eq!(reversed.codes(), ["pdf.content"], "index {index}");
    }
}

/// A cell on the §10 resources and own spaces `spaces` (the gs reading).
fn run_with(spaces: &str, content: &str) -> Cell {
    let (resources, mut objects) = resources();
    // Object 60 — the sRGB of object 20 with `/Range [0.2 0.8 …]` (the lower bound not 0).
    let twenty = objects[&20].clone();
    let key: &[u8] = b"/Range [0 2 0 2 0 2]";
    let at = twenty
        .windows(key.len())
        .position(|window| window == key)
        .expect("/Range of object 20");
    let mut sixty = twenty[..at].to_vec();
    sixty.extend_from_slice(b"/Range [0.2 0.8 0.2 0.8 0.2 0.8]");
    sixty.extend_from_slice(&twenty[at + key.len()..]);
    objects.insert(60, sixty);
    let resources = resources.replacen("/ColorSpace << ", &format!("/ColorSpace << {spaces} "), 1);
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let bytes = common::file(format!("q {content} Q").as_bytes(), &resources, &objects);
    let cell = cell_of(bytes, &options).expect("cell without an error");
    assert!(
        cell.mismatches.is_empty(),
        "{content}: {:?}",
        cell.mismatches
    );
    cell
}

/// S6: entries with a, b from {0, 51, 102, 153, 204, 255} with the default `/Range` [−100, 100]
/// give by the standard the same u as bytes {28, 68, 108, 148, 188, 228} with the encoding `/Range`
/// [−128, 127] (f32 calculation: a = −100 + f32(b/255)·200 — the same ⌊·65535⌋); with `/Range [-50
/// 50 -60 60]` (the lower bound not −100): a from {0, 51, 204} — bytes {78, 98, 158}, b from {0,
/// 34, 238} — {68, 84, 180}. ICCBased sRGB with `/Range [0 2 …]` (object 20) and `[0.2 0.8 …]`
/// (object 60) — not by the profile (§8.6.5.5): the entry b/255, as with DeviceRGB with the same
/// bytes.
const INDEXED_RANGES: &str = "/ILs [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] >>] 2 \
     <000000 8033cc ffff99>] /ILt [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range \
     [-128 127 -128 127] >>] 2 <001c1c 8044bc ffe494>] /ILn [/Indexed [/Lab << /WhitePoint \
     [0.9642 1 0.8249] /Range [-50 50 -60 60] >>] 2 <000000 803322 ffccee>] /ILnt [/Indexed \
     [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] 2 <004e44 806254 \
     ff9eb4>] /IIR [/Indexed [/ICCBased 20 0 R] 1 <000000 40ff20>] /IIL [/Indexed [/ICCBased \
     60 0 R] 1 <000000 40ff20>] /IRB [/Indexed /DeviceRGB 1 <000000 40ff20>]";

/// S6, ISO 32000-1 §8.6.6.3: an Indexed entry byte — into the component range of the Lab base (0 —
/// the minimum, 255 — the maximum), with `pdf.by_standard`. The gs measurement L2: the base
/// `/Range` does not apply, b/255 goes straight into the Lab encoding. Two paths to one value: Lab
/// with the default `/Range` and a narrow `/Range` against Lab with the encoding `/Range` [−128,
/// 127] with recomputed bytes. ICCBased with a `/Range` not by the profile — broken input: as gs
/// (b/255), `pdf.content`.
#[test]
fn indexed_entry_scales_to_base_range() {
    for (space, twin) in [("ILs", "ILt"), ("ILn", "ILnt")] {
        for index in 0..3 {
            let scaled = run_with(INDEXED_RANGES, &format!("/{space} cs {index} sc{F}"));
            let full = run_with(INDEXED_RANGES, &format!("/{twin} cs {index} sc{F}"));
            assert_eq!(process(&scaled), process(&full), "{space}, index {index}");
            assert_eq!(scaled.codes(), ["pdf.by_standard"], "{space}");
            assert!(full.codes().is_empty(), "{:?}", full.codes());
        }
    }
    // The old gs reading (b/255 straight into the encoding) would give the equality of ILd and ILf.
    let default = run(&format!("/ILd cs 1 sc{F}"));
    let full = run(&format!("/ILf cs 1 sc{F}"));
    assert_ne!(process(&default), process(&full));
    for space in ["IIR", "IIL"] {
        for index in 0..2 {
            let icc = run_with(INDEXED_RANGES, &format!("/{space} cs {index} sc{F}"));
            let rgb = run_with(INDEXED_RANGES, &format!("/IRB cs {index} sc{F}"));
            assert_eq!(process(&icc), process(&rgb), "{space}, index {index}");
            assert_eq!(icc.codes(), ["pdf.content"], "{space}, index {index}");
        }
    }
}

/// The Lab alternate (L1): tint → Lab → f32(L/100), f32((a + 128)/255) → path C through the same
/// Lab link as for the Lab space (path K): the plates differ by no more than a quantization step.
#[test]
fn lab_alternate_follows_lab_link() {
    let alternate = run(&format!("/XL cs 0.5 scn{F}"));
    let lab = run(&format!("/L50 cs 50 0 0 sc{F}"));
    for (a, b) in process(&alternate).iter().zip(process(&lab)) {
        assert!(
            a.abs_diff(b) <= 4,
            "{:?} against {:?}",
            process(&alternate),
            process(&lab)
        );
    }
    assert!(process(&alternate).iter().all(|&v| v > 0));
}

/// ICCBased with `/Range [0 2 …]` (R7, interpretation (2)): a value above 1 is clamped into the
/// profile range — as 1 — with `pdf.gs_limit`; in [0, 1] — as DeviceRGB. The space has the `pdf.content` note of a
/// `/Range` that is not the profile's.
#[test]
fn wide_range_clamps_to_profile() {
    let over = run(&format!("/IRg cs 1.5 0.25 2 sc{F}"));
    let clamped = run(&format!("1 0.25 1 rg{F}"));
    assert_eq!(process(&over), process(&clamped));
    assert_eq!(over.codes(), ["pdf.content", "pdf.gs_limit"]);
    let inside = run(&format!("/IRg cs 0.5 0.25 1 sc{F}"));
    assert_eq!(
        process(&inside),
        process(&run(&format!("0.5 0.25 1 rg{F}")))
    );
    assert_eq!(inside.codes(), ["pdf.content"]);
}

/// The intent (§4.1, O6): DeviceRGB 0.2 0.5 0.8 — Relative and Perceptual by the measurement; `/RI`
/// in ExtGState = `ri`.
#[test]
fn intent_reaches_the_link() {
    let relative = run(&format!("0.2 0.5 0.8 rg{F}"));
    assert_eq!(process(&relative)[..3], [51374, 28176, 216]);
    let perceptual = run(&format!("/Perceptual ri 0.2 0.5 0.8 rg{F}"));
    assert_eq!(process(&perceptual)[..3], [50318, 27704, 358]);
    let extgstate = run(&format!("/RP gs 0.2 0.5 0.8 rg{F}"));
    assert_eq!(process(&extgstate), process(&perceptual));
}

/// The result cache key (R7, D9, O6): the intent and OPM are taken at the moment of painting — a
/// second painting with the same colour after a change gives a new value. Gray depends on the
/// intent only by the gs rule of kind Ts1 (`gray_curve`).
#[test]
fn result_cache_keys_intent_and_mode() {
    let cell = run_gs(&format!("0.5625 g{F} /Perceptual ri{F}"));
    assert_eq!([cell.value(0, "K"), cell.value(1, "K")], [28672, 28572]);
    let cell = run_gs(&format!(
        "/Perceptual ri 0.5625 g{F} /RelativeColorimetric ri{F}"
    ));
    assert_eq!([cell.value(0, "K"), cell.value(1, "K")], [28572, 28672]);
    let cell = run(&format!("0.2 0.5 0.8 rg{F} /RP gs{F}"));
    assert_eq!(cell.value(1, "C"), 50318);
    // Base, `/OP0` 0 0 0 0 k — knocks out; then `/OP1` with the same colour — nothing.
    let cell = run(&format!("{BASE}/OP0 gs 0 0 0 0 k{F} /OP1 gs{F}"));
    assert_eq!(cell.painted, [Painted::Ink, Painted::Ink, Painted::Nothing]);
    let cell = run(&format!("{BASE}/OP1 gs 0 0 0 0 k{F} /OP0 gs{F}"));
    assert_eq!(cell.painted, [Painted::Ink, Painted::Nothing, Painted::Ink]);
    assert_eq!(process(&cell), [0; 4]);
    assert_eq!(cell.plate("SpotA"), 65535);
}

/// gs complaints (R11). `/N` not matching the profile: outside the stop variant the fill is left
/// out, its kind a drawn `pdf.gs_repair` note (a refusal with the kind in `repairs` only under the
/// stop variant); the draft takes Device by `/N`. A profile the engine does not process (garbage
/// bytes, a profile stream that does not decode) gives way to `/Alternate`, else Device by `/N`, in
/// both modes: painted as that space directly, one `pdf.content` note (ISO 32000-2 §8.6.5.5, Table
/// 65).
///
#[test]
fn broken_profiles() {
    let case = "/INw cs 0.25 0.5 0.75 sc";
    let left = run(&format!("{case}{F}"));
    assert_eq!(left.painted, [Painted::Cancelled]);
    assert!(left.codes().is_empty(), "{:?}", left.codes());
    let drawn: Vec<_> = left.notes.drawn.iter().map(|note| note.code).collect();
    assert_eq!(drawn, ["pdf.gs_repair"]);
    let draft = run_in(&format!("{case}{F}"), true);
    let device = run(&format!("0.25 0.5 0.75 rg{F}"));
    assert_eq!(draft.painted, [Painted::Ink]);
    assert_eq!(process(&draft), process(&device));
    assert!(draft.codes().is_empty(), "{:?}", draft.codes());
    for (case, alternate) in [
        ("/IZf cs 0.25 0.5 0.75 sc", "0.25 0.5 0.75 rg"),
        ("/IBA cs 0.25 0.5 0.75 0 sc", "0.25 0.5 0.75 0 k"),
    ] {
        let direct = run(&format!("{alternate}{F}"));
        for draft in [false, true] {
            let cell = run_in(&format!("{case}{F}"), draft);
            assert_eq!(cell.painted, [Painted::Ink], "{case} {draft}");
            assert_eq!(process(&cell), process(&direct), "{case} {draft}");
            assert_eq!(cell.codes(), ["pdf.content"], "{case} {draft}");
        }
    }
}

/// CalGray — a built profile and lcms in four colourants, not the K curve (§4.6, G07); CalRGB with
/// the sRGB parameters is close to sRGB (R09 against R04 — up to 2 units of 8 bit).
#[test]
fn cal_spaces_use_built_profiles() {
    let gray = run(&format!("/CG cs 0.5 sc{F}"));
    assert!(
        process(&gray).iter().all(|&v| v > 0),
        "{:?}",
        process(&gray)
    );
    let cal = run(&format!("/CR cs 0.5 0.5 0.5 sc{F}"));
    let srgb = run(&format!("0.5 0.5 0.5 rg{F}"));
    for (a, b) in process(&cal).iter().zip(process(&srgb)) {
        assert!(
            (a >> 8).abs_diff(b >> 8) <= 2,
            "{:?} against {:?}",
            process(&cal),
            process(&srgb)
        );
    }
}

/// A copy of the profile stream without a filter chain (no `/Filter`, `null`, `[]`, `null` by
/// reference) counts into `decoded`. Two different profiles of 360 bytes each (sGrey-v4 and the
/// same with another byte of the `desc` string): with a remainder of 800 both paint, with 500
/// the second gives `Limit decoded`.
#[test]
fn raw_profile_streams_are_charged() {
    let mut other = common::cells::GREY.to_vec();
    other[224] ^= 1;
    for filter in ["", "/Filter null", "/Filter []", "/Filter 30 0 R"] {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(
            10,
            common::stream(&format!("/N 1 {filter}"), common::cells::GREY),
        );
        objects.insert(11, common::stream(&format!("/N 1 {filter}"), &other));
        objects.insert(30, b"null".to_vec());
        let bytes = common::file(
            b"/A cs 0.5 sc 0 0 1 1 re f /B cs 0.5 sc 0 0 1 1 re f",
            "<</ColorSpace <</A [/ICCBased 10 0 R] /B [/ICCBased 11 0 R]>>>>",
            &objects,
        );
        let mut o = options(Profiles::builtin(), false, Reading::Gs);
        o.limits.decoded = 800;
        assert!(
            common::cells::cell_of(bytes.clone(), &o).is_ok(),
            "'{filter}': remainder 800"
        );
        o.limits.decoded = 500;
        match common::cells::cell_of(bytes, &o) {
            Err(ifpdf_color::Error::Limit { what, .. }) => {
                assert_eq!(what, "decoded", "«{filter}»")
            }
            other => panic!("'{filter}': remainder 500 — {:?}", other.err()),
        }
    }
}

/// D:209 (ISO 32000-2 §8.6.5.5, Table 65): the census asks
/// [`ifpdf_color::Converter::icc_alternate_plates`], the check of the painting, for an
/// ICCBased `/N 1` with `/Alternate [/Separation /SpotQ …]`. Not processed by a valid-input
/// reason (major version 5.0): SpotQ registered under both readings; garbage (invalid
/// input): under `Reading::Standard` only (gs 10.08 `tiffsep` writes no SpotQ plate); a
/// processed profile (sGrey-v4): none.
#[test]
fn icc_alternate_registers_plates_by_reading() {
    use ifpdf_content::Interpreter;
    let spot = "[/Separation /SpotQ /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 1 0 0] /N 1 >>]";
    let mut v5 = common::cells::GREY.to_vec();
    v5[8] = 5;
    v5[9] = 0;
    let spots = |profile: &[u8], reading: Reading| {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(
            10,
            common::stream(&format!("/N 1 /Alternate {spot}"), profile),
        );
        let doc = common::open(common::file(
            b"/Q cs 1 scn 0 0 1 1 re f",
            "<< /ColorSpace << /Q [/ICCBased 10 0 R] >> >>",
            &objects,
        ));
        let page = doc.page(1).unwrap().unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let options = options(Profiles::builtin(), false, reading);
        let planes = ifpdf_color::Planes::default();
        let mut converter = ifpdf_color::Converter::new(&doc, &planes, &options).unwrap();
        let mut asked = 0;
        let mut icc = |space: &ifpdf_content::ColorSpace| {
            asked += 1;
            converter.icc_alternate_plates(space).unwrap()
        };
        let outcome = interpreter.inks_measured_icc(&page, &mut icc).0.unwrap();
        let without = interpreter.inks(&page).unwrap();
        assert!(without.inks.spots.is_empty(), "without the check: no plate");
        // Asked at the registration and, if it registers, at the capacity scan.
        let registers = !outcome.inks.spots.is_empty();
        assert_eq!(asked, 1 + usize::from(registers), "asked once per question");
        outcome.inks.spots
    };
    let q = vec![ifpdf_model::Name::new(&b"SpotQ"[..])];
    let garbage = b"not an ICC profile".as_slice();
    for reading in [Reading::Gs, Reading::Standard] {
        assert_eq!(spots(&v5, reading), q, "5.0, {reading:?}");
        assert!(
            spots(common::cells::GREY, reading).is_empty(),
            "sGrey-v4, {reading:?}"
        );
    }
    assert_eq!(spots(garbage, Reading::Standard), q, "garbage, standard");
    assert!(spots(garbage, Reading::Gs).is_empty(), "garbage, gs");
}

/// Which ICCBased spaces of four components [`ifpdf_color::Options::icc_cmyk`] reads as
/// DeviceCMYK. A render does not tell "not read so" from "refused alike".
#[test]
fn cmyk_replaced_takes_processed_cmyk_profiles() {
    use sha2::{Digest, Sha256};
    let profiles = ifpdf_color::transform_api::cmyk(&Profiles::builtin()).to_vec();
    let plain = profiles.as_slice();
    let digest = |bytes: &[u8]| -> [u8; 32] { Sha256::digest(bytes).into() };
    let mut v5 = plain.to_vec();
    v5[8] = 5;
    let rgb = ifpdf_color::transform_api::rgb(&Profiles::builtin()).to_vec();
    let listed = || IccCmyk::listed([[7; 32], digest(plain)]);
    let unit = "/N 4 /Range [0 1 0 1 0 1 0 1]";
    let cases: [(&str, &str, &[u8], IccCmyk, bool); 9] = [
        ("plain", "/N 4", plain, IccCmyk::Device, true),
        ("unit range", unit, plain, IccCmyk::Device, true),
        ("listed", "/N 4", plain, listed(), true),
        (
            "not listed",
            "/N 4",
            plain,
            IccCmyk::listed([[7; 32]]),
            false,
        ),
        ("default", "/N 4", plain, IccCmyk::Convert, false),
        (
            "another range",
            "/N 4 /Range [0 1 0 1 0 1 0 0.5]",
            plain,
            IccCmyk::Device,
            false,
        ),
        ("truncated", "/N 4", &plain[..200], IccCmyk::Device, false),
        ("version 5", "/N 4", &v5, IccCmyk::Device, false),
        ("RGB profile", "/N 4", &rgb, IccCmyk::Device, false),
    ];
    let space = |profile| ifpdf_content::ColorSpace::IccBased {
        n: 4,
        p: None,
        alternate: None,
        alternate_dropped: false,
        profile,
    };
    for (case, dict, profile, icc_cmyk, expected) in cases {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(10, common::stream(dict, profile));
        let doc = common::open(common::file(b"", "<< >>", &objects));
        let options = ifpdf_color::Options {
            icc_cmyk,
            ..Default::default()
        };
        let planes = ifpdf_color::Planes::default();
        let mut converter = ifpdf_color::Converter::new(&doc, &planes, &options).unwrap();
        let stream = doc.value(ifpdf_model::ObjId::new(10, 0));
        let given = space(ifpdf_content::Src::Value(stream.unwrap().unwrap()));
        assert_eq!(converter.cmyk_replaced(&given).unwrap(), expected, "{case}");
        let none = space(ifpdf_content::Src::Inline(ifpdf_model::Object::Null));
        assert!(!converter.cmyk_replaced(&none).unwrap(), "no stream");
    }
}

/// PSO Uncoated cut after the data of `tag`.
fn cut_after(tag: &[u8; 4]) -> Vec<u8> {
    let number = |at: usize| u32::from_be_bytes(PSO[at..at + 4].try_into().unwrap()) as usize;
    let entry = (0..number(128)).map(|i| 132 + 12 * i);
    let at = entry
        .clone()
        .find(|&at| PSO[at..at + 4] == tag[..])
        .unwrap();
    PSO[..number(at + 4) + number(at + 8)].to_vec()
}

/// A profile cut after A2B0 paints by what is left of it, as gs, with one note; its plates are
/// neither those of the whole profile nor K 255 of the `/Alternate`. The numbers are gs 10.08.
/// The whole profile, and the cut one read as DeviceCMYK, through which no colour goes, give no
/// note.
#[test]
fn damaged_iccbased_is_read_with_a_note() {
    let cell = |profile: &[u8], icc_cmyk| {
        let objects = [(10, common::stream("/N 4 /Alternate /DeviceCMYK", profile))].into();
        let page = common::file(
            format!("/K cs 0 0 0 1 sc{F}").as_bytes(),
            "<< /ColorSpace << /K [/ICCBased 10 0 R] >> >>",
            &objects,
        );
        let options = ifpdf_color::Options {
            icc_cmyk,
            ..options(Profiles::builtin(), false, Reading::Gs)
        };
        let cell = cell_of(page, &options).expect("cell without an error");
        (process(&cell).map(|v| v >> 8), damage_notes(&cell.notes))
    };
    let near = |plates: [u16; 4], gs: [u16; 4]| {
        let far = plates.iter().zip(gs).any(|(a, b)| a.abs_diff(b) > 1);
        assert!(!far, "{plates:?} against {gs:?}");
    };
    let cut = cut_after(b"A2B0");
    let (plates, notes) = cell(&cut, IccCmyk::Convert);
    near(plates, [182, 176, 170, 208]);
    assert_eq!(notes, 1);
    let (plates, notes) = cell(PSO, IccCmyk::Convert);
    near(plates, [169, 168, 177, 197]);
    assert_eq!(notes, 0, "the whole profile");
    let (plates, notes) = cell(&cut, IccCmyk::Device);
    assert_eq!((plates, notes), ([0, 0, 0, 255], 0), "read as DeviceCMYK");
}

/// The notes of a damaged ICCBased profile.
fn damage_notes(notes: &ifpdf_color::Notes) -> usize {
    let told = |note: &&ifpdf_model::Warning| {
        note.code == "pdf.content" && note.text.starts_with("ICCBased: damaged profile, ")
    };
    notes.warnings.iter().filter(told).count()
}

/// The two ways of a colour that read the stream themselves, the space of a group and the
/// `/Process` space of an NChannel, give the note too.
#[test]
fn damaged_group_and_process_profiles_are_noted() {
    let mut objects = std::collections::BTreeMap::new();
    let profile = common::stream("/N 4 /Alternate /DeviceCMYK", &cut_after(b"B2A0"));
    objects.insert(10, profile);
    let doc = common::open(common::file(b"", "<< >>", &objects));
    let planes = ifpdf_color::Planes::default();
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let mut converter = ifpdf_color::Converter::new(&doc, &planes, &options).unwrap();
    let stream = doc.value(ifpdf_model::ObjId::new(10, 0)).unwrap().unwrap();
    let space = ifpdf_content::ColorSpace::IccBased {
        n: 4,
        p: None,
        alternate: None,
        alternate_dropped: false,
        profile: ifpdf_content::Src::Value(stream),
    };
    assert!(converter.group_space(&space).unwrap().is_ok());
    assert_eq!(damage_notes(&converter.finish()), 1, "a group space");

    let four = "0 1 0 1 0 1 0 1";
    let dict = format!("/FunctionType 4 /Domain [{four}] /Range [{four}]");
    objects.insert(11, common::stream(&dict, b"{ }"));
    let page = common::file(
        format!("/N cs 0.2 0.4 0.6 0.8 scn{F}").as_bytes(),
        "<< /ColorSpace << /N [/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK 11 0 R \
         << /Subtype /NChannel /Process << /ColorSpace [/ICCBased 10 0 R] \
         /Components [/Cyan /Magenta /Yellow /Black] >> >>] >> >>",
        &objects,
    );
    let cell = cell_of(page, &options).expect("cell without an error");
    assert_eq!(cell.painted, [Painted::Ink]);
    assert_eq!(damage_notes(&cell.notes), 1, "a /Process space");
}
