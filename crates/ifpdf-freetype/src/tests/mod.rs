//! Unit tests of `ifpdf-freetype`. The fonts are Liberation 2.1.5 from
//! `crates/ifpdf-font/fonts` and the fixtures `crates/ifpdf-font/tests/fixtures` (R15).

mod config;
mod golden;
mod hook;
mod outline;
mod random;
mod robust;
mod threads;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{ErrorKind, Face, Library, Limits, LoadFlags};

/// Twelve Liberation TTFs in name order.
pub(crate) const LIBERATION: [&str; 12] = [
    "LiberationMono-Bold",
    "LiberationMono-BoldItalic",
    "LiberationMono-Italic",
    "LiberationMono-Regular",
    "LiberationSans-Bold",
    "LiberationSans-BoldItalic",
    "LiberationSans-Italic",
    "LiberationSans-Regular",
    "LiberationSerif-Bold",
    "LiberationSerif-BoldItalic",
    "LiberationSerif-Italic",
    "LiberationSerif-Regular",
];

pub(crate) fn font_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-font/fonts/liberation-2.1.5")
}

pub(crate) fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-font/tests/fixtures")
}

pub(crate) fn liberation(name: &str) -> Arc<[u8]> {
    let path = font_dir().join(format!("{name}.ttf"));
    fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .into()
}

/// The §5.1 flags for TrueType at GridFitTT = 1.
pub(crate) const TT_FLAGS: LoadFlags = LoadFlags::MONOCHROME
    .union(LoadFlags::NO_BITMAP)
    .union(LoadFlags::LINEAR_DESIGN)
    .union(LoadFlags::PEDANTIC);

/// The §5.1 flags for Type 1, CFF and CIDFontType0.
pub(crate) const PS_FLAGS: LoadFlags = LoadFlags::MONOCHROME
    .union(LoadFlags::NO_HINTING)
    .union(LoadFlags::NO_BITMAP)
    .union(LoadFlags::LINEAR_DESIGN);

/// An xorshift64 generator with a seed in the test.
pub(crate) struct XorShift(pub u64);

impl XorShift {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn library_reports_upstream() {
    let upstream = crate::vendor_check::read_upstream(&crate::vendor_check::vendor_dir()).unwrap();
    let info = crate::library();
    assert_eq!(info.name, upstream.formula);
    assert_eq!(info.version, upstream.version);
    assert_eq!((info.name, info.version), ("freetype", "2.15.0"));
}

/// The `FT_Library_Version` of the built library equals the `UPSTREAM` version.
#[test]
fn library_version_matches_upstream() {
    let upstream = crate::vendor_check::read_upstream(&crate::vendor_check::vendor_dir()).unwrap();
    let lib = Library::new(&Limits::default()).unwrap();
    let [a, b, c] = lib.version();
    assert_eq!(format!("{a}.{b}.{c}"), upstream.version);
}

/// The slice has no GPL text, except the notice of two licences in `LICENSE.TXT`;
/// `docs/GPLv2.TXT` is not in the slice.
#[test]
fn vendor_has_no_gpl_text() {
    const ALLOWED: [&str; 1] = ["LICENSE.TXT"];
    let upstream = crate::vendor_check::read_upstream(&crate::vendor_check::vendor_dir()).unwrap();
    let root = crate::vendor_check::vendor_dir().join(&upstream.dir);
    assert!(!root.join("docs/GPLv2.TXT").exists());
    let needles: [&[u8]; 5] = [
        b"GNU General Public License",
        b"GNU Lesser General Public License",
        b"GNU Affero General Public License",
        b"GPL-2",
        b"GPLv2",
    ];
    let mut hits = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let bytes = fs::read(&path).unwrap();
            let gpl3 = bytes.windows(5).any(|w| w == b"GPL-3");
            if gpl3
                || needles
                    .iter()
                    .any(|n| bytes.windows(n.len()).any(|w| w == *n))
            {
                let rel = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                hits.push(rel);
            }
        }
    }
    hits.sort();
    assert_eq!(hits, ALLOWED, "slice files with GPL text");
}

