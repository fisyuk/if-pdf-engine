//
//
//
use ifpdf_model::{Document, ObjId, Version};

use super::Step::*;
use super::{Expect, MARK, build, objects, page, pdf, single, stream};

pub type Check = Box<dyn Fn(&Document) -> Result<(), String>>;

pub struct Case {
    pub name: &'static str,
    pub table: &'static str,
    pub bytes: Vec<u8>,
    pub expect: Expect,
    pub check: Option<Check>,
    pub gs: &'static str,
    pub ink: Option<bool>,
    /// Pages for a Ghostscript page-by-page run; 1 — without it.
    pub pages: usize,
}

impl Case {
    pub fn new(
        name: &'static str,
        table: &'static str,
        bytes: Vec<u8>,
        expect: Expect,
        gs: &'static str,
    ) -> Self {
        Self {
            name,
            table,
            bytes,
            expect,
            check: None,
            gs,
            ink: None,
            pages: 1,
        }
    }

    pub fn check(mut self, check: impl Fn(&Document) -> Result<(), String> + 'static) -> Self {
        self.check = Some(Box::new(check));
        self
    }

    pub fn ink(mut self, ink: bool) -> Self {
        self.ink = Some(ink);
        self
    }

    pub fn pages(mut self, pages: usize) -> Self {
        self.pages = pages;
        self
    }
}

pub const CLEAN: &str = "чисто";
/// A contract rule, Ghostscript was not measured.
pub const UNMEASURED: &str = "not measured";
pub const NONE: &[(super::Step, &str)] = &[];

pub fn cases() -> Vec<Case> {
    let mut all = Vec::new();
    all.extend(catalog());
    all.extend(tree());
    all.extend(super::page_cases::attributes());
    all.extend(super::page_cases::boxes());
    all.extend(super::page_cases::resources());
    all.extend(super::annot_cases::contents());
    all.extend(super::annot_cases::annots());
    all.extend(super::annot_cases::printing());
    all.extend(super::layer_cases::layers());
    all
}

pub fn same<T: PartialEq + std::fmt::Debug>(what: &str, got: T, want: T) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what}: {got:?}, expected {want:?}"))
    }
}

fn version(major: u8, minor: u8) -> Version {
    Version { major, minor }
}

// ---------------------------------------------------------------- Catalog

