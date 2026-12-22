//! Glyph loading by FAPI (research/25 §5), the bitmap (§6.3, §7) and the outline (§8).

use ifpdf_freetype::{ErrorKind, Face, LoadFlags, Loaded, Segment};

use crate::program::Format;
use crate::scale::{self, Scaled};
use crate::{Refusal, Seg};

/// Flags of §5.1; a simple TrueType also gets `NO_AUTOHINT` (brief, Z1: gs's incremental feed does
/// not read `loca`). For CIDFontType2, gs autohints TrueType without bytecode, like a face from
/// memory (measurement 2026-11-28, `measurements.md`): the §5.1 flags as they are.
pub(crate) fn flags(format: Format, cid: bool, cff2: bool) -> LoadFlags {
    match format {
        Format::TrueType if cff2 => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_HINTING
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
        }
        Format::TrueType if cid => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
                | LoadFlags::PEDANTIC
        }
        Format::TrueType => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
                | LoadFlags::PEDANTIC
                | LoadFlags::NO_AUTOHINT
        }
        Format::Type1 | Format::Cff => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_HINTING
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
        }
    }
}

/// `x_ppem = y_ppem` for the duration of `FT_Render_Glyph` (§6.3).
pub(crate) fn ppem(format: Format, cff2: bool) -> u16 {
    match format {
        Format::TrueType if cff2 => 1000,
        Format::TrueType => 2048,
        Format::Type1 | Format::Cff => 1000,
    }
}

/// Errors after which gs retries the load without hinting (§5.2): `Invalid_Argument`,
/// `Invalid_Glyph_Index`, `DEF_In_Glyf_Bytecode`, `Invalid_Opcode`…`Too_Many_Instruction_Defs`
/// (`Invalid_Reference` included).
pub(crate) fn retries(code: i32) -> bool {
    matches!(code, 0x06 | 0x10 | 0x9C | 0x80..=0x8D)
}

fn limit(e: &ifpdf_freetype::Error) -> Option<Refusal> {
    (e.kind == ErrorKind::Limit).then_some(Refusal::Limit {
        what: "freetype",
        limit: 0,
    })
}

/// A refusal on LLP64 (`FT_Long` is 32 bits, Windows): FreeType would diverge from the 64-bit one
/// (diff review S1-18; a page is never silently drawn differently from Linux and macOS).
pub(crate) fn llp64_refusal() -> Refusal {
    Refusal::Limit {
        what: "llp64",
        limit: 1 << 31,
    }
}

/// A glyph check on LLP64 before loading, at the face's `scaled` size with `upem`
/// ([`scale::llp64_overflow`]). The glyph box comes from a `NO_SCALE` load, not from the face's
/// `FontBBox` (review S1-18, N2: the box can be zero, with an outline beyond 2³¹ while the estimate
/// is silent). With `bits` ≠ 32 FreeType is not called.
pub(crate) struct Llp64 {
    pub bits: u32,
    pub scaled: Scaled,
    pub upem: u16,
}

/// Box probe: program units without scale and without the `FT_Set_Transform` matrix, without
/// hinting and bytecode. For a 'tricky' TrueType hinting is turned off only by the pair
/// `NO_HINTING` and `NO_AUTOHINT` (`tt_glyph_load`, `src/truetype/ttdriver.c` 2.15.0).
const PROBE: LoadFlags = LoadFlags::NO_SCALE
    .union(LoadFlags::IGNORE_TRANSFORM)
    .union(LoadFlags::NO_HINTING)
    .union(LoadFlags::NO_AUTOHINT)
    .union(LoadFlags::NO_BITMAP);

/// The largest absolute value of the box, the offset and the load metrics.
fn extent(l: &Loaded) -> i64 {
    let m = &l.metrics;
    l.cbox
        .iter()
        .chain(&l.advance)
        .chain(&[
            m.width,
            m.height,
            m.hori_bearing_x,
            m.hori_bearing_y,
            m.hori_advance,
            m.vert_bearing_x,
            m.vert_bearing_y,
            m.vert_advance,
        ])
        .map(|v| v.saturating_abs())
        .max()
        .unwrap_or(0)
}

