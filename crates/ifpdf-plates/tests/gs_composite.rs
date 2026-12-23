//! A composite from gs plates without our own render. The plates, the numbers of
//! `%%SeparationColor` and the composite `p1.tif` are taken from the `tiffsep` reference through
//! `gsref`; `composite_row8` over the plates with these numbers equals `p1.tif` byte for byte.
//! Rollbacks of the rule — each fails its own case.
//!
//! Outside macOS and with `PDFE_GSREF_SKIP=1` the test is skipped with a line in stderr.

mod pdf;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gsref::inputs::{Resolved, Row, Store};
use gsref::{Cache, Device, Options, Recipe, Rendered, Samples, reference_full};
use ifpdf_plates::{Equivalent, FULL, Ink, TiffCompression, composite_row8, tiff_composite};
use pdf::{Grid, Pdf, num};

const GS: &str = "/opt/homebrew/bin/gs";

/// Whether the test with gs runs: outside macOS it is skipped; on macOS — only
/// `PDFE_GSREF_SKIP=1`.
fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — the gs reference is computed only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pdfe-plates-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(&dir).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The `tiffsep` reference at 72 ppi of page 1 with the composite.
struct Stand {
    temp: Temp,
    cache: Cache,
    store: Store,
}

impl Stand {
    fn new(name: &str) -> Self {
        let temp = Temp::new(name);
        let cache = Cache::open(&temp.0.join("cache"), Path::new(GS), Options::default()).unwrap();
        let store = Store::open(&temp.0.join("inputs")).unwrap();
        Self { temp, cache, store }
    }

    fn reference(&self, name: &str, pdf: &[u8]) -> Rendered {
        let source = self.temp.0.join(format!("{name}.pdf"));
        fs::write(&source, pdf).unwrap();
        let row = Row {
            line: 1,
            path: source,
            label: Some(name.to_string()),
            pages: vec![1],
            tags: Vec::new(),
            sha256: None,
        };
        let Resolved::Ready(input) = self.store.resolve(&row).unwrap() else {
            panic!("input {name} not found");
        };
        let (rendered, _) =
            reference_full(&self.cache, &input, 1, &Recipe::new(Device::Tiffsep, 72))
                .unwrap_or_else(|e| panic!("{name}: no reference: {e:?}"));
        rendered
    }
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Reference plates with equivalents: process plates — their own channel at 100 %, spot inks — the
/// numbers of `%%SeparationColor` in order.
fn plates(rendered: &Rendered) -> Vec<(&[u8], Equivalent)> {
    let composite = rendered.composite.as_ref().expect("tiffsep composite");
    let spots = rendered.plates.len() - 4;
    assert_eq!(
        composite.colors.len(),
        spots,
        "as many numbers as spot inks"
    );
    rendered
        .plates
        .iter()
        .enumerate()
        .map(|(k, plate)| {
            let Samples::U8(ink) = &plate.ink else {
                panic!("the tiffsep plate is not 8 bit")
            };
            let equivalent = match PROCESS.iter().position(|p| *p == plate.name) {
                Some(c) if k < 4 => Equivalent::PROCESS[c],
                _ => Equivalent(composite.colors[k - 4]),
            };
            (ink.as_slice(), equivalent)
        })
        .collect()
}

/// The composite rule and its rollbacks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// `composite_row8`: K_c = min(255, ⌊Σ v·e / 32760⌋).
    Rule,
    /// Rollback: truncation per term, Σ ⌊v·e / 32760⌋.
    Factor,
    /// Rollback: rounding of the sum, ⌊(2Σ + 32760) / 65520⌋.
    Round,
    /// Rollback: the equivalent in bytes, Σ v·⌊(e·255 + 16380) / 32760⌋ / 255.
    Bytes,
}

