//! A6: robustness (brief S1-14). No panic, the outcome is `Ok` or `Err`.

mod common;

use common::robust::*;
use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Error, Options, render};

/// Render of the first page: opening and rendering may refuse, but not crash.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

/// 100 000 random paths: 10 per page of 20 × 20 pt, resolutions 72 and 150. Pages with a stroke are
/// drawn (brief S1-24, R12: before it — `NotReady`): `Ok`, a render limit or an interpreter error.
#[test]
fn random_paths() {
    let mut rng = Lcg(0x5114_a6a6);
    let (mut ok, mut stroked) = (0, 0);
    for k in 0..10_000 {
        let mut content = String::new();
        let mut stroke = false;
        for _ in 0..10 {
            let path = random_path(&mut rng);
            stroke |= ["S ", "s ", "B ", "B* ", "b ", "b* "]
                .iter()
                .any(|op| path.ends_with(&format!(" {op}")));
            content.push_str("q ");
            content.push_str(&path);
            content.push_str("Q ");
        }
        let mut options = common::gs_options(if k % 2 == 0 { 72 } else { 150 });
        // Every fourth one — as a 'draft'.
        options.draft = k % 4 == 3;
        let bytes = Pdf::new("0 0 20 20", &content).bytes();
        let result = exercise(&bytes, &options).expect("the file opens");
        match result {
            Ok(_) => {
                ok += 1;
                stroked += usize::from(stroke);
            }
            Err(code) if stroke => {
                assert!(
                    code == "render.not_ready"
                        || code == "render.limit"
                        || code.starts_with("pdf."),
                    "{code}"
                );
            }
            Err(_) => {}
        }
    }
    eprintln!("drawn {ok}, of them with a stroke {stroked}");
    assert!(
        ok > 1000 && stroked > 500,
        "drawn {ok}, with a stroke {stroked}"
    );
}

/// Replacements of a byte of the decoded content: 10 000 positions per file for five files of the
/// synthetics.
#[test]
fn byte_replacements() {
    let files = BYTE_FILES;
    let mut rng = Lcg(0x5114_b17e);
    for content in files {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = BYTE_RESOURCES.into();
        for _ in 0..10_000 {
            let mut mutated = pdf.clone();
            let at = rng.below(mutated.content.len() as u64) as usize;
            mutated.content[at] = REPLACEMENTS[rng.below(6) as usize];
            let _ = exercise(&mutated.bytes(), &common::gs_options(72));
        }
    }
}

/// The 'draft' of `prod-1…3` at 72 and 300 ppi — `Ok`, two runs are equal, the plates by
/// composition as in gs (brief S1-15, A4). Needs `corpus-private/prod/`.
#[test]
#[ignore]
fn draft_of_prod_files() {
    let root = gsref::cli::main_checkout()
        .expect("main copy")
        .join("corpus-private/prod");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("corpus-private/prod")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "pdf"))
        .collect();
    files.sort();
    assert!(!files.is_empty());
    let cache = cache();
    for (k, path) in files.iter().enumerate() {
        let bytes = std::fs::read(path).unwrap();
        let doc = open(&bytes);
        for ppi in [72, 300] {
            let mut o = common::gs_options(ppi);
            o.draft = true;
            for number in 1..=doc.page_count() {
                let page = doc.page(number).unwrap().unwrap();
                let a = render(&doc, &page, &o);
                let b = render(&doc, &page, &o);
                let (a, b) = match (a, b) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(Error::Limit { what, .. }), _) => {
                        panic!("prod-{}: p. {number}, {ppi} ppi: limit {what}", k + 1)
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        panic!("prod-{}: p. {number}, {ppi} ppi: {}", k + 1, e.code())
                    }
                };
                assert_eq!(
                    plates_hash(&to_gsref(&a.plates)),
                    plates_hash(&to_gsref(&b.plates)),
                    "prod-{}: p. {number}, {ppi} ppi",
                    k + 1
                );
                // Brief S1-15, A4: the plates of spot colourants by composition as in gs
                // (`tiffsep`, the recipe of the reference; the reference — one gs process at a
                // time, from the `gsref` cache). The names — only in the comparison, the output has
                // the count.
                let ours: Vec<Vec<u8>> = to_gsref(&a.plates)
                    .plates
                    .iter()
                    .map(|p| p.name.clone())
                    .collect();
                let input = gsref::Input {
                    path: path.clone(),
                    label: Some(format!("prod-{}", k + 1)),
                    sha256: gsref::sha256(&bytes),
                    tags: Vec::new(),
                };
                let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, ppi);
                recipe.profiles = Some(Set::Gsref.recipe());
                let (reference, complaint) =
                    gsref::reference(&cache, &input, number as u32, &recipe).unwrap_or_else(|e| {
                        panic!("prod-{}: p. {number}, {ppi} ppi: no reference {e:?}", k + 1)
                    });
                let theirs: Vec<Vec<u8>> =
                    reference.plates.iter().map(|p| p.name.clone()).collect();
                assert_eq!(
                    ours,
                    theirs,
                    "prod-{}: p. {number}, {ppi} ppi: the plates are not as in gs",
                    k + 1
                );
                eprintln!(
                    "prod-{}: p. {number}, {ppi} ppi — Ok, tasks skipped {}, plates {} as in gs (gs complaint: {complaint})",
                    k + 1,
                    a.skipped.len(),
                    ours.len()
                );
            }
        }
    }
}

// ---------- A6 (brief S1-15): random spaces ----------

/// 3 000 pages of four random spaces each (DeviceN names, Indexed bases, nested alternates), fills
/// with a random number of components, overprint and intents; every fourth one — as a 'draft'. No
/// panic: the outcome is `Ok` or `Err`.
#[test]
fn random_spaces() {
    let mut rng = Lcg(0x5115_a6c5);
    let (mut ok, mut refused) = (0, 0);
    for k in 0..3_000 {
        let mut objects = Vec::new();
        let mut spaces = String::new();
        let mut content = String::new();
        for i in 0..4 {
            let (space, n) = random_space(&mut rng, &mut objects, 0);
            spaces.push_str(&format!("/X{i} {space} "));
            let count = if rng.below(6) == 0 {
                rng.below(10) as usize
            } else {
                n
            };
            let tones: Vec<String> = (0..count).map(|_| tone_of(&mut rng)).collect();
            if rng.below(4) == 0 {
                content.push_str("/OP gs ");
            }
            if rng.below(6) == 0 {
                content.push_str(["/Perceptual ri ", "/Saturation ri "][rng.below(2) as usize]);
            }
            let op = ["scn", "sc"][rng.below(2) as usize];
            content.push_str(&format!(
                "/X{i} cs {} {op} {} 0 5 5 re f ",
                tones.join(" "),
                5 * i
            ));
        }
        let mut pdf = Pdf::new("0 0 20 20", &content);
        pdf.resources = format!(
            "/ColorSpace << {spaces}>> /ExtGState << /OP << /OP true /op true /OPM 1 >> >>"
        );
        pdf.objects = objects;
        let mut options = common::gs_options(72);
        options.draft = k % 4 == 3;
        match exercise(&pdf.bytes(), &options) {
            Some(Ok(_)) => ok += 1,
            Some(Err(_)) => refused += 1,
            None => {}
        }
    }
    eprintln!("random spaces: Ok {ok}, refusals {refused}");
    // S1-263 P5: no kind of these spaces refuses the page any more (P5-4, P5-5: the paint left
    // out or the operator skipped).
    assert!(ok > 300 && refused == 0, "Ok {ok}, refusals {refused}");
}
