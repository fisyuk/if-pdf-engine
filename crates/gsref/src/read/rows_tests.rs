//! P4a: readers by rows against the whole readers (checks P1–P4), without gs.
use std::collections::BTreeMap;
use std::io::Cursor;

use super::*;
use crate::read::tests::{
    TiffSpec, cmyk_channels, noise, spec, write_bigtiff, write_composite, write_psd, write_tiff,
};
use crate::read::{psd, psd_rendered, tiff, tiff_composite};
use crate::{Composite, Plane, composite_hash, plane_hash};

const MAX_BYTES: u64 = 1 << 26;
const MAX_PIXELS: u64 = 1 << 30;

/// Band partitions of P1: heights 1, 7, 64, the page, and a deterministic random run.
fn partitions(height: u32) -> Vec<Vec<(u32, u32)>> {
    let split = |next: &mut dyn FnMut() -> u32| {
        let mut bands = Vec::new();
        let mut y = 0;
        while y < height {
            let n = next().clamp(1, height - y);
            bands.push((y, n));
            y += n;
        }
        bands
    };
    let mut out: Vec<Vec<(u32, u32)>> = [1, 7, 64, height]
        .into_iter()
        .map(|step| split(&mut || step))
        .collect();
    let mut state = 12_345u32;
    out.push(split(&mut || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) % 9 + 1
    }));
    out
}

fn concat(parts: Vec<Samples>) -> Samples {
    let mut out = parts
        .first()
        .map_or(Samples::U8(Vec::new()), |p| Samples::blank(p.bits(), 0));
    for part in parts {
        match (&mut out, part) {
            (Samples::U8(a), Samples::U8(b)) => a.extend(b),
            (Samples::U16(a), Samples::U16(b)) => a.extend(b),
            _ => panic!("bands of different depth"),
        }
    }
    out
}

/// Plane `plane` read by `bands` (in order or reversed) and stacked in order; memory is
/// checked after each band (P3).
fn stacked<R: Read + Seek>(
    reader: &mut PlaneRows<R>,
    plane: usize,
    bands: &[(u32, u32)],
    reverse: bool,
) -> Result<Samples, ReadError> {
    let mut parts = vec![None; bands.len()];
    let mut order: Vec<usize> = (0..bands.len()).collect();
    if reverse {
        order.reverse();
    }
    let mut band = Samples::U8(Vec::new());
    let mut widest = 0;
    for k in order {
        let (y, n) = bands[k];
        reader.read(plane, y, n, &mut band)?;
        assert!(reader.held_bytes() <= reader.bound(), "held over the bound");
        // The band takes n × row bytes, as budgeted, not more.
        widest = widest.max(n);
        let capacity = match &band {
            Samples::U8(v) => v.capacity() as u64,
            Samples::U16(v) => v.capacity() as u64 * 2,
        };
        assert!(
            capacity <= u64::from(widest) * reader.row_bytes(),
            "band of {n} rows holds {capacity} bytes"
        );
        assert!(reader.bound() <= MAX_BYTES);
        parts[k] = Some(band.clone());
    }
    Ok(concat(parts.into_iter().flatten().collect()))
}

/// File values (not ink) of a `width × height` plate.
fn plate_values(len: u32, bits: u16, seed: u32) -> Vec<u16> {
    let bytes = noise(len as usize * 2, seed);
    bytes
        .chunks(2)
        .map(|pair| match bits {
            8 => u16::from(pair[0]),
            _ => u16::from_be_bytes([pair[0], pair[1]]),
        })
        .collect()
}

