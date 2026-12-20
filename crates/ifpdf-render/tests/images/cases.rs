//! The A3 cases of S1-17: the table of `research/24` §9 (pages by the description 'How to read')
//! and the families with a seed (`families.rs`).
#![allow(dead_code)]

#[path = "decoders.rs"]
mod decoders;
#[path = "families.rs"]
mod families;

use super::common::{Pdf, fmt, stream};

/// The expectation of the normal mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expect {
    /// 'Matched' with gs.
    Match,
    /// Kind G: refused ('Ilya') before S1-263 P5, drawn since; the normal mode and the 'draft' —
    /// 'matched'.
    Repair,
    /// An `R7+` image kind left out with its record since S1-263 P5 (the ruling on its step 4
    /// stop, option A): a gap where gs draws, named in its `result.md`. The file holds the own
    /// hash; the render keeps a record, and the gs reference differs from the own.
    LeftOut,
    /// `NotReady` with a task label.
    NotReady(&'static str),
    /// By the standard where gs contradicts it (decision of 2026-11-29 'the standard is stronger
    /// than gs'; as `Expect::StandardAs` of `tests/color.rs`): the own raster and
    /// `pdf.by_standard`; the gs reference of the page differs from the own (a known discrepancy),
    /// the gs reference on the twin [`Case::gs_pdf`] matches byte for byte. The row — a clause of
    /// ISO 32000-1.
    StandardAs(&'static str),
}

pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub ppis: Vec<u32>,
    pub expect: Expect,
    /// There is `/Interpolate`: the own raster is additionally compared by the 'smooth colour'
    /// class (R14).
    pub smooth: bool,
    /// JPX `colr` 16 (R11): on `tiffsep` — 'rounding', on `psdcmyk16` — 'discrepancy' with
    /// `real_maxd` ≤ 257; the file holds the own hash with the prefix `close:`.
    pub close: bool,
    /// A seed case `PDFE_RENDER_SEED` ('G-seed…'): only comparison with gs, no rows in the file
    /// (diff review of part 3, item 8).
    pub gs_only: bool,
    /// An equivalent input for gs (decision of 2026-11-29 'the standard is stronger than gs'):
    /// where gs contradicts the standard, gs draws a file on which the standard and gs give the
    /// same — the own raster of the original input is compared with its reference byte for byte.
    pub gs_pdf: Option<Vec<u8>>,
    /// The reason why there is no equivalent input: the case is drawn by the standard, gs may
    /// differ — then the file holds the own hash with the prefix `std:`; the standard is checked by
    /// the crates' tests (`measurements.md`, 'Rules by the gs measurement against the standard').
    pub standard: Option<&'static str>,
}

/// Resolutions of pages up to 100 × 100 pt (brief A3).
pub const PPIS: [u32; 4] = [72, 150, 300, 600];

/// `Spot1` (`research/24` §9, 'How to read').
pub const SPOT1: &str = "[/Separation /Spot1 /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                         /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>]";

/// DeviceN [Cyan Spot1] with a Type 4 function `{pop pop 0 0 0 0}` (object 7).
pub const DEVICEN: &str = "[/DeviceN [/Cyan /Spot1] /DeviceCMYK 7 0 R]";

/// A page with one image: `q <cm> cm /Im0 Do Q` after `pre`.
#[derive(Clone, Debug)]
pub struct Page {
    pub mb: String,
    pub pre: String,
    pub cm: String,
    /// The image dictionary keys (without `/Type /XObject /Subtype /Image`).
    pub dict: String,
    pub data: Vec<u8>,
    /// The `/Mask` stream (object 6): the dictionary and the data.
    pub mask: Option<(String, Vec<u8>)>,
    /// An inline image instead of an XObject.
    pub inline: bool,
    /// Own objects from number 8.
    pub extra: Vec<Vec<u8>>,
    /// The `Do` calls (for bombs and families — more than one).
    pub draws: usize,
    /// The operators after drawing (not for an inline one).
    pub post: String,
}

pub fn page(mb: &str, cm: &str, dict: &str, data: &[u8]) -> Page {
    Page {
        mb: mb.into(),
        pre: String::new(),
        cm: cm.into(),
        dict: dict.into(),
        data: data.to_vec(),
        mask: None,
        inline: false,
        extra: Vec::new(),
        draws: 1,
        post: String::new(),
    }
}

impl Page {
    pub fn pre(mut self, pre: &str) -> Page {
        self.pre = pre.into();
        self
    }

    pub fn mask(mut self, dict: &str, data: &[u8]) -> Page {
        self.mask = Some((dict.into(), data.to_vec()));
        self
    }

    pub fn post(mut self, post: &str) -> Page {
        self.post = post.into();
        self
    }

    pub fn inline(mut self) -> Page {
        self.inline = true;
        self
    }

    pub fn extra(mut self, body: Vec<u8>) -> Page {
        self.extra.push(body);
        self
    }

    pub fn pdf(&self) -> Vec<u8> {
        let (w, h) = self.mb.split_once('×').expect("MB W×H");
        let media = format!("0 0 {w} {h}");
        let body = if self.inline {
            let mut content = format!("{} q {} cm BI {} ID ", self.pre, self.cm, self.dict)
                .trim_start()
                .as_bytes()
                .to_vec();
            content.extend_from_slice(&self.data);
            content.extend_from_slice(b"\nEI Q");
            content
        } else {
            let draw = format!(" q {} cm /Im0 Do Q", self.cm).repeat(self.draws);
            format!("{}{draw} {}", self.pre, self.post)
                .trim()
                .as_bytes()
                .to_vec()
        };
        let mut pdf = Pdf::new(&media, "");
        pdf.content = body;
        pdf.resources = format!(
            "/XObject << /Im0 5 0 R >> /ExtGState << /OP << /op true /OP true /OPM 1 >> \
             /OP0 << /op true /OP true /OPM 0 >> >> /ColorSpace << /Spot1 {SPOT1} /DN {DEVICEN} >>"
        );
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Image {}", self.dict),
            &self.data,
        ));
        pdf.objects.push(match &self.mask {
            Some((dict, data)) => stream(&format!("/Type /XObject /Subtype /Image {dict}"), data),
            None => b"null".to_vec(),
        });
        pdf.objects.push(stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{pop pop 0 0 0 0}",
        ));
        pdf.objects.extend(self.extra.iter().cloned());
        pdf.bytes()
    }
}