#[test]
fn liberation_faces_open() {
    let lib = Library::new(&Limits::default()).unwrap();
    for name in LIBERATION {
        let mut face = Face::new(&lib, liberation(name)).unwrap();
        assert_eq!(face.format(), crate::Format::TrueType, "{name}");
        assert_eq!(face.units_per_em(), 2048, "{name}");
        assert!(face.num_glyphs() > 2000, "{name}");
        assert!(face.has_glyph_names(), "{name}");
        assert!(face.sfnt_table(*b"glyf").unwrap().is_some(), "{name}");
        assert!(face.sfnt_table(*b"CFF ").unwrap().is_none(), "{name}");
        let maps = face.charmaps();
        assert!(
            maps.iter()
                .any(|m| (m.platform_id, m.encoding_id) == (3, 1)),
            "{name}"
        );
        let gid = face.char_index(u32::from('A')).unwrap();
        assert!(gid > 0, "{name}");
        assert_eq!(
            face.glyph_name(gid).unwrap().as_deref(),
            Some("A"),
            "{name}"
        );
        assert_eq!(face.name_index("A").unwrap(), gid, "{name}");
    }
}

#[test]
fn usage_and_limits() {
    let lib = Library::new(&Limits {
        program_bytes: 1000,
        ..Limits::default()
    })
    .unwrap();
    let err = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert_eq!(err.code, 0);

    let lib = Library::new(&Limits::default()).unwrap();
    let err = Face::new(&lib, Arc::from(vec![b'x'; 4096])).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Malformed);
    assert_eq!(err.code, 2, "Unknown_File_Format");

    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    assert_eq!(face.outline().unwrap_err().kind, ErrorKind::Usage);
    assert_eq!(face.render_mono(2048).unwrap_err().kind, ErrorKind::Usage);
    face.set_size(12 * 64, 12 * 64, 72, 72).unwrap();
    let gid = face.char_index(u32::from('o')).unwrap();
    let loaded = face.load(gid, TT_FLAGS).unwrap();
    assert!(loaded.outline && loaded.points > 0);
    let segments = face.outline().unwrap();
    assert!(matches!(segments.first(), Some(crate::Segment::Move(_))));
    let bitmap = face.render_mono(2048).unwrap();
    assert!(bitmap.width > 0 && bitmap.rows > 0);
    assert_eq!(bitmap.bits.len(), (bitmap.pitch * bitmap.rows) as usize);
    // After rasterizing, the slot has no outline.
    assert_eq!(face.outline().unwrap_err().kind, ErrorKind::Usage);
    let err = face.load(face.num_glyphs() + 5, TT_FLAGS).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Load);
    assert_eq!(err.code, 0x06, "Invalid_Argument");
}

/// LLP64: the boundary of `request_overflows_long` is the first size where `size·resolution + 36`
/// does not fit 32 bits; there and above, FreeType with a 64-bit `FT_Long` answers
/// `Invalid_Pixel_Size` for all Liberation fonts and fixtures — the same answer the facade gives
/// on LLP64 without FreeType (CI windows: the case `big-size-600` of `golden.txt`).
#[test]
fn llp64_size_request_boundary() {
    // 3 579 139·600 + 36 = 2 147 483 436 ≤ 2³¹ − 1; 3 579 140·600 + 36 > 2³¹ − 1.
    assert!(!crate::request_overflows_long(
        3_579_139, 3_579_139, 600, 600
    ));
    assert!(crate::request_overflows_long(
        3_579_140, 3_579_140, 600, 600
    ));
    assert!(crate::request_overflows_long(64, 3_579_140, 0, 600));
    assert!(!crate::request_overflows_long(0, 0, 0, 0));
    assert!(!crate::request_overflows_long(0, 29_826_161, 0, 0));
    assert!(
        crate::request_overflows_long(0, 29_826_162, 0, 0),
        "resolution 72"
    );
    let lib = Library::new(&Limits::default()).unwrap();
    let mut fonts: Vec<Arc<[u8]>> = LIBERATION.iter().map(|n| liberation(n)).collect();
    for entry in fs::read_dir(fixture_dir()).unwrap() {
        fonts.push(fs::read(entry.unwrap().path()).unwrap().into());
    }
    let mut opened = 0;
    for bytes in fonts {
        let Ok(mut face) = Face::new(&lib, bytes) else {
            continue;
        };
        opened += 1;
        for (size, res) in [
            (3_579_139, 600),
            (3_579_140, 600),
            (100_000 * 64, 600),
            (29_826_162, 72),
            (i64::from(i32::MAX), 1),
        ] {
            let err = face.set_size(size, size, res, res).unwrap_err();
            assert_eq!(
                (err.kind, err.code),
                (ErrorKind::Load, crate::INVALID_PIXEL_SIZE)
            );
        }
    }
    assert!(opened > 12);
}

