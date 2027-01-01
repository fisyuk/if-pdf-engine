//! The work and memory of an edit — deterministically, by the counting allocator of this binary.
//! The allocated per call (the sum, bytes) and the peak of the live allocated grow with the work
//! of copies: the square of copies is seen as a number, not as a time. The tests go one at a time
//! (`serial`): the counter is shared per process.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Destination, Error, Limits, Plan, Ticket, plan, plan_to, plan_with};
use support::*;

/// An allocator that counts the allocated over all time, now and the largest.
struct Counting;

static TOTAL: AtomicUsize = AtomicUsize::new(0);
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(bytes: usize) {
    TOTAL.fetch_add(bytes, Ordering::Relaxed);
    let now = CURRENT.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

fn shrink(bytes: usize) {
    CURRENT.fetch_sub(bytes, Ordering::Relaxed);
}

// SAFETY: all calls are passed to `System` unchanged; the counters only count.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as is.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc` and `alloc`.
        let moved = unsafe { System.realloc(pointer, layout, size) };
        if !moved.is_null() {
            if size >= layout.size() {
                grow(size - layout.size());
            } else {
                shrink(layout.size() - size);
            }
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

static SERIAL: Mutex<()> = Mutex::new(());

/// Tests of this binary — one at a time: the allocator counter is shared.
fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Allocated per call of `f`: the sum of bytes and the peak of the live beyond the start.
fn measured<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let total = TOTAL.load(Ordering::Relaxed);
    let value = f();
    let spent = TOTAL.load(Ordering::Relaxed) - total;
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    (value, spent, peak)
}

/// Zh4: 4 DeviceN arrays of 25,000 different names each (10⁵ names); the peak of the allocated per
/// plan by the ticket `ticket` per name.
fn plan_peak_per_name(ticket: &ifpdf_inks::Ticket) -> usize {
    let (arrays, names) = (4u32, 25_000u32);
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    for a in 0..arrays {
        let list: String = (0..names).map(|k| format!("/N{a}x{k} ")).collect();
        doc = doc.obj(
            10 + a,
            format!("[/DeviceN [{list}] /DeviceGray 100 0 R]").as_bytes(),
        );
    }
    let doc = open(&doc.bytes());
    let total = (arrays * names) as usize;
    let (planned, _, peak) = measured(|| plan(&doc, ticket));
    planned.expect("plan");
    eprintln!(
        "Zh4: {total} names, plan peak {peak} B, {} B per name",
        peak / total
    );
    peak / total
}

/// Zh4: an empty ticket — the plan builds no indexes of places and current names: the peak is not
/// more than 230 B per name (measured 191 B; with indexes — 264 B).
#[test]
fn empty_ticket_plan_memory_per_name() {
    let _serial = serial();
    let per_name = plan_peak_per_name(&ifpdf_inks::Ticket::default());
    assert!(per_name <= 230, "{per_name} B per name");
}

/// The function of X: one input, DeviceCMYK.
const TINT: &str = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0.1 0.4 0.2] /N 1>>";
/// A tint function over Lab.
const LAB_TINT: &str = "<</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 20 30] /N 1>>";
const OVERPRINT: &str = "/ExtGState <</GS <</OP true /op true>>>>";
const SQUARE: &str = "0 0 1 1 re f\n";

fn convert_x() -> Ticket {
    convert(vec!["X".into()])
}

fn convert(inks: Vec<String>) -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks,
            ..Default::default()
        }),
    }
}

/// `count` pieces of text.
fn listed(count: u32, piece: impl Fn(u32) -> String) -> String {
    (0..count).map(piece).collect()
}

/// A dictionary value of `count` entries no reader asks for.
fn ballast(count: u32) -> String {
    format!("/Zz <<{}>>", listed(count, |k| format!("/Z{k} {k} ")))
}

