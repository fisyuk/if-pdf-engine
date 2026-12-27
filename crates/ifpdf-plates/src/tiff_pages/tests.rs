//! A page of the joined file is the file of its own.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use gsref::{PlaneRows, Samples};

use super::*;
use crate::buf::Capped;
use crate::page::{FileContent, FileFormat, FileSpec, PlateSpec};
use crate::tiff::one_file;
use crate::{Bits, Equivalent, Ink, TiffCompression};

/// Ink of a page: a ramp on the left, white on the right, its own for each `seed`.
fn ink(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let row = |y: u32| (0..w).map(move |x| if x < 50 { (x * y + seed) as u8 } else { 0 });
    (0..h).flat_map(row).collect()
}

/// An LZW gray page.
fn gray(w: u32, h: u32, seed: u32, force_big: bool) -> Vec<u8> {
    gray_with(w, h, seed, force_big, None)
}

/// [`gray`] with the profile `icc`.
fn gray_with(w: u32, h: u32, seed: u32, force_big: bool, icc: Option<Arc<[u8]>>) -> Vec<u8> {
    let format = FileFormat::Tiff(TiffCompression::Lzw);
    let mut file = FileSpec::new(FileContent::Plate(0), format, Capped::new(u64::MAX));
    file.force_big = force_big;
    file.icc = icc;
    let plate = PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    };
    let ink = ink(w, h, seed);
    one_file(w, h, 150, vec![plate], &[Ink::U8(&ink)], file, u64::MAX).unwrap()
}

/// An uncompressed CMYK page with a profile of an odd length.
fn cmyk(w: u32, h: u32) -> Vec<u8> {
    let format = FileFormat::Tiff(TiffCompression::None);
    let mut file = FileSpec::new(FileContent::Composite, format, Capped::new(u64::MAX));
    file.icc = Some(Arc::from((0..999u32).map(|v| v as u8).collect::<Vec<_>>()));
    let plate = PlateSpec {
        bits: Bits::Eight,
        equivalent: Some(Equivalent([32_760, 16_380, 0, 8_190])),
    };
    let ink = ink(w, h, 3);
    one_file(w, h, 72, vec![plate], &[Ink::U8(&ink)], file, u64::MAX).unwrap()
}

/// The offset of the first IFD.
fn first(b: &[u8]) -> (u64, bool) {
    let big = b[2] == 43;
    let at = if big { &b[8..16] } else { &b[4..8] };
    (le(at), big)
}

struct Ifd {
    /// Tag → type, count, value bytes.
    tags: BTreeMap<u16, (u16, u64, Vec<u8>)>,
    order: Vec<u16>,
    /// The offsets of the values outside the entries, and the IFD's own.
    places: Vec<u64>,
    next: u64,
}

/// The IFD at `at` by a reader of its own (TIFF 6.0, section 2; the BigTIFF design).
fn ifd(b: &[u8], at: u64, big: bool) -> Ifd {
    let int = |at: usize, n: usize| le(&b[at..at + n]);
    let (head, size, room) = if big { (8, 20, 8) } else { (2, 12, 4) };
    let mut out = Ifd {
        tags: BTreeMap::new(),
        order: Vec::new(),
        places: vec![at],
        next: 0,
    };
    let at = at as usize;
    let n = int(at, head) as usize;
    for e in (0..n).map(|k| at + head + k * size) {
        let (tag, kind) = (int(e, 2) as u16, int(e + 2, 2) as u16);
        let count = int(e + 4, room);
        let len =
            count as usize * [0, 1, 1, 2, 4, 8, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 8][kind as usize];
        let mut from = e + 4 + room;
        if len > room {
            from = int(from, room) as usize;
            out.places.push(from as u64);
        }
        out.tags
            .insert(tag, (kind, count, b[from..from + len].to_vec()));
        out.order.push(tag);
    }
    out.next = int(at + head + n * size, room);
    out
}

/// Strip offsets or lengths.
fn numbers(ifd: &Ifd, tag: u16) -> Vec<usize> {
    let (kind, _, data) = &ifd.tags[&tag];
    let width = if *kind == 16 { 8 } else { 4 };
    data.chunks(width).map(|v| le(v) as usize).collect()
}

