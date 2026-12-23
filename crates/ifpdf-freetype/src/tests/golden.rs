//! A4 as one test: the same calls on the facade (with the R4 hook) and on Homebrew FreeType through
//! `dlopen` (macOS) — errors, cbox, `linearHoriAdvance`, metrics, outline segments and rasters with
//! `left`/`top` are equal byte for byte; the facade's output for each case equals the reference
//! hash in `tests/golden.txt` on all OSes. The hashes are written only from a run with a comparison
//! against Homebrew: `PDFE_GOLDEN_WRITE=1 cargo test -p ifpdf-freetype golden`.
//!
//! Cases marked `llp64` — an `FT_Long` overflow on Windows: a divergence there is a
//! line on stderr, not a failure.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{LIBERATION, PS_FLAGS, TT_FLAGS, XorShift, fixture_dir, liberation};
use crate::vendor_check::{homebrew_ready, sha256_hex};
use crate::{Face, Library, Limits, LoadFlags, Segment};

fn golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden.txt")
}

/// An A4 font program.
#[derive(Clone)]
pub(crate) struct Font {
    pub name: String,
    pub bytes: Arc<[u8]>,
    /// TrueType: a raster with ppem 2048 and the TrueType flags; otherwise 1000 and the PS flags.
    pub truetype: bool,
}

/// Liberation and the R15 fixtures (if already built).
pub(crate) fn fonts() -> Vec<Font> {
    let mut out: Vec<Font> = LIBERATION
        .iter()
        .map(|name| Font {
            name: (*name).to_string(),
            bytes: liberation(name),
            truetype: true,
        })
        .collect();
    let list = fixture_dir().join("SHA256SUMS");
    if let Ok(text) = fs::read_to_string(&list) {
        for line in text.lines() {
            let Some((_, file)) = line.split_once("  ") else {
                continue;
            };
            let truetype = file.ends_with(".ttf");
            let program = truetype
                || file.ends_with(".pfb")
                || file.ends_with(".cff")
                || file.ends_with(".otf");
            if !program {
                continue;
            }
            let bytes = fs::read(fixture_dir().join(file)).unwrap();
            out.push(Font {
                name: file.to_string(),
                bytes: bytes.into(),
                truetype,
            });
        }
    }
    out
}

/// One side of the comparison: the facade or Homebrew. An error — the `FT_Error` code.
pub(crate) trait Side {
    fn set_size(&mut self, w: i64, h: i64, xr: u32, yr: u32) -> Result<(), i32>;
    fn set_transform(&mut self, m: [i64; 4]);
    fn char_index(&mut self, code: u32) -> u32;
    fn name_index(&mut self, name: &str) -> u32;
    fn glyph_name(&mut self, gid: u32) -> Option<String>;
    fn untrick(&mut self);
    /// Load numbers: cbox, linear widths, advance, metrics, points, outlines.
    fn load(&mut self, gid: u32, flags: LoadFlags) -> Result<Vec<i64>, i32>;
    fn outline(&mut self) -> Result<Vec<(i32, [i64; 6])>, i32>;
    fn render(&mut self, ppem: u16) -> Result<(Vec<i64>, Vec<u8>), i32>;
    /// Face data: the number of glyphs, upem, flags, bbox, cmap.
    fn info(&self) -> Vec<i64>;
    fn select_charmap(&mut self, index: usize) -> Result<(), i32>;
}

fn code(e: crate::Error) -> i32 {
    match e.kind {
        crate::ErrorKind::Limit => -1,
        crate::ErrorKind::Usage => -2,
        _ => e.code,
    }
}

