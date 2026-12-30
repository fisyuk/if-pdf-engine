//! The fonts of the A8 bombs and A9 robustness: editing of the sfnt tables, a small TrueType,
//! TrueType bytecode with a loop, CID-keyed CFF with large INDEX. The bytecode and the tables
//! follow the OpenType specifications (`https://learn.microsoft.com/typography/opentype/spec/`:
//! `otff`, `glyf`, `loca`, `maxp`, `tt_instructions`) and Adobe TN 5176 (CFF).
//!
#![allow(dead_code)]

/// The sfnt tables by the directory: (tag, bytes).
pub fn tables(data: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let u16_at = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
    let u32_at =
        |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    (0..usize::from(u16_at(4)))
        .map(|i| {
            let rec = 12 + 16 * i;
            let tag = [data[rec], data[rec + 1], data[rec + 2], data[rec + 3]];
            let at = u32_at(rec + 8) as usize;
            let len = u32_at(rec + 12) as usize;
            (tag, data[at..at + len].to_vec())
        })
        .collect()
}

/// Assembly of an sfnt (TrueType, 0x00010000): the directory by tags, the tables aligned to 4.
pub fn assemble(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut tables = tables.to_vec();
    tables.sort_by_key(|(tag, _)| *tag);
    let n = tables.len() as u16;
    let mut power = 1u16;
    let mut log = 0u16;
    while power * 2 <= n {
        power *= 2;
        log += 1;
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&(power * 16).to_be_bytes());
    out.extend_from_slice(&log.to_be_bytes());
    out.extend_from_slice(&(n * 16 - power * 16).to_be_bytes());
    let mut at = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (tag, data) in &tables {
        let sum = data.chunks(4).fold(0u32, |s, c| {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            s.wrapping_add(u32::from_be_bytes(w))
        });
        out.extend_from_slice(tag);
        out.extend_from_slice(&sum.to_be_bytes());
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        at = 12 + 16 * tables.len() + body.len();
    }
    out.extend_from_slice(&body);
    out
}

/// The table `tag` is replaced (or added).
pub fn with_table(data: &[u8], tag: &[u8; 4], bytes: Vec<u8>) -> Vec<u8> {
    let mut all: Vec<([u8; 4], Vec<u8>)> =
        tables(data).into_iter().filter(|(t, _)| t != tag).collect();
    all.push((*tag, bytes));
    assemble(&all)
}

/// `fpgm` with a call tree (FreeType 2.15.0 limits backward jumps and `LOOPCALL` by the number of
/// points and `cvt`, `ttinterp.c`, and `CALL` it does not): function 0 is 50 pairs `PUSHB[0] 0`,
/// `POP`; function k = 1…3 is 10 pairs `PUSHB[0] k − 1`, `CALL`; function 4 is `top` calls of
/// function 3. The opcodes of one call of function 4 (with `ENDF`): 101 for function 0, 1 031, 10
/// 331, 103 331 for 1–3, for 4 it is `top` × 103 333 + 1; with [`CALL_ROOT`] 2 more.
pub fn call_tree(top: u8) -> Vec<u8> {
    let mut code = Vec::new();
    for k in 0u8..5 {
        code.extend_from_slice(&[0xB0, k, 0x2C]); // PUSHB[0] k, FDEF
        let (calls, callee) = match k {
            0 => (0, 0),
            4 => (top, 3),
            _ => (10, k - 1),
        };
        if k == 0 {
            for _ in 0..50 {
                code.extend_from_slice(&[0xB0, 0, 0x21]); // PUSHB[0] 0, POP
            }
        }
        for _ in 0..calls {
            code.extend_from_slice(&[0xB0, callee, 0x2B]); // PUSHB[0] callee, CALL
        }
        code.push(0x2D); // ENDF
    }
    code
}

/// The opcodes of the run [`CALL_ROOT`] at `top` calls of function 3.
pub fn call_tree_opcodes(top: u64) -> u64 {
    top * 103_333 + 1 + 2
}

/// A call of the tree root: `PUSHB[0] 4`, `CALL`.
pub const CALL_ROOT: [u8; 3] = [0xB0, 4, 0x2B];

