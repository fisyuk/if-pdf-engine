//! The event [`Sink::lookup`] is sent from every path where the interpreter looks up a name in the
//! resources, both successful and refusing (`cs`/`CS`, `scn`/`SCN`, `sh`, `Do`, `gs`, `Tf`, `BDC
//! /OC`, `BI`), and is not sent where a name is not looked up in the resources (family names, the
//! base `[/I …]` of `BI`, `BDC` without `/OC`, `DP`). In all the 'not looked up' files a resource
//! with the same name is in the resources. `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK` have their
//! own test: an event at every substitution, the dictionary frame, and at a miss.
//!
//!
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Lookup, Operator, Options, Sink};
use ifpdf_model::Category;

/// A lookup event: the category, the name, for a finding the holder of the value and the holder of
/// the resources dictionary, the number of the finding frame.
type Seen = (Category, String, Option<(u32, Option<u32>)>, usize);

#[derive(Default)]
struct Lookups {
    seen: Vec<Seen>,
    /// The events of the `/Default*` spaces.
    defaults: Vec<Seen>,
    operators: usize,
}

impl Sink for Lookups {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, _: &Operator<'_>) -> Flow {
        self.operators += 1;
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        let list = match lookup.name.starts_with(b"Default") {
            true => &mut self.defaults,
            false => &mut self.seen,
        };
        list.push((
            lookup.category,
            String::from_utf8_lossy(lookup.name).into_owned(),
            lookup.found.map(|(value, resources)| {
                (value.holder().num, resources.holder().map(|id| id.num))
            }),
            lookup.frame,
        ));
    }
}

fn lookups(bytes: &[u8]) -> Lookups {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Lookups::default();
    interpreter
        .run(&page, &mut sink)
        .expect("a run without a refusal");
    assert!(sink.operators > 0, "the operators are executed");
    sink
}

const SHADING: &str = "<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 10 0] \
                       /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";