impl Side for Face<'_> {
    fn set_size(&mut self, w: i64, h: i64, xr: u32, yr: u32) -> Result<(), i32> {
        Face::set_size(self, w, h, xr, yr).map_err(code)
    }
    fn set_transform(&mut self, m: [i64; 4]) {
        Face::set_transform(self, m);
    }
    fn char_index(&mut self, c: u32) -> u32 {
        Face::char_index(self, c).unwrap()
    }
    fn name_index(&mut self, name: &str) -> u32 {
        Face::name_index(self, name).unwrap()
    }
    fn glyph_name(&mut self, gid: u32) -> Option<String> {
        Face::glyph_name(self, gid).unwrap()
    }
    fn untrick(&mut self) {
        Face::untrick(self);
    }
    fn load(&mut self, gid: u32, flags: LoadFlags) -> Result<Vec<i64>, i32> {
        let l = Face::load(self, gid, flags).map_err(code)?;
        let m = l.metrics;
        let mut out = l.cbox.to_vec();
        out.extend([
            l.linear_advance,
            l.linear_vert_advance,
            l.advance[0],
            l.advance[1],
        ]);
        out.extend([
            m.width,
            m.height,
            m.hori_bearing_x,
            m.hori_bearing_y,
            m.hori_advance,
            m.vert_bearing_x,
            m.vert_bearing_y,
            m.vert_advance,
        ]);
        out.extend([l.points as i64, l.contours as i64]);
        Ok(out)
    }
    fn outline(&mut self) -> Result<Vec<(i32, [i64; 6])>, i32> {
        let segs = Face::outline(self).map_err(code)?;
        Ok(segs
            .into_iter()
            .map(|s| match s {
                Segment::Move([x, y]) => (0, [x, y, 0, 0, 0, 0]),
                Segment::Line([x, y]) => (1, [x, y, 0, 0, 0, 0]),
                Segment::Conic([a, b], [c, d]) => (2, [a, b, c, d, 0, 0]),
                Segment::Cubic([a, b], [c, d], [e, f]) => (3, [a, b, c, d, e, f]),
            })
            .collect())
    }
    fn render(&mut self, ppem: u16) -> Result<(Vec<i64>, Vec<u8>), i32> {
        let b = Face::render_mono(self, ppem).map_err(code)?;
        Ok((
            vec![
                i64::from(b.left),
                i64::from(b.top),
                i64::from(b.width),
                i64::from(b.rows),
                i64::from(b.pitch),
            ],
            b.bits,
        ))
    }
    fn info(&self) -> Vec<i64> {
        let mut out = vec![
            i64::from(self.num_glyphs()),
            i64::from(self.units_per_em()),
            i64::from(self.is_tricky()),
            i64::from(self.has_glyph_names()),
        ];
        out.extend(self.bbox());
        for m in self.charmaps() {
            out.extend([
                i64::from(m.platform_id),
                i64::from(m.encoding_id),
                i64::from(m.encoding),
            ]);
        }
        out.push(self.selected_charmap().map_or(-1, |i| i as i64));
        out
    }
    fn select_charmap(&mut self, index: usize) -> Result<(), i32> {
        Face::select_charmap(self, index).map_err(code)
    }
}

#[cfg(target_os = "macos")]
mod reference {
    use std::ffi::CString;

    use super::Side;
    use crate::LoadFlags;
    use crate::ffi::homebrew::HbFace;