/// Bytes from hex separated by a space and '/'.
pub fn h(text: &str) -> Vec<u8> {
    text.split([' ', '/'])
        .filter(|t| !t.is_empty())
        .flat_map(|t| {
            (0..t.len())
                .step_by(2)
                .map(move |i| u8::from_str_radix(&t[i..i + 2], 16).unwrap())
        })
        .collect()
}

/// The bits of rows '010/101/010' — by bytes with row alignment.
pub fn bits(rows: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for row in rows.split('/') {
        let bits: Vec<u8> = row.bytes().map(|b| b - b'0').collect();
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &b) in chunk.iter().enumerate() {
                byte |= b << (7 - i);
            }
            out.push(byte);
        }
    }
    out
}

/// Packing of the `values` samples by `bpc` bits with rows of width `w` (row alignment).
pub fn pack(values: &[u32], bpc: u32, w: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for row in values.chunks(w.max(1)) {
        let mut acc: u64 = 0;
        let mut n = 0u32;
        for &v in row {
            let max = if bpc >= 32 {
                u32::MAX
            } else {
                (1u32 << bpc) - 1
            };
            acc = (acc << bpc) | u64::from(v & max);
            n += bpc;
            while n >= 8 {
                out.push((acc >> (n - 8)) as u8);
                n -= 8;
            }
        }
        if n > 0 {
            out.push((acc << (8 - n)) as u8);
        }
    }
    out
}

/// cm rotation `deg`° scale `s`, shift (tx ty).
pub fn rot(deg: f64, s: f64, tx: f64, ty: f64) -> String {
    let (sin, cos) = deg.to_radians().sin_cos();
    format!(
        "{} {} {} {} {} {}",
        fmt(s * cos),
        fmt(s * sin),
        fmt(-s * sin),
        fmt(s * cos),
        fmt(tx),
        fmt(ty)
    )
}

fn gray(w: u32, h: u32, bpc: u32) -> String {
    format!("/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent {bpc}")
}

fn cmyk(w: u32, h: u32, bpc: u32) -> String {
    format!("/Width {w} /Height {h} /ColorSpace /DeviceCMYK /BitsPerComponent {bpc}")
}

fn stencil(w: u32, h: u32) -> String {
    format!("/Width {w} /Height {h} /ImageMask true")
}

/// CMYK samples with K = `k` and C = M = Y = 0.
fn k_only(k: &[u8]) -> Vec<u8> {
    k.iter().flat_map(|&v| [0, 0, 0, v]).collect()
}

fn k16(k: &[u16]) -> Vec<u8> {
    k.iter()
        .flat_map(|&v| {
            let [a, b] = v.to_be_bytes();
            [0, 0, 0, 0, 0, 0, a, b]
        })
        .collect()
}

fn indexed(hival: u32, table: &str) -> String {
    format!("[/Indexed /DeviceCMYK {hival} <{table}>]")
}

const K1: &str = "0 0 0 1 k";
/// The 'by the standard' reason for `/Decode` with `/Interpolate` (I24–I27).
const STD_INTERP: &str =
    "/Decode у выхода фильтра: фильтр gs не перестановочен с /Decode, равносильного входа нет";
/// An R7+ kind (S1-17): left out with its record since S1-263 P5.
const R7: Expect = Expect::LeftOut;
/// The K index `0A 32 5A 82` (§9 X1).
const IDX: &str = "0000000A 00000032 0000005A 00000082";

struct Table(Vec<Case>);

impl Table {
    fn add(&mut self, name: &str, page: Page) -> &mut Case {
        self.push(name, page, Expect::Match)
    }

    fn push(&mut self, name: &str, page: Page, expect: Expect) -> &mut Case {
        self.push_at(name, page, expect, &PPIS)
    }

    fn push_at(&mut self, name: &str, page: Page, expect: Expect, ppis: &[u32]) -> &mut Case {
        let smooth = page.dict.contains("/Interpolate true");
        self.0.push(Case {
            name: format!("§9-{name}"),
            pdf: page.pdf(),
            ppis: ppis.to_vec(),
            expect,
            smooth,
            close: false,
            gs_only: false,
            gs_pdf: None,
            standard: None,
        });
        self.0.last_mut().unwrap()
    }

    /// A case at the resolutions `PPIS`, except `other`: at `other` — 'R7+', left out (for an
    /// `ImageMask` with `/Interpolate` at 2 < s < 4 — a 4w × 4h mask reduction, R9).
    fn split(&mut self, name: &str, page: Page, other: u32) {
        let rest: Vec<u32> = PPIS.iter().copied().filter(|&d| d != other).collect();
        self.push_at(name, page.clone(), Expect::Match, &rest);
        self.push_at(&format!("{name}@{other}"), page, R7, &[other]);
    }
}

