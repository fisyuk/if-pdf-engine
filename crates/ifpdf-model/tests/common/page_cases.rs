//
use ifpdf_model::{BoxKind, Category, Corners, Document, Object, Page, Rect, Resources};

use super::Step as S;
use super::cases::{CLEAN, Case, NONE, UNMEASURED, same};
use super::{Expect, MARK, build, objects, page, single, stream};

/// The first page or the error text.
pub fn first(doc: &Document) -> Result<Page<'_>, String> {
    nth(doc, 1)
}

pub fn nth(doc: &Document, n: usize) -> Result<Page<'_>, String> {
    match doc.page(n) {
        Some(Ok(page)) => Ok(page),
        Some(Err(error)) => Err(error.to_string()),
        None => Err(format!("нет страницы {n}")),
    }
}

pub fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
    Rect {
        left,
        bottom,
        right,
        top,
    }
}

fn effective(page: &Page<'_>, kind: BoxKind) -> Result<Rect, String> {
    page.effective(kind)
        .map(|read| read.value)
        .map_err(|error| error.to_string())
}

fn declared(page: &Page<'_>, kind: BoxKind) -> Result<Option<Corners>, String> {
    page.declared(kind)
        .map(|read| read.value)
        .map_err(|error| error.to_string())
}

/// A page without a MediaBox by default: root `root`, page `page`.
fn bare(root: &str, page: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    single("", root, page, extra)
}

fn rotation(
    name: &'static str,
    value: &str,
    want: u16,
    codes: &'static [(super::Step, &'static str)],
) -> Case {
    //
    let overflow = [
        "rot_4294967386",
        "rot_i64_max",
        "rot_neg3000000000_0",
        "rot_1e20",
    ];
    let gs = if overflow.contains(&name) {
        "integer overflowed"
    } else {
        CLEAN
    };
    Case::new(
        name,
        "Атрибуты",
        page(&format!("/Rotate {value}"), &[]),
        Expect::Accept(codes),
        gs,
    )
    .check(move |doc| same("поворот", first(doc)?.rotate(), want))
}

const ROTATE: &[(super::Step, &str)] = &[(S::Page, "pdf.rotate")];
const ROTATE_LIMIT: &[(super::Step, &str)] = &[(S::Page, "pdf.rotate"), (S::Page, "pdf.gs_limit")];
const LIMIT: &[(super::Step, &str)] = &[(S::Page, "pdf.gs_limit")];

