//! Facade robustness: truncated and corrupted programs, small memory budgets — an error, not a
//! crash.

use std::sync::Arc;

use super::{TT_FLAGS, XorShift, liberation};
use crate::{Face, Library, Limits};

/// Open, set the size, load, parse and rasterize several glyphs; any outcome except a crash.
fn exercise(lib: &Library, bytes: Arc<[u8]>) {
    let Ok(mut face) = Face::new(lib, bytes) else {
        return;
    };
    let _ = face.charmaps();
    let n = face.num_glyphs();
    for (size, ppi) in [(12 * 64, 72), (40 * 64, 300)] {
        if face.set_size(size, size, ppi, ppi).is_err() {
            continue;
        }
        face.set_transform([0xb505, -0xb505, 0xb505, 0xb505]);
        for code in ['A', 'o', 'W'] {
            let Ok(gid) = face.char_index(u32::from(code)) else {
                continue;
            };
            for gid in [gid, 0, n.saturating_sub(1)] {
                if face.load(gid, TT_FLAGS).is_err() {
                    continue;
                }
                let _ = face.outline();
                let _ = face.load(gid, TT_FLAGS).map(|_| face.render_mono(2048));
            }
        }
    }
}

#[test]
fn truncated_programs() {
    let font = liberation("LiberationSans-Regular");
    let lib = Library::new(&Limits::default()).unwrap();
    let mut len = 0;
    while len < font.len() {
        exercise(&lib, Arc::from(&font[..len]));
        len += if len < 4096 { 61 } else { 4093 };
    }
    assert_eq!(
        lib.memory(),
        Library::new(&Limits::default()).unwrap().memory()
    );
}

#[test]
fn corrupted_programs() {
    let font = liberation("LiberationSans-Regular");
    let lib = Library::new(&Limits::default()).unwrap();
    let mut rng = XorShift(0x5EED_F7F7_0000_0A09);
    for _ in 0..300 {
        let mut bytes = font.to_vec();
        for _ in 0..1 + rng.next() % 8 {
            let at = (rng.next() % bytes.len() as u64) as usize;
            bytes[at] = rng.next() as u8;
        }
        exercise(&lib, bytes.into());
    }
}

#[test]
fn small_budgets() {
    let font = liberation("LiberationSerif-Italic");
    let mut budget = 4 << 10;
    while budget < 4 << 20 {
        if let Ok(lib) = Library::new(&Limits {
            memory: budget,
            ..Limits::default()
        }) {
            exercise(&lib, font.clone());
            assert!(lib.peak() <= budget);
        }
        budget = budget * 5 / 4;
    }
}