fn model(rows: &[(&[u8], Equivalent)], w: usize, h: usize, mode: Mode) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    for (y, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let row: Vec<(&[u8], Equivalent)> = rows
            .iter()
            .map(|(ink, e)| (&ink[y * w..(y + 1) * w], *e))
            .collect();
        if mode == Mode::Rule {
            composite_row8(&row, line);
            continue;
        }
        let full = u64::from(FULL);
        for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            for (c, dst) in pixel.iter_mut().enumerate() {
                let value = |(ink, Equivalent(e)): &(&[u8], Equivalent)| {
                    (u64::from(ink[x]), u64::from(e[c]))
                };
                let k = match mode {
                    Mode::Rule => unreachable!(),
                    Mode::Factor => row.iter().map(value).map(|(v, e)| v * e / full).sum(),
                    Mode::Round => {
                        let sum: u64 = row.iter().map(value).map(|(v, e)| v * e).sum();
                        (2 * sum + full) / (2 * full)
                    }
                    Mode::Bytes => {
                        let sum: u64 = row
                            .iter()
                            .map(value)
                            .map(|(v, e)| v * ((e * 255 + full / 2) / full))
                            .sum();
                        sum / 255
                    }
                };
                *dst = k.min(255) as u8;
            }
        }
    }
    out
}

/// Pixels where the composites differ.
fn diff(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(p, q)| p != q)
        .count()
}

/// Differences of the rule and the rollbacks from `p1.tif`.
fn check(name: &str, rendered: &Rendered) -> [usize; 4] {
    let composite = rendered.composite.as_ref().unwrap();
    let (w, h) = (rendered.width as usize, rendered.height as usize);
    let rows = plates(rendered);
    let counts = [Mode::Rule, Mode::Factor, Mode::Round, Mode::Bytes]
        .map(|mode| diff(&model(&rows, w, h, mode), &composite.cmyk));
    eprintln!(
        "{name}: {w} × {h}, plates {}, differences from p1.tif: rule {}, per factor {}, rounding {}, in bytes {}",
        rows.len(),
        counts[0],
        counts[1],
        counts[2],
        counts[3]
    );
    assert_eq!(counts[0], 0, "{name}: composite_row8 ≠ p1.tif");
    counts
}

/// Spot inks Z3 with the alternate DeviceCMYK.
const SPOTS: [(&str, [f64; 4]); 3] = [
    ("Sa", [0.7, 0.1, 0.0, 0.05]),
    ("Sb", [0.05, 0.6, 0.3, 0.1]),
    ("Sc", [0.2, 0.25, 0.8, 0.4]),
];

fn spot_resources(pdf: &mut Pdf, extra: &str) -> String {
    let spaces: Vec<String> = SPOTS
        .iter()
        .map(|(name, c1)| {
            let f = pdf.fn2(c1);
            format!("/{name} {} 0 R", pdf.sep(name, "/DeviceCMYK", f))
        })
        .collect();
    format!("<< /ColorSpace << {} >> {extra} >>", spaces.join(" "))
}

/// Ramps of three spot inks: 3 × 256 tones, one spot ink per pixel.
fn ramps() -> Vec<u8> {
    let mut pdf = Pdf::default();
    let grid = Grid::new(768);
    let resources = spot_resources(&mut pdf, "");
    let mut content = String::new();
    for (s, (name, _)) in SPOTS.iter().enumerate() {
        content.push_str(&format!("/{name} cs\n"));
        for t in 0..256 {
            let tone = num(f64::from(t) / 255.0);
            content.push_str(&format!(
                "{tone} scn {} f\n",
                grid.rect(s * 256 + t as usize)
            ));
        }
    }
    pdf.page(&content, &resources, grid.width(), grid.height())
}

/// Pseudo-random numbers of the test (LCG, the seed is fixed).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