/// The page resources with all the test names: `/CX` (object 20), `/P0` (21), `/S0` (22), `/Im`
/// (23), `/F1` (24), `/G0` (a direct dictionary at the page), `/oc` (25). At the end of the content
/// `0 g`: the run reached the end of the stream.
fn page(content: &str) -> Vec<u8> {
    Page::new(
        format!("{content}\n0 g").as_bytes(),
        b"<</ColorSpace <</CX 20 0 R /DeviceCMYK 20 0 R /DeviceGray 20 0 R /DeviceRGB 20 0 R \
          /Pattern 20 0 R /G 20 0 R /RGB 20 0 R /CMYK 20 0 R /I 20 0 R /Indexed 20 0 R>> \
          /Pattern <</P0 21 0 R>> /Shading <</S0 22 0 R>> /XObject <</Im 23 0 R /E 26 0 R>> \
          /Font <</F1 24 0 R>> /ExtGState <</G0 <</OP true>>>> /Properties <</oc 25 0 R>>>>",
    )
    .obj(20, &sep("X", "0 0 0 1"))
    .obj(
        21,
        format!("<</PatternType 2 /Shading {SHADING}>>").as_bytes(),
    )
    .obj(22, SHADING.as_bytes())
    .obj(
        23,
        &stream(
            b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
              /BitsPerComponent 8",
            b"\x00",
        ),
    )
    .obj(24, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .obj(25, b"<</Type /OCG /Name (L)>>")
    .obj(
        26,
        &form(
            b"/CX cs 1 sc /CY cs 0 0 1 1 re f",
            Some(b"<</ColorSpace <</CY 20 0 R>>>>"),
            b"",
        ),
    )
    .bytes()
}

fn found(category: Category, name: &str, holder: u32) -> Seen {
    (category, name.into(), Some((holder, Some(3))), 0)
}

fn missing(category: Category, name: &str) -> Seen {
    (category, name.into(), None, 0)
}

/// The event is there: for every lookup operator one event with a finding (the holder of the value
/// and of the page resources dictionary, frame 0), and for a name that exists nowhere one event
/// 'not found' (the refusing path of the operator). For a form with its own resources: its own name
/// is frame 1, the page name is frame 0.
#[test]
fn lookup_event_on_every_search_and_miss() {
    use Category::*;
    let cases: [(&str, &str, Category, &str, u32); 10] = [
        ("/CX cs", "/NO cs", ColorSpace, "CX", 20),
        ("/CX CS", "/NO CS", ColorSpace, "CX", 20),
        (
            "/Pattern cs /P0 scn",
            "/Pattern cs /NO scn",
            Pattern,
            "P0",
            21,
        ),
        (
            "/Pattern CS /P0 SCN",
            "/Pattern CS /NO SCN",
            Pattern,
            "P0",
            21,
        ),
        ("/S0 sh", "/NO sh", Shading, "S0", 22),
        ("/Im Do", "/NO Do", XObject, "Im", 23),
        ("/G0 gs", "/NO gs", ExtGState, "G0", 3),
        ("BT /F1 12 Tf ET", "BT /NO 12 Tf ET", Font, "F1", 24),
        ("/OC /oc BDC EMC", "/OC /NO BDC EMC", Properties, "oc", 25),
        (
            "BI /CS /CX /W 1 /H 1 /BPC 8 ID \x00 EI",
            "BI /CS /NO /W 1 /H 1 /BPC 8 ID \x00 EI",
            ColorSpace,
            "CX",
            20,
        ),
    ];
    for (hit, miss, category, name, holder) in cases {
        assert_eq!(
            lookups(&page(hit)).seen,
            vec![found(category, name, holder)],
            "{hit}"
        );
        assert_eq!(
            lookups(&page(miss)).seen,
            vec![missing(category, "NO")],
            "{miss}"
        );
    }
    assert_eq!(
        lookups(&page("/E Do")).seen,
        vec![
            found(XObject, "E", 26),
            (ColorSpace, "CX".into(), Some((20, Some(3))), 0),
            (ColorSpace, "CY".into(), Some((20, Some(26))), 1),
        ],
        "form: the page name and its own"
    );
}

/// No event: the family names at `cs`/`CS` and at `BI` (Table 93), with `/ColorSpace` resources of
/// the same names.
#[test]
fn no_lookup_event_for_family_names() {
    for content in [
        "/DeviceGray cs",
        "/DeviceRGB CS",
        "/DeviceCMYK cs",
        "/Pattern cs",
        "/Pattern CS",
        "BI /CS /G /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS /RGB /W 1 /H 1 /BPC 8 ID \x00\x00\x00 EI",
        "BI /CS /CMYK /W 1 /H 1 /BPC 8 ID \x00\x00\x00\x00 EI",
        "BI /CS /DeviceGray /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS /I /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS /Indexed /W 1 /H 1 /BPC 8 ID \x00 EI",
    ] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// No event: the base of the array `[/I base …]` at `BI` is not looked up in the resources.
#[test]
fn no_lookup_event_for_inline_indexed_base() {
    for content in [
        "BI /CS [/I /CX 0 <00>] /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS [/Indexed /CX 0 <00>] /W 1 /H 1 /BPC 8 ID \x00 EI",
    ] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// No event: a `BDC` with a tag other than `/OC`: the properties name is not looked up in the
/// resources.
#[test]
fn no_lookup_event_for_bdc_without_oc() {
    for content in ["/Span /oc BDC EMC", "/Artifact /oc BDC EMC"] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// No event: `DP`, with no tag, `/OC` too.
#[test]
fn no_lookup_event_for_dp() {
    for content in ["/Span /oc DP", "/OC /oc DP"] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// `/DefaultRGB` (object 27 at the page and at the form 28), `/DefaultGray` is nowhere: an event at
/// every substitution, and from the parse cache: one more `rg` is one more `/DefaultRGB` event with
/// a finding; the frame is the dictionary frame: for the form 1, and at a miss `/DefaultGray` at a
/// gray fill (the outcome does not depend on the callers).
///
#[test]
fn lookup_event_on_every_default_space_use() {
    let file = |content: &str| {
        Page::new(
            format!("{content}\n0 g 0 0 1 1 re f").as_bytes(),
            b"<</ColorSpace <</DefaultRGB 27 0 R>> /XObject <</E 28 0 R>>>>",
        )
        .obj(27, b"[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]")
        .obj(
            28,
            &form(
                b"1 0 0 rg 0 0 1 1 re f 0 g 0 0 1 1 re f",
                Some(b"<</ColorSpace <</DefaultRGB 27 0 R>>>>"),
                b"",
            ),
        )
        .bytes()
    };
    let rgb = |seen: &[Seen], frame: usize, holder: u32| {
        seen.iter()
            .filter(|(category, name, found, at)| {
                *category == Category::ColorSpace
                    && name == "DefaultRGB"
                    && *found == Some((27, Some(holder)))
                    && *at == frame
            })
            .count()
    };
    let mut before = None;
    for n in 1..=4 {
        let seen = lookups(&file(&"1 0 0 rg ".repeat(n))).defaults;
        assert!(
            seen.iter().all(|(_, name, found, at)| *at == 0
                && (name != "DefaultRGB" || *found == Some((27, Some(3))))),
            "{seen:?}"
        );
        let count = rgb(&seen, 0, 3);
        if let Some(before) = before {
            assert_eq!(count, before + 1, "{n} rg: {seen:?}");
        }
        before = Some(count);
    }
    let seen = lookups(&file("/E Do")).defaults;
    assert!(rgb(&seen, 1, 28) >= 2, "entering the form and rg: {seen:?}");
    let gray = |frame: usize| {
        seen.iter()
            .any(|seen| *seen == (Category::ColorSpace, "DefaultGray".into(), None, frame))
    };
    assert!(
        gray(1) && gray(0),
        "a /DefaultGray miss — the dictionary frame: {seen:?}"
    );
}

/// The events of the run of page 1 of the file `bytes`; `gs` is the gs mode.
fn lookups_mode(bytes: &[u8], gs: bool) -> Lookups {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_mode(gs);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Lookups::default();
    interpreter
        .run(&page, &mut sink)
        .expect("a run without a refusal");
    sink
}

/// `/DefaultGray` and `/DefaultCMYK`: by the same path as `/DefaultRGB`: an event at entry into a
/// stream for all three keys, and at a miss, the dictionary frame; at every substitution, from the
/// parse cache too (one more `g` or `k` is one more event with a finding). The gs chain takes the
/// parsed value from the cache without an event: for a form with its own `/Resources` without
/// `/Default*` outside gs mode the page value is reported only at entry into the page; in gs mode a
/// substitution with the page value sends an event by its dictionary.
///
///
///
#[test]
fn lookup_event_on_every_default_gray_cmyk_use() {
    let keys = ["DefaultGray", "DefaultRGB", "DefaultCMYK"];
    let cases = [
        (
            "DefaultGray",
            "[/CalGray <</WhitePoint [0.9505 1 1.089] /Gamma 2.2>>]",
            "0.5 g",
        ),
        (
            "DefaultCMYK",
            "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 29 0 R]",
            "0 0 0 1 k",
        ),
    ];
    for (key, value, op) in cases {
        let file = |content: &str, own: &str| {
            Page::new(
                format!("{content}\n0 0 1 1 re f").as_bytes(),
                format!("<</ColorSpace <</{key} 27 0 R>> /XObject <</E 28 0 R>>>>").as_bytes(),
            )
            .obj(27, value.as_bytes())
            .obj(
                28,
                &form(
                    format!("{op} 0 0 1 1 re f").as_bytes(),
                    Some(own.as_bytes()),
                    b"",
                ),
            )
            .obj(
                29,
                &stream(
                    b"/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{}",
                ),
            )
            .bytes()
        };
        // The events of the key `name` in the frame `frame`: with a finding at the holder `holder`
        // or a miss.
        let count = |seen: &[Seen], name: &str, frame: usize, holder: Option<u32>| {
            seen.iter()
                .filter(|(category, n, found, at)| {
                    *category == Category::ColorSpace
                        && n == name
                        && *found == holder.map(|holder| (27, Some(holder)))
                        && *at == frame
                })
                .count()
        };
        for n in 0..=3 {
            let seen = lookups_mode(&file(&format!("{op} ").repeat(n), "<<>>"), false).defaults;
            assert!(seen.iter().all(|(.., at)| *at == 0), "{key} {n}: {seen:?}");
            assert_eq!(
                count(&seen, key, 0, Some(3)),
                n + 1,
                "{key}: entry and {n} substitutions: {seen:?}"
            );
            for other in keys.iter().filter(|&&other| other != key) {
                assert_eq!(count(&seen, other, 0, None), 1, "{key}: entry, {other}");
            }
        }
        let own = format!("<</ColorSpace <</{key} 27 0 R>>>>");
        let seen = lookups_mode(&file("/E Do", &own), false).defaults;
        assert_eq!(
            count(&seen, key, 1, Some(28)),
            2,
            "{key}: entering the form and a substitution: {seen:?}"
        );
        for other in keys.iter().filter(|&&other| other != key) {
            assert_eq!(
                count(&seen, other, 1, None),
                1,
                "{key}: entering the form, a miss {other}: {seen:?}"
            );
        }
        for (gs, page) in [(false, 1), (true, 2)] {
            let seen = lookups_mode(&file("/E Do", "<<>>"), gs).defaults;
            assert_eq!(
                count(&seen, key, 1, None),
                2,
                "{key}, gs {gs}: entering the form and the choice — a miss in its dictionary: {seen:?}"
            );
            assert_eq!(
                count(&seen, key, 0, Some(3)),
                page,
                "{key}, gs {gs}: the value of the page: {seen:?}"
            );
        }
    }
}