pub fn attributes() -> Vec<Case> {
    const T: &str = "Атрибуты";
    let mut cases = vec![
        Case::new(
            "media_missing",
            T,
            bare("", "/Resources << >>", &[]),
            Expect::Refuse(
                S::Page,
                "the page and its ancestors have no /MediaBox",
                Some(3),
            ),
            "Page has no /MediaBox attribute",
        ),
        Case::new(
            "media_not_array",
            T,
            bare("", "/MediaBox 5 /Resources << >>", &[]),
            Expect::Refuse(S::Page, "/MediaBox is not an array: integer", Some(3)),
            "Page has no /MediaBox attribute",
        ),
        Case::new(
            "media_3",
            T,
            bare("", "/MediaBox [0 0 200] /Resources << >>", &[]),
            Expect::Refuse(
                S::Page,
                "/MediaBox is an array of 3 items, not of 4",
                Some(3),
            ),
            "Page has an invalid /MediaBox attribute",
        ),
        Case::new(
            "media_5",
            T,
            bare("", "/MediaBox [0 0 200 100 5] /Resources << >>", &[]),
            Expect::Refuse(
                S::Page,
                "/MediaBox is an array of 5 items, not of 4",
                Some(3),
            ),
            "Page has an invalid /MediaBox attribute",
        ),
        Case::new(
            "media_name",
            T,
            bare("", "/MediaBox [0 0 200 /A] /Resources << >>", &[]),
            Expect::Refuse(S::Page, "/MediaBox item is not a number", Some(3)),
            "Couldn't get page info",
        ),
        Case::new(
            "media_zero_w",
            T,
            bare("", "/MediaBox [0 0 0 100] /Resources << >>", &[]),
            Expect::Refuse(S::Page, "/MediaBox has zero width or height", Some(3)),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "media_inverted",
            T,
            bare("", "/MediaBox [200 100 0 0] /Resources << >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            let page = first(doc)?;
            same("MediaBox", page.media_box(), rect(0.0, 0.0, 200.0, 100.0))?;
            same(
                "заданный",
                declared(&page, BoxKind::Media)?,
                Some(Corners([200.0, 100.0, 0.0, 0.0])),
            )
        }),
        Case::new(
            "media_ref",
            T,
            bare(
                "",
                "/MediaBox 5 0 R /Resources << >>",
                &[(5, "[0 0 200 100]")],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            same(
                "MediaBox",
                first(doc)?.media_box(),
                rect(0.0, 0.0, 200.0, 100.0),
            )
        }),
        Case::new(
            "media_elem_ref",
            T,
            bare(
                "",
                "/MediaBox [0 0 5 0 R 100] /Resources << >>",
                &[(5, "200")],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            same(
                "MediaBox",
                first(doc)?.media_box(),
                rect(0.0, 0.0, 200.0, 100.0),
            )
        }),
        Case::new(
            "media_huge",
            T,
            bare("", "/MediaBox [0 0 20000 20000] /Resources << >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "w524292",
            T,
            bare("", "/MediaBox [0 0 524292 100] /Resources << >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        // In a `float` 524,292.01 and 524,292.03 are 524,292, gs is clean: the model compares the
        // threshold in a `float`, as gs does (item 5 of the contract).
        Case::new(
            "w524292_01",
            T,
            bare("", "/MediaBox [0 0 524292.01 100] /Resources << >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "w524292_03",
            T,
            bare("", "/MediaBox [0 0 524292.03 100] /Resources << >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "w600000_shifted",
            T,
            bare("", "/MediaBox [600000 0 601000 100] /Resources << >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "w524293",
            T,
            bare("", "/MediaBox [0 0 524293 100] /Resources << >>", &[]),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        )
        .check(|doc| {
            let media = first(doc)?.media_box();
            same("ширина", media.right - media.left, 524_293.0)
        }),
        Case::new(
            "w524292_1",
            T,
            bare("", "/MediaBox [0 0 524292.1 100] /Resources << >>", &[]),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "w524292_05",
            T,
            bare("", "/MediaBox [0 0 524292.05 100] /Resources << >>", &[]),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        // Ghostscript subtracts the corners in a `float`: 524,292.03 in `f64`, but 524,292.0625 in
        // a `float`.
        Case::new(
            "sub_003_06",
            T,
            bare("", "/MediaBox [0.03 0 524292.06 100] /Resources << >>", &[]),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "sub_1e5",
            T,
            bare(
                "",
                "/MediaBox [100000.01 0 624292.04 100] /Resources << >>",
                &[],
            ),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "h600000",
            T,
            bare("", "/MediaBox [0 0 100 600000] /Resources << >>", &[]),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "w600000_centered",
            T,
            bare("", "/MediaBox [-300000 0 300000 100] /Resources << >>", &[]),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "userunit2_w262147",
            T,
            bare(
                "",
                "/MediaBox [0 0 262147 100] /UserUnit 2 /Resources << >>",
                &[],
            ),
            Expect::Accept(LIMIT),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "userunit2_w262146",
            T,
            bare(
                "",
                "/MediaBox [0 0 262146 100] /UserUnit 2 /Resources << >>",
                &[],
            ),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "media_null",
            T,
            bare(
                "/MediaBox [0 0 200 100]",
                "/MediaBox null /Resources << >>",
                &[],
            ),
            Expect::Accept(&[(S::Page, "pdf.by_standard")]),
            "Page has no /MediaBox attribute",
        )
        .check(|doc| {
            same(
                "MediaBox",
                first(doc)?.media_box(),
                rect(0.0, 0.0, 200.0, 100.0),
            )
        }),
        Case::new(
            "media_null_inner",
            T,
            build(
                "1.7",
                &objects(&[
                    (1, "<< /Type /Catalog /Pages 2 0 R >>"),
                    (
                        2,
                        "<< /Type /Pages /Count 1 /Kids [5 0 R] /MediaBox [0 0 200 100] >>",
                    ),
                    (
                        5,
                        "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] /MediaBox null >>",
                    ),
                    (
                        3,
                        "<< /Type /Page /Parent 5 0 R /Resources << >> /Contents 4 0 R >>",
                    ),
                    (4, &stream("", MARK)),
                ]),
                "",
                &[],
            ),
            Expect::Accept(&[(S::Page, "pdf.by_standard")]),
            "Page has no /MediaBox attribute",
        )
        .check(|doc| {
            same(
                "MediaBox",
                first(doc)?.media_box(),
                rect(0.0, 0.0, 200.0, 100.0),
            )
        }),
        Case::new(
            "media_missing_ref",
            T,
            bare("", "/MediaBox 500 0 R /Resources << >>", &[]),
            Expect::Refuse(
                S::Page,
                "the page and its ancestors have no /MediaBox but null or a missing object",
                Some(3),
            ),
            "invalid object number",
        ),
        Case::new(
            "media_dup",
            T,
            bare(
                "",
                "/MediaBox [0 0 200 100] /MediaBox [0 0 300 300] /Resources << >>",
                &[],
            ),
            Expect::Accept(&[(S::Open, "pdf.duplicate_key")]),
            CLEAN,
        )
        .check(|doc| {
            same(
                "MediaBox",
                first(doc)?.media_box(),
                rect(0.0, 0.0, 200.0, 100.0),
            )
        }),
        Case::new(
            "crop_bad",
            T,
            page("/CropBox [0 0 100]", &[]),
            Expect::Refuse(
                S::Page,
                "/CropBox is an array of 3 items, not of 4",
                Some(3),
            ),
            "/undefined in --runpdf--",
        ),
    ];
    for (name, crop, want) in [
        (
            "crop_inside",
            "[10 10 190 90]",
            rect(10.0, 10.0, 190.0, 90.0),
        ),
        (
            "crop_outside",
            "[-10 -10 210 110]",
            rect(0.0, 0.0, 200.0, 100.0),
        ),
        (
            "crop_partial",
            "[100 50 300 200]",
            rect(100.0, 50.0, 200.0, 100.0),
        ),
        (
            "crop_disjoint",
            "[300 300 400 400]",
            rect(200.0, 100.0, 200.0, 100.0),
        ),
        ("crop_zero", "[10 10 10 90]", rect(10.0, 10.0, 10.0, 90.0)),
    ] {
        cases.push(
            Case::new(
                name,
                T,
                page(&format!("/CropBox {crop}"), &[]),
                Expect::Accept(NONE),
                CLEAN,
            )
            .check(move |doc| same("CropBox", first(doc)?.crop_box(), want)),
        );
    }
    cases.extend([
        Case::new(
            "crop_missing_ref",
            T,
            page("/CropBox 500 0 R", &[]),
            Expect::Accept(&[(S::Page, "pdf.missing_object")]),
            "invalid object number",
        ),
        Case::new(
            "crop_free_ref",
            T,
            {
                let mut list = objects(&[
                    (1, "<< /Type /Catalog /Pages 2 0 R >>"),
                    (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
                    (
                        3,
                        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /CropBox 9 1 R /Resources << >> /Contents 4 0 R >>",
                    ),
                ]);
                list.push((4, stream("", MARK)));
                build("1.7", &list, "", &[9])
            },
            Expect::Accept(&[(S::Page, "pdf.missing_object")]),
            "free object",
        ),
        Case::new(
            "crop_null",
            T,
            single(
                "",
                "/CropBox [10 10 190 90]",
                "/MediaBox [0 0 200 100] /CropBox null /Resources << >>",
                &[],
            ),
            Expect::Accept(&[(S::Page, "pdf.by_standard")]),
            CLEAN,
        )
        .check(|doc| {
            let page = first(doc)?;
            same("CropBox", page.crop_box(), rect(10.0, 10.0, 190.0, 90.0))?;
            same(
                "заданный",
                declared(&page, BoxKind::Crop)?,
                Some(Corners([10.0, 10.0, 190.0, 90.0])),
            )
        }),
        Case::new(
            "crop_null_alone",
            T,
            page("/CropBox null", &[]),
            Expect::Accept(NONE),
            CLEAN,
        ),
    ]);
    for (name, value, want) in [
        ("rotate_90", "90", 90),
        ("rotate_270", "270", 270),
        ("rotate_neg90", "-90", 270),
        ("rotate_450", "450", 90),
    ] {
        cases.push(rotation(name, value, want, NONE));
    }
    cases.push(
        Case::new(
            "rotate_inherited",
            T,
            single(
                "",
                "/Rotate 90",
                "/MediaBox [0 0 200 100] /Resources << >>",
                &[],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("поворот", first(doc)?.rotate(), 90)),
    );
    cases.push(
        Case::new(
            "rotate_ref",
            T,
            page("/Rotate 5 0 R", &[(5, "90")]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("поворот", first(doc)?.rotate(), 90)),
    );
    for (name, value, want) in [
        ("rot_45", "45", 0),
        ("rot_46", "46", 0),
        ("rot_89", "89", 0),
        ("rot_89_5", "89.5", 0),
        ("rot_91", "91", 90),
        ("rot_134", "134", 90),
        ("rot_135_0", "135.0", 90),
        ("rot_136", "136", 90),
        ("rot_225", "225", 180),
        ("rot_315", "315", 270),
        ("rot_neg45", "-45", 0),
        ("rot_neg0_5", "-0.5", 0),
        ("rot_90_4", "90.4", 90),
        ("rot_90_5", "90.5", 90),
        ("rot_90_6", "90.6", 90),
        ("rotate_real90", "90.0", 90),
        ("rot_neg135", "-135", 270),
        ("rot_neg91", "-91", 270),
        ("rot_neg180_5", "-180.5", 180),
        ("rot_neg269", "-269", 180),
        ("rot_359", "359", 270),
        ("rot_360_5", "360.5", 0),
        ("rot_neg90_5", "-90.5", 270),
        ("rot_99999_0", "99999.0", 270),
        ("rot_1000000_0", "1000000.0", 270),
        ("rot_16777215", "16777215", 90),
        ("rot_16777216", "16777216", 90),
        ("rot_16777217", "16777217", 90),
        ("rot_1000000000", "1000000000", 270),
        ("rot_2000000000", "2000000000", 180),
    ] {
        cases.push(rotation(name, value, want, ROTATE));
    }
    cases.push(rotation("rot_16777217_0", "16777217.0", 90, ROTATE_LIMIT));
    for (name, value, want) in [
        ("rot_2100000000", "2100000000", 90),
        ("rot_2147483300", "2147483300", 90),
        ("rot_2147483500", "2147483500", 270),
        ("rot_2147483647", "2147483647", 90),
        ("rot_neg2147483647", "-2147483647", 270),
        ("rot_neg2147483648", "-2147483648", 270),
        ("rot_2147483648", "2147483648", 90),
        ("rot_4294967296", "4294967296", 180),
        ("rot_3000000000_0", "3000000000.0", 90),
        ("rot_4294967386", "4294967386", 270),
        ("rot_i64_max", "9223372036854775807", 0),
        ("rot_neg3000000000_0", "-3000000000.0", 270),
        ("rot_1e20", "100000000000000000000.0", 270),
    ] {
        cases.push(rotation(name, value, want, ROTATE_LIMIT));
    }
    // A multiple of 90 outside the Ghostscript working range: the standard allows it — only
    // `pdf.gs_limit`.
    cases.push(rotation("rot_2147483610", "2147483610", 90, LIMIT));
    cases.extend([
        Case::new(
            "rotate_missing_ref",
            T,
            page("/Rotate 500 0 R", &[]),
            Expect::Accept(&[(S::Page, "pdf.missing_object")]),
            "invalid object number",
        ),
        rotation("rotate_name", "/R", 0, ROTATE),
        rotation("rotate_str", "(90)", 0, ROTATE),
        rotation("rotate_bool", "true", 0, ROTATE),
        rotation("rotate_arr", "[90]", 0, ROTATE),
        rotation("rotate_dict", "<< /A 90 >>", 0, ROTATE),
        Case::new(
            "rotate_null",
            T,
            single(
                "",
                "/Rotate 90",
                "/MediaBox [0 0 200 100] /Rotate null /Resources << >>",
                &[],
            ),
            Expect::Accept(&[(S::Page, "pdf.by_standard")]),
            CLEAN,
        )
        .check(|doc| same("поворот", first(doc)?.rotate(), 90)),
        Case::new(
            "userunit_2",
            T,
            page("/UserUnit 2", &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("UserUnit", first(doc)?.user_unit(), 2.0)),
        Case::new(
            "userunit_0",
            T,
            page("/UserUnit 0", &[]),
            Expect::Refuse(
                S::Page,
                "/UserUnit is not a positive number (Table 30)",
                Some(3),
            ),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "userunit_neg",
            T,
            page("/UserUnit -1", &[]),
            Expect::Refuse(
                S::Page,
                "/UserUnit is not a positive number (Table 30)",
                Some(3),
            ),
            "/undefined in --runpdf--",
        ),
        Case::new(
            "userunit_null",
            T,
            page("/UserUnit null", &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("UserUnit", first(doc)?.user_unit(), 1.0)),
    ]);
    for (name, value) in [
        ("userunit_name", "/X"),
        ("userunit_str", "(2)"),
        ("userunit_bool", "true"),
        ("userunit_arr", "[2]"),
        ("userunit_dict", "<< /A 2 >>"),
    ] {
        cases.push(
            Case::new(
                name,
                T,
                page(&format!("/UserUnit {value}"), &[]),
                Expect::Accept(&[(S::Page, "pdf.user_unit")]),
                CLEAN,
            )
            .check(|doc| same("UserUnit", first(doc)?.user_unit(), 1.0)),
        );
    }
    cases.extend([
        Case::new(
            "resources_inherited",
            T,
            single(
                "",
                "/Resources << /ExtGState << /G0 << /ca 0.5 >> >> >>",
                "/MediaBox [0 0 200 100]",
                &[],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            let page = first(doc)?;
            same(
                "держатель",
                page.resources().holder().map(|id| id.num),
                Some(2),
            )?;
            same("ключей", page.resources().dict().len(), 1)
        }),
        Case::new(
            "resources_missing",
            T,
            bare("", "/MediaBox [0 0 200 100]", &[]),
            Expect::Accept(&[(S::Page, "pdf.resources")]),
            CLEAN,
        )
        .check(|doc| {
            let page = first(doc)?;
            same("держатель", page.resources().holder(), None)?;
            same("ключей", page.resources().dict().len(), 0)
        }),
        Case::new(
            "resources_not_dict",
            T,
            bare("", "/MediaBox [0 0 200 100] /Resources [1 2]", &[]),
            Expect::Refuse(
                S::Page,
                "page /Resources is not a dictionary: array",
                Some(3),
            ),
            "problem reading the Resources for a page",
        ),
        Case::new(
            "resources_null_inherit",
            T,
            single(
                "",
                "/Resources << >>",
                "/MediaBox [0 0 200 100] /Resources null",
                &[],
            ),
            Expect::Accept(&[(S::Page, "pdf.by_standard")]),
            "problem reading the Resources for a page",
        ),
        Case::new(
            "resources_missing_ref",
            T,
            bare("", "/MediaBox [0 0 200 100] /Resources 500 0 R", &[]),
            Expect::Accept(&[(S::Page, "pdf.missing_object"), (S::Page, "pdf.resources")]),
            "invalid object number",
        ),
        Case::new(
            "resources_ref",
            T,
            bare(
                "",
                "/MediaBox [0 0 200 100] /Resources 5 0 R",
                &[(5, "<< /ExtGState << /G0 << /ca 0.5 >> >> >>")],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            same(
                "держатель",
                first(doc)?.resources().holder().map(|id| id.num),
                Some(5),
            )
        }),
        Case::new(
            "trim_inherited",
            T,
            single(
                "",
                "/TrimBox [10 10 190 90]",
                "/MediaBox [0 0 200 100] /Resources << >>",
                &[],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            let page = first(doc)?;
            same("заданный", declared(&page, BoxKind::Trim)?, None)?;
            same(
                "TrimBox",
                effective(&page, BoxKind::Trim)?,
                rect(0.0, 0.0, 200.0, 100.0),
            )
        }),
        Case::new(
            "userunit_inherited",
            T,
            single(
                "",
                "/UserUnit 2",
                "/MediaBox [0 0 200 100] /Resources << >>",
                &[],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("UserUnit", first(doc)?.user_unit(), 1.0)),
    ]);
    cases
}

/// The five effective boxes of page 1.
fn five(doc: &Document) -> Result<[Rect; 5], String> {
    let page = first(doc)?;
    Ok([
        effective(&page, BoxKind::Media)?,
        effective(&page, BoxKind::Crop)?,
        effective(&page, BoxKind::Bleed)?,
        effective(&page, BoxKind::Trim)?,
        effective(&page, BoxKind::Art)?,
    ])
}

fn boxed(
    name: &'static str,
    keys: &str,
    want: [Rect; 5],
    declared_kind: Option<(BoxKind, Option<Corners>)>,
) -> Case {
    Case::new(name, "Боксы", page(keys, &[]), Expect::Accept(NONE), CLEAN).check(move |doc| {
        same("боксы", five(doc)?, want)?;
        if let Some((kind, corners)) = declared_kind {
            same("заданный", declared(&first(doc)?, kind)?, corners)?;
        }
        Ok(())
    })
}

pub fn boxes() -> Vec<Case> {
    let media = rect(0.0, 0.0, 200.0, 100.0);
    let r = rect;
    vec![
        boxed(
            "bleed_trim_art",
            "/CropBox [5 5 195 95] /BleedBox [10 10 190 90] /TrimBox [20 20 180 80] /ArtBox [30 30 170 70]",
            [
                media,
                r(5.0, 5.0, 195.0, 95.0),
                r(10.0, 10.0, 190.0, 90.0),
                r(20.0, 20.0, 180.0, 80.0),
                r(30.0, 30.0, 170.0, 70.0),
            ],
            None,
        ),
        boxed(
            "bleed_beyond_crop",
            "/CropBox [20 20 180 80] /BleedBox [10 10 190 90]",
            [
                media,
                r(20.0, 20.0, 180.0, 80.0),
                r(10.0, 10.0, 190.0, 90.0),
                r(20.0, 20.0, 180.0, 80.0),
                r(20.0, 20.0, 180.0, 80.0),
            ],
            None,
        ),
        boxed(
            "bleed_beyond_media",
            "/BleedBox [-10 -10 210 110]",
            [media, media, media, media, media],
            None,
        ),
        boxed(
            "trim_beyond_media_crop",
            "/CropBox [20 20 180 80] /TrimBox [-10 10 210 90]",
            [
                media,
                r(20.0, 20.0, 180.0, 80.0),
                r(20.0, 20.0, 180.0, 80.0),
                r(0.0, 10.0, 200.0, 90.0),
                r(20.0, 20.0, 180.0, 80.0),
            ],
            None,
        ),
        boxed(
            "trim_default_crop",
            "/CropBox [10 10 190 90]",
            [
                media,
                r(10.0, 10.0, 190.0, 90.0),
                r(10.0, 10.0, 190.0, 90.0),
                r(10.0, 10.0, 190.0, 90.0),
                r(10.0, 10.0, 190.0, 90.0),
            ],
            Some((BoxKind::Trim, None)),
        ),
        boxed(
            "trim_disjoint",
            "/TrimBox [300 300 400 400]",
            [media, media, media, r(200.0, 100.0, 200.0, 100.0), media],
            None,
        ),
        boxed(
            "art_inverted",
            "/ArtBox [190 90 10 10]",
            [media, media, media, media, r(10.0, 10.0, 190.0, 90.0)],
            Some((BoxKind::Art, Some(Corners([190.0, 90.0, 10.0, 10.0])))),
        ),
        boxed(
            "crop_inv_x_out",
            "/CropBox [250 10 50 90]",
            [
                media,
                r(50.0, 10.0, 200.0, 90.0),
                r(50.0, 10.0, 200.0, 90.0),
                r(50.0, 10.0, 200.0, 90.0),
                r(50.0, 10.0, 200.0, 90.0),
            ],
            Some((BoxKind::Crop, Some(Corners([250.0, 10.0, 50.0, 90.0])))),
        ),
        boxed(
            "crop_inv_partial",
            "/CropBox [250 -50 50 150]",
            [
                media,
                r(50.0, 0.0, 200.0, 100.0),
                r(50.0, 0.0, 200.0, 100.0),
                r(50.0, 0.0, 200.0, 100.0),
                r(50.0, 0.0, 200.0, 100.0),
            ],
            Some((BoxKind::Crop, Some(Corners([250.0, -50.0, 50.0, 150.0])))),
        ),
        boxed(
            "trim_inv_x_out",
            "/TrimBox [250 10 50 90]",
            [media, media, media, r(50.0, 10.0, 200.0, 90.0), media],
            Some((BoxKind::Trim, Some(Corners([250.0, 10.0, 50.0, 90.0])))),
        ),
        Case::new(
            "trim_bad",
            "Боксы",
            page("/TrimBox [0 0 100]", &[]),
            Expect::Refuse(
                S::Boxes,
                "/TrimBox is an array of 3 items, not of 4",
                Some(3),
            ),
            CLEAN,
        ),
        boxed(
            "bleed_null",
            "/BleedBox null",
            [media, media, media, media, media],
            Some((BoxKind::Bleed, None)),
        ),
        boxed(
            "trim_null",
            "/TrimBox null",
            [media, media, media, media, media],
            Some((BoxKind::Trim, None)),
        ),
        boxed(
            "art_null",
            "/ArtBox null",
            [media, media, media, media, media],
            Some((BoxKind::Art, None)),
        ),
    ]
}

/// The rules of item 7 of the contract: `lookup`, `entries`, `Resources::of`.
pub fn resources() -> Vec<Case> {
    const T: &str = "Ресурсы (п. 7)";
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /ExtGState << /G1 6 0 R >> >>",
        MARK,
    );
    vec![
        Case::new(
            "res_ok",
            T,
            bare(
                "",
                "/MediaBox [0 0 200 100] /Resources << /XObject << /Fm0 5 0 R >> /ExtGState << /G0 << /ca 0.5 >> /G2 6 0 R >> >>",
                &[(5, &form), (6, "<< /ca 0.2 >>")],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            let page = first(doc)?;
            let resources = page.resources();
            let fail = |error: ifpdf_model::Error| error.to_string();
            let fm0 = resources
                .lookup(Category::XObject, b"Fm0")
                .map_err(fail)?
                .value
                .ok_or("no Fm0")?;
            same("Fm0", fm0.id().map(|id| id.num), Some(5))?;
            let g0 = resources
                .lookup(Category::ExtGState, b"G0")
                .map_err(fail)?
                .value
                .ok_or("no G0")?;
            same("G0 is direct", g0.id(), None)?;
            same(
                "G0 is the direct dictionary of the page",
                matches!(
                    g0.dict().and_then(|dict| dict.get(b"ca")),
                    Some(Object::Real(real)) if real.value() == 0.5
                ),
                true,
            )?;
            same("G0 /ca", g0.dict().and_then(|dict| dict.get(b"ca")).is_some(), true)?;
            same(
                "no name",
                resources
                    .lookup(Category::ExtGState, b"G9")
                    .map_err(fail)?
                    .value
                    .is_none(),
                true,
            )?;
            same(
                "no category",
                resources
                    .entries(Category::Font)
                    .map_err(fail)?
                    .value
                    .is_empty(),
                true,
            )?;
            let names = resources
                .entries(Category::ExtGState)
                .map_err(fail)?
                .value
                .into_iter()
                .map(|(name, value)| (name.as_bytes().to_vec(), value.id().map(|id| id.num)))
                .collect::<Vec<_>>();
            same(
                "file order",
                names,
                vec![(b"G0".to_vec(), None), (b"G2".to_vec(), Some(6))],
            )?;
            let inner = Resources::of(doc, &fm0)
                .map_err(fail)?
                .value
                .ok_or("the form has no resources")?;
            same("form holder", inner.holder().map(|id| id.num), Some(5))?;
            let g1 = inner
                .lookup(Category::ExtGState, b"G1")
                .map_err(fail)?
                .value
                .ok_or("no G1")?;
            same("G1", g1.id().map(|id| id.num), Some(6))
        }),
        Case::new(
            "res_form_without_resources",
            T,
            bare(
                "",
                "/MediaBox [0 0 200 100] /Resources << /XObject << /Fm0 5 0 R >> >>",
                &[(
                    5,
                    &stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", MARK),
                )],
            ),
            Expect::Accept(NONE),
            UNMEASURED,
        )
        .check(|doc| {
            let page = first(doc)?;
            let fm0 = page
                .resources()
                .lookup(Category::XObject, b"Fm0")
                .map_err(|error| error.to_string())?
                .value
                .ok_or("no Fm0")?;
            same(
                "form resources",
                Resources::of(doc, &fm0)
                    .map_err(|error| error.to_string())?
                    .value
                    .is_none(),
                true,
            )
        }),
        Case::new(
            "res_category_not_dict",
            T,
            bare("", "/MediaBox [0 0 200 100] /Resources << /XObject [1] >>", &[]),
            Expect::Refuse(S::Lookup, "/XObject of the resources is not a dictionary: array", Some(3)),
            UNMEASURED,
        ),
        Case::new(
            "res_category_missing_ref",
            T,
            bare("", "/MediaBox [0 0 200 100] /Resources << /XObject 500 0 R >>", &[]),
            Expect::Accept(&[(S::Lookup, "pdf.missing_object")]),
            UNMEASURED,
        ),
        Case::new(
            "res_entry_missing_ref",
            T,
            bare("", "/MediaBox [0 0 200 100] /Resources << /XObject << /Fm0 500 0 R >> >>", &[]),
            Expect::Accept(&[(S::Lookup, "pdf.missing_object")]),
            UNMEASURED,
        ),
        Case::new(
            "res_entry_null",
            T,
            bare("", "/MediaBox [0 0 200 100] /Resources << /ExtGState << /G0 null >> >>", &[]),
            Expect::Accept(NONE),
            UNMEASURED,
        ),
        Case::new(
            "res_form_resources_not_dict",
            T,
            bare(
                "",
                "/MediaBox [0 0 200 100] /Resources << /XObject << /Fm0 5 0 R >> >>",
                &[(
                    5,
                    &stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources 7", MARK),
                )],
            ),
            Expect::Refuse(S::Lookup, "/Resources is not a dictionary: integer", Some(5)),
            UNMEASURED,
        ),
    ]
}
