//! A JBIG2 writer for the tests: the MQ arithmetic coder, generic regions of template 0, refinement
//! regions of template 1, the integer coder, Huffman bits and the segment headers of the embedded
//! organization (ITU-T T.88, https://www.itu.int/rec/T-REC-T.88; the Qe table is T.88 Table E.1).
//! An adaptive context is a label: a coder that forms the same template pixels as the decoder, in
//! any bit order, codes the same stream. Each fixture is checked by decoding it, and once against
//! gs.
#![allow(dead_code)]

/// T.88 Table E.1: Qe, NMPS, NLPS, SWITCH.
const QE: [(u32, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0AC1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1C01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1C01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0AC1, 31, 28, false),
    (0x09C1, 32, 29, false),
    (0x08A1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02A1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

/// Adaptive contexts: (state index, MPS).
pub type Contexts = Vec<(u8, u8)>;

pub fn contexts(n: usize) -> Contexts {
    vec![(0, 0); n]
}

/// The MQ encoder (T.88 E.2): `out[0]` is the byte before the stream, dropped at the end.
pub struct Mq {
    a: u32,
    c: u32,
    ct: u32,
    out: Vec<u8>,
}

impl Default for Mq {
    fn default() -> Self {
        Self::new()
    }
}

impl Mq {
    pub fn new() -> Self {
        Mq {
            a: 0x8000,
            c: 0,
            ct: 12,
            out: vec![0],
        }
    }

    fn byte_out(&mut self) {
        let b = *self.out.last().unwrap();
        if b == 0xFF {
            self.out.push((self.c >> 20) as u8);
            self.c &= 0xF_FFFF;
            self.ct = 7;
        } else if self.c < 0x800_0000 {
            self.out.push((self.c >> 19) as u8);
            self.c &= 0x7_FFFF;
            self.ct = 8;
        } else {
            *self.out.last_mut().unwrap() += 1;
            if *self.out.last().unwrap() == 0xFF {
                self.c &= 0x7FF_FFFF;
                self.out.push((self.c >> 20) as u8);
                self.c &= 0xF_FFFF;
                self.ct = 7;
            } else {
                self.out.push((self.c >> 19) as u8);
                self.c &= 0x7_FFFF;
                self.ct = 8;
            }
        }
    }

    fn renorm(&mut self) {
        loop {
            self.a <<= 1;
            self.c <<= 1;
            self.ct -= 1;
            if self.ct == 0 {
                self.byte_out();
            }
            if self.a & 0x8000 != 0 {
                break;
            }
        }
    }

    pub fn encode(&mut self, cx: &mut (u8, u8), d: u8) {
        let (index, mps) = *cx;
        let (qe, nmps, nlps, switch) = QE[index as usize];
        self.a -= qe;
        if d == mps {
            if self.a & 0x8000 == 0 {
                if self.a < qe {
                    self.a = qe;
                } else {
                    self.c += qe;
                }
                cx.0 = nmps;
                self.renorm();
            } else {
                self.c += qe;
            }
        } else {
            if self.a < qe {
                self.c += qe;
            } else {
                self.a = qe;
            }
            if switch {
                cx.1 = 1 - mps;
            }
            cx.0 = nlps;
            self.renorm();
        }
    }

    /// `n` times the bit `d` in one context, the many alike at once: in the last state of Table E.1
    /// (Qe 1) the more probable bit takes 1 of the interval and leaves the state.
    pub fn run(&mut self, cx: &mut (u8, u8), d: u8, mut n: u64) {
        while n > 0 {
            let still = u64::from(self.a - 0x8000);
            if *cx == (45, d) && still > 0 {
                let k = n.min(still);
                self.a -= k as u32;
                self.c += k as u32;
                n -= k;
            } else {
                self.encode(cx, d);
                n -= 1;
            }
        }
    }

    /// FLUSH (T.88 E.2.9) and the marker 0xFF 0xAC.
    pub fn finish(mut self) -> Vec<u8> {
        let temp = self.c + self.a;
        self.c |= 0xFFFF;
        if self.c >= temp {
            self.c -= 0x8000;
        }
        self.c <<= self.ct;
        self.byte_out();
        self.c <<= self.ct;
        self.byte_out();
        assert_eq!(self.out[0], 0, "a carry into the byte before the stream");
        let mut out = self.out.split_off(1);
        if out.last() != Some(&0xFF) {
            out.push(0xFF);
        }
        out.push(0xAC);
        out
    }
}

/// A bitmap of 0/1 pixels, 1 black; outside it is 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Bitmap {
    pub fn new(w: usize, h: usize) -> Self {
        Bitmap {
            w,
            h,
            px: vec![0; w * h],
        }
    }

    pub fn from_fn(w: usize, h: usize, f: impl Fn(usize, usize) -> bool) -> Self {
        let mut b = Bitmap::new(w, h);
        for y in 0..h {
            for x in 0..w {
                b.px[y * w + x] = u8::from(f(x, y));
            }
        }
        b
    }

    pub fn at(&self, x: i64, y: i64) -> u8 {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            0
        } else {
            self.px[y as usize * self.w + x as usize]
        }
    }

    pub fn set(&mut self, x: usize, y: usize, v: u8) {
        self.px[y * self.w + x] = v;
    }

    /// Rows of ⌈w/8⌉ bytes, bit 1 black.
    pub fn rows(&self) -> Vec<Vec<u8>> {
        (0..self.h)
            .map(|y| {
                let mut row = vec![0u8; self.w.div_ceil(8)];
                for x in 0..self.w {
                    if self.px[y * self.w + x] != 0 {
                        row[x / 8] |= 0x80 >> (x % 8);
                    }
                }
                row
            })
            .collect()
    }
}

