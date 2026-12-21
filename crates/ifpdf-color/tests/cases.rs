//! Synthetics of `research/23` §10 without a raster (brief A2, 'Colour conversion'): each case is a
//! cell-pixel, the interpreter gives the drawings, the colour conversion — the values and the mask.
//! The expectations are the gs output from §10 (8 bits / 16 bits), the departures — the table A2.
mod common;

use common::cells::{
    BASE, Cell, cell, cell_of, cell_own, equivalents, foreign, gray_curve, options,
};
use common::table::{CASES, PLATES, content};
use ifpdf_color::{ColorKind, Equivalent, Painted, Profiles, Reading};

/// The codes of the colour conversion records that the case expects (R16); other cases — without
/// records.
fn codes(id: &str, draft: bool, reading: Reading) -> Vec<&'static str> {
    let standard = reading == Reading::Standard;
    match id {
        // By the standard at any reading (part 4): gs differently.
        "F07" | "F12" => vec!["pdf.by_standard"],
        "F11" | "F16" if !standard => vec!["pdf.content"],
        "F09" | "F11" | "F16" if draft => vec!["render.draft"],
        // A profile the engine does not process: its Device `/Alternate`, as gs paints it,
        // with a note in every mode (S1-50 C7; ISO 32000-2 Table 65).
        "R13" => vec!["pdf.content"],
        // F17's drawn kind (S1-263 P4-6), and the note of F09 (F11, F16 at the standard reading)
        // whose fill is left out (S1-263 P5-5), stand in `Notes::drawn`, checked in `run_all`.
        "O04" | "O15" | "O17" | "O18" | "O19" => vec!["pdf.by_standard"],
        "R14" => vec!["pdf.gs_limit"],
        _ => Vec::new(),
    }
}

/// The 8/16-bit plates by a row of §10.
fn expected(text: &str) -> Vec<(&str, u8, u16)> {
    if text == "все 0" {
        return Vec::new();
    }
    text.split("; ")
        .map(|part| {
            let (name, values) = part.split_once(' ').expect("name and values");
            let (eight, sixteen) = values.split_once('/').expect("8/16");
            (
                name,
                eight.parse().expect("8 bit"),
                sixteen.parse().expect("16 bit"),
            )
        })
        .collect()
}

/// Checking a cell against the expectation: all the plates of §10 and the other planes.
fn check(id: &str, cell: &Cell, text: &str) -> Vec<String> {
    let want = expected(text);
    let mut errors = Vec::new();
    for plate in PLATES {
        let (eight, sixteen) = want
            .iter()
            .find(|(name, _, _)| *name == plate)
            .map_or((0, 0), |&(_, eight, sixteen)| (eight, sixteen));
        let cv = cell.plate(plate);
        if cv != sixteen || (cv >> 8) as u8 != eight {
            errors.push(format!(
                "{id}: {plate} {}/{cv}, ждали {eight}/{sixteen}",
                cv >> 8
            ));
        }
    }
    // Registered spot colourants outside §10 (prefix names `None` before step 3) — 0.
    for (index, name) in cell.planes.spots().iter().enumerate() {
        let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
        if !PLATES.contains(&name.as_str()) && cell.pixel[4 + index] != 0 {
            errors.push(format!(
                "{id}: spot colourant {name:?} {}",
                cell.pixel[4 + index]
            ));
        }
    }
    errors
}

