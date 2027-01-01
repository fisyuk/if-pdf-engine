//! What a page takes in memory by the length of a thing its parts share: a counting
//! `#[global_allocator]` whose counters are the thread's own, so each case is a test of its own.
#![allow(unsafe_code)]
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use ifpdf_geometry::follow::{Follower, Tee};
use ifpdf_geometry::{Limits, Options, PageGeometry, TreeOptions, piece_info};
use ifpdf_model::{AnnotationChoice, Document, LayerChoice, Name, Object};
use support::{open, stream};

struct Counting;

thread_local! {
    /// The bytes this thread holds: allocated and not freed.
    static HELD: Cell<usize> = const { Cell::new(0) };
    /// The bytes this thread asked for in all.
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: every call is passed to the system allocator as is; the counters are cells of the thread
// without a destructor. `realloc` is the default one: `alloc` of the new block, `dealloc` of the old.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            HELD.set(HELD.get().wrapping_add(layout.size()));
            ASKED.set(ASKED.get().wrapping_add(layout.size()));
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: `p` was allocated by this same allocator with this `layout`.
        unsafe { System.dealloc(p, layout) };
        HELD.set(HELD.get().wrapping_sub(layout.size()));
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The bytes `run` leaves held while its value is alive, and those it asked for in all.
fn measure<T>(run: impl FnOnce() -> T) -> (usize, usize) {
    let (held, asked) = (HELD.get(), ASKED.get());
    let value = run();
    let found = (
        HELD.get().wrapping_sub(held),
        ASKED.get().wrapping_sub(asked),
    );
    drop(value);
    found
}

/// `long` over `short` is at most 8 times the long thing held once.
fn grows(what: &str, short: usize, long: usize, once: usize) {
    let growth = long.saturating_sub(short);
    println!("{what}: {short} and {long} bytes, {growth} more; held once {once}");
    assert!(
        growth <= 8 * once,
        "{what}: {growth} bytes more for a thing of {once}"
    );
}

/// A page of `content` with `resources` and the entries `page` of its own; `rest` from object 5.
fn page(page: &str, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R \
             /Resources << {resources} >> {page} >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest);
    open(&objects)
}

fn walk(doc: &Document, marked: bool, objects: usize) -> PageGeometry {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::default();
    options.marked = marked;
    let geometry = PageGeometry::new(doc, &page, &options).expect("a walk");
    assert_eq!(geometry.objects().len(), objects);
    geometry
}

/// T1: the strokes of a page share the dash they were painted with.
#[test]
fn a_dash_is_held_once() {
    let held = |numbers: usize| {
        let content = format!(
            "[{}] 0 d\n{}",
            "1 ".repeat(numbers),
            "0 0 m 9 9 l S\n".repeat(1_000)
        );
        let doc = page("", "", &content, Vec::new());
        measure(|| walk(&doc, false, 1_000)).0
    };
    grows("a dash", held(10), held(10_000), 10_000 * size_of::<f64>());
}

/// T2: the lists and the membership dictionaries of a page share the name of a group; the name counts
/// in `Limits::points` by its length, once.
#[test]
fn the_name_of_a_layer_is_held_once() {
    let paged = |properties: &str, content: &str, name: usize| {
        let group = format!("<< /Type /OCG /Name ({}) >>", "n".repeat(name)).into_bytes();
        let resources = format!("/Properties << {properties} >>");
        page("", &resources, content, vec![group])
    };
    let held = |properties: &str, content: &str, objects: usize, name: usize| {
        let doc = paged(properties, content, name);
        measure(|| walk(&doc, false, objects)).0
    };
    let nested = "/OC /G BDC 0 0 9 9 re f\n".repeat(100);
    let lists = |name| held("/G 5 0 R", &nested, 100, name);
    grows("lists", lists(10), lists(10_000), 10_000);
    // The paths, the group's entry and the lists are 500 + 1 + 5 050 points; the long name 625 more.
    let counted = |name: usize| {
        let doc = paged("/G 5 0 R", &nested, name);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::default();
        options.limits.points = 6_000;
        PageGeometry::new(&doc, &page, &options).map(|_| ())
    };
    counted(10).expect("a short name");
    assert_eq!(
        counted(10_000).expect_err("a long one").code(),
        "geometry.limit"
    );
    let named: String = (0..1_000)
        .map(|at| format!("/M{at} << /Type /OCMD /OCGs 5 0 R >> "))
        .collect();
    let painted: String = (0..1_000)
        .map(|at| format!("/OC /M{at} BDC 0 0 9 9 re f EMC\n"))
        .collect();
    let members = |name| held(&named, &painted, 1_000, name);
    grows(
        "membership dictionaries",
        members(10),
        members(10_000),
        10_000,
    );
}