/// The `glyf` glyphs by `loca` (the format from `head`). The sfnt tables: tag and bytes.
type Tables = Vec<([u8; 4], Vec<u8>)>;

fn glyphs(data: &[u8]) -> (Vec<Vec<u8>>, Tables) {
    let all = tables(data);
    let get = |tag: &[u8; 4]| {
        all.iter()
            .find(|(t, _)| t == tag)
            .map(|(_, d)| d.clone())
            .unwrap()
    };
    let head = get(b"head");
    let loca = get(b"loca");
    let glyf = get(b"glyf");
    let long = i16::from_be_bytes([head[50], head[51]]) == 1;
    let offsets: Vec<usize> = if long {
        loca.chunks(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]) as usize)
            .collect()
    } else {
        loca.chunks(2)
            .map(|c| 2 * usize::from(u16::from_be_bytes([c[0], c[1]])))
            .collect()
    };
    let glyphs = offsets
        .windows(2)
        .map(|w| glyf[w[0]..w[1].max(w[0])].to_vec())
        .collect();
    (glyphs, all)
}

/// An sfnt with new glyphs: `glyf`, `loca` (long format), `head`, `maxp.numGlyphs`.
pub fn with_glyphs(all: Vec<([u8; 4], Vec<u8>)>, glyphs: &[Vec<u8>]) -> Vec<u8> {
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for g in glyphs {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        glyf.extend_from_slice(g);
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    let mut out: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for (tag, mut data) in all {
        match &tag {
            b"glyf" | b"loca" => continue,
            b"head" => data[50..52].copy_from_slice(&1i16.to_be_bytes()),
            b"maxp" => data[4..6].copy_from_slice(&(glyphs.len() as u16).to_be_bytes()),
            _ => {}
        }
        out.push((tag, data));
    }
    out.push((*b"glyf", glyf));
    out.push((*b"loca", loca));
    assemble(&out)
}

/// A simple glyph with other instructions; a composite and an empty one are as they are.
fn reprogram(glyph: &[u8], program: &[u8]) -> Vec<u8> {
    if glyph.len() < 10 || i16::from_be_bytes([glyph[0], glyph[1]]) < 0 {
        return glyph.to_vec();
    }
    let contours = usize::from(u16::from_be_bytes([glyph[0], glyph[1]]));
    let at = 10 + 2 * contours;
    let len = usize::from(u16::from_be_bytes([glyph[at], glyph[at + 1]]));
    let mut out = glyph[..at].to_vec();
    out.extend_from_slice(&(program.len() as u16).to_be_bytes());
    out.extend_from_slice(program);
    out.extend_from_slice(&glyph[at + 2 + len..]);
    out
}

/// A TrueType whose `fpgm` is the call tree [`call_tree`] with `top` calls at the root, and `prep`
/// and all simple glyphs call the root (the A8 bomb: 'a glyph and `prep` with a loop of up to 10⁶
/// opcodes'). `maxp`: the stack, functions and the size of instructions are given with a margin.
pub fn looping(data: &[u8], top: u8) -> Vec<u8> {
    let (glyphs, all) = glyphs(data);
    let glyphs: Vec<Vec<u8>> = glyphs.iter().map(|g| reprogram(g, &CALL_ROOT)).collect();
    let all: Vec<([u8; 4], Vec<u8>)> = all
        .into_iter()
        .map(|(tag, mut d)| {
            match &tag {
                b"fpgm" => d = call_tree(top),
                b"prep" => d = CALL_ROOT.to_vec(),
                b"maxp" => {
                    // maxFunctionDefs, maxStackElements, maxSizeOfInstructions.
                    d[20..22].copy_from_slice(&16u16.to_be_bytes());
                    d[24..26].copy_from_slice(&256u16.to_be_bytes());
                    d[26..28].copy_from_slice(&4096u16.to_be_bytes());
                }
                _ => {}
            }
            (tag, d)
        })
        .collect();
    with_glyphs(all, &glyphs)
}

/// As [`looping`], and the glyph `gid` is a composite of `parts` references to the glyph `part`
/// (each part has its own run of bytecode).
pub fn composite(data: &[u8], top: u8, gid: usize, part: u16, parts: usize) -> Vec<u8> {
    let looped = looping(data, top);
    let (mut glyphs, all) = glyphs(&looped);
    let mut g = Vec::new();
    g.extend_from_slice(&(-1i16).to_be_bytes());
    g.extend_from_slice(&[0, 0, 0, 0, 0x03, 0xE8, 0x03, 0xE8]); // box 0 0 1000 1000
    for k in 0..parts {
        // ARG_1_AND_2_ARE_WORDS | ARGS_ARE_XY_VALUES | MORE_COMPONENTS (except the last one).
        let more = if k + 1 < parts { 0x0020 } else { 0 };
        g.extend_from_slice(&(0x0003u16 | more).to_be_bytes());
        g.extend_from_slice(&part.to_be_bytes());
        g.extend_from_slice(&[0, 0, 0, 0]);
    }
    glyphs[gid] = g;
    let all: Vec<([u8; 4], Vec<u8>)> = all
        .into_iter()
        .map(|(tag, mut d)| {
            if &tag == b"maxp" {
                // maxComponentElements, maxComponentDepth.
                let n = u16::try_from(parts).unwrap_or(u16::MAX);
                d[28..30].copy_from_slice(&n.to_be_bytes());
                d[30..32].copy_from_slice(&1u16.to_be_bytes());
            }
            (tag, d)
        })
        .collect();
    with_glyphs(all, &glyphs)
}

/// `maxp` 1.0 with all fields 65 535.
pub fn maxp_all_max(data: &[u8]) -> Vec<u8> {
    let mut maxp = 0x0001_0000u32.to_be_bytes().to_vec();
    for _ in 0..14 {
        maxp.extend_from_slice(&u16::MAX.to_be_bytes());
    }
    with_table(data, b"maxp", maxp)
}

/// A small TrueType (≈ 0.5 KiB): glyph 0 is empty, glyph 1 is a square, code 65 of the subtable
/// (1,0) of format 0 is glyph 1; no bytecode. For pages with many programs.
pub fn tiny_truetype() -> Vec<u8> {
    let be16 = |v: i32| (v as u16).to_be_bytes();
    let mut head = Vec::new();
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // fontRevision
    head.extend_from_slice(&0u32.to_be_bytes()); // checkSumAdjustment
    head.extend_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head.extend_from_slice(&be16(0)); // flags
    head.extend_from_slice(&be16(1000)); // unitsPerEm
    head.extend_from_slice(&[0; 16]); // created, modified
    for v in [0, 0, 1000, 1000] {
        head.extend_from_slice(&be16(v)); // xMin yMin xMax yMax
    }
    head.extend_from_slice(&be16(0)); // macStyle
    head.extend_from_slice(&be16(8)); // lowestRecPPEM
    head.extend_from_slice(&be16(2)); // fontDirectionHint
    head.extend_from_slice(&be16(1)); // indexToLocFormat: long
    head.extend_from_slice(&be16(0)); // glyphDataFormat
    let mut hhea = 0x0001_0000u32.to_be_bytes().to_vec();
    for v in [800, -200, 0, 1000, 0, 0, 1000, 1, 0, 0, 0, 0, 0, 0, 0, 2] {
        hhea.extend_from_slice(&be16(v));
    }
    let mut maxp = 0x0001_0000u32.to_be_bytes().to_vec();
    for v in [2, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0] {
        maxp.extend_from_slice(&be16(v));
    }
    let mut hmtx = Vec::new();
    for (advance, lsb) in [(500, 0), (1000, 100)] {
        hmtx.extend_from_slice(&be16(advance));
        hmtx.extend_from_slice(&be16(lsb));
    }
    // The square (100, 0)–(900, 800): on-curve points, int16 deltas.
    let mut square = Vec::new();
    for v in [1, 100, 0, 900, 800, 3, 0] {
        square.extend_from_slice(&be16(v)); // contours, box, end of contour, instructions
    }
    square.extend_from_slice(&[1, 1, 1, 1]);
    for v in [100, 800, 0, -800, 0, 0, 800, 0] {
        square.extend_from_slice(&be16(v));
    }
    let mut loca = Vec::new();
    for v in [0u32, 0, square.len() as u32] {
        loca.extend_from_slice(&v.to_be_bytes());
    }
    let mut cmap = Vec::new();
    for v in [0, 1, 1, 0] {
        cmap.extend_from_slice(&be16(v)); // version, numTables, platform 1, encoding 0
    }
    cmap.extend_from_slice(&12u32.to_be_bytes());
    for v in [0, 262, 0] {
        cmap.extend_from_slice(&be16(v)); // format 0, length, language
    }
    let mut ids = [0u8; 256];
    ids[65] = 1;
    cmap.extend_from_slice(&ids);
    let mut post = 0x0003_0000u32.to_be_bytes().to_vec();
    post.extend_from_slice(&[0; 28]);
    assemble(&[
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"glyf", square),
        (*b"cmap", cmap),
        (*b"post", post),
    ])
}