/// The expectation of a row of [`GRAY_ROWS`] by the standard, independent of gs.
#[derive(Clone, Copy)]
enum Std {
    /// K = 1 − g of a DeviceGray leaf, the tone exact in f32: the cell equals the cell `0 0 0 (1 −
    /// g) k`.
    Tone(&'static str),
    /// The plates by a constant (the table format, '8 bits/16 bits'): K = 1 − g by the quantisation
    /// of `quant.rs` from u = ⌊f32(1 − g)·65535⌋ — by path K for a leaf, by path C for the
    /// alternate and the Indexed base (`measurements.md` S1-50, 'Step 3, end', `dgc-page-g-dev`).
    Plates(&'static str),
    /// By its own profile (an lcms link): there is no constant of the set — only '≠ gs' and the
    /// count.
    Profile,
}

/// The §10 cases that went away from gs by the kind Ts1 (brief S1-50, part 1, 'Sets with gs
/// references'; the expectation variant per row): the gs measurement stays in the table. By the
/// standard — the cell ≠ the table, the exact Ts1 sub-count > 0 at the depth (8 or 16 bits) where
/// it diverges, and 0 at the equal one; with the kind Ts1 in the set (`gray_curve`) — = the table.
/// The second field is the expectation by the standard ([`Std`]; ISO 32000-2 §10.3.2 → §10.4.2.3;
/// brief, part 1, 'Rule').
const GRAY_ROWS: &[(&str, Std, &str)] = &[
    (
        "G06",
        Std::Profile,
        "ICCBased with sGrey bytes — by its own profile (§8.6.5.5, §10.3.1); gs — as DeviceGray",
    ),
    (
        "G08",
        Std::Tone("1"),
        "P: K = 1 − g without an intent; gs — the K curve by the intent",
    ),
    (
        "G09",
        // f32(1 − 0.003921569) → u 65278, path K → 65279.
        Std::Plates("K 254/65279"),
        "P: K = 1 − g without an intent; gs — the K curve by the intent",
    ),
    (
        "G10",
        Std::Tone("0.9375"),
        "R: K = 1 − g; gs — the K curve (tint k/16)",
    ),
    (
        "G11",
        Std::Tone("0.9375"),
        "P: K = 1 − g; gs — the K curve by the intent",
    ),
    (
        "G12",
        Std::Tone("0.4375"),
        "R: K = 1 − g; gs — the K curve (tint k/16)",
    ),
    (
        "G13",
        Std::Tone("0.4375"),
        "P: K = 1 − g; gs — the K curve by the intent",
    ),
    (
        "G14",
        Std::Tone("0.5"),
        "S: K = 1 − g; gs — the K curve by the intent",
    ),
    (
        "G15",
        Std::Tone("0.4375"),
        "A: K = 1 − g; gs — the K curve (tint k/16)",
    ),
    (
        "G16",
        Std::Tone("0.4375"),
        "P from ExtGState: K = 1 − g; gs — the K curve by the intent",
    ),
    (
        "G17",
        Std::Tone("0.9375"),
        "A from ExtGState: K = 1 − g; gs — the K curve (tint k/16)",
    ),
    (
        "G18",
        Std::Tone("0.9375"),
        "unknown intent → R: K = 1 − g; gs — the K curve",
    ),
    (
        "G19",
        Std::Tone("0.9375"),
        "R after P: K = 1 − g; gs — the K curve (tint k/16)",
    ),
    (
        "G20",
        // The alternate (an identity function) g = 0.25: u = ⌊0.75·65535⌋ = 49151, path C → 49151.
        Std::Plates("K 191/49151"),
        "P, DeviceGray alternate: K = 1 − g; gs — the K curve by the intent",
    ),
    (
        "G22",
        // The record 128: f32(1 − 128/255) → u 32638, path C → 32637 (exact 127/255 — 32639); the
        // loss of one at ⌊f32(1 − g)·65535⌋ before path C is the `docs/QUEUE.md` row 'S1-50 (part
        // 1, twin Ts1): loss of one on path C' (2026-12-04).
        Std::Plates("K 127/32637"),
        "P, the Indexed DeviceGray base: K = 1 − g; gs — the K curve by the intent",
    ),
    (
        "I11",
        // Like G22: u 32638, path C → 32637; independent of the intent. The rule is the same as in
        // gs at R: the gs curve gives exactly 127/255 — 32639; ≠ gs — only the loss on ⌊f32(1 −
        // g)·65535⌋ before path C (the `QUEUE.md` line at G22).
        Std::Plates("K 127/32637"),
        "R, the Indexed DeviceGray base, entry 128/255: K = 1 − g = 127/255 (the gs curve at R — the same, 32639); ≠ gs at 16 bits — the loss of one unit on ⌊f32(1 − g)⌋ before path C",
    ),
];

/// Cases of §10 that departed from gs by kinds Ts2, Ts3 (brief S1-50, part 2; the expectation
/// variant per row, like [`GRAY_ROWS`]): the table keeps the gs measurement. By the standard — the
/// cell ≠ the table, the kind count > 0 at the depth (8 or 16 bit) where it diverges, and 0 at the
/// equal one; with the kind in the set — = the table, count 0. The values by the standard are the
/// constants of scenes 7–8 in `ifpdf-render/tests/color_standard.rs`. The Lab D65 neutrals
/// (R05–R07, O22) stay neutrals after Bradford — 'match', count 0.
const KIND_ROWS: &[(&str, ColorKind, &str)] = &[
    (
        "G07",
        ColorKind::Cal,
        "CalGray D65, γ 2.2: profile v4.4 (Bradford, `para`; §8.6.5.2, ICC.1:2022); gs — `curv` u8Fixed8 by truncation and CAT02",
    ),
    (
        "R08",
        ColorKind::LabWhite,
        "Lab D65 (50 100 −100): Bradford to the D50 PCS (§8.6.5.4, ICC.1:2022 Annex E); gs — Lab as D50",
    ),
    (
        "R09",
        ColorKind::Cal,
        "CalRGB D65, γ 2.2: profile v4.4; gs — `curv` u8Fixed8 and CAT02 (8 bit = gs, 16 bit ≠)",
    ),
];

/// The count of kind Ts2 or Ts3 of a cell (slots for 8 and 16 bit).
fn kind_count(cell: &Cell, kind: ColorKind) -> [u64; 2] {
    match kind {
        ColorKind::LabWhite => cell.spent.lab_white,
        ColorKind::Cal => cell.spent.cal,
        other => panic!("kind {other:?} outside KIND_ROWS"),
    }
}

/// A row that departed by Ts2 or Ts3 (`KIND_ROWS`): by the standard ≠ gs with the kind count at the
/// depth of divergence, with the kind in the set — = the table and count 0.
fn kind_row(
    id: &str,
    case: &str,
    text: &str,
    kind: ColorKind,
    cell_std: &Cell,
    options: &ifpdf_color::Options,
) -> Vec<String> {
    let mut errors = Vec::new();
    let depths = differs(cell_std, text);
    if depths == [false; 2] {
        errors.push(format!(
            "{id}: by the standard = gs, yet the row is in KIND_ROWS"
        ));
    }
    let count = kind_count(cell_std, kind);
    if depths.map(u64::from) != count.map(|n| n.min(1)) {
        errors.push(format!(
            "{id}: divergence at 8/16 bit {depths:?}, count {kind:?} {count:?}"
        ));
    }
    let with_kind = ifpdf_color::Options {
        color_gs: options.color_gs.with(kind),
        ..options.clone()
    };
    let gs = cell(&content(id, case), &with_kind).expect("cell");
    errors.extend(
        check(id, &gs, text)
            .into_iter()
            .map(|e| format!("{e} (kind {kind:?} in the set)")),
    );
    if kind_count(&gs, kind) != [0; 2] {
        errors.push(format!(
            "{id}: count {kind:?} with the kind in the set {:?}",
            gs.spent
        ));
    }
    errors
}

/// Whether the cell diverges from the §10 expectation at 8 and 16 bit depth.
fn differs(cell: &Cell, text: &str) -> [bool; 2] {
    let want = expected(text);
    let mut out = [false; 2];
    for plate in PLATES {
        let (eight, sixteen) = want
            .iter()
            .find(|(name, _, _)| *name == plate)
            .map_or((0, 0), |&(_, eight, sixteen)| (eight, sixteen));
        let cv = cell.plate(plate);
        out[0] |= (cv >> 8) as u8 != eight;
        out[1] |= cv != sixteen;
    }
    out
}

/// A row that departed by Ts1 (`GRAY_ROWS`): by the standard ≠ gs with a count at the depth of
/// divergence, with `gray_curve` — = the table, a DeviceGray leaf — like `0 0 0 (1 − g) k`.
fn gray_row(
    id: &str,
    case: &str,
    text: &str,
    want: Std,
    cell_std: &Cell,
    options: &ifpdf_color::Options,
) -> Vec<String> {
    let mut errors = Vec::new();
    let depths = differs(cell_std, text);
    if depths == [false; 2] {
        errors.push(format!(
            "{id}: by the standard = gs, but the row is in GRAY_ROWS"
        ));
    }
    if depths.map(u64::from) != cell_std.spent.gray_exact.map(|n| n.min(1)) {
        errors.push(format!(
            "{id}: divergence at 8/16 bit {depths:?}, exact count Ts1 {:?}",
            cell_std.spent.gray_exact
        ));
    }
    if let Std::Plates(plates) = want {
        errors.extend(
            check(id, cell_std, plates)
                .into_iter()
                .map(|e| format!("{e} (by the standard)")),
        );
    }
    if let Std::Tone(k) = want {
        let device = cell(&format!("q 0 0 0 {k} k 0 0 1 1 re f Q"), options).expect("cell");
        for plate in PLATES {
            if cell_std.plate(plate) != device.plate(plate) {
                errors.push(format!(
                    "{id}: {plate} {} ≠ {} at `0 0 0 {k} k`",
                    cell_std.plate(plate),
                    device.plate(plate)
                ));
            }
        }
    }
    let gs = cell(&content(id, case), &gray_curve(options.clone())).expect("cell");
    errors.extend(
        check(id, &gs, text)
            .into_iter()
            .map(|e| format!("{e} (gray_curve)")),
    );
    if gs.spent.gray_exact != [0; 2] || gs.spent.gray_first != [0; 2] {
        errors.push(format!("{id}: count Ts1 with gray_curve {:?}", gs.spent));
    }
    errors
}

fn run_all(profiles: &std::sync::Arc<Profiles>, draft: bool, reading: Reading) -> Vec<String> {
    let options = options(profiles.clone(), draft, reading);
    let mut errors = Vec::new();
    for &(id, case, text) in CASES {
        // N05 (DeviceN `[/No /Non]`, K2) and P01 (empty name, K3): the name is the subject of the
        // row, by the standard — their own plates (S1-50 Ts5a), they left the set with gs
        // references — [`names_a_by_standard`].
        if matches!(id, "N05" | "P01") {
            continue;
        }
        let cell = cell(&content(id, case), &options).expect("cell without an error");
        let refused = cell.painted.contains(&Painted::Refused);
        // F17 (a type 4 division by 0) is drawn as gs draws it, the fill left out (S1-263 P4-6);
        // F09 (and F11, F16 at the standard reading) leave the fill out with the note drawn
        // (S1-263 P5-5): a gs refusal only under the stop variant, which `run_all` does not read.
        if refused {
            errors.push(format!("{id}: отказ {refused}, {:?}", cell.notes.repairs));
        }
        let left_out = id == "F09" || (reading == Reading::Standard && matches!(id, "F11" | "F16"));
        if left_out && !draft {
            let drawn: Vec<_> = cell.notes.drawn.iter().map(|note| note.code).collect();
            if drawn != ["pdf.gs_repair"] || !cell.painted.contains(&Painted::Cancelled) {
                errors.push(format!(
                    "{id}: left out with the note drawn, got {drawn:?}, {:?}",
                    cell.painted
                ));
            }
        }
        if cell.painted.contains(&Painted::Unready) {
            errors.push(format!("{id}: not-ready kind {:?}", cell.notes.skipped));
        }
        // Interpreter repairs: only O27 (`/OPM 2`, G).
        let repaired = !cell.outcome.repairs.is_empty();
        if repaired != (id == "O27") {
            errors.push(format!("{id}: repairs {:?}", cell.outcome.repairs));
        }
        // `convert` without the flag = `paint` (Contract: R7, R9).
        for mismatch in &cell.mismatches {
            errors.push(format!("{id}: {mismatch}"));
        }
        // Normal mode on a refusal: the pixel is not checked (the page is not drawn). F07 by the
        // standard (S1): a value without a measurement — a relation to F06 and F01 in
        // `function.rs`, `order3_encode_applies`.
        if !refused && id != "F07" {
            let text = match id {
                // 'Draft': a function creation error — drawing skipped (R11).
                "F11" | "F16" if reading == Reading::Standard => "все 0",
                _ => by_standard(id).unwrap_or(text),
            };
            let kind_row_of = KIND_ROWS.iter().find(|row| row.0 == id);
            match (GRAY_ROWS.iter().find(|row| row.0 == id), kind_row_of) {
                (Some(&(_, want, _)), _) => {
                    errors.extend(gray_row(id, case, text, want, &cell, &options));
                }
                (None, Some(&(_, kind, _))) => {
                    errors.extend(kind_row(id, case, text, kind, &cell, &options));
                }
                (None, None) => {
                    errors.extend(check(id, &cell, text));
                    // A 'match' row — without the exact Ts1 sub-count (brief S1-50, 'Sets with gs
                    // references').
                    if cell.spent.gray_exact != [0; 2] {
                        errors.push(format!(
                            "{id}: = gs, yet the exact count Ts1 {:?}",
                            cell.spent.gray_exact
                        ));
                    }
                }
            }
            // Outside `KIND_ROWS` — no Ts2, Ts3 count (part 2).
            if kind_row_of.is_none() && (cell.spent.lab_white != [0; 2] || cell.spent.cal != [0; 2])
            {
                errors.push(format!(
                    "{id}: outside KIND_ROWS, yet the count Ts2 {:?}, Ts3 {:?}",
                    cell.spent.lab_white, cell.spent.cal
                ));
            }
        }
        let want = codes(id, draft, reading);
        if cell.codes() != want {
            errors.push(format!("{id}: записи {:?}, ждали {want:?}", cell.codes()));
        }
        // A type 4 division by 0 (F17) is drawn as gs draws it, the fill left out, with the
        // drawn kind in every mode and reading (S1-263 P4-6).
        if id == "F17" {
            let drawn: Vec<_> = cell
                .notes
                .drawn
                .iter()
                .map(|note| (note.code, note.text.as_str()))
                .collect();
            let want = [(
                "pdf.gs_repair",
                "error evaluating the tint function: division by 0, drawn",
            )];
            if drawn != want {
                errors.push(format!("{id}: drawn kinds {drawn:?}, want {want:?}"));
            }
        }
    }
    errors
}

/// The value by the standard under any reading (part 4, decision of 2026-11-29 'the standard is
/// stronger than gs'): where gs contradicts the standard, §10 keeps the gs measurement, while the
/// engine draws by the ISO 32000-1 clause.
fn by_standard(id: &str) -> Option<&'static str> {
    Some(match id {
        // S2, §7.10.4: type 3 on the boundary — the right subfunction, f₂(0) = 0.8 (path C); gs —
        // the left one, f₁(1) = 0.2 (C 51/13107).
        "F12" => "C 204/52428",
        // S9, §8.6.7: with OPM 1 the plane keeps only the tint 0.0 — C 0.00196 is painted (path K:
        // u = 128 → 128, like C 0.00197 in O05); gs keeps the tint up to 0.5/255 (C 255/65535 of
        // the backdrop).
        "O04" => "C 0/128; M 255/65535; SpotA 255/65535",
        // S10, §8.6.7: through the alternate under OP, the process colourants of the alternate are
        // painted (C 1, M, Y, K — 0), the backdrop spot colourant SpotA is kept; gs knocks out all
        // planes (C 255/65535 and nothing else).
        "O15" => "C 255/65535; SpotA 255/65535",
        // S8, §8.6.7: OPM 1 does not apply to Indexed — C, M, Y, K of the `IO` entry, as with OPM
        // 0, the spot colourants are kept. gs takes the index for C: index 0 — nothing, the others
        // — C (§10). Entry 0 — (0; 1; 0; 0).
        "O17" => "M 255/65535; SpotA 255/65535",
        // Entry 1 — (1; 0; 0; 0).
        "O18" => "C 255/65535; SpotA 255/65535",
        // Entry 3 — (0; 0; 0; 128/255), path C: 128·257.
        "O19" => "K 128/32896; SpotA 255/65535",
        _ => return None,
    })
}

/// S1-50 Ts5a (ISO 32000-2 §8.6.6.4: special names — only `All` and `None`): rows of §10 where the
/// name (a) is the subject. P01 (Separation with an empty name, 0.5) — its own plate `""` (gs — the
/// alternate, K 127); N05 (DeviceN `[/No /Non]` 1 1) — plates `No` and `Non` (gs — 'all 0'). The
/// process plates are empty; for drawing — one event of kind Ts5 at both depths; with the names in
/// `unavailable` — the gs path and no count for Separation.
#[test]
fn names_a_by_standard() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    for (id, plates) in [
        ("P01", &[("", 127u16, 32767u16)][..]),
        ("N05", &[("No", 255, 65535), ("Non", 255, 65535)]),
    ] {
        let (_, case, gs) = CASES.iter().find(|row| row.0 == id).expect("row");
        let own = cell_own(&content(id, case), &options).expect("cell");
        for &(name, eight, sixteen) in plates {
            let v = own.plate(name);
            assert_eq!((v >> 8, v), (eight, sixteen), "{id}: plate {name:?}");
        }
        for plate in PLATES {
            assert_eq!(own.plate(plate), 0, "{id}: {plate}");
        }
        assert_eq!(own.spent.names, [1, 1], "{id}: count Ts5");
        // With the names in `unavailable` — as the gs reference of the row; the count — only for
        // DeviceN.
        let means = cell(&content(id, case), &options).expect("cell");
        let errors = check(id, &means, gs);
        let devicen = id == "N05";
        if devicen {
            // DeviceN with a component in `unavailable` — the whole colour via the alternate
            // (§8.6.6.5), in gs the component is not painted.
            assert!(!errors.is_empty(), "{id}: via the alternate, not as gs");
        } else {
            assert!(errors.is_empty(), "{id}: {errors:?}");
        }
        assert_eq!(
            means.spent.names,
            [u64::from(devicen); 2],
            "{id}: count with unavailable"
        );
    }
}

