//! A4: the library with gs. Synthetic data is built here, the cache and the input store are in a
//! temporary folder. Outside macOS and with `PDFE_GSREF_SKIP=1` the tests are skipped with a line
//! in stderr.
mod common;

use std::fs;
use std::process::Command;

use common::*;
use gsref::read::{self, Gray};
use gsref::{
    COMPOSITE, Cache, Device, Options, Recipe, RefError, Rendered, Samples, Thresholds, Verdict,
    compare, reference, reference_full,
};

fn plate<'a>(rendered: &'a Rendered, name: &[u8]) -> &'a Samples {
    &rendered
        .plates
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(name)))
        .ink
}

fn names(rendered: &Rendered) -> Vec<Vec<u8>> {
    rendered.plates.iter().map(|p| p.name.clone()).collect()
}

fn no_reference(result: Result<(Rendered, bool), RefError>) -> &'static str {
    match result {
        Err(RefError::NoReference { code, .. }) => code,
        Err(RefError::Cache(e)) => panic!("cache error: {e}"),
        Ok(_) => panic!("the reference was built"),
    }
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Z1: suffixes, `Yellow` as a process one, `%`, `/`, UTF-8.
#[test]
fn spot_names() {
    if !gs_ready("spot_names") {
        return;
    }
    let temp = Temp::new("names");
    let spots: [&[u8]; 8] = [
        b"PANTONE 185 C",
        b"Die",
        b"Yellow",
        b"a/b",
        "Ä".as_bytes(),
        b"Cut%1",
        b"BLACK",
        b"cyan",
    ];
    let mut content = String::from("0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n");
    for k in 0..spots.len() {
        content.push_str(&spot_rect(k, 0.5, 40 + 7 * k as u32, 0, 7, 100));
    }
    let input = input(&temp, "spots", &pdf(&[&content], 100, 100, &spots));
    let cache = cache(&temp, Options::default());
    let (rendered, complaint) =
        reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    assert!(!complaint);
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    for spot in spots.iter().filter(|s| **s != b"Yellow") {
        expected.push(spot.to_vec());
    }
    assert_eq!(names(&rendered), expected);
    // The spot colourant `Yellow` lay on the process one: tint 0.5 gives colourant on the plate
    // Yellow.
    let Samples::U8(yellow) = plate(&rendered, b"Yellow") else {
        panic!()
    };
    assert!(yellow.contains(&128) || yellow.contains(&127));
    // Suffixes in file names: `BLACK` is number 5, `cyan` is number 6.
    let dir = cache.entry_dir(&input, 1, &Recipe::new(Device::Tiffsep, 72));
    for file in [
        "p1(BLACK5).tif",
        "p1(cyan6).tif",
        "p1(a%2Fb).tif",
        "p1(%C3%84).tif",
        "p1(Cut%251).tif",
    ] {
        assert!(dir.join(file).is_file(), "{file}");
    }
}

/// `YELLOW`/`YELLOW0` and `Die`/`DIE` — a case-insensitive volume loses a plate: `gs.inks`.
#[test]
fn case_collisions() {
    if !gs_ready("case_collisions") {
        return;
    }
    let temp = Temp::new("collide");
    let cache = cache(&temp, Options::default());
    for (name, spots) in [
        ("yellow", [b"YELLOW".as_slice(), b"YELLOW0"]),
        ("die", [b"Die".as_slice(), b"DIE"]),
    ] {
        let content = format!(
            "{}{}",
            spot_rect(0, 1.0, 0, 0, 10, 10),
            spot_rect(1, 1.0, 20, 0, 10, 10)
        );
        let input = input(&temp, name, &pdf(&[&content], 50, 50, &spots));
        let result = reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72));
        assert_eq!(no_reference(result), "gs.inks", "{name}");
    }
}

/// Spot colourants with `"` and a line feed in the name and with the tail of the record
/// `%%SeparationColor` in the name — the list is parsed correctly, the plates are found (Z1).
#[test]
fn quote_and_newline_in_name() {
    if !gs_ready("quote_and_newline_in_name") {
        return;
    }
    let temp = Temp::new("quote");
    let first: &[u8] = b"a\"b\nc";
    let second: &[u8] = b"x\" 100% ink = 0 0 0 0 CMYK";
    let content = format!(
        "{}{}",
        spot_rect(0, 1.0, 0, 0, 10, 10),
        spot_rect(1, 0.5, 20, 0, 10, 10)
    );
    let input = input(&temp, "quote", &pdf(&[&content], 50, 50, &[first, second]));
    let cache = cache(&temp, Options::default());
    let (rendered, _) = reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    expected.push(first.to_vec());
    expected.push(second.to_vec());
    assert_eq!(names(&rendered), expected);
    let Samples::U8(ink) = plate(&rendered, first) else {
        panic!()
    };
    assert_eq!(ink.iter().filter(|&&v| v == 255).count(), 100);
    let Samples::U8(ink) = plate(&rendered, second) else {
        panic!()
    };
    assert_eq!(ink.iter().filter(|&&v| v == 128 || v == 127).count(), 100);
}

/// A name of 50 letters `\u{416}`: the file name is longer than 255 bytes — `gs.error`, not cached.
#[test]
fn long_name_is_error() {
    if !gs_ready("long_name_is_error") {
        return;
    }
    let temp = Temp::new("long");
    let name = "Ж".repeat(50);
    let input = input(
        &temp,
        "long",
        &pdf(
            &[&spot_rect(0, 1.0, 0, 0, 10, 10)],
            50,
            50,
            &[name.as_bytes()],
        ),
    );
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    assert_eq!(
        no_reference(reference(&cache, &input, 1, &recipe)),
        "gs.error"
    );
    assert!(!cache.entry_dir(&input, 1, &recipe).exists());
    assert_eq!(
        no_reference(reference(&cache, &input, 1, &recipe)),
        "gs.error"
    );
    assert_eq!(cache.stats().gs_runs, 2);
}