    impl Side for HbFace<'_> {
        fn set_size(&mut self, w: i64, h: i64, xr: u32, yr: u32) -> Result<(), i32> {
            match HbFace::set_size(self, w, h, xr, yr) {
                0 => Ok(()),
                e => Err(e),
            }
        }
        fn set_transform(&mut self, m: [i64; 4]) {
            HbFace::set_transform(self, m);
        }
        fn char_index(&mut self, c: u32) -> u32 {
            HbFace::char_index(self, c)
        }
        fn name_index(&mut self, name: &str) -> u32 {
            match CString::new(name) {
                Ok(c) => HbFace::name_index(self, &c),
                Err(_) => 0,
            }
        }
        fn glyph_name(&mut self, gid: u32) -> Option<String> {
            HbFace::glyph_name(self, gid)
        }
        fn untrick(&mut self) {
            HbFace::untrick(self);
        }
        fn load(&mut self, gid: u32, flags: LoadFlags) -> Result<Vec<i64>, i32> {
            let l = HbFace::load(self, gid, flags.bits())?;
            let mut out = l.cbox.to_vec();
            out.extend([
                l.linear_hori_advance,
                l.linear_vert_advance,
                l.advance[0],
                l.advance[1],
            ]);
            out.extend(l.metrics);
            out.extend([i64::from(l.n_points), i64::from(l.n_contours)]);
            Ok(out)
        }
        fn outline(&mut self) -> Result<Vec<(i32, [i64; 6])>, i32> {
            HbFace::outline(self)
        }
        fn render(&mut self, ppem: u16) -> Result<(Vec<i64>, Vec<u8>), i32> {
            let (left, top, width, rows, pitch, bits) = HbFace::render_mono(self, ppem)?;
            Ok((
                vec![
                    i64::from(left),
                    i64::from(top),
                    i64::from(width),
                    i64::from(rows),
                    i64::from(pitch),
                ],
                bits,
            ))
        }
        fn info(&self) -> Vec<i64> {
            let mut out = vec![
                self.num_glyphs(),
                i64::from(self.units_per_em()),
                i64::from(self.face_flags() & (1 << 13) != 0),
                i64::from(self.face_flags() & (1 << 9) != 0),
            ];
            out.extend(self.bbox());
            for [p, e, enc] in self.charmaps() {
                out.extend([i64::from(p), i64::from(e), i64::from(enc as u32)]);
            }
            out.push(i64::from(self.selected_charmap()));
            out
        }
        fn select_charmap(&mut self, index: usize) -> Result<(), i32> {
            match HbFace::select_charmap(self, index) {
                0 => Ok(()),
                e => Err(e),
            }
        }
    }
}

/// Writing a side's output.
#[derive(Default)]
pub(crate) struct Out(pub Vec<u8>);