/// 146 cases of §10 (without P02, N05, P01) with the reference profiles: values and entries.
#[test]
fn cases_as_gs() {
    let errors = run_all(&Profiles::builtin(), false, Reading::Gs);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// 'Draft' (R11): F09 — drawing skipped, F17 — painting cancelled; the others — as in normal mode
/// (R13 takes `/Alternate` in every mode, S1-50 C7).
#[test]
fn cases_in_draft() {
    let errors = run_all(&Profiles::builtin(), true, Reading::Gs);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// `Reading::Standard` — the rollbacks of 'std.' A2 and nothing beyond them: F11 and F16 — creation
/// errors.
#[test]
fn cases_by_standard() {
    let errors = run_all(&Profiles::builtin(), false, Reading::Standard);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Set `gsref-foreign` (measurement O5; S1-50 C5c, ruling (A), coordinator 2026-12-06): Separation
/// `/Cyan` and DeviceN `[/Cyan /Magenta]` without `/Process` are device colorants (ISO 32000-2
/// §8.6.6.4) under `Reading::Gs` too (valid input: both readings follow the standard), no link
/// `cmyk` → `output`: the planes equal those of the same cell with `cmyk` = `output`, and the C5
/// count is > 0 (gs links them, O5). Under the flag only the named planes are painted; DeviceCMYK
/// and Indexed CMYK under OPM 1 without "profile equal" paint all four process planes (R9).
#[test]
fn foreign_cmyk() {
    let same = options(Profiles::builtin(), false, Reading::Gs);
    let options = options(foreign(), false, Reading::Gs);
    let run = |case: &str| cell(&format!("q {case} 0 0 1 1 re f Q"), &options).expect("cell");
    let run_same = |case: &str| cell(&format!("q {case} 0 0 1 1 re f Q"), &same).expect("cell");
    let process = |cell: &Cell| ["C", "M", "Y", "K"].map(|p| cell.plate(p));
    for (case, cmyk) in [
        ("/SC cs 0.5 scn", "0.5 0 0 0 k"),
        ("/NCM cs 0.5 0 scn", "0.5 0 0 0 k"),
    ] {
        let cell = run(case);
        // Two paths to one answer: the device colorant, and DeviceCMYK with `cmyk` = `output`.
        assert_eq!(process(&cell), process(&run_same(case)), "{case}");
        assert_eq!(process(&cell), process(&run_same(cmyk)), "{case}");
        assert!(cell.spent.names[0] > 0, "{case}: C5 count");
        assert_eq!(run_same(case).spent.names, [0; 2], "{case}: C5 count");
    }
    // Spot colourant: the process ones — a link from (0, 0, 0, 0), that is 0.
    let spot = run("/SB cs 0.5 scn");
    assert_eq!(spot.plate("SpotB"), 32767);
    assert_eq!(["C", "M", "Y", "K"].map(|p| spot.plate(p)), [0; 4]);
    // Under OP — only the named ones: C (and M for DeviceN) as without the flag, the rest — base O.
    let base = run(BASE.trim_end().trim_end_matches(" 0 0 1 1 re f"));
    let plates = ["C", "M", "Y", "K", "SpotA"];
    let flagged = run(&format!("{BASE}/OP1 gs /SC cs 0.5 scn"));
    let plain = run("/SC cs 0.5 scn");
    let want = plates.map(|p| {
        if p == "C" {
            plain.plate(p)
        } else {
            base.plate(p)
        }
    });
    assert_eq!(plates.map(|p| flagged.plate(p)), want);
    let flagged = run(&format!("{BASE}/OP1 gs /NCM cs 0.5 0 scn"));
    let plain = run("/NCM cs 0.5 0 scn");
    let want = plates.map(|p| match p {
        "C" | "M" => plain.plate(p),
        _ => base.plate(p),
    });
    assert_eq!(plates.map(|p| flagged.plate(p)), want);
    // Without 'profile equal': under OPM 1 — all four process ones with the value without the flag,
    // the spot colourants are kept.
    for (case, plain) in [
        ("/IO cs 0 sc", "/IO cs 0 sc"),
        ("/IO cs 1 sc", "/IO cs 1 sc"),
        ("/IO cs 3 sc", "/IO cs 3 sc"),
        ("0 1 0 0 k", "0 1 0 0 k"),
    ] {
        let flagged = run(&format!("{BASE}/OP1 gs {case}"));
        let plain = run(plain);
        for plate in ["C", "M", "Y", "K"] {
            assert_eq!(flagged.plate(plate), plain.plate(plate), "{case}: {plate}");
        }
        assert_eq!(flagged.plate("SpotA"), 65535, "{case}");
        assert!(flagged.codes().is_empty(), "{case}: {:?}", flagged.codes());
    }
}

/// P02: byte 0 in a colourant name (`/Spot#00X`; ISO 32000-2 §7.3.5 forbids it) — the ink is the
/// name up to the byte, as gs draws it (`research/23` §1.3 and §10 P02; measure s195_p02 of S1-95),
/// case 2: the same ink and plates as `/Spot`, with `pdf.name_nul` (brief S1-95, R4); a Separation
/// and a DeviceN name. A cut to `All` or `None` is not the special name (brief S1-148, D5; measures
/// s195_p02, `s1148` `b0_*`): a Separation or DeviceN `/All#00X` paints its own plate `All` as a
/// spot of another name paints its plate, a Separation `/None#00X` paints its alternate at the
/// tint transform's output, a DeviceN `[/None#00X]` paints nothing as `[/None]`. Catches the mark
/// ignored in the interpreter or the converter (the special `All` paints the process plates, the
/// special `None` nothing).
#[test]
fn null_byte_in_name_is_the_name_up_to_it() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    // 10: 1 -> CMYK black; 11: (a, b) -> CMYK (0, 0, 0, a).
    let objects: std::collections::BTreeMap<u32, Vec<u8>> = [
        (
            10,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>".to_vec(),
        ),
        (
            11,
            b"<</FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 21>>\nstream\n{pop 0 0 0 4 -1 roll}\nendstream".to_vec(),
        ),
    ]
    .into_iter()
    .collect();
    let paint = |space: &str, operands: &str| {
        let content = format!("q /SNul cs {operands} scn 0 0 1 1 re f Q");
        let bytes = common::file(
            content.as_bytes(),
            &format!("<< /ColorSpace << /SNul {space} >> >>"),
            &objects,
        );
        cell_of(bytes, &options)
    };
    let run = |space: &str| paint(space, "0.5");
    let warned = |cell: &Cell| {
        cell.outcome
            .warnings
            .iter()
            .any(|warning| warning.code == "pdf.name_nul")
    };
    for (nul, plain) in [
        (
            "[/Separation /Spot#00X /DeviceCMYK 10 0 R]",
            "[/Separation /Spot /DeviceCMYK 10 0 R]",
        ),
        (
            "[/DeviceN [/Spot#00X] /DeviceCMYK 10 0 R]",
            "[/DeviceN [/Spot] /DeviceCMYK 10 0 R]",
        ),
    ] {
        let nul_cell = run(nul).expect(nul);
        let plain_cell = run(plain).expect(plain);
        assert_eq!(nul_cell.planes.spots(), plain_cell.planes.spots(), "{nul}");
        assert_eq!(
            plain_cell.planes.spots(),
            [ifpdf_model::Name::new(&b"Spot"[..])],
            "{plain}"
        );
        for plate in ["C", "M", "Y", "K", "Spot"] {
            assert_eq!(
                nul_cell.plate(plate),
                plain_cell.plate(plate),
                "{nul}: {plate}"
            );
        }
        assert!(warned(&nul_cell), "{nul}: {:?}", nul_cell.outcome.warnings);
        assert!(
            !warned(&plain_cell),
            "{plain}: {:?}",
            plain_cell.outcome.warnings
        );
    }
    // A cut `All`: its plate `All` as the twin's plate of another spot name, the rest equal.
    for (nul, plain, operands, other) in [
        (
            "[/Separation /All#00X /DeviceCMYK 10 0 R]",
            "[/Separation /SpotA /DeviceCMYK 10 0 R]",
            "0.5",
            None,
        ),
        (
            "[/DeviceN [/SpotB /All#00X] /DeviceCMYK 11 0 R]",
            "[/DeviceN [/SpotB /SpotA] /DeviceCMYK 11 0 R]",
            "0.25 0.5",
            Some("SpotB"),
        ),
    ] {
        let nul_cell = paint(nul, operands).expect(nul);
        let plain_cell = paint(plain, operands).expect(plain);
        let mut pairs = vec![("All", "SpotA")];
        pairs.extend(["C", "M", "Y", "K"].map(|plate| (plate, plate)));
        pairs.extend(other.map(|plate| (plate, plate)));
        for (left, right) in pairs {
            assert_eq!(
                nul_cell.plate(left),
                plain_cell.plate(right),
                "{nul}: {left}"
            );
        }
        assert!(warned(&nul_cell), "{nul}: {:?}", nul_cell.outcome.warnings);
    }
    // A cut `None`: a Separation paints its alternate, a DeviceN nothing.
    for (nul, plain, plain_content) in [
        (
            "[/Separation /None#00X /DeviceCMYK 10 0 R]",
            "/DeviceCMYK",
            "q 0 0 0 0.5 k 0 0 1 1 re f Q",
        ),
        (
            "[/DeviceN [/None#00X] /DeviceCMYK 10 0 R]",
            "[/DeviceN [/None] /DeviceCMYK 10 0 R]",
            "q /SNul cs 0.5 scn 0 0 1 1 re f Q",
        ),
    ] {
        let nul_cell = run(nul).expect(nul);
        let bytes = common::file(
            plain_content.as_bytes(),
            &format!("<< /ColorSpace << /SNul {plain} >> >>"),
            &objects,
        );
        let plain_cell = cell_of(bytes, &options).expect(plain);
        for plate in ["C", "M", "Y", "K"] {
            assert_eq!(
                nul_cell.plate(plate),
                plain_cell.plate(plate),
                "{nul}: {plate}"
            );
        }
        assert!(warned(&nul_cell), "{nul}: {:?}", nul_cell.outcome.warnings);
    }
}

/// `Converter::direct` (R5): directly — the found names and `All`; the alternate — the `None`
/// prefixes of Separation and the names not found; 'nothing' — not direct.
#[test]
fn direct_or_alternate() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    for (case, direct) in [
        ("/SA cs 0.5 scn", true),
        ("/SC cs 0.5 scn", true),
        ("/Scy cs 0.5 scn", true),
        ("/SAll cs 0.5 scn", true),
        ("/NAB cs 0.5 0.5 scn", true),
        ("/NNo cs 0.5 0.5 scn", true),
        ("/NCM cs 0.5 0.5 scn", true),
        ("/IC cs 1 sc", false),
        ("/SNone cs 0.5 scn", false),
        ("/SE cs 0.5 scn", false),
        ("/XN cs 0.5 scn", false),
        ("/XG cs 0.5 scn", false),
        ("/NNN cs 1 1 scn", false),
        ("/FT0L cs 0.5 scn", false),
        ("0.5 g", false),
    ] {
        let cell = cell(&format!("q {case} 0 0 1 1 re f Q"), &options).expect("cell");
        assert_eq!(cell.direct, [direct], "{case}");
    }
}

/// S7, ISO 32000-2 §8.6.6.3: a real-valued Indexed index — to the nearest integer, '0.5 values
/// shall be rounded up' (32000-1 says nothing about 0.5). gs (`research/23` §4.7): +1 already at a
/// fractional part > 0.49999 in double — 1.499995 (in float 1.4999949…) gives gs index 2, by the
/// standard 1, with `pdf.by_standard`; 1.49999 (in float 1.4999899…) — 1 for both.
#[test]
fn indexed_index_rounds_to_nearest() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let run = |v: &str| {
        let cell = cell(&format!("q /IC cs {v} sc 0 0 1 1 re f Q"), &options).expect("cell");
        (["C", "M", "Y", "K"].map(|p| cell.plate(p)), cell.codes())
    };
    let (one, _) = run("1");
    let (two, _) = run("2");
    assert_ne!(one, two);
    let (band, codes) = run("1.499995");
    assert_eq!(band, one);
    assert_eq!(codes, ["pdf.by_standard"]);
    for (v, want) in [("1.49999", one), ("1.4", one), ("1.5", two), ("1.6", two)] {
        let (got, codes) = run(v);
        assert_eq!(got, want, "{v}");
        assert!(codes.is_empty(), "{v}: {codes:?}");
    }
}