fn many_spots(temp: &Temp, count: usize) -> gsref::Input {
    let names: Vec<String> = (1..=count).map(|k| format!("S{k}")).collect();
    let refs: Vec<&[u8]> = names.iter().map(|n| n.as_bytes()).collect();
    let mut content = String::new();
    for k in 0..count {
        content.push_str(&spot_rect(
            k,
            1.0,
            (k as u32 % 10) * 10,
            (k as u32 / 10) * 10,
            10,
            10,
        ));
    }
    input(
        temp,
        &format!("spots{count}"),
        &pdf(&[&content], 100, 100, &refs),
    )
}

/// 11 drawn spot colourants — 11 plates; 61 — `gs.spots` (the limit `-dMaxSpots=60`).
#[test]
fn spot_limit() {
    if !gs_ready("spot_limit") {
        return;
    }
    let temp = Temp::new("limit");
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let (eleven, _) = reference(&cache, &many_spots(&temp, 11), 1, &recipe).unwrap();
    assert_eq!(eleven.plates.len(), 4 + 11);
    for k in 1..=11 {
        let Samples::U8(ink) = plate(&eleven, format!("S{k}").as_bytes()) else {
            panic!()
        };
        assert_eq!(ink.iter().filter(|&&v| v == 255).count(), 100, "S{k}");
    }
    let sixty_one = many_spots(&temp, 61);
    assert_eq!(
        no_reference(reference(&cache, &sixty_one, 1, &recipe)),
        "gs.spots"
    );
    let wide = Recipe::new(Device::Psdcmyk16, 72);
    assert_eq!(
        no_reference(reference(&cache, &sixty_one, 1, &wide)),
        "gs.spots"
    );
}

/// Page 5 of 2 — `gs.nopage`; width 524 293 pt — `gs.exit`. Both are cached and read without
/// running gs.
#[test]
fn stable_refusals_are_cached() {
    if !gs_ready("stable_refusals_are_cached") {
        return;
    }
    let temp = Temp::new("refusals");
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let two = input(
        &temp,
        "two",
        &pdf(
            &["0 0 0 1 k 0 0 5 5 re f\n", "0 1 0 0 k 0 0 5 5 re f\n"],
            50,
            50,
            &[],
        ),
    );
    let wide = input(
        &temp,
        "wide",
        &pdf(&["0 0 0 1 k 0 0 5 5 re f\n"], 524_293, 10, &[]),
    );
    assert_eq!(
        no_reference(reference(&cache, &two, 5, &recipe)),
        "gs.nopage"
    );
    assert_eq!(
        no_reference(reference(&cache, &wide, 1, &recipe)),
        "gs.exit"
    );
    assert_eq!(cache.stats().gs_runs, 2);
    assert_eq!(
        no_reference(reference(&cache, &two, 5, &recipe)),
        "gs.nopage"
    );
    assert_eq!(
        no_reference(reference(&cache, &wide, 1, &recipe)),
        "gs.exit"
    );
    assert_eq!(cache.stats().gs_runs, 2);
    assert_eq!(cache.stats().hits, 2);
    // In a refusal record — only index.txt.
    let dir = cache.entry_dir(&two, 5, &recipe);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(dir.join("index.txt").is_file());
}

