//! The taken resource names: the union of the names of the resources and of the content of the
//! pages and the names that the reachable streams take from the page. The same cases with an
//! overlay (`place`) are in the product, `pdfe-overlay/tests/names.rs`.
//!
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, form, open, run, stream};
use ifpdf_content::edit::{plan_pages, taken_names};
use ifpdf_model::{Category, ErrorKind, Name};

/// A document: the catalog 1, the node 2, the pages 3 and 4 with the content 5 and 6; `objects` are
/// the rest.
fn two_pages(first: (&str, &[u8]), second: (&str, &[u8]), objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    all.insert(
        2,
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] >>".to_vec(),
    );
    for (number, contents, (extra, content)) in [(3, 5, first), (4, 6, second)] {
        all.insert(
            number,
            format!("<< /Type /Page /Parent 2 0 R /Contents {contents} 0 R {extra} >>")
                .into_bytes(),
        );
        all.insert(contents, stream(b"", content));
    }
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    build(&all, b"")
}

fn set(list: &[(Category, &str)]) -> BTreeSet<(Category, Name)> {
    list.iter()
        .map(|(category, name)| (*category, Name::new(name.as_bytes())))
        .collect()
}

fn taken(bytes: &[u8], pages: &[usize]) -> BTreeSet<(Category, Name)> {
    taken_names(&open(bytes), pages).unwrap()
}

const FONT: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";

