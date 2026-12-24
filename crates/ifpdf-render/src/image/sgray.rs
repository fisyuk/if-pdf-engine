//! JPX `colr` 17 (gray) without `/ColorSpace`: gs converts the gray with its own profile, not the
//! recipe's, so the conversion is the table of the black box 'gray → 4 plates'
//! `data/jpx-sgray.tsv`, taken from gs 10.08.0 under the colour recipe (measurement M4). The table
//! is valid only with the recipe output profile (`ISOcoated_v2_bas.ICC`): the choice — by equality
//! of the bytes of the output profile [`Options::profiles`](crate::Options).
//!
//!
//! Measurement M4: the table input is the number after `/Decode` (for `[1 0]` the output is
//! reflected); 8 bit — 256 inputs; `tiffsep` = `psdcmyk16` >> 8 for all rows; the `/Intent` of the
//! dictionary and the `ri` of the state change the output — a table per intent. At 16 bit gs
//! distinguishes 32 359 outputs, and the input is not the high byte: R7+.

use std::sync::OnceLock;

use ifpdf_color::Intent;

const TABLE: &str = include_str!("../../data/jpx-sgray.tsv");

//
pub(crate) const RECIPE_OUTPUT: &[u8] = ifpdf_color::builtin_cmyk_profile();

/// The RGB of the recipe: `colr` 16 — ICCBased with it (R11), in gs equal to `DeviceRGB` with it
/// (M4).
pub(crate) const RECIPE_RGB: &[u8] = ifpdf_color::builtin_rgb_profile();

/// The C, M, Y, K values (16 bit) for the input 0…255.
pub(crate) type Table = [[u16; 4]; 256];

const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

fn name(intent: Intent) -> &'static str {
    match intent {
        Intent::Perceptual => "Perceptual",
        Intent::RelativeColorimetric => "RelativeColorimetric",
        Intent::Saturation => "Saturation",
        Intent::AbsoluteColorimetric => "AbsoluteColorimetric",
    }
}

/// The table of the intent `intent`.
pub(crate) fn table(intent: Intent) -> &'static Table {
    static TABLES: OnceLock<Box<[Table; 4]>> = OnceLock::new();
    let tables = TABLES.get_or_init(|| Box::new(parse(TABLE)));
    let [perceptual, relative, saturation, absolute] = &**tables;
    match intent {
        Intent::Perceptual => perceptual,
        Intent::RelativeColorimetric => relative,
        Intent::Saturation => saturation,
        Intent::AbsoluteColorimetric => absolute,
    }
}

/// File parsing: lines 'intent, input, C M Y K'; an incomplete file — an error of the test build
/// (`tests` below), not of the render.
fn parse(text: &str) -> [Table; 4] {
    let mut out = [[[0u16; 4]; 256]; 4];
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let mut fields = line.split('\t');
        let (Some(intent), Some(input), Some(values)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(i) = INTENTS.iter().position(|&k| name(k) == intent) else {
            continue;
        };
        let Ok(input) = input.parse::<usize>() else {
            continue;
        };
        let Some(slot) = out.get_mut(i).and_then(|t| t.get_mut(input)) else {
            continue;
        };
        for (v, text) in slot.iter_mut().zip(values.split(' ')) {
            *v = text.parse().unwrap_or(0);
        }
    }
    out
}

/// The table input for the number `f` of an 8-bit sample after `/Decode` ('identity' or
/// 'inversion', §3.2: f = byte · f32(1/255)).
pub(crate) fn input(f: f32) -> usize {
    (f64::from(f) * 255.0).round().clamp(0.0, 255.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file is complete: 4 intents × 256 inputs, each with 4 numbers; the edge rows — as in the
    /// measurement output (input 0 — C M Y K other than 0; input 255 — white, 0).
    #[test]
    fn table_is_complete() {
        let mut seen = [[false; 256]; 4];
        for line in TABLE
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 3, "{line}");
            let i = INTENTS
                .iter()
                .position(|&k| name(k) == f[0])
                .expect("intent");
            let input: usize = f[1].parse().unwrap();
            assert_eq!(f[2].split(' ').count(), 4, "{line}");
            assert!(!seen[i][input], "repeat {line}");
            seen[i][input] = true;
        }
        assert!(seen.iter().all(|s| s.iter().all(|&b| b)));
        let relative = table(Intent::RelativeColorimetric);
        assert!(relative[0].iter().all(|&v| v > 0));
        assert_eq!(relative[255], [0; 4]);
    }

    /// The input is the sample byte also after 'inversion': f = b·f32(1/255) gives b for all 256.
    #[test]
    fn input_round_trips_bytes() {
        for b in 0..=255u8 {
            let f = f32::from(b) * (1.0f32 / 255.0);
            assert_eq!(input(f), usize::from(b));
            assert_eq!(input(1.0 - f), 255 - usize::from(b));
        }
    }
}