/// The nominal AT pixels of template 0 (T.88 6.2.5.3).
pub const AT0: [(i64, i64); 4] = [(3, -1), (-3, -1), (2, -2), (-2, -2)];

/// A generic region of template 0, TPGDON 0, with AT pixels `at`, into `mq` and `cx` (2^16).
pub fn generic(mq: &mut Mq, cx: &mut Contexts, b: &Bitmap, at: [(i64, i64); 4]) {
    const FIXED: [(i64, i64); 12] = [
        (-1, -2),
        (0, -2),
        (1, -2),
        (-2, -1),
        (-1, -1),
        (0, -1),
        (1, -1),
        (2, -1),
        (-4, 0),
        (-3, 0),
        (-2, 0),
        (-1, 0),
    ];
    for y in 0..b.h as i64 {
        for x in 0..b.w as i64 {
            let mut index = 0usize;
            for (dx, dy) in FIXED.iter().chain(at.iter()) {
                index = index << 1 | usize::from(b.at(x + dx, y + dy));
            }
            mq.encode(&mut cx[index], b.at(x, y));
        }
    }
}

/// A refinement region of template 1, TPGRON 0, its reference at the same place (T.88 6.3.5.3):
/// the region's pixels left and above, the reference's around (x, y).
pub fn refine(mq: &mut Mq, cx: &mut Contexts, b: &Bitmap, reference: &Bitmap) {
    const REGION: [(i64, i64); 4] = [(-1, -1), (0, -1), (1, -1), (-1, 0)];
    const REFERENCE: [(i64, i64); 6] = [(0, -1), (-1, 0), (0, 0), (1, 0), (0, 1), (1, 1)];
    for y in 0..b.h as i64 {
        for x in 0..b.w as i64 {
            let mut index = 0usize;
            for (dx, dy) in REGION {
                index = index << 1 | usize::from(b.at(x + dx, y + dy));
            }
            for (dx, dy) in REFERENCE {
                index = index << 1 | usize::from(reference.at(x + dx, y + dy));
            }
            mq.encode(&mut cx[index], b.at(x, y));
        }
    }
}