/// Bytes allocated by the plan of the file.
fn planned(bytes: &[u8]) -> usize {
    let doc = open(bytes);
    let (found, spent, _) = measured(|| plan(&doc, &convert_x()));
    let found = found.expect("plan");
    assert!(!found.is_empty(), "something is converted");
    spent
}

/// The plan that leaves the colour in the alternate: with a colour target the conversion takes no
/// colour step.
fn in_alternate(bytes: &[u8], limits: &Limits) -> (Result<Plan, Error>, usize) {
    let doc = open(bytes);

    let to = Destination::Known(false);
    let (found, spent, _) = measured(|| plan_to(&doc, &convert_x(), limits, to));
    (found, spent)
}

fn planned_in_alternate(bytes: &[u8]) -> usize {
    let (found, spent) = in_alternate(bytes, &Limits::default());
    assert!(!found.expect("plan").is_empty(), "something is converted");
    spent
}

/// What is allocated for `users` places of one object of `items` elements is that of the parts, not
/// of the product: at most three times the sum of one user and of one element.
fn sum(
    label: &str,
    (users, items): (u32, u32),
    build: impl Fn(u32, u32) -> Vec<u8>,
    allocated: impl Fn(&[u8]) -> usize,
) {
    let _serial = serial();
    let both = allocated(&build(users, items));
    let (wide, long) = (allocated(&build(users, 1)), allocated(&build(1, items)));
    eprintln!("{label}: {users} x {items}: {both} B, {wide} B + {long} B");
    assert!(
        both <= 3 * (wide + long),
        "{label}: {both} B for {users} x {items}, {wide} B and {long} B for the parts"
    );
}

fn limited(found: Result<Plan, Error>, what: &str) {
    let error = found.expect_err("a limit");
    assert_eq!(error.code, "pdf.limit", "{}", error.text);
    assert!(error.text.contains(what), "{}", error.text);
}

/// A page that paints X (object 100) once.
fn painted_x(extra: &str) -> Page {
    let resources = format!("<</ColorSpace <</X 100 0 R>> {extra}>>");
    Page::new(format!("/X cs 1 scn {SQUARE}").as_bytes(), &resources)
}

fn x() -> Doc {
    let space = format!("[/Separation /X /DeviceCMYK {TINT}]");
    Doc::new(vec![painted_x("")]).obj(100, space.as_bytes())
}

/// A third of `items` direct Type 3 fonts and two thirds of direct type 2 patterns.
fn fonts_and_patterns(items: u32) -> (String, String) {
    let fonts = listed(items.div_ceil(3), |k| {
        format!("/F{k} <</Type /Font /Subtype /Type3>> ")
    });
    let patterns = listed(items - items / 3, |k| {
        format!("/P{k} <</PatternType 2 /Shading <</ShadingType 2>>>> ")
    });
    (format!("<<{fonts}>>"), format!("<<{patterns}>>"))
}

fn forms(mut doc: Doc, users: u32, resources: &str) -> Vec<u8> {
    for k in 0..users {
        doc = doc.obj(1000 + k, &common::form(b"n", resources, ""));
    }
    doc.bytes()
}

/// Forms with one `/Resources` by reference, its categories direct.
#[test]
fn one_resources_of_many_forms() {
    let build = |users, items| {
        let (fonts, patterns) = fonts_and_patterns(items);
        let resources = format!("<</Font {fonts} /Pattern {patterns}>>");
        forms(x().obj(101, resources.as_bytes()), users, "101 0 R")
    };
    sum("T1 a", (50, 3000), build, planned);
}

/// Forms with different `/Resources` that name the same categories.
#[test]
fn one_category_of_many_resources() {
    let build = |users, items| {
        let (fonts, patterns) = fonts_and_patterns(items);
        let doc = x().obj(101, fonts.as_bytes()).obj(102, patterns.as_bytes());
        forms(doc, users, "<</Font 101 0 R /Pattern 102 0 R>>")
    };
    sum("T1 b", (50, 3000), build, planned);
}