/// Lookups on a face under a memory budget: FreeType loads the `post` names of a TrueType at the
/// first name lookup. A budget above the peak of opening the face but below the memory after the
/// lookup — `Limit`, not 'no glyph'.
#[test]
fn lookups_report_memory_limit() {
    let font = liberation("LiberationSans-Regular");
    let lib = Library::new(&Limits::default()).unwrap();
    let mut face = Face::new(&lib, font.clone()).unwrap();
    let opened = lib.peak();
    let gid = face.name_index("A").unwrap();
    assert_ne!(gid, 0);
    let named = lib.memory();
    assert!(
        named > opened,
        "post names load on lookup: {opened} → {named}"
    );
    drop(face);
    drop(lib);
    let limited = Limits {
        memory: (opened + named) / 2,
        ..Limits::default()
    };
    for lookup in [
        (|f: &mut Face<'_>| f.name_index("A").map(|_| ())) as fn(&mut Face<'_>) -> _,
        |f: &mut Face<'_>| f.glyph_name(36).map(|_| ()),
    ] {
        let lib = Library::new(&limited).unwrap();
        let mut face = Face::new(&lib, font.clone()).unwrap();
        let err = lookup(&mut face).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    }
}

/// The memory budget: a refusal even once per call — `Limit`; the count of live bytes and of the
/// peak.
#[test]
fn memory_budget() {
    let lib = Library::new(&Limits::default()).unwrap();
    let base = lib.memory();
    assert!(base > 0 && lib.peak() >= base);
    {
        let face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
        assert!(lib.memory() > base);
        drop(face);
    }
    assert_eq!(lib.memory(), base, "the face returned all memory");

    for budget in [16 << 10, 64 << 10, 200 << 10] {
        let lib = match Library::new(&Limits {
            memory: budget,
            ..Limits::default()
        }) {
            Ok(lib) => lib,
            Err(e) => {
                assert_eq!(e.kind, ErrorKind::Limit, "{budget}");
                continue;
            }
        };
        let err = Face::new(&lib, liberation("LiberationSans-Regular"))
            .and_then(|mut f| {
                f.set_size(700 * 64, 700 * 64, 600, 600)?;
                let gid = f.char_index(u32::from('W'))?;
                f.load(gid, TT_FLAGS)?;
                f.render_mono(2048).map(|_| ())
            })
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{budget}: {err}");
        assert!(lib.peak() <= budget, "{budget}: peak {}", lib.peak());
    }
}

/// `matrix_multiply` and `mul_fix` are FreeType functions.
#[test]
fn fixed_point_functions() {
    assert_eq!(crate::mul_fix(0x10000, 0x10000), 0x10000);
    assert_eq!(crate::mul_fix(3, 0x8000), 2);
    assert_eq!(crate::mul_fix(-3, 0x8000), -2);
    let m = crate::matrix_multiply([0x20000, 0, 0, 0x8000], [0x10000, 0x4000, 0, 0x10000]);
    assert_eq!(m, [0x20000, 0x8000, 0, 0x8000]);
}