/// The integer coder (T.88 A.2) with its 512 contexts; `None` is OOB.
pub fn integer(mq: &mut Mq, cx: &mut Contexts, value: Option<i64>) {
    let mut prev = 1usize;
    let mut bit = |mq: &mut Mq, d: u8| {
        mq.encode(&mut cx[prev], d);
        prev = if prev < 256 {
            prev << 1 | usize::from(d)
        } else {
            ((prev << 1 | usize::from(d)) & 511) | 256
        };
    };
    let (sign, magnitude) = match value {
        None => (1, 0),
        Some(v) => (u8::from(v < 0), v.unsigned_abs()),
    };
    bit(mq, sign);
    let classes: [(&[u8], u64, u32); 6] = [
        (&[0], 0, 2),
        (&[1, 0], 4, 4),
        (&[1, 1, 0], 20, 6),
        (&[1, 1, 1, 0], 84, 8),
        (&[1, 1, 1, 1, 0], 340, 12),
        (&[1, 1, 1, 1, 1], 4436, 32),
    ];
    let (prefix, low, bits) = classes
        .iter()
        .rev()
        .find(|(_, low, _)| magnitude >= *low)
        .copied()
        .unwrap();
    for &d in prefix {
        bit(mq, d);
    }
    let rest = magnitude - low;
    for i in (0..bits).rev() {
        bit(mq, (rest >> i & 1) as u8);
    }
}

/// Bits, most significant first.
#[derive(Default)]
pub struct Bits {
    pub out: Vec<u8>,
    n: u32,
}

impl Bits {
    pub fn put(&mut self, value: u64, len: u32) {
        for i in (0..len).rev() {
            if self.n.is_multiple_of(8) {
                self.out.push(0);
            }
            if value >> i & 1 != 0 {
                *self.out.last_mut().unwrap() |= 0x80 >> (self.n % 8);
            }
            self.n += 1;
        }
    }

    pub fn align(&mut self) {
        self.n = self.n.div_ceil(8) * 8;
    }
}