#[test]
fn plates_equal_whole() {
    let (w, h) = (13u32, 23u32);
    let mut seed = 0;
    for (big, wide) in [(false, false), (true, false), (false, true)] {
        for bits in [8u16, 16] {
            for photometric in [0u16, 1] {
                for lzw in [false, true] {
                    for rows_per_strip in [1, 3, 7, h, h + 17] {
                        seed += 1;
                        let values = plate_values(w * h, bits, seed);
                        let s = TiffSpec {
                            big,
                            width: w,
                            height: h,
                            bits,
                            photometric,
                            lzw,
                            rows_per_strip,
                        };
                        let file = match wide {
                            true => write_bigtiff(s, &values),
                            false => write_tiff(s, &values),
                        };
                        let what = format!(
                            "big {big} wide {wide} bits {bits} ph {photometric} lzw {lzw} rps {rows_per_strip}"
                        );
                        let whole = tiff(&file, MAX_PIXELS).unwrap();
                        let mut reader = PlaneRows::tiff(Cursor::new(file), MAX_BYTES).unwrap();
                        assert_eq!(reader.rows_per_strip(), Some(u64::from(rows_per_strip)));
                        assert_eq!((reader.width(), reader.height()), (w, h));
                        for bands in partitions(h) {
                            for reverse in [false, true] {
                                let got = stacked(&mut reader, 0, &bands, reverse).unwrap();
                                assert_eq!(got, whole.ink, "{what} reverse {reverse}");
                            }
                        }
                        // P4: hash by bands equals the hash of the whole plane.
                        let plane = Plane {
                            name: b"Cyan".to_vec(),
                            ink: whole.ink,
                        };
                        let mut hasher = PlaneHasher::new(&plane.name, w, h, reader.bits());
                        let mut band = Samples::U8(Vec::new());
                        for (y, n) in &partitions(h)[4] {
                            reader.read(0, *y, *n, &mut band).unwrap();
                            hasher.update(&band);
                        }
                        let bits = reader.bits();
                        assert_eq!(hasher.finish(), plane_hash(w, h, bits, &plane), "{what}");
                    }
                }
            }
        }
    }
}

#[test]
fn composite_equals_whole() {
    let (w, h) = (37u32, 11u32);
    let cmyk = noise((w * h * 4) as usize, 7);
    for big in [false, true] {
        for lzw in [false, true] {
            for rows_per_strip in [1, 2] {
                let file = write_composite(big, w, h, lzw, rows_per_strip, &cmyk, &[]);
                assert_eq!(tiff_composite(&file, MAX_PIXELS).unwrap().2, cmyk);
                let mut reader = PlaneRows::tiff_composite(Cursor::new(file), MAX_BYTES).unwrap();
                assert_eq!(reader.rows_per_strip(), Some(u64::from(rows_per_strip)));
                for bands in partitions(h) {
                    for reverse in [false, true] {
                        let got = stacked(&mut reader, 0, &bands, reverse).unwrap();
                        assert_eq!(got, Samples::U8(cmyk.clone()), "big {big} lzw {lzw}");
                    }
                }
                let mut hasher = CompositeHasher::new(w, h);
                let mut band = Samples::U8(Vec::new());
                for (y, n) in &partitions(h)[1] {
                    reader.read(0, *y, *n, &mut band).unwrap();
                    let Samples::U8(bytes) = &band else { panic!() };
                    hasher.update(bytes);
                }
                let composite = Composite {
                    width: w,
                    height: h,
                    cmyk: cmyk.clone(),
                    colors: Vec::new(),
                };
                assert_eq!(hasher.finish(), composite_hash(&composite));
            }
        }
    }
}

/// Pascal names of resource 1006.
fn pascal(names: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for name in names {
        out.push(name.len() as u8);
        out.extend_from_slice(name);
    }
    out
}

#[test]
fn psd_channels_equal_whole() {
    let (w, h) = (5u32, 9u32);
    for bits in [8u16, 16] {
        for spots in [0usize, 1, 3] {
            let channels: Vec<Vec<u16>> = (0..4 + spots)
                .map(|c| plate_values(w * h, bits, 100 + c as u32))
                .collect();
            let names: Vec<Vec<u8>> = (0..spots).map(|k| format!("S{k}").into_bytes()).collect();
            let refs: Vec<&[u8]> = names.iter().map(Vec::as_slice).collect();
            let resource = pascal(&refs);
            let data = write_psd(w, h, bits, &channels, (spots > 0).then_some(&resource[..]));
            let whole = psd(&data, MAX_PIXELS).unwrap();
            let mut reader = PlaneRows::psd(Cursor::new(data), MAX_BYTES).unwrap();
            assert_eq!(reader.rows_per_strip(), None);
            let expected: Vec<&Vec<u8>> = whole.channels.iter().map(|(n, _)| n).collect();
            assert_eq!(reader.names().iter().collect::<Vec<_>>(), expected);
            for (k, (_, ink)) in whole.channels.iter().enumerate() {
                for bands in partitions(h) {
                    for reverse in [false, true] {
                        let got = stacked(&mut reader, k, &bands, reverse).unwrap();
                        assert_eq!(&got, ink, "bits {bits} spots {spots} channel {k}");
                    }
                }
            }
        }
    }
}