/// An Indexed table longer than (hival + 1)·m (§8.6.6.3 requires exactly that; gs takes the start
/// and is silent — case (2); diff review of steps 5–6, item 3): by row and by stream the plates are
/// the same as with an exact-length table, plus the warning `pdf.content`; with an exact one —
/// without it.
#[test]
fn longer_indexed_table_warns() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let exact = "00000000 FF336600";
    let longer = "00000000 FF336600 AA";
    let run = |lookup: &str, as_stream: bool| {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(5, common::stream("", &hex(lookup)));
        let table = if as_stream {
            "5 0 R".to_string()
        } else {
            format!("<{lookup}>")
        };
        let resources = format!("<</ColorSpace <</S [/Indexed /DeviceCMYK 1 {table}]>>>>");
        let content = b"q /S cs 1 sc 0 0 1 1 re f Q";
        common::cells::cell_of(common::file(content, &resources, &objects), &options).expect("cell")
    };
    let warned = |cell: &Cell| {
        cell.notes
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("table is longer than"))
    };
    for as_stream in [false, true] {
        let (a, b) = (run(exact, as_stream), run(longer, as_stream));
        assert_eq!(a.inks, b.inks, "stream: {as_stream}");
        assert!(!warned(&a), "stream: {as_stream}");
        assert!(warned(&b), "stream: {as_stream}: {:?}", b.notes.warnings);
    }
}

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    digits
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

