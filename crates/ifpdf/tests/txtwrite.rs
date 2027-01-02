//! The `txtwrite` device: the CLI output against gs 10.08 outputs of the measurement runs, and
//! the warnings of the Unicode chain on stderr.
//!
//!
//!
//!
//! - `tu.f0.txt`: D1, the `<D83DDE00>` glyph is one `<char>` U+1F600 with the box of gs's first
//!   unit; `tu.f3.txt`: D1, `F0 9F 98 80` for gs's `ED A0 BD ED B8 80`; `tu.f4.txt`: D1, one
//!   `<char>` with `ucs="128512"` for gs's two, and the span `len` one less.
//! - `tu_r2.f0.txt`: D1 as `tu.f0.txt`; D3, the lone `<D83D>` is `&#xfffd;`; D2,
//!   `<0041004200430044>` is `A` with gs's box, then `B`, `C`, `D` of zero width at its end.
//! - `more0.f0.txt`: D3, the fallback code `<D800>` of page `tu3` is `&#xfffd;`.
//! - `names.f0.txt`: D4, the whole span, which gs drops; `sym.f0.txt`: D9, the span at y 92
//!   (Helvetica without `/Encoding`) by StandardEncoding. Their char boxes come from the advances of
//!   the substitute font program.
//!
//! `bare_cff_advances_by_widths` (U4) has no gs file: it holds the bare CFF departure of
//! `docs/guide/compatibility.md` as a relation of two outputs.
//!
//!
mod common;

use std::path::{Path, PathBuf};

use common::{bin, call, dir};
use ifpdf_model::ObjId;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/txtwrite")
}

fn expected(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).expect("fixture")
}