/// 512 overprints of three spot inks with `/OP true /op true` over random CMYK.
fn overlays(seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut pdf = Pdf::default();
    let grid = Grid::new(512);
    let op = pdf.obj("<< /Type /ExtGState /OP true /op true /OPM 0 >>");
    let resources = spot_resources(&mut pdf, &format!("/ExtGState << /OP1 {op} 0 R >>"));
    let mut content = String::new();
    for i in 0..512 {
        let base: Vec<String> = (0..4)
            .map(|_| num(f64::from(rng.below(256)) / 255.0))
            .collect();
        content.push_str(&format!(
            "q {} k {} f /OP1 gs\n",
            base.join(" "),
            grid.rect(i)
        ));
        for (name, _) in SPOTS {
            if rng.below(10) < 8 {
                let tone = num(f64::from(rng.below(256)) / 255.0);
                content.push_str(&format!("/{name} cs {tone} scn {} f\n", grid.rect(i)));
            }
        }
        content.push_str("Q\n");
    }
    pdf.page(&content, &resources, grid.width(), grid.height())
}

/// `All` 0.5 before the registration of `SpotLate`; `SpotEarly` is registered without painting,
/// `SpotNever` — only in resources (M4, Z4). The alternate of `SpotNever` is C1 [0 0 0.5 0].
fn all_with_unregistered() -> Vec<u8> {
    let mut pdf = Pdf::default();
    let grid = Grid::new(2);
    let space = |pdf: &mut Pdf, name: &str, c1: [f64; 4]| {
        let f = pdf.fn2(&c1);
        pdf.sep(name, "/DeviceCMYK", f)
    };
    let early = space(&mut pdf, "SpotEarly", [0.5, 0.0, 0.0, 0.0]);
    let late = space(&mut pdf, "SpotLate", [0.0, 0.5, 0.0, 0.0]);
    let never = space(&mut pdf, "SpotNever", [0.0, 0.0, 0.5, 0.0]);
    let all = space(&mut pdf, "All", [1.0, 1.0, 1.0, 1.0]);
    let content = format!(
        "/E cs /A cs 0.5 scn {} f /L cs 1 scn {} f\n",
        grid.rect(0),
        grid.rect(1)
    );
    let resources =
        format!("<< /ColorSpace << /E {early} 0 R /L {late} 0 R /X {never} 0 R /A {all} 0 R >> >>");
    pdf.page(&content, &resources, grid.width(), grid.height())
}

/// DeviceN `[/SpotX /SpotY]` with the function (x, y) → (0.3x, 0.6y, 0, 0) — with `/Colorants`
/// (`SpotX` — C1 [0.5 0 0 0]) or without; 16 × 16 pairs of tones (M2).
fn device_n(colorants: bool) -> Vec<u8> {
    let mut pdf = Pdf::default();
    let grid = Grid::new(256);
    let f = pdf.fn4("{ 0.6 mul exch 0.3 mul exch 0 0 }", 2, 4);
    let attributes = if colorants {
        let fx = pdf.fn2(&[0.5, 0.0, 0.0, 0.0]);
        let sx = pdf.sep("SpotX", "/DeviceCMYK", fx);
        format!(" << /Colorants << /SpotX {sx} 0 R >> >>")
    } else {
        String::new()
    };
    let space = pdf.obj(&format!(
        "[/DeviceN [/SpotX /SpotY] /DeviceCMYK {f} 0 R{attributes}]"
    ));
    let mut content = String::from("/DN cs\n");
    for i in 0..256 {
        let x = num(f64::from((i % 16) as u32) / 15.0);
        let y = num(f64::from((i / 16) as u32) / 15.0);
        content.push_str(&format!("{x} {y} scn {} f\n", grid.rect(i)));
    }
    let resources = format!("<< /ColorSpace << /DN {space} 0 R >> >>");
    pdf.page(&content, &resources, grid.width(), grid.height())
}

