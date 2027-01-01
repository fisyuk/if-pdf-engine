//! Plate files byte for byte as before the task. The new writers by rows give the same bytes with
//! any cutting of rows and any number of threads.
//!
//!
//!
//! Printing the sums — `PDFE_PLATES_PRINT=1 cargo test -p ifpdf-plates --test stream --
//! --nocapture`.

use std::io::{Cursor, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::Duration;

use ifpdf_plates::{
    Bits, Equivalent, Error, FileContent, FileFormat, FileSpec, Ink, OneBitCompression, PageWriter,
    PlateSpec, Screen, ScreenInk, TiffCompression, jpeg_gray, png_gray, tiff_bilevel,
    tiff_composite, tiff_gray,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// An 8-bit plate: rows of runs (ink, run width from the row), noise and empty ones.
fn plate8(w: usize, h: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut out = vec![0u8; w * h];
    for (y, row) in out.chunks_mut(w).enumerate() {
        match y % 5 {
            0 => {}
            1 | 2 => {
                let run = 1 + (rng.next() % 97) as usize;
                let mut v = rng.next() as u8;
                for (x, px) in row.iter_mut().enumerate() {
                    if x % run == 0 {
                        v = rng.next() as u8;
                    }
                    *px = v;
                }
            }
            3 => row.iter_mut().for_each(|px| *px = rng.next() as u8),
            _ => row.fill((y % 256) as u8),
        }
    }
    out
}

fn plate16(w: usize, h: usize, seed: u64) -> Vec<u16> {
    let bytes = plate8(w, h, seed);
    let mut rng = Rng(seed ^ 0x9e37);
    bytes
        .iter()
        .map(|&v| (u16::from(v) << 8) | (rng.next() as u16 & 0x0f))
        .collect()
}

/// Case files: name and writer bytes.
fn cases() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let lzw = TiffCompression::Lzw;
    let raw = TiffCompression::None;
    // 517 row bytes — 126 rows per TIFF strip, 3 strips; 4000 — 16 rows, 44 strips.
    for (w, h) in [(517u32, 300u32), (4000, 700), (1, 1), (70_000, 3)] {
        let ink = plate8(w as usize, h as usize, u64::from(w) * 31 + u64::from(h));
        for (name, c) in [("lzw", lzw), ("raw", raw)] {
            out.push((
                format!("tiff8 {name} {w}x{h}"),
                tiff_gray(w, h, Ink::U8(&ink), 300, c, u64::MAX).unwrap(),
            ));
        }
        out.push((
            format!("tiff8 empty {w}x{h}"),
            tiff_gray(w, h, Ink::Empty(Bits::Eight), 300, lzw, u64::MAX).unwrap(),
        ));
        out.push((
            format!("png8 {w}x{h}"),
            png_gray(w, h, Ink::U8(&ink), 300, u64::MAX).unwrap(),
        ));
        if w <= 65_500 {
            for q in [75u8, 100] {
                out.push((
                    format!("jpeg q{q} {w}x{h}"),
                    jpeg_gray(w, h, Ink::U8(&ink), 300, q).unwrap(),
                ));
            }
        }
    }
    for (w, h) in [(300u32, 250u32), (2000, 90)] {
        let ink = plate16(w as usize, h as usize, u64::from(w) + 7);
        out.push((
            format!("tiff16 lzw {w}x{h}"),
            tiff_gray(w, h, Ink::U16(&ink), 600, lzw, u64::MAX).unwrap(),
        ));
        out.push((
            format!("tiff16 empty {w}x{h}"),
            tiff_gray(w, h, Ink::Empty(Bits::Sixteen), 600, lzw, u64::MAX).unwrap(),
        ));
        out.push((
            format!("png16 {w}x{h}"),
            png_gray(w, h, Ink::U16(&ink), 600, u64::MAX).unwrap(),
        ));
        out.push((
            format!("png16 empty {w}x{h}"),
            png_gray(w, h, Ink::Empty(Bits::Sixteen), 600, u64::MAX).unwrap(),
        ));
    }
    // Composite: four process plates, a spot ink with an equivalent and an empty plate.
    let (w, h) = (611u32, 333u32);
    let plates: Vec<Vec<u8>> = (0..5)
        .map(|i| plate8(w as usize, h as usize, 100 + i))
        .collect();
    let mut inks: Vec<(Ink<'_>, Equivalent)> = plates
        .iter()
        .take(4)
        .zip(Equivalent::PROCESS)
        .map(|(p, e)| (Ink::U8(p), e))
        .collect();
    inks.push((Ink::U8(&plates[4]), Equivalent([1000, 20000, 32760, 500])));
    inks.push((Ink::Empty(Bits::Eight), Equivalent([32760, 32760, 0, 0])));
    for (name, c) in [("lzw", lzw), ("raw", raw)] {
        out.push((
            format!("composite {name} {w}x{h}"),
            tiff_composite(w, h, &inks, 1200, c, u64::MAX).unwrap(),
        ));
    }
    out
}

const EXPECTED: &[(&str, &str)] = &[
    (
        "tiff8 lzw 517x300",
        "62a04a97807b74bb51826e6bfc4c9a3da5de29de5904031fbcda5efa1928b3e8",
    ),
    (
        "tiff8 raw 517x300",
        "d4c8f120f5896da7f3db8e4f8bca19d836079eeb9b5eb23f032554ae0a13e935",
    ),
    (
        "tiff8 empty 517x300",
        "c3d5d7a821915e9f206964602ba4f00e9e0ffe1e421f9cc0d5b086e9b6602284",
    ),
    (
        "png8 517x300",
        "5ed7932c4ddb19ed0c954da4934f819b3b28e4b37b9afc25c4b1435309d535c4",
    ),
    (
        "jpeg q75 517x300",
        "627003d52e0c878a7f32318a19b6db4b650237895743b67d38bbd0f62009e87d",
    ),
    (
        "jpeg q100 517x300",
        "cd361760dfd5ac711044af60b71648b6e24e5c6017b942ea805c171e78d348e3",
    ),
    (
        "tiff8 lzw 4000x700",
        "9dd803ea4ea12ad0808242692937490bbec206577534ffe33a47a7fe803bf06f",
    ),
    (
        "tiff8 raw 4000x700",
        "187ff8d17ed62da8eb4efeebd613d78b6554713371e672df67b0c1851f629760",
    ),
    (
        "tiff8 empty 4000x700",
        "861853067dacdef8427afb1864ff86ed51f8f7b73a4ebef6de1e6f2078544bb1",
    ),
    (
        "png8 4000x700",
        "abde5d81d3db762d06b3f211fb1a1ff5d7e86c1493cea169ff60b26199570212",
    ),
    (
        "jpeg q75 4000x700",
        "43948fd049f66fea5d028a101ac5c001d6fcab8db51cb26f53c78e907dd52dbe",
    ),
    (
        "jpeg q100 4000x700",
        "a7e0eda61a24d4904945e125923d55e716acbd6744cd64a37b17cb3b46fa2f26",
    ),
    (
        "tiff8 lzw 1x1",
        "f7f09754e14046574f74b90ad80aed3c0f25b95517a05b0b3758670f25b5a286",
    ),
    (
        "tiff8 raw 1x1",
        "0330cf8c560f26843f36a1a81befea6e764ce0849b7f4f14c9299223a17c97f0",
    ),
    (
        "tiff8 empty 1x1",
        "f7f09754e14046574f74b90ad80aed3c0f25b95517a05b0b3758670f25b5a286",
    ),
    (
        "png8 1x1",
        "97b9fadc55cb19d070046e090705c9ff7fe65b3ddcafe27fb761d0e14f531b30",
    ),
    (
        "jpeg q75 1x1",
        "7701a311d63fe22b884c6172447f72a9341a05d52c51eb45b686ad56e4289ea9",
    ),
    (
        "jpeg q100 1x1",
        "25a0564902573ac765802f04761d69f8acc4e28da1dadb7247902c30c087bb09",
    ),
    (
        "tiff8 lzw 70000x3",
        "17bed07de45ba83a9d1a893f30ee134e5f03b8a17aa322e1737fa9df4d6a413a",
    ),
    (
        "tiff8 raw 70000x3",
        "62129c40d4a6ba5710eb696b384ab47c662000bb7370318124e069d028f473f0",
    ),
    (
        "tiff8 empty 70000x3",
        "68d942b1133162f21425b8a67c20dca4948f96288c817b0cda55811931d07c54",
    ),
    (
        "png8 70000x3",
        "39424a4ad717d7a99cfc318de1735d143ba855f143ecca07a801394b9840e84a",
    ),
    (
        "tiff16 lzw 300x250",
        "e5d46b4163c0d48566cd93cc03ab8d339d52115a528fda16fa1748e1f7dd2e70",
    ),
    (
        "tiff16 empty 300x250",
        "176485f388c8b08aa57e05582d523566493ace0a7856f9408d3433e528106543",
    ),
    (
        "png16 300x250",
        "ae37447327a8e2428b5fe1c52e50f7541205baa7bb88a5c73fdf525a2c05bbc0",
    ),
    (
        "png16 empty 300x250",
        "6212f78459421f0bf8abc9d6c1576bacbed428cc3821823146916cfb6d98bd45",
    ),
    (
        "tiff16 lzw 2000x90",
        "ef635f5f4f0d5ef707dc06e97cb445a0f2198a88e63d6a63047c12f2e597e6b7",
    ),
    (
        "tiff16 empty 2000x90",
        "80c3303f84f703587bc7007e328073abf76d00af013b4f796645e0f8762d6075",
    ),
    (
        "png16 2000x90",
        "343fb7336c9034312b1680e20cfbd2773da100e89d24934075c38c8885acd5b0",
    ),
    (
        "png16 empty 2000x90",
        "d0c63e183ae38a28ca743e7612cc3c150f408a58cefa360d742222af3acac5c6",
    ),
    (
        "composite lzw 611x333",
        "ed508727e0cc6e728c979549c839978a3882e72a2dc4419d87ad8f030deeef46",
    ),
    (
        "composite raw 611x333",
        "6109233c4f8f299ff713d94a4ad4f982dd6b4bff481a20586d83b824deb5c0c8",
    ),
];

#[test]
fn files_are_the_bytes_before_s1_36() {
    let got: Vec<(String, String)> = cases()
        .into_iter()
        .map(|(name, bytes)| (name, gsref::hex(&gsref::sha256(&bytes))))
        .collect();
    if std::env::var_os("PDFE_PLATES_PRINT").is_some() {
        for (name, sum) in &got {
            println!("    (\"{name}\", \"{sum}\"),");
        }
    }
    let expected: Vec<(String, String)> = EXPECTED
        .iter()
        .map(|(n, s)| (n.to_string(), s.to_string()))
        .collect();
    assert_eq!(got, expected);
}

/// Row cuttings: whole, by 1, 2, 7, 64 and a random one (the seed is in the error text).
fn cuts(h: u32, seed: u64) -> Vec<(String, Vec<u32>)> {
    let mut out = vec![("целиком".to_string(), vec![h])];
    for step in [1u32, 2, 7, 64] {
        let mut parts = Vec::new();
        let mut left = h;
        while left > 0 {
            let n = step.min(left);
            parts.push(n);
            left -= n;
        }
        out.push((format!("by {step}"), parts));
    }
    let mut rng = Rng(seed);
    let mut parts = Vec::new();
    let mut left = h;
    while left > 0 {
        let n = (1 + rng.next() % 150) as u32;
        let n = n.min(left);
        parts.push(n);
        left -= n;
    }
    out.push((format!("random, seed {seed}"), parts));
    out
}

/// A page through [`PageWriter`]: files `files` (content, format), the cutting `parts`, `threads`
/// threads; the bytes of the files in order.
#[allow(clippy::too_many_arguments)]
fn page(
    w: u32,
    h: u32,
    ppi: u32,
    specs: &[PlateSpec],
    plates: &[Ink<'_>],
    files: &[(FileContent, FileFormat)],
    parts: &[u32],
    threads: usize,
) -> Result<Vec<Vec<u8>>, Error> {
    let outs = files
        .iter()
        .map(|&(content, format)| FileSpec::new(content, format, Cursor::new(Vec::new())))
        .collect();
    let mut writer = PageWriter::new(w, h, ppi, specs.to_vec(), outs, threads, u64::MAX)?;
    let mut y0 = 0u32;
    for &n in parts {
        let band: Vec<Ink<'_>> = plates
            .iter()
            .map(|ink| {
                let (a, b) = ((y0 * w) as usize, ((y0 + n) * w) as usize);
                match ink {
                    Ink::U8(data) => Ink::U8(&data[a..b]),
                    Ink::U16(data) => Ink::U16(&data[a..b]),
                    Ink::Empty(bits) => Ink::Empty(*bits),
                }
            })
            .collect();
        writer.rows(y0, n, &band)?;
        y0 += n;
    }
    let files = writer.finish()?;
    Ok(files
        .into_iter()
        .map(|(cursor, len)| {
            let bytes = cursor.into_inner();
            assert_eq!(bytes.len() as u64, len, "file length");
            bytes
        })
        .collect())
}

/// R5, A8: a page of six 8-bit plates in TIFF LZW, uncompressed TIFF, PNG, JPEG and the composite —
/// with any cutting of rows and 1 or 4 threads each file is byte for byte equal to the single-file
/// function (the support is the `EXPECTED` sums above).
#[test]
fn page_writer_is_the_single_file_writers_8() {
    let (w, h) = (523u32, 389u32);
    let data: Vec<Vec<u8>> = (0..5)
        .map(|i| plate8(w as usize, h as usize, 500 + i))
        .collect();
    let mut plates: Vec<Ink<'_>> = data.iter().map(|d| Ink::U8(d)).collect();
    plates.insert(2, Ink::Empty(Bits::Eight));
    let equivalents = [
        Some(Equivalent::PROCESS[0]),
        Some(Equivalent::PROCESS[1]),
        Some(Equivalent::PROCESS[2]),
        Some(Equivalent::PROCESS[3]),
        Some(Equivalent([1000, 20000, 32760, 500])),
        None,
    ];
    let specs: Vec<PlateSpec> = equivalents
        .iter()
        .map(|&equivalent| PlateSpec {
            bits: Bits::Eight,
            equivalent,
        })
        .collect();
    let lzw = FileFormat::Tiff(TiffCompression::Lzw);
    let files = vec![
        (FileContent::Plate(0), lzw),
        (FileContent::Plate(1), FileFormat::Png),
        (FileContent::Plate(2), lzw),
        (FileContent::Plate(3), FileFormat::Jpeg { quality: 80 }),
        (
            FileContent::Plate(4),
            FileFormat::Tiff(TiffCompression::None),
        ),
        (FileContent::Plate(5), lzw),
        (FileContent::Composite, lzw),
    ];
    let one = |i: usize, format: FileFormat| -> Vec<u8> {
        match format {
            FileFormat::Tiff(c) => tiff_gray(w, h, plates[i], 300, c, u64::MAX).unwrap(),
            FileFormat::Png => png_gray(w, h, plates[i], 300, u64::MAX).unwrap(),
            FileFormat::Jpeg { quality } => jpeg_gray(w, h, plates[i], 300, quality).unwrap(),
            FileFormat::Pam => unreachable!("PAM — only the composite"),
            FileFormat::Psd => unreachable!("PSD — only the channel file"),
            FileFormat::Bilevel(_) => unreachable!("a 1-bit file has its own test"),
        }
    };
    let composite: Vec<(Ink<'_>, Equivalent)> = plates
        .iter()
        .zip(&equivalents)
        .filter_map(|(ink, e)| e.map(|e| (*ink, e)))
        .collect();
    let expected: Vec<Vec<u8>> = files
        .iter()
        .map(|&(content, format)| match content {
            FileContent::Plate(i) => one(i, format),
            FileContent::Composite => {
                tiff_composite(w, h, &composite, 300, TiffCompression::Lzw, u64::MAX).unwrap()
            }
        })
        .collect();
    for (name, parts) in cuts(h, 0x5136) {
        for threads in [1, 4] {
            let got = page(w, h, 300, &specs, &plates, &files, &parts, threads).unwrap();
            for (k, (g, e)) in got.iter().zip(&expected).enumerate() {
                assert!(
                    g == e,
                    "file {k} ({:?}), {name}, threads {threads}",
                    files[k]
                );
            }
        }
    }
}

/// The same at 16 bits: TIFF LZW and PNG (big-endian), an empty plate.
#[test]
fn page_writer_is_the_single_file_writers_16() {
    let (w, h) = (301u32, 257u32);
    let a = plate16(w as usize, h as usize, 9);
    let b = plate16(w as usize, h as usize, 10);
    let plates = [Ink::U16(&a), Ink::Empty(Bits::Sixteen), Ink::U16(&b)];
    let specs = [PlateSpec {
        bits: Bits::Sixteen,
        equivalent: None,
    }; 3];
    let lzw = FileFormat::Tiff(TiffCompression::Lzw);
    let files = vec![
        (FileContent::Plate(0), lzw),
        (FileContent::Plate(1), lzw),
        (FileContent::Plate(2), FileFormat::Png),
        (FileContent::Plate(0), FileFormat::Png),
    ];
    let expected = vec![
        tiff_gray(w, h, plates[0], 600, TiffCompression::Lzw, u64::MAX).unwrap(),
        tiff_gray(w, h, plates[1], 600, TiffCompression::Lzw, u64::MAX).unwrap(),
        png_gray(w, h, plates[2], 600, u64::MAX).unwrap(),
        png_gray(w, h, plates[0], 600, u64::MAX).unwrap(),
    ];
    for (name, parts) in cuts(h, 0x16) {
        for threads in [1, 4] {
            let got = page(w, h, 600, &specs, &plates, &files, &parts, threads).unwrap();
            assert!(got == expected, "{name}, threads {threads}");
        }
    }
}

/// BigTIFF (R5): a grey plate 8 and 16 bit and the composite are read by the `gsref` reader with
/// the same samples; `tiffinfo -D` (libtiff), if present, reads and decompresses without an error.
#[test]
fn bigtiff_reads_back() {
    let (w, h) = (700u32, 300u32);
    let a = plate8(w as usize, h as usize, 77);
    let b = plate16(w as usize, h as usize, 78);
    let specs = [
        PlateSpec {
            bits: Bits::Eight,
            equivalent: Some(Equivalent::PROCESS[1]),
        },
        PlateSpec {
            bits: Bits::Sixteen,
            equivalent: None,
        },
    ];
    let lzw = FileFormat::Tiff(TiffCompression::Lzw);
    let mut outs = Vec::new();
    for content in [
        FileContent::Plate(0),
        FileContent::Plate(1),
        FileContent::Composite,
    ] {
        let mut spec = FileSpec::new(content, lzw, Cursor::new(Vec::new()));
        spec.force_big = true;
        outs.push(spec);
    }
    let mut writer = PageWriter::new(w, h, 300, specs.to_vec(), outs, 3, u64::MAX).unwrap();
    writer
        .rows(0, 100, &[Ink::U8(&a[..70_000]), Ink::U16(&b[..70_000])])
        .unwrap();
    writer
        .rows(100, 200, &[Ink::U8(&a[70_000..]), Ink::U16(&b[70_000..])])
        .unwrap();
    let files: Vec<Vec<u8>> = writer
        .finish()
        .unwrap()
        .into_iter()
        .map(|(c, _)| c.into_inner())
        .collect();
    for (k, file) in files.iter().enumerate() {
        assert_eq!(&file[..8], b"II\x2b\x00\x08\x00\x00\x00", "BigTIFF header");
        let mut at = |from: u64, n: usize| file[from as usize..from as usize + n].to_vec();
        assert_bigtiff_aligned(&mut at, &format!("файл {k}"));
    }
    let gray = gsref::read::tiff(&files[0], u64::MAX).unwrap();
    assert_eq!((gray.width, gray.height), (w, h));
    assert_eq!(gray.ink, gsref::Samples::U8(a.clone()));
    let gray = gsref::read::tiff(&files[1], u64::MAX).unwrap();
    assert_eq!(gray.ink, gsref::Samples::U16(b.clone()));
    let (cw, ch, cmyk) = gsref::read::tiff_composite(&files[2], u64::MAX).unwrap();
    assert_eq!((cw, ch), (w, h));
    let magenta: Vec<u8> = cmyk.chunks(4).map(|px| px[1]).collect();
    assert_eq!(magenta, a);
    let tiffinfo = std::path::Path::new("/opt/homebrew/bin/tiffinfo");
    if tiffinfo.exists() {
        let dir = std::env::temp_dir().join(format!("s136-bigtiff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (k, file) in files.iter().enumerate() {
            let path = dir.join(format!("{k}.tif"));
            std::fs::write(&path, file).unwrap();
            let out = std::process::Command::new(tiffinfo)
                .arg("-D")
                .arg(&path)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "tiffinfo {k}: {text}");
            assert!(text.contains("Image Width: 700"), "tiffinfo {k}: {text}");
            assert!(
                !text.to_lowercase().contains("error"),
                "tiffinfo {k}: {text}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Wrong calls and the page's shared ceiling.
#[test]
fn page_writer_usage_and_shared_cap() {
    let (w, h) = (64u32, 40u32);
    let a = plate8(w as usize, h as usize, 5);
    let specs = vec![
        PlateSpec {
            bits: Bits::Eight,
            equivalent: None,
        };
        2
    ];
    let new = |cap: u64| {
        let outs = (0..2)
            .map(|i| {
                FileSpec::new(
                    FileContent::Plate(i),
                    FileFormat::Tiff(TiffCompression::None),
                    Cursor::new(Vec::new()),
                )
            })
            .collect();
        PageWriter::new(w, h, 72, specs.clone(), outs, 2, cap)
    };
    let mut writer = new(u64::MAX).unwrap();
    let usage = |r: Result<(), Error>| assert!(matches!(r, Err(Error::Usage(_))), "{r:?}");
    usage(writer.rows(1, 1, &[Ink::U8(&a[..64]), Ink::U8(&a[..64])]));
    usage(writer.rows(0, 1, &[Ink::U8(&a[..64])]));
    usage(writer.rows(0, 2, &[Ink::U8(&a[..64]), Ink::U8(&a[..128])]));
    usage(writer.rows(0, 41, &[Ink::Empty(Bits::Eight), Ink::Empty(Bits::Eight)]));
    usage(writer.rows(0, 1, &[Ink::U8(&a[..64]), Ink::Empty(Bits::Sixteen)]));
    writer
        .rows(0, 1, &[Ink::U8(&a[..64]), Ink::U8(&a[..64])])
        .unwrap();
    assert!(matches!(writer.finish(), Err(Error::Usage(_))));
    // One file — 2,560 bytes of samples and a header: both do not fit the 4 KiB ceiling.
    let mut writer = new(4096).unwrap();
    let full = [Ink::U8(&a), Ink::U8(&a)];
    let result = writer
        .rows(0, h, &full)
        .and_then(|()| writer.finish().map(drop));
    assert_eq!(result, Err(Error::Cap { cap: 4096 }));
    let mut writer = new(16 << 10).unwrap();
    writer.rows(0, h, &full).unwrap();
    let files = writer.finish().unwrap();
    assert_eq!(files.len(), 2);
}

/// The `u16`/`u64` word little-endian from the start of `bytes`.
fn le(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .rev()
        .fold(0u64, |acc, &b| (acc << 8) | u64::from(b))
}

/// BigTIFF (BigTIFF Design: 'All values must begin at an 8-byte-aligned address'): the IFD and
/// values outside an entry — from an 8-byte boundary. `at(from, n)` — the file bytes. The result
/// is the IFD offset.
fn assert_bigtiff_aligned(at: &mut dyn FnMut(u64, usize) -> Vec<u8>, name: &str) -> u64 {
    let ifd = le(&at(8, 8));
    assert_eq!(ifd % 8, 0, "{name}: IFD at {ifd}");
    let count = le(&at(ifd, 8));
    for k in 0..count {
        let entry = at(ifd + 8 + 20 * k, 20);
        let (tag, kind, n) = (le(&entry[..2]), le(&entry[2..4]), le(&entry[4..12]));
        let size = match kind {
            3 => 2,
            4 => 4,
            5 | 16 => 8,
            other => panic!("{name}: tag {tag}, type {other}"),
        } * n;
        if size > 8 {
            let value = le(&entry[12..20]);
            assert_eq!(value % 8, 0, "{name}: the value of tag {tag} at {value}");
        }
    }
    ifd
}

/// `f` in its own thread with a time limit: a pool hang is a red test, not an endless run.
///
fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(value) => value,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("hung: no result in {seconds} s")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("a panic instead of a result")
        }
    }
}

/// The library's `threads` has no upper limit — the wait window is counted with saturation;
/// the bytes are as with one thread, without a hang and overflow.
#[test]
fn threads_without_upper_bound_write_the_same_bytes() {
    let run = |threads: usize| {
        within(120, move || {
            let (w, h) = (700u32, 300u32);
            let a = plate8(w as usize, h as usize, 41);
            let b = plate8(w as usize, h as usize, 42);
            let plates = [Ink::U8(&a), Ink::U8(&b)];
            let specs = [
                PlateSpec {
                    bits: Bits::Eight,
                    equivalent: Some(Equivalent::PROCESS[0]),
                },
                PlateSpec {
                    bits: Bits::Eight,
                    equivalent: Some(Equivalent::PROCESS[3]),
                },
            ];
            let lzw = FileFormat::Tiff(TiffCompression::Lzw);
            let files = [
                (FileContent::Plate(0), lzw),
                (FileContent::Plate(1), FileFormat::Png),
                (FileContent::Composite, lzw),
            ];
            page(w, h, 300, &specs, &plates, &files, &[100, 200], threads)
        })
    };
    let one = run(1).unwrap();
    for threads in [usize::MAX, (1usize << 61) - 1, usize::MAX / 8 + 1] {
        assert!(run(threads).unwrap() == one, "threads {threads}");
    }
}

/// A sink in memory: a panic (`panic`) or a write refusal with the text `text` when the file grows
/// past `after` bytes.
struct Brittle {
    inner: Cursor<Vec<u8>>,
    after: u64,
    panic: bool,
    text: &'static str,
}

impl Brittle {
    fn new(after: u64, panic: bool, text: &'static str) -> Brittle {
        Brittle {
            inner: Cursor::new(Vec::new()),
            after,
            panic,
            text,
        }
    }
}

impl Write for Brittle {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.inner.position() + data.len() as u64 > self.after {
            if self.panic {
                panic!("test probe: sink {} panics", self.text);
            }
            return Err(std::io::Error::other(self.text));
        }
        self.inner.write(data)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Brittle {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// A page `w × h` with one plate `ink` into files `files` with `Brittle` sinks.
fn brittle_page(
    w: u32,
    h: u32,
    ink: &[u8],
    files: Vec<(FileFormat, Brittle)>,
    threads: usize,
) -> Result<(), Error> {
    let specs = vec![PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    }];
    let outs = files
        .into_iter()
        .map(|(format, out)| FileSpec::new(FileContent::Plate(0), format, out))
        .collect();
    let mut writer = PageWriter::new(w, h, 300, specs, outs, threads, u64::MAX)?;
    writer.rows(0, h, &[Ink::U8(ink)])?;
    writer.finish().map(drop)
}

/// Zh1: a sink panic at a strip write — `Error::Codec` with 1 and 4 threads, without an endless
/// wait of the pool. 63 strips of 64,000 bytes, the window at 4 threads is 40 strips: the workers
/// hit the window while the main thread panics on the fourth.
#[test]
fn sink_panic_is_an_error_at_any_threads() {
    let run = |threads: usize| {
        within(120, move || {
            let (w, h) = (4000u32, 1000u32);
            let ink = vec![0u8; (w * h) as usize];
            let out = Brittle::new(200_000, true, "TIFF");
            let tiff = FileFormat::Tiff(TiffCompression::None);
            brittle_page(w, h, &ink, vec![(tiff, out)], threads)
        })
    };
    let one = run(1);
    assert!(matches!(one, Err(Error::Codec(_))), "{one:?}");
    assert_eq!(run(4), one);
}

/// Two errors on a page — a TIFF strip write and a PNG write — give one refusal with any number of
/// threads: first the strips, then the sequential files.
#[test]
fn error_order_does_not_depend_on_threads() {
    // Time limit: a pool hang on the refusal path is a red test, not an endless run.
    //
    let run = |threads: usize| {
        within(120, move || {
            let (w, h) = (1000u32, 1000u32);
            let ink = plate8(w as usize, h as usize, 77);
            let files = vec![
                (
                    FileFormat::Tiff(TiffCompression::None),
                    Brittle::new(100, false, "TIFF"),
                ),
                (FileFormat::Png, Brittle::new(100, false, "PNG")),
            ];
            brittle_page(w, h, &ink, files, threads)
        })
    };
    let one = run(1);
    assert_eq!(one, Err(Error::Io("TIFF".into())));
    assert_eq!(run(4), one);
}

/// Zh2: a real file larger than 4 GiB — BigTIFF is chosen by itself (without `force_big`), the IFD
/// offset is larger than 2³² − 1, the values are aligned, `tiffinfo -D` (libtiff), if present,
/// reads and decompresses without an error. A white plate 66,000 × 66,000 uncompressed, 4.36 GB in
/// a temporary directory (`TMPDIR`), the file is erased. In release — seconds.
///
#[test]
#[ignore = "a 4.36 GB file on disk: cargo test --release -p ifpdf-plates --test stream -- --ignored"]
fn bigtiff_over_4_gib_on_disk() {
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!("s136-bigtiff-{}.tif", std::process::id()));
    let _remove = Remove(path.clone());
    let side = 66_000u32;
    let file = std::fs::File::create(&path).unwrap();
    let spec = FileSpec::new(
        FileContent::Plate(0),
        FileFormat::Tiff(TiffCompression::None),
        std::io::BufWriter::with_capacity(1 << 20, file),
    );
    let plate = PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut writer =
        PageWriter::new(side, side, 300, vec![plate], vec![spec], threads, u64::MAX).unwrap();
    let mut y = 0;
    while y < side {
        let n = 1024.min(side - y);
        writer.rows(y, n, &[Ink::Empty(Bits::Eight)]).unwrap();
        y += n;
    }
    let (out, len) = writer.finish().unwrap().pop().unwrap();
    drop(out.into_inner().unwrap());
    assert!(len > u64::from(u32::MAX), "length {len}");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);
    let mut file = std::fs::File::open(&path).unwrap();
    let mut at = |from: u64, n: usize| {
        let mut buf = vec![0u8; n];
        file.seek(SeekFrom::Start(from)).unwrap();
        std::io::Read::read_exact(&mut file, &mut buf).unwrap();
        buf
    };
    assert_eq!(&at(0, 4), b"II\x2b\x00", "BigTIFF header");
    let ifd = assert_bigtiff_aligned(&mut at, "4 GiB");
    assert!(ifd > u64::from(u32::MAX), "IFD at {ifd}");
    let tiffinfo = std::path::Path::new("/opt/homebrew/bin/tiffinfo");
    if tiffinfo.exists() {
        let out = std::process::Command::new(tiffinfo)
            .arg("-D")
            .arg(&path)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "tiffinfo: {text}");
        assert!(text.contains("Image Width: 66000"), "tiffinfo: {text}");
        assert!(!text.to_lowercase().contains("error"), "tiffinfo: {text}");
    }
}

/// 1-bit plates of 8 and 16 bits and an empty one, by parts of rows that end inside a strip, on 4
/// threads, are the files of [`tiff_bilevel`] of each plate screened whole.
#[test]
fn bilevel_plates_are_the_screened_planes() {
    // 251 packed bytes a row: strips of 261 rows, three in all, the last row byte with 3 bits of
    // padding.
    let (w, h) = (2005u32, 700u32);
    let (wide, tall) = (w as usize, h as usize);
    let (eight, sixteen) = (plate8(wide, tall, 0x5429), plate16(wide, tall, 0x5430));
    let zeros = vec![0u8; wide * tall];
    let screens = [ScreenInk::Cyan, ScreenInk::Black, ScreenInk::Spot]
        .map(|ink| Arc::new(Screen::new(300.0, 300.0, ink).unwrap()));
    let bytes = wide.div_ceil(8);
    let g4 = OneBitCompression::G4;
    let whole = |row: &dyn Fn(usize, &mut [u8])| {
        let mut plane = vec![0u8; bytes * tall];
        plane
            .chunks_mut(bytes)
            .enumerate()
            .for_each(|(y, out)| row(y, out));
        tiff_bilevel(w, h, &plane, [300.0; 2], g4, None, u64::MAX).unwrap()
    };
    let span = |y: usize| y * wide..(y + 1) * wide;
    let [cyan, black, spot] = &screens;
    let want = [
        whole(&|y, out| cyan.row(y as u32, &eight[span(y)], out)),
        whole(&|y, out| black.row16(y as u32, &sixteen[span(y)], out)),
        whole(&|y, out| spot.row(y as u32, &zeros[span(y)], out)),
    ];

    let specs = [Bits::Eight, Bits::Sixteen, Bits::Eight].map(|bits| PlateSpec {
        bits,
        equivalent: None,
    });
    let files = screens.iter().enumerate().map(|(i, screen)| {
        let sink = Cursor::new(Vec::new());
        FileSpec::new(FileContent::Plate(i), FileFormat::Bilevel(g4), sink)
            .with_screen(Arc::clone(screen))
    });
    let files = files.collect();
    let mut writer = PageWriter::new(w, h, 300, specs.to_vec(), files, 4, u64::MAX).unwrap();
    let mut y0 = 0;
    for n in [100, 100, 150, 1, 349] {
        let part = y0 * wide..(y0 + n) * wide;
        let inks = [
            Ink::U8(&eight[part.clone()]),
            Ink::U16(&sixteen[part]),
            Ink::Empty(Bits::Eight),
        ];
        writer.rows(y0 as u32, n as u32, &inks).unwrap();
        y0 += n;
    }
    let written = writer.finish().unwrap();
    for (k, ((file, _), want)) in written.into_iter().zip(want).enumerate() {
        assert!(file.into_inner() == want, "plate {k}");
    }
}
