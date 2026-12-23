//! `fetch_rows` with gs (P6) and measurements of reading by rows (P8, P9).
mod common;

use std::fs;
use std::path::Path;
use std::time::Instant;

use common::{GS, Temp, gs_ready, input, pdf, spot_rect};
use gsref::cache::fetch;
use gsref::{
    Band, Cache, Composite, Device, Frame, Options, PageRows, PlaneRows, Recipe, Rendered, Samples,
    composite_hash, fetch_rows, plane_hash,
};

const MAX_BYTES: u64 = 1 << 26;

/// Planes and composite of `rows`, read by bands of 16 and stacked.
fn stacked(rows: &mut PageRows) -> (Vec<Samples>, Option<Vec<u8>>) {
    let mut planes: Vec<Samples> = Vec::new();
    let mut composite: Option<Vec<u8>> = None;
    let mut band = Band::new();
    let mut y = 0;
    while y < rows.height() {
        let n = 16.min(rows.height() - y);
        rows.read(y, n, &mut band).unwrap();
        if planes.is_empty() {
            planes = band
                .planes()
                .iter()
                .map(|p| Samples::blank(p.bits(), 0))
                .collect();
        }
        for (all, part) in planes.iter_mut().zip(band.planes()) {
            match (all, part) {
                (Samples::U8(a), Samples::U8(b)) => a.extend_from_slice(b),
                (Samples::U16(a), Samples::U16(b)) => a.extend_from_slice(b),
                _ => panic!("depth"),
            }
        }
        if let Some(cmyk) = band.composite() {
            composite.get_or_insert_default().extend_from_slice(cmyk);
        }
        y += n;
    }
    (planes, composite)
}

fn same_as_whole(rows: &mut PageRows, whole: &Rendered) {
    let names: Vec<&[u8]> = whole.plates.iter().map(|p| p.name.as_slice()).collect();
    assert_eq!(rows.names().collect::<Vec<_>>(), names);
    assert_eq!((rows.width(), rows.height()), (whole.width, whole.height));
    let (planes, composite) = stacked(rows);
    let inks: Vec<Samples> = whole.plates.iter().map(|p| p.ink.clone()).collect();
    assert_eq!(planes, inks);
    assert_eq!(composite, whole.composite.as_ref().map(|c| c.cmyk.clone()));
}

fn open(temp: &Temp, name: &str, options: Options) -> Cache {
    Cache::open(&temp.path(name), Path::new(GS), options).unwrap()
}

/// P6: `fetch` in one cache and `fetch_rows` in another give the same planes and the same
/// `index.txt`; each entry is read by the other path; the counters agree.
fn crossed(name: &str, pdf_bytes: &[u8], recipe: &Recipe, composite: bool) -> Rendered {
    let temp = Temp::new(name);
    let input = input(&temp, name, pdf_bytes);
    let by_whole = open(&temp, "whole", Options::default());
    let by_rows = open(&temp, "rows", Options::default());
    let whole = fetch(&by_whole, &input, 1, recipe, composite).unwrap();
    let mut rows = fetch_rows(&by_rows, &input, 1, recipe, composite, MAX_BYTES).unwrap();
    same_as_whole(&mut rows.rows, &whole.rendered);
    assert_eq!(rows.complaint, whole.complaint);
    let index = |cache: &Cache| fs::read(cache.entry_dir(&input, 1, recipe).join("index.txt"));
    assert_eq!(index(&by_whole).unwrap(), index(&by_rows).unwrap());
    let mut again = fetch_rows(&by_whole, &input, 1, recipe, composite, MAX_BYTES).unwrap();
    same_as_whole(&mut again.rows, &whole.rendered);
    let back = fetch(&by_rows, &input, 1, recipe, composite).unwrap();
    assert_eq!(back.rendered, whole.rendered);
    let counts = |cache: &Cache| (cache.stats().gs_runs, cache.stats().hits);
    assert_eq!(counts(&by_whole), (1, 1));
    assert_eq!(counts(&by_rows), counts(&by_whole));
    whole.rendered
}