/// `users` Type 3 fonts with one `/CharProcs` of `items` glyphs, all one stream.
fn glyph_fonts(users: u32, items: u32, resources: impl Fn(u32) -> String) -> Vec<u8> {
    let glyphs = listed(items, |k| format!("/g{k} 102 0 R "));
    let mut doc = x()
        .obj(101, format!("<<{glyphs}>>").as_bytes())
        .obj(102, &stream("", b"n"))
        .obj(103, b"<<>>");
    for k in 0..users {
        let font = format!(
            "<</Type /Font /Subtype /Type3 /CharProcs 101 0 R /Resources {}>>",
            resources(k)
        );
        doc = doc.obj(1000 + k, font.as_bytes());
    }
    doc.bytes()
}

/// Type 3 fonts with one `/CharProcs` and one `/Resources`.
#[test]
fn one_set_of_glyphs_of_many_fonts() {
    let build = |users, items| glyph_fonts(users, items, |_| "103 0 R".into());
    sum("T2 a", (50, 2000), build, planned);
}

/// The same with a `/Resources` of its own in each font: the passes are real work, and the memory
/// they are kept in has a limit.
#[test]
fn glyphs_of_fonts_with_own_resources_are_limited() {
    let _serial = serial();
    let doc = open(&glyph_fonts(50, 2000, |_| "<<>>".into()));
    let limits = Limits {
        edit_memory: 1 << 20,
        ..Limits::default()
    };
    limited(plan_with(&doc, &convert_x(), &limits), "Type 3 glyphs");
}

/// Glyphs and the key of a direct shading, each within the limit and together past it: the text
/// names the glyphs, taken in last.
#[test]
fn glyphs_past_the_limit_after_shadings_are_named() {
    let _serial = serial();
    let limits = Limits {
        edit_memory: 1 << 20,
        ..Limits::default()
    };
    let found = |glyphs, entries| {
        let shading = format!("<</ShadingType 2 {}>>", ballast(entries));
        let resources = format!("<</Shading <</S {shading}>>>>");
        let doc = open(&glyph_fonts(1, glyphs, |_| resources.clone()));
        plan_with(&doc, &convert_x(), &limits)
    };
    found(8000, 1).expect("the glyphs alone");
    found(1, 60_000).expect("the shading alone");
    limited(found(8000, 60_000), "Type 3 glyphs");
}

/// An NChannel of many names whose tint function has one input: refused before anything is made for
/// each name.
#[test]
fn names_beyond_the_inputs_of_the_tint_function() {
    let _serial = serial();
    let count = 2000;
    let names = listed(count, |k| format!("/N{k} "));
    let colorants = listed(count, |k| format!("/N{k} 102 0 R "));
    let space = format!(
        "[/DeviceN [{names}] /DeviceCMYK {TINT} <</Subtype /NChannel /Colorants <<{colorants}>>>>]"
    );
    let bytes = Doc::new(vec![painted_x(OVERPRINT)])
        .obj(100, space.as_bytes())
        .obj(
            102,
            format!("[/Separation /N0 /DeviceCMYK {TINT}]").as_bytes(),
        )
        .bytes();
    let doc = open(&bytes);
    let ticket = convert((0..count).map(|k| format!("N{k}")).collect());
    let (found, _, peak) = measured(|| plan(&doc, &ticket));
    eprintln!("T4: peak {peak} B");
    let error = found.expect_err("a refusal");
    assert_eq!(error.code, "inks.malformed", "{}", error.text);
    assert_eq!(error.object.map(|id| id.num), Some(100));
    assert!(peak < 8 << 20, "peak {peak} B");
}

/// `cs` of one direct DeviceN with a long dictionary of attributes.
#[test]
fn a_direct_space_of_many_operators() {
    let build = |users, items| {
        let space = format!("[/DeviceN [/X] /DeviceCMYK {TINT} <<{}>>]", ballast(items));
        let content = "/A cs\n".repeat(users as usize);
        Doc::one(
            content.as_bytes(),
            &format!("<</ColorSpace <</A {space}>>>>"),
        )
        .bytes()
    };
    sum("T7 a", (200, 5000), build, planned);
}