/// PSD: a spot colourant is declared in `/Resources` of the page but not drawn — a channel with an
/// empty name is skipped.
#[test]
fn psd_declared_spot_is_skipped() {
    if !gs_ready("psd_declared_spot_is_skipped") {
        return;
    }
    let temp = Temp::new("psd");
    let input = input(
        &temp,
        "declared",
        &pdf(
            &[&spot_rect(0, 0.5, 0, 0, 10, 10)],
            50,
            50,
            &[b"Die", b"Unused"],
        ),
    );
    let cache = cache(&temp, Options::default());
    let (rendered, _) = reference(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    expected.push(b"Die".to_vec());
    assert_eq!(names(&rendered), expected);
    // Spot colourant 0.5: in the file 32768 (Z3), colourant 65535 − 32768.
    let Samples::U16(die) = plate(&rendered, b"Die") else {
        panic!()
    };
    assert_eq!(die.iter().filter(|&&v| v == 32767).count(), 100);
    // In the cache — `p1.psd.gz` and index.txt.
    let dir = cache.entry_dir(&input, 1, &Recipe::new(Device::Psdcmyk16, 72));
    assert!(dir.join("p1.psd.gz").is_file() && !dir.join("p1.psd").exists());
    // A repeated read from the cache gives the same raster.
    let (again, _) = reference(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    assert_eq!(again, rendered);
    assert_eq!(cache.stats().hits, 1);
}

/// Ramp Z3: `tiffsep` = `psdcmyk16 >> 8` for each plate — two readers agree.
#[test]
fn ramp_eight_equals_sixteen_shifted() {
    if !gs_ready("ramp_eight_equals_sixteen_shifted") {
        return;
    }
    let temp = Temp::new("ramp");
    let mut content = String::new();
    for i in 0..300 {
        content.push_str(&format!(
            "{:.6} 0 0 0 k {i} 0 1 50 re f\n",
            i as f64 / 299.0
        ));
    }
    for i in 0..300 {
        content.push_str(&format!(
            "/CS0 cs {:.6} scn {i} 50 1 50 re f\n",
            i as f64 / 299.0
        ));
    }
    let input = input(&temp, "ramp", &pdf(&[&content], 300, 100, &[b"Die"]));
    let cache = cache(&temp, Options::default());
    let (eight, _) = reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    let (sixteen, _) = reference(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    assert_eq!(names(&eight), names(&sixteen));
    assert_eq!((eight.width, eight.height), (sixteen.width, sixteen.height));
    for name in names(&eight) {
        let (Samples::U8(a), Samples::U16(b)) = (plate(&eight, &name), plate(&sixteen, &name))
        else {
            panic!()
        };
        let shifted: Vec<u8> = b.iter().map(|&v| (v >> 8) as u8).collect();
        assert_eq!(a, &shifted, "{}", String::from_utf8_lossy(&name));
    }
    // The ramp is not empty: 300 different tones on Cyan.
    let Samples::U8(cyan) = plate(&eight, b"Cyan") else {
        panic!()
    };
    let mut tones = cyan.clone();
    tones.sort();
    tones.dedup();
    assert!(tones.len() > 200);
}

/// LZW `tiffsep` = `-sCompression=none` on the same page.
#[test]
fn lzw_equals_uncompressed() {
    if !gs_ready("lzw_equals_uncompressed") {
        return;
    }
    let temp = Temp::new("lzw");
    let mut content =
        String::from("0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n0 0 0 1 K 3 w 0 0 m 100 100 l S\n");
    content.push_str(&spot_rect(0, 0.3, 50, 10, 30, 70));
    let input = input(&temp, "lzw", &pdf(&[&content], 100, 100, &[b"Die"]));
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 150);
    let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
    let raw = temp.path("raw");
    fs::create_dir_all(&raw).unwrap();
    let status = Command::new(GS)
        .args(recipe.gs_args())
        .args(["-dFirstPage=1", "-dLastPage=1", "-sCompression=none"])
        .arg(format!("-sOutputFile={}/p%d.tif", raw.display()))
        .arg(&input.path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(status.status.success());
    for (file, name) in [
        ("p1(Cyan).tif", b"Cyan".as_slice()),
        ("p1(Black).tif", b"Black"),
        ("p1(Die).tif", b"Die"),
    ] {
        let Gray { ink, .. } = read::tiff(&fs::read(raw.join(file)).unwrap(), 1 << 30).unwrap();
        assert_eq!(&ink, plate(&rendered, name), "{file}");
    }
}

/// Two builds into two caches are byte-for-byte equal; a plate has no tag 306 (`DateTime`); in
/// `p<N>` — only the gs files and `index.txt`.
#[test]
fn builds_repeat_byte_for_byte() {
    if !gs_ready("builds_repeat_byte_for_byte") {
        return;
    }
    let temp = Temp::new("repeat");
    let content = format!(
        "0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n{}",
        spot_rect(0, 0.7, 50, 0, 10, 100)
    );
    let input = input(&temp, "repeat", &pdf(&[&content], 100, 100, &[b"Die"]));
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let first = Cache::open_in(&temp, "one");
    let second = Cache::open_in(&temp, "two");
    reference(&first, &input, 1, &recipe).unwrap();
    reference(&second, &input, 1, &recipe).unwrap();
    let a = first.entry_dir(&input, 1, &recipe);
    let b = second.entry_dir(&input, 1, &recipe);
    let mut listing: Vec<String> = fs::read_dir(&a)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    listing.sort();
    assert_eq!(
        listing,
        [
            "index.txt",
            "p1(Black).tif",
            "p1(Cyan).tif",
            "p1(Die).tif",
            "p1(Magenta).tif",
            "p1(Yellow).tif",
            "p1.tif"
        ]
    );
    for name in &listing {
        assert!(a.join(name).is_file());
        assert_eq!(
            fs::read(a.join(name)).unwrap(),
            fs::read(b.join(name)).unwrap(),
            "{name}"
        );
        if name.ends_with(".tif") {
            let tags = read::tiff_tag_ids(&fs::read(a.join(name)).unwrap()).unwrap();
            assert!(!tags.contains(&306), "{name}: the DateTime tag");
        }
    }
    // Nothing is left in the temporary folder of the cache.
    assert_eq!(fs::read_dir(temp.path("one/tmp")).unwrap().count(), 0);
}

trait OpenIn {
    fn open_in(temp: &Temp, name: &str) -> Self;
}

impl OpenIn for gsref::Cache {
    fn open_in(temp: &Temp, name: &str) -> Self {
        gsref::Cache::open(
            &temp.path(name),
            std::path::Path::new(GS),
            Options::default(),
        )
        .unwrap()
    }
}

/// A non-embedded `Arial` = `Helvetica`: held by `-dNONATIVEFONTMAP` (Z5). `Times-Roman` gives a
/// different raster — the comparison is not blind.
#[test]
fn unembedded_fonts_use_gs_substitutes() {
    if !gs_ready("unembedded_fonts_use_gs_substitutes") {
        return;
    }
    let temp = Temp::new("fonts");
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let black = |base: &str| {
        let input = input(&temp, base, &font_pdf(base));
        let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
        plate(&rendered, b"Black").clone()
    };
    let helvetica = black("Helvetica");
    assert_eq!(black("Arial"), helvetica);
    assert_ne!(black("Times-Roman"), helvetica);
}

/// `broken_info.pdf`: the reference exists, a gs complaint — yes; `Producer` does not get into the
/// cache.
#[test]
fn complaint_without_text() {
    if !gs_ready("complaint_without_text") {
        return;
    }
    let temp = Temp::new("info");
    let input = input(&temp, "broken", &broken_info_pdf());
    let cache = cache(&temp, Options::default());
    for device in [Device::Tiffsep, Device::Psdcmyk16, Device::Png16m] {
        let (_, complaint) = reference(&cache, &input, 1, &Recipe::new(device, 72)).unwrap();
        assert!(complaint, "{device:?}");
    }
    let clean = input_clean(&temp);
    let (_, complaint) = reference(&cache, &clean, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    assert!(!complaint);
    for word in ["producer", "secret", "title"] {
        assert_eq!(any_file_contains(&temp.path("cache"), word), None, "{word}");
    }
}

fn input_clean(temp: &Temp) -> gsref::Input {
    input(
        temp,
        "clean",
        &pdf(&["0 0 0 1 k 10 10 20 20 re f\n"], 100, 100, &[]),
    )
}

/// After `--rebuild` a substituted `index.txt` is replaced; without it — read as it is.
#[test]
fn rebuild_replaces_entry() {
    if !gs_ready("rebuild_replaces_entry") {
        return;
    }
    let temp = Temp::new("rebuild");
    let input = input_clean(&temp);
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let cache = cache(&temp, Options::default());
    reference(&cache, &input, 1, &recipe).unwrap();
    let index = cache.entry_dir(&input, 1, &recipe).join("index.txt");
    let original = fs::read_to_string(&index).unwrap();
    assert!(original.contains("complaint=0"));
    fs::write(&index, original.replace("complaint=0", "complaint=1")).unwrap();
    let (_, complaint) = reference(&cache, &input, 1, &recipe).unwrap();
    assert!(complaint, "without --rebuild the record is read as is");
    let rebuild = common::cache(
        &temp,
        Options {
            rebuild: true,
            ..Options::default()
        },
    );
    let (_, complaint) = reference(&rebuild, &input, 1, &recipe).unwrap();
    assert!(!complaint);
    // After `--rebuild` neither `old` nor its parent is left in the temporary folder of the cache.
    assert_eq!(fs::read_dir(temp.path("cache/tmp")).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(&index).unwrap(), original);
    assert_eq!(rebuild.stats().gs_runs, 1);
    // A substituted plate file is a cache error, not 'no reference'.
    let black = cache.entry_dir(&input, 1, &recipe).join("p1(Black).tif");
    let mut bytes = fs::read(&black).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&black, bytes).unwrap();
    assert!(matches!(
        reference(&cache, &input, 1, &recipe),
        Err(RefError::Cache(_))
    ));
}

/// The folder of a killed run with the same pid (`tmp/<pid>-<n>/out/p1(Stale).tif`) does not
/// substitute the reference: the temporary folder is always created empty.
#[test]
fn stale_scratch_is_not_reused() {
    if !gs_ready("stale_scratch_is_not_reused") {
        return;
    }
    let temp = Temp::new("stale");
    let input = input_clean(&temp);
    let cache = cache(&temp, Options::default());
    // The numbers are the process's: the next ones, with room for the tests beside this one.
    let last = cache.scratch().unwrap();
    let last = last.file_name().unwrap().to_str().unwrap();
    let last: u32 = last.rsplit('-').next().unwrap().parse().unwrap();
    for n in last + 1..last + 257 {
        let out = temp.path(&format!("cache/tmp/{}-{n}/out", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("p1(Stale).tif"), b"stale").unwrap();
    }
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
    assert_eq!(names(&rendered), PROCESS.map(|p| p.to_vec()));
    let dir = cache.entry_dir(&input, 1, &recipe);
    assert!(!dir.join("p1(Stale).tif").exists());
}

/// A 32-bit linear congruential generator with the seed `seed`.
///
fn band_page(seed: u32) -> String {
    let mut state = seed;
    let mut next = move |range: f64| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(state >> 8) / f64::from(1u32 << 24) * range
    };
    let mut content = String::from("0 0 0 1 k\n");
    for polygon in 0..8 {
        let vertices = 3 + (next(8.0) as usize);
        content.push_str(&format!("{:.3} {:.3} m\n", next(595.0), next(842.0)));
        for _ in 1..vertices {
            if polygon % 2 == 0 {
                content.push_str(&format!(
                    "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
                    next(595.0),
                    next(842.0),
                    next(595.0),
                    next(842.0),
                    next(595.0),
                    next(842.0)
                ));
            } else {
                content.push_str(&format!("{:.3} {:.3} l\n", next(595.0), next(842.0)));
            }
        }
        content.push_str(if polygon % 3 == 0 { "h f*\n" } else { "h f\n" });
    }
    content
}

/// An A4 page at 300 dpi is larger than 10⁷ bytes. Without `-dMaxBitmap` gs draws it in bands —
/// the raster differs from that of the recipe; with the key of the recipe (2·10⁹ — the frame of
/// A4 at 300 dpi, 0.56 GB, is wholly in it) and with 10¹⁶ — one pass, the rasters are equal.
///
#[test]
fn max_bitmap_draws_one_pass() {
    if !gs_ready("max_bitmap_draws_one_pass") {
        return;
    }
    let temp = Temp::new("bands");
    let input = input(&temp, "bands", &pdf(&[&band_page(3)], 595, 842, &[]));
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 300);
    assert!(
        recipe
            .gs_args()
            .iter()
            .any(|a| a == gsref::recipe::MAX_BITMAP)
    );
    let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
    let black = |key: Option<&str>| {
        let out = temp.path(&format!("raw-{}", key.unwrap_or("none")));
        fs::create_dir_all(&out).unwrap();
        let mut args: Vec<String> = recipe
            .gs_args()
            .into_iter()
            .filter(|a| a != gsref::recipe::MAX_BITMAP)
            .collect();
        args.extend(key.map(str::to_string));
        let status = Command::new(GS)
            .args(args)
            .args(["-dFirstPage=1", "-dLastPage=1"])
            .arg(format!("-sOutputFile={}/p%d.tif", out.display()))
            .arg(&input.path)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(status.status.success());
        read::tiff(&fs::read(out.join("p1(Black).tif")).unwrap(), 1 << 30)
            .unwrap()
            .ink
    };
    let one_pass = plate(&rendered, b"Black");
    assert_eq!(&black(Some("-dMaxBitmap=10000000000000000")), one_pass);
    let banded = black(None);
    let (Samples::U8(a), Samples::U8(b)) = (&banded, one_pass) else {
        panic!()
    };
    let differ = a.iter().zip(b).filter(|(x, y)| x != y).count();
    assert!(differ > 0, "the bands did not change the raster");
    eprintln!("max_bitmap_draws_one_pass: bands — {differ} samples differ");
}

/// A side that the run must not call.
struct Never;

impl gsref::side::Side for Never {
    fn name(&self) -> String {
        "never".into()
    }

    fn render(
        &self,
        _: &gsref::Input,
        _: u32,
        _: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        panic!("the side is not called: the gs reference by bands")
    }
}

/// A 4 000 × 4 000 pt page at 72 dpi at `psdcmyk16` — the frame 4 000² × 64 × 2 = 2.048·10⁹ bytes
/// is larger than `-dMaxBitmap`: gs draws in bands, the run gives the result 'gs bands' and does
/// not call the side. In the report — its own line, 'no reference' — 0.
///
#[test]
fn banded_reference_is_not_compared() {
    if !gs_ready("banded_reference_is_not_compared") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Outcome, Plan, execute};
    let temp = Temp::new("banded");
    let source = temp.path("src/big.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        &source,
        pdf(&["0 0 0 1 k 10 10 10 10 re f\n"], 4000, 4000, &[]),
    )
    .unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("big".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Psdcmyk16, 72)];
    assert!(Device::Psdcmyk16.banded(4000, 4000));
    let thresholds = gsref::Thresholds::default();
    let plan = Plan {
        cache: &cache,
        store: &store,
        rows: &rows,
        recipes: &recipes,
        side: Some(&Never),
        thresholds: &thresholds,
        jobs: 1,
        progress: None,
    };
    let pages = execute(&plan).unwrap();
    assert_eq!(pages[0].dpis[0].outcome, Outcome::Banded);
    assert_eq!(pages[0].dpis[0].verdict(), Some(gsref::Verdict::Banded));
    let meta = gsref::report::Meta {
        command: "run",
        side: Some("never".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes: &recipes,
        thresholds: &thresholds,
        settings: serde_json::Map::new(),
    };
    let md = gsref::report::markdown(&meta, &pages, &gsref::report::Timing::default());
    assert!(md.contains("| gs полосами | 1 |\n"), "{md}");
    assert!(md.contains("| нет эталона | 0 |\n"), "{md}");
    assert!(
        md.contains("| gs полосами | `gs.bands @ 72 dpi` | 1 |\n"),
        "{md}"
    );
}

/// A side 'reference + 5 on Cyan' in a 10 × 10 pt square; `mask` — with its own mask on the square.
struct Plus5<'a> {
    cache: &'a Cache,
    mask: bool,
}