fn strips<'a>(b: &'a [u8], ifd: &Ifd) -> Vec<&'a [u8]> {
    let counts = numbers(ifd, 279);
    let spans = numbers(ifd, 273).into_iter().zip(counts);
    spans.map(|(at, len)| &b[at..at + len]).collect()
}

/// The file with a header that points to the IFD at `at`.
fn view(b: &[u8], at: u64, big: bool) -> Vec<u8> {
    let mut copy = b.to_vec();
    if big {
        copy[8..16].copy_from_slice(&at.to_le_bytes());
    } else {
        copy[4..8].copy_from_slice(&(at as u32).to_le_bytes());
    }
    copy
}

/// The samples of the first page by `gsref`.
fn samples(b: &[u8]) -> (u32, u32, Vec<u8>) {
    let max = 1 << 24;
    match gsref::read::tiff(b, max) {
        Ok(gsref::read::Gray {
            width,
            height,
            ink: Samples::U8(ink),
        }) => (width, height, ink),
        _ => gsref::read::tiff_composite(b, max).unwrap(),
    }
}

/// Joins `pages` and checks every page of the file against its own file.
fn check(pages: &[Vec<u8>], big: bool) -> Vec<u8> {
    let total = pages.len() as u32;
    let mut joined = TiffPages::new(Cursor::new(Vec::new()), total).unwrap();
    for page in pages {
        joined.add(page).unwrap();
        joined.send().unwrap();
        // A run killed here leaves a file without an IFD.
        assert_eq!(first(joined.file.get_ref()), (0, false));
    }
    let b = joined.finish().unwrap().into_inner();
    let (mut at, form) = first(&b);
    assert_eq!(form, big);
    for (k, page) in pages.iter().enumerate() {
        let (own_at, own_form) = first(page);
        let own = ifd(page, own_at, own_form);
        let got = ifd(&b, at, big);
        assert_eq!(got.tags[&254], (4, 1, vec![2, 0, 0, 0]), "page {k}");
        let number = [k as u8, 0, total as u8, 0];
        assert_eq!(got.tags[&297], (3, 2, number.to_vec()), "page {k}");
        let mut order = own.order.clone();
        order.extend([254, 297]);
        order.sort_unstable();
        assert_eq!(got.order, order, "page {k}: the tags in ascending order");
        for (tag, value) in &own.tags {
            match tag {
                273 => {}
                279 => assert_eq!(numbers(&got, 279), numbers(&own, 279), "page {k}"),
                _ => assert_eq!(got.tags.get(tag), Some(value), "page {k}: tag {tag}"),
            }
        }
        for place in &got.places {
            assert_eq!(place % if big { 8 } else { 2 }, 0, "page {k}: a place");
        }
        assert!(strips(&b, &got) == strips(page, &own), "page {k}: strips");
        assert!(samples(&view(&b, at, big)) == samples(page), "page {k}");
        at = got.next;
    }
    assert_eq!(at, 0, "the last page ends the chain");
    b
}

#[test]
fn each_page_is_its_own_file() {
    let odd = gray(700, 260, 1, false);
    let (at, _) = first(&odd);
    let counts = numbers(&ifd(&odd, at, false), 279);
    assert!(
        counts.len() > 1 && counts.iter().any(|n| n % 2 == 1),
        "{counts:?}"
    );
    let two = [odd, cmyk(300, 90)];
    let classic = check(&two, false);
    let [odd, cmyk] = two;
    let big = check(
        &[odd, cmyk, gray(60, 7, 2, true), gray(64, 9, 5, false)],
        true,
    );
    libtiff_reads(&classic, 2);
    libtiff_reads(&big, 4);
}