/// Definitions that share an alternate by reference.
#[test]
fn one_alternate_of_many_definitions() {
    let build = |users, items| {
        let names = listed(users, |k| format!("/C{k} {} 0 R ", 1000 + k));
        let lab = format!("[/Lab <</WhitePoint [0.95 1 1.09] {}>>]", ballast(items));
        let mut doc = Doc::one(b"n", &format!("<</ColorSpace <<{names}>>>>"))
            .obj(100, lab.as_bytes())
            .obj(101, LAB_TINT.as_bytes());
        for k in 0..users {
            doc = doc.obj(1000 + k, b"[/Separation /X 100 0 R 101 0 R]");
        }
        doc.bytes()
    };
    sum(
        "T7 b, definitions",
        (100, 10_000),
        build,
        planned_in_alternate,
    );
}

/// X over a direct Lab with a long dictionary: object 100.
fn x_over_lab(items: u32) -> String {
    let lab = format!("[/Lab <</WhitePoint [0.95 1 1.09] {}>>]", ballast(items));
    format!("[/Separation /X {lab} {LAB_TINT}]")
}

/// An image of one pixel in the space `space`, of one or two components.
fn image(space: &str, extra: &str) -> Vec<u8> {
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {space} \
         {extra}"
    );
    stream(&dict, &[128; 2])
}

/// Images of one space over a direct Lab, with shared arrays longer than the standard gives them.
#[test]
fn one_space_of_many_images() {
    let build = |users, items| {
        let mut doc = Doc::one(b"n", "<<>>")
            .obj(100, x_over_lab(items).as_bytes())
            .obj(
                101,
                format!("[0 1 {}]", "0 ".repeat(items as usize)).as_bytes(),
            )
            .obj(
                102,
                format!("[9 9 {}]", "9 ".repeat(items as usize)).as_bytes(),
            );
        for k in 0..users {
            let image = image("100 0 R", "/Decode 101 0 R /Mask 102 0 R");
            doc = doc.obj(1000 + k, &image);
        }
        doc.bytes()
    };
    sum("T7 b, images", (50, 10_000), build, planned_in_alternate);
}

/// Each image with its own `/Decode` has its own table, so its own copy of the direct base: these
/// copies are in the output and take of the memory limit.
#[test]
fn copies_of_a_direct_base_are_limited() {
    let _serial = serial();
    let mut doc = Doc::one(b"n", "<<>>").obj(100, x_over_lab(10_000).as_bytes());
    for k in 0..100 {
        let decode = format!("/Decode [0 0.{:02}]", k + 1);
        doc = doc.obj(1000 + k, &image("100 0 R", &decode));
    }
    let limits = Limits {
        edit_memory: 1 << 20,
        ..Limits::default()
    };
    limited(in_alternate(&doc.bytes(), &limits).0, "converted spaces");
}

/// 50 definitions of two colorants over one long Lab, objects 1000 and on: the converter keeps the
/// base of each, a copy of the Lab. `user` is what paints in the definition with the number `k`.
fn bases_of_many_definitions_are_limited(user: impl Fn(u32) -> Vec<u8>) {
    let _serial = serial();
    let lab = format!("[/Lab <</WhitePoint [0.95 1 1.09] {}>>]", ballast(10_000));
    let tint = "/FunctionType 4 /Domain [0 1 0 1] /Range [0 100 -128 127 -128 127]";
    let mut doc = Doc::one(b"n", "<<>>")
        .obj(100, lab.as_bytes())
        .obj(101, &stream(tint, b"{ pop 100 mul 0 0 }"))
        .obj(
            102,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [1 1] /N 1>>",
        );
    for k in 0..50 {
        doc = doc
            .obj(1000 + k, b"[/DeviceN [/X /Y] 100 0 R 101 0 R]")
            .obj(2000 + k, &user(1000 + k));
    }
    let bytes = doc.bytes();
    let (found, _) = in_alternate(&bytes, &Limits::default());
    assert!(!found.expect("plan").is_empty(), "something is converted");
    let limits = Limits {
        edit_memory: 1 << 20,
        ..Limits::default()
    };
    limited(in_alternate(&bytes, &limits).0, "converted spaces");
}