impl Out {
    fn num(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn nums(&mut self, vs: &[i64]) {
        self.num(vs.len() as i64);
        for &v in vs {
            self.num(v);
        }
    }
    fn tag(&mut self, t: &str) {
        self.0.extend_from_slice(t.as_bytes());
        self.0.push(0);
    }
    fn result<T>(&mut self, r: &Result<T, i32>) {
        match r {
            Ok(_) => self.num(0),
            Err(e) => {
                self.tag("err");
                self.num(i64::from(*e));
            }
        }
    }
}

/// An A4 case: the font, the 26.6 size, the resolution, the 16.16 matrix, the flags, the glyphs.
#[derive(Clone)]
pub(crate) struct Case {
    pub name: String,
    pub font: usize,
    pub size: i64,
    pub ppi: u32,
    pub matrix: [i64; 4],
    pub flags: LoadFlags,
    pub chars: Vec<u32>,
    /// Glyphs by number (beyond the characters): `.notdef`, outside `num_glyphs`.
    pub gids: Vec<u32>,
    pub untrick: bool,
    /// An `FT_Long` overflow on Windows is possible.
    pub llp64: bool,
    /// Rasterize the glyphs (for huge point sizes — the outline only).
    pub render: bool,
}

/// The case output on the facade; the face did not open — the error code.
pub(crate) fn run_facade(lib: &Library, font: &Font, case: &Case) -> Vec<u8> {
    match Face::new(lib, font.bytes.clone()) {
        Ok(mut face) => run_case(&mut face, font, case),
        Err(e) => open_error(code(e)),
    }
}

fn open_error(code: i32) -> Vec<u8> {
    let mut out = Out::default();
    out.tag("open");
    out.num(i64::from(code));
    out.0
}

/// The output of one case on a side.
pub(crate) fn run_case(side: &mut dyn Side, font: &Font, case: &Case) -> Vec<u8> {
    let mut out = Out::default();
    out.nums(&side.info());
    if case.untrick {
        side.untrick();
    }
    let sized = side.set_size(case.size, case.size, case.ppi, case.ppi);
    out.result(&sized);
    side.set_transform(case.matrix);
    let ppem = if font.truetype { 2048 } else { 1000 };
    // Every cmap table: the glyph 'A' and '0xF041', then back to the selected one.
    let info = side.info();
    let selected = info.last().copied().unwrap_or(-1);
    let maps = (info.len().saturating_sub(9)) / 3;
    for index in 0..maps {
        out.result(&side.select_charmap(index));
        out.num(i64::from(side.char_index(0x41)));
        out.num(i64::from(side.char_index(0xF041)));
    }
    if let Ok(index) = usize::try_from(selected) {
        out.result(&side.select_charmap(index));
    }
    let mut gids: Vec<u32> = case.chars.iter().map(|&c| side.char_index(c)).collect();
    gids.extend(&case.gids);
    for gid in gids {
        out.num(i64::from(gid));
        match side.glyph_name(gid) {
            Some(n) => {
                out.tag(&n);
                out.num(i64::from(side.name_index(&n)));
            }
            None => out.tag("-"),
        }
        let loaded = side.load(gid, case.flags);
        out.result(&loaded);
        let Ok(nums) = loaded else { continue };
        out.nums(&nums);
        let outline = side.outline();
        out.result(&outline);
        if let Ok(segs) = &outline {
            out.num(segs.len() as i64);
            for (k, p) in segs {
                out.num(i64::from(*k));
                for v in p {
                    out.num(*v);
                }
            }
        }
        if !case.render {
            continue;
        }
        let rendered = side.render(ppem);
        out.result(&rendered);
        if let Ok((dims, bits)) = rendered {
            out.nums(&dims);
            out.0.extend_from_slice(&bits);
        }
    }
    out.0
}

const ASCII: &str = "Hamburgefonstiv0123";
const CYRILLIC: &str = "ЖёлтыйЯщик";

/// A4 cases: point sizes 4–700 pt at 72/300/600 ppi, rotations, skew, anisotropy, mirrors,
/// overflow; the §5.1 flags and `NO_AUTOHINT`. The rotations are ready 16.16 numbers (cos, −sin,
/// sin, cos, rounded to nearest): no trigonometry, the same on all OSes.
pub(crate) fn cases(fonts: &[Font]) -> Vec<Case> {
    let matrices: [(&str, [i64; 4]); 13] = [
        ("id", [0x10000, 0, 0, 0x10000]),
        ("rot5", [65287, -5712, 5712, 65287]),
        ("rot30", [56756, -32768, 32768, 56756]),
        ("rot45", [46341, -46341, 46341, 46341]),
        ("rot90", [0, -65536, 65536, 0]),
        ("rot135", [-46341, -46341, 46341, -46341]),
        ("rot180", [-65536, 0, 0, -65536]),
        ("rot270", [0, 65536, -65536, 0]),
        ("rot333", [58393, 29753, -29753, 58393]),
        ("shear", [0x10000, 0x4ccd, 0, 0x10000]),
        ("aniso", [0x20000, 0, 0, 0x8000]),
        ("mirx", [-0x10000, 0, 0, 0x10000]),
        ("miry", [0x10000, 0, 0, -0x10000]),
    ];
    let sizes_pt: [f64; 7] = [4.0, 7.0, 12.0, 33.0, 72.25, 162.25, 700.0];
    let ppis = [72u32, 300, 600];
    let mut out = Vec::new();
    for (fi, font) in fonts.iter().enumerate() {
        let flag_sets: Vec<(&str, LoadFlags)> = if font.truetype {
            vec![
                ("tt", TT_FLAGS),
                ("tt-noauto", TT_FLAGS | LoadFlags::NO_AUTOHINT),
                (
                    "tt-nohint",
                    TT_FLAGS | LoadFlags::NO_HINTING | LoadFlags::NO_AUTOHINT,
                ),
            ]
        } else {
            vec![("ps", PS_FLAGS)]
        };
        for (gi, (fname, flags)) in flag_sets.iter().enumerate() {
            for (di, &ppi) in ppis.iter().enumerate() {
                for (si, &pt) in sizes_pt.iter().enumerate() {
                    let (mname, matrix) = matrices[(fi + gi + di + si) % matrices.len()];
                    let size = (pt * 64.0) as i64;
                    let ppem = pt * f64::from(ppi) / 72.0;
                    let text: Vec<u32> = if ppem <= 120.0 {
                        ASCII
                            .chars()
                            .chain(CYRILLIC.chars())
                            .map(u32::from)
                            .collect()
                    } else if ppem <= 1000.0 {
                        "oWgЖ".chars().map(u32::from).collect()
                    } else {
                        "o".chars().map(u32::from).collect()
                    };
                    out.push(Case {
                        name: format!("{}/{fname}/{ppi}/{pt}/{mname}", font.name),
                        font: fi,
                        size,
                        ppi,
                        matrix,
                        flags: *flags,
                        chars: text,
                        gids: if si == 0 { vec![0, 1, 3] } else { Vec::new() },
                        untrick: false,
                        llp64: false,
                        render: true,
                    });
                }
            }
        }
        // Overflow: a matrix at 2³¹ and a point size of 10⁵ pt.
        let flags = if font.truetype { TT_FLAGS } else { PS_FLAGS };
        for (name, size, ppi, matrix) in [
            ("big-matrix", 12 * 64, 72, [0x7fff_0000, 0, 0, 0x7fff_0000]),
            ("big-size", 100_000 * 64, 72, [0x10000, 0, 0, 0x10000]),
            ("big-size-600", 100_000 * 64, 600, [0x10000, 0, 0, 0x10000]),
            ("big-ppem", 60_000 * 64, 72, [0x10000, 0, 0, 0x10000]),
            (
                "big-ppem-rot",
                60_000 * 64,
                72,
                [46341, -46341, 46341, 46341],
            ),
            ("tiny", 1, 72, [1, 0, 0, 1]),
            ("zero", 12 * 64, 72, [0, 0, 0, 0]),
        ] {
            out.push(Case {
                name: format!("{}/{name}", font.name),
                font: fi,
                size,
                ppi,
                matrix,
                flags,
                chars: "o".chars().map(u32::from).collect(),
                gids: Vec::new(),
                untrick: name == "tiny",
                // `big-size-600`: a size request beyond 2³¹ — on LLP64 the facade answers as
                // FreeType with 64 bits does (`request_overflows_long`), no divergence.
                llp64: name.starts_with("big") && name != "big-size-600",
                render: !name.starts_with("big-ppem"),
            });
        }
    }
    out
}

/// The arithmetic reference: (`FT_MulFix` or `FT_Matrix_Multiply`, a, b) → numbers.
type Reference<'a> = dyn Fn(bool, [i64; 4], [i64; 4]) -> Vec<i64> + 'a;

/// Arithmetic cases: `FT_MulFix` and `FT_Matrix_Multiply` on random inputs (values > 2³¹ — the
/// `llp64` mark).
fn arithmetic(out: &mut Vec<(String, Vec<u8>, bool)>, reference: Option<&Reference>) {
    let mut rng = XorShift(0x5EED_F7F7_0000_0018);
    // narrow — |v| < 2²², the result fits a 32-bit FT_Fixed (no mark); int32 — 32-bit inputs, the
    // result up to 2⁴⁶ (LLP64); wide — 48-bit inputs.
    for (kind, llp64) in [("narrow", false), ("int32", true), ("wide", true)] {
        let mut ours = Out::default();
        let mut theirs = Out::default();
        for _ in 0..2000 {
            let mut v = || {
                let x = rng.next();
                match kind {
                    "narrow" => i64::from(x as i32) >> (10 + x % 16),
                    "int32" => i64::from(x as i32) >> (x % 16),
                    _ => x as i64 >> 16,
                }
            };
            let a = [v(), v(), v(), v()];
            let b = [v(), v(), v(), v()];
            ours.nums(&[crate::mul_fix(a[0], b[0])]);
            ours.nums(&crate::matrix_multiply(a, b));
            if let Some(r) = reference {
                theirs.nums(&r(true, a, b));
                theirs.nums(&r(false, a, b));
            }
        }
        if reference.is_some() {
            assert!(ours.0 == theirs.0, "FreeType arithmetic {kind}");
        }
        out.push((format!("arith/{kind}"), ours.0, llp64));
    }
}

fn read_golden() -> BTreeMap<String, String> {
    let text = fs::read_to_string(golden_path()).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            Some((parts.next()?.to_string(), parts.next()?.to_string()))
        })
        .collect()
}

