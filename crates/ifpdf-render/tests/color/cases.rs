//! The colour synthetics cases of S1-15 (brief A3): all cases of `research/23` §10 and own families
//! KP, F, I, P, O, R. Moved out of `tests/color.rs` without changing inputs and hashes of
//! `color.tsv`, so that other tests can take them (brief S1-16, Contract item 6): `#[path =
//! "../../ifpdf-render/tests/color/cases.rs"] mod color_cases;` next to `mod colorkit`
//! (`ifpdf-color/tests/common`) and `mod common` (`ifpdf-render/tests/common`).

use std::collections::BTreeMap;

use super::colorkit;
use super::common::*;

/// The expectation of the normal mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expect {
    /// 'Matched' with gs.
    Match,
    /// `NotReady`, the task label in the list.
    NotReady(&'static str),
    /// Outside the reference: the own value and the `pdf.gs_limit` warning, the hash is the own.
    Own,
    /// By the standard where gs contradicts it (part 4, the decision of 2026-11-29 'the standard is
    /// stronger than gs'): the own value and `pdf.by_standard`, the hash is the own. The gs
    /// reference of the page must differ from the own (a known discrepancy), and the gs reference
    /// on the twin ([`Case::twin`] — a file that gs draws by the standard) must match the own (diff
    /// review of part 4, finding 1). The string is an ISO 32000-1:2008 clause and the S number.
    StandardAs(&'static str),
    /// By the standard where gs departs from it and the S1-50 kind has no gs rule (C5c,
    /// coordinator ruling 2026-12-06 on the step-2 stop; like the C5a rows K2, K3, which
    /// left "matched"): own hash in the file, `color_gs_differs[kind]` > 0, own ≠ gs. The
    /// string is the clause.
    StandardKind(ifpdf_render::ColorKind, &'static str),
    /// "Matched" with an S1-50 kind counted (C5c): the counted paint is covered later on
    /// every plane where it departs from gs, so the pixels equal gs; the count is > 0 by the
    /// rule (an upper bound, like the C1 "first event"). The string is the reason.
    MatchKind(ifpdf_render::ColorKind, &'static str),
}

/// The 'draft' expectation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Draft {
    /// Not checked.
    No,
    /// 'Matched' with gs.
    Match,
    /// The own hash (drawing skipped where gs draws — F09, brief R11).
    Own,
}

pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub set: Set,
    pub expect: Expect,
    pub draft: Draft,
    /// The `gsref` complaint flag of the reference by device: `tiffsep`, `psdcmyk16`.
    pub complaint: [bool; 2],
    /// The twin `Expect::StandardAs`: the same outcome by the standard that gs draws itself.
    pub twin: Option<Vec<u8>>,
}

pub fn case(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        set: Set::Gsref,
        expect: Expect::Match,
        draft: Draft::No,
        complaint: [false; 2],
        twin: None,
    }
}

impl Case {
    pub fn set(mut self, set: Set) -> Case {
        self.set = set;
        self
    }