/// Images of two components have samples, no table: nothing but the kept base is a copy.
#[test]
fn bases_of_images_of_many_definitions_are_limited() {
    bases_of_many_definitions_are_limited(|k| image(&format!("{k} 0 R"), ""));
}

/// The space of a shading is the alternate as in the file: nothing but the kept base is a copy.
#[test]
fn bases_of_shadings_of_many_definitions_are_limited() {
    bases_of_many_definitions_are_limited(|k| {
        format!("<</ShadingType 2 /ColorSpace {k} 0 R /Coords [0 0 1 1] /Function 102 0 R>>")
            .into_bytes()
    });
}

/// X with a tint function of its own, `items` entries long.
fn x_with_long_tint(items: u32) -> String {
    let tint = TINT.replace("/N 1", &format!("/N 1 {}", ballast(items)));
    format!("[/Separation /X /DeviceCMYK {tint}]")
}

/// Two direct spaces under overprint, each with a long direct tint function, in turn.
#[test]
fn paints_in_two_direct_spaces() {
    let build = |users: u32, items| {
        let content = format!("/A cs 1 scn {SQUARE}/B cs 1 scn {SQUARE}");
        let content = format!("/GS gs {}", content.repeat(users as usize));
        let (a, b) = (x_with_long_tint(items), x_with_long_tint(items + 1));
        let resources = format!("<</ColorSpace <</A {a} /B {b}>> {OVERPRINT}>>");
        Doc::one(content.as_bytes(), &resources).bytes()
    };
    sum("T8 a", (100, 10_000), build, planned);
}

/// A pattern with a long direct shading under overprint, painted again and again.
#[test]
fn paints_with_one_direct_shading() {
    let build = |users: u32, items| {
        let paint = format!("/Pattern cs /P scn {SQUARE}");
        let content = format!("/GS gs {}", paint.repeat(users as usize));
        let shading = format!(
            "<</ShadingType 2 /ColorSpace 100 0 R /Coords [0 0 1 1] \
             /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>> {}>>",
            ballast(items)
        );
        let resources =
            format!("<</Pattern <</P <</PatternType 2 /Shading {shading}>>>> {OVERPRINT}>>");
        let space = format!("[/Separation /X /DeviceCMYK {TINT}]");
        Doc::one(content.as_bytes(), &resources)
            .obj(100, space.as_bytes())
            .bytes()
    };
    sum("T8 b", (200, 10_000), build, planned);
}

/// An uncoloured tiling pattern over a space with a long direct tint function: the interpreter makes
/// the space of the cell anew for each paint.
#[test]
fn paints_with_one_uncoloured_pattern() {
    let build = |users: u32, items| {
        let paint = format!("/A cs 1 /P scn {SQUARE}");
        let content = format!("/GS gs {}", paint.repeat(users as usize));
        let resources = format!(
            "<</ColorSpace <</A [/Pattern {}]>> /Pattern <</P 101 0 R>> {OVERPRINT}>>",
            x_with_long_tint(items)
        );
        let cell = "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                    /Resources <<>>";
        Doc::one(content.as_bytes(), &resources)
            .obj(101, &stream(cell, b"0 0 1 1 re f"))
            .bytes()
    };
    sum("T8 c", (100, 10_000), build, planned);
}

/// Bytes allocated by `write` alone.
fn written(bytes: &[u8]) -> usize {
    let mut doc = open(bytes);

    let to = Destination::Known(false);
    let plan = plan_to(&doc, &convert_x(), &Limits::default(), to).expect("plan");
    assert!(!plan.is_empty(), "something is converted");
    let mut allocated = 0;
    doc.edit_pages(|edit| {
        let (objects, spent, _) = measured(|| ifpdf_inks::write(edit, &plan));
        allocated = spent;
        objects.map(drop)
    })
    .expect("write");
    allocated
}