/// `All` among several DeviceN names (R10 item 3, `research/23` §1.4, measurement `[/All /SpotZ]
/// 0.5 0.25` → `All` 127, `SpotZ` 63): the spot colourant `All`; the gs complaint — an interpreter
/// repair (normal mode — a refusal by the census), 'draft' draws.
#[test]
fn all_among_device_n_names() {
    let options = options(Profiles::builtin(), true, Reading::Gs);
    let cell = cell("q /NAZ cs 0.5 0.25 scn 0 0 1 1 re f Q", &options).expect("cell");
    assert_eq!([cell.plate("All"), cell.plate("SpotZ")], [32767, 16383]);
    assert_eq!(["C", "M", "Y", "K"].map(|p| cell.plate(p)), [0; 4]);
    assert!(
        cell.outcome
            .repairs
            .iter()
            .any(|r| r.code == "pdf.gs_repair"),
        "{:?}",
        cell.outcome.repairs
    );
    assert_eq!(cell.direct, [true]);
}

/// A dropped spot colourant (R3, D5, measurement O7): since S1-172 D8 only a colourant of a
/// DeviceN that names `All` (S1-148): `All` does not enter the capacity, so `[/All /SpotB]` with
/// no other name in the resources registers `All` in the one place and drops SpotB. Without the
/// flag a painting of SpotB knocks out all planes and is not itself drawn; under the flag —
/// nothing. The DeviceN with it — only the found names write.
#[test]
fn dropped_spot_knocks_out_without_flag() {
    let f_k = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>".to_vec();
    let objects: std::collections::BTreeMap<u32, Vec<u8>> = [
        (
            10,
            common::stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ pop pop 0 0 0 1 }",
            ),
        ),
        (11, f_k),
    ]
    .into_iter()
    .collect();
    let resources = "<< /ColorSpace << /NV [/DeviceN [/All /SpotB] /DeviceCMYK 10 0 R] \
                     /SB [/Separation /SpotB /DeviceCMYK 11 0 R] >> \
                     /ExtGState << /OP1 << /OP true /OPM 1 >> >> >>";
    let options = options(Profiles::builtin(), true, Reading::Gs);
    let run = |content: &str| {
        let bytes = common::file(content.as_bytes(), resources, &objects);
        common::cells::cell_of(bytes, &options).expect("cell")
    };
    let under = "0 0 0 1 k 0 0 1 1 re f /NV cs ";
    let plates = ["C", "M", "Y", "K", "All"];
    let cell = run(&format!("{under}/SB cs 1 scn 0 0 1 1 re f"));
    assert_eq!(
        cell.planes
            .spots()
            .iter()
            .map(|n| n.as_bytes().to_vec())
            .collect::<Vec<_>>(),
        [b"All".to_vec()]
    );
    assert_eq!(plates.map(|p| cell.plate(p)), [0; 5]);
    let cell = run(&format!("{under}/OP1 gs /SB cs 1 scn 0 0 1 1 re f"));
    assert_eq!(plates.map(|p| cell.plate(p)), [0, 0, 0, 65535, 0]);
    let cell = run(&format!("{under}0.5 1 scn 0 0 1 1 re f"));
    assert_eq!(plates.map(|p| cell.plate(p)), [0, 0, 0, 0, 32767]);
    let cell = run(&format!("{under}/OP1 gs 0.5 1 scn 0 0 1 1 re f"));
    assert_eq!(plates.map(|p| cell.plate(p)), [0, 0, 0, 65535, 32767]);
}