/// `tiffinfo -D` reads every page without a message; no program — no check.
fn libtiff_reads(b: &[u8], pages: usize) {
    let name = format!("ifpdf-tiff-pages-{}-{pages}.tif", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, b).unwrap();
    let out = std::process::Command::new("tiffinfo")
        .arg("-D")
        .arg(&path)
        .output();
    std::fs::remove_file(&path).unwrap();
    let Ok(out) = out else {
        eprintln!("no tiffinfo: not checked");
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(text.matches("Page Number:").count(), pages, "{text}");
}

/// A file in memory whose holes take no memory: 4 KiB blocks, absent ones are zeros.
#[derive(Clone, Default)]
pub(crate) struct Sparse {
    pub(crate) blocks: BTreeMap<u64, Vec<u8>>,
    at: u64,
    pub(crate) len: u64,
}

const BLOCK: u64 = 4096;

impl Write for Sparse {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        for &byte in data {
            let block = self.blocks.entry(self.at / BLOCK);
            block.or_insert_with(|| vec![0; BLOCK as usize])[(self.at % BLOCK) as usize] = byte;
            self.at += 1;
        }
        self.len = self.len.max(self.at);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Sparse {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = out.len().min(self.len.saturating_sub(self.at) as usize);
        for byte in &mut out[..n] {
            let block = self.blocks.get(&(self.at / BLOCK));
            *byte = block.map_or(0, |block| block[(self.at % BLOCK) as usize]);
            self.at += 1;
        }
        Ok(n)
    }
}

impl Seek for Sparse {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.at = match pos {
            SeekFrom::Start(at) => at,
            SeekFrom::End(delta) => self.len.checked_add_signed(delta).unwrap(),
            SeekFrom::Current(delta) => self.at.checked_add_signed(delta).unwrap(),
        };
        Ok(self.at)
    }
}

/// The classic form ends at 2³² − 1 bytes: with a hole before page 2 the file is classic up to it
/// and a BigTIFF 8 bytes further, also where the IFD of page 2 begins under 2³² and its profile,
/// the last value, over it; with a hole of 2³² the strips of page 2 lie over 2³².
#[test]
fn classic_up_to_the_last_offset() {
    let icc: Vec<u8> = (0..999u32).map(|v| v as u8).collect();
    let pages = [
        gray(700, 260, 1, false),
        gray_with(64, 90, 5, false, Some(Arc::from(icc))),
    ];
    let join = |hole: u64| {
        let mut joined = TiffPages::new(Sparse::default(), 2).unwrap();
        joined.add(&pages[0]).unwrap();
        joined.end += hole;
        joined.add(&pages[1]).unwrap();
        joined.finish().unwrap()
    };
    let border = (TIFF_MAX - join(0).len) / 8 * 8;
    // The profile with its filler byte is the last 1,000 bytes of the file.
    for (hole, big) in [
        (border, false),
        (border + 8, true),
        (border + 1008, true),
        (1 << 32, true),
    ] {
        let mut file = join(hole);
        if !big {
            assert!(
                (TIFF_MAX - 7..=TIFF_MAX).contains(&file.len),
                "{}",
                file.len
            );
        }
        let mut read = |at: u64, len: usize| {
            let mut out = vec![0; len];
            file.seek(SeekFrom::Start(at)).unwrap();
            file.read_exact(&mut out).unwrap();
            out
        };
        let (head, size, width) = if big { (8, 20, 8) } else { (2, 12, 4) };
        assert_eq!(read(2, 2), [if big { 43 } else { 42 }, 0], "hole {hole}");
        let mut at = le(&read(width, width as usize));
        for page in &pages {
            let mut view = join(hole);
            view.seek(SeekFrom::Start(width)).unwrap();
            view.write_all(&at.to_le_bytes()[..width as usize]).unwrap();
            let mut rows = PlaneRows::tiff(view, 1 << 24).unwrap();
            let (w, h, want) = samples(page);
            assert_eq!((rows.width(), rows.height()), (w, h), "hole {hole}");
            let mut got = Samples::U8(Vec::new());
            rows.read(0, 0, h, &mut got).unwrap();
            assert!(got == Samples::U8(want), "hole {hole}");
            let entries = le(&read(at, head));
            at = le(&read(at + head as u64 + entries * size, width as usize));
        }
        assert_eq!(at, 0);
    }
}

/// PageNumber is two SHORTs: with 65,536 pages it is left out, with 65,535 it is there.
#[test]
fn no_page_number_over_65535_pages() {
    for (total, number) in [(65_535, true), (65_536, false)] {
        let mut joined = TiffPages::new(Cursor::new(Vec::new()), total).unwrap();
        joined.add(&gray(8, 8, 1, false)).unwrap();
        joined.send().unwrap();
        let ifd = ifd(joined.file.get_ref(), joined.first, false);
        assert!(ifd.tags.contains_key(&254));
        assert_eq!(ifd.tags.contains_key(&297), number, "{total}");
    }
}