/// Run `txtwrite` on a fixture PDF; the output file, stdout and stderr.
fn txtwrite(case: &str, keys: &[&str], out: &str) -> (Vec<u8>, Vec<u8>, String) {
    let d = dir(&format!("txtwrite_{case}_{}", keys.join("_")));
    let input = fixtures().join(format!("{case}.pdf"));
    let mut args = vec!["-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=txtwrite"];
    args.extend_from_slice(keys);
    args.extend_from_slice(&["-o", out, input.to_str().expect("path")]);
    let o = call(&bin(), &args, &d);
    assert!(o.status.success(), "{case} {keys:?}: {o:?}");
    let file = if out == "-" {
        Vec::new()
    } else {
        std::fs::read(d.join(out)).unwrap_or_default()
    };
    (
        file,
        o.stdout,
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// Each case in the formats where its code path differs.
#[test]
fn outputs_match_gs() {
    let runs: &[(&str, &str, &[&str])] = &[
        ("lines", "f3", &["-dTextFormat=3"]),
        ("gaps", "f3", &["-dTextFormat=3"]),
        ("order", "f3", &["-dTextFormat=3"]),
        ("lines", "f1", &["-dTextFormat=1"]),
        ("gaps", "f1", &["-dTextFormat=1"]),
        ("lines", "f3.r144", &["-dTextFormat=3", "-r144"]),
        ("gaps", "f3.r144", &["-dTextFormat=3", "-r144"]),
        ("lines", "f0", &["-dTextFormat=0"]),
        ("rotated", "f0", &["-dTextFormat=0"]),
        ("rotpage", "f0", &["-dTextFormat=0"]),
        ("rotated", "f3", &["-dTextFormat=3"]),
        ("hidden", "f3", &[]),
        ("tu", "f3", &["-dTextFormat=3"]),
        ("lines", "f4", &["-dTextFormat=4"]),
        ("tu", "f4", &["-dTextFormat=4"]),
        ("multi", "f4", &["-dTextFormat=4"]),
        ("hidden", "f4", &["-dTextFormat=4"]),
        ("rotated", "f4", &["-dTextFormat=4"]),
        ("visible3", "f3", &["-dTextFormat=3"]),
        ("cjk", "f0", &["-dTextFormat=0"]),
        // U1 the Type 0 extent; U2 the program names; U3 the CID-keyed CFF width.
        ("c0n", "f3", &["-dTextFormat=3"]),
        ("nm", "f0", &["-dTextFormat=0"]),
        ("c0h", "f0", &["-dTextFormat=0"]),
        ("c0h", "f4", &["-dTextFormat=4"]),
        ("c0e", "f0", &["-dTextFormat=0"]),
        // D4 the Type 3 end and a nested show, `Tw`; D5 programs without a name.
        ("t3", "f4", &["-dTextFormat=4"]),
        ("t3", "f0", &["-dTextFormat=0"]),
        ("tw", "f4", &["-dTextFormat=4"]),
        ("noname", "f0", &["-dTextFormat=0"]),
    ];
    for (case, f, keys) in runs {
        let (got, _, _) = txtwrite(case, keys, "out.txt");
        assert!(
            got == expected(&format!("{case}.{f}.txt")),
            "{case} {f}:\n{}",
            String::from_utf8_lossy(&got)
        );
    }
}

/// Glyph space is 1/1000 of text space for a bare CFF whatever its FontMatrix (ISO 32000-2
/// §9.2.4, table 109). `cff` (FontMatrix 1/2048) and `cffm` (0.001) show the same glyphs with the
/// same `/Widths` and `Tf`, so their format 0 outputs are equal once the font names are removed;
/// gs writes the first at 1000/2048 of the size and the advances.
#[test]
fn bare_cff_advances_by_widths() {
    let unnamed = |case: &str| -> String {
        let (got, _, _) = txtwrite(case, &["-dTextFormat=0"], "out.txt");
        let text = String::from_utf8(got).expect("UTF-8");
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(" font=\"") {
            out.push_str(&rest[..at]);
            let value = &rest[at + 7..];
            rest = &value[value.find('"').expect("closing quote") + 1..];
        }
        out.push_str(rest);
        out
    };
    let (a, b) = (unnamed("cff"), unnamed("cffm"));
    assert!(a.contains("<char "), "{a}");
    assert_eq!(a, b);
}

/// Format 4 of a Type 3 font by its FontMatrix (ISO 32000-2 §9.2.4): `t3m` shows one text at one
/// place under 0.001 with the widths 610, 640, under 0.01 with 61, 64 and under [0.0006 0.0008
/// -0.0008 0.0006] with 610, 640. The first two spans are equal, `x`, `adv` and the end; gs writes
/// `adv` 0.061 in the second. In the third a glyph moves by W·0.0006, the horizontal component of
/// its width (ISO 32000-2 Table 110, `Widths`), where gs takes the length of the vector.
#[test]
fn type3_advances_by_font_matrix() {
    let (got, _, _) = txtwrite("t3m", &["-dTextFormat=4"], "out.txt");
    let text = String::from_utf8(got).expect("UTF-8");
    let spans: Vec<&str> = text.split("<span ").skip(1).collect();
    let [one, two, turned] = spans.as_slice() else {
        panic!("three spans: {text}");
    };
    assert!(one.contains("adv=\"0.610000\""), "{one}");
    assert_eq!(one, two);
    let of = |name: &str| -> Vec<f64> {
        let values = turned.split(name).skip(1);
        values
            .filter_map(|v| v.split('"').next()?.parse().ok())
            .collect()
    };
    let widths = [610.0, 640.0, 610.0, 640.0].map(|w: f64| w * 0.0006);
    let near = |a: f64, b: f64| (a - b).abs() < 2e-6;
    let (adv, x) = (of(" adv=\""), of("<char x=\""));
    assert!(turned.contains("adv=\"0.366000\""), "{turned}");
    assert_eq!((adv.len(), x.len()), (4, 4), "{turned}");
    assert!(adv.iter().zip(widths).all(|(a, w)| near(*a, w)), "{turned}");
    let steps = x.windows(2).zip(widths);
    assert!(
        steps.into_iter().all(|(x, w)| near(x[1] - x[0], 12.0 * w)),
        "{turned}"
    );
}

/// The objects named by the warning lines of `code`.
fn objects(stderr: &str, code: &str) -> Vec<ObjId> {
    stderr
        .lines()
        .filter(|l| l.starts_with(&format!("Warning: {code}: ")))
        .map(|l| {
            let at = l.find(": object ").expect("object named") + 9;
            let mut it = l[at..].split([' ', ':']);
            let num = it.next().and_then(|n| n.parse().ok()).expect("number");
            let r#gen = it.next().and_then(|n| n.parse().ok()).expect("generation");
            ObjId { num, r#gen }
        })
        .collect()
}

/// The Unicode chain in format 0 (U1–U4, D1–D3, pieces of `TJ` elements, Type 3 strings and the
/// late stroke, the WMode 1 start) and its warnings: once per kind and ToUnicode map, once per
/// font and page, each naming the ToUnicode stream or the font dictionary.
#[test]
fn unicode_chain_and_warnings() {
    let kinds = |case: &str, ids: &[ObjId]| -> Vec<bool> {
        let doc = common::open(&std::fs::read(fixtures().join(format!("{case}.pdf"))).unwrap());
        ids.iter()
            .map(|id| {
                let v = doc.value(*id).expect("read").expect("object");
                v.stream().is_some()
            })
            .collect()
    };
    let mut seen = Vec::new();
    for case in ["tu", "tu_r2", "more0", "names", "sym"] {
        let (got, _, stderr) = txtwrite(case, &["-dTextFormat=0"], "out.txt");
        assert!(
            got == expected(&format!("{case}.f0.txt")),
            "{case}:\n{}",
            String::from_utf8_lossy(&got)
        );
        let reading = objects(&stderr, "pdf.gs_reading");
        let content = objects(&stderr, "pdf.content");
        // ToUnicode warnings name a stream, D3 warnings a font dictionary.
        assert!(kinds(case, &reading).iter().all(|s| *s), "{case}: {stderr}");
        assert!(
            kinds(case, &content).iter().all(|s| !*s),
            "{case}: {stderr}"
        );
        seen.push((reading, content));
    }
    assert_eq!((seen[0].0.len(), seen[0].1.len()), (1, 0), "tu");
    assert_eq!((seen[1].0.len(), seen[1].1.len()), (0, 1), "tu_r2");
    for (i, case) in [(3, "names"), (4, "sym")] {
        assert_eq!((seen[i].0.len(), seen[i].1.len()), (0, 0), "{case}");
    }
    let (reading, content) = &seen[2];
    assert_eq!(content.len(), 1, "more0");
    assert_eq!(reading.len(), 3, "more0");
    assert_eq!(reading[0], reading[1], "more0: two kinds of the first map");
    assert_ne!(reading[1], reading[2], "more0: one kind of the second map");
}

/// stdout in format 2 with `-q` (as the gs runs): the data alone, the BOM on every page; `%d`:
/// one file per page.
#[test]
fn output_forms() {
    let (_, stdout, _) = txtwrite("multi", &["-q", "-dTextFormat=2"], "-");
    let want = expected("multi.f2.txt");
    assert!(
        stdout == want,
        "stdout: {}",
        String::from_utf8_lossy(&stdout)
    );
    let d = dir("txtwrite_multi_pages");
    let input = fixtures().join("multi.pdf");
    let args = [
        "-dNOPAUSE",
        "-dBATCH",
        "-sDEVICE=txtwrite",
        "-o",
        "p%d.txt",
        input.to_str().expect("path"),
    ];
    let o = call(&bin(), &args, &d);
    assert!(o.status.success(), "{o:?}");
    for n in 1..=3 {
        let got = std::fs::read(d.join(format!("p{n}.txt"))).expect("page file");
        assert!(got == expected(&format!("multi.f3.p{n}.txt")), "page {n}");
    }
}