fn opener(
    files: BTreeMap<Vec<u8>, Vec<u8>>,
) -> impl FnMut(&[u8]) -> Result<Box<dyn Source>, ReadError> {
    move |name: &[u8]| {
        files
            .get(name)
            .map(|bytes| Box::new(Cursor::new(bytes.clone())) as Box<dyn Source>)
            .ok_or_else(|| unreadable("no file"))
    }
}

/// Planes and composite of `page` by `bands`, stacked in order.
fn page_stacked(
    page: &mut PageRows,
    bands: &[(u32, u32)],
    reverse: bool,
) -> Result<(Vec<Samples>, Option<Vec<u8>>), ReadError> {
    let mut parts = vec![None; bands.len()];
    let mut order: Vec<usize> = (0..bands.len()).collect();
    if reverse {
        order.reverse();
    }
    let mut band = Band::new();
    for k in order {
        let (y, n) = bands[k];
        page.read(y, n, &mut band)?;
        assert_eq!((band.y(), band.rows()), (y, n));
        assert!(page.held_bytes() <= page.bound(), "held over the bound");
        assert!(page.bound() <= page.max_bytes());
        parts[k] = Some((band.planes().to_vec(), band.composite().map(<[u8]>::to_vec)));
    }
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    let planes = (0..parts.first().map_or(0, |p| p.0.len()))
        .map(|i| concat(parts.iter().map(|p| p.0[i].clone()).collect()))
        .collect();
    let composite = parts
        .iter()
        .map(|p| p.1.clone())
        .collect::<Option<Vec<_>>>()
        .map(|c| c.concat());
    Ok((planes, composite))
}

/// A `tiffsep` page: plates (LZW and not, RowsPerStrip 3) and a composite.
fn tiffsep_files(w: u32, h: u32, spots: &[Vec<u8>]) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut files = BTreeMap::new();
    let names = PROCESS
        .iter()
        .map(|p| p.to_vec())
        .chain(spots.iter().cloned());
    for (k, name) in names.enumerate() {
        let mut file = b"p1(".to_vec();
        file.extend_from_slice(&name);
        file.extend_from_slice(b").tif");
        let values = plate_values(w * h, 8, 40 + k as u32);
        files.insert(
            file,
            write_tiff(spec(k % 2 == 1, w, h, k % 2 == 0, 3), &values),
        );
    }
    let cmyk = noise((w * h * 4) as usize, 9);
    files.insert(
        b"p1.tif".to_vec(),
        write_composite(false, w, h, true, 2, &cmyk, &[]),
    );
    files
}

#[test]
fn tiffsep_page_equals_whole() {
    let (w, h) = (17u32, 29u32);
    let spots = vec![b"Die".to_vec(), b"Varnish".to_vec()];
    let colors = [[1, 2, 3, 4], [5, 6, 7, 8]];
    let files = tiffsep_files(w, h, &spots);
    let names: Vec<Vec<u8>> = files.keys().cloned().collect();
    let mut open = opener(files.clone());
    let mut page = PageRows::tiffsep(&names, &spots, Some(&colors), MAX_BYTES, &mut open).unwrap();
    // As the cache loads whole planes.
    let plates = inks::tiffsep_plates(&names, &spots).unwrap();
    let whole: Vec<Plane> = plates
        .iter()
        .map(|p| Plane {
            name: p.name.clone(),
            ink: tiff(&files[&p.file], MAX_PIXELS).unwrap().ink,
        })
        .collect();
    let cmyk = tiff_composite(&files[b"p1.tif".as_slice()], MAX_PIXELS)
        .unwrap()
        .2;
    let expected_names: Vec<&[u8]> = whole.iter().map(|p| p.name.as_slice()).collect();
    assert_eq!(page.names().collect::<Vec<_>>(), expected_names);
    assert_eq!(page.composite(), Some(colors.as_slice()));
    let inks: Vec<Samples> = whole.iter().map(|p| p.ink.clone()).collect();
    for bands in partitions(h) {
        for reverse in [false, true] {
            let (planes, composite) = page_stacked(&mut page, &bands, reverse).unwrap();
            assert_eq!(planes, inks);
            assert_eq!(composite.as_ref(), Some(&cmyk));
        }
    }
    // P4.
    let (hashes, composite) = page.hashes(5).unwrap();
    let expected: Vec<[u8; 32]> = whole
        .iter()
        .map(|p| plane_hash(w, h, Bits::Eight, p))
        .collect();
    assert_eq!(hashes, expected);
    let whole_composite = Composite {
        width: w,
        height: h,
        cmyk,
        colors: colors.to_vec(),
    };
    assert_eq!(composite, Some(composite_hash(&whole_composite)));
    // Without the composite.
    let mut plain = PageRows::tiffsep(&names, &spots, None, MAX_BYTES, &mut open).unwrap();
    assert_eq!(plain.composite(), None);
    assert_eq!(
        page_stacked(&mut plain, &partitions(h)[1], false)
            .unwrap()
            .1,
        None
    );
    // Files of another set of inks.
    let fewer = &names[1..];
    assert_eq!(
        PageRows::tiffsep(fewer, &spots, None, MAX_BYTES, &mut open).unwrap_err(),
        PageError::Inks
    );
    fn send<T: Send>() {}
    send::<PageRows>();
}