fn catalog() -> Vec<Case> {
    const T: &str = "Каталог";
    let page3 =
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 4 0 R >>";
    let content = stream("", MARK);
    let with = |catalog: &str, extra: &[(u32, &str)]| -> Vec<u8> {
        let mut list = vec![
            (1, catalog.to_string()),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
            (3, page3.to_string()),
            (4, content.clone()),
        ];
        list.extend(objects(extra));
        build("1.7", &list, "", &[])
    };
    let trailer = |trailer: &str, extra: &[(u32, &str)]| -> Vec<u8> {
        let mut list = vec![
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
            (3, page3.to_string()),
            (4, content.clone()),
        ];
        list.extend(objects(extra));
        build("1.7", &list, trailer, &[])
    };
    let header = |head: &str, version: &str| -> Vec<u8> {
        let list = vec![
            (
                1,
                format!("<< /Type /Catalog /Pages 2 0 R /Version {version} >>"),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
            (3, page3.to_string()),
            (4, content.clone()),
        ];
        build(head, &list, "", &[])
    };
    let intent = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) /DestOutputProfile 6 0 R >>";
    let profile = stream("/N 4", "icc");
    vec![
        Case::new(
            "catalog_ok",
            T,
            with("<< /Type /Catalog /Pages 2 0 R >>", &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            same("страниц", doc.page_count(), 1)?;
            same("версия", doc.version(), version(1, 7))?;
            same("info", doc.info().is_none(), true)
        }),
        Case::new(
            "catalog_no_pages",
            T,
            with("<< /Type /Catalog >>", &[]),
            Expect::Refuse(Open, "no /Pages in the catalog", Some(1)),
            "Couldn't initialise file",
        ),
        Case::new(
            "catalog_pages_missing_ref",
            T,
            with("<< /Type /Catalog /Pages 500 0 R >>", &[]),
            Expect::Refuse(Open, "/Pages refers to a missing object 500 0", Some(1)),
            "Couldn't initialise file",
        ),
        Case::new(
            "catalog_pages_direct",
            T,
            with(
                "<< /Type /Catalog /Pages << /Type /Pages /Count 1 /Kids [3 0 R] >> >>",
                &[],
            ),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страниц", doc.page_count(), 1)),
        Case::new(
            "catalog_no_type",
            T,
            with("<< /Pages 2 0 R >>", &[]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "A dictionary is missing a required /Type key.",
        )
        .check(|doc| same("страниц", doc.page_count(), 1)),
        Case::new(
            "catalog_other_type",
            T,
            with("<< /Type /Foo /Pages 2 0 R >>", &[]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "Document Catalog has incorrect /Type",
        )
        .check(|doc| same("страниц", doc.page_count(), 1)),
        Case::new(
            "catalog_is_stream",
            T,
            with(&stream("/Type /Catalog /Pages 2 0 R", "x"), &[]),
            Expect::Refuse(Open, "catalog is a stream", Some(1)),
            "Couldn't initialise file",
        ),
        Case::new(
            "ver_ok",
            T,
            header("1.4", "/1.7"),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            same("заголовок", doc.header(), version(1, 4))?;
            same("версия", doc.version(), version(1, 7))
        }),
        Case::new(
            "ver_lower",
            T,
            header("1.7", "/1.3"),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("версия", doc.version(), version(1, 7))),
        Case::new(
            "ver_20",
            T,
            header("1.7", "/2.0"),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("версия", doc.version(), version(2, 0))),
        Case::new(
            "ver_string",
            T,
            header("1.4", "(1.7)"),
            Expect::Accept(&[(Open, "pdf.version")]),
            CLEAN,
        )
        .check(|doc| same("версия", doc.version(), version(1, 4))),
        Case::new(
            "ver_junk",
            T,
            header("1.4", "/abc"),
            Expect::Accept(&[(Open, "pdf.version")]),
            CLEAN,
        )
        .check(|doc| same("версия", doc.version(), version(1, 4))),
        Case::new(
            "info_ok",
            T,
            trailer("/Info 5 0 R", &[(5, "<< /Title (t) >>")]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("info", doc.info().map(|info| info.len()), Some(1))),
        Case::new(
            "info_direct",
            T,
            trailer("/Info << /Title (t) >>", &[]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "The file trailer contains an Info dictionary object, not an indirect reference",
        )
        .check(|doc| same("info", doc.info().map(|info| info.len()), Some(1))),
        Case::new(
            "info_missing_ref",
            T,
            trailer("/Info 500 0 R", &[]),
            Expect::Accept(&[(Open, "pdf.missing_object")]),
            "invalid object number",
        ),
        Case::new(
            "info_not_dict",
            T,
            trailer("/Info 5 0 R", &[(5, "[1 2 3]")]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "This file had errors that were repaired or ignored",
        )
        .check(|doc| same("info", doc.info().is_none(), true)),
        Case::new(
            "info_string",
            T,
            trailer("/Info 5 0 R", &[(5, "(abc)")]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "This file had errors that were repaired or ignored",
        )
        .check(|doc| same("info", doc.info().is_none(), true)),
        Case::new(
            "info_chain",
            T,
            trailer(
                "/Info 5 0 R",
                &[(5, "6 0 R"), (6, "7 0 R"), (7, "<< /Title (t) >>")],
            ),
            Expect::Accept(&[(Open, "pdf.by_standard")]),
            CLEAN,
        )
        .check(|doc| same("info", doc.info().map(|info| info.len()), Some(1))),
        Case::new(
            "info_loop",
            T,
            trailer("/Info 5 0 R", &[(5, "6 0 R"), (6, "5 0 R")]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .check(|doc| same("info", doc.info().is_none(), true)),
        Case::new(
            "info_stream",
            T,
            trailer("/Info 5 0 R", &[(5, &stream("/Title (t)", "x"))]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .check(|doc| same("info", doc.info().is_none(), true)),
        Case::new(
            "ver_loop",
            T,
            with(
                "<< /Type /Catalog /Pages 2 0 R /Version 5 0 R >>",
                &[(5, "6 0 R"), (6, "5 0 R")],
            ),
            Expect::Accept(&[(Open, "pdf.version")]),
            CLEAN,
        )
        .check(|doc| same("версия", doc.version(), version(1, 7))),
        Case::new(
            "oi_ok",
            T,
            with(
                "<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] >>",
                &[(5, intent), (6, &profile)],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            let intents = doc
                .output_intents()
                .map_err(|error| error.to_string())?
                .value;
            let [intent] = intents.as_slice() else {
                return Err(format!("intents: {}", intents.len()));
            };
            same("id", intent.id, Some(ObjId::new(5, 0)))?;
            same(
                "S",
                intent.subtype.as_ref().map(|name| name.as_bytes().to_vec()),
                Some(b"GTS_PDFX".to_vec()),
            )?;
            same(
                "condition",
                intent.condition_identifier.clone(),
                Some(b"FOGRA39".to_vec()),
            )?;
            same("profile", intent.profile, Some(ObjId::new(6, 0)))
        }),
        Case::new(
            "oi_not_array",
            T,
            with(
                "<< /Type /Catalog /Pages 2 0 R /OutputIntents << /S /GTS_PDFX >> >>",
                &[],
            ),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "Bad OutputIntents detected",
        )
        .check(|doc| {
            let intents = doc.output_intents().map_err(|error| error.to_string())?;
            same("intents", intents.value.len(), 0)
        }),
        Case::new(
            "oi_loop",
            T,
            with(
                "<< /Type /Catalog /Pages 2 0 R /OutputIntents 5 0 R >>",
                &[(5, "6 0 R"), (6, "5 0 R")],
            ),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "Bad OutputIntents detected",
        )
        .check(|doc| {
            let intents = doc.output_intents().map_err(|error| error.to_string())?;
            same("intents", intents.value.len(), 0)
        }),
        Case::new(
            "oi_missing_ref",
            T,
            with(
                "<< /Type /Catalog /Pages 2 0 R /OutputIntents [500 0 R] >>",
                &[],
            ),
            Expect::Refuse(
                Intents,
                "/OutputIntents item refers to a missing object 500 0",
                Some(1),
            ),
            CLEAN,
        ),
        Case::new(
            "oi_no_s",
            T,
            with(
                "<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] >>",
                &[(
                    5,
                    "<< /Type /OutputIntent /OutputConditionIdentifier (x) >>",
                )],
            ),
            Expect::Accept(&[(Intents, "pdf.output_intent")]),
            CLEAN,
        ),
    ]
}

// ---------------------------------------------------------------- Tree

/// Page `n` of the tree with MediaBox `[0 0 200 100]` and parent `parent`.
fn leaf(parent: u32) -> String {
    format!(
        "<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 99 0 R >>"
    )
}

/// A file with a tree of bodies `list`; catalog 1, root 2, shared content 99.
fn tree_pdf(list: &[(u32, &str)]) -> Vec<u8> {
    let mut all = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>".to_string())];
    all.extend(objects(list));
    all.push((99, stream("", MARK)));
    build("1.7", &all, "", &[])
}

fn tree_free(list: &[(u32, &str)], free: &[u32]) -> Vec<u8> {
    let mut all = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>".to_string())];
    all.extend(objects(list));
    all.push((99, stream("", MARK)));
    build("1.7", &all, "", free)
}

pub fn ids(doc: &Document) -> Vec<Option<u32>> {
    (1..=doc.page_count())
        .map(|n| {
            doc.page(n)
                .and_then(Result::ok)
                .and_then(|page| page.id())
                .map(|id| id.num)
        })
        .collect()
}

fn tree() -> Vec<Case> {
    const T: &str = "Дерево";
    let p = |parent: u32| leaf(parent);
    let p2 = p(2);
    let p5 = p(5);
    let mut cases = vec![
        Case::new(
            "inherit",
            T,
            tree_pdf(&[
                (
                    2,
                    "<< /Type /Pages /Count 3 /Kids [5 0 R 7 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
                ),
                (
                    5,
                    "<< /Type /Pages /Parent 2 0 R /Count 2 /Kids [3 0 R 4 0 R] /CropBox [10 10 190 90] /Rotate 90 >>",
                ),
                (3, "<< /Type /Page /Parent 5 0 R /Contents 99 0 R >>"),
                (
                    4,
                    "<< /Type /Page /Parent 5 0 R /Rotate 180 /MediaBox [0 0 300 300] /Contents 99 0 R >>",
                ),
                (7, "<< /Type /Page /Parent 2 0 R /Contents 99 0 R >>"),
            ]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .pages(3)
        .check(|doc| {
            use super::page_cases::{nth, rect};
            same("страниц", doc.page_count(), 3)?;
            let one = nth(doc, 1)?;
            same("1: MediaBox", one.media_box(), rect(0.0, 0.0, 200.0, 100.0))?;
            same("1: CropBox", one.crop_box(), rect(10.0, 10.0, 190.0, 90.0))?;
            same("1: rotation", one.rotate(), 90)?;
            same("1: resources", one.resources().holder().map(|id| id.num), Some(2))?;
            let two = nth(doc, 2)?;
            same("2: MediaBox", two.media_box(), rect(0.0, 0.0, 300.0, 300.0))?;
            same("2: CropBox", two.crop_box(), rect(10.0, 10.0, 190.0, 90.0))?;
            same("2: rotation", two.rotate(), 180)?;
            let three = nth(doc, 3)?;
            same("3: CropBox", three.crop_box(), rect(0.0, 0.0, 200.0, 100.0))?;
            same("3: rotation", three.rotate(), 0)
        }),
        Case::new(
            "root_no_type",
            T,
            tree_pdf(&[(2, "<< /Count 1 /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        ),
        Case::new(
            "root_type_page",
            T,
            tree_pdf(&[(2, "<< /Type /Page /Count 1 /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        ),
        Case::new(
            "root_type_no_name",
            T,
            tree_pdf(&[
                (2, "<< /Type 5 /Count 1 /Kids [3 0 R] >>"),
                (3, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "root_has_parent",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] >>"),
                (3, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        ),
        Case::new(
            "kids_missing",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 1 >>"), (3, &p2)]),
            Expect::Refuse(Open, "page tree root has no /Kids", Some(2)),
            "Couldn't initialise file",
        ),
        Case::new(
            "kids_not_array",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids 5 0 R >>"),
                (3, &p2),
                (5, "<< /A 1 >>"),
            ]),
            Expect::Refuse(Open, "/Kids is not an array: dictionary", Some(2)),
            "Couldn't initialise file",
        ),
        Case::new(
            "kids_ref_array",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids 5 0 R >>"),
                (3, &p2),
                (5, "[3 0 R]"),
            ]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "type_ref",
            T,
            tree_pdf(&[
                (2, "<< /Type 5 0 R /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Type 6 0 R /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 99 0 R >>",
                ),
                (5, "/Pages"),
                (6, "/Page"),
            ]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "count_ref",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 5 0 R /Kids [3 0 R] >>"), (3, &p2), (5, "1")]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "kids_null",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 2 /Kids [3 0 R null] >>"), (3, &p2)]),
            // Skipped in every reading.
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "page not found",
        ),
        Case::new(
            "kids_int",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 2 /Kids [3 0 R 5] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "page not found",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "kids_missing_ref",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 2 /Kids [3 0 R 500 0 R] >>"), (3, &p2)]),
            // Skipped in every reading.
            Expect::Accept(&[(Open, "pdf.gs_repair"), (Open, "pdf.missing_object")]),
            "page not found",
        ),
        Case::new(
            "kids_free_ref",
            T,
            tree_free(
                &[(2, "<< /Type /Pages /Count 2 /Kids [3 0 R 9 1 R] >>"), (3, &p2)],
                &[9],
            ),
            // Skipped in every reading.
            Expect::Accept(&[(Open, "pdf.gs_repair"), (Open, "pdf.missing_object")]),
            "page not found",
        ),
        Case::new(
            "p1_kids_missing_ref",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 3 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [500 0 R] >>"),
                (3, &p2),
            ]),
            // Skipped in every reading; the root's item after it is read.
            Expect::Accept(&[
                (Open, "pdf.beyond_gs"),
                (Open, "pdf.gs_repair"),
                (Open, "pdf.missing_object"),
            ]),
            "page not found",
        )
        .pages(2),
        Case::new(
            "page_is_stream",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    &stream(
                        "/Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 99 0 R",
                        "x",
                    ),
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair"), (Page, "pdf.resources")]),
            "Expected a dictionary but encountered a stream",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "kids_direct",
            T,
            tree_pdf(&[(
                2,
                "<< /Type /Pages /Count 1 /Kids [<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 99 0 R >>] >>",
            )]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![None])),
        Case::new(
            "kids_direct_pages",
            T,
            tree_pdf(&[
                (
                    2,
                    "<< /Type /Pages /Count 1 /Kids [<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] >>] >>",
                ),
                (
                    3,
                    "<< /Type /Page /MediaBox [0 0 200 100] /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "page_no_type",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 99 0 R >>",
                ),
            ]),
            Expect::Refuse(Open, "no pages in the page tree", Some(2)),
            "page not found",
        ),
        Case::new(
            "page_wrong_type",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Type /Foo /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair"), (Page, "pdf.resources")]),
            "Page object does not have /Page type",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "node_no_type",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, "<< /Parent 2 0 R /Count 1 /Kids [3 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Refuse(Open, "no pages in the page tree", Some(2)),
            "page not found",
        ),
        Case::new(
            "p2_no_type",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
                (3, &p2),
                (
                    4,
                    "<< /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "Couldn't get page info",
        )
        .pages(2)
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "node_other_type",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, "<< /Type /Foo /Parent 2 0 R /Count 1 /Kids [3 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "page not found",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "node_is_stream",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, &stream("/Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R]", "x")),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "kid_over_a_limit",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>"),
                (3, &p2),
                (5, &format!("<< /A {}{} >>", "[".repeat(2000), "]".repeat(2000))),
            ]),
            Expect::Limit(Open, ""),
            UNMEASURED,
        ),
        Case::new(
            "leaf_has_kids",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Type /Page /Parent 2 0 R /Kids [500 0 R] /MediaBox [0 0 200 100] /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(NONE),
            CLEAN,
        ),
        Case::new(
            "pages_leaf_no_kids",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R 5 0 R] >>"),
                (3, &p2),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 >>"),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страниц", doc.page_count(), 1)),
        Case::new(
            "kids_inner_not_array",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R 5 0 R] >>"),
                (3, &p2),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 /Kids 5 >>"),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "empty_inner_node",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R 5 0 R] >>"),
                (3, &p2),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [] >>"),
            ]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("страниц", doc.page_count(), 1)),
        Case::new(
            "empty_tree",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 0 /Kids [] >>")]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "PDF document has no pages",
        )
        .check(|doc| same("страниц", doc.page_count(), 0)),
        Case::new(
            "kids_empty_count1",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 1 /Kids [] >>")]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "PDF document has no pages",
        )
        .check(|doc| same("страниц", doc.page_count(), 0)),
        Case::new(
            "no_kids_count0",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 0 /Kids [5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 >>"),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "PDF document has no pages",
        )
        .check(|doc| same("страниц", doc.page_count(), 0)),
        Case::new(
            "no_kids_count1",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 >>"),
            ]),
            Expect::Refuse(Open, "no pages in the page tree", Some(2)),
            "PDF document has no pages",
        ),
        Case::new(
            "kids_null_only",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [null] >>"),
            ]),
            Expect::Refuse(Open, "no pages in the page tree", Some(2)),
            "PDF document has no pages",
        ),
        Case::new(
            "count_more",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 2 /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "/Count did not match the actual number of pages",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "count_less",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R 4 0 R] >>"),
                (3, &p2),
                (4, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "/Count did not match the actual number of pages",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3), Some(4)])),
        Case::new(
            "count_negative",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count -1 /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "/Count did not match the actual number of pages",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "count_missing",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "Couldn't initialise file",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "count_missing_inner",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "page not found",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "count_missing_ref",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 500 0 R /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "Couldn't initialise file",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "count_free_ref",
            T,
            tree_free(
                &[(2, "<< /Type /Pages /Count 9 1 R /Kids [3 0 R] >>"), (3, &p2)],
                &[9],
            ),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "Couldn't initialise file",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "count_inner_wrong",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 2 /Kids [3 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "page not found",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "inner_count_less",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 4 0 R] >>"),
                (
                    5,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R 6 0 R] >>",
                ),
                (3, &p5),
                (6, &p5),
                (4, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .pages(2)
        .check(|doc| same("страницы", ids(doc), vec![Some(3), Some(6), Some(4)])),
        Case::new(
            "inner_count_zero",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R 4 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [3 0 R] >>"),
                (3, &p5),
                (4, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3), Some(4)])),
        Case::new(
            "count_real",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 1.0 /Kids [3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        ),
        Case::new(
            "count_fraction",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1.5 /Kids [3 0 R] >>"),
                (3, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            "Couldn't initialise file",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "kids_cycle",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 1 /Kids [2 0 R 3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.beyond_gs")]),
            "Couldn't initialise file",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "cyc_root_after_leaf",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 1 /Kids [3 0 R 2 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "Couldn't initialise file",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "cyc_before_leaf",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 3 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [5 0 R] >>"),
                (3, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair"), (Open, "pdf.beyond_gs")]),
            "circular reference to indirect object",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "cyc_after_leaf_count2",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [5 0 R] >>"),
                (3, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            "page not found",
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "kids_cycle_deep",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R 6 0 R] >>"),
                (6, "<< /Type /Pages /Parent 5 0 R /Count 0 /Kids [5 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "cyc_after_leaf",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R 5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [5 0 R] >>"),
                (3, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "cyc_self_inner",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R 5 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .check(|doc| same("страницы", ids(doc), vec![Some(3)])),
        Case::new(
            "cyc_mid",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R 4 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [5 0 R] >>"),
                (3, &p2),
                (4, &p2),
            ]),
            Expect::Accept(&[(Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .pages(2)
        .check(|doc| same("страницы", ids(doc), vec![Some(3), Some(4)])),
        Case::new(
            "kid_twice",
            T,
            tree_pdf(&[(2, "<< /Type /Pages /Count 2 /Kids [3 0 R 3 0 R] >>"), (3, &p2)]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .pages(2)
        .check(|doc| same("страницы", ids(doc), vec![Some(3), Some(3)])),
        Case::new(
            "node_twice",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 5 0 R] >>"),
                (5, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] >>"),
                (3, &p5),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .pages(2)
        .check(|doc| same("страницы", ids(doc), vec![Some(3), Some(3)])),
        Case::new(
            "page_twice_two_nodes",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 6 0 R] /MediaBox [0 0 200 100] >>"),
                (
                    5,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] /Rotate 90 >>",
                ),
                (6, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Type /Page /Parent 5 0 R /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree"), (Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .pages(2),
        Case::new(
            "twice_parent_second",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 6 0 R] /MediaBox [0 0 200 100] >>"),
                (
                    5,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] /Rotate 90 >>",
                ),
                (
                    6,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] /Rotate 180 >>",
                ),
                (
                    3,
                    "<< /Type /Page /Parent 6 0 R /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree"), (Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .pages(2),
        Case::new(
            "twice_media_differs",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 6 0 R] >>"),
                (
                    5,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>",
                ),
                (
                    6,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] /MediaBox [0 0 300 300] >>",
                ),
                (
                    3,
                    "<< /Type /Page /Parent 5 0 R /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree"), (Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .pages(2),
        Case::new(
            "ntwice",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 2 /Kids [5 0 R 6 0 R] /MediaBox [0 0 200 100] >>"),
                (
                    5,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [7 0 R] /Rotate 90 >>",
                ),
                (
                    6,
                    "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [7 0 R] /Rotate 180 >>",
                ),
                (7, "<< /Type /Pages /Parent 5 0 R /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Type /Page /Parent 7 0 R /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree"), (Open, "pdf.gs_repair")]),
            CLEAN,
        )
        .pages(2),
        Case::new(
            "page_no_parent",
            T,
            tree_pdf(&[
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
                (
                    3,
                    "<< /Type /Page /MediaBox [0 0 200 100] /Resources << >> /Contents 99 0 R >>",
                ),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        ),
        Case::new(
            "page_wrong_parent",
            T,
            tree_pdf(&[
                (
                    2,
                    "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
                ),
                (
                    5,
                    "<< /Type /Pages /Count 0 /Kids [] /MediaBox [0 0 50 50] /Rotate 90 >>",
                ),
                (3, "<< /Type /Page /Parent 5 0 R /Contents 99 0 R >>"),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| {
            use super::page_cases::{first, rect};
            let page = first(doc)?;
            same("MediaBox", page.media_box(), rect(0.0, 0.0, 200.0, 100.0))?;
            same("поворот", page.rotate(), 0)
        }),
        Case::new(
            "no_parent_inherit",
            T,
            tree_pdf(&[
                (
                    2,
                    "<< /Type /Pages /Count 1 /Kids [5 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
                ),
                (5, "<< /Type /Pages /Count 1 /Kids [3 0 R] /Rotate 90 >>"),
                (3, "<< /Type /Page /Contents 99 0 R >>"),
            ]),
            Expect::Accept(&[(Open, "pdf.page_tree")]),
            CLEAN,
        )
        .check(|doc| {
            use super::page_cases::{first, rect};
            let page = first(doc)?;
            same("MediaBox", page.media_box(), rect(0.0, 0.0, 200.0, 100.0))?;
            same("поворот", page.rotate(), 90)
        }),
    ];
    cases.push(deep("deep40", 40));
    cases.push(deep("deep300", 300));
    cases
}

/// A chain of `depth` nodes with one page at the bottom.
fn deep(name: &'static str, depth: u32) -> Case {
    let mut list = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>".to_string())];
    for level in 0..depth {
        let number = 2 + level;
        let parent = if level == 0 {
            String::new()
        } else {
            format!("/Parent {} 0 R", number - 1)
        };
        let kid = if level + 1 == depth { 1000 } else { number + 1 };
        let extra = if level == 0 {
            "/MediaBox [0 0 200 100] /Resources << >>"
        } else {
            ""
        };
        list.push((
            number,
            format!("<< /Type /Pages {parent} /Count 1 /Kids [{kid} 0 R] {extra} >>"),
        ));
    }
    list.push((
        1000,
        format!(
            "<< /Type /Page /Parent {} 0 R /Contents 1001 0 R >>",
            depth + 1
        ),
    ));
    list.push((1001, stream("", MARK)));
    Case::new(
        name,
        "Дерево",
        build("1.7", &list, "", &[]),
        Expect::Accept(NONE),
        CLEAN,
    )
    .check(|doc| same("страниц", doc.page_count(), 1))
}

#[allow(dead_code)]
fn unused() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    (pdf(&[]), page("", &[]), single("", "", "", &[]))
}