    pub fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    /// By the standard (`clause`) with the twin `twin`.
    pub fn standard_as(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    pub fn draft(mut self, draft: Draft) -> Case {
        self.draft = draft;
        self
    }

    pub fn complaint(mut self) -> Case {
        self.complaint = [true; 2];
        self
    }

    /// A complaint only from `tiffsep` (a spot colourant beyond capacity: `psdcmyk16` is silent,
    /// the A3 measurement).
    pub fn complaint_tiffsep(mut self) -> Case {
        self.complaint = [true, false];
        self
    }
}

// ---------- cases ----------

pub fn all() -> Vec<Case> {
    let mut cases = Vec::new();
    for (name, ids, set) in section10() {
        cases.push(page10(&name, &ids, set));
    }
    cases.extend(own());
    cases
}

/// §10 rows that left the set with gs references (S1-50 Ts5a, K2 and K3).
pub const NAMES_A: [&str; 2] = ["N05", "P01"];

/// §10 pages: the family by the first letter of the number; A3 exceptions — own pages. The profile
/// set is the reference one.
pub fn section10() -> Vec<(String, Vec<&'static str>, Set)> {
    const OWN: [&str; 16] = [
        "F09", "F17", "R13", "O27", "G18", "R14", "O29", "O30", "P02", "F07", "F12", "O17", "O18",
        "O19", "O04", "O15",
    ];
    let mut families: BTreeMap<char, Vec<&'static str>> = BTreeMap::new();
    let mut pages = Vec::new();
    for &(id, _, _) in colorkit::table::CASES {
        // N05 (DeviceN `[/No /Non]`, K2) and P01 (an empty name, K3) — the name is the row's
        // subject: by the standard own plates (S1-50 Ts5a), they left the set with gs references —
        // `color_standard.rs` (scene 9) and `ifpdf-color` `names_a_by_standard`.
        if OWN.contains(&id) || NAMES_A.contains(&id) {
            continue;
        }
        families
            .entry(id.chars().next().unwrap())
            .or_default()
            .push(id);
    }
    for (family, ids) in families {
        pages.push((format!("§10-{family}"), ids, Set::Gsref));
    }
    for id in OWN {
        pages.push((format!("§10-{id}"), vec![id], Set::Gsref));
    }
    pages
}

/// C5c: Cyan…Black in a Separation or a DeviceN without `/Process` are device colorants, no link
/// `cmyk` → `output` (S1-50 C5c, ruling (A)); gs links them (measurement O5).
pub const DEVICE_COLORANTS: &str =
    "ISO 32000-2 §8.6.6.4, process names are device colorants (S1-50 C5c); gs links cmyk → output";

/// C5c on the base O only: its process planes are painted over (Indexed CMYK, OPM 1, R9).
pub const COVERED_BASE: &str = "C5c counts the base O (device colorants), Indexed CMYK under OPM 1 paints its process planes over";

/// S3, ISO 32000-1 §7.10.1, Table 38: the function output is clamped to its `/Range`.
pub const RANGE3: &str = "ISO 32000-1 §7.10.1, табл. 38, зажим /Range (С3)";

/// S9, ISO 32000-1 §8.6.7: with OPM 1 the plane keeps only the tint 0.0.
pub const FAINT: &str = "ISO 32000-1 §8.6.7, OPM 1 keeps only the tint 0.0 (S9)";

/// The twin of a §10 case by the standard (`Expect::StandardAs`): a cell that gs draws the way the
/// standard says to draw the case. F07 (S1) — the same function without `/Encode` at the tint 1 −
/// 0.3 (f(x) = f₀(1 − x) bitwise, f32(1 − f32(0.3)) = f32(0.7)); F12 (S2) — the right subfunction
/// (object 32) at the start of its segment, tint 0; O04 (S9) — `/OP0` on the same base (the base
/// has Y = K = 0); O15 (S10) — the alternate's DeviceCMYK (1 0 0 0) at OPM 0; O17–O19 (S8) —
/// `/OP0`.
pub fn twin10(id: &str) -> Vec<u8> {
    let (_, text, _) = colorkit::table::CASES
        .iter()
        .find(|(case, _, _)| *case == id)
        .expect("§10 case");
    let (twin, space) = match id {
        "F07" => ("/TW cs 0.7 scn".to_string(), Some(61)),
        "F12" => ("/TW cs 0 scn".to_string(), Some(32)),
        "O15" => ("/OP0 gs 1 0 0 0 k".to_string(), None),
        "O04" | "O17" | "O18" | "O19" => (text.replacen("/OP1 gs", "/OP0 gs", 1), None),
        _ => panic!("no twin {id}"),
    };
    let body = colorkit::table::content(id, &twin);
    let content = format!("q 1 0 0 1 0 0 cm {body} Q\n");
    let (mut resources, mut objects) = colorkit::cells::resources();
    if let Some(object) = space {
        resources = resources.replacen(
            "/ColorSpace << ",
            &format!("/ColorSpace << /TW [/Separation /Non /DeviceCMYK {object} 0 R] "),
            1,
        );
    }
    // Object 61 — the F07 function (object 25) without `/Encode`.
    let f07 = String::from_utf8_lossy(&objects[&25]).into_owned();
    assert!(f07.contains("/Encode [4 0] /Order 3"));
    let key: &[u8] = b"/Encode [4 0] /Order 3";
    let at = objects[&25]
        .windows(key.len())
        .position(|window| window == key)
        .expect("/Encode F07");
    let mut sixty_one = objects[&25][..at].to_vec();
    sixty_one.extend_from_slice(b"/Order 3");
    sixty_one.extend_from_slice(&objects[&25][at + key.len()..]);
    objects.insert(61, sixty_one);
    colorkit::file_with(content.as_bytes(), &resources, &objects, "0 0 32 2")
}

/// A §10 page: 1 × 1 pt cells every 2 pt, 16 per row; the §10 resources.
pub fn page10(name: &str, ids: &[&str], set: Set) -> Case {
    let mut content = String::new();
    for (i, id) in ids.iter().enumerate() {
        let (x, y) = (2 * (i % 16), 2 * (i / 16));
        let body = match *id {
            "P02" => "q /SNul cs 0.5 scn 0 0 1 1 re f Q".to_string(),
            _ => {
                let (_, text, _) = colorkit::table::CASES
                    .iter()
                    .find(|(case, _, _)| case == id)
                    .expect("§10 case");
                colorkit::table::content(id, text)
            }
        };
        content.push_str(&format!("q 1 0 0 1 {x} {y} cm {body} Q\n"));
    }
    let rows = ids.len().div_ceil(16);
    let (mut resources, mut objects) = colorkit::cells::resources();
    if ids.contains(&"P02") {
        resources = resources.replacen(
            "/ColorSpace << ",
            "/ColorSpace << /SNul [/Separation /Spot#00X /DeviceCMYK 10 0 R] ",
            1,
        );
    }
    objects.retain(|_, _| true);
    let media = format!("0 0 32 {}", 2 * rows);
    let pdf = colorkit::file_with(content.as_bytes(), &resources, &objects, &media);
    let case = case(name, pdf).set(set);
    match ids {
        ["F09"] => case
            .expect(Expect::NotReady("Ilya"))
            .draft(Draft::Own)
            .complaint(),
        ["O27"] => case
            .expect(Expect::NotReady("Ilya"))
            .draft(Draft::Match)
            .complaint(),
        // A tint function that faults in evaluation: the fill is left out, as gs paints nothing of
        // it (S1-263 P4-6).
        ["F17"] => case.draft(Draft::Match).complaint(),
        // A profile the engine does not process: its Device `/Alternate`, as gs paints it
        // with a complaint; a Device alternate is not counted (S1-50 C7, D:205).
        ["R13"] => case.draft(Draft::Match).complaint(),
        ["G18"] => case.complaint(),
        ["R14"] => case.expect(Expect::Own),
        // Part 4: by the standard, §10 holds the gs measurement.
        ["F07"] => case.standard_as(
            "ISO 32000-1 §7.10.2, /Encode при любом /Order (С1)",
            twin10("F07"),
        ),
        ["F12"] => case.standard_as(BOUNDARY, twin10("F12")),
        ["O17"] | ["O18"] | ["O19"] => case.standard_as(INDEXED_OPM, twin10(ids[0])),
        ["O15"] => case.standard_as(ALTERNATE_OP, twin10("O15")),
        ["O04"] => case.standard_as(FAINT, twin10("O04")),
        // O29, O30 — a stroke with the `OP` flag: 'matched' with S1-24 (its brief, R12; before it —
        // `NotReady` 'R4 stroke (S1-24)').
        _ => case,
    }
}

/// Own families (brief A3): KP — 8, F — 33, I — 20, P — 20, O — 27, R — 9.
pub fn own() -> Vec<Case> {
    let mut cases = Vec::new();
    cases.extend(quantization());
    cases.extend(functions());
    cases.extend(icc());
    cases.extend(inks());
    cases.extend(overprint());
    cases.extend(device_params());
    cases
}

/// A page of cells: each is `q 1 0 0 1 x y cm <under> <op> 0 0 1 1 re f Q`, 16 per row every 2 pt.
pub fn grid(ops: &[String], under: &str) -> (String, String) {
    let mut content = String::new();
    for (i, op) in ops.iter().enumerate() {
        let (x, y) = (2 * (i % 16), 2 * (i / 16));
        content.push_str(&format!(
            "q 1 0 0 1 {x} {y} cm {under}{op} 0 0 1 1 re f Q\n"
        ));
    }
    let rows = ops.len().div_ceil(16).max(1);
    (content, format!("0 0 32 {}", 2 * rows))
}

/// A page of own cases: resources and objects from number 5.
pub fn pdf(media: &str, content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.to_string();
    pdf.objects = objects;
    pdf.bytes()
}

/// A page on the §10 resources (base O, spaces, states) with own states `states` on top of §10.
pub fn pdf10(media: &str, content: &str, states: &str) -> Vec<u8> {
    let (resources, objects) = colorkit::cells::resources();
    let resources = resources.replacen("/ExtGState << ", &format!("/ExtGState << {states} "), 1);
    colorkit::file_with(content.as_bytes(), &resources, &objects, media)
}

/// A tint with 4 digits.
pub fn tone(rng: &mut Lcg) -> String {
    format!("{:.4}", rng.unit())
}

/// Cell tints: the edges, the middle, exactly the bounds and random ones.
pub fn tones(rng: &mut Lcg, extra: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = ["0", "1", "0.5", "0.25", "0.75"]
        .iter()
        .chain(extra)
        .map(|s| s.to_string())
        .collect();
    while out.len() < 24 {
        out.push(tone(rng));
    }
    out
}

pub fn function_ref(n: usize) -> String {
    format!("{n} 0 R")
}

// ---------- KP — quantization ----------

/// A ramp of 65,536 u on a 256 × 256 pt page (a cell is a pixel at 72 ppi): `op(u)` — the cell's
/// colour operation.
pub fn ramp(op: impl Fn(u32) -> String) -> String {
    let mut content = String::with_capacity(65536 * 40);
    for u in 0..65536u32 {
        let (x, y) = (u % 256, u / 256);
        content.push_str(&format!("{} {x} {y} 1 1 re f\n", op(u)));
    }
    content
}

pub fn quantization() -> Vec<Case> {
    let media = "0 0 256 256";
    let k_fn = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>".to_vec();
    let g_fn = b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_vec();
    let mut cases = Vec::new();
    // Path T: a Separation directly.
    let content = format!("/S cs\n{}", ramp(|u| format!("{} scn", component_for(u))));
    cases.push(case(
        "КП-T",
        pdf(
            media,
            &content,
            "/ColorSpace << /S [/Separation /SpotA /DeviceCMYK 5 0 R] >>",
            vec![k_fn.clone()],
        ),
    ));
    // Path C: a Separation → DeviceCMYK through the alternate.
    let content = format!("/S cs\n{}", ramp(|u| format!("{} scn", component_for(u))));
    cases.push(case(
        "КП-C",
        pdf(
            media,
            &content,
            "/ColorSpace << /S [/Separation /Non /DeviceCMYK 5 0 R] >>",
            vec![k_fn.clone()],
        ),
    ));
    // Gray by path C: a Separation → DeviceGray at four intents.
    for intent in [
        "Perceptual",
        "RelativeColorimetric",
        "Saturation",
        "AbsoluteColorimetric",
    ] {
        let content = format!(
            "/{intent} ri /S cs\n{}",
            ramp(|u| format!("{} scn", component_for(u)))
        );
        cases.push(case(
            format!("КП-CG-{intent}"),
            pdf(
                media,
                &content,
                "/ColorSpace << /S [/Separation /Non /DeviceGray 5 0 R] >>",
                vec![g_fn.clone()],
            ),
        ));
    }
    // Path K through lcms: gray DeviceRGB.
    let content = ramp(|u| {
        let c = component_for(u);
        format!("{c} {c} {c} rg")
    });
    cases.push(case("КП-K-rgb", pdf(media, &content, "", Vec::new())));
    // Indexed CMYK and Gray — all entries.
    let mut rng = Lcg(0x5115_0001);
    let cmyk: String = (0..256 * 4)
        .map(|_| format!("{:02x}", rng.below(256)))
        .collect();
    let gray: String = (0..256)
        .map(|_| format!("{:02x}", rng.below(256)))
        .collect();
    let mut content = String::new();
    for i in 0..256u32 {
        content.push_str(&format!("/IC cs {i} sc {} {} 1 1 re f\n", i % 32, i / 32));
        content.push_str(&format!(
            "/IG cs {i} sc {} {} 1 1 re f\n",
            i % 32,
            8 + i / 32
        ));
    }
    cases.push(case(
        "КП-indexed",
        pdf(
            "0 0 32 16",
            &content,
            &format!(
                "/ColorSpace << /IC [/Indexed /DeviceCMYK 255 <{cmyk}>] \
                 /IG [/Indexed /DeviceGray 255 <{gray}>] >>"
            ),
            Vec::new(),
        ),
    ));
    cases
}

// ---------- F — functions ----------

/// A function page `function` (the body of object 5) as the tint transform of a Separation `/Non`
/// with the alternate DeviceCMYK; the tints are `tones`. S8, ISO 32000-1 §8.6.7: OPM 1 does not act
/// on Indexed with a CMYK base — the C, M, Y, K of the entry, as at OPM 0 (gs takes the index for
/// the cyan component, §10 O17–O19).
pub const INDEXED_OPM: &str = "ISO 32000-1 §8.6.7, OPM 1 only for DeviceCMYK (S8)";

/// S10, ISO 32000-1 §8.6.7: through the alternate under OP the process colourants are painted, the
/// spot colourants are kept (gs knocks out all planes, §10 O15).
pub const ALTERNATE_OP: &str = "ISO 32000-1 §8.6.7, under OP other colourants are not erased (S10)";

/// S2, ISO 32000-1 §7.10.4: an input exactly on a `/Bounds` bound of type 3 — the right subfunction
/// (gs — the left, §10 F12).
pub const BOUNDARY: &str = "ISO 32000-1 §7.10.4, half-open intervals (S2)";

/// An inverted `/Range` of a tint transform: gs complains and does not build the space (the
/// measurement of the part 4 diff review: the cells are gray of the previous space), rule (3) — a
/// function creation error, like F09: a refusal, the decision is Ilya's (Question 5).
pub fn reversed(case: Case) -> Case {
    case.expect(Expect::NotReady("Ilya"))
        .draft(Draft::Own)
        .complaint()
}

/// Two tint pages: the tints `edges` — their own page `<name>-kray` by the standard (`clause`), the
/// rest — the page `name`, compared with gs. An edge is (a tint, the right subfunction object, the
/// tint for it): the twin draws the subfunction directly at the start of its segment (e = e₀
/// exactly — the same input and the same computation).
pub fn tint_pages_split(
    name: &str,
    function: Vec<u8>,
    tones: &[String],
    edges: &[(&str, usize, &str)],
    extra: Vec<Vec<u8>>,
    clause: &'static str,
) -> [Case; 2] {
    let (edge, rest): (Vec<String>, Vec<String>) = tones
        .iter()
        .cloned()
        .partition(|t| edges.iter().any(|(e, _, _)| e == t));
    let cells: Vec<(usize, &str)> = edge
        .iter()
        .map(|t| {
            let (_, object, tone) = edges.iter().find(|(e, _, _)| e == t).expect("edge");
            (*object, *tone)
        })
        .collect();
    let mut objects = vec![function.clone()];
    objects.extend(extra.iter().cloned());
    let twin = direct_page(&cells, objects);
    [
        tint_page(name, function.clone(), &rest, extra.clone()),
        tint_page(&format!("{name}-край"), function, &edge, extra).standard_as(clause, twin),
    ]
}

/// A page of cells `/Y<n> cs <tint> scn`: each function `n` (objects from 5) is the tint transform
/// of its own Separation.
pub fn direct_page(cells: &[(usize, &str)], objects: Vec<Vec<u8>>) -> Vec<u8> {
    let ops: Vec<String> = cells
        .iter()
        .map(|(object, tone)| format!("/Y{object} cs {tone} scn"))
        .collect();
    let (content, media) = grid(&ops, "");
    let mut used: Vec<usize> = cells.iter().map(|(object, _)| *object).collect();
    used.sort_unstable();
    used.dedup();
    let spaces: String = used
        .iter()
        .map(|n| format!("/Y{n} [/Separation /Non /DeviceCMYK {n} 0 R] "))
        .collect();
    pdf(
        &media,
        &content,
        &format!("/ColorSpace << {spaces}>>"),
        objects,
    )
}

pub fn tint_page(name: &str, function: Vec<u8>, tones: &[String], extra: Vec<Vec<u8>>) -> Case {
    case(name, tint_pdf(function, tones, extra))
}

/// A tint page file: cells `/X cs <tint> scn`, the tint transform is object 5, `extra` — from 6.
pub fn tint_pdf(function: Vec<u8>, tones: &[String], extra: Vec<Vec<u8>>) -> Vec<u8> {
    let ops: Vec<String> = tones.iter().map(|t| format!("/X cs {t} scn")).collect();
    let (content, media) = grid(&ops, "");
    let mut objects = vec![function];
    objects.extend(extra);
    pdf(
        &media,
        &content,
        "/ColorSpace << /X [/Separation /Non /DeviceCMYK 5 0 R] >>",
        objects,
    )
}

/// Samples: random, by `bits`, `count` of them.
pub fn samples(rng: &mut Lcg, bits: u8, count: usize) -> Vec<u32> {
    let max = if bits == 32 {
        u64::from(u32::MAX)
    } else {
        (1u64 << bits) - 1
    };
    (0..count)
        .map(|_| (rng.next() % (max + 1)) as u32)
        .collect()
}

pub fn functions() -> Vec<Case> {
    let mut rng = Lcg(0x5115_F000);
    let mut cases = Vec::new();
    // Type 0, `/Order 1`: all bps, Size 2…9.
    for (k, bits) in [1u8, 2, 4, 8, 12, 16, 24, 32].into_iter().enumerate() {
        let size = 2 + (k as u32 % 8);
        let data = samples(&mut rng, bits, size as usize * 4);
        let function = colorkit::sampled(&[size], bits, &data, 4, "");
        let tones = tones(&mut rng, &[]);
        cases.push(tint_page(
            &format!("Ф-t0-bps{bits}-size{size}"),
            function,
            &tones,
            Vec::new(),
        ));
    }
    // Type 0, `/Order 3`.
    for (bits, size) in [(8u8, 2u32), (8, 5), (16, 9)] {
        let data = samples(&mut rng, bits, size as usize * 4);
        let function = colorkit::sampled(&[size], bits, &data, 4, "/Order 3");
        let tones = tones(&mut rng, &[]);
        cases.push(tint_page(
            &format!("Ф-t0-order3-bps{bits}-size{size}"),
            function,
            &tones,
            Vec::new(),
        ));
    }
    // `/Encode` and `/Decode`.
    let data = samples(&mut rng, 8, 6 * 4);
    let function = colorkit::sampled(&[6], 8, &data, 4, "/Encode [5 1]");
    let tones_e = tones(&mut rng, &[]);
    cases.push(tint_page("Ф-t0-encode", function, &tones_e, Vec::new()));
    let data = samples(&mut rng, 8, 4 * 4);
    let function = colorkit::sampled(&[4], 8, &data, 4, "/Decode [1 0 0.2 0.9 0 0.5 0.3 1]");
    let tones_d = tones(&mut rng, &[]);
    cases.push(tint_page("Ф-t0-decode", function, &tones_d, Vec::new()));
    // Type 2: N, C0/C1, `/Domain`, `/Range`.
    for (k, (n, extra)) in [
        ("1", ""),
        ("2.2", ""),
        ("0.4545", ""),
        ("3.7", ""),
        ("1.5", "/Domain [0.2 0.8]"),
        ("0.8", "/Range [0 0.6 0 0.6 0 0.6 0 0.6]"),
    ]
    .into_iter()
    .enumerate()
    {
        let c0: Vec<String> = (0..4).map(|_| tone(&mut rng)).collect();
        let c1: Vec<String> = (0..4).map(|_| tone(&mut rng)).collect();
        let domain = if extra.contains("/Domain") {
            String::new()
        } else {
            "/Domain [0 1]".into()
        };
        let function = format!(
            "<< /FunctionType 2 {domain} {extra} /C0 [{}] /C1 [{}] /N {n} >>",
            c0.join(" "),
            c1.join(" ")
        )
        .into_bytes();
        let tones = tones(&mut rng, &["0.2", "0.8", "0.1", "0.9"]);
        cases.push(tint_page(
            &format!("Ф-t2-{k}"),
            function,
            &tones,
            Vec::new(),
        ));
    }
    // Type 3: bounds, `/Encode`, nesting, different subfunctions.
    let t2 = |rng: &mut Lcg| -> Vec<u8> {
        let c0: Vec<String> = (0..4).map(|_| tone(rng)).collect();
        let c1: Vec<String> = (0..4).map(|_| tone(rng)).collect();
        format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
            c0.join(" "),
            c1.join(" ")
        )
        .into_bytes()
    };
    for (k, parts) in [2usize, 3, 5].into_iter().enumerate() {
        let mut bounds: Vec<f64> = (1..parts).map(|_| rng.unit()).collect();
        bounds.sort_by(f64::total_cmp);
        let bounds: Vec<String> = bounds.iter().map(|b| format!("{b:.3}")).collect();
        let encode: Vec<&str> = (0..parts)
            .flat_map(|j| {
                if (j + k) % 2 == 0 {
                    ["0", "1"]
                } else {
                    ["1", "0"]
                }
            })
            .collect();
        let refs: Vec<String> = (0..parts).map(|j| function_ref(6 + j)).collect();
        let function = format!(
            "<< /FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}] >>",
            refs.join(" "),
            bounds.join(" "),
            encode.join(" ")
        )
        .into_bytes();
        let extra: Vec<Vec<u8>> = (0..parts).map(|_| t2(&mut rng)).collect();
        let edges: Vec<&str> = bounds.iter().map(String::as_str).collect();
        let tones = tones(&mut rng, &edges);
        // Bound j — the right subfunction j + 1 (object 7 + j), e₀ of its `/Encode` pair.
        let sides: Vec<(&str, usize, &str)> = edges
            .iter()
            .enumerate()
            .map(|(j, edge)| (*edge, 7 + j, if (j + 1 + k) % 2 == 0 { "0" } else { "1" }))
            .collect();
        cases.extend(tint_pages_split(
            &format!("Ф-t3-{parts}"),
            function,
            &tones,
            &sides,
            extra,
            BOUNDARY,
        ));
    }
    let inner = b"<< /FunctionType 3 /Domain [0 1] /Functions [7 0 R 8 0 R] /Bounds [0.3] \
                  /Encode [0 1 1 0] >>"
        .to_vec();
    let function = b"<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R 9 0 R] /Bounds [0.6] \
                     /Encode [0 1 0 0.5] >>"
        .to_vec();
    let extra = vec![inner, t2(&mut rng), t2(&mut rng), t2(&mut rng)];
    // 0.18 — the 0.3 bound of the inner function after the outer one's `/Encode` (in float 0.18/0.6
    // is exactly 0.3). The right subfunctions: the outer — object 9 (e₀ = 0), the inner — 8 (e₀ =
    // 1).
    let edges = ["0.6", "0.18"];
    let tones_n = tones(&mut rng, &edges);
    cases.extend(tint_pages_split(
        "Ф-t3-nested",
        function,
        &tones_n,
        &[("0.6", 9, "0"), ("0.18", 8, "1")],
        extra,
        BOUNDARY,
    ));
    let mixed = b"<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R 7 0 R 8 0 R] \
                  /Bounds [0.3 0.7] /Encode [0 1 0 1 0 1] >>"
        .to_vec();
    let data = samples(&mut rng, 8, 5 * 4);
    let extra = vec![
        colorkit::sampled(&[5], 8, &data, 4, ""),
        t2(&mut rng),
        colorkit::calc("{ dup 0.5 mul exch dup mul 0.3 0.1 }", "0 1 0 1 0 1 0 1"),
    ];
    let edges = ["0.3", "0.7"];
    let tones_m = tones(&mut rng, &edges);
    cases.extend(tint_pages_split(
        "Ф-t3-mixed",
        mixed,
        &tones_m,
        &[("0.3", 7, "0"), ("0.7", 8, "0")],
        extra,
        BOUNDARY,
    ));
    // Type 4: operators, `if`/`ifelse`, `bitshift`.
    for (name, program) in [
        (
            "arith",
            "{ dup dup dup 0.5 mul exch 0.25 add 2 div 3 -1 roll dup mul 4 -1 roll neg 1 add }",
        ),
        (
            "trig",
            "{ dup 360 mul sin abs exch dup 180 mul cos abs exch dup 1 add ln 0.7 mul exch \
             0.5 add 2 exch exp 4 div }",
        ),
        (
            "trig2",
            "{ dup 1 exch atan 90 div exch dup 10 mul 1 add log exch dup sqrt exch 0.5 mul }",
        ),
        (
            "stack",
            "{ dup 0.5 2 copy add 3 1 roll mul exch 2 index sub abs 0.3 }",
        ),
        (
            "ifelse",
            "{ dup 0.5 gt { 1 exch sub } { 2 mul } ifelse dup 0.3 lt { pop 0 } if dup dup \
             0.25 ge exch 0.75 le and { 0.9 } { 0.1 } ifelse 0 0 }",
        ),
        // The boolean `gt not` — by the standard (S5): here `le`, the page with `not` — `F-t4-not`.
        (
            "bool",
            "{ dup 0.5 ne { 0.2 add } if dup 0.7 le { 0.1 sub } if abs dup 0.4 lt true \
             xor { 0.5 } { 0.6 } ifelse 0 0 }",
        ),
        (
            "bitshift",
            "{ 255 mul cvi dup 2 bitshift 1023 and 1023 div exch dup -1 bitshift 255 div exch \
             7 and 7 div 0 }",
        ),
        (
            "idiv",
            "{ 100 mul cvi dup 7 idiv 14 div exch dup 7 mod 7 div exch 3 add 105 div 0.5 }",
        ),
        (
            "round",
            "{ 10 mul dup round 10 div exch dup floor 10 div exch dup ceiling 10 div exch \
             truncate 10 div }",
        ),
        // Step 5 (measurement V4): a boolean with an integer on top — over integers; `if`, `ifelse`
        // without procedures — skipped (`pdf.content`, gs is silent).
        (
            "bool-int",
            "{ dup 0.5 gt 1 and { 0.8 } { 0.2 } ifelse exch 0.3 lt 1 xor { 0.6 } { 0.4 } \
             ifelse 0 0 }",
        ),
        ("bare-if", "{ dup ifelse 0.5 mul dup if 0.3 add 0 0 }"),
    ] {
        let function = colorkit::calc(program, "0 1 0 1 0 1 0 1");
        let tones = tones(&mut rng, &["0.05", "0.3", "0.7", "0.95"]);
        cases.push(tint_page(
            &format!("Ф-t4-{name}"),
            function,
            &tones,
            Vec::new(),
        ));
    }
    // S5, ISO 32000-1 §7.10.5.1: the boolean `not` is a logical negation (gs — a bitwise one, `gt
    // not` is always true, measurement V2). Its own tint generator: the other pages do not shift.
    // The twin — the same program with `le` instead of `gt not` (the page `F-t4-bool`) on the same
    // tints.
    let program = "{ dup 0.5 ne { 0.2 add } if dup 0.7 gt not { 0.1 sub } if abs dup 0.4 lt \
                   true xor { 0.5 } { 0.6 } ifelse 0 0 }";
    let function = colorkit::calc(program, "0 1 0 1 0 1 0 1");
    let twin = colorkit::calc(&program.replacen("gt not", "le", 1), "0 1 0 1 0 1 0 1");
    let tones_not = tones(&mut Lcg(0x5115_F004), &["0.05", "0.3", "0.7", "0.95"]);
    let twin = tint_pdf(twin, &tones_not, Vec::new());
    cases.push(
        tint_page("Ф-t4-not", function, &tones_not, Vec::new()).standard_as(
            "ISO 32000-1 §7.10.5.1, not of a boolean — logical (S5)",
            twin,
        ),
    );
    // S3, S4, ISO 32000-1 §7.10.1, Table 38: an output outside `/Range` and an input outside
    // `/Domain` are clamped; gs does not clamp its `/Range` of types 3 and 4 and the `/Domain` of
    // type 4 (F1, F4).
    let mut rng = Lcg(0x5115_F005);
    // The bound is 0.45, not 0.5 of the tints: at the bound S2 applies, not S3.
    let range3 = b"<< /FunctionType 3 /Domain [0 1] /Range [0 0.6 0 0.4 0 1 0 1] \
                   /Functions [6 0 R 7 0 R] /Bounds [0.45] /Encode [0 1 0 1] >>"
        .to_vec();
    let extra = vec![t2(&mut rng), t2(&mut rng)];
    let tones_r = tones(&mut rng, &[]);
    // The type 3 twin — the same `/Range` on the type 2 subfunctions (gs applies it, `research/23`
    // §3.2–3.3), the function itself has no `/Range`; the type 3 output is the subfunction's
    // output.
    let twin3 = b"<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R 7 0 R] /Bounds [0.45] \
                  /Encode [0 1 0 1] >>"
        .to_vec();
    let twin_extra: Vec<Vec<u8>> = extra
        .iter()
        .map(|f| {
            String::from_utf8_lossy(f)
                .replacen(
                    "/Domain [0 1]",
                    "/Domain [0 1] /Range [0 0.6 0 0.4 0 1 0 1]",
                    1,
                )
                .into_bytes()
        })
        .collect();
    let twin = tint_pdf(twin3, &tones_r, twin_extra);
    cases.push(tint_page("Ф-t3-range", range3, &tones_r, extra).standard_as(RANGE3, twin));
    // The type 4 twin — an explicit clamp of the first output to [0, 0.6] (`if`) at `/Range [0 1
    // …]`. The program leaves exactly 4 operands: extra ones are a broken input (§7.10.5.1).
    let program = "{ dup 0.5 add exch 0.3 0 }";
    let range4 = colorkit::calc(program, "0 0.6 0 1 0 1 0 1");
    let clamped = program.replacen(
        "0.3 0 }",
        "0.3 0 4 -1 roll dup 0.6 gt { pop 0.6 } if dup 0 lt { pop 0 } if 4 1 roll }",
        1,
    );
    let tones_4 = tones(&mut rng, &[]);
    let twin = tint_pdf(
        colorkit::calc(&clamped, "0 1 0 1 0 1 0 1"),
        &tones_4,
        Vec::new(),
    );
    cases.push(tint_page("Ф-t4-range", range4, &tones_4, Vec::new()).standard_as(RANGE3, twin));
    let domain4 = colorkit::stream(
        "/FunctionType 4 /Domain [0.2 0.7] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.5 mul exch 1 exch sub 0 0 }",
    );
    // The twin — an explicit clamp of the input to [0.2, 0.7] (`if`) at `/Domain [0 1]`.
    let twin_domain = colorkit::stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.2 lt { pop 0.2 } if dup 0.7 gt { pop 0.7 } if dup 0.5 mul exch 1 exch sub 0 0 }",
    );
    let tones_d = tones(&mut rng, &["0.1", "0.8"]);
    // A broken input at S3 — as gs (comparison): an output of ±∞ (`ln 0`, `exp` overflow; §7.10.5.2
    // — an error) and an inverted `/Range` (Table 38) are not clamped by their own `/Range`.
    let mut broken = Lcg(0x5115_F006);
    for (name, program, range) in [
        (
            "Ф-t4-inf",
            "{ dup 0.5 lt { pop 0 ln } { pop 10 1000 exp } ifelse 0.3 0 0 }",
            "0.2 0.6 0 1 0 1 0 1",
        ),
        (
            "Ф-t4-reversed",
            "{ dup 0.5 mul exch 0.3 0 }",
            "0.6 0.2 0.8 0 0 1 0 1",
        ),
    ] {
        let function = colorkit::calc(program, range);
        let tones_b = tones(&mut broken, &[]);
        let case = tint_page(name, function, &tones_b, Vec::new());
        cases.push(if name == "Ф-t4-reversed" {
            reversed(case)
        } else {
            case
        });
    }
    let reversed3 = b"<< /FunctionType 3 /Domain [0 1] /Range [0.6 0 0.4 0 0 1 0 1] \
                      /Functions [6 0 R 7 0 R] /Bounds [0.5] /Encode [0 1 0 1] >>"
        .to_vec();
    let extra = vec![t2(&mut broken), t2(&mut broken)];
    let tones_b = tones(&mut broken, &[]);
    cases.push(reversed(tint_page(
        "Ф-t3-reversed",
        reversed3,
        &tones_b,
        extra,
    )));
    let twin = tint_pdf(twin_domain, &tones_d, Vec::new());
    cases.push(
        tint_page("Ф-t4-domain", domain4, &tones_d, Vec::new())
            .standard_as("ISO 32000-1 §7.10.1, табл. 38, зажим /Domain (С4)", twin),
    );
    cases
}

