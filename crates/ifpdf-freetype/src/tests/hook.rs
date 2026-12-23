//! The bytecode hook: step-by-step execution gives the same bytes as a whole `TT_RunIns`; opcodes
//! and runs are counted per call and per library; the opcode budget per call and per library —
//! `Limit`.

use super::golden::{Case, cases, fonts, run_facade};
use super::{TT_FLAGS, liberation};
use crate::{ErrorKind, Face, Library, Limits, LoadFlags};

/// The step hook and a whole `TT_RunIns` give the same output on all TrueType A4 cases with
/// hinting.
#[test]
fn stepping_equals_whole_runs() {
    let fonts = fonts();
    let cases: Vec<Case> = cases(&fonts)
        .into_iter()
        .filter(|c| fonts[c.font].truetype && !c.flags.contains(LoadFlags::NO_HINTING))
        .collect();
    assert!(cases.len() > 100);
    let stepping = Library::new(&Limits::default()).unwrap();
    let whole = Library::with_stepping(&Limits::default(), false).unwrap();
    for case in &cases {
        let font = &fonts[case.font];
        let a = run_facade(&stepping, font, case);
        let b = run_facade(&whole, font, case);
        assert!(a == b, "{}: step hook ≠ TT_RunIns as a whole", case.name);
    }
    let s = stepping.spent();
    let w = whole.spent();
    assert_eq!(s.runs, w.runs, "runs");
    assert!(
        s.opcodes > 0 && w.opcodes == 0,
        "only the step hook counts opcodes"
    );
}

/// The count per call and per library: `fpgm` and `prep` at the first load, the glyph program at
/// each.
#[test]
fn opcodes_and_runs_are_counted() {
    let lib = Library::new(&Limits::default()).unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    let gid = face.char_index(u32::from('a')).unwrap();
    face.load(gid, TT_FLAGS).unwrap();
    let first = lib.spent();
    assert!(first.call_runs >= 2, "fpgm/prep and glyph: {first:?}");
    assert!(first.call_opcodes > 0);
    face.load(gid, TT_FLAGS).unwrap();
    let second = lib.spent();
    assert!(
        second.call_runs >= 1 && second.call_runs < first.call_runs,
        "{second:?}"
    );
    assert_eq!(second.opcodes, first.opcodes + second.call_opcodes);
    assert_eq!(second.runs, first.runs + second.call_runs);
    face.load(gid, TT_FLAGS | LoadFlags::NO_HINTING).unwrap();
    assert_eq!(lib.spent().call_runs, 0, "without hinting no bytecode runs");
}

/// The opcode budget per call and per library — `Limit`, whatever FreeType returns.
#[test]
fn opcode_budgets() {
    let lib = Library::new(&Limits {
        call_opcodes: 100,
        ..Limits::default()
    })
    .unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    let gid = face.char_index(u32::from('a')).unwrap();
    let err = face.load(gid, TT_FLAGS).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert_eq!(lib.spent().call_opcodes, 100);

    let lib = Library::new(&Limits::default()).unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    face.load(gid, TT_FLAGS).unwrap();
    let total = lib.spent().opcodes;
    let lib = Library::new(&Limits {
        opcodes: total + 10,
        ..Limits::default()
    })
    .unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    face.load(gid, TT_FLAGS).unwrap();
    let err = face.load(gid, TT_FLAGS).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert_eq!(lib.spent().opcodes, total + 10);
}