impl Plus5<'_> {
    fn raster(&self, input: &gsref::Input, page: u32, recipe: &Recipe) -> Rendered {
        let (mut rendered, _) = reference(self.cache, input, page, recipe).unwrap();
        let Some(Samples::U8(cyan)) = rendered
            .plates
            .iter_mut()
            .find(|p| p.name == b"Cyan")
            .map(|p| &mut p.ink)
        else {
            panic!("no Cyan")
        };
        for v in cyan.iter_mut().filter(|v| **v > 0) {
            *v += 5;
        }
        rendered
    }
}

impl gsref::side::Side for Plus5<'_> {
    fn name(&self) -> String {
        "plus5".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        Ok(self.raster(input, page, recipe))
    }

    fn render_smooth(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>), gsref::side::Refusal> {
        let rendered = self.raster(input, page, recipe);
        if !self.mask {
            return Ok((rendered, None));
        }
        let mut smooth = gsref::Smooth::new(rendered.width, rendered.height);
        let Some(Samples::U8(cyan)) = rendered
            .plates
            .iter()
            .find(|p| p.name == b"Cyan")
            .map(|p| &p.ink)
        else {
            panic!("no Cyan")
        };
        for (i, _) in cyan.iter().enumerate().filter(|(_, v)| **v > 0) {
            let (x, y) = (i as u32 % rendered.width, i as u32 / rendered.width);
            smooth.set(x, y, Some(gsref::Source::Shade));
        }
        Ok((rendered, Some(smooth)))
    }
}