// ---------- I — ICC ----------

pub fn icc() -> Vec<Case> {
    let mut rng = Lcg(0x5115_1CC0);
    let mut cases = Vec::new();
    let rgb = |rng: &mut Lcg| format!("{} {} {}", tone(rng), tone(rng), tone(rng));
    let cmyk = |rng: &mut Lcg| {
        let mut c: Vec<String> = (0..4).map(|_| tone(rng)).collect();
        // Zeros — so that OPM 1 tells the components apart.
        let zero = rng.below(5) as usize;
        if zero < 4 {
            c[zero] = "0".into();
        }
        c.join(" ")
    };
    let cells = |rng: &mut Lcg, f: &dyn Fn(&mut Lcg) -> String| -> Vec<String> {
        (0..32).map(|_| f(rng)).collect()
    };
    // DeviceRGB at four intents, an unknown one and through `/RI`.
    for (name, prefix, complaint) in [
        ("И-rgb-relative", "", false),
        ("И-rgb-perceptual", "/Perceptual ri ", false),
        ("И-rgb-saturation", "/Saturation ri ", false),
        ("И-rgb-absolute", "/AbsoluteColorimetric ri ", false),
        ("И-rgb-unknown", "/Foo ri ", true),
        ("И-rgb-RI", "/RP gs ", false),
    ] {
        let ops: Vec<String> = cells(&mut rng, &|rng| format!("{prefix}{} rg", rgb(rng)));
        let (content, media) = grid(&ops, "");
        let mut c = case(name, pdf10(&media, &content, ""));
        if complaint {
            c = c.complaint();
        }
        cases.push(c);
    }
    // Lab: the D50 white point, the default `/Range` and a narrow one.
    let lab = |rng: &mut Lcg| {
        format!(
            "{:.2} {:.2} {:.2}",
            100.0 * rng.unit(),
            -100.0 + 200.0 * rng.unit(),
            -100.0 + 200.0 * rng.unit()
        )
    };
    for (name, space) in [
        ("И-lab", "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]"),
        (
            "И-lab-range",
            "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-50 50 -60 60] >>]",
        ),
    ] {
        let ops: Vec<String> = cells(&mut rng, &|rng| format!("/X cs {} sc", lab(rng)));
        let (content, media) = grid(&ops, "");
        cases.push(case(
            name,
            pdf(
                &media,
                &content,
                &format!("/ColorSpace << /X {space} >>"),
                Vec::new(),
            ),
        ));
    }
    // ICCBased Gray, RGB, CMYK (identity and a foreign profile), RGB at Perceptual.
    for (name, profile, n, prefix) in [
        ("И-icc-gray", GREY, 1, ""),
        ("И-icc-rgb", SRGB, 3, ""),
        ("И-icc-cmyk-equal", ISOCOATED, 4, ""),
        ("И-icc-cmyk-pso", PSO, 4, ""),
        ("И-icc-rgb-perceptual", SRGB, 3, "/Perceptual ri "),
        ("И-icc-pso-saturation", PSO, 4, "/Saturation ri "),
    ] {
        let ops: Vec<String> = cells(&mut rng, &|rng| {
            let c: Vec<String> = (0..n).map(|_| tone(rng)).collect();
            format!("{prefix}/X cs {} sc", c.join(" "))
        });
        let (content, media) = grid(&ops, "");
        cases.push(case(
            name,
            pdf(
                &media,
                &content,
                "/ColorSpace << /X [/ICCBased 5 0 R] >>",
                vec![stream(&format!("/N {n}"), profile)],
            ),
        ));
    }
    // CalRGB and CalGray with random parameters.
    for k in 0..2 {
        let gamma: Vec<String> = (0..3)
            .map(|_| format!("{:.3}", 1.0 + 1.6 * rng.unit()))
            .collect();
        let base = [
            0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
        ];
        let matrix: Vec<String> = base
            .iter()
            .map(|v| format!("{:.4}", v * (0.9 + 0.2 * rng.unit())))
            .collect();
        let white = if k == 0 {
            "[0.9505 1 1.089]"
        } else {
            "[0.9642 1 0.8249]"
        };
        let space = format!(
            "[/CalRGB << /WhitePoint {white} /Gamma [{}] /Matrix [{}] >>]",
            gamma.join(" "),
            matrix.join(" ")
        );
        let ops: Vec<String> = cells(&mut rng, &|rng| format!("/X cs {} sc", rgb(rng)));
        let (content, media) = grid(&ops, "");
        cases.push(case(
            format!("И-calrgb-{k}"),
            pdf(
                &media,
                &content,
                &format!("/ColorSpace << /X {space} >>"),
                Vec::new(),
            ),
        ));
        let space = format!(
            "[/CalGray << /WhitePoint {white} /Gamma {:.3} >>]",
            1.0 + 1.6 * rng.unit()
        );
        let ops: Vec<String> = cells(&mut rng, &|rng| format!("/X cs {} sc", tone(rng)));
        let (content, media) = grid(&ops, "");
        cases.push(case(
            format!("И-calgray-{k}"),
            pdf(
                &media,
                &content,
                &format!("/ColorSpace << /X {space} >>"),
                Vec::new(),
            ),
        ));
    }
    // ICCBased equal to `gray`: a ramp at four intents (measurement V1).
    for intent in [
        "RelativeColorimetric",
        "Perceptual",
        "Saturation",
        "AbsoluteColorimetric",
    ] {
        let content = format!(
            "/{intent} ri /X cs\n{}",
            ramp(|u| format!("{} sc", component_for(u)))
        );
        cases.push(case(
            format!("И-icc-gray-ramp-{intent}"),
            pdf(
                "0 0 256 256",
                &content,
                "/ColorSpace << /X [/ICCBased 5 0 R] >>",
                vec![stream("/N 1", GREY)],
            ),
        ));
    }
    // The page gray link (measurement V1): the first event at an intent — drawing DeviceGray, an
    // ICCBased equal to `gray`, or registering a spot colourant with an alternate gray.
    let grays = |rng: &mut Lcg| -> Vec<String> { (0..6).map(|_| tone(rng)).collect() };
    let g = grays(&mut rng);
    let mix = |first: &str, rest: &[&str]| -> Vec<String> {
        let mut ops: Vec<String> = Vec::new();
        for (k, kind) in std::iter::once(&first).chain(rest).enumerate() {
            for t in &g {
                ops.push(match *kind {
                    "dev" => format!("{t} g"),
                    "icc" => format!("/ISG cs {t} sc"),
                    "idx" => format!("/IG cs {} sc", (k * 37) % 256),
                    "alt" => format!("/XG cs {t} scn"),
                    other => other.to_string(),
                });
            }
        }
        ops
    };
    for (name, intent, first, rest) in [
        (
            "И-gray-icc-first",
            "Perceptual",
            "icc",
            &["dev", "idx", "alt"][..],
        ),
        (
            "И-gray-dev-first",
            "Perceptual",
            "dev",
            &["icc", "idx", "alt"][..],
        ),
        ("И-gray-alt-first", "Saturation", "alt", &["icc", "dev"][..]),
        (
            "И-gray-idx-icc",
            "AbsoluteColorimetric",
            "idx",
            &["icc", "dev"][..],
        ),
        (
            "И-gray-icc-abs",
            "AbsoluteColorimetric",
            "icc",
            &["alt", "idx", "dev"][..],
        ),
    ] {
        let ops: Vec<String> = mix(first, rest)
            .into_iter()
            .map(|op| format!("/{intent} ri {op}"))
            .collect();
        let (content, media) = grid(&ops, "");
        cases.push(case(name, pdf10(&media, &content, "")));
    }
    // Registering a spot colourant with an alternate DeviceGray (`EqZ`, `EqG`) — without drawing
    // and after drawing DeviceGray; at another intent.
    for (name, prefix) in [
        ("И-gray-cs", "/Perceptual ri /EqZ cs "),
        (
            "И-gray-cs-after",
            "/Perceptual ri 0.5 g 0 0 1 1 re f /EqZ cs ",
        ),
        ("И-gray-cs-other", "/Saturation ri /EqZ cs /Perceptual ri "),
        (
            "И-gray-cs-fill",
            "/Perceptual ri /EqG cs 0.6 scn 0 0 1 1 re f ",
        ),
    ] {
        let ops: Vec<String> = g
            .iter()
            .map(|t| format!("/Perceptual ri {t} g"))
            .chain(g.iter().map(|t| format!("/Perceptual ri /ISG cs {t} sc")))
            .collect();
        let mut content = format!("q {prefix}Q\n");
        let (cells, media) = grid(&ops, "");
        content.push_str(&cells);
        cases.push(case(name, pdf10(&media, &content, "")));
    }
    // `gsref-foreign`: DeviceCMYK, Separation `/Cyan`, DeviceN `[Cyan Magenta]` with the flag and
    // without.
    let ops: Vec<String> = cells(&mut rng, &|rng| format!("{} k", cmyk(rng)));
    let (content, media) = grid(&ops, "");
    cases.push(case("И-foreign-cmyk", pdf10(&media, &content, "")).set(Set::Foreign));
    for (name, under) in [
        ("И-foreign-cyan", ""),
        (
            "И-foreign-cyan-op",
            "/BO cs 1 0.4 0 0 1 scn 0 0 1 1 re f /OP1 gs ",
        ),
    ] {
        let ops: Vec<String> = cells(&mut rng, &|rng| format!("/SC cs {} scn", tone(rng)));
        let (content, media) = grid(&ops, under);
        cases.push(
            case(name, pdf10(&media, &content, ""))
                .set(Set::Foreign)
                .expect(Expect::StandardKind(
                    ifpdf_render::ColorKind::Names,
                    DEVICE_COLORANTS,
                )),
        );
    }
    for (name, under) in [
        ("И-foreign-cm", ""),
        (
            "И-foreign-cm-op",
            "/BO cs 1 0.4 0 0 1 scn 0 0 1 1 re f /OP1 gs ",
        ),
    ] {
        let ops: Vec<String> = cells(&mut rng, &|rng| {
            format!("/NCM cs {} {} scn", tone(rng), tone(rng))
        });
        let (content, media) = grid(&ops, under);
        cases.push(
            case(name, pdf10(&media, &content, ""))
                .set(Set::Foreign)
                .expect(Expect::StandardKind(
                    ifpdf_render::ColorKind::Names,
                    DEVICE_COLORANTS,
                )),
        );
    }
    // S6, ISO 32000-1 §8.6.6.3: an Indexed entry byte — into the range of the Lab base component;
    // gs does not apply the base `/Range` (L2), b/255 goes straight into the [−128, 127] encoding.
    // The twin — Lab with the encoding `/Range` and recomputed a, b bytes (an f32 computation: the
    // same ⌊·65535⌋; L without recomputation, its range and encoding are [0, 100]): at the default
    // `/Range` [−100, 100] and at a in [−50, 50] the bytes 0, 51, …, 255 map to 28, 68, …, 228 and
    // 78, 98, …, 178; at b in [−60, 60] the bytes 0, 17, …, 255 map to 68, 76, …, 188.
    const AB100: [(u8, u8); 6] = [
        (0, 28),
        (51, 68),
        (102, 108),
        (153, 148),
        (204, 188),
        (255, 228),
    ];
    const A50: [(u8, u8); 6] = [
        (0, 78),
        (51, 98),
        (102, 118),
        (153, 138),
        (204, 158),
        (255, 178),
    ];
    let b60: Vec<(u8, u8)> = (0..16u8).map(|k| (17 * k, 68 + 8 * k)).collect();
    let mut lab_rng = Lcg(0x5115_1CC6);
    let mut entry = |a: &[(u8, u8)], b: &[(u8, u8)]| {
        let l = lab_rng.below(256) as u8;
        let (a, at) = a[lab_rng.below(a.len() as u64) as usize];
        let (b, bt) = b[lab_rng.below(b.len() as u64) as usize];
        ([l, a, b], [l, at, bt])
    };
    let (mut ild, mut ildt, mut iln, mut ilnt) =
        (String::new(), String::new(), String::new(), String::new());
    for _ in 0..8 {
        let (bytes, twin) = entry(&AB100, &AB100);
        ild.extend(bytes.iter().map(|b| format!("{b:02x}")));
        ildt.extend(twin.iter().map(|b| format!("{b:02x}")));
        let (bytes, twin) = entry(&A50, &b60);
        iln.extend(bytes.iter().map(|b| format!("{b:02x}")));
        ilnt.extend(twin.iter().map(|b| format!("{b:02x}")));
    }
    let lab = |range: &str, table: &str| {
        format!("[/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] {range}>>] 7 <{table}>]")
    };
    let full = "/Range [-128 127 -128 127] ";
    // The names are not from §10 (§10 has `/ILd`: a repeated key in `/ColorSpace` takes the §10
    // one).
    let page = |spaces: [String; 2]| {
        let spaces = format!("/ILx {} /ILy {} ", spaces[0], spaces[1]);
        let ops: Vec<String> = ["ILx", "ILy"]
            .iter()
            .flat_map(|space| (0..8).map(move |i| format!("/{space} cs {i} sc")))
            .collect();
        let (content, media) = grid(&ops, "");
        let (resources, objects) = colorkit::cells::resources();
        let resources =
            resources.replacen("/ColorSpace << ", &format!("/ColorSpace << {spaces}"), 1);
        colorkit::file_with(content.as_bytes(), &resources, &objects, &media)
    };
    let pdf = page([lab("", &ild), lab("/Range [-50 50 -60 60] ", &iln)]);
    let twin = page([lab(full, &ildt), lab(full, &ilnt)]);
    cases.push(case("И-indexed-lab-range", pdf).standard_as(
        "ISO 32000-1 §8.6.6.3, запись Indexed в /Range базы (С6)",
        twin,
    ));
    // ICCBased with a `/Range` not by the profile (§8.6.5.5) — a broken input: as gs (comparison),
    // the entry b/255, `pdf.content`. The sRGB of object 20 with `/Range [0 2 …]`; the table —
    // bytes 0, 17, …
    let table: String = (0..15).map(|i| format!("{:02x}", i * 17)).collect();
    let spaces = format!("/IIR [/Indexed [/ICCBased 20 0 R] 4 <{table}>] ");
    let (resources, objects) = colorkit::cells::resources();
    let resources = resources.replacen("/ColorSpace << ", &format!("/ColorSpace << {spaces}"), 1);
    let ops: Vec<String> = (0..5).map(|i| format!("/IIR cs {i} sc")).collect();
    let (content, media) = grid(&ops, "");
    let pdf = colorkit::file_with(content.as_bytes(), &resources, &objects, &media);
    cases.push(case("И-indexed-icc-range", pdf));
    // Lab with an inverted `/Range` (§8.6.5.4 requires min ≤ max) — a broken input, as gs
    // (comparison): directly and as the base of an Indexed.
    let mut lab_rng = Lcg(0x5115_1CC7);
    let mut ops: Vec<String> = (0..12)
        .map(|_| {
            format!(
                "/Lrev cs {:.1} {:.1} {:.1} sc",
                100.0 * lab_rng.unit(),
                -120.0 + 240.0 * lab_rng.unit(),
                -120.0 + 240.0 * lab_rng.unit()
            )
        })
        .collect();
    ops.extend((0..5).map(|i| format!("/ILrev cs {i} sc")));
    let spaces = format!(
        "/Lrev [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [50 -50 60 -60] >>] /ILrev \
         [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [50 -50 60 -60] >>] 4 \
         <{table}>] "
    );
    let (content, media) = grid(&ops, "");
    let (resources, objects) = colorkit::cells::resources();
    let resources = resources.replacen("/ColorSpace << ", &format!("/ColorSpace << {spaces}"), 1);
    let pdf = colorkit::file_with(content.as_bytes(), &resources, &objects, &media);
    cases.push(case("И-lab-reversed", pdf));
    // S7, ISO 32000-1 §8.6.6.3: a real index — to the nearest; gs rounds up already at a fraction >
    // 0.49999 (`research/23` §4.7). Float tints — in the band (0.49999; 0.5). The twin — integer
    // indexes (⌊v⌋: the fraction is less than 0.5). Also 2.4999999 and 7.49999999 — exactly 2.5 and
    // 7.5 in float: the index by the standard is from the lexeme (Annex C).
    let values = [
        "0.499995",
        "1.499995",
        "2.499995",
        "10.499995",
        "100.49999",
        "2.4999999",
        "7.49999999",
    ];
    let ops: Vec<String> = values.iter().map(|v| format!("/IC cs {v} sc")).collect();
    let whole: Vec<String> = values
        .iter()
        .map(|v| format!("/IC cs {} sc", v.split('.').next().expect("integer part")))
        .collect();
    let (content, media) = grid(&ops, "");
    let (twin, _) = grid(&whole, "");
    cases.push(
        case("И-indexed-round", pdf10(&media, &content, "")).standard_as(
            "ISO 32000-1 §8.6.6.3 and Annex C, the index to the nearest integer (S7)",
            pdf10(&media, &twin, ""),
        ),
    );
    cases
}

