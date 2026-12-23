//! The 1-bit writers and strip encoders against gs 10.08.0 files. The fixtures in
//! `tests/data/onebit/` come from measure `p5_fix`: the `tiffsep1` Black plates of pages `noise`
//! and `ladder`, the `tiffsep -dBitsPerComponent=1` composite, `pbmraw` and `pngmono` of page
//! `odd`; gs is a black box.

mod common;

use common::{fixture, strips, tags};
use ifpdf_plates::{OneBitCompression, onebit_strip, pbm, png_mono, tiff_bilevel, tiff_cmyk1};

fn compression(name: &str) -> OneBitCompression {
    match name {
        "none" => OneBitCompression::None,
        "lzw" => OneBitCompression::Lzw,
        "pack" => OneBitCompression::PackBits,
        "g3" => OneBitCompression::G3,
        "g4" => OneBitCompression::G4,
        other => panic!("{other}"),
    }
}

/// The five compressions of page `noise` (K6).
const COMPRESSIONS: [&str; 5] = ["none", "lzw", "pack", "g3", "g4"];
/// The encoders K4 checks per page; the `none` file is their row source, and K6 checks it.
const NOISE: [&str; 4] = ["lzw", "pack", "g3", "g4"];
const LADDER: [&str; 3] = ["pack", "g3", "g4"];

/// K4: for every gs strip, our encoder on the rows of that strip (cut by that file's
/// RowsPerStrip from the `none` file of the page) gives the strip's bytes.
#[test]
fn k4_strips_equal_gs() {
    for (page, kinds) in [("noise", &NOISE[..]), ("ladder", &LADDER[..])] {
        let raw = strips(&fixture(&format!("{page}-none.tif"))).concat();
        for &kind in kinds {
            let file = fixture(&format!("{page}-{kind}.tif"));
            let t = tags(&file);
            let (w, rps) = (t[&256][0], t[&278][0] as usize);
            let bytes = (w as usize).div_ceil(8);
            for (i, strip) in strips(&file).iter().enumerate() {
                let rows = &raw[i * rps * bytes..((i + 1) * rps * bytes).min(raw.len())];
                let ours = onebit_strip(compression(kind), w, rows).unwrap();
                assert!(ours == *strip, "{page} {kind} strip {i}");
            }
        }
    }
}

/// Bit `x` of a packed row.
fn bit(row: &[u8], x: usize) -> u8 {
    (row[x / 8] >> (7 - x % 8)) & 1
}