/// The mask of the side reaches the comparison in the run (`run::execute`). A square of Cyan 0.5
/// with +5: with a mask — 'smooth colour', 'match within tolerance'; without a mask — real.
///
#[test]
fn smooth_mask_reaches_compare() {
    if !gs_ready("smooth_mask_reaches_compare") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Outcome, Plan, execute};
    let temp = Temp::new("smooth");
    let source = temp.path("src/square.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        &source,
        pdf(&["0.5 0 0 0 k 10 10 10 10 re f\n"], 30, 30, &[]),
    )
    .unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("square".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Tiffsep, 72)];
    let thresholds = gsref::Thresholds::default();
    let outcome = |mask: bool| {
        let side = Plus5 {
            cache: &cache,
            mask,
        };
        let plan = Plan {
            cache: &cache,
            store: &store,
            rows: &rows,
            recipes: &recipes,
            side: Some(&side),
            thresholds: &thresholds,
            jobs: 1,
            progress: None,
        };
        let pages = execute(&plan).unwrap();
        match &pages[0].dpis[0].outcome {
            Outcome::Compared(results) => results.clone(),
            other => panic!("{other:?}"),
        }
    };
    let masked = outcome(true);
    let cyan = masked.units.iter().find(|u| u.name == b"Cyan").unwrap();
    assert_eq!(cyan.smooth.len(), 1);
    assert_eq!((cyan.smooth[0].smooth, cyan.real), (100, 0));
    assert_eq!(masked.verdict(), gsref::Verdict::Tolerance);
    let plain = outcome(false);
    let cyan = plain.units.iter().find(|u| u.name == b"Cyan").unwrap();
    assert!(cyan.smooth.is_empty() && cyan.real > 0);
    assert_eq!(plain.verdict(), gsref::Verdict::Divergence);
}