// ---------- P — colourants ----------

/// A Separation named `name` with a tint in K (the object `function`).
pub fn separation(name: &str, function: usize) -> String {
    format!("[/Separation /{name} /DeviceCMYK {function} 0 R]")
}

pub const K_FN: &[u8] = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";

/// A type 4 function with `n` inputs and an output (0, 0, 0, the first input).
pub fn devn_fn(n: usize) -> Vec<u8> {
    let domain = vec!["0 1"; n].join(" ");
    let pops = "exch pop ".repeat(n.saturating_sub(1));
    stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{ {pops}0 0 0 4 -1 roll }}").as_bytes(),
    )
}

pub fn inks() -> Vec<Case> {
    let mut rng = Lcg(0x5115_0111);
    let mut cases = Vec::new();
    // Prefixes `None`, `None`, case, process names.
    let spaces = [
        ("E", separation("", 5)),
        ("N", separation("N", 5)),
        ("No", separation("No", 5)),
        ("Non", separation("Non", 5)),
        ("None", separation("None", 5)),
        ("Nonex", separation("Nonex", 5)),
        ("cy", separation("cyan", 5)),
        ("Cy", separation("Cyan", 5)),
        ("bl", separation("black", 5)),
        ("Bl", separation("Black", 5)),
        ("Ye", separation("Yellow", 5)),
    ];
    let resources: String = spaces
        .iter()
        .map(|(key, space)| format!("/{key} {space} "))
        .collect();
    let resources = format!("/ColorSpace << {resources}>>");
    // P-none-prefix (empty, N, No, Non, None, Nonex) — names (a) are the row's subject (K3, S1-50
    // Ts5a): by the standard own plates, gs has the alternate, and gs will give no twin with such
    // plates; the row moved to `color_standard.rs` (`names_none_prefix_page`).
    let ops: Vec<String> = ["cy", "Cy", "bl", "Bl", "Ye"]
        .iter()
        .flat_map(|key| ["0.5", "1", "0.25"].map(|t| format!("/{key} cs {t} scn")))
        .collect();
    let (content, media) = grid(&ops, "0 0 1 0 k 0 0 1 1 re f ");
    cases.push(case(
        "П-case",
        pdf(&media, &content, &resources, vec![K_FN.to_vec()]),
    ));
    // `/Colorants`, NChannel, process names in a DeviceN.
    let colorants = format!(
        "[/DeviceN [/DX /DY] /DeviceCMYK 6 0 R << /Colorants << /DX {} >> >>]",
        separation("DX", 5)
    );
    let nchannel = format!(
        "[/DeviceN [/Cyan /DZ] /DeviceCMYK 6 0 R << /Subtype /NChannel /Colorants << /DZ {} >> \
         /Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta /Yellow /Black] >> >>]",
        separation("DZ", 5)
    );
    let process = "[/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK 7 0 R]";
    for (name, space, n) in [
        ("П-colorants", colorants.as_str(), 2usize),
        ("П-nchannel", nchannel.as_str(), 2),
        ("П-process", process, 4),
    ] {
        let ops: Vec<String> = (0..16)
            .map(|_| {
                let t: Vec<String> = (0..n).map(|_| tone(&mut rng)).collect();
                format!("/X cs {} scn", t.join(" "))
            })
            .collect();
        let (content, media) = grid(&ops, "");
        cases.push(case(
            name,
            pdf(
                &media,
                &content,
                &format!("/ColorSpace << /X {space} >>"),
                vec![K_FN.to_vec(), devn_fn(2), devn_fn(4)],
            ),
        ));
    }
    // Capacity and `All` before and after registration; `psdcmyk16` channels against S.
    let resources = format!(
        "/ColorSpace << /A {} /B {} /C {} /D {} /All {} >>",
        separation("SpotA", 5),
        separation("SpotB", 5),
        separation("SpotC", 5),
        separation("SpotD", 5),
        separation("All", 5)
    );
    for (name, ops) in [
        (
            "П-all-before",
            vec!["/All cs 0.5 scn", "/A cs 1 scn", "/All cs 0.25 scn"],
        ),
        (
            "П-all-after",
            vec!["/A cs 1 scn", "/B cs 0.5 scn", "/All cs 0.75 scn"],
        ),
        ("П-psd-channels", vec!["/A cs 0.5 scn", "/All cs 0.3 scn"]),
        ("П-capacity", vec!["/A cs 0.5 scn", "/C cs 0.7 scn"]),
    ] {
        let ops: Vec<String> = ops.iter().map(|s| s.to_string()).collect();
        let (content, media) = grid(&ops, "");
        cases.push(case(
            name,
            pdf(&media, &content, &resources, vec![K_FN.to_vec()]),
        ));
    }
    // 60 spot colourants (the reference limit), 61 and 64 — outside the reference.
    for (count, expect) in [
        (60usize, Expect::Match),
        (61, Expect::Own),
        (64, Expect::Own),
    ] {
        let resources: String = (0..count)
            .map(|i| format!("/S{i} {} ", separation(&format!("Spot{i:02}"), 5)))
            .collect();
        let ops: Vec<String> = (0..count)
            .map(|i| format!("/S{i} cs {} scn", tone(&mut rng)))
            .collect();
        let (content, media) = grid(&ops, "");
        cases.push(
            case(
                format!("П-spots-{count}"),
                pdf(
                    &media,
                    &content,
                    &format!("/ColorSpace << {resources}>>"),
                    vec![K_FN.to_vec()],
                ),
            )
            .expect(expect),
        );
    }
    // A spot colourant beyond capacity (D5): without a flag and under a flag. gs loses SpotA (its
    // complaint); the engine draws it as a colourant of its own, with `pdf.gs_limit` (ISO 32000-2
    // §8.6.6.5; brief S1-172, D8), in both modes.
    let resources = format!(
        "/ColorSpace << /NV [/DeviceN [/SpotB /SpotA] /DeviceCMYK 6 0 R \
         << /Colorants << /SpotC {} >> >>] /SA {} /SB {} >> \
         /ExtGState << /OP1 << /OP true /OPM 1 >> >>",
        separation("SpotC", 5),
        separation("SpotA", 5),
        separation("SpotB", 5)
    );
    for (name, flag) in [("П-dropped", ""), ("П-dropped-op", "/OP1 gs ")] {
        let content = format!(
            "/NV cs /SB cs 1 scn 0 0 1 1 re f 0 1 0 0 k 2 0 1 1 re f \
             {flag}/SA cs 1 scn 0 0 1 1 re f 2 0 1 1 re f /NV cs 0.5 1 scn 4 0 1 1 re f"
        );
        cases.push(
            case(
                name,
                pdf(
                    "0 0 6 2",
                    &content,
                    &resources,
                    vec![K_FN.to_vec(), devn_fn(2)],
                ),
            )
            .expect(Expect::Own)
            .draft(Draft::Own)
            .complaint_tiffsep(),
        );
    }
    // DeviceN with 1, 2, 32, 64 names; a repeated name.
    for n in [1usize, 2, 32, 64] {
        let names: Vec<String> = (0..n).map(|i| format!("/D{n}x{i:02}")).collect();
        let ops: Vec<String> = (0..16)
            .map(|_| {
                let t: Vec<String> = (0..n).map(|_| tone(&mut rng)).collect();
                format!("/X cs {} scn", t.join(" "))
            })
            .collect();
        let (content, media) = grid(&ops, "");
        let c = case(
            format!("П-devn-{n}"),
            pdf(
                &media,
                &content,
                &format!(
                    "/ColorSpace << /X [/DeviceN [{}] /DeviceCMYK 5 0 R] >>",
                    names.join(" ")
                ),
                vec![devn_fn(n)],
            ),
        );
        cases.push(if n > 60 { c.expect(Expect::Own) } else { c });
    }
    let ops: Vec<String> = (0..16)
        .map(|_| {
            format!(
                "/X cs {} {} {} scn",
                tone(&mut rng),
                tone(&mut rng),
                tone(&mut rng)
            )
        })
        .collect();
    let (content, media) = grid(&ops, "");
    cases.push(case(
        "П-repeat",
        pdf(
            &media,
            &content,
            "/ColorSpace << /X [/DeviceN [/SpotA /SpotB /SpotA] /DeviceCMYK 5 0 R] >>",
            vec![devn_fn(3)],
        ),
    ));
    // `All` among the DeviceN names (R10 item 3): a gs complaint. Drawn since S1-138 (D3, `cs`;
    // measure `s1138_spaces` `dn_all`): gs still warns; the 'draft' rows already matched gs.
    let ops: Vec<String> = (0..8)
        .map(|_| format!("/NAZ cs {} {} scn", tone(&mut rng), tone(&mut rng)))
        .collect();
    let (content, media) = grid(&ops, "");
    cases.push(
        case("П-all-devn", pdf10(&media, &content, ""))
            .draft(Draft::Match)
            .complaint(),
    );
    cases
}