impl Llp64 {
    /// `true` — glyph `gid` was checked (or `FT_Long` is 64 bits); `false` — the probe did not
    /// load, the glyph was not checked: its real load is a refusal ([`accept`]).
    fn check(&self, face: &mut Face<'_>, gid: u32) -> Result<bool, Refusal> {
        if self.bits != 32 {
            return Ok(true);
        }
        match face.load(gid, PROBE) {
            Ok(probe) if scale::llp64_overflow(&self.scaled, self.upem, extent(&probe)) => {
                Err(llp64_refusal())
            }
            Ok(_) => Ok(true),
            Err(e) => limit(&e).map_or(Ok(false), Err),
        }
    }
}

fn check(llp64: Option<&Llp64>, face: &mut Face<'_>, gid: u32) -> Result<bool, Refusal> {
    llp64.map_or(Ok(true), |g| g.check(face, gid))
}

/// The load succeeded: a glyph without a checked box on LLP64 is a refusal.
fn accept(checked: bool, loaded: Loaded) -> Result<Option<Loaded>, Refusal> {
    if checked {
        Ok(Some(loaded))
    } else {
        Err(llp64_refusal())
    }
}

/// Load of §5.2: an error from the list — clear tricky (`untricked`), retry without hinting; any
/// other — glyph 0. `None` — it did not load, nor did glyph 0 (nothing to draw). `llp64` — the
/// LLP64 check of every loaded glyph ([`Llp64`]).
pub(crate) fn load(
    face: &mut Face<'_>,
    gid: u32,
    flags: LoadFlags,
    untricked: &mut bool,
    llp64: Option<&Llp64>,
) -> Result<Option<Loaded>, Refusal> {
    let checked = check(llp64, face, gid)?;
    let first = match face.load(gid, flags) {
        Ok(loaded) => return accept(checked, loaded),
        Err(e) => e,
    };
    if let Some(r) = limit(&first) {
        return Err(r);
    }
    if first.kind == ErrorKind::Load && retries(first.code) {
        if face.is_tricky() {
            face.untrick();
            *untricked = true;
        }
        match face.load(gid, flags | LoadFlags::NO_HINTING) {
            Ok(loaded) => return accept(checked, loaded),
            Err(e) => {
                if let Some(r) = limit(&e) {
                    return Err(r);
                }
            }
        }
    }
    if gid == 0 {
        return Ok(None);
    }
    let checked = check(llp64, face, 0)?;
    match face.load(0, flags) {
        Ok(loaded) => accept(checked, loaded),
        Err(e) => match limit(&e) {
            Some(r) => Err(r),
            None => Ok(None),
        },
    }
}

/// Outline of §8 from an integer origin: 26.6 → 24.8 (× 4), y axis down; a quadratic curve → a
/// cubic one with gs's error ⌊P0⌋ (item 4); a curve and a segment into the current point are
/// skipped.
pub(crate) fn outline(segments: &[Segment]) -> Vec<Seg> {
    let fix = |p: [i64; 2]| [4 * p[0], -4 * p[1]];
    let mut out = Vec::with_capacity(segments.len());
    let mut cur = [0i64; 2];
    for seg in segments {
        match *seg {
            Segment::Move(p) => {
                out.push(Seg::Move(fix(p)));
                cur = p;
            }
            Segment::Line(p) => {
                if p != cur {
                    out.push(Seg::Line(fix(p)));
                }
                cur = p;
            }
            Segment::Conic(c, p3) => {
                if c == cur && p3 == cur {
                    continue;
                }
                // The y axis up: C1 = trunc(256·(⌊P0⌋ + 2C)/3), C2 = trunc(256·(P3 + 2C)/3).
                let one = |p0: i64, c: i64| (256 * p0.div_euclid(64) + 8 * c) / 3;
                let two = |p3: i64, c: i64| (4 * p3 + 8 * c) / 3;
                let c1 = [one(cur[0], c[0]), one(cur[1], c[1])];
                let c2 = [two(p3[0], c[0]), two(p3[1], c[1])];
                let down = |q: [i64; 2]| [q[0], -q[1]];
                out.push(Seg::Cubic(down(c1), down(c2), fix(p3)));
                cur = p3;
            }
            Segment::Cubic(c1, c2, p3) => {
                out.push(Seg::Cubic(fix(c1), fix(c2), fix(p3)));
                cur = p3;
            }
        }
    }
    out
}