/// The table of `research/24` §9 (without K1–K11 and K22–K26: the decoders — in family D).
pub fn table9() -> Vec<Case> {
    let mut t = Table(Vec::new());
    let g8 = |w, h| gray(w, h, 8);
    let c8 = |w, h| cmyk(w, h, 8);
    let sh = "2 0 0 1 0.5 0";
    // A — the boundary rule and DDA.
    t.add("A1", page("3×1", sh, &g8(2, 1), &h("40 C0")));
    t.add("A2", page("3×1", sh, &c8(2, 1), &k_only(&h("40 C0"))));
    t.add("A3", page("3×1", sh, &gray(2, 1, 16), &h("4000 C000")));
    t.add(
        "A4",
        page("3×1", sh, &cmyk(2, 1, 16), &k16(&[0x4000, 0xC000])),
    );
    t.add("A5", page("3×1", sh, &gray(2, 1, 1), &h("40")));
    t.add("A6", page("3×1", sh, &stencil(2, 1), &h("80")).pre(K1));
    t.add("A7", page("3×1", sh, &gray(2, 1, 4), &h("4C")));
    t.add(
        "A8",
        page(
            "3×1",
            sh,
            &format!(
                "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {}",
                indexed(3, IDX)
            ),
            &[1, 3],
        ),
    );
    t.add(
        "A9",
        page(
            "3×1",
            sh,
            &format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {SPOT1}"),
            &h("40 C0"),
        ),
    );
    t.add(
        "A10",
        page(
            "3×1",
            sh,
            &format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {DEVICEN}"),
            &h("40 00 C0 00"),
        ),
    );
    t.add(
        "A11",
        page("3×1", sh, &format!("{} /Mask [0 0]", g8(2, 1)), &h("40 C0")),
    );
    t.add("A12", page("1×3", "0 -2 1 0 0 2.5", &g8(2, 1), &h("40 C0")));
    t.add(
        "A13",
        page("1×3", "0 -2 1 0 0 2.5", &c8(2, 1), &k_only(&h("40 C0"))),
    );
    t.add(
        "A14",
        page(
            "1×3",
            "0 -2 1 0 0 2.5",
            &cmyk(2, 1, 16),
            &k16(&[0x4000, 0xC000]),
        ),
    );
    t.add("A15", page("1×3", "1 0 0 2 0 0.5", &g8(1, 2), &h("40 C0")));
    t.add(
        "A16",
        page("1×3", "1 0 0 2 0 0.5", &c8(1, 2), &k_only(&h("40 C0"))),
    );
    t.add("A17", page("1×3", "1 0 0 -2 0 2.5", &g8(1, 2), &h("40 C0")));
    t.add("A18", page("3×1", "-2 0 0 1 2.5 0", &g8(2, 1), &h("40 C0")));
    t.add(
        "A19",
        page("3×1", "-2 0 0 1 2.5 0", &c8(2, 1), &k_only(&h("40 C0"))),
    );
    t.add(
        "A20",
        page("5×1", "4 0 0 1 0.5 0", &g8(4, 1), &h("10 50 90 D0")),
    );
    t.add(
        "A21",
        page(
            "5×1",
            "4 0 0 1 0.5 0",
            &c8(4, 1),
            &k_only(&h("10 50 90 D0")),
        ),
    );
    t.add(
        "A22",
        page("2×1", "2 0 0 1 0 0", &g8(4, 1), &h("10 50 90 D0")),
    );
    t.add(
        "A23",
        page("2×1", "2 0 0 1 0 0", &c8(4, 1), &k_only(&h("10 50 90 D0"))),
    );
    t.add(
        "A24",
        page("2×1", "2 0 0 1 0 0", &g8(6, 1), &h("10 30 50 70 90 B0")),
    );
    t.add("A25", page("6×1", "6 0 0 1 0 0", &g8(2, 1), &h("40 C0")));
    t.add("A26", page("2×1", "2 0 0 1 0 0", &g8(3, 1), &h("20 80 E0")));
    t.add("A27", page("4×1", "4 0 0 1 0 0", &g8(3, 1), &h("20 80 E0")));
    t.add(
        "A28",
        page("4×1", "4 0 0 1 0 0", &c8(3, 1), &k_only(&h("20 80 E0"))),
    );
    t.add("A29", page("1×14", "1 0 0 2 0 0", &g8(1, 2), &h("40 C0")));
    t.add("A30", page("3×1", "1.4 0 0 1 0.3 0", &g8(1, 1), &h("00")));
    t.add("A31", page("2×1", "2 0 0 1 -0.5 0", &g8(2, 1), &h("40 C0")));
    t.add(
        "A32",
        page("3×1", "2.0078125 0 0 1 0.5 0", &g8(2, 1), &h("40 C0")),
    );
    // B — thin images and fitting.
    t.add(
        "B1",
        page("2×2", "0.4 0 0 0.4 0.1 0.1", &g8(1, 1), &h("00")),
    );
    t.add(
        "B2",
        page("2×2", "0.4 0 0 0.4 0.1 0.1", &g8(2, 1), &h("00 00")),
    );
    t.add(
        "B3",
        page("2×2", "0.3 0 0 0.3 0.6 0.6", &stencil(1, 1), &bits("0")).pre(K1),
    );
    t.add(
        "B4",
        page("3×4", "0.2 0 0 4 1.7 0", &stencil(1, 4), &bits("0/0/0/0")).pre(K1),
    );
    t.add(
        "B5",
        page("3×4", "0.2 0 0 4 1.7 0", &g8(1, 4), &h("00 00 00 00")),
    );
    t.add(
        "B6",
        page(
            "3×4",
            "0.2 0 0 4 1.7 0",
            &stencil(2, 4),
            &bits("00/00/00/00"),
        )
        .pre(K1),
    );
    t.add(
        "B7",
        page("3×3", "1.2 0 0 1.2 0.6 0.6", &stencil(1, 1), &bits("0")).pre(K1),
    );
    t.add(
        "B8",
        page("3×3", "1.2 0 0 1.2 0.6 0.6", &g8(1, 1), &h("00")),
    );
    t.add(
        "B9",
        page("4×3", "4 0 0 0.1 0 1.45", &stencil(4, 1), &bits("0000")).pre(K1),
    );
    t.add(
        "B10",
        page("4×3", "4 0 0 0.1 0 1.45", &g8(4, 1), &h("00 00 00 00")),
    );
    t.add(
        "B11",
        page(
            "3×3",
            "3 0 0 3 -0.5 -0.5",
            &stencil(3, 3),
            &bits("000/000/000"),
        )
        .pre(K1),
    );
    t.add(
        "B12",
        page("3×2", "0 0.3 -0.3 0 1.9 0.6", &stencil(1, 1), &bits("0")).pre(K1),
    );
    t.add(
        "B13",
        page("4×4", "0.2 0 0 4 1.85 0", &stencil(1, 4), &bits("0/0/0/0")).pre(K1),
    );
    t.add(
        "B14",
        page(
            "4×4",
            "0.2 0 0 4 1.85 0",
            &format!("{} /Mask 6 0 R", g8(1, 4)),
            &h("00 00 00 00"),
        )
        .mask(&stencil(1, 4), &bits("0/0/0/0")),
    );
    // R — rotations and slant.
    let r = h("20 60 A0 E0");
    t.add("R1", page("2×2", "0 2 -2 0 2 0", &g8(2, 2), &r));
    t.add("R2", page("2×2", "-2 0 0 -2 2 2", &g8(2, 2), &r));
    t.add("R3", page("2×2", "0 -2 2 0 0 2", &g8(2, 2), &r));
    t.add("R4", page("3×3", &rot(0.001, 2.0, 0.5, 0.5), &g8(2, 2), &r));
    t.add("R5", page("3×3", &rot(1.0, 2.0, 0.5, 0.5), &g8(2, 2), &r));
    t.add("R6", page("4×4", &rot(30.0, 2.0, 1.5, 0.2), &g8(2, 2), &r));
    t.add(
        "R7",
        page("4×3", &rot(45.0, 2.0, 2.0, 0.0), &c8(2, 2), &k_only(&r)),
    );
    t.add("R8", page("3×2", "2 0 1 2 0 0", &g8(2, 2), &r));
    t.add(
        "R9",
        page(
            "3×1",
            "2 0 0.5 1 0.5 0",
            &cmyk(2, 1, 16),
            &k16(&[0x4000, 0xC000]),
        ),
    );
    t.add(
        "R10",
        page(
            "4×4",
            &rot(30.0, 3.0, 1.5, 0.0),
            &stencil(3, 3),
            &bits("010/101/010"),
        )
        .pre(K1),
    );
    t.add(
        "R11",
        page("2×2", &rot(89.999, 2.0, 2.0, 0.0), &g8(2, 2), &r),
    );
    t.add("R12", page("2×2", "0 2 2 0 0 0", &g8(2, 2), &r));
    // V — values.
    let one = "1 0 0 1 0 0";
    t.add("V1", page("1×1", one, &g8(1, 1), &h("80")));
    t.add(
        "V2",
        page("1×1", one, &format!("{} /Decode [1 0]", g8(1, 1)), &h("40")),
    );
    t.add(
        "V3",
        page(
            "1×1",
            one,
            &format!("{} /Decode [0.2 0.8]", g8(1, 1)),
            &h("80"),
        ),
    );
    // A value outside the range — the nearest allowed (ISO 32000-1 §8.9.5.2): V4 f = −0.1 → 0, V5 f
    // = 1.05 → 1; gs wraps around (K 19, F3). Equivalent — the same sample without /Decode.
    t.add(
        "V4",
        page(
            "1×1",
            one,
            &format!("{} /Decode [-0.1 0.9]", g8(1, 1)),
            &h("00"),
        ),
    )
    .gs_pdf = Some(page("1×1", one, &g8(1, 1), &h("00")).pdf());
    t.add(
        "V5",
        page(
            "1×1",
            one,
            &format!("{} /Decode [0 1.05]", g8(1, 1)),
            &h("FF"),
        ),
    )
    .gs_pdf = Some(page("1×1", one, &g8(1, 1), &h("FF")).pdf());
    let d4 = |lo: &str, hi: &str| format!("/Decode [{}]", format!("{lo} {hi} ").repeat(4).trim());
    t.add(
        "V6",
        page(
            "1×1",
            one,
            &format!("{} {}", c8(1, 1), d4("0.25", "1.25")),
            &k_only(&h("0C")),
        ),
    );
    // V7: K = 0.25 + 248/255 → 1 (§8.9.5.2); equivalent — the pair K [1 1] (the type 'arbitrary' —
    // by components 0 and 1, as for the original).
    t.add(
        "V7",
        page(
            "1×1",
            one,
            &format!("{} {}", c8(1, 1), d4("0.25", "1.25")),
            &k_only(&h("F8")),
        ),
    )
    .gs_pdf = Some(
        page(
            "1×1",
            one,
            &format!("{} /Decode [0.25 1.25 0.25 1.25 0.25 1.25 1 1]", c8(1, 1)),
            &k_only(&h("F8")),
        )
        .pdf(),
    );
    t.add(
        "V8",
        page(
            "1×1",
            one,
            &format!("{} {}", c8(1, 1), d4("0", "0.5")),
            &k_only(&h("FF")),
        ),
    );
    t.add("V9", page("1×1", one, &c8(1, 1), &k_only(&h("80"))));
    t.add("V10", page("1×1", one, &cmyk(1, 1, 16), &k16(&[0x8000])));
    t.add("V12", page("1×1", one, &cmyk(1, 1, 16), &k16(&[0xFFFF])));
    t.add("V13", page("1×1", one, &cmyk(1, 1, 16), &k16(&[0x0001])));
    t.add("V14", page("1×1", one, &cmyk(1, 1, 16), &k16(&[0x0101])));
    t.add(
        "V16",
        page(
            "1×1",
            one,
            &format!("{} {}", cmyk(1, 1, 16), d4("1", "0")),
            &k16(&[0x4000]),
        ),
    );
    t.add("V27", page("1×1", one, &cmyk(1, 1, 16), &k16(&[0x00C8])));
    t.add(
        "V17",
        page(
            "1×1",
            one,
            &format!("/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {SPOT1}"),
            &h("80"),
        ),
    );
    t.add(
        "V18",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &gray(4, 1, 2),
            &pack(&[0, 1, 2, 3], 2, 4),
        ),
    );
    t.add(
        "V19",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &gray(4, 1, 4),
            &pack(&[0, 5, 10, 15], 4, 4),
        ),
    );
    let nib = "/Decode [0 1 0 1 0 1 1 0]";
    let cmyk_k = |k: &[u32], bpc: u32| {
        let v: Vec<u32> = k.iter().flat_map(|&k| [0, 0, 0, k]).collect();
        pack(&v, bpc, 16)
    };
    // Each component has its own pair (§8.9.5.2): K [1 0] — K = 1 − k/3 (V20) and 1 − k (V21); gs
    // has a table by the nibble number. Equivalent — 8 bits without /Decode.
    t.add(
        "V20",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &format!("{} {nib}", cmyk(4, 1, 2)),
            &cmyk_k(&[0, 1, 2, 3], 2),
        ),
    )
    .gs_pdf = Some(
        page(
            "4×1",
            "4 0 0 1 0 0",
            &cmyk(4, 1, 8),
            &k_only(&[255, 170, 85, 0]),
        )
        .pdf(),
    );
    t.add(
        "V21",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &format!("{} {nib}", cmyk(4, 1, 1)),
            &cmyk_k(&[0, 0, 1, 1], 1),
        ),
    )
    .gs_pdf = Some(
        page(
            "4×1",
            "4 0 0 1 0 0",
            &cmyk(4, 1, 8),
            &k_only(&[255, 255, 0, 0]),
        )
        .pdf(),
    );
    t.add(
        "V22",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &format!("{} {nib}", cmyk(4, 1, 4)),
            &cmyk_k(&[0, 5, 10, 15], 4),
        ),
    );
    let y = |v: &[u8]| -> Vec<u8> { v.iter().flat_map(|&y| [0, 0, y, 0]).collect() };
    t.add(
        "V23",
        page(
            "2×1",
            "2 0 0 1 0 0",
            &format!("{} /Decode [0 1 0 1 0.2 0.8 0 1]", c8(2, 1)),
            &y(&h("40 C0")),
        ),
    );
    t.add(
        "V24",
        page(
            "2×1",
            "2 0 0 1 0 0",
            &format!("{} /Decode [0 0.9 0 1 0.2 0.8 0 1]", c8(2, 1)),
            &y(&h("40 C0")),
        ),
    );
    t.add(
        "V25",
        page(
            "1×1",
            one,
            &format!("/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {DEVICEN}"),
            &h("80 40"),
        ),
    );
    t.add(
        "V26",
        page("2×1", one, &g8(1, 1), &h("33")).pre("0.2 g 1 0 1 1 re f"),
    );
    // X — Indexed.
    let ix = |w: u32, bpc: u32, cs: &str, extra: &str| {
        format!("/Width {w} /Height 1 /BitsPerComponent {bpc} /ColorSpace {cs} {extra}")
    };
    t.add(
        "X1",
        page(
            "8×1",
            "8 0 0 1 0 0",
            &ix(8, 8, &indexed(3, IDX), ""),
            &[0, 1, 2, 3, 4, 5, 6, 7],
        ),
    );
    t.add(
        "X2",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &ix(4, 2, &indexed(3, IDX), "/Decode [3 0]"),
            &pack(&[0, 1, 2, 3], 2, 4),
        ),
    );
    // The index after `/Decode` — to the nearest integer (ISO 32000-1 §8.6.6.3, as S7 of S1-15), gs
    // (§3.7) — (int)(f + 0.001): X3 — 0, 0, 1, 1 (gs 0, 0, 0, 1); X4 — s·1.5/255: 0, 0, 1, 1, 1, 2
    // (gs 0, 0, 0, 0, 1, 1). The twin — the same indices without `/Decode`.
    let x3 = t.add(
        "X3",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &ix(4, 2, &indexed(3, IDX), "/Decode [0 1]"),
            &pack(&[0, 1, 2, 3], 2, 4),
        ),
    );
    x3.expect = Expect::StandardAs("§8.6.6.3");
    x3.gs_pdf = Some(
        page(
            "4×1",
            "4 0 0 1 0 0",
            &ix(4, 2, &indexed(3, IDX), ""),
            &pack(&[0, 0, 1, 1], 2, 4),
        )
        .pdf(),
    );
    let x4 = t.add(
        "X4",
        page(
            "6×1",
            "6 0 0 1 0 0",
            &ix(6, 8, &indexed(3, IDX), "/Decode [0 1.5]"),
            &h("00 54 55 A9 AA FF"),
        ),
    );
    x4.expect = Expect::StandardAs("§8.6.6.3");
    x4.gs_pdf = Some(
        page(
            "6×1",
            "6 0 0 1 0 0",
            &ix(6, 8, &indexed(3, IDX), ""),
            &[0, 0, 1, 1, 1, 2],
        )
        .pdf(),
    );
    // A short table (gs complaint, S1-15 §4.7): an image XObject in it is drawn as gs draws it,
    // the table padded with zeros, with the drawn note, since S1-148 D7.
    t.push(
        "X5",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &ix(4, 8, &indexed(3, "00000010 0000005A"), ""),
            &[0, 1, 2, 3],
        ),
        Expect::Match,
    );
    // The index is the sample itself (§8.6.6.3), outside 0…hival — the nearest (§8.9.5.2): 0, 1, 2,
    // 3, 3; gs through `frac` — 0, 0, 2, 2, … Equivalent — 8 bits.
    t.add(
        "X6",
        page(
            "5×1",
            "5 0 0 1 0 0",
            &ix(5, 16, &indexed(3, IDX), ""),
            &h("0000 0001 0002 0003 0100"),
        ),
    )
    .gs_pdf = Some(
        page(
            "5×1",
            "5 0 0 1 0 0",
            &ix(5, 8, &indexed(3, IDX), ""),
            &[0, 1, 2, 3, 3],
        )
        .pdf(),
    );
    t.add(
        "X7",
        page(
            "4×1",
            "4 0 0 1 0 0",
            &ix(4, 8, &format!("[/Indexed {SPOT1} 3 <00 55 AA FF>]"), ""),
            &[0, 1, 2, 3],
        ),
    );
    t.add(
        "X8",
        page(
            "8×1",
            "8 0 0 1 0 0",
            &ix(8, 1, &indexed(1, "0000000A 00000082"), ""),
            &bits("01011001"),
        ),
    );
    // M — masks and the key.
    let m4 = "4 0 0 1 0 0";
    t.add("M1", page("4×1", m4, &stencil(4, 1), &h("50")).pre(K1));
    t.add(
        "M2",
        page(
            "4×1",
            m4,
            &format!("{} /Decode [1 0]", stencil(4, 1)),
            &h("50"),
        )
        .pre(K1),
    );
    t.add(
        "M3",
        page("1×1", one, &stencil(1, 1), &bits("0")).pre("0 0 0 0.5 k"),
    );
    t.add(
        "M4",
        page("1×1", one, &stencil(1, 1), &bits("0")).pre("/Spot1 cs 0.5 scn"),
    );
    t.add(
        "M5",
        page("1×1", one, &stencil(1, 1), &bits("0"))
            .pre("1 0 0 0 k 0 0 1 1 re f /OP gs 0 0 0 0.5 k"),
    );
    t.add(
        "M6",
        page("1×1", one, &c8(1, 1), &h("00 00 00 80")).pre("1 0 0 0 k 0 0 1 1 re f /OP gs"),
    );
    t.add(
        "M7",
        page(
            "1×1",
            one,
            &format!("/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {SPOT1}"),
            &h("80"),
        )
        .pre("1 0 0 0 k 0 0 1 1 re f /OP gs"),
    );
    let m8 = bits("0110/1001/0110/1001");
    t.add(
        "M8",
        page(
            "4×4",
            "4 0 0 4 0 0",
            &format!("{} /Mask 6 0 R", c8(2, 2)),
            &k_only(&h("40 80 C0 FF")),
        )
        .mask(&stencil(4, 4), &m8),
    );
    t.add(
        "M9",
        page(
            "4×4",
            "4 0 0 4 0 0",
            &format!("{} /Mask 6 0 R", c8(2, 2)),
            &k_only(&h("40 80 C0 FF")),
        )
        .mask(&format!("{} /Decode [1 0]", stencil(4, 4)), &m8),
    );
    let v10: Vec<u8> = (0..16).map(|i| 10 * i as u8).collect();
    t.add(
        "M10",
        page(
            "4×4",
            "4 0 0 4 0 0",
            &format!("{} /Mask 6 0 R", g8(4, 4)),
            &v10,
        )
        .mask(&stencil(2, 2), &bits("01/10")),
    );
    t.add(
        "M11",
        page(
            "4×4",
            "0 4 -4 0 4 0",
            &format!("{} /Mask 6 0 R", c8(2, 2)),
            &k_only(&h("40 80 C0 FF")),
        )
        .mask(&stencil(4, 4), &m8),
    );
    t.add(
        "M12",
        page(
            "3×1",
            sh,
            &format!("{} /Mask 6 0 R", c8(2, 1)),
            &k_only(&h("40 C0")),
        )
        .mask(&stencil(4, 1), &bits("0110")),
    );
    let key = |k: &str, extra: &str| format!("{} /Mask [{k}] {extra}", g8(4, 1));
    t.add(
        "M13",
        page("4×1", m4, &key("64 128", ""), &h("3F 40 80 81")),
    );
    t.add(
        "M14",
        page("4×1", m4, &key("128 64", ""), &h("3F 40 80 81")),
    );
    // A key larger than 2^bpc − 1 — G (M8: 'recoverable image error').
    t.push(
        "M15",
        page("4×1", m4, &key("300 400", ""), &h("2B 2C 90 91")),
        Expect::Repair,
    );
    t.push(
        "M16",
        page("4×1", m4, &key("63.6 128.4", ""), &h("3F 40 80 81")),
        Expect::Repair,
    );
    t.add(
        "M17",
        page(
            "4×1",
            m4,
            &key("64 128", "/Decode [1 0]"),
            &h("3F 40 80 81"),
        ),
    );
    let g1 = |k: &str| format!("{} /Mask [{k}]", gray(4, 1, 1));
    t.add("M18", page("4×1", m4, &g1("0 1"), &h("50")));
    t.push("M19", page("4×1", m4, &g1("2 3"), &h("50")), Expect::Repair);
    t.push("M20", page("4×1", m4, &g1("3 3"), &h("50")), Expect::Repair);
    // The key is compared with the sample (§8.9.6.4), gs — through `frac` (§5.3): M21 — no sample
    // is in [16448, 32896], equivalent — without a key; M22 — 4000 and 8000 are hidden, equivalent
    // — an explicit mask (§8.9.6.3) 0110.
    t.add(
        "M21",
        page(
            "4×1",
            m4,
            &format!("{} /Mask [16448 32896]", gray(4, 1, 16)),
            &h("03FF 0400 0801 0802"),
        ),
    )
    .gs_pdf = Some(page("4×1", m4, &gray(4, 1, 16), &h("03FF 0400 0801 0802")).pdf());
    // At 300 ppi the image pixel boundary is fractional: gs covers an explicit mask differently
    // than a key (measurement: column 12 — 0 / 127), — by the standard with no equivalent input.
    let m22 = page(
        "4×1",
        m4,
        &format!("{} /Mask [16384 32768]", gray(4, 1, 16)),
        &h("3FFF 4000 8000 8001"),
    );
    t.push_at("M22@300", m22.clone(), Expect::Match, &[300])
        .standard =
        Some("an explicit mask in gs on a fractional pixel border covers differently than the key");
    t.push_at("M22", m22, Expect::Match, &[72, 150, 600]).gs_pdf = Some(
        page(
            "4×1",
            m4,
            &format!("{} /Mask 6 0 R", gray(4, 1, 16)),
            &h("3FFF 4000 8000 8001"),
        )
        .mask(&stencil(4, 1), &[0b0110_0000])
        .pdf(),
    );
    t.add(
        "M23",
        page(
            "3×1",
            "3 0 0 1 0 0",
            &format!("{} /Mask [0 16 0 0 0 0 0 100]", c8(3, 1)),
            &h("10000040 10000090 30000040"),
        ),
    );
    t.push(
        "M24",
        page(
            "4×1",
            m4,
            &ix(4, 1, &indexed(1, "0000000A 00000082"), "/Mask [1 5]"),
            &h("50"),
        ),
        Expect::Repair,
    );
    // I — interpolation.
    let int = |d: String| format!("{d} /Interpolate true");
    let chk = h("00 FF FF 00");
    t.add("I1", page("10×10", "8 0 0 8 1.3 1.3", &int(g8(2, 2)), &chk));
    t.add("I2", page("2×2", "2 0 0 2 0 0", &int(g8(2, 2)), &chk));
    t.add(
        "I3",
        page("3×1", "3 0 0 1 0 0", &int(g8(2, 1)), &h("00 FF")),
    );
    t.add("I4", page("5×4", "4 0 1 4 0 0", &int(g8(2, 2)), &chk));
    t.add(
        "I5",
        page(
            "4×1",
            m4,
            &format!("{} /Mask [9 9]", int(g8(2, 1))),
            &h("00 FF"),
        ),
    );
    t.add("I6", page("3×3", "3 0 0 3 0 0", &int(g8(1, 1)), &h("80")));
    t.add(
        "I7",
        page("8×8", "8 0 0 8 0 0", &int(stencil(2, 2)), &bits("01/10")).pre(K1),
    );
    // I7 with /Decode [1 0] (diff review of part 3, item 13): the enlargement — by the mask after
    // /Decode — ones are painted.
    t.add(
        "I7d",
        page(
            "8×8",
            "8 0 0 8 0 0",
            &format!("{} /Decode [1 0]", int(stencil(2, 2))),
            &bits("01/10"),
        )
        .pre(K1),
    );
    t.add(
        "I7d6",
        page(
            "40×30",
            "36 0 0 30 2 0",
            &format!("{} /Decode [1 0]", int(stencil(6, 5))),
            &bits("011010/110001/001011/100110/010101"),
        )
        .pre(K1),
    );
    t.split(
        "I8",
        page("3×1", "3 0 0 1 0 0", &int(stencil(2, 1)), &bits("01")).pre(K1),
        150,
    );
    t.add(
        "I9",
        page("2×1", "2 0 0 1 0 0", &int(g8(4, 1)), &h("00 FF 00 FF")),
    );
    t.add(
        "I10",
        page("5×1", "3 0 0 1 0.6 0", &int(g8(2, 1)), &h("00 FF")),
    );
    t.add(
        "I11",
        page("3×1", "1.4 0 0 1 0.3 0", &int(g8(2, 1)), &h("00 FF")),
    );
    t.add(
        "I12",
        page("10×10", "0 8 -8 0 9.3 1.3", &int(g8(2, 2)), &chk),
    );
    t.add(
        "I13",
        page("10×10", "8 0 0 8 -3.3 1.3", &int(g8(2, 2)), &chk),
    );
    t.add(
        "I14",
        page(
            "3×1",
            "3 0 0 1 0 0",
            &int(g8(6, 1)),
            &h("00 00 FF FF 00 00"),
        ),
    );
    t.add(
        "I15",
        page(
            "3×1",
            "3 0 0 1 0 0",
            &int(g8(9, 1)),
            &h("00 20 40 60 80 A0 C0 E0 FF"),
        ),
    );
    t.add(
        "I16",
        page(
            "3×1",
            "3 0 0 1 0 0",
            &int(g8(8, 1)),
            &h("00 FF 00 FF 00 FF 00 FF"),
        ),
    );
    t.add(
        "I17",
        page("1×2", "1 0 0 2 0 0", &int(g8(1, 4)), &h("00 FF 00 FF")),
    );
    t.add(
        "I18",
        page("3×2", "3 0 0 2 0 0", &int(g8(3, 1)), &h("00 FF 00")),
    );
    t.add(
        "I19",
        page(
            "2×4",
            "2 0 0 4 0 0",
            &int(g8(4, 2)),
            &h("00 FF 00 FF FF FF 00 00"),
        ),
    );
    t.add(
        "I20",
        page("16×1", "16 0 0 1 0 0", &int(c8(2, 1)), &k_only(&h("EC 00"))),
    );
    t.add(
        "I21",
        page(
            "8×1",
            "8 0 0 1 0 0",
            &int(c8(5, 1)),
            &k_only(&h("00 FF C2 9A EA")),
        ),
    );
    t.add(
        "I22",
        page(
            "1×2",
            "0 2 -1 0 1 0",
            &int(g8(4, 2)),
            &h("00 FF 00 FF 00 00 FF FF"),
        ),
    );
    t.add(
        "I23",
        page("4×1", m4, &int(cmyk(2, 1, 16)), &k16(&[0x1234, 0x1234])),
    );
    // `/Decode` of the filter output — linear by the pair (§8.9.5.2); gs with 16 bit [1 0] —
    // without inversion (I24), the other pairs — by its own formula (I25–I27). There is no
    // equivalent input: the filter (sampling — at the reader's discretion, §8.9.5.3) of gs does not
    // commute with /Decode — gs draws the samples of the same numbers without /Decode differently
    // (measurement: I24 by inversion — 55/64, I25 at 13,107 = 0.2·65,535 — 51/53 for a constant C).
    t.add(
        "I24",
        page(
            "4×1",
            m4,
            &format!("{} {}", int(cmyk(2, 1, 16)), d4("1", "0")),
            &k16(&[0x0000, 0xFFFF]),
        ),
    )
    .standard = Some(STD_INTERP);
    t.add(
        "I25",
        page(
            "4×1",
            m4,
            &format!("{} {}", int(cmyk(2, 1, 16)), d4("0.2", "0.7")),
            &k16(&[0x0000, 0xFFFF]),
        ),
    )
    .standard = Some(STD_INTERP);
    t.add(
        "I26",
        page(
            "6×1",
            "6 0 0 1 0 0",
            &format!("{} {}", int(cmyk(2, 1, 4)), d4("0", "0.5")),
            &cmyk_k(&[0, 15], 4),
        ),
    )
    .standard = Some(STD_INTERP);
    t.add(
        "I27",
        page(
            "12×1",
            "12 0 0 1 0 0",
            &format!("{} {}", int(cmyk(2, 1, 2)), d4("0.2", "0.7")),
            &cmyk_k(&[0, 3], 2),
        ),
    )
    .standard = Some(STD_INTERP);
    t.split(
        "I28",
        page("5×1", "5 0 0 1 0 0", &int(stencil(3, 1)), &bits("010")).pre("0 0 0 0.5 k"),
        150,
    );
    // K — decoders without files (predictors, LZW).
    let k27: Vec<u8> = (0..20)
        .map(|i| ((40 * (i % 5) + 25 * (i / 5)) % 256) as u8)
        .collect();
    t.add(
        "K29",
        page(
            "5×4",
            "5 0 0 4 0 0",
            &format!(
                "{} /Filter /FlateDecode /DecodeParms << /Predictor 2 /Columns 5 >>",
                g8(5, 4)
            ),
            &families::zlib(&families::tiff2(&k27, 5)),
        ),
    );
    t.add(
        "K31",
        page(
            "5×4",
            "5 0 0 4 0 0",
            &format!(
                "{} /Filter /LZWDecode /DecodeParms << /EarlyChange 0 >>",
                g8(5, 4)
            ),
            &families::lzw(&k27, false),
        ),
    );
    t.add(
        "K27",
        page(
            "5×4",
            "5 0 0 4 0 0",
            &format!(
                "{} /Filter /FlateDecode /DecodeParms << /Predictor 10 /Columns 5 >>",
                g8(5, 4)
            ),
            &families::zlib(&families::png(&k27, 5, &[1, 2, 3, 4])),
        ),
    );
    // K28, K30 (diff review of part 3, item 13): PNG tag 5 — the end of data; /Predictor 15 without
    // /Columns — /Columns 1 (§6.5). G (M9: rows up to the decompression error), the 'draft' — with
    // gs.
    t.push(
        "K28",
        page(
            "5×4",
            "5 0 0 4 0 0",
            &format!(
                "{} /Filter /FlateDecode /DecodeParms << /Predictor 15 /Columns 5 >>",
                g8(5, 4)
            ),
            &families::zlib(&families::png(&k27, 5, &[0, 1, 5, 0])),
        ),
        // The rows before the tag are drawn as gs draws them since S1-165 D6 (measure
        // `s1165_main`, `im_png5`).
        Expect::Match,
    );
    t.push(
        "K30",
        page(
            "5×4",
            "5 0 0 4 0 0",
            &format!(
                "{} /Filter /FlateDecode /DecodeParms << /Predictor 15 >>",
                g8(5, 4)
            ),
            &families::zlib(&families::png(&k27, 5, &[1, 2, 3, 4])),
        ),
        // The default /Columns 1 reads sample bytes as row tags and meets a tag of 5 or more:
        // the rows before it are drawn as gs draws them since S1-165 D6 (the `im_png5` shape
        // of measure `s1165_main`).
        Expect::Match,
    );
    // E — broken data and dictionary.
    let e16: Vec<u8> = (0..16).map(|i| 16 * i as u8).collect();
    t.push(
        "E1",
        page("4×4", "4 0 0 4 0 0", &g8(4, 4), &e16[..10]),
        // Short data is drawn as gs draws it since S1-96 P2 (rule R).
        Expect::Match,
    );
    let mut e2 = h("40 C0");
    e2.extend_from_slice(&[0x55; 30]);
    t.add("E2", page("2×1", "2 0 0 1 0 0", &g8(2, 1), &e2));
    let z = families::zlib(&e16);
    t.push(
        "E3",
        page(
            "4×4",
            "4 0 0 4 0 0",
            &format!("{} /Filter /FlateDecode", g8(4, 4)),
            &z[..z.len() - 8],
        ),
        // Short data is drawn as gs draws it since S1-96 P2 (rule R).
        Expect::Match,
    );
    t.push(
        "E4",
        page("4×4", "4 0 0 4 0 0", &gray(4, 4, 3), &[0x55; 8]),
        Expect::Repair,
    );
    t.push(
        "E5",
        page(
            "4×4",
            "4 0 0 4 0 0",
            "/Width 4 /Height 4 /BitsPerComponent 8",
            &[0x40; 48],
        ),
        // An image XObject without /ColorSpace (not a mask, not JPX) is drawn as gs draws it, the
        // page without the image, since S1-121 D2.
        Expect::Match,
    );
    t.push(
        "E6",
        page(
            "4×1",
            m4,
            "/Width 4.6 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &h("10 50 90 D0"),
        ),
        Expect::Repair,
    );
    t.push(
        "E7",
        page(
            "4×1",
            m4,
            &format!("{} /BitsPerComponent 8", stencil(4, 1)),
            &[0; 4],
        )
        .pre(K1),
        // Table 87: with ImageMask true BitsPerComponent "shall be 1"; gs complains and draws
        // nothing (E7). Read by the standard (brief S1-252, D2): not drawn, a `pdf.content` note,
        // the page as gs draws it.
        Expect::Match,
    );
    t.push(
        "E8",
        page(
            "4×1",
            m4,
            &format!(
                "{} /ColorSpace /DeviceGray /BitsPerComponent 1",
                stencil(4, 1)
            ),
            &h("50"),
        )
        .pre(K1),
        // Table 87: `/ColorSpace` is not permitted with `/ImageMask true`; gs draws it with an
        // error, a mask of one bit (E8), else an ordinary image (E9); the engine draws the same
        // (brief S1-252 P3d, D2, R7; P3h H9): matched with gs.
        Expect::Match,
    );
    t.push(
        "E9",
        page(
            "4×1",
            m4,
            &format!(
                "{} /ColorSpace /DeviceGray /BitsPerComponent 8",
                stencil(4, 1)
            ),
            &h("10 50 90 D0"),
        )
        .pre(K1),
        Expect::Match,
    );
    t.add(
        "E10",
        page(
            "1×1",
            one,
            &format!(
                "{} /Alternates [<< /Image 8 0 R /DefaultForPrinting true >>]",
                g8(1, 1)
            ),
            &h("C8"),
        )
        .extra(stream(
            &format!("/Type /XObject /Subtype /Image {}", g8(1, 1)),
            &h("00"),
        )),
    );
    t.add(
        "E11",
        page(
            "1×1",
            one,
            &format!("{} /Decode [1 0]", c8(1, 1)),
            &h("40 00 00 40"),
        ),
    );
    t.push(
        "E12",
        page("1×1", one, "/W 1 /H 1 /BPC 8", &h("00 00 00")).inline(),
        Expect::Repair,
    );
    t.push(
        "E13",
        page(
            "2×1",
            "2 0 0 1 0 0",
            "/W 2 /H 1 /CS /DeviceGray /BPC 8",
            &h("40 C0"),
        ),
        Expect::Repair,
    );
    t.add(
        "E14",
        page("3×1", sh, "/W 2 /H 1 /CS /G /BPC 8", &h("40 C0")).inline(),
    );
    t.add(
        "E15",
        page(
            "4×1",
            m4,
            "/Width 4 /Height 1 /ColorSpace /DeviceGray",
            &h("50"),
        ),
    );
    t.0
}

pub fn all() -> Vec<Case> {
    let mut all = table9();
    all.extend(families::all());
    all
}
