//! gs rules that can be switched off to check the rollbacks (A2 of brief S1-20).
//!
//! The gs rules are always on; gs errors (O1–O11 of brief S1-30, O12 of brief S1-40, O13 of brief
//! S1-49) are the `gs_*` fields: in normal operation off ([`Rules::ENGINE`], per the standard), in
//! gs mode on ([`Rules::GS`]). Tests switch off one rule at a time and make sure at least one case
//! without gs breaks (the rollback table).

/// The `research/27` rule set. Each field is 'the rule applies'.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// The group alpha `⌊65535·α + ½⌋ ≫ 8` (§3.2); fallback — as for an object.
    pub group_alpha: bool,
    /// Blending in complemented values (§2.1); fallback — by colourant.
    pub complement: bool,
    /// `D`, `M`, `U` with +128 and `L` in 16.16 (§3.1); fallback — exact division and `f64` with
    /// the fraction dropped (exact division with rounding equals `D(t + 128)`).
    pub rounding: bool,
    /// The gs rule: non-separable modes by the integer arithmetic of `research/27` §5.3 and §16.4;
    /// off — ISO 32000-2 §11.3.5.3 in `f64` (S1-50 C8), with the count
    /// [`crate::Work::luminosity_differs`]. Off in [`Rules::ENGINE`] (S1-50 C8b).
    pub luminosity_int: bool,
    /// K and spot colourants in non-separable modes — from the source or backdrop (§5.3); fallback
    /// — the other way round.
    pub k_rule: bool,
    /// A spot colourant is Normal in six modes (§5.4); fallback — by the mode.
    pub spot_normal: bool,
    /// In a knockout spot colourants blend in all modes (§6.5); fallback — by §4.
    pub knockout_spots: bool,
    /// The own Normal formula in a non-isolated knockout group (§6.5); fallback — §4.
    pub knockout_normal: bool,
    /// Decomposition of a non-isolated group (§6.3); fallback — without it.
    pub decompose: bool,
    /// `/BC`: inside the mask box ⌊⌋, outside — 16-bit rounding (§8.2, §8.4); fallback — one ⌊⌋
    /// rule.
    pub bc_quant: bool,
    /// Luminosity: gray onto black by alpha (§8.4); fallback — gray only.
    pub luminosity_over_black: bool,
    /// Overprint with a non-Normal mode — in a temporary group, the backdrop twice (§9.3); fallback
    /// — straight `CompatibleOverprint` (the device and scene model policy).
    pub overprint_group: bool,
    /// `CompatibleOverprint`, step 4: non-drawn channels are scaled (§9.2); fallback — leave alone.
    pub overprint_scale: bool,
    /// A lazy backdrop (R12 of the brief); fallback — a full copy on opening a group.
    pub lazy: bool,
    /// The fast path in colourant terms (§6.3); fallback — in complemented terms.
    pub fast_path: bool,
    /// 16 bits: `U′` of the fast path under a mask (§19.7) and of non-Normal knockout (§19.8);
    /// fallback — `U₁₆`. Does not apply at 8 bits.
    pub union_prime: bool,
    /// 16 bits: ⌊e(a_b)/2⌋ in the blending step m (§19.3); fallback — ⌊a_b/2⌋.
    pub mstep_stretch: bool,
    /// 16 bits: `/TR` interpolation on 257 nodes (§19.9); fallback — T[⌊m/256⌋].
    pub tr_interp: bool,
    /// 16 bits: overprint in a knockout group — marking §19.8 non-Normal relative to BD (`U′`, the
    /// step m by ⌊a_BD/2⌋ for all channels, β of `CompatibleOverprint`: ŝ for drawn ones, b̂ for
    /// the rest; without step 4 of §9.2) — measurement S1-30, step 6 (`measurements.md`); fallback
    /// — §9.2 relative to BD, as at 8 bits.
    pub knockout_overprint16: bool,
    /// 16 bits: an object in a graphics state with a soft mask without a mask buffer — an implicit
    /// group (`research/27` §21.6; the image's own mask does not set the state): marking in a
    /// knockout group — by the general rule of §19.5 relative to BD, and the plane a_g of a
    /// non-knockout group — `U₁₆` (measurements S1-30 N3 and M6, `measurements.md`); fallback — the
    /// formulas of §19.8 and §19.5 item 4. Accumulating a_g in a knockout group is error O6.
    pub after_mask: bool,
    /// gs error O1: a gray buffer without spot colourants replaces the pixel when the backdrop
    /// alpha is `MAX` (§19.5).
    pub gs_gray_buffer: bool,
    /// gs error O2: a mask outside the box — the 8-bit formula on 16-bit numbers (§19.9).
    pub gs_mask_outside: bool,
    /// gs error O3: `/Matte` divides unsigned (§19.13).
    pub gs_matte: bool,
    /// gs error O4: overprint scales only the channels up to the last drawn one (§19.12).
    pub gs_overprint_last: bool,
    /// gs error O5: the parent's shape is 'or' (§19.7; fractional shapes — measurement S1-30).
    pub gs_parent_shape: bool,
    /// gs error O6: after a mask (`after_mask`) the plane a_g of a knockout group accumulates
    /// `U₁₆(a_g, aₛ)` (measurement S1-30, N3); by the standard — aₛ (ISO 32000-1 §11.4.6, §11.4.8).
    pub gs_after_mask_ko: bool,
    /// gs error O7: skipping a group pixel under a mask with a knockout parent writes π into the
    /// parent's alpha (§6.5 item 4; measurement S1-30, N4); by the standard the pixel does not
    /// change (ISO 32000-1 §11.4.6, NOTE 5).
    pub gs_mask_skip: bool,
    /// gs error O8: a text `TK` group with `op` is composed onto the parent in
    /// `CompatibleOverprint` mode with the drawn set of the last marking (`research/27` §21.2,
    /// [`crate::Stack::pop_text_group`]); by the standard — Normal, alpha 1 (ISO 32000-1 §9.3.8).
    pub gs_text_co: bool,
    /// gs error O9: a painting operation of a Type 3 glyph procedure without a cache with `op` goes
    /// into a nested `CompatibleOverprint` group (§21.2; ISO §11.7.4.3–4 — direct marking). Decided
    /// by the caller (`ifpdf-render`); composing onto a knockout parent —
    /// [`crate::Stack::pop_glyph_group`].
    pub gs_glyph_group: bool,
    /// gs error O10: in a `TK` group the overprint of a text stroke follows `op`, not `OP` (§21.2;
    /// ISO Table 58). Decided by the caller.
    pub gs_text_stroke_op: bool,
    /// gs error O11: the opacity of the temporary group of a stroke (a state mask; overprint with a
    /// non-Normal mode) is `ca`, not `CA` (§21.7; ISO Table 58, §11.6.4.4). Decided by the caller.
    pub gs_stroke_ca: bool,
    /// gs error O12: an image group with `op` and its own `/SMask` (brief S1-40, R1) is composed
    /// onto a non-knockout parent in `CompatibleOverprint` mode
    /// ([`crate::Stack::pop_image_group`]): non-drawn channels do not change, alpha ← U(α_P, α_G)
    /// (`research/27` §21.2 item 4; measurement S1-40, `case1_trans_*`); by the standard — an
    /// elementary object with overprint: the 'colourant × alpha' of non-drawn channels is preserved
    /// (ISO 32000-1 §11.3.6, §11.7.4.2). They differ only at 0 < α_P < 1.
    pub gs_image_co: bool,
    /// gs error O13 (brief S1-49, part 1): SoftLight at 16 bits — the formula of `research/27`
    /// §16.4 (branch s < 32768 — its own integer rounding, branch s ≥ 32768 — the 8-bit T by the
    /// high byte b); by the standard — ISO 32000-1 §11.3.5, Table 136, in `f64` for all s. Does not
    /// apply at 8 bits: there gs and the standard differ by less than one unit.
    pub gs_softlight16: bool,
    /// A pixel of shape 1 and opacity 0 of an isolated group closed into a knockout group at an
    /// alpha other than 1: gs leaves the pixel as it was; by ISO 32000-2 §11.4.6 it knocks out to
    /// the initial backdrop (S1-295 item 11; the count — [`crate::Work::ko_iso_zero`]).
    pub gs_ko_iso_zero: bool,
    /// A soft mask of the graphics state first used at a deeper `q` level than the one of its `gs`:
    /// gs drops it at the `Q` that closes that level, until a new `gs` (measurement S1-20, rule 2);
    /// by ISO 32000-2 §8.4.2 and §11.6.4.3 it stays in the state (S1-295 item 12). Applied by the
    /// caller, which holds the built masks.
    pub gs_mask_lost: bool,
}