/// Direct shadings of one resource dictionary: its edit is one, whatever their number.
#[test]
fn many_shadings_of_one_holder() {
    let _serial = serial();
    let build = |count| {
        let shadings = listed(count, |k| {
            format!(
                "/S{k} <</ShadingType 2 /ColorSpace 100 0 R /Coords [0 0 1 {k}] /Function 101 0 R>> "
            )
        });
        x().obj(
            101,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
        )
        .obj(
            102,
            &common::form(b"n", &format!("<</Shading <<{shadings}>>>>"), ""),
        )
        .bytes()
    };
    let (one, two) = (written(&build(300)), written(&build(600)));
    eprintln!("T10 a: {one} B for 300, {two} B for 600");
    assert!(two <= 3 * one, "{one} B for 300, {two} B for 600");
}

/// A shading with more functions than its space has components.
#[test]
fn functions_beyond_the_components_of_a_shading() {
    let _serial = serial();
    let functions = "101 0 R ".repeat(10_000);
    let shading =
        format!("<</ShadingType 2 /ColorSpace 100 0 R /Coords [0 0 1 1] /Function [{functions}]>>");
    let bytes = x()
        .obj(
            101,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
        )
        .obj(102, shading.as_bytes())
        .bytes();
    let error = plan(&open(&bytes), &convert_x()).expect_err("a refusal");
    assert_eq!(error.code, "inks.malformed", "{}", error.text);
    assert_eq!(error.object.map(|id| id.num), Some(102));
}

/// Names, images and shadings of one space over a direct Lab: it is written once.
#[test]
fn one_space_is_written_once() {
    let build = |users, items| {
        let names = listed(users, |k| format!("/C{k} 100 0 R "));
        let mut doc = Doc::one(b"n", &format!("<</ColorSpace <<{names}>>>>"))
            .obj(100, x_over_lab(items).as_bytes())
            .obj(
                101,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
            )
            .obj(103, b"[/Indexed 100 0 R 1 <00FF>]");
        for k in 0..users {
            let space = if k % 2 == 0 { "100 0 R" } else { "103 0 R" };
            let shading = format!(
                "<</ShadingType 2 /ColorSpace 100 0 R /Coords [0 0 1 {k}] /Function 101 0 R>>"
            );
            doc = doc
                .obj(1000 + k, &image(space, ""))
                .obj(2000 + k, shading.as_bytes());
        }
        doc.bytes()
    };
    sum("T10 c", (50, 10_000), build, written);
}

/// Each paint under `/OPM 1` takes the components of its colour, one for each name of the space:
/// paints times names are charged. 2^25 / 10^4 is 3,355 paints; `cs` alone sets the colour, as
/// `scn` has no room for so many operands.
#[test]
fn paints_in_a_space_of_many_names_are_charged() {
    let _serial = serial();
    let bytes = painted_in_many_names(10_000, 4000);
    limited(plan(&open(&bytes), &convert_x()), "edit plan: work exceeds");
}

/// `paints` fills under `/OPM 1` in a DeviceN of `names` names, X among them.
fn painted_in_many_names(names: u32, paints: usize) -> Vec<u8> {
    let others = listed(names - 1, |k| format!("/N{k} "));
    let space = format!("[/DeviceN [/X {others}] /DeviceCMYK {TINT}]");
    let content = format!("/GS gs /X cs {}", SQUARE.repeat(paints));
    let resources = "<</ColorSpace <</X 100 0 R>> \
                     /ExtGState <</GS <</OP true /op true /OPM 1>>>>>>";
    Doc::new(vec![Page::new(content.as_bytes(), resources)])
        .obj(100, space.as_bytes())
        .bytes()
}