#[test]
fn composite_equals_tiffsep() {
    if !gs_ready("composite_equals_tiffsep") {
        return;
    }
    let stand = Stand::new("a3");

    // Ramps: one spot ink per pixel — the truncation per factor matches the rule, the rounding and
    // the equivalent in bytes differ.
    let ramps = stand.reference("ramps", &ramps());
    let [_, factor, round, bytes] = check("рампы", &ramps);
    assert_eq!(factor, 0, "one spot ink per pixel: per term = the sum");
    assert!(round > 0, "the rollback 'rounding' does not fail the ramps");
    assert!(
        bytes > 0,
        "the rollback 'equivalent in bytes' does not fail the ramps"
    );

    // Overprints fail all three rollbacks.
    let overlays = stand.reference("overlays", &overlays(16));
    let [_, factor, round, bytes] = check("512 overprints with OP", &overlays);
    assert!(
        factor > 0,
        "the rollback 'per term' does not fail the overprints"
    );
    assert!(
        round > 0,
        "the rollback 'rounding' does not fail the overprints"
    );
    assert!(
        bytes > 0,
        "the rollback 'equivalent in bytes' does not fail the overprints"
    );

    // `All` and an unregistered spot ink: the composite includes all named plates, `SpotLate` after
    // `All` too; a place without a name (`SpotNever`) does not.
    let all = stand.reference("all", &all_with_unregistered());
    check("All with an unregistered spot ink", &all);
    let names: Vec<&[u8]> = all.plates.iter().map(|p| p.name.as_slice()).collect();
    assert_eq!(
        names,
        [
            b"Cyan".as_slice(),
            b"Magenta",
            b"Yellow",
            b"Black",
            b"SpotEarly",
            b"SpotLate"
        ]
    );
    let composite = all.composite.as_ref().unwrap();
    let (w, h) = (all.width as usize, all.height as usize);
    // Rollback 'accounting of nameless places': `SpotNever` would get the tone of `All` in the same
    // place as `SpotEarly` (both are painted only by `All`), with the equivalent of its alternate.
    let mut rows = plates(&all);
    let early = rows[4].0;
    let frac = |c: f64| ((c * 65535.0).floor() * f64::from(FULL) / 65535.0 + 0.5).floor() as u16;
    rows.push((early, Equivalent([0, 0, frac(0.5), 0])));
    assert!(
        diff(&model(&rows, w, h, Mode::Rule), &composite.cmyk) > 0,
        "the rollback 'accounting of nameless places' does not fail the All case"
    );
    // Without `SpotLate` (the tone `All` on it) — it differs too.
    let without_late: Vec<(&[u8], Equivalent)> = plates(&all)
        .into_iter()
        .enumerate()
        .filter(|(k, _)| *k != 5)
        .map(|(_, row)| row)
        .collect();
    assert!(diff(&model(&without_late, w, h, Mode::Rule), &composite.cmyk) > 0);

    // DeviceN with `/Colorants` and without.
    for colorants in [false, true] {
        let name = if colorants {
            "DeviceN с /Colorants"
        } else {
            "DeviceN без /Colorants"
        };
        let rendered = stand.reference(
            &format!("devicen{}", u8::from(colorants)),
            &device_n(colorants),
        );
        check(name, &rendered);
    }

    // The `tiff_composite` file of the same plates is read by `gsref` into the bytes of `p1.tif`.
    let rows = plates(&overlays);
    let inks: Vec<(Ink<'_>, Equivalent)> = rows.iter().map(|(v, e)| (Ink::U8(v), *e)).collect();
    for compression in [TiffCompression::Lzw, TiffCompression::None] {
        let file = tiff_composite(
            overlays.width,
            overlays.height,
            &inks,
            72,
            compression,
            u64::MAX,
        )
        .unwrap();
        let (w, h, cmyk) = gsref::read::tiff_composite(&file, u64::MAX).unwrap();
        assert_eq!((w, h), (overlays.width, overlays.height));
        assert_eq!(
            cmyk,
            overlays.composite.as_ref().unwrap().cmyk,
            "{compression:?}"
        );
    }
}