/// T6: the forms of a `/PieceInfo` read one `/XObject` dictionary they share, and none copies it. The
/// same forms without a `Do` give what the raw tree of the page itself asks for, taken off.
#[test]
fn a_dictionary_of_forms_is_read_once() {
    let asked = |pairs: usize, content: &str| {
        let forms: String = (0..100)
            .map(|at| format!("/F{at} {} 0 R ", 8 + at))
            .collect();
        let named: String = (0..pairs).map(|at| format!("/X{at} 7 0 R ")).collect();
        let mut rest = vec![
            format!("<< /App << {forms} >> >>").into_bytes(),
            format!("<< /XObject << {named} >> >>").into_bytes(),
            stream("/Subtype /Image", b""),
        ];
        rest.extend((0..100).map(|_| {
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources 6 0 R",
                content.as_bytes(),
            )
        }));
        let doc = page("/PieceInfo 5 0 R", "", "", rest);
        let page = doc.page(1).expect("page 1").expect("page");
        measure(|| {
            let found = piece_info(&doc, &page, &TreeOptions::default()).expect("a tree");
            assert!(found.warnings.is_empty(), "{:?}", found.warnings);
            found
        })
        .1
    };
    let once = 10_000 * size_of::<(Name, Object)>();
    let forms = |pairs| {
        let tree = asked(pairs, "0 0 9 9 re f");
        asked(pairs, "/X1 Do 0 0 9 9 re f").saturating_sub(tree)
    };
    grows("a /XObject dictionary", forms(10), forms(10_000), once);
}

/// T7: the marked-content levels of one property dictionary do not copy it.
#[test]
fn a_property_dictionary_is_not_copied() {
    let asked = |items: usize| {
        let resources = format!("/Properties << /P << /A [{}] >> >>", "1 ".repeat(items));
        let content: String = (0..1_000)
            .map(|at| format!("/T{at} /P BDC 0 0 9 9 re f EMC\n"))
            .collect();
        let doc = page("", &resources, &content, Vec::new());
        measure(|| walk(&doc, true, 1_000)).1
    };
    let once = 7_000 * size_of::<Object>();
    grows("a property dictionary", asked(10), asked(7_000), once);
}

/// A lead that takes every event.
struct Lead;

impl ifpdf_content::Sink for Lead {
    fn omitted(&mut self, _: ifpdf_model::Omitted) {}
}

/// T8: the annotations whose `/BM` leads, each by a reference of its own, to one array.
#[test]
fn a_shared_blend_array_is_read_once() {
    let asked = |names: usize| {
        let annotations: String = (0..1_000)
            .map(|at| format!("{} 0 R ", 7 + 2 * at))
            .collect();
        let mut rest = vec![
            format!("[{}]", "/Unknown ".repeat(names)).into_bytes(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9]",
                b"0 0 9 9 re f",
            ),
        ];
        for at in 0..1_000 {
            rest.push(
                format!(
                    "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [0 0 9 9] /AP << /N 6 0 R >> \
                     /BM {} 0 R >>",
                    8 + 2 * at
                )
                .into_bytes(),
            );
            rest.push(b"5 0 R".to_vec());
        }
        let doc = page(&format!("/Annots [{annotations}]"), "", "", rest);
        let page = doc.page(1).expect("page 1").expect("page");
        let limits = ifpdf_font::Limits::default();
        let library = ifpdf_font::Library::new(&limits.freetype).expect("a library");
        let options = ifpdf_content::Options::default();
        let run = |follow: bool| {
            measure(|| {
                let fonts = ifpdf_font::Fonts::new(&doc, &library, &limits).expect("fonts");
                let layers = (&LayerChoice::default(), AnnotationChoice::Print);
                let mut follower = Follower::new(
                    &doc,
                    &page,
                    fonts,
                    layers,
                    Limits::default(),
                    Default::default(),
                )
                .expect("a follower");
                let mut lead = Lead;
                let mut tee = Tee::new(&mut lead, follow.then_some(&mut follower));
                ifpdf_content::Interpreter::with_layers(&doc, doc.layers_ignored(), options)
                    .run(&page, &mut tee)
                    .expect("a run");
                assert!(!tee.dropped());
            })
            .1
        };
        // The run without the follower: what is asked for by the interpreter itself.
        run(true).saturating_sub(run(false))
    };
    let once = 7_000 * size_of::<Object>();
    grows("a blend array", asked(10), asked(7_000), once);
}