/// The bytecode of [`programmed`]: the font program, the CVT program and those of glyphs 1 and 2,
/// the number of CVT entries and `maxp.maxTwilightPoints`.
#[derive(Clone, Copy, Default)]
pub struct Programs<'a> {
    pub font: &'a [u8],
    pub cvt: &'a [u8],
    pub glyphs: [&'a [u8]; 2],
    pub entries: usize,
    pub twilight: u16,
}

/// [`tiny_truetype`] with bytecode: codes 65 and 66 are glyphs 1 and 2 under their programs, each a
/// bar 200 units wide and four of 10 units (under half a pixel at 24 pt and 100 ppi), 800 high.
pub fn programmed(programs: Programs<'_>) -> Vec<u8> {
    let be16 = |v: i32| (v as u16).to_be_bytes();
    let bars = [(100, 300), (400, 410), (533, 543), (667, 677), (800, 810)];
    let glyph = |program: &[u8]| {
        let mut out = Vec::new();
        for v in [5, 100, 0, 810, 800, 3, 7, 11, 15, 19, program.len() as i32] {
            out.extend_from_slice(&be16(v)); // contours, box, ends of contours, instructions
        }
        out.extend_from_slice(program);
        out.extend_from_slice(&[1; 20]); // on curve, int16 deltas
        // The points (a, 0), (b, 0), (b, 800), (a, 800) of each bar, as increments.
        let xs = bars.iter().flat_map(|&(a, b)| [a, b, b, a]);
        let ys = bars.iter().flat_map(|_| [0, 0, 800, 800]);
        for axis in [xs.collect::<Vec<i32>>(), ys.collect()] {
            let mut at = 0;
            for to in axis {
                out.extend_from_slice(&be16(to - at));
                at = to;
            }
        }
        out
    };
    let mut all = tables(&tiny_truetype());
    for (tag, data) in &mut all {
        match &*tag {
            b"hhea" => data[34..36].copy_from_slice(&be16(3)),
            b"hmtx" => data.extend_from_within(4..8),
            b"cmap" => data[18 + 66] = 2,
            b"maxp" => {
                data[6..8].copy_from_slice(&be16(20));
                data[8..10].copy_from_slice(&be16(5));
                data[16..18].copy_from_slice(&programs.twilight.to_be_bytes());
                for (at, v) in [(20, 1), (24, 16), (26, 64)] {
                    data[at..at + 2].copy_from_slice(&be16(v)); // functions, stack, instructions
                }
            }
            _ => {}
        }
    }
    for (tag, data) in [
        (b"fpgm", programs.font.to_vec()),
        (b"prep", programs.cvt.to_vec()),
        (b"cvt ", vec![0; 2 * programs.entries]),
    ] {
        if !data.is_empty() {
            all.push((*tag, data));
        }
    }
    with_glyphs(
        all,
        &[
            Vec::new(),
            glyph(programs.glyphs[0]),
            glyph(programs.glyphs[1]),
        ],
    )
}