impl Rules {
    /// All gs rules.
    pub const GS: Rules = Rules {
        group_alpha: true,
        complement: true,
        rounding: true,
        luminosity_int: true,
        k_rule: true,
        spot_normal: true,
        knockout_spots: true,
        knockout_normal: true,
        decompose: true,
        bc_quant: true,
        luminosity_over_black: true,
        overprint_group: true,
        overprint_scale: true,
        lazy: true,
        fast_path: true,
        union_prime: true,
        mstep_stretch: true,
        tr_interp: true,
        knockout_overprint16: true,
        after_mask: true,
        gs_gray_buffer: true,
        gs_mask_outside: true,
        gs_matte: true,
        gs_overprint_last: true,
        gs_parent_shape: true,
        gs_after_mask_ko: true,
        gs_mask_skip: true,
        gs_text_co: true,
        gs_glyph_group: true,
        gs_text_stroke_op: true,
        gs_stroke_ca: true,
        gs_image_co: true,
        gs_softlight16: true,
        gs_ko_iso_zero: true,
        gs_mask_lost: true,
    };

    /// Work (brief S1-30, R4): [`Rules::GS`] without gs errors O1–O13 — those by the standard.
    /// Non-separable modes by ISO 32000-2 §11.3.5.3 (`luminosity_int` off, S1-50 C8b). At 8
    /// bits O1–O7 and O13 do not apply; O8–O12 apply at both depths (measurement S1-30, the §21
    /// cases on `tiffsep` in `crates/ifpdf-render/tests/transparency.tsv`, Russian names; O12 —
    /// measurement S1-40).
    pub const ENGINE: Rules = Rules {
        gs_gray_buffer: false,
        gs_mask_outside: false,
        gs_matte: false,
        gs_overprint_last: false,
        gs_parent_shape: false,
        gs_after_mask_ko: false,
        gs_mask_skip: false,
        gs_text_co: false,
        gs_glyph_group: false,
        gs_text_stroke_op: false,
        gs_stroke_ca: false,
        gs_image_co: false,
        gs_softlight16: false,
        gs_ko_iso_zero: false,
        gs_mask_lost: false,
        luminosity_int: false,
        ..Rules::GS
    };
}
