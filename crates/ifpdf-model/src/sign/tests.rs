//! Time is only printed.
//!
//!
use std::time::{Duration, Instant};

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Bytes, Limits};

use super::{Source, Walk, docmdp, perms, signed_with};
use crate::Document;
use crate::steps::of;

/// A file: catalog 1 with `/AcroForm << /Fields [fields] >>`, root 2, page 3, content 4; `bodies` —
/// the other bodies in ascending number.
fn file(fields: &str, bodies: &[(u32, String)]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{fields}] >> >>");
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let base: [(u32, String); 4] = [
        (1, catalog),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>".into(),
        ),
        (4, "<< /Length 0 >>\nstream\n\nendstream".into()),
    ];
    for (number, body) in base.iter().chain(bodies) {
        rows.push((
            *number,
            Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
        ));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

fn refs(numbers: std::ops::Range<u32>) -> String {
    numbers
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The walk: the result, the count, the `File::get` parses per walk and the time.
fn walk(bytes: Vec<u8>, limits: &Limits) -> (Result<bool, String>, Walk, usize, Duration) {
    let doc = Document::open(Bytes::from(bytes), limits).unwrap();
    let parses = || doc.store().file().map_or(0, |file| file.parse_count());
    let before = parses();
    let mut walk = Walk::default();
    let started = Instant::now();
    let signed = signed_with(Source::of(&doc), &mut walk);
    let elapsed = started.elapsed();
    (signed, walk, parses() - before, elapsed)
}

/// `/Fields` has n direct fields `<< /Kids 10 0 R >>`, object 10 is an array of m references (to
/// missing objects). An array by reference is walked once: n roots and m items go on the stack, not
/// n·m. Without a parse cache there are exactly 2 per walk: the catalog (`Source::catalog`) and
/// array 10 once; a missing object is not a parse.
#[test]
fn shared_kids_array_is_walked_once() {
    const N: usize = 32_000;
    const M: u32 = 32_000;
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let fields = vec!["<< /Kids 10 0 R >>"; N].join(" ");
    let bytes = file(&fields, &[(10, format!("[{}]", refs(11..11 + M)))]);
    let (signed, walk, parses, elapsed) = walk(bytes, &limits);
    eprintln!(
        "n = m = 32 000: {elapsed:?}, parses {parses}, onto the stack {}, peak {} ({} B)",
        walk.pushed,
        walk.peak,
        walk.peak * size_of::<super::Item>()
    );
    assert_eq!(signed, Ok(false));
    assert_eq!(parses, 2);
    assert_eq!(walk.pushed, N + M as usize);
    assert!(walk.peak <= N + M as usize, "{walk:?}");
}

/// 10⁵ fields `<< /Kids 10 0 R >>`, object 10 is an array of references to all of them. Before,
/// each nesting level put the array again (peak — 64 copies of the array); now the array goes
/// once: the root and 10⁵ items on the stack. Without a parse cache there are exactly N
/// + 2 per walk: the catalog, N fields and array 10 once.
#[test]
fn self_referencing_kids_array_is_walked_once() {
    const N: u32 = 100_000;
    let limits = Limits {
        entries: 200_000,
        cache_items: 0,
        ..Limits::default()
    };
    let mut bodies = vec![(10, format!("[{}]", refs(11..11 + N)))];
    bodies.extend((11..11 + N).map(|number| (number, "<< /Kids 10 0 R >>".to_string())));
    let (signed, walk, parses, elapsed) = walk(file("11 0 R", &bodies), &limits);
    eprintln!(
        "10⁵ fields per array of 10: {elapsed:?}, parses {parses}, onto the stack {}, peak {} ({} B)",
        walk.pushed,
        walk.peak,
        walk.peak * size_of::<super::Item>()
    );
    assert_eq!(signed, Ok(false));
    assert_eq!(parses, N as usize + 2);
    assert_eq!(walk.pushed, 1 + N as usize);
    assert!(walk.peak <= N as usize, "{walk:?}");
}

/// The second line of defence: m fields, each with a direct `/Kids` with references to all m — each
/// field is read once, but puts m items (m² per walk). Beyond `Limits::items` — 'limit', not a
/// quadratic walk.
#[test]
fn walk_beyond_items_is_a_limit() {
    const M: u32 = 200;
    let limits = Limits {
        items: 10_000,
        ..Limits::default()
    };
    let kids = format!("<< /Kids [{}] >>", refs(10..10 + M));
    let bodies: Vec<(u32, String)> = (10..10 + M).map(|number| (number, kids.clone())).collect();
    let (signed, walk, _, _) = walk(file("10 0 R", &bodies), &limits);
    let text = signed.unwrap_err();
    assert!(text.starts_with("limit"), "{text}");
    assert!(
        walk.pushed > limits.items && walk.peak <= limits.items,
        "{walk:?}"
    );
}

/// Certifying permissions of a file whose signature 21 has the `/Reference` `items`.
fn certified(items: &str, bodies: &[(u32, String)]) -> (Result<Option<i64>, String>, usize) {
    let mut all = vec![
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /Perms << /DocMDP 21 0 R >> >>".into(),
        ),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
        ),
        (21, format!("<< /Type /Sig /Reference [{items}] >>")),
    ];
    all.extend(bodies.iter().cloned());
    let doc = crate::steps::open(&all);
    let src = Source::of(&doc);
    let (p, _, copied) = of(|| docmdp(src, &perms(src)?.expect("/Perms")));
    (p, copied)
}