#[test]
fn union_of_resources_content_and_borrowed() {
    let bytes = two_pages(
        (
            "/Resources << /Font << /F1 10 0 R >> >>",
            b"BT /F9 12 Tf ET",
        ),
        ("/Resources << /XObject << /X1 20 0 R >> >>", b"/X1 Do"),
        &[
            (10, FONT.to_vec()),
            (11, FONT.to_vec()),
            (
                20,
                form(
                    b"BT /F1 10 Tf /F2 8 Tf ET",
                    Some(b"<< /Font << /F2 11 0 R >> >>"),
                    b"",
                ),
            ),
        ],
    );
    // Page 1: the resource F1 and the name without a resource F9.
    assert_eq!(
        taken(&bytes, &[1]),
        set(&[(Category::Font, "F1"), (Category::Font, "F9")])
    );
    // Page 2: the resource X1 and F1, which is not in the resources of the form; F2 is the form's
    // own.
    assert_eq!(
        taken(&bytes, &[2]),
        set(&[(Category::XObject, "X1"), (Category::Font, "F1")])
    );
    assert_eq!(
        taken(&bytes, &[1, 2]),
        set(&[
            (Category::Font, "F1"),
            (Category::Font, "F9"),
            (Category::XObject, "X1"),
        ])
    );
    // A number out of range is a call error.
    let error = taken_names(&open(&bytes), &[3]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
}

/// A form without `/Resources` gives the page all its names; a nested one too; a name that is in
/// the resources of the form does not.
#[test]
fn forms_without_resources_borrow_from_the_page() {
    let bytes = two_pages(
        (
            "/Resources << /XObject << /X1 20 0 R /X3 22 0 R >> >>",
            b"/X1 Do /X3 Do",
        ),
        ("/Resources << >>", b""),
        &[
            (20, form(b"/GS7 gs BT /F3 1 Tf ET", None, b"")),
            (
                22,
                form(b"/X2 Do", Some(b"<< /XObject << /X2 21 0 R >> >>"), b""),
            ),
            (21, form(b"BT /F5 1 Tf ET 0 0 m /Mx sh", None, b"")),
        ],
    );
    assert_eq!(
        taken(&bytes, &[1]),
        set(&[
            (Category::XObject, "X1"),
            (Category::XObject, "X3"),
            (Category::ExtGState, "GS7"),
            (Category::Font, "F3"),
            (Category::Font, "F5"),
            (Category::Shading, "Mx"),
        ])
    );
}

/// The `/AP` of annotations (`/N` and the `/D` states), soft mask groups, patterns, Type 3 glyph
/// procedures: their names without a resource of their own are taken from the page.
#[test]
fn appearances_masks_patterns_and_type3() {
    let page = "/Annots [40 0 R] /Resources << /ExtGState << /GS1 41 0 R >> \
                /Pattern << /P1 43 0 R >> /Font << /T3 45 0 R >> >>";
    let bytes = two_pages(
        (page, b""),
        ("/Resources << >>", b""),
        &[
            (
                40,
                b"<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /FT /Btn \
                  /AP << /N 30 0 R /D << /On 31 0 R /Off 32 0 R >> >> >>"
                    .to_vec(),
            ),
            (30, form(b"BT /Fa 1 Tf ET", None, b"")),
            (31, form(b"BT /Fb 1 Tf ET", None, b"")),
            (
                32,
                form(
                    b"BT /Fc 1 Tf ET",
                    Some(b"<< /Font << /Fc 10 0 R >> >>"),
                    b"",
                ),
            ),
            (10, FONT.to_vec()),
            (41, b"<< /SMask << /S /Luminosity /G 42 0 R >> >>".to_vec()),
            (
                42,
                form(b"/Sh9 sh", None, b" /Group << /S /Transparency >>"),
            ),
            (
                43,
                stream(
                    b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
                      /BBox [0 0 10 10] /XStep 10 /YStep 10",
                    b"/GS8 gs",
                ),
            ),
            (
                45,
                b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                  /CharProcs << /a 46 0 R >> /Encoding << /Differences [97 /a] >> \
                  /FirstChar 97 /LastChar 97 /Widths [1] >>"
                    .to_vec(),
            ),
            (46, stream(b"", b"1 0 0 0 1 1 d1 /X9 Do")),
        ],
    );
    assert_eq!(
        taken(&bytes, &[1]),
        set(&[
            (Category::ExtGState, "GS1"),
            (Category::Pattern, "P1"),
            (Category::Font, "T3"),
            (Category::Font, "Fa"),
            (Category::Font, "Fb"),
            (Category::Shading, "Sh9"),
            (Category::ExtGState, "GS8"),
            (Category::XObject, "X9"),
        ])
    );
}

/// A form that calls itself and a form shared by two pages: the walk is finite, without repeats.
#[test]
fn cycles_and_shared_forms() {
    let bytes = two_pages(
        ("/Resources << /XObject << /X1 20 0 R >> >>", b"/X1 Do"),
        ("/Resources << /XObject << /X1 20 0 R >> >>", b"/X1 Do"),
        &[(
            20,
            form(
                b"/X1 Do /GS2 gs",
                Some(b"<< /XObject << /X1 20 0 R >> >>"),
                b"",
            ),
        )],
    );
    assert_eq!(
        taken(&bytes, &[1, 2]),
        set(&[(Category::XObject, "X1"), (Category::ExtGState, "GS2")])
    );
}

/// A form without `/Resources` on two pages with different `/CS0`: its inline image is read by
/// the resources of the page, and the names of each page are its own; a walk of the pages in any
/// order gives one union.
#[test]
fn form_without_resources_reads_each_page() {
    // 1 component: the data `abcdef`, then `/F7 1 Tf`; 3 components: the data `abcdef EI /F7 1 Tf`
    // (18 bytes), no name.
    let gray = "/Resources << /ColorSpace << /CS0 [/CalGray << /WhitePoint [0.9505 1 1.089] >>] >> \
                /XObject << /X1 20 0 R >> >>";
    let rgb = "/Resources << /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> \
               /XObject << /X1 20 0 R >> >>";
    let bytes = two_pages(
        (gray, b"/X1 Do"),
        (rgb, b"/X1 Do"),
        &[(
            20,
            form(
                b"BI /W 6 /H 1 /CS /CS0 /BPC 8 ID abcdef EI /F7 1 Tf EI",
                None,
                b"",
            ),
        )],
    );
    let base = [(Category::ColorSpace, "CS0"), (Category::XObject, "X1")];
    let mut first = base.to_vec();
    first.push((Category::Font, "F7"));
    assert_eq!(taken(&bytes, &[1]), set(&first));
    assert_eq!(taken(&bytes, &[2]), set(&base));
    assert_eq!(taken(&bytes, &[2, 1]), set(&first));
    assert_eq!(taken(&bytes, &[1, 2]), set(&first));
}

/// The `Do` names that the interpreter did not find on the first page, and the number of entries
/// into forms.
fn interpreter_view(bytes: &[u8]) -> (BTreeSet<Name>, usize) {
    let (outcome, sink) = run(bytes);
    let missing = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter_map(|warning| {
            let rest = warning.text.split("Do: resource /XObject /").nth(1)?;
            let name = rest.split(" not found").next()?;
            Some(Name::new(name.as_bytes()))
        })
        .collect();
    let forms = sink
        .events
        .iter()
        .filter(|event| matches!(event, common::Event::Enter("form")))
        .count();
    (missing, forms)
}

/// The `/CS0` space of an inline image in a form with its own `/Resources` that lack it is taken
/// from the callers, starting from the nearest to the page, as the interpreter does (decision
/// 2026-11-28): the data boundary of the image is the same in the scanner, the `Do` names after
/// it that the interpreter did not find are taken: also in the isolation plan.
///
#[test]
fn inline_space_from_callers() {
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    // (a) A form on the page: the page's 3 components: the data `a EI (bcd`, then `/pdfe1 Do`; a
    // search for `EI` would end the data at `a` and lose the name in the cut-off string.
    //
    let direct = two_pages(
        (
            &format!("/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /X1 20 0 R >> >>"),
            b"/X1 Do",
        ),
        ("/Resources << >>", b"0 g"),
        &[(
            20,
            form(
                b"BI /W 3 /H 1 /CS /CS0 /BPC 8 ID a EI (bcd EI /pdfe1 Do",
                Some(b"<< /ProcSet [/PDF] >>"),
                b"",
            ),
        )],
    );
    // (b) The chain page → form 20 (its own `/CS0`, 1 component) → form 21 without `/CS0`: the
    // nearest caller gives 3 bytes `EI(`, then `/N1 Do`; the page (3 components) gives 9 bytes `EI(
    // EI /N` and `1 Do`; a search for `EI` gives a cut-off string.
    let nested = two_pages(
        (
            &format!("/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /A 20 0 R >> >>"),
            b"/A Do",
        ),
        ("/Resources << >>", b"0 g"),
        &[
            (
                20,
                form(
                    b"/B Do",
                    Some(
                        format!("<< /ColorSpace << /CS0 {gray} >> /XObject << /B 21 0 R >> >>")
                            .as_bytes(),
                    ),
                    b"",
                ),
            ),
            (
                21,
                form(
                    b"BI /W 3 /H 1 /CS /CS0 /BPC 8 ID EI( EI /N1 Do",
                    Some(b"<< /ProcSet [/PDF] >>"),
                    b"",
                ),
            ),
        ],
    );
    for (bytes, name) in [(&direct, "pdfe1"), (&nested, "N1")] {
        let (missing, _) = interpreter_view(bytes);
        assert_eq!(missing, BTreeSet::from([Name::new(name.as_bytes())]));
        let taken = taken(bytes, &[1]);
        assert!(
            taken.contains(&(Category::XObject, Name::new(name.as_bytes()))),
            "{name}: {taken:?}"
        );
    }
    // The isolation plan with taken names (the product overlay takes it) does not 'repair' a
    // foreign reference: the name `pdfe1` is taken.
    let plans = plan_pages(&open(&direct), &[1], true, true).unwrap();
    assert!(
        plans[0].taken.contains(&Name::new("pdfe1")),
        "{:?}",
        plans[0].taken
    );
}

/// A form with its own `/Resources` without `/CS0` on two pages with different `/CS0`: the outcome
/// found among the callers is taken from the call cache only with the same answers: the names of
/// each page are its own, a walk in any order gives one union.
///
#[test]
fn borrowed_inline_space_follows_each_page() {
    let gray = "/Resources << /ColorSpace << /CS0 [/CalGray << /WhitePoint [0.9505 1 1.089] >>] \
                >> /XObject << /X1 20 0 R >> >>";
    let rgb = "/Resources << /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> \
               /XObject << /X1 20 0 R >> >>";
    let bytes = two_pages(
        (gray, b"/X1 Do"),
        (rgb, b"/X1 Do"),
        &[(
            20,
            form(
                b"BI /W 6 /H 1 /CS /CS0 /BPC 8 ID abcdef EI /F7 1 Tf EI",
                Some(b"<< /ProcSet [/PDF] >>"),
                b"",
            ),
        )],
    );
    let base = [(Category::ColorSpace, "CS0"), (Category::XObject, "X1")];
    let mut first = base.to_vec();
    first.push((Category::Font, "F7"));
    assert_eq!(taken(&bytes, &[1]), set(&first));
    assert_eq!(taken(&bytes, &[2]), set(&base));
    assert_eq!(taken(&bytes, &[2, 1]), set(&first));
    assert_eq!(taken(&bytes, &[1, 2]), set(&first));
}

/// A chain of nested forms deeper than the interpreter limit (`Limits::depth`, 1,024): `Limit` for
/// `taken_names` and for the isolation plan with taken names; a chain of 1,000: no refusal.
///
#[test]
fn nesting_deeper_than_the_interpreter_is_a_limit() {
    for (count, deep) in [(1_000u32, false), (1_100, true)] {
        let mut objects = Vec::new();
        for k in 0..count {
            let body = if k + 1 < count {
                form(
                    b"/N Do",
                    Some(format!("<< /XObject << /N {} 0 R >> >>", 21 + k).as_bytes()),
                    b"",
                )
            } else {
                form(b"/Deep 12 Tf", None, b"")
            };
            objects.push((20 + k, body));
        }
        let bytes = two_pages(
            ("/Resources << /XObject << /C 20 0 R >> >>", b"/C Do"),
            ("/Resources << >>", b"0 g"),
            &objects,
        );
        let doc = open(&bytes);
        let result = taken_names(&doc, &[1]).map_err(|e| e.kind);
        let planned = plan_pages(&doc, &[1], true, true);
        if deep {
            assert_eq!(result, Err(ErrorKind::Limit), "{count}");
            assert_eq!(
                planned.map(|_| ()).map_err(|e| e.kind),
                Err(ErrorKind::Limit)
            );
        } else {
            assert!(
                result
                    .unwrap()
                    .contains(&(Category::Font, Name::new("Deep")))
            );
            planned.unwrap();
        }
    }
}

/// F2 without `/Resources` in X3 with its own `/F5`, in F2 `/F5 1 Tf`: the name is taken from the
/// page, whether the page has `/F5` or not (the page is looked up first, then the callers).
///
#[test]
fn form_without_resources_names_go_to_the_page() {
    for page_font in [false, true] {
        let fonts = match page_font {
            true => "/Font << /F5 30 0 R >> ",
            false => "",
        };
        let bytes = two_pages(
            (
                &format!("/Resources << {fonts}/XObject << /X3 20 0 R >> >>"),
                b"/X3 Do",
            ),
            ("/Resources << >>", b"0 g"),
            &[
                (
                    20,
                    form(
                        b"/F2 Do",
                        Some(b"<< /Font << /F5 30 0 R >> /XObject << /F2 21 0 R >> >>"),
                        b"",
                    ),
                ),
                (21, form(b"BT /F5 1 Tf ET", None, b"")),
                (30, FONT.to_vec()),
            ],
        );
        let taken = taken(&bytes, &[1]);
        assert!(
            taken.contains(&(Category::Font, Name::new("F5"))),
            "/F5 of the page {page_font}: {taken:?}"
        );
    }
}

/// The `/CS0` space of an inline image in a form without its own `/Resources`: first the page, then
/// the callers, as the interpreter does. The page → form 20 (its own `/CS0`, 1 component) → form 21
/// without `/Resources`: the page (3 components) gives 9 bytes `EI( EI /N`, then `1 Do`: the name
/// `N1` is neither in the scanner nor in the interpreter; the nearest caller (3 bytes) would have
/// opened `/N1 Do`.
#[test]
fn inline_space_in_form_without_resources_takes_the_page() {
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    let bytes = two_pages(
        (
            &format!("/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /A 20 0 R >> >>"),
            b"/A Do",
        ),
        ("/Resources << >>", b"0 g"),
        &[
            (
                20,
                form(
                    b"/B Do",
                    Some(
                        format!("<< /ColorSpace << /CS0 {gray} >> /XObject << /B 21 0 R >> >>")
                            .as_bytes(),
                    ),
                    b"",
                ),
            ),
            (
                21,
                form(b"BI /W 3 /H 1 /CS /CS0 /BPC 8 ID EI( EI /N1 Do", None, b""),
            ),
        ],
    );
    let (missing, _) = interpreter_view(&bytes);
    assert_eq!(missing, BTreeSet::new(), "interpreter: the page first");
    let taken = taken(&bytes, &[1]);
    assert!(
        !taken.contains(&(Category::XObject, Name::new("N1"))),
        "scanner: the page first: {taken:?}"
    );
}