/// `reference_full` at `tiffsep` gives the composite `p1.tif` and the numbers
/// `%%SeparationColor`; from the cache — the same; `reference` and `psdcmyk16` do not give the
/// composite. The same gs files laid out by the side `dir` (`p.tif` is the composite) match the
/// reference also in the unit `CMYK`.
#[test]
fn composite_and_colors_from_tiffsep() {
    if !gs_ready("composite_and_colors_from_tiffsep") {
        return;
    }
    let temp = Temp::new("composite");
    let mut content = String::from("0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n");
    content.push_str(&spot_rect(0, 0.5, 30, 10, 40, 60));
    content.push_str(&spot_rect(1, 1.0, 60, 30, 30, 60));
    let spots: [&[u8]; 2] = [b"Die", b"Varnish"];
    let input = input(&temp, "composite", &pdf(&[&content], 100, 100, &spots));
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let (plain, _) = reference(&cache, &input, 1, &recipe).unwrap();
    assert_eq!(plain.composite, None);
    let (full, _) = reference_full(&cache, &input, 1, &recipe).unwrap();
    assert_eq!(
        cache.stats().gs_runs,
        1,
        "the second call is from the cache"
    );
    assert_eq!(full.plates, plain.plates);
    let composite = full.composite.clone().expect("tiffsep composite");
    assert_eq!(
        (composite.width, composite.height),
        (full.width, full.height)
    );
    // The alternate of both spot colourants is C1 [0 0.5 1 0]: number = ⌊⌊c·65535⌋·32760/65535 +
    // ½⌋.
    let frac = |c: f64| {
        let u = (c * 65535.0).floor();
        (u * 32760.0 / 65535.0 + 0.5).floor() as u16
    };
    let want = [frac(0.0), frac(0.5), frac(1.0), frac(0.0)];
    assert_eq!(composite.colors, vec![want; 2]);
    let dir = cache.entry_dir(&input, 1, &recipe);
    let index = fs::read_to_string(dir.join("index.txt")).unwrap();
    let line = format!("color {} {} {} {}\n", want[0], want[1], want[2], want[3]);
    assert_eq!(index.matches(&line).count(), 2, "{index}");
    // A new cache on the same files: the composite and the numbers are read from index.txt.
    let again = Cache::open(
        &temp.path("cache"),
        std::path::Path::new(GS),
        Options::default(),
    )
    .unwrap();
    let (cached, _) = reference_full(&again, &input, 1, &recipe).unwrap();
    assert_eq!(again.stats().gs_runs, 0);
    assert_eq!(cached, full);
    // psdcmyk16 does not give the composite.
    let (psd, _) = reference_full(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    assert_eq!(psd.composite, None);

    // Side `dir` from the same gs files.
    let side = gsref::side::DirSide {
        root: temp.path("side"),
        max_pixels: 1 << 30,
    };
    let page = side.page_dir(&input, 1, &recipe);
    fs::create_dir_all(&page).unwrap();
    for (from, to) in [
        ("p1(Cyan).tif", "p(Cyan).tif"),
        ("p1(Magenta).tif", "p(Magenta).tif"),
        ("p1(Yellow).tif", "p(Yellow).tif"),
        ("p1(Black).tif", "p(Black).tif"),
        ("p1(Die).tif", "s1(Die).tif"),
        ("p1(Varnish).tif", "s2(Varnish).tif"),
        ("p1.tif", "p.tif"),
    ] {
        fs::copy(dir.join(from), page.join(to)).unwrap();
    }
    use gsref::side::Side;
    let rendered = side.render(&input, 1, &recipe).unwrap();
    assert_eq!(
        rendered.composite.as_ref().map(|c| &c.cmyk),
        Some(&composite.cmyk)
    );
    let results = compare(&rendered, &full, &Thresholds::default());
    let last = results.units.last().unwrap();
    assert_eq!(last.name, COMPOSITE);
    assert_eq!(last.diff, 0);
    assert_eq!(results.verdict(), Verdict::Match);
    // The same composite is heavier by one pixel — the unit `CMYK` sees the difference.
    let mut heavier = rendered.clone();
    if let Some(c) = heavier.composite.as_mut() {
        let k = c.cmyk[3];
        c.cmyk[3] = if k < 128 { k + 40 } else { k - 40 };
    }
    let results = compare(&heavier, &full, &Thresholds::default());
    assert_eq!(results.units.last().unwrap().diff, 1);
}

/// A 220 × 40 page with the text 'Hamburg' in a non-embedded CID font (`UniJIS-UCS2-H`,
/// Adobe-Japan1, CIDFontType0 without a program).
fn cid_pdf() -> Vec<u8> {
    let content = b"BT /F1 24 Tf 5 10 Td <00480061006D0062007500720067> Tj ET";
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content);
    stream.extend_from_slice(b"\nendstream");
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 220 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream,
        b"<< /Type /Font /Subtype /Type0 /BaseFont /PDFETestGothic-W5-UniJIS-UCS2-H /Encoding /UniJIS-UCS2-H /DescendantFonts [6 0 R] >>".to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /PDFETestGothic-W5 /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> /FontDescriptor 7 0 R /DW 600 >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /PDFETestGothic-W5 /Flags 4 /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>".to_vec(),
    ];
    assemble(&objects, "/Root 1 0 R", 0)
}

/// The TTF of the CID substitution in the test is Liberation Sans of the engine map (of a CID
/// substitution gs takes only TrueType; the glyphs of 'Hamburg' are in it).
const CID_TTF: &[u8] =
    include_bytes!("../../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");

/// Side 'twin': the render is the gs reference with the TTF of the CID substitution (`poke` — one
/// pixel of the Black plate shifted by 1); in the gate — the TTF bytes (`twin`; without them —
/// rollback A6 'twin removed') and the name of the CID font.
struct CidTwin<'a> {
    cache: &'a Cache,
    poke: bool,
    twin: bool,
}

impl CidTwin<'_> {
    fn raster(&self, input: &gsref::Input, page: u32, recipe: &Recipe) -> Rendered {
        let mut twin = recipe.clone();
        twin.cid_font = Some(gsref::fonts::CidFont::new(CID_TTF.into()));
        let (mut rendered, _) = reference_full(self.cache, input, page, &twin).unwrap();
        if self.poke {
            let black = rendered
                .plates
                .iter_mut()
                .find(|p| p.name == b"Black")
                .unwrap();
            let Samples::U8(ink) = &mut black.ink else {
                panic!("not 8 bit")
            };
            ink[0] = ink[0].wrapping_add(1);
        }
        rendered
    }
}

impl gsref::side::Side for CidTwin<'_> {
    fn name(&self) -> String {
        "cid-twin".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        Ok(self.raster(input, page, recipe))
    }

    fn render_standard(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>, gsref::side::ByStandard), gsref::side::Refusal>
    {
        let gate = gsref::side::ByStandard {
            cid_font: self.twin.then(|| CID_TTF.into()),
            cid_fonts: vec!["PDFETestGothic-W5".into()],
            ..Default::default()
        };
        Ok((self.raster(input, page, recipe), None, gate))
    }
}