/// The CMYK equivalent of a plane (R5, R10 item 11): the numbers — the gs output
/// `%%SeparationColor`, measurements Z1, Z2 of brief S1-16 (`f7ead9e`) and `m_equiv.py` with set
/// `ref` (DeviceRGB red — `0 30156 31925 0`; the number Z2 `0 32704 32760 0` was taken with the gs
/// default profiles). Separation — tint 1.0 through the alternate; a DeviceN component — the
/// function of the unit vector; a `/Colorants` entry — its Separation; a spot colourant — by the
/// first registration, with the intent at the moment of `cs`; a process one — 32760 on its own
/// channel; a free place — `Free`; an error of the alternate function — a refusal with the kind in
/// `repairs`.
#[test]
fn equivalents_follow_gs() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let f = "0 0 1 1 re f";
    let run = |content: String, names: &[&str]| {
        equivalents(&format!("q {content} Q"), &options, names).expect("cell")
    };
    let frac = Equivalent::Frac;
    let (_, found) = run(
        format!("/EqC cs 1 scn {f}"),
        &["EqC", "C", "M", "Y", "K", "free"],
    );
    assert_eq!(
        found,
        [
            frac([4029, 14938, 25848, 10909]),
            frac([32760, 0, 0, 0]),
            frac([0, 32760, 0, 0]),
            frac([0, 0, 32760, 0]),
            frac([0, 0, 0, 32760]),
            Equivalent::Free,
        ]
    );
    let (_, found) = run(format!("/EqR cs 1 scn {f}"), &["EqR"]);
    assert_eq!(found, [frac([0, 30156, 31925, 0])]);
    let (_, found) = run(format!("/EqN cs 1 1 scn {f}"), &["DX", "DY"]);
    assert_eq!(found, [frac([9828, 0, 0, 0]), frac([0, 19656, 0, 0])]);
    let (_, found) = run(format!("/EqK cs 1 1 scn {f}"), &["DX", "DY"]);
    assert_eq!(found, [frac([0, 0, 29484, 0]), frac([0, 19656, 0, 0])]);
    // One name `DX` with two alternates: the first registration applies.
    let (_, found) = run(format!("/EqX cs 1 scn {f} /EqN cs 1 1 scn {f}"), &["DX"]);
    assert_eq!(found, [frac([0, 0, 29484, 0])]);
    let (_, found) = run(format!("/EqN cs 1 1 scn {f} /EqX cs 1 scn {f}"), &["DX"]);
    assert_eq!(found, [frac([9828, 0, 0, 0])]);
    // The intent — at the moment of `cs`, not of painting.
    let (_, found) = run(
        format!("/Perceptual ri /EqR cs /RelativeColorimetric ri 1 scn {f}"),
        &["EqR"],
    );
    assert_eq!(found, [frac([0, 29481, 32121, 0])]);
    let (_, found) = run(format!("/EqR cs /Perceptual ri 1 scn {f}"), &["EqR"]);
    assert_eq!(found, [frac([0, 30156, 31925, 0])]);
    // The DeviceGray alternate (interim diff review, item 3; `m_equiv.py`, 12 of 12): gs with a
    // registration intent other than Relative — the link `gray` → `output`, with Relative — the K
    // curve; this is the gs rule of kind Ts1 (`gray_curve`). By the standard (brief S1-50, part 1;
    // ISO 32000-2 §10.3.2 → §10.4.2.3) — K = 1 − g without an intent: the equivalent at any intent
    // equals the equivalent at Relative; the rows other than Relative depart from gs with a Ts1
    // count (variant per row, 'Sets with gs references').
    let curve = gray_curve(options.clone());
    let run_gs = |content: String, names: &[&str]| {
        equivalents(&format!("q {content} Q"), &curve, names).expect("cell")
    };
    for (space, intent, expected) in [
        ("EqG", "/Perceptual", [15883, 12748, 12611, 6522]),
        ("EqG", "/RelativeColorimetric", [0, 0, 0, 16380]),
        ("EqG", "/Saturation", [15304, 12289, 12607, 6025]),
        ("EqG", "/AbsoluteColorimetric", [15309, 12337, 12769, 6036]),
        ("EqZ", "/Perceptual", [27749, 25496, 23711, 31089]),
        ("EqZ", "/RelativeColorimetric", [0, 0, 0, 32760]),
    ] {
        let content =
            |intent: &str| format!("{intent} ri /{space} cs /RelativeColorimetric ri 1 scn {f}");
        let (_, found) = run_gs(content(intent), &[space]);
        assert_eq!(found, [frac(expected)], "{space} {intent} gray_curve");
        let (cell, standard) = run(content(intent), &[space]);
        let (_, relative) = run(content("/RelativeColorimetric"), &[space]);
        assert_eq!(
            standard, relative,
            "{space} {intent}: by the standard — without an intent"
        );
        let counted = cell.spent.gray_exact[1] + cell.spent.gray_first[1];
        if intent == "/RelativeColorimetric" {
            assert_eq!(standard, [frac(expected)], "{space}: = gs");
            assert_eq!(
                cell.spent.gray_exact, [0; 2],
                "{space}: = gs without a count"
            );
        } else {
            assert_ne!(standard, [frac(expected)], "{space} {intent}: ≠ gs");
            assert!(counted > 0, "{space} {intent}: count Ts1 {:?}", cell.spent);
        }
    }
    // An error of the alternate function (gs is silent and writes `0 0 0 0` — `m_equiv.py`; S1-263
    // measure `p2` `eqv_err1`): no equivalent, the ink left out of the composite only, a
    // `pdf.content` note, no gs complaint (brief S1-263 P2-3).
    let (cell, found) = run(format!("/EqT cs 1 scn {f}"), &["EqT"]);
    assert_eq!(found, [Equivalent::Unready]);
    let failing = |warning: &ifpdf_model::Warning| {
        warning
            .text
            .contains("equivalent: error evaluating the tint function")
    };
    assert!(
        cell.notes
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && failing(w)),
        "{:?}",
        cell.notes.warnings
    );
    assert!(
        !cell.notes.repairs.iter().any(failing),
        "{:?}",
        cell.notes.repairs
    );
}

