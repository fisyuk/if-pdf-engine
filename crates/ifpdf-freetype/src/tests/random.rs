//! The seeds of the charstring operator `random`: FreeType's own are made of memory addresses, the
//! shim sets others. The page tests of CFF and Type 1 are in `ifpdf-render` (`tests/window.rs`,
//! `random_two_processes`).

#[path = "../../../ifpdf-render/tests/text/bombfonts.rs"]
pub(super) mod bombfonts;

use std::sync::Arc;

use super::PS_FLAGS;
use super::golden::Side;
use crate::{Face, Format, Library, Limits};

fn library() -> Library {
    Library::new(&Limits::default()).unwrap()
}

fn face<'l>(lib: &'l Library, program: &[u8]) -> Face<'l> {
    Face::new(lib, Arc::from(program)).unwrap()
}

/// The outline of the glyph `gid` at 100 pt and 720 ppi: 1000 pixels an em.
fn outline(side: &mut dyn Side, gid: u32) -> Vec<(i32, [i64; 6])> {
    side.set_size(6400, 6400, 720, 720).unwrap();
    side.load(gid, PS_FLAGS).unwrap();
    side.outline().unwrap()
}

/// Two processes load a glyph of a CID-keyed Type 1 program, whose height follows `random`, with the
/// same outline. Two loads in one process would not do: they may meet the same addresses, and only
/// another process has others.
#[test]
fn random_cid_type1_two_processes() {
    const CHILD: &str = "S1239_RANDOM_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let lib = library();
        let mut face = face(&lib, &bombfonts::random_cid_type1());
        assert_eq!(face.format(), Format::CidType1);
        println!("\nrandom: {:?}", outline(&mut face, 1));
        return;
    }
    let loaded = || -> String {
        let name = "tests::random::random_cid_type1_two_processes";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
        let mut lines = text.lines().filter(|line| line.starts_with("random: "));
        lines.next().expect("an outline").to_owned()
    };
    assert_eq!(loaded(), loaded());
}

/// The next state of a generator (a 32-bit xorshift, as FreeType's `cff_random`).
fn next(mut state: u32) -> u32 {
    state ^= state << 13;
    state ^= state >> 17;
    state ^ (state << 5)
}

/// 500 times the number `random` makes of `state`, which is in (0, 1], in whole font units.
fn units(state: u32) -> i64 {
    500 * (i64::from(state & 0xFFFF) + 1) / 65536
}

/// A glyph with `random` depends on its font alone: not on an earlier load of its own (on Windows the
/// engine's box probe is one), nor on another glyph of the face, nor on another face of the library.
/// Its top is the one calculated from the seed: the square of CFF ends at 200 units and 500 times its
/// first number, the bar of Type 1 at 200 and 500 times its second one, as FreeType runs a Type 1
/// charstring twice, first for its hints. A negative `initialRandomSeed` counts by its magnitude on
/// every platform.
#[test]
fn random_after_other_loads() {
    const FIXED: u32 = 987_654_321;
    let first = 200 + units(FIXED);
    let second = 200 + units(next(FIXED));
    let seeded = 200 + units(40_000);
    let fonts = [
        ("CFF", Format::Cff, bombfonts::random_plain_cff(), first),
        (
            "CID-keyed CFF",
            Format::Cff,
            bombfonts::random_cff(true),
            first,
        ),
        ("seed 0", Format::Cff, bombfonts::seeded_cff(0), first),
        (
            "seed 40000",
            Format::Cff,
            bombfonts::seeded_cff(40_000),
            seeded,
        ),
        (
            "seed -40000",
            Format::Cff,
            bombfonts::seeded_cff(-40_000),
            seeded,
        ),
        ("Type 1", Format::Type1, bombfonts::random_type1().0, second),
        (
            "CID-keyed Type 1",
            Format::CidType1,
            bombfonts::random_cid_type1(),
            second,
        ),
    ];
    for (name, format, program, top) in fonts {
        let lib = library();
        let mut one = face(&lib, &program);
        assert_eq!(one.format(), format, "{name}");
        let alone = outline(&mut one, 2);
        let highest = alone.iter().map(|(_, p)| p[1]).max();
        assert_eq!(highest, Some(64 * top), "{name}: its top");
        assert_eq!(outline(&mut one, 2), alone, "{name}: loaded twice");

        let mut other = face(&lib, &program);
        outline(&mut other, 1);
        assert_eq!(outline(&mut other, 2), alone, "{name}: after another glyph");
    }
}

/// The reference library of the golden test gives the same glyphs, each the first load of its face
/// (its CFF generators run on: `ffi::homebrew`).
#[cfg(target_os = "macos")]
#[test]
fn random_equals_homebrew() {
    if !crate::vendor_check::homebrew_ready("random_equals_homebrew") {
        return;
    }
    let ft = crate::ffi::homebrew::FreeType::open();
    let theirs = ft.library();
    let ours = library();
    for (name, program) in [
        ("CFF", bombfonts::random_plain_cff()),
        ("CID-keyed CFF", bombfonts::random_cff(true)),
        ("seed 40000", bombfonts::seeded_cff(40_000)),
        ("Type 1", bombfonts::random_type1().0),
        ("CID-keyed Type 1", bombfonts::random_cid_type1()),
    ] {
        let want = outline(&mut theirs.face(&program).unwrap(), 2);
        assert_eq!(outline(&mut face(&ours, &program), 2), want, "{name}");
    }
}
