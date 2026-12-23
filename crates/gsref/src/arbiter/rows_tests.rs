//! The arbiter by bands against the whole one.
use super::*;
use crate::arbiter::check;
use crate::classes::stream::RenderedRows;
use crate::classes::stream::tests::{Rng, random_case};

/// Rows of every plate and the composite of a source, read by bands from `rng`.
fn read_all(source: &mut impl RowSource, rng: &mut Rng) -> (Vec<Samples>, Option<Vec<u8>>) {
    let bits = source.bits();
    let mut planes: Vec<Samples> = source
        .names()
        .iter()
        .map(|_| Samples::blank(bits, 0))
        .collect();
    let mut composite = source.has_composite().then(Vec::new);
    let mut band = Band::new();
    let mut y = 0;
    while y < source.height() {
        let n = (rng.range(1, 9) as u32).min(source.height() - y);
        source.read(y, n, &mut band).expect("read");
        for (all, part) in planes.iter_mut().zip(&band.planes) {
            match (all, part) {
                (Samples::U8(all), Samples::U8(part)) => all.extend_from_slice(part),
                (Samples::U16(all), Samples::U16(part)) => all.extend_from_slice(part),
                _ => panic!("bits"),
            }
        }
        if let (Some(all), Some(part)) = (&mut composite, &band.composite) {
            all.extend_from_slice(part);
        }
        y += n;
    }
    (planes, composite)
}

fn agree(single: &Rendered, bands: &Rendered, rng: &mut Rng) {
    let whole = check(single, bands);
    let streamed = check_rows(&mut RenderedRows(single), &mut RenderedRows(bands)).expect("rows");
    assert_eq!(streamed, whole);
    let mut mixed = bands.clone();
    let replaced = mix(&mut mixed, intact(single.clone(), bands, &whole));
    let mut source = Mix::new(RenderedRows(single), RenderedRows(bands), &streamed);
    assert_eq!(source.replaced(), replaced);
    let (planes, composite) = read_all(&mut source, rng);
    let expected: Vec<Samples> = mixed.plates.iter().map(|p| p.ink.clone()).collect();
    assert_eq!(planes, expected);
    assert_eq!(composite, mixed.composite.map(|c| c.cmyk));
}

fn page(w: u32, h: u32, plates: &[(&str, Vec<u8>)]) -> Rendered {
    Rendered {
        width: w,
        height: h,
        bits: Bits::Eight,
        plates: plates
            .iter()
            .map(|(name, ink)| Plane {
                name: name.as_bytes().to_vec(),
                ink: Samples::U8(ink.clone()),
            })
            .collect(),
        rgb: None,
        composite: None,
    }
}

#[test]
fn c8_arbiter_pages() {
    // The pages of the `arbiter` tests.
    let edge = |at: usize| -> Vec<u8> {
        (0..6)
            .flat_map(|_| (0..4).map(move |x| if x < at { 0 } else { 200 }))
            .collect()
    };
    let spotted = || -> Vec<u8> { (0..24).map(|i| [10, 90, 170][i % 3]).collect() };
    let bands = page(
        4,
        6,
        &[
            ("Cyan", edge(2)),
            ("Magenta", spotted()),
            ("Yellow", edge(1)),
            ("Black", edge(2)),
        ],
    );
    let single = page(
        4,
        6,
        &[
            ("Black", edge(2)),
            ("Magenta", vec![0; 24]),
            ("Cyan", edge(3)),
        ],
    );
    let small = page(4, 5, &[("Cyan", edge(3)[..20].to_vec())]);
    let one = page(4, 6, &[("Cyan", edge(2))]);
    let spots = page(4, 6, &[("Cyan", spotted()), ("Die", edge(2))]);
    let recolored: Vec<u8> = spotted().iter().map(|v| v + 30).collect();
    let pairs = [
        (single, bands.clone()),
        (small, bands.clone()),
        (page(4, 6, &[("Cyan", edge(3))]), one.clone()),
        (one.clone(), one),
        (page(4, 6, &[("Cyan", spotted())]), spots.clone()),
        (
            page(4, 6, &[("Cyan", vec![0; 24]), ("Die", edge(2))]),
            spots.clone(),
        ),
        (
            page(4, 6, &[("Cyan", recolored)]),
            page(4, 6, &[("Cyan", spotted())]),
        ),
        (
            page(6, 4, &[("Cyan", spotted())]),
            page(4, 6, &[("Cyan", spotted())]),
        ),
        (spots, page(4, 6, &[("Cyan", spotted())])),
    ];
    let mut rng = Rng::new(8);
    for (single, bands) in &pairs {
        agree(single, bands, &mut rng);
    }
}

#[test]
fn c8_random_pages() {
    let mut replaced = 0;
    for seed in 0..320u64 {
        let case = random_case(seed);
        let mut rng = Rng::new(seed);
        agree(&case.side, &case.reference, &mut rng);
        agree(&case.reference, &case.side, &mut rng);
        // Taller pages than a band, so the margins between bands are crossed.
        let tall = |r: &Rendered| -> Rendered {
            let mut r = r.clone();
            let n = 3;
            r.height *= n;
            r.composite = None;
            for p in &mut r.plates {
                p.ink = match &p.ink {
                    Samples::U8(v) => Samples::U8(v.repeat(n as usize)),
                    Samples::U16(v) => Samples::U16(v.repeat(n as usize)),
                };
            }
            r
        };
        let (single, bands) = (tall(&case.side), tall(&case.reference));
        agree(&single, &bands, &mut rng);
        let whole = check(&single, &bands);
        replaced += intact(single.clone(), &bands, &whole).len();
        // Other bits: an empty list, plates differ.
        let mut wide = bands.clone();
        wide.bits = Bits::Sixteen;
        for p in &mut wide.plates {
            if let Samples::U8(v) = &p.ink {
                p.ink = Samples::U16(v.iter().map(|&s| u16::from(s) * 257).collect());
            }
        }
        agree(&single, &wide, &mut rng);
    }
    assert!(replaced > 0);
}