#[test]
fn psd_page_equals_psd_rendered() {
    let (w, h) = (6u32, 7u32);
    let blank = vec![65_535u16; (w * h) as usize];
    let mut inked = blank.clone();
    inked[17] = 0;
    for (spot, kept) in [(blank, false), (inked, true)] {
        let mut channels: Vec<Vec<u16>> =
            (0..5).map(|c| plate_values(w * h, 16, 200 + c)).collect();
        channels.push(spot);
        // `Die`, then an unnamed channel.
        let data = write_psd(w, h, 16, &channels, Some(&pascal(&[b"Die", b""])));
        let rendered = psd_rendered(psd(&data, MAX_PIXELS).unwrap()).unwrap();
        let names = vec![b"p1.psd".to_vec()];
        let mut open = opener(BTreeMap::from([(names[0].clone(), data)]));
        let mut page = PageRows::psdcmyk16(&names, MAX_BYTES, &mut open).unwrap();
        let expected: Vec<&[u8]> = rendered.plates.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(page.names().collect::<Vec<_>>(), expected);
        assert_eq!(expected.len(), if kept { 6 } else { 5 });
        let inks: Vec<Samples> = rendered.plates.iter().map(|p| p.ink.clone()).collect();
        for bands in partitions(h) {
            for reverse in [false, true] {
                assert_eq!(page_stacked(&mut page, &bands, reverse).unwrap().0, inks);
            }
        }
        let (hashes, composite) = page.hashes(3).unwrap();
        let expected: Vec<[u8; 32]> = rendered
            .plates
            .iter()
            .map(|p| plane_hash(w, h, Bits::Sixteen, p))
            .collect();
        assert_eq!((hashes, composite), (expected, None));
    }
}

/// All planes of a file read one row at a time.
fn by_rows(file: &[u8], kind: u8) -> Result<Vec<Samples>, ReadError> {
    let cursor = Cursor::new(file.to_vec());
    let mut reader = match kind {
        0 => PlaneRows::tiff(cursor, MAX_BYTES)?,
        1 => PlaneRows::tiff_composite(cursor, MAX_BYTES)?,
        _ => PlaneRows::psd(cursor, MAX_BYTES)?,
    };
    let bands: Vec<(u32, u32)> = (0..reader.height()).map(|y| (y, 1)).collect();
    (0..reader.planes())
        .map(|plane| stacked(&mut reader, plane, &bands, false))
        .collect()
}

fn whole(file: &[u8], kind: u8) -> Result<Vec<Samples>, ReadError> {
    match kind {
        0 => tiff(file, MAX_PIXELS).map(|g| vec![g.ink]),
        1 => tiff_composite(file, MAX_PIXELS).map(|(_, _, cmyk)| vec![Samples::U8(cmyk)]),
        _ => psd(file, MAX_PIXELS).map(|p| p.channels.into_iter().map(|(_, s)| s).collect()),
    }
}

/// R2: if the whole reader reads, rows give the same bytes; if it fails, rows fail at open
/// or at some band, with the same kind unless one of them is `Limit`.
fn same_outcome(file: &[u8], kind: u8, what: &str) {
    match (whole(file, kind), by_rows(file, kind)) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "{what}"),
        (Err(a), Err(b)) => {
            if a.kind != ReadErrorKind::Limit && b.kind != ReadErrorKind::Limit {
                assert_eq!(a.kind, b.kind, "{what}: {a:?} {b:?}");
            }
        }
        (a, b) => panic!("{what}: whole {:?}, rows {:?}", a.err(), b.err()),
    }
}