fn spot_page(spots: &[&[u8]]) -> Vec<u8> {
    let content = format!(
        "0.2 0.4 0 0.1 k 5 5 30 20 re f\n{}",
        spot_rect(0, 0.5, 0, 0, 10, 10)
    );
    pdf(&[&content], 50, 50, spots)
}

#[test]
fn rows_tiffsep_spot_and_composite() {
    if !gs_ready("rows_tiffsep_spot_and_composite") {
        return;
    }
    let rendered = crossed(
        "rows-tiffsep",
        &spot_page(&[b"Die"]),
        &Recipe::new(Device::Tiffsep, 72),
        true,
    );
    assert_eq!(rendered.plates.len(), 5);
    assert!(rendered.composite.is_some());
}

#[test]
fn rows_psd_named_spot() {
    if !gs_ready("rows_psd_named_spot") {
        return;
    }
    let rendered = crossed(
        "rows-psd",
        &spot_page(&[b"Die"]),
        &Recipe::new(Device::Psdcmyk16, 72),
        false,
    );
    assert_eq!(rendered.plates.last().unwrap().name, b"Die");
}

/// The case of `psd_declared_spot_is_skipped`: a declared, undrawn spot is an unnamed
/// channel without ink, dropped by rows as by `psd_rendered`.
#[test]
fn rows_psd_declared_spot_is_skipped() {
    if !gs_ready("rows_psd_declared_spot_is_skipped") {
        return;
    }
    let rendered = crossed(
        "rows-declared",
        &spot_page(&[b"Die", b"Unused"]),
        &Recipe::new(Device::Psdcmyk16, 72),
        false,
    );
    let names: Vec<&[u8]> = rendered.plates.iter().map(|p| p.name.as_slice()).collect();
    assert_eq!(
        names,
        [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black", b"Die"]
    );
}

/// `--no-cache`: the reference stays readable after `fetch_rows`, and `<root>/tmp` is empty.
#[test]
fn rows_no_cache_leave_tmp_empty() {
    if !gs_ready("rows_no_cache_leave_tmp_empty") {
        return;
    }
    let temp = Temp::new("rows-no-cache");
    let input = input(&temp, "no-cache", &spot_page(&[b"Die"]));
    let options = Options {
        no_cache: true,
        ..Options::default()
    };
    let cache = open(&temp, "cache", options);
    for (device, composite) in [(Device::Tiffsep, true), (Device::Psdcmyk16, false)] {
        let recipe = Recipe::new(device, 72);
        let whole = fetch(&cache, &input, 1, &recipe, composite).unwrap();
        let mut rows = fetch_rows(&cache, &input, 1, &recipe, composite, MAX_BYTES).unwrap();
        let tmp = cache.root().join("tmp");
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0, "{device:?}");
        same_as_whole(&mut rows.rows, &whole.rendered);
        assert!(!cache.entry_dir(&input, 1, &recipe).exists());
    }
}

/// A4 with a process fill and a spot `Die`: the page of P8 and P9.
fn a4_pdf() -> Vec<u8> {
    let content = format!(
        "0.2 0.4 0 0.1 k 40 60 500 700 re f\n0 0 0 1 k 300 100 200 200 re f\n{}",
        spot_rect(0, 0.7, 100, 200, 300, 400)
    );
    pdf(&[&content], 595, 842, &[b"Die"])
}