/// K5: page `odd` (197 px wide, each row ends in padding) through our CMYK, PBM, PNG and
/// bilevel TIFF writers, each from another layout than its output; the PBM rows enter with
/// padding 1, and the PBM and TIFF outputs have padding 0.
#[test]
fn k5_layouts_equal_gs() {
    // The gs composite split into planes C, M, Y, K: our CMYK writer gives gs's image bytes.
    let gs = fixture("odd-cmyk1.tif");
    let t = tags(&gs);
    let (w, h) = (t[&256][0], t[&257][0]);
    let (wu, hu) = (w as usize, h as usize);
    let image = strips(&gs).concat();
    let (chunky, bytes) = ((4 * wu).div_ceil(8), wu.div_ceil(8));
    let mut planes = vec![vec![0u8; bytes * hu]; 4];
    for y in 0..hu {
        let row = &image[y * chunky..(y + 1) * chunky];
        for x in 0..wu {
            for (k, plane) in planes.iter_mut().enumerate() {
                plane[y * bytes + x / 8] |= bit(row, 4 * x + k) << (7 - x % 8);
            }
        }
    }
    let planes = [
        &planes[0][..],
        &planes[1][..],
        &planes[2][..],
        &planes[3][..],
    ];
    let ours = tiff_cmyk1(
        w,
        h,
        planes,
        [72.0, 72.0],
        OneBitCompression::None,
        None,
        u64::MAX,
    )
    .unwrap();
    assert!(strips(&ours).concat() == image, "CMYK image bytes");
    let ot = tags(&ours);
    for tag in [258, 262, 277, 284] {
        assert_eq!(ot.get(&tag), t.get(&tag), "CMYK tag {tag}");
    }
    // TIFF 6.0 section 11 defines CCITT for bilevel images: the CMYK writer refuses it.
    for ccitt in [OneBitCompression::G3, OneBitCompression::G4] {
        let refused = tiff_cmyk1(w, h, planes, [72.0, 72.0], ccitt, None, u64::MAX);
        assert!(refused.is_err(), "CMYK {ccitt:?}");
    }
    // The gs `pbmraw` rows (1 = black) into our P4 writer: the same bytes after the size line.
    let gs = fixture("odd.pbm");
    let mut lines = gs.splitn(4, |&b| b == b'\n');
    assert_eq!(lines.next(), Some(&b"P4"[..]));
    let mut size = lines.next().unwrap();
    if size.starts_with(b"#") {
        size = lines.next().unwrap();
    }
    let rows = &gs[gs.len() - bytes * hu..];
    assert_eq!(size, format!("{w} {h}").as_bytes());
    // Padding of the output is 0. The PBM input gets padding 1, which the writer must clear;
    // gs's rows have padding 0 (the expected bytes).
    assert!(wu % 8 != 0, "page odd ends each row in padding");
    let pad = 0xFFu8 >> (wu % 8);
    let mut dirty = rows.to_vec();
    for row in dirty.chunks_mut(bytes) {
        row[bytes - 1] |= pad;
    }
    let mut want = format!("P4\n{w} {h}\n").into_bytes();
    want.extend_from_slice(rows);
    assert!(pbm(w, h, &dirty).unwrap() == want, "PBM bytes");
    // gs's rows (padding 0) into our bilevel TIFF writer: inverted to 0 = black, the padding
    // would turn to 1 unless the writer clears it.
    let mut inverted: Vec<u8> = rows.iter().map(|b| !b).collect();
    for row in inverted.chunks_mut(bytes) {
        row[bytes - 1] &= !pad;
    }
    let ours = tiff_bilevel(
        w,
        h,
        rows,
        [72.0, 72.0],
        OneBitCompression::None,
        None,
        u64::MAX,
    )
    .unwrap();
    assert!(strips(&ours).concat() == inverted, "TIFF bilevel bytes");
    // The same rows into our PNG writer: IHDR and decoded pixels equal gs `pngmono`.
    let decode = |png_bytes: &[u8]| {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png_bytes.to_vec()))
            .read_info()
            .unwrap();
        let info = reader.info();
        let head = (info.width, info.height, info.bit_depth, info.color_type);
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut buf).unwrap();
        let line = frame.line_size;
        let pixels: Vec<u8> = (0..hu)
            .flat_map(|y| {
                let row = buf[y * line..(y + 1) * line].to_vec();
                (0..wu).map(move |x| bit(&row, x))
            })
            .collect();
        (head, pixels)
    };
    let ours = png_mono(w, h, &dirty, [72.0, 72.0], u64::MAX).unwrap();
    assert!(decode(&ours) == decode(&fixture("odd-mono.png")), "PNG");
}

/// K6: our bilevel writer on the rows of the gs `noise` plate turned into 1 = ink: image bytes,
/// tags and the compression tag equal gs's.
#[test]
fn k6_bilevel_writer_equals_gs() {
    let gs = fixture("noise-none.tif");
    let t = tags(&gs);
    let (w, h) = (t[&256][0], t[&257][0]);
    let image = strips(&gs).concat();
    let ink: Vec<u8> = image.iter().map(|b| !b).collect();
    for kind in COMPRESSIONS {
        let ours =
            tiff_bilevel(w, h, &ink, [72.0, 72.0], compression(kind), None, u64::MAX).unwrap();
        let ot = tags(&ours);
        let gt = tags(&fixture(&format!("noise-{kind}.tif")));
        assert_eq!(ot[&259], gt[&259], "{kind}: compression tag");
        if kind != "none" {
            continue;
        }
        assert!(strips(&ours).concat() == image, "image bytes");
        for tag in [256, 257, 258, 259, 262, 277, 282, 283, 284, 296] {
            assert_eq!(ot.get(&tag), gt.get(&tag), "tag {tag}");
        }
        let extra: Vec<_> = ot
            .keys()
            .filter(|k| !gt.contains_key(k) && **k != 34675)
            .collect();
        assert!(extra.is_empty(), "tags gs does not write: {extra:?}");
        let absent: Vec<_> = gt
            .keys()
            .filter(|k| !ot.contains_key(k) && ![254, 266, 274, 297, 305, 306].contains(*k))
            .collect();
        assert!(absent.is_empty(), "gs tags missing: {absent:?}");
    }
}