/// A Pattern space reaching the converter is broken input (brief S1-280 S5; ISO 32000-2 §8.6.6.3,
/// §8.6.6.4, §8.6.6.5, §8.7.4.3, Table 87, §8.6.5.6 exclude it where it can be held): the object is
/// not drawn (`Painted::Nothing`) with the `pdf.content` note, no `render.unmodelled`. No content
/// shape reaches it past the content's own checks (`docs/tasks/S1-280/measurements.md`, S5): this
/// harness paints a `/Pattern` fill straight through `Converter::paint`, which the render branches
/// off before the converter; every site of the space goes through that one handler.
#[test]
fn pattern_space_in_the_converter_is_broken_input() {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let mut objects = std::collections::BTreeMap::new();
    objects.insert(
        5,
        common::stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources <<>>",
            b"",
        ),
    );
    let bytes = common::file(
        b"q /Pattern cs /P0 scn 0 0 1 1 re f Q",
        "<</Pattern <</P0 5 0 R>>>>",
        &objects,
    );
    let cell = cell_of(bytes, &options).expect("cell");
    assert_eq!(cell.painted, [Painted::Nothing]);
    let excluded = |w: &&ifpdf_model::Warning| {
        w.code == "pdf.content"
            && w.text
                .contains("Pattern colour space where the standard excludes it")
    };
    assert_eq!(
        cell.notes.warnings.iter().filter(excluded).count(),
        1,
        "{:?}",
        cell.notes.warnings
    );
    assert!(
        !cell
            .notes
            .warnings
            .iter()
            .any(|w| w.code == "render.unmodelled"),
        "{:?}",
        cell.notes.warnings
    );
}
