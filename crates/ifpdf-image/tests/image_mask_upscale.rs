//! Smoothing mask upscaling: the code table = the appendix, the kernel symmetry, simple shapes,
//! the frame and the x ≡ 6, 7 (mod 8) special case.

use ifpdf_image::{kernel, table_text, upscale_mask};

//
fn appendix() -> String {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/research/24_gs_image_rules.md"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let appendix = &text[text.find("## Appendix A.").unwrap()..];
    let start = appendix.find("```text\n").unwrap() + "```text\n".len();
    let end = start + appendix[start..].find("```").unwrap();
    appendix[start..end].to_string()
}

#[test]
fn table_is_appendix_a() {
    if closed_absent("docs/research/24_gs_image_rules.md") {
        return;
    }
    assert_eq!(table_text(), appendix());
}

/// The bit (dx, dy) of the neighbourhood.
fn at(dx: i32, dy: i32) -> u32 {
    ((dy + 2) * 5 + (dx + 2)) as u32
}

/// A plane transform: a 90° rotation or a reflection in x.
fn turn(t: usize, (a, b): (f64, f64)) -> (f64, f64) {
    match t {
        0 => (-b, a),
        _ => (-a, b),
    }
}

fn map_neighbourhood(n: u32, t: usize) -> u32 {
    let mut out = 0;
    for dy in -2..=2 {
        for dx in -2..=2 {
            if n >> at(dx, dy) & 1 == 1 {
                let (x, y) = turn(t, (f64::from(dx), f64::from(dy)));
                out |= 1 << at(x as i32, y as i32);
            }
        }
    }
    out
}

fn map_block(block: u16, t: usize) -> u16 {
    let mut out = 0;
    for i in 0..4 {
        for j in 0..4 {
            if block >> (15 - (4 * i + j)) & 1 == 1 {
                let (u, v) = turn(t, (j as f64 - 1.5, i as f64 - 1.5));
                let (j2, i2) = ((u + 1.5) as usize, (v + 1.5) as usize);
                out |= 1 << (15 - (4 * i2 + j2));
            }
        }
    }
    out
}

/// §4.3: the kernel is symmetric under 90° rotations and reflections (200,000 random
/// neighbourhoods).
#[test]
fn kernel_symmetry() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..200_000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let n = (state & 0x01FF_FFFF) as u32;
        for t in 0..2 {
            assert_eq!(
                kernel(map_neighbourhood(n, t)),
                map_block(kernel(n), t),
                "neighbourhood {n:#09x}, transform {t}"
            );
        }
    }
}

/// §4.3: a single 0 is a solid 4×4 block of zeros, a single 1 is a block of ones; a straight edge
/// stays straight (all rows of the block are equal).
#[test]
fn simple_shapes() {
    let all = 0x01FF_FFFFu32;
    assert_eq!(kernel(all), 0xFFFF);
    assert_eq!(kernel(0), 0x0000);
    assert_eq!(kernel(all & !(1 << at(0, 0))), 0x0000);
    assert_eq!(kernel(1 << at(0, 0)), 0xFFFF);
    for edge in -1..=2 {
        let mut n = 0;
        for dy in -2..=2 {
            for dx in edge..=2 {
                n |= 1 << at(dx, dy);
            }
        }
        let block = kernel(n);
        let rows: Vec<u16> = (0..4).map(|i| block >> (12 - 4 * i) & 0xF).collect();
        assert!(
            rows.iter().all(|r| *r == rows[0]),
            "edge {edge}: {block:#06x}"
        );
    }
}

/// A 1×1 mask of 0 in a frame of ones is a 4×4 block of zeros; the output is 4w × 4h.
#[test]
fn frame_of_ones() {
    let out = upscale_mask(&[0x00], 1, 1, 1);
    assert_eq!(out, vec![0x00; 4]);
    let out = upscale_mask(&[0x80], 1, 1, 1);
    assert_eq!(out, vec![0xF0; 4]);
    assert_eq!(upscale_mask(&[0; 6], 9, 3, 2).len(), 5 * 12);
}

/// §4.3: at x ≡ 6 (mod 8) the bit N(+2, −2) counts as 0, at x ≡ 7 also N(+1, −2). A neighbourhood
/// where this changes the block is put into columns 2, 6 and 7: in column 2 the block is the kernel
/// of the neighbourhood, in 6 and 7 it is the kernel with zeroed bits (a 'no' rollback would give
/// equality).
#[test]
fn upper_right_bits_unread_at_six_and_seven() {
    // It looks for a neighbourhood where zeroing N(+1, −2) and N(+2, −2) changes the block.
    let mut found = None;
    for n in 0..(1u32 << 25) {
        if n >> at(1, -2) & 1 == 1
            && n >> at(2, -2) & 1 == 1
            && kernel(n) != kernel(n & !(1 << at(2, -2)))
        {
            found = Some(n);
            break;
        }
    }
    let n = found.expect("neighbourhood");
    // A 16 × 5 mask: the neighbourhood around (x, 2) for x = 2, 6, 7.
    for x in [2usize, 6, 7] {
        let mut bits = vec![0u8; 2 * 5];
        for dy in -2..=2i32 {
            for dx in -2..=2i32 {
                let (cx, cy) = (x as i32 + dx, 2 + dy);
                if n >> at(dx, dy) & 1 == 1 {
                    bits[cy as usize * 2 + cx as usize / 8] |= 0x80 >> (cx % 8);
                }
            }
        }
        // The columns outside the window are ones, like the frame, so that the window is the same.
        for y in 0..5usize {
            for cx in 0..16usize {
                if (cx as i32 - x as i32).abs() > 2 {
                    bits[y * 2 + cx / 8] |= 0x80 >> (cx % 8);
                }
            }
        }
        let out = upscale_mask(&bits, 16, 5, 2);
        let mut block = 0u16;
        for i in 0..4 {
            for j in 0..4 {
                let (ox, oy) = (4 * x + j, 8 + i);
                if out[oy * 8 + ox / 8] >> (7 - ox % 8) & 1 == 1 {
                    block |= 1 << (15 - (4 * i + j));
                }
            }
        }
        let expected = match x % 8 {
            6 => kernel(n & !(1 << at(2, -2))),
            7 => kernel(n & !((1 << at(1, -2)) | (1 << at(2, -2)))),
            _ => kernel(n),
        };
        assert_eq!(block, expected, "column {x}");
    }
}

/// Whether the closed directory `path` starts with is absent, as in the public tree; if
/// so, prints the skip line.
fn closed_absent(path: &str) -> bool {
    let dir: String = path.split_inclusive('/').take(2).collect();
    let absent = !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .is_dir();
    if absent {
        eprintln!("skipped: {path} is not in this tree");
    }
    absent
}