/// A reference dictionary of 10,000 keys, of the transform `method`.
fn long_reference(method: &str) -> String {
    let keys: String = (0..10_000).map(|key| format!("/K{key} 0 ")).collect();
    format!("<< /TransformMethod /{method} {keys} >>")
}

/// A thousand references to one reference dictionary, one of them through another object: it is
/// judged once, and nothing of it is copied.
#[test]
fn a_shared_reference_dictionary_is_judged_once() {
    let items = format!("{}31 0 R", "30 0 R ".repeat(999));
    let bodies = [(30, long_reference("FieldMDP")), (31, "30 0 R".into())];
    let (p, copied) = certified(&items, &bodies);
    eprintln!("T5: copied {copied}");
    assert_eq!(p, Ok(Some(2)));
    assert!(copied <= 30_000, "{copied}");
}

/// What stands behind repeated dictionaries is still read: the certifying one, and a wrong item.
#[test]
fn the_search_goes_on_past_a_repeated_dictionary() {
    let certifying = "<< /TransformMethod /DocMDP /TransformParams << /P 1 >> >>";
    let bodies = [(30, long_reference("FieldMDP")), (31, certifying.into())];
    let (p, _) = certified(&format!("{}31 0 R", "30 0 R ".repeat(20)), &bodies);
    assert_eq!(p, Ok(Some(1)));
    let (p, _) = certified("30 0 R 30 0 R 7", &bodies);
    let text = "DocMDP signature /Reference item is not a dictionary";
    assert_eq!(p, Err(text.into()));
}

/// Objects by their numbers.
type Bodies = Vec<(u32, String)>;

/// Field trees whose objects lead to the same few others: every object is read once as a field,
/// once as a `/Kids` and once as a value, however many fields name it. Without a parse cache each
/// read is a parse, so what the cache of a large file pushes out is counted too. Each row: the
/// fields, the further objects, the reads.
#[test]
fn what_many_fields_name_is_read_once() {
    const N: u32 = 3_000;
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let n = N as usize;
    let long = format!("[{}]", "0 ".repeat(1_000));
    let fields = refs(1_000..1_000 + N);
    let each = |body: &dyn Fn(u32) -> String| -> Vec<(u32, String)> {
        (1_000..1_000 + N).map(|at| (at, body(at))).collect()
    };
    let with = |first: &[(u32, String)], rest: Vec<(u32, String)>| -> Vec<(u32, String)> {
        first.iter().cloned().chain(rest).collect()
    };
    let two = [(10, long.clone()), (11, long.clone())];
    let field = |value: u32| format!("<< /FT /Sig /V {value} 0 R >>");
    // The catalog is read twice: by `Source::catalog` and nothing else of the walk.
    let shapes: [(&str, String, Bodies, usize); 7] = [
        (
            "/V of each field is one of two arrays",
            fields.clone(),
            with(&two, each(&|at| field(10 + at % 2))),
            n + 3,
        ),
        (
            "/FT of each field is one of two arrays",
            fields.clone(),
            with(
                &two,
                each(&|at| format!("<< /FT {} 0 R /V 1 >>", 10 + at % 2)),
            ),
            n + 3,
        ),
        (
            "direct fields, /V one of two arrays",
            (0..N)
                .map(|at| format!("{} ", field(10 + at % 2)))
                .collect(),
            two.to_vec(),
            3,
        ),
        (
            "each field is a reference to one of two dictionaries",
            fields.clone(),
            with(
                &two.clone()
                    .map(|(at, array)| (at, format!("<< /Junk {array} >>"))),
                each(&|at| format!("{} 0 R", 10 + at % 2)),
            ),
            n + 3,
        ),
        (
            "/Kids of each field is a reference to one of two arrays",
            (1_000..1_000 + N)
                .map(|at| format!("<< /Kids {at} 0 R >> "))
                .collect(),
            with(
                &two.clone()
                    .map(|(at, _)| (at, format!("[{}]", "null ".repeat(1_000)))),
                each(&|at| format!("{} 0 R", 10 + at % 2)),
            ),
            n + 3,
        ),
        (
            "wide /Kids of one field",
            "12 0 R".into(),
            with(
                &[
                    (12, String::from("<< /Kids 13 0 R >>")),
                    (13, format!("[{fields}]")),
                ],
                each(&|_| "<< /T (a) >>".into()),
            ),
            n + 3,
        ),
        (
            "shared kids of every field",
            fields.clone(),
            with(
                &[(12, format!("[{}]", refs(1_000..1_100)))],
                each(&|_| "<< /Kids 12 0 R >>".into()),
            ),
            n + 2,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, fields, bodies, reads) in shapes {
        let (signed, walk, parses, _) = walk(file(&fields, &bodies), &limits);
        eprintln!("{name}: reads {parses}, onto the stack {}", walk.pushed);
        assert_eq!(signed, Ok(false), "{name}");
        if parses > reads {
            wrong.push((name, parses, reads));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}
