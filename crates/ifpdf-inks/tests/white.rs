//! `ifpdf_inks::white` under black point compensation: a process plate it says a white leaves at
//! 0 is 0 in 16 bits with `ifpdf_color::Options::bpc` on too, at the relative colorimetric
//! intent, the only one the hook answers for.
use std::sync::Arc;

use ifpdf_color::{
    Converter, Intent, Options, Painted, Planes, Profiles, builtin_gray_profile,
    builtin_rgb_profile,
};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, ObjId};

const INTENT: Intent = Intent::RelativeColorimetric;

/// Three profiles of the repository: a coated and an uncoated condition and a linear table.
const PROFILES: [&str; 3] = [
    "ifpdf-color/profiles/ISOcoated_v2_bas.ICC",
    "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC",
    "ifpdf-transform/tests/data/s152_cmyk_linear.icc",
];

/// The dictionaries of the CIE-based spaces: D50 and D65 white points, a gamma, a matrix.
const DICTS: [&[u8]; 3] = [
    b"<</WhitePoint [0.9642 1 0.8249] /Gamma 2.2>>",
    b"<</WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 \
      0.7152 0.1192 0.1805 0.0722 0.9505]>>",
    b"<</WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127]>>",
];

/// A space by its name and its white.
type White = (&'static str, ColorSpace, Vec<f64>);

/// The spaces the hook answers for, each with its white.
fn spaces() -> (Document, [White; 4]) {
    let mut objects = vec![
        b"<</Type /Catalog /Pages 2 0 R>>".to_vec(),
        b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec(),
        ifpdf_cos::testing::page("[]", ""),
    ];
    objects.extend(DICTS.map(<[u8]>::to_vec));
    let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
    let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("a document");
    let [gray, rgb, lab] = [4, 5, 6].map(|num| {
        let value = doc.value(ObjId { num, r#gen: 0 });
        Src::Value(value.expect("read").expect("an object"))
    });
    let spaces = [
        ("DeviceRGB", ColorSpace::DeviceRGB, vec![1.0; 3]),
        ("CalGray", ColorSpace::CalGray(gray), vec![1.0]),
        ("CalRGB", ColorSpace::CalRGB(rgb), vec![1.0; 3]),
        ("Lab", ColorSpace::Lab(lab), vec![100.0, 0.0, 0.0]),
    ];
    (doc, spaces)
}

/// The process plates of `components` in `space` in 16 bits, as the hook converts it but for `bpc`.
fn plates(
    doc: &Document,
    output: &Arc<[u8]>,
    bpc: bool,
    intent: Intent,
    (space, components): (&ColorSpace, &[f64]),
) -> [u16; 4] {
    let options = Options {
        bpc,
        profiles: Arc::new(Profiles::new(
            builtin_gray_profile().into(),
            builtin_rgb_profile().into(),
            Arc::clone(output),
            Arc::clone(output),
        )),
        ..Options::default()
    };
    let planes = Planes::default();
    let mut converter = Converter::new(doc, &planes, &options).expect("a converter");
    let mut values = vec![u16::MAX; planes.count()];
    let components: Vec<f32> = components.iter().map(|value| *value as f32).collect();
    let painted = converter
        .convert_paint(&Arc::new(space.clone()), &components, intent, &mut values)
        .expect("a colour");
    assert_eq!(painted, Painted::Ink);
    values[..4].try_into().expect("four plates")
}

/// What a comparison of one profile found.
#[derive(Debug, Default)]
struct Found {
    /// The spaces `white` answered for.
    answers: usize,
    /// It says 0 and the compensated plate is not.
    broken: Vec<String>,
    /// It says no and the compensated plate is 0: this hides nothing.
    reverse: usize,
}

fn compare(output: &Arc<[u8]>) -> Found {
    let (doc, spaces) = spaces();
    let mut found = Found::default();
    for (name, space, white) in &spaces {
        let mut work = Work::new(1 << 40);
        let Some(zero) = ifpdf_inks::white(&doc, output, space, white, &mut work) else {
            continue;
        };
        found.answers += 1;
        let compensated = plates(&doc, output, true, INTENT, (space, white));
        for (plate, (zero, value)) in zero.into_iter().zip(compensated).enumerate() {
            if zero && value != 0 {
                found.broken.push(format!("{name}, plate {plate}: {value}"));
            }
            found.reverse += usize::from(!zero && value == 0);
        }
    }
    found
}

#[test]
fn white_holds_under_compensation() {
    let mut compensates = false;
    for name in PROFILES {
        let path = format!("{}/../{name}", env!("CARGO_MANIFEST_DIR"));
        let output: Arc<[u8]> = std::fs::read(path).expect("a profile").into();
        let found = compare(&output);
        assert_eq!(found.answers, 4, "{name}");
        assert_eq!(found.broken, Vec::<String>::new(), "{name}");
        let (doc, _) = spaces();
        let black = (&ColorSpace::DeviceRGB, [0.0; 3].as_slice());
        let [off, on] = [false, true].map(|bpc| plates(&doc, &output, bpc, INTENT, black));
        compensates |= off != on;
    }
    assert!(compensates, "the option changes the black of no profile");
}

/// The CMYK output profiles of the folder `IFPDF_S378_PROFILES`, its subfolders included; counts
/// alone go to the output.
#[test]
fn white_holds_over_a_folder() {
    let Some(folder) = std::env::var_os("IFPDF_S378_PROFILES") else {
        println!("IFPDF_S378_PROFILES is not set: no folder was read");
        return;
    };
    let (mut read, mut skipped, mut silent, mut reverse) = (0, 0, 0, 0);
    let mut broken = Vec::new();
    let mut folders = vec![std::path::PathBuf::from(folder)];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).expect("a file");
            // ICC.1:2022, 7.2: the class at 12, the colour space at 16, `acsp` at 36.
            let is = |at: usize, sign: &[u8]| bytes.get(at..at + 4) == Some(sign);
            if !(is(12, b"prtr") && is(16, b"CMYK") && is(36, b"acsp")) {
                skipped += 1;
                continue;
            }
            read += 1;
            let found = compare(&bytes.into());
            silent += 4 - found.answers;
            reverse += found.reverse;
            broken.extend(found.broken);
        }
    }
    println!(
        "profiles {read}, skipped {skipped}, spaces without an answer {silent}, plates only the \
         compensated white leaves at 0 {reverse}, broken {}",
        broken.len()
    );
    assert!(read > 0, "no CMYK output profile in the folder");
    assert_eq!(broken, Vec::<String>::new());
}