/// A segment header and data (T.88 7.2): `number`, `kind`, page association 1, the referred
/// segments (at most 4, each ≤ 256).
pub fn segment(number: u32, kind: u8, refs: &[u32], data: &[u8]) -> Vec<u8> {
    assert!(refs.len() <= 4 && number <= 256);
    let mut out = number.to_be_bytes().to_vec();
    out.push(kind);
    out.push((refs.len() as u8) << 5);
    out.extend(refs.iter().map(|&r| r as u8));
    out.push(1);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// A segment as [`segment`] with any count of references, the long form of it (T.88 7.2.4).
pub fn segment_long(number: u32, kind: u8, refs: &[u8], data: &[u8]) -> Vec<u8> {
    assert!(number > 256 && number <= 65_536);
    let mut out = number.to_be_bytes().to_vec();
    out.push(kind);
    out.extend_from_slice(&(0xe000_0000 | refs.len() as u32).to_be_bytes());
    out.resize(out.len() + (refs.len() + 1).div_ceil(8), 0);
    out.extend(refs.iter().flat_map(|&r| [0, r]));
    out.push(1);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// The data of a symbol dictionary (T.88 7.4.2): template 0 and refinement template 1, nominal AT
/// pixels; `flags` — bits 0 to 9 of the flags.
pub fn dictionary(flags: u16, exported: u32, new: u32, coded: &[u8]) -> Vec<u8> {
    let mut data = (flags | 1 << 12).to_be_bytes().to_vec();
    for (dx, dy) in AT0 {
        data.push(dx as i8 as u8);
        data.push(dy as i8 as u8);
    }
    data.extend_from_slice(&exported.to_be_bytes());
    data.extend_from_slice(&new.to_be_bytes());
    data.extend_from_slice(coded);
    data
}

/// The integer contexts of a symbol dictionary (T.88 6.5) and of a text region (6.4), by name.
pub struct Coder {
    pub mq: Mq,
    pub generic: Contexts,
    pub refined: Contexts,
    integers: std::collections::BTreeMap<&'static str, Contexts>,
}

impl Default for Coder {
    fn default() -> Self {
        Self::new()
    }
}

impl Coder {
    pub fn new() -> Self {
        Coder {
            mq: Mq::new(),
            generic: contexts(1 << 16),
            refined: contexts(1 << 10),
            integers: Default::default(),
        }
    }

    pub fn put(&mut self, name: &'static str, value: Option<i64>) {
        let cx = self.integers.entry(name).or_insert_with(|| contexts(512));
        integer(&mut self.mq, cx, value);
    }

    /// Symbol 0 by the IAID procedure of `length` bits (T.88 A.3).
    pub fn first_symbol(&mut self, length: u32) {
        let cx = self
            .integers
            .entry("IAID")
            .or_insert_with(|| contexts(1 << length));
        for bit in 0..length {
            self.mq.encode(&mut cx[1 << bit], 0);
        }
    }

    /// `count` white symbols of one height class, `w` × `h`, the first of `h` more than before.
    pub fn white_class(&mut self, w: u32, h: u32, count: u32) {
        self.put("IADH", Some(i64::from(h)));
        for i in 0..count {
            self.put("IADW", Some(if i == 0 { i64::from(w) } else { 0 }));
            let pixels = u64::from(w) * u64::from(h);
            self.mq.run(&mut self.generic[0], 0, pixels);
        }
        self.put("IADW", None);
    }

    /// The export flags: none, then `count` (T.88 6.5.10).
    pub fn export(&mut self, hidden: u32, count: u32) {
        self.put("IAEX", Some(i64::from(hidden)));
        self.put("IAEX", Some(i64::from(count)));
    }

    /// `count` instances of symbol 0 of width `w`, all at (0, `t`), of `length` bits of symbol ID
    /// (T.88 6.4.5); refined ones to a white symbol of `refined` pixels.
    pub fn instances(&mut self, w: u32, t: i64, count: u32, length: u32, refined: Option<u64>) {
        self.put("IADT", Some(0));
        self.put("IADT", Some(t));
        for i in 0..count {
            if i == 0 {
                self.put("IAFS", Some(0));
            } else {
                self.put("IADS", Some(1 - i64::from(w)));
            }
            self.first_symbol(length);
            if let Some(pixels) = refined {
                self.put("IARI", Some(1));
                for name in ["IARDW", "IARDH", "IARDX", "IARDY"] {
                    self.put(name, Some(0));
                }
                self.mq.run(&mut self.refined[0], 0, pixels);
            }
        }
        self.put("IADS", None);
    }

    pub fn finish(self) -> Vec<u8> {
        self.mq.finish()
    }
}

/// The data of a text region of `w` × `h` at (0, 0) (T.88 7.4.3): the reference corner top left,
/// strips of 1, refinement template 1; `flags` — bits 0 and 1.
pub fn text_region(w: u32, h: u32, flags: u16, instances: u32, coded: &[u8]) -> Vec<u8> {
    let mut data = region_info(w, h, 0, 0);
    data.extend_from_slice(&(flags | 1 << 4 | 1 << 15).to_be_bytes());
    if flags & 1 != 0 {
        data.extend_from_slice(&[0, 0]);
    }
    data.extend_from_slice(&instances.to_be_bytes());
    data.extend_from_slice(coded);
    data
}

/// Page information (T.88 7.4.8): `w` × `h`, default pixel 0, no striping.
pub fn page_info(number: u32, w: u32, h: u32) -> Vec<u8> {
    page_info_flags(number, w, h, 0)
}

/// Page information with the page flags `flags` (T.88 7.4.8.5).
pub fn page_info_flags(number: u32, w: u32, h: u32, flags: u8) -> Vec<u8> {
    let mut data = Vec::new();
    for v in [w, h, 0, 0] {
        data.extend_from_slice(&v.to_be_bytes());
    }
    data.push(flags);
    data.extend_from_slice(&[0, 0]);
    segment(number, 48, &[], &data)
}

/// Region segment information (T.88 7.4.1): `w` × `h` at (`x`, `y`), combination OR.
pub fn region_info(w: u32, h: u32, x: u32, y: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for v in [w, h, x, y] {
        data.extend_from_slice(&v.to_be_bytes());
    }
    data.push(0);
    data
}

/// The data of a generic region segment of template 0 with nominal AT pixels (T.88 7.4.6).
pub fn generic_data(b: &Bitmap, x: u32, y: u32) -> Vec<u8> {
    let mut data = region_info(b.w as u32, b.h as u32, x, y);
    data.push(0);
    for (dx, dy) in AT0 {
        data.push(dx as i8 as u8);
        data.push(dy as i8 as u8);
    }
    let mut mq = Mq::new();
    generic(&mut mq, &mut contexts(1 << 16), b, AT0);
    data.extend(mq.finish());
    data
}

/// A stream of a page `b.w` × `b.h` and one immediate generic region of `b`: the twin.
pub fn generic_page(b: &Bitmap) -> Vec<u8> {
    [
        page_info(0, b.w as u32, b.h as u32),
        segment(1, 38, &[], &generic_data(b, 0, 0)),
    ]
    .concat()
}