/// A page with a substitution of a non-embedded CID font, the render of the side is byte-for-byte
/// equal to the twin (gs with the same TTF, `-sCIDFSubstFont`) — the result is 'by decision'; the
/// same page with the render shifted by 1 pixel — the result of the comparison with the twin. The
/// twin differs from the main reference (gs substitutes its own font), its key is different; the
/// report — the section 'By decision' with the font name, `report.json` — the code. Rollback A6
/// 'twin removed' (the side does not give the TTF bytes): there is no twin — the result of the
/// main comparison.
#[test]
fn cid_twin_decision() {
    if !gs_ready("cid_twin_decision") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Plan, execute};
    let temp = Temp::new("cid-twin");
    let source = temp.path("src/cid.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, cid_pdf()).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("cid".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Tiffsep, 72)];
    let thresholds = Thresholds::default();
    let run = |side: &CidTwin<'_>| {
        let plan = Plan {
            cache: &cache,
            store: &store,
            rows: &rows,
            recipes: &recipes,
            side: Some(side),
            thresholds: &thresholds,
            jobs: 1,
            progress: None,
        };
        execute(&plan).unwrap()
    };
    let exact = CidTwin {
        cache: &cache,
        poke: false,
        twin: true,
    };
    let pages = run(&exact);
    let dpi = &pages[0].dpis[0];
    assert_eq!(dpi.twin, Some(Verdict::Match), "{dpi:?}");
    assert!(dpi.twin_cid);
    assert_eq!(dpi.twin_refusal, None);
    // The main reference is gs with its own substitution: the side is not equal to it.
    let gsref::run::Outcome::Compared(main) = &dpi.outcome else {
        panic!("not compared: {dpi:?}")
    };
    assert_ne!(main.verdict(), Verdict::Match);
    assert_eq!(pages[0].verdict(), Some(Verdict::Decision));
    let mut twin = recipes[0].clone();
    twin.cid_font = Some(gsref::fonts::CidFont::new(CID_TTF.into()));
    assert_ne!(twin.key(), recipes[0].key());

    let meta = gsref::report::Meta {
        command: "run",
        side: Some("cid-twin".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes: &recipes,
        thresholds: &thresholds,
        settings: serde_json::Map::new(),
    };
    let md = gsref::report::markdown(&meta, &pages, &gsref::report::Timing::default());
    assert!(md.contains("| по решению | 1 |\n"), "{md}");
    let section = md.split("## По решению").nth(1).unwrap();
    assert!(
        section.contains("| cid | 1 | 72 | /PDFETestGothic-W5 |"),
        "{md}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&gsref::report::json(&meta, &pages)).unwrap();
    assert_eq!(json["pages"][0]["verdict"], "decision");
    assert_eq!(json["pages"][0]["dpi"][0]["twin_cid"], true);

    // The render of the side is shifted by 1 pixel — the result of the comparison with the twin.
    let poked = CidTwin {
        cache: &cache,
        poke: true,
        twin: true,
    };
    let input = store_input(&store, &rows[0]);
    let expected = compare(
        &poked.raster(&input, 1, &recipes[0]),
        &side_twin(&cache, &input),
        &thresholds,
    )
    .verdict();
    assert_ne!(expected, Verdict::Match);
    let pages = run(&poked);
    assert_eq!(pages[0].dpis[0].twin, Some(expected));
    assert_eq!(pages[0].verdict(), Some(expected));

    // Rollback A6 'twin removed': the same render of the side without the TTF bytes — the result of
    // the main comparison (for the stamps — 'divergence'), not 'by decision'.
    let off = CidTwin {
        cache: &cache,
        poke: false,
        twin: false,
    };
    let pages = run(&off);
    let dpi = &pages[0].dpis[0];
    assert_eq!((dpi.twin, dpi.twin_cid), (None, false), "{dpi:?}");
    assert_eq!(pages[0].verdict(), Some(main.verdict()));
    assert_ne!(pages[0].verdict(), Some(Verdict::Decision));
}

/// A 160 × 60 page with non-embedded `/Type1 /ZapfDingbats` (code 0x22) and `/Type1 /Symbol` (codes
/// 0x61, 0xE2) without programs, 40 pt.
fn symbol_pdf() -> Vec<u8> {
    let content = b"BT /F1 40 Tf 5 15 Td <22> Tj /F2 40 Tf <61E2> Tj ET";
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content);
    stream.extend_from_slice(b"\nendstream");
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> >>".to_vec(),
        stream,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>".to_vec(),
    ];
    assemble(&objects, "/Root 1 0 R", 0)
}

/// The Type 1 programs of the symbolic substitution of the engine — in the order of
/// `ifpdf_content::substitute::SYMBOLIC`.
const SYMBOL_PFA: &[u8] = include_bytes!("../../ifpdf-font/fonts/symbol/PDFESymbol-Regular.pfa");
const DINGBATS_PFA: &[u8] =
    include_bytes!("../../ifpdf-font/fonts/symbol/PDFEDingbats-Regular.pfa");

fn symbol_fonts() -> Vec<gsref::fonts::SymbolFont> {
    vec![
        gsref::fonts::SymbolFont::new("Symbol", SYMBOL_PFA.into()),
        gsref::fonts::SymbolFont::new("ZapfDingbats", DINGBATS_PFA.into()),
    ]
}

/// Side 'symbolic twin': the render is the gs reference with symbolic fonts in the map (for a
/// recipe without a map — the reference of the recipe itself); `poke` — one pixel of the Black
/// plate shifted by 1; in the gate — the list of symbolic fonts (`list`; without it — rollback
/// 'side without a list').
struct SymbolTwin<'a> {
    cache: &'a Cache,
    poke: bool,
    list: bool,
}

impl SymbolTwin<'_> {
    fn raster(&self, input: &gsref::Input, page: u32, recipe: &Recipe) -> Rendered {
        let mut twin = recipe.clone();
        if twin.fonts {
            twin.symbol_fonts = symbol_fonts();
        }
        let (mut rendered, _) = reference_full(self.cache, input, page, &twin).unwrap();
        if self.poke {
            let black = rendered
                .plates
                .iter_mut()
                .find(|p| p.name == b"Black")
                .unwrap();
            let Samples::U8(ink) = &mut black.ink else {
                panic!("not 8 bit")
            };
            ink[0] = ink[0].wrapping_add(1);
        }
        rendered
    }
}

impl gsref::side::Side for SymbolTwin<'_> {
    fn name(&self) -> String {
        "symbol-twin".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        Ok(self.raster(input, page, recipe))
    }

    fn render_standard(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>, gsref::side::ByStandard), gsref::side::Refusal>
    {
        let gate = gsref::side::ByStandard {
            symbol_fonts: match self.list {
                true => symbol_fonts(),
                false => Vec::new(),
            },
            ..Default::default()
        };
        Ok((self.raster(input, page, recipe), None, gate))
    }
}