#[test]
fn golden() {
    let fonts = fonts();
    let cases = cases(&fonts);
    let check_homebrew = homebrew_ready("golden");
    let write = std::env::var_os("PDFE_GOLDEN_WRITE").is_some_and(|v| v == "1");
    assert!(
        !write || check_homebrew,
        "PDFE_GOLDEN_WRITE=1 only together with the Homebrew comparison"
    );
    assert!(
        std::env::var_os("FREETYPE_PROPERTIES").is_none(),
        "FREETYPE_PROPERTIES is set: the Homebrew reference reads it"
    );

    let mut results: Vec<(String, Vec<u8>, bool)> = Vec::new();
    let lib = Library::new(&Limits::default()).unwrap();
    for case in &cases {
        let font = &fonts[case.font];
        results.push((case.name.clone(), run_facade(&lib, font, case), case.llp64));
    }

    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut arithmetic_done = false;
    #[cfg(target_os = "macos")]
    if check_homebrew {
        use crate::ffi::homebrew::FreeType;
        let ft = FreeType::open();
        let hb = ft.library();
        assert_eq!(hb.version(), lib.version(), "Homebrew FreeType version");
        let mut differ = Vec::new();
        for (case, (name, ours, _)) in cases.iter().zip(&results) {
            let font = &fonts[case.font];
            let theirs = match hb.face(&font.bytes) {
                Ok(mut face) => run_case(&mut face, font, case),
                Err(code) => open_error(code),
            };
            if &theirs != ours {
                differ.push(name.clone());
            }
        }
        assert!(differ.is_empty(), "facade ≠ Homebrew: {differ:?}");
        let refn = |mul: bool, a: [i64; 4], b: [i64; 4]| -> Vec<i64> {
            if mul {
                vec![ft.mul_fix(a[0], b[0])]
            } else {
                ft.matrix_multiply(a, b).to_vec()
            }
        };
        arithmetic(&mut results, Some(&refn));
        arithmetic_done = true;
    }
    if !arithmetic_done {
        arithmetic(&mut results, None);
    }

    if write {
        let mut text = String::from(
            "# Эталонные хеши: выход фасада, равный FreeType 2.15.0 Homebrew.\n\
             # Пишет `PDFE_GOLDEN_WRITE=1 cargo test -p ifpdf-freetype golden` на macOS.\n\
             # Третье поле `llp64` — переполнение FT_Long на Windows возможно.\n",
        );
        for (name, bytes, llp64) in &results {
            text.push_str(&format!(
                "{name} {}{}\n",
                sha256_hex(bytes),
                if *llp64 { " llp64" } else { "" }
            ));
        }
        fs::write(golden_path(), text).unwrap();
        eprintln!("golden: {} cases written", results.len());
        return;
    }

    let golden = read_golden();
    assert_eq!(golden.len(), results.len(), "number of cases in golden.txt");
    let mut failed = Vec::new();
    for (name, bytes, llp64) in &results {
        let want = golden
            .get(name)
            .unwrap_or_else(|| panic!("{name}: not in golden.txt"));
        if &sha256_hex(bytes) != want {
            if *llp64 && cfg!(windows) {
                eprintln!("golden: {name} — an LLP64 divergence on Windows");
            } else {
                failed.push(name.clone());
            }
        }
    }
    assert!(
        failed.is_empty(),
        "hash differs from golden.txt: {failed:?}"
    );
}