#[test]
fn damaged_files_agree_with_whole() {
    let plate = write_tiff(
        spec(false, 4, 3, true, 2),
        &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
    );
    let raw_plate = write_tiff(spec(true, 4, 3, false, 2), &[9; 12]);
    let composite = write_composite(false, 5, 3, true, 2, &noise(60, 3), &[]);
    let psd_file = write_psd(
        2,
        2,
        16,
        &cmyk_channels(16, &[vec![0, 65535, 65535, 65535]]),
        Some(&[3, b'D', b'i', b'e']),
    );
    for (name, file, kind) in [
        ("plate", &plate, 0),
        ("raw plate", &raw_plate, 0),
        ("composite", &composite, 1),
        ("psd", &psd_file, 2),
    ] {
        same_outcome(file, kind, name);
        for len in 0..file.len() {
            same_outcome(&file[..len], kind, &format!("{name} cut {len}"));
        }
        for at in 0..file.len() {
            for byte in [0x00, 0xff] {
                let mut damaged = file.clone();
                damaged[at] = byte;
                same_outcome(&damaged, kind, &format!("{name} byte {at} = {byte}"));
            }
        }
    }
    // PSD one byte longer or shorter: an error at open, of the whole reader's kind.
    let mut longer = psd_file.clone();
    longer.push(0);
    let shorter = &psd_file[..psd_file.len() - 1];
    for file in [&longer[..], shorter] {
        let rows = PlaneRows::psd(Cursor::new(file.to_vec()), MAX_BYTES).unwrap_err();
        assert_eq!(rows.kind, psd(file, MAX_PIXELS).unwrap_err().kind);
        assert_eq!(rows.kind, ReadErrorKind::Unreadable);
    }
}

#[test]
fn band_over_max_bytes_is_limit() {
    let (w, h) = (17u32, 29u32);
    let spots = vec![b"Die".to_vec()];
    let colors = [[1, 2, 3, 4]];
    let files = tiffsep_files(w, h, &spots);
    let names: Vec<Vec<u8>> = files.keys().cloned().collect();
    let mut open = opener(files);
    let probe = PageRows::tiffsep(&names, &spots, Some(&colors), MAX_BYTES, &mut open).unwrap();
    let n = 5;
    let edge = probe.bound() + u64::from(n) * probe.row_bytes();
    assert_eq!(
        probe.row_bytes(),
        u64::from(w) * (spots.len() as u64 + 4 + 4)
    );
    let mut band = Band::new();
    let mut tight = PageRows::tiffsep(&names, &spots, Some(&colors), edge - 1, &mut open).unwrap();
    assert_eq!(
        tight.read(3, n, &mut band).unwrap_err().kind,
        ReadErrorKind::Limit
    );
    assert!(tight.read(3, n - 1, &mut band).is_ok());
    let mut enough = PageRows::tiffsep(&names, &spots, Some(&colors), edge, &mut open).unwrap();
    assert!(enough.read(3, n, &mut band).is_ok());
    // Rows outside the page.
    for (y, n) in [(0, 0), (h - 2, 3), (h, 1)] {
        assert!(enough.read(y, n, &mut band).is_err(), "{y}+{n}");
    }
    // The readers alone over the limit: `Limit` at open.
    let low = PageRows::tiffsep(&names, &spots, Some(&colors), probe.bound() - 1, &mut open);
    assert!(
        matches!(&low, Err(PageError::Read(e)) if e.kind == ReadErrorKind::Limit),
        "{low:?}"
    );
}

/// A kilobyte file with a 30 000 × 30 000 header: uncompressed — `Unreadable` at open
/// (strips shorter than the raster), LZW — `Limit` at open (one strip of 900 MB).
#[test]
fn huge_header_with_tiny_strip_at_open() {
    for (lzw, kind) in [
        (false, ReadErrorKind::Unreadable),
        (true, ReadErrorKind::Limit),
    ] {
        let mut data = write_tiff(spec(false, 2, 1, lzw, 1), &[0, 0]);
        let ifd = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes([data[ifd], data[ifd + 1]]) as usize;
        for k in 0..count {
            let at = ifd + 2 + 12 * k;
            let tag = u16::from_le_bytes([data[at], data[at + 1]]);
            if tag == 256 || tag == 257 || tag == 278 {
                data[at + 8..at + 12].copy_from_slice(&30_000u32.to_le_bytes());
            }
        }
        let error = PlaneRows::tiff(Cursor::new(data), MAX_BYTES).unwrap_err();
        assert_eq!(error.kind, kind, "lzw {lzw}: {error:?}");
    }
}