/// A page with non-embedded Symbol and ZapfDingbats, the render of the side is byte-for-byte equal
/// to the twin (gs with the Type 1 programs of the engine in the map) — the result is 'by
/// decision', in the report — the names of the map and the mark of the twin; the render shifted by
/// 1 pixel — the result of the comparison with the twin, a line in the second table of the section.
/// A side without a list — the result of the main comparison. A recipe without a map with the list
/// of the side — there is no twin, there is no error.
#[test]
fn symbol_twin_decision() {
    if !gs_ready("symbol_twin_decision") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Plan, execute};
    let temp = Temp::new("symbol-twin");
    let source = temp.path("src/sym.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, symbol_pdf()).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("sym".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Tiffsep, 72)];
    assert!(recipes[0].fonts);
    let thresholds = Thresholds::default();
    let run = |side: &SymbolTwin<'_>, recipes: &[Recipe]| {
        let plan = Plan {
            cache: &cache,
            store: &store,
            rows: &rows,
            recipes,
            side: Some(side),
            thresholds: &thresholds,
            jobs: 1,
            progress: None,
        };
        execute(&plan).unwrap()
    };
    let report = |pages: &[gsref::run::PageResult], recipes: &[Recipe]| {
        let meta = gsref::report::Meta {
            command: "run",
            side: Some("symbol-twin".into()),
            manifest: [0; 32],
            warnings: Vec::new(),
            recipes,
            thresholds: &thresholds,
            settings: serde_json::Map::new(),
        };
        let md = gsref::report::markdown(&meta, pages, &gsref::report::Timing::default());
        let json: serde_json::Value =
            serde_json::from_str(&gsref::report::json(&meta, pages)).unwrap();
        (md, json)
    };
    let exact = SymbolTwin {
        cache: &cache,
        poke: false,
        list: true,
    };
    let pages = run(&exact, &recipes);
    let dpi = &pages[0].dpis[0];
    assert_eq!(dpi.twin, Some(Verdict::Match), "{dpi:?}");
    assert!(dpi.twin_symbol && !dpi.twin_cid, "{dpi:?}");
    assert_eq!(dpi.twin_refusal, None);
    assert_eq!(dpi.symbol_fonts, ["Symbol", "ZapfDingbats"]);
    // The main reference is gs with the Liberation map: the side is not equal to it.
    let gsref::run::Outcome::Compared(main) = &dpi.outcome else {
        panic!("not compared: {dpi:?}")
    };
    let main = main.verdict();
    assert_ne!(main, Verdict::Match);
    assert_eq!(pages[0].verdict(), Some(Verdict::Decision));
    let (md, json) = report(&pages, &recipes);
    assert!(md.contains("| по решению | 1 |\n"), "{md}");
    let section = md.split("## По решению").nth(1).unwrap();
    let first = section.split("с другим итогом").next().unwrap();
    assert!(
        first.contains("| sym | 1 | 72 | /Symbol, /ZapfDingbats |"),
        "{md}"
    );
    assert_eq!(json["pages"][0]["verdict"], "decision");
    let entry = &json["pages"][0]["dpi"][0];
    assert_eq!(
        entry["symbol_fonts"],
        serde_json::json!(["Symbol", "ZapfDingbats"])
    );
    assert_eq!(entry["twin_symbol"], true);

    // The render of the side is shifted by 1 pixel — the result of the comparison with the twin, a
    // line in the second table of the section.
    let poked = SymbolTwin {
        cache: &cache,
        poke: true,
        list: true,
    };
    let input = store_input(&store, &rows[0]);
    let mut twin = recipes[0].clone();
    twin.symbol_fonts = symbol_fonts();
    let expected = compare(
        &poked.raster(&input, 1, &recipes[0]),
        &reference_full(&cache, &input, 1, &twin).unwrap().0,
        &thresholds,
    )
    .verdict();
    assert_ne!(expected, Verdict::Match);
    let pages = run(&poked, &recipes);
    assert_eq!(pages[0].dpis[0].twin, Some(expected));
    assert_eq!(pages[0].verdict(), Some(expected));
    let (md, _) = report(&pages, &recipes);
    let section = md.split("## По решению").nth(1).unwrap();
    let other = section.split("с другим итогом").nth(1).unwrap();
    assert!(
        other.contains("| sym | 1 | 72 | /Symbol, /ZapfDingbats | "),
        "{md}"
    );

    // Rollback 'side without a list': the same render — the result of the main comparison.
    let off = SymbolTwin {
        cache: &cache,
        poke: false,
        list: false,
    };
    let pages = run(&off, &recipes);
    let dpi = &pages[0].dpis[0];
    assert_eq!((dpi.twin, dpi.twin_symbol), (None, false), "{dpi:?}");
    assert_eq!(pages[0].verdict(), Some(main));
    assert_ne!(pages[0].verdict(), Some(Verdict::Decision));

    // A recipe without a map, a side with a list: there is no twin with symbolic fonts
    // (`Recipe::check` will not accept it), there is no error, the result of the main comparison.
    let mut plain = Recipe::new(Device::Tiffsep, 72);
    plain.fonts = false;
    let plain = [plain];
    let pages = run(&poked, &plain);
    let dpi = &pages[0].dpis[0];
    assert_eq!(
        (dpi.twin, dpi.twin_symbol, dpi.twin_refusal),
        (None, false, None),
        "{dpi:?}"
    );
    let gsref::run::Outcome::Compared(main) = &dpi.outcome else {
        panic!("not compared: {dpi:?}")
    };
    assert_ne!(main.verdict(), Verdict::Match);
    assert_eq!(pages[0].verdict(), Some(main.verdict()));
}

fn store_input(store: &gsref::inputs::Store, row: &gsref::inputs::Row) -> gsref::Input {
    match store.resolve(row).unwrap() {
        gsref::inputs::Resolved::Ready(input) => input,
        gsref::inputs::Resolved::Changed { .. } => unreachable!(),
    }
}

/// The twin reference of the page `input` (recipe `tiffsep` 72 with the TTF of the CID
/// substitution).
fn side_twin(cache: &Cache, input: &gsref::Input) -> Rendered {
    let mut recipe = Recipe::new(Device::Tiffsep, 72);
    recipe.cid_font = Some(gsref::fonts::CidFont::new(CID_TTF.into()));
    reference_full(cache, input, 1, &recipe).unwrap().0
}