/// A CFF number (TN 5176, table 3): always 5 bytes (operator 29).
fn int5(out: &mut Vec<u8>, v: i32) {
    out.push(29);
    out.extend_from_slice(&v.to_be_bytes());
}

/// A CFF INDEX with `offSize` 4.
fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    out.push(4);
    let mut at = 1u32;
    out.extend_from_slice(&at.to_be_bytes());
    for item in items {
        at += item.len() as u32;
        out.extend_from_slice(&at.to_be_bytes());
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

/// The Type 2 charstring (TN 5177) of a square of 500 units: `height` pushes its height.
fn square(height: &[u8]) -> Vec<u8> {
    let mut out = vec![
        239, 239, 21, // 100 100 rmoveto
        248, 136, 6, // 500 hlineto
    ];
    out.extend_from_slice(height);
    out.extend_from_slice(&[
        7, // vlineto
        252, 136, 6,  // -500 hlineto
        14, // endchar
    ]);
    out
}

/// A CID-keyed CFF (TN 5176) with `glyphs` glyphs (glyph 0 is empty, the others are a square), one
/// Font DICT and `subrs` local and `subrs` global subroutines each. `beyond` is the last offset of
/// the `CharStrings` INDEX beyond the end of the data (a broken program).
pub fn cid_cff(glyphs: u16, subrs: usize, beyond: bool) -> Vec<u8> {
    let full = square(&[248, 136]);
    let charstrings: Vec<Vec<u8>> = (0..glyphs)
        .map(|g| if g == 0 { vec![14] } else { full.clone() })
        .collect();
    cid_cff_of(&charstrings, subrs, beyond, &[])
}

/// The glyphs of the `random` fonts: an empty one and two squares of the height `random 500 mul 100
/// add`.
fn random_squares() -> [Vec<u8>; 3] {
    let full = square(&[12, 23, 248, 136, 12, 24, 239, 12, 10]);
    [vec![14], full.clone(), full]
}

/// [`cid_cff`] of two squares, CIDs 1 and 2; with `random` those of [`random_squares`].
pub fn random_cff(random: bool) -> Vec<u8> {
    let full = square(&[248, 136]);
    let glyphs = match random {
        true => random_squares(),
        false => [vec![14], full.clone(), full],
    };
    cid_cff_of(&glyphs, 0, false, &[])
}

/// [`random_cff`] with the `initialRandomSeed` `seed` in its Private DICT, 5 bytes long.
pub fn seeded_cff(seed: i32) -> Vec<u8> {
    let mut entry = Vec::new();
    int5(&mut entry, seed);
    entry.extend_from_slice(&[12, 19]);
    cid_cff_of(&random_squares(), 0, false, &entry)
}

/// A CFF that is not CID-keyed (TN 5176), its glyphs [`random_squares`]; the charset and the encoding
/// are the predefined ones. Its one generator is the top font's.
pub fn random_plain_cff() -> Vec<u8> {
    let name = index(&[b"PdfeTestPlain".to_vec()]);
    let chars = index(&random_squares());
    let private = [139, 20]; // defaultWidthX 0
    // CharStrings, Private, with numbers of a constant length.
    let dict = |chars_at: usize, private_at: usize| {
        let mut out = Vec::new();
        int5(&mut out, chars_at as i32);
        out.push(17);
        int5(&mut out, private.len() as i32);
        int5(&mut out, private_at as i32);
        out.push(18);
        index(&[out])
    };
    // Header, Name, Top DICT, String and Global Subr INDEX (both empty), CharStrings, Private.
    let at = 4 + name.len() + dict(0, 0).len() + 2 + 2;
    let top = dict(at, at + chars.len());
    [&[1, 0, 4, 4], &name[..], &top, &[0; 4], &chars, &private].concat()
}

/// The CID-keyed CFF of [`cid_cff`] with the glyphs `charstrings` and the entries `more` in its
/// Private DICT.
fn cid_cff_of(charstrings: &[Vec<u8>], subrs: usize, beyond: bool, more: &[u8]) -> Vec<u8> {
    let glyphs = charstrings.len() as u16;
    let subr: Vec<Vec<u8>> = (0..subrs).map(|_| vec![11]).collect(); // return
    let name = index(&[b"PdfeTestCid".to_vec()]);
    let strings = index(&[b"Adobe".to_vec(), b"Identity".to_vec()]);
    let global = index(&subr);
    // A charset of format 2: CID 1…glyphs−1 as one range.
    let mut charset = vec![2];
    charset.extend_from_slice(&1u16.to_be_bytes());
    charset.extend_from_slice(&(glyphs.saturating_sub(2)).to_be_bytes());
    // FDSelect of format 3: all glyphs are FD 0.
    let mut fdselect = vec![3];
    fdselect.extend_from_slice(&1u16.to_be_bytes());
    fdselect.extend_from_slice(&0u16.to_be_bytes());
    fdselect.push(0);
    fdselect.extend_from_slice(&glyphs.to_be_bytes());
    let mut chars = index(charstrings);
    if beyond && glyphs > 0 {
        // The last offset is beyond the end of the data.
        let last = 3 + 4 * usize::from(glyphs);
        chars[last..last + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    }
    let local = index(&subr);
    // Private: defaultWidthX 0; Subrs right after Private.
    let private_len = 2 + more.len() as i32 + 6;
    let mut private = [&[139, 20], more].concat();
    int5(&mut private, private_len);
    private.push(19); // Subrs
    // Layout: header, Name, Top DICT INDEX, String, Global Subr, charset, FDSelect, CharStrings,
    // FDArray, Private, Local Subrs. The Top DICT has a constant length.
    let top_len = {
        let mut probe = Vec::new();
        top(&mut probe, 0, 0, 0, 0, glyphs);
        probe.len()
    };
    let header = 4;
    let top_index = 2 + 1 + 8 + top_len;
    let at_charset = header + name.len() + top_index + strings.len() + global.len();
    let at_fdselect = at_charset + charset.len();
    let at_chars = at_fdselect + fdselect.len();
    let at_fdarray = at_chars + chars.len();
    let mut fd = Vec::new();
    int5(&mut fd, private_len);
    let fdarray_len = 2 + 1 + 8 + fd.len() + 5 + 1;
    let at_private = at_fdarray + fdarray_len;
    int5(&mut fd, at_private as i32);
    fd.push(18); // Private
    let fdarray = index(&[fd]);
    assert_eq!(fdarray.len(), fdarray_len);
    let mut topdict = Vec::new();
    top(
        &mut topdict,
        at_charset as i32,
        at_fdselect as i32,
        at_chars as i32,
        at_fdarray as i32,
        glyphs,
    );
    let mut out = vec![1, 0, 4, 4];
    out.extend_from_slice(&name);
    out.extend_from_slice(&index(&[topdict]));
    out.extend_from_slice(&strings);
    out.extend_from_slice(&global);
    out.extend_from_slice(&charset);
    out.extend_from_slice(&fdselect);
    out.extend_from_slice(&chars);
    out.extend_from_slice(&fdarray);
    out.extend_from_slice(&private);
    out.extend_from_slice(&local);
    out
}

/// Type 1 encryption (Adobe Type 1 Font Format, 7.1) with the key `r` and four leading bytes.
fn encrypt(plain: &[u8], mut r: u16) -> Vec<u8> {
    let step = |&p: &u8| {
        let c = p ^ (r >> 8) as u8;
        r = (u16::from(c).wrapping_add(r))
            .wrapping_mul(52845)
            .wrapping_add(22719);
        c
    };
    [&[0; 4], plain].concat().iter().map(step).collect()
}

/// A number of a Type 1 charstring: always 5 bytes.
fn num(v: i32) -> Vec<u8> {
    [&[255], &v.to_be_bytes()[..]].concat()
}

/// The Type 1 charstring of a bar 200 units high: `start` runs before it, `higher` before its side
/// is closed.
fn bar(start: &[u8], higher: &[u8]) -> Vec<u8> {
    [
        &[num(0), num(600), vec![13]].concat(), // 0 600 hsbw
        start,
        &[num(100), num(0), vec![21], num(400), vec![6]].concat(), // rmoveto, hlineto
        &[num(200), vec![7]].concat(),                             // vlineto
        higher,
        &[num(-400), vec![6, 9, 14]].concat(), // hlineto, closepath, endchar
    ]
    .concat()
}

/// [`bar`] higher by 500 times a random number: 0 28 callothersubr pop 500 2 22 callothersubr pop
/// vlineto. Type 1 has no operator `random`; FreeType reads othersubr 28 as one (`ftdriver.h`,
/// `random-seed`).
fn random_bar() -> Vec<u8> {
    let random = [num(0), num(28), vec![12, 16, 12, 17]];
    let mul = [num(500), num(2), num(22), vec![12, 16, 12, 17, 7]];
    bar(&[], &[random.concat(), mul.concat()].concat())
}

/// The empty glyph of a Type 1 program.
fn notdef() -> Vec<u8> {
    [num(0), num(600), vec![13, 14]].concat()
}

/// A Multiple Master Type 1 program (Adobe Type 1 Font Format; TN 5015) of two masters with a
/// `BuildCharArray` of `elements` zeros, and its Length1 to Length3. The glyphs A and B are a bar 200
/// units high and higher by the array's element 0; A where `sets` puts 500 there first (othersubr
/// 24) and reads nothing. `/WeightVector` stands in the encrypted part: with one in the clear text
/// the font engine refuses the program before FreeType opens it.
pub fn array_type1(elements: usize, sets: bool) -> (Vec<u8>, [usize; 3]) {
    // 500 0 2 24 callothersubr; 0 1 25 callothersubr pop vlineto.
    let set = [num(500), num(0), num(2), num(24), vec![12, 16]].concat();
    let read = [num(0), num(1), num(25), vec![12, 16, 12, 17, 7]].concat();
    let reader = bar(&[], &read);
    let a = if sets { bar(&set, &[]) } else { reader.clone() };
    let info = "/FontInfo 3 dict dup begin\n/BlendDesignPositions [[0][1]] def\n\
        /BlendDesignMap [[[0 0][1000 1]]] def\n/BlendAxisTypes [/Weight] def\nend readonly def\n";
    let array = format!("/BuildCharArray [{}] def\n", "0 ".repeat(elements));
    type1(info, "/WeightVector [0.5 0.5] def\n", &array, [a, reader])
}

/// A Type 1 program whose glyphs A and B are [`random_bar`], and its Length1 to Length3.
pub fn random_type1() -> (Vec<u8>, [usize; 3]) {
    type1("", "", "", [random_bar(), random_bar()])
}

/// A Type 1 program (Adobe Type 1 Font Format) with the glyphs A and B, and its Length1 to Length3:
/// `info` stands in the clear text, `outer` in the encrypted part before `/Private`, `private` in it.
fn type1(info: &str, outer: &str, private: &str, [a, b]: [Vec<u8>; 2]) -> (Vec<u8>, [usize; 3]) {
    let clear = format!(
        "%!PS-AdobeFont-1.0: PdfeTestArray 001.000\n12 dict begin\n{info}\
         /FontName /PdfeTestArray def\n/Encoding StandardEncoding def\n/PaintType 0 def\n\
         /FontType 1 def\n/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n\
         /FontBBox {{0 0 1000 1000}} readonly def\n\
         currentdict end\ncurrentfile eexec\n"
    );
    let mut private = format!(
        "{outer}dup /Private 9 dict dup begin\n/RD{{string currentfile exch readstring pop}}executeonly def\n\
         /ND{{noaccess def}}executeonly def\n/NP{{noaccess put}}executeonly def\n/BlueValues [] def\n\
         /password 5839 def\n/lenIV 4 def\n{private}/Subrs 0 array ND\n\
         2 index /CharStrings 3 dict dup begin\n"
    )
    .into_bytes();
    for (name, program) in [(".notdef", notdef()), ("A", a), ("B", b)] {
        let body = encrypt(&program, 4330);
        private.extend_from_slice(format!("/{name} {} RD ", body.len()).as_bytes());
        private.extend_from_slice(&body);
        private.extend_from_slice(b" ND\n");
    }
    private.extend_from_slice(
        b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\n\
          mark currentfile closefile\n",
    );
    let body = encrypt(&private, 55665);
    let tail = [&[b'0'; 512][..], b"\ncleartomark\n"].concat();
    let lengths = [clear.len(), body.len(), tail.len()];
    ([clear.as_bytes(), &body, &tail].concat(), lengths)
}

/// A CID-keyed Type 1 program (TN 5014) whose CIDs 1 and 2 are [`random_bar`].
pub fn random_cid_type1() -> Vec<u8> {
    let glyphs = [notdef(), random_bar(), random_bar()].map(|glyph| encrypt(&glyph, 4330));
    // The CIDMap: a byte of the font dictionary and two of the charstring's offset for each CID,
    // and one more entry for the end of the last.
    let mut data = Vec::new();
    let mut at = 3 * (glyphs.len() + 1);
    for len in glyphs.iter().map(Vec::len).chain([0]) {
        data.push(0);
        data.extend_from_slice(&(at as u16).to_be_bytes());
        at += len;
    }
    data.extend(glyphs.concat());
    let mut out = format!(
        "%!PS-Adobe-3.0 Resource-CIDFont\n/CIDInit /ProcSet findresource begin\n20 dict begin\n\
         /CIDFontName /PdfeTestCidType1 def\n/CIDFontVersion 1 def\n/CIDFontType 0 def\n\
         /CIDSystemInfo 3 dict dup begin\n/Registry (Adobe) def\n/Ordering (Identity) def\n\
         /Supplement 0 def\nend def\n/FontBBox [0 0 1000 1000] def\n\
         /CIDMapOffset 0 def\n/FDBytes 1 def\n/GDBytes 2 def\n/CIDCount {} def\n\
         /FDArray 1 array\ndup 0\n%ADOBeginFontDict\n14 dict begin\n\
         /FontName /PdfeTestCidType1-0 def\n/FontType 1 def\n/PaintType 0 def\n\
         /FontMatrix [0.001 0 0 0.001 0 0] def\n%ADOBeginPrivateDict\n\
         /Private 18 dict dup begin\n/BlueValues [] def\n/password 5839 def\n/lenIV 4 def\n\
         end def\n%ADOEndPrivateDict\ncurrentdict end\n%ADOEndFontDict\nput\ndef\n\
         (Binary) {} StartData ",
        glyphs.len(),
        data.len()
    )
    .into_bytes();
    out.extend(data);
    out
}

/// Top DICT CID-keyed CFF: ROS (Adobe-Identity-0), CIDCount, charset, FDSelect,
/// CharStrings, FDArray.
fn top(out: &mut Vec<u8>, charset: i32, fdselect: i32, chars: i32, fdarray: i32, glyphs: u16) {
    int5(out, 391);
    int5(out, 392);
    int5(out, 0);
    out.extend_from_slice(&[12, 30]); // ROS
    int5(out, i32::from(glyphs));
    out.extend_from_slice(&[12, 34]); // CIDCount
    int5(out, charset);
    out.push(15); // charset
    int5(out, fdselect);
    out.extend_from_slice(&[12, 37]); // FDSelect
    int5(out, chars);
    out.push(17); // CharStrings
    int5(out, fdarray);
    out.extend_from_slice(&[12, 36]); // FDArray
}

/// The glyph of the code `code` by the `cmap` subtable (3,1) of format 4 (OpenType, `cmap`).
pub fn gid_of(data: &[u8], code: u16) -> u16 {
    let all = tables(data);
    let cmap = &all.iter().find(|(t, _)| t == b"cmap").expect("cmap").1;
    let u16_at = |at: usize| u16::from_be_bytes([cmap[at], cmap[at + 1]]);
    let u32_at =
        |at: usize| u32::from_be_bytes([cmap[at], cmap[at + 1], cmap[at + 2], cmap[at + 3]]);
    let sub = (0..usize::from(u16_at(2)))
        .map(|i| 4 + 8 * i)
        .find(|&rec| (u16_at(rec), u16_at(rec + 2)) == (3, 1))
        .map(|rec| u32_at(rec + 4) as usize)
        .expect("(3,1)");
    assert_eq!(u16_at(sub), 4, "format 4");
    let segs = usize::from(u16_at(sub + 6)) / 2;
    let ends = sub + 14;
    let starts = ends + 2 * segs + 2;
    let deltas = starts + 2 * segs;
    let ranges = deltas + 2 * segs;
    for i in 0..segs {
        if code > u16_at(ends + 2 * i) {
            continue;
        }
        let start = u16_at(starts + 2 * i);
        if code < start {
            return 0;
        }
        let delta = u16_at(deltas + 2 * i);
        let range = u16_at(ranges + 2 * i);
        if range == 0 {
            return code.wrapping_add(delta);
        }
        let at = ranges + 2 * i + usize::from(range) + 2 * usize::from(code - start);
        let gid = u16_at(at);
        return if gid == 0 { 0 } else { gid.wrapping_add(delta) };
    }
    0
}
