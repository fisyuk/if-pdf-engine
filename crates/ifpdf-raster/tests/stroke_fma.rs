//! A table of hard `mul_add` triples: exact products, sums at half an ulp, overflow, underflow, the
//! sign of zero, the §0.1 numbers and double-rounding traps (`fmaf` through `double` and `fma` with
//! a 64-bit mantissa pass all other rows). The expected bits are an exact rational count with one
//! rounding; on arm64 (hardware FMA) all matched. On Windows FMA3 is switched off before the table
//! (`_set_FMA3_enable(0)`, UCRT): the software branch of `fma`/`fmaf` is checked. The file is
//! separate: the flag acts on the whole process.
//!

use std::hint::black_box;

#[cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]
unsafe extern "C" {
    fn _set_FMA3_enable(flag: i32) -> i32;
}

fn software_branch() {
    #[cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]
    // SAFETY: a UCRT function without pointers; it changes only the choice of the `fma` branch of
    // the process.
    unsafe {
        _set_FMA3_enable(0);
    }
}

const F32: &[(u32, u32, u32, u32)] = &[
    (0x40400000, 0x40a00000, 0x00000000, 0x41700000),
    (0x3fc00000, 0x3fc00000, 0xc0100000, 0x00000000),
    (0x3f800800, 0x3f800800, 0xbf800000, 0x3a000400),
    (0x3f800800, 0x3f7ff000, 0xbf800000, 0xb3800000),
    (0xbf800800, 0x3f800800, 0x3f800000, 0xba000400),
    (0x3f800001, 0x3f800001, 0x00000000, 0x3f800002),
    (0x3f800003, 0x3f800001, 0xa8800000, 0x3f800004),
    (0x3dcccccd, 0x3dcccccd, 0xbc23d70b, 0xafe147ae),
    (0x3eaaaaab, 0x40400000, 0xbf800000, 0x33000000),
    (0x3f75c28f, 0x3f75c28f, 0x3da0902e, 0x3f7fffff),
    (0x3f75c28f, 0xbf75c28f, 0x3da0902e, 0xbf57dbf4),
    (0x3f19999a, 0x3f19999a, 0x3f23d70b, 0x3f800001),
    (0x7f7fffff, 0x40000000, 0xff7fffff, 0x7f7fffff),
    (0x7f7fffff, 0x3f800001, 0x00000000, 0x7f800000),
    (0x7f000000, 0x40000000, 0xff000000, 0x7f000000),
    (0x1a000000, 0x1a000000, 0x00000000, 0x00000000),
    (0x1a400000, 0x1a000000, 0x00000000, 0x00000001),
    (0x1a000000, 0x1a000000, 0x00000001, 0x00000002),
    (0x1c800000, 0x1c800000, 0x80000200, 0x00000000),
    (0x00800000, 0x3f000000, 0x00000001, 0x00400001),
    (0x80000000, 0x3f800000, 0x00000000, 0x00000000),
    (0x00000000, 0xbf800000, 0x80000000, 0x80000000),
    (0x3f800000, 0x3f800000, 0xbf800000, 0x00000000),
    (0x3f800800, 0x3f800800, 0x17800000, 0x3f801001),
];
const F64: &[(u64, u64, u64, u64)] = &[
    (
        0x4008000000000000,
        0x4014000000000000,
        0x0000000000000000,
        0x402e000000000000,
    ),
    (
        0x3ff0000002000000,
        0x3ff0000002000000,
        0xbff0000000000000,
        0x3e50000001000000,
    ),
    (
        0x3ff0000002000000,
        0x3feffffffc000000,
        0xbff0000000000000,
        0xbc90000000000000,
    ),
    (
        0x3ff0000000000001,
        0x3ff0000000000001,
        0x0000000000000000,
        0x3ff0000000000002,
    ),
    (
        0x3fb999999999999a,
        0x3fb999999999999a,
        0xbf847ae147ae147c,
        0xbc2eb851eb851eb8,
    ),
    (
        0x3fd5555555555555,
        0x4008000000000000,
        0xbff0000000000000,
        0xbc90000000000000,
    ),
    (
        0xc008000000000000,
        0x3fe6666666666666,
        0x4000cccccccccccd,
        0x3cb0000000000000,
    ),
    (
        0xbff0000000000000,
        0x402bb22d0e560418,
        0x402bb2b020c49ba6,
        0x3f50624dd2f1c000,
    ),
    (
        0x41b1e1a300000000,
        0x41b1e1a300000000,
        0x4381c37937e08000,
        0x438bc16d674ec800,
    ),
    (
        0x7fefffffffffffff,
        0x4000000000000000,
        0xffefffffffffffff,
        0x7fefffffffffffff,
    ),
    (
        0x7fe0000000000000,
        0x4000000000000000,
        0xffe0000000000000,
        0x7fe0000000000000,
    ),
    (
        0x1e30000000000000,
        0x1e80000000000000,
        0x0000000000000000,
        0x0000000000000000,
    ),
    (
        0x1e38000000000000,
        0x1e80000000000000,
        0x0000000000000000,
        0x0000000000000001,
    ),
    (
        0x1e30000000000000,
        0x1e80000000000000,
        0x0000000000000001,
        0x0000000000000002,
    ),
    (
        0x0010000000000000,
        0x3fe0000000000000,
        0x0000000000000001,
        0x0008000000000001,
    ),
    (
        0x8000000000000000,
        0x3ff0000000000000,
        0x0000000000000000,
        0x0000000000000000,
    ),
    (
        0x0000000000000000,
        0xbff0000000000000,
        0x8000000000000000,
        0x8000000000000000,
    ),
    (
        0x3ff0000002000000,
        0x3ff0000004000000,
        0x3370000000000000,
        0x3ff0000006000001,
    ),
];

#[test]
fn fma_hard_triples() {
    software_branch();
    let mut bad = Vec::new();
    for &(a, b, c, want) in F32 {
        let (x, y, z) = (f32::from_bits(a), f32::from_bits(b), f32::from_bits(c));
        let got = black_box(x).mul_add(black_box(y), black_box(z)).to_bits();
        if got != want {
            bad.push(format!(
                "f32 {a:08x} {b:08x} {c:08x}: {got:08x}, ждали {want:08x}"
            ));
        }
    }
    for &(a, b, c, want) in F64 {
        let (x, y, z) = (f64::from_bits(a), f64::from_bits(b), f64::from_bits(c));
        let got = black_box(x).mul_add(black_box(y), black_box(z)).to_bits();
        if got != want {
            bad.push(format!(
                "f64 {a:016x} {b:016x} {c:016x}: {got:016x}, ждали {want:016x}"
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Fused and separate diverge on every 'half ulp' row: the table checks exactly the fusing, not the
/// multiplication. The f32 trap: `fmaf` through `double` diverges from the fused one — the table
/// catches double rounding too.
#[test]
fn fused_differs_from_separate() {
    let a = black_box(1.0f32 + 2.0f32.powi(-12));
    assert_ne!(a.mul_add(a, -1.0).to_bits(), (a * a - 1.0).to_bits());
    let c = black_box(2.0f32.powi(-80));
    let via_double = (f64::from(a) * f64::from(a) + f64::from(c)) as f32;
    assert_ne!(a.mul_add(a, c).to_bits(), via_double.to_bits());
    let d = black_box(1.0f64 + 2.0f64.powi(-27));
    assert_ne!(d.mul_add(d, -1.0).to_bits(), (d * d - 1.0).to_bits());
}