/// P8: A4 at 1200 dpi, frame `single`: rows give the plane hashes of the whole reader;
/// times of reading a cache entry whole and by rows.
#[test]
#[ignore = "P8: A4 at 1200 dpi, measurement"]
fn rows_at_1200_dpi() {
    if !gs_ready("rows_at_1200_dpi") {
        return;
    }
    let temp = Temp::new("rows-1200");
    let input = input(&temp, "a4", &a4_pdf());
    let cache = open(&temp, "cache", Options::default());
    for (device, composite) in [(Device::Tiffsep, true), (Device::Psdcmyk16, false)] {
        let recipe = Recipe::new(device, 1200).with_frame(Frame::Single);
        let start = Instant::now();
        let built = fetch(&cache, &input, 1, &recipe, composite).unwrap();
        let build = start.elapsed();
        drop(built);
        let start = Instant::now();
        let whole = fetch(&cache, &input, 1, &recipe, composite).unwrap();
        let by_whole = start.elapsed();
        let start = Instant::now();
        let mut rows = fetch_rows(&cache, &input, 1, &recipe, composite, MAX_BYTES).unwrap();
        let (hashes, composite_rows) = rows.rows.hashes(64).unwrap();
        let by_rows = start.elapsed();
        let r = &whole.rendered;
        let expected: Vec<[u8; 32]> = r
            .plates
            .iter()
            .map(|p| plane_hash(r.width, r.height, r.bits, p))
            .collect();
        assert_eq!(hashes, expected, "{device:?}");
        assert_eq!(
            composite_rows,
            r.composite.as_ref().map(|c: &Composite| composite_hash(c))
        );
        eprintln!(
            "P8 {device:?} {}x{}: build {build:.1?}, read whole {by_whole:.1?}, read by rows with hashes {by_rows:.1?}, held {} bytes",
            r.width,
            r.height,
            rows.rows.held_bytes()
        );
    }
}

/// P9: A4 at 4000 dpi, `tiffsep` with a spot and a composite, frame `bands`. With
/// `PDFE_GSREF_ROWS_PDF=<path>` the test writes the PDF and prints the gs line; with
/// `PDFE_GSREF_ROWS_DIR=<folder>` it reads all files of the page by `PlaneRows` in step,
/// by bands of 64 rows. Peak RSS — `/usr/bin/time -l`.
#[test]
#[ignore = "P9: A4 at 4000 dpi, gs by hand"]
fn rows_at_4000_dpi() {
    if let Some(path) = std::env::var_os("PDFE_GSREF_ROWS_PDF") {
        fs::write(&path, a4_pdf()).unwrap();
        let args = Recipe::new(Device::Tiffsep, 4000)
            .with_frame(Frame::Bands)
            .gs_args();
        let quoted: Vec<String> = args.iter().map(|a| format!("'{a}'")).collect();
        println!(
            "{GS} {} -dFirstPage=1 -dLastPage=1 -sOutputFile=<folder>/p%d.tif '{}'",
            quoted.join(" "),
            Path::new(&path).display()
        );
        return;
    }
    let Some(dir) = std::env::var_os("PDFE_GSREF_ROWS_DIR") else {
        eprintln!("rows_at_4000_dpi: skipped — set PDFE_GSREF_ROWS_PDF or PDFE_GSREF_ROWS_DIR");
        return;
    };
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tif"))
        .collect();
    names.sort();
    let mut readers = Vec::new();
    for name in &names {
        let file = fs::File::open(Path::new(&dir).join(name)).unwrap();
        let reader = match name.as_str() {
            "p1.tif" => PlaneRows::tiff_composite(file, MAX_BYTES).unwrap(),
            _ => PlaneRows::tiff(file, MAX_BYTES).unwrap(),
        };
        eprintln!(
            "P9 {name}: {}x{}, RowsPerStrip {:?}, bound {} bytes",
            reader.width(),
            reader.height(),
            reader.rows_per_strip(),
            reader.bound()
        );
        if name != "p1.tif" {
            assert_eq!(reader.rows_per_strip(), Some(1), "{name}");
        }
        readers.push(reader);
    }
    assert!(names.contains(&"p1.tif".to_string()) && names.len() >= 6);
    let height = readers[0].height();
    let start = Instant::now();
    let mut bands = vec![Samples::U8(Vec::new()); readers.len()];
    let mut inked = vec![0u64; readers.len()];
    let mut y = 0;
    while y < height {
        let n = 64.min(height - y);
        for ((reader, band), inked) in readers.iter_mut().zip(&mut bands).zip(&mut inked) {
            reader.read(0, y, n, band).unwrap();
            if let Samples::U8(values) = band {
                *inked += values.iter().filter(|&&v| v != 0).count() as u64;
            }
        }
        y += n;
    }
    let held: u64 = readers.iter().map(PlaneRows::held_bytes).sum();
    eprintln!(
        "P9: {} files read in {:.1?}; held {held} bytes; inked samples {inked:?}",
        readers.len(),
        start.elapsed()
    );
}