// ---------- O — overprint ----------

pub fn overprint() -> Vec<Case> {
    let mut rng = Lcg(0x5115_0BE0);
    let mut cases = Vec::new();
    let under = "/BO cs 1 0.4 0 0 1 scn 0 0 1 1 re f ";
    let cmyk = |rng: &mut Lcg| {
        let mut c: Vec<String> = (0..4).map(|_| tone(rng)).collect();
        for slot in &mut c {
            if rng.below(3) == 0 {
                *slot = "0".into();
            }
        }
        c.join(" ")
    };
    type Gen = fn(&mut Lcg) -> String;
    let kinds: [(&str, Gen); 10] = [
        ("gray", |r| format!("{} g", tone(r))),
        ("cmyk", |r| {
            let mut c: Vec<String> = (0..4).map(|_| tone(r)).collect();
            for slot in &mut c {
                if r.below(3) == 0 {
                    *slot = "0".into();
                }
            }
            format!("{} k", c.join(" "))
        }),
        ("rgb", |r| format!("{} {} {} rg", tone(r), tone(r), tone(r))),
        ("spot", |r| format!("/SB cs {} scn", tone(r))),
        ("process", |r| format!("/SC cs {} scn", tone(r))),
        ("alternate", |r| format!("/XN cs {} scn", tone(r))),
        ("devn", |r| format!("/NMB cs {} {} scn", tone(r), tone(r))),
        ("indexed", |r| format!("/IO cs {} sc", r.below(5))),
        ("lab", |r| {
            format!(
                "/L cs {:.1} {:.1} {:.1} sc",
                100.0 * r.unit(),
                -80.0 + 160.0 * r.unit(),
                -80.0 + 160.0 * r.unit()
            )
        }),
        ("icc", |r| {
            format!("/IPU cs {} {} {} {} sc", tone(r), tone(r), tone(r), tone(r))
        }),
    ];
    for (kind, generate) in kinds {
        for state in ["OP0", "OP1"] {
            let ops: Vec<String> = (0..16)
                .map(|_| format!("/{state} gs {}", generate(&mut rng)))
                .collect();
            let (content, media) = grid(&ops, under);
            let case = case(format!("О-{kind}-{state}"), pdf10(&media, &content, ""));
            // Twins: S8 — Indexed at `/OP0`; S10 — the same alternate without the flag (`/OPf`: all
            // plates are painted, the alternate's quantization path; DeviceCMYK `k` in 16 bit
            // quantizes differently) and the base's SpotA restored by `/SA cs 1 scn` under `/OP1`.
            let twin = |ops: Vec<String>| {
                let (twin, _) = grid(&ops, under);
                pdf10(&media, &twin, "")
            };
            cases.push(match (kind, state) {
                ("indexed", "OP1") => {
                    let ops = ops.iter().map(|op| op.replacen("/OP1 gs", "/OP0 gs", 1));
                    case.standard_as(INDEXED_OPM, twin(ops.collect()))
                }
                ("alternate", _) => {
                    let prefix = format!("/{state} gs /XN cs ");
                    let ops = ops.iter().map(|op| {
                        let t = op
                            .strip_prefix(&prefix)
                            .and_then(|rest| rest.strip_suffix(" scn"))
                            .expect("tint of the alternate");
                        format!("/OPf gs /XN cs {t} scn 0 0 1 1 re f /OP1 gs /SA cs 1 scn")
                    });
                    case.standard_as(ALTERNATE_OP, twin(ops.collect()))
                }
                _ => case,
            });
        }
    }
    let _ = cmyk;
    // The OPM 1 threshold by the source component. S9, ISO 32000-1 §8.6.7: the plane keeps only the
    // tint 0.0; gs — also a tint up to 0.5/255 (§6.2): such tints are a page by the standard.
    let tones = [
        "0.00196",
        "0.0019607842",
        "0.0019607843",
        "0.00197",
        "0.002",
        "0.0039",
        "0",
        "0.001",
    ];
    let faint = |v: &&str| {
        let c: f32 = v.parse().expect("tint");
        c > 0.0 && f64::from(c) <= 0.5 / 255.0
    };
    for (name, faint_page) in [("О-threshold", false), ("О-threshold-faint", true)] {
        let ops: Vec<String> = tones
            .iter()
            .filter(|v| faint(v) == faint_page)
            .map(|v| format!("/OP1 gs {v} 1 0 0 k"))
            .collect();
        let (content, media) = grid(&ops, under);
        let case = case(name, pdf10(&media, &content, ""));
        cases.push(if faint_page {
            // The twin — `/OP0` on the same backdrop: it has Y = K = 0, OPM 1 keeps zeros.
            let ops: Vec<String> = ops
                .iter()
                .map(|op| op.replacen("/OP1 gs", "/OP0 gs", 1))
                .collect();
            let (twin, _) = grid(&ops, under);
            case.standard_as(FAINT, pdf10(&media, &twin, ""))
        } else {
            case
        });
    }
    // OPM before the flag; the flag and OPM in different `gs`; `q`/`Q`.
    let states = "/M1 << /OPM 1 >> /M0 << /OPM 0 >> /Ot << /OP true >> /Of << /OP false >>";
    let ops: Vec<String> = [
        "/M1 gs /Ot gs 0 1 0 0 k",
        "/M0 gs /Ot gs 0 1 0 0 k",
        "/Ot gs /M1 gs 0 0 0 1 k",
        "/Ot gs /M1 gs /Of gs 0 1 0 0 k",
        "/M1 gs /Ot gs /SB cs 1 scn",
        "/M1 gs /Ot gs 0.5 g",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (content, media) = grid(&ops, under);
    cases.push(case("О-opm-order", pdf10(&media, &content, states)));
    let ops: Vec<String> = [
        "q /OP1 gs Q 0 1 0 0 k",
        "/OP1 gs q /OP0 gs Q 0 1 0 0 k",
        "q /OP1 gs 0 1 0 0 k Q",
        "/OP0 gs q /OP1 gs 0 0 1 0 k Q",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (content, media) = grid(&ops, under);
    cases.push(case("О-q", pdf10(&media, &content, "")));
    // Indexed at OPM 1 on both sets; a fractional index.
    let ops: Vec<String> = [
        "0", "1", "2", "3", "4", "0.3", "0.6", "1.4", "1.6", "2.49999", "2.5", "3.6",
    ]
    .iter()
    .map(|v| format!("/OP1 gs /IO cs {v} sc"))
    .collect();
    let (content, media) = grid(&ops, under);
    let twin = content.replace("/OP1 gs", "/OP0 gs");
    cases.push(
        case("О-indexed-gsref", pdf10(&media, &content, ""))
            .standard_as(INDEXED_OPM, pdf10(&media, &twin, "")),
    );
    // The base O (`/BO`, DeviceN `[/Cyan /Magenta /Yellow /Black /SpotA]`, no `/Process`) paints
    // device colorants in the foreign set (C5c), but Indexed CMYK under OPM 1 without "profile
    // equal" paints all four process planes over it (R9): pixels equal gs.
    cases.push(
        case("О-indexed-foreign", pdf10(&media, &content, ""))
            .set(Set::Foreign)
            .expect(Expect::MatchKind(
                ifpdf_render::ColorKind::Names,
                COVERED_BASE,
            )),
    );
    // Cache (D9): a fill, `ri` or `gs` with OPM, a fill with the same colour.
    let pairs = [
        "0.5625 g 0 0 1 1 re f /Perceptual ri",
        "/Perceptual ri 0.5625 g 0 0 1 1 re f /RelativeColorimetric ri",
        "0.2 0.5 0.8 rg 0 0 1 1 re f /Perceptual ri",
        "0.5625 g 0 0 1 1 re f /RP gs",
    ];
    let mut content = String::new();
    for (i, pair) in pairs.iter().enumerate() {
        let x = 4 * i;
        content.push_str(&format!("q 1 0 0 1 {x} 0 cm {pair} 2 0 1 1 re f Q\n"));
    }
    cases.push(case("О-cache-intent", pdf10("0 0 16 2", &content, "")));
    let pairs = [
        "/OP0 gs 0 0 0 0 k 0 0 1 1 re f /OP1 gs",
        "/OP1 gs 0 0 0 0 k 0 0 1 1 re f /OP0 gs",
        "/OP1 gs 0 1 0 0 k 0 0 1 1 re f /OPf gs",
        "/OP1 gs 0.5 0 0 0 k 0 0 1 1 re f /M0 gs",
    ];
    let mut content = String::new();
    for (i, pair) in pairs.iter().enumerate() {
        let x = 4 * i;
        content.push_str(&format!(
            "q 1 0 0 1 {x} 0 cm {under}2 0 1 1 re f {pair} 2 0 1 1 re f Q\n"
        ));
    }
    cases.push(case("О-cache-opm", pdf10("0 0 16 2", &content, states)));
    cases
}

// ---------- R — device parameters ----------

pub fn device_params() -> Vec<Case> {
    let mut cases = Vec::new();
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    let bg = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >>";
    let ucr = "<< /FunctionType 2 /Domain [-1 1] /C0 [-0.5] /C1 [0.5] /N 1 >>";
    let ht1 = "<< /HalftoneType 1 /Frequency 30 /Angle 45 /SpotFunction /Round >>";
    let ht5 = format!(
        "<< /HalftoneType 5 /Default {ht1} /Cyan {ht1} /Magenta {ht1} /Yellow {ht1} \
         /Black {ht1} >>"
    );
    for (name, params, expect, draft, complaint) in [
        (
            "Р-ht-default",
            "/HT /Default".to_string(),
            Expect::Match,
            Draft::No,
            false,
        ),
        (
            "Р-ht-type1",
            format!("/HT {ht1}"),
            Expect::Match,
            Draft::No,
            false,
        ),
        (
            "Р-ht-type5",
            format!("/HT {ht5}"),
            Expect::Match,
            Draft::No,
            false,
        ),
        (
            "Р-tr-identity",
            "/TR /Identity".to_string(),
            Expect::Match,
            Draft::No,
            false,
        ),
        (
            "Р-tr2-default",
            "/TR2 /Default".to_string(),
            Expect::Match,
            Draft::No,
            false,
        ),
        (
            "Р-bg-ucr",
            format!("/BG {bg} /UCR {ucr} /BG2 /Default /UCR2 /Default"),
            Expect::Match,
            Draft::No,
            false,
        ),
        (
            "Р-bg2-ucr2",
            format!("/BG2 {bg} /UCR2 {ucr}"),
            Expect::Match,
            Draft::No,
            false,
        ),
        // The transfer function changes the plates in gs (P1); by the standard it is ignored
        // (S1-166 P1, D5): the twin is the same page without `/TR`.
        (
            "Р-tr-function",
            format!("/TR {f}"),
            Expect::StandardAs("ISO 32000-2 3.15, 10.5; S1-166"),
            Draft::No,
            false,
        ),
        // `/TR /Default` — a gs complaint without a plate change: drawn as without the key, a stop
        // only under `-dPDFSTOPONERROR` (brief S1-172, D5); 'draft' — as gs.
        (
            "Р-tr-default",
            "/TR /Default".to_string(),
            Expect::Match,
            Draft::Match,
            true,
        ),
    ] {
        let ops: Vec<String> = [
            "0.5 g",
            "0.25 g",
            "0.5 0 0 0 k",
            "0.25 0.5 0.75 0.1 k",
            "0.5 0.5 0.5 rg",
            "0.2 0.5 0.8 rg",
            "/SA cs 0.5 scn",
            "/SC cs 0.5 scn",
            "/XN cs 0.5 scn",
            "/XG cs 0.25 scn",
        ]
        .iter()
        .map(|op| format!("/P gs {op}"))
        .collect();
        let (content, media) = grid(&ops, "");
        let mut c = case(name, pdf10(&media, &content, &format!("/P << {params} >>")))
            .expect(expect)
            .draft(draft);
        if let Expect::StandardAs(clause) = expect {
            c = c.standard_as(clause, pdf10(&media, &content, "/P << >>"));
        }
        if complaint {
            c = c.complaint();
        }
        cases.push(c);
    }
    cases
}
