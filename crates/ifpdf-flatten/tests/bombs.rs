//! Work bombs of flattening: the work on hostile input grows ~linearly with its size. The
//! threshold is a ratio, not seconds: the time of an input of size 8n is less than 24 × the time
//! of an input of size n in the same run. Linear work is ~8× (with the logarithm of trees, cache
//! misses and the long run being displaced under load — up to ~12×), quadratic — ~64×; the
//! threshold is twice above the linear and more than twice below the quadratic. After warming up
//! with a large input the runs of the small and the large alternate, the time of each is the
//! smallest of three; the bombs of the file go one at a time (a lock), so that neighbouring tests
//! do not disturb the measurement. The time is the CPU time of the test thread (`cpu_time`): the
//! load of other processes does not enter the ratio.
//!
//!
//! Catches: flattening work that grows faster than the input (a rescan or an edit per element);
//! axes: the bomb kind (annotations, appearance states, `/Font` and `/Group` references, direct
//! shading patterns, direct `/ExtGState` entries, rewritten `/Annots`) — the flatten path it
//! loads; n and 8n — the work of that path.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::sync::Mutex;
use std::time::Duration;

use common::{obj, params, single};
use ifpdf_model::{Bytes, Document, Object};

const OPAQUE: &str = "0 0 0 1 k 10 10 50 50 re f";

static SERIAL: Mutex<()> = Mutex::new(());

fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(
        Bytes::from(ifpdf_cos::testing::document(objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("synthetic")
}

/// How long one run of `run` on a fresh document of `objects` takes.
type Clock = fn(&[Vec<u8>], &dyn Fn(&mut Document)) -> Duration;

/// CPU time of the test thread in `run` (`cpu_time`): other processes loading the machine
/// do not count. The run repeats on fresh documents until the sample reaches
/// `cpu_time::FLOOR`, so a coarse clock cannot read 0. The document is returned: it is
/// dropped outside the measurement.
fn cpu(objects: &[Vec<u8>], run: &dyn Fn(&mut Document)) -> Duration {
    let run = |mut doc: Document| {
        run(&mut doc);
        doc
    };
    cpu_time::per_run(|| open(objects), run).0
}

/// The time of `run` on a fresh document from `objects`, by `clock`.
fn timed(objects: &[Vec<u8>], run: &impl Fn(&mut Document), clock: Clock) -> f64 {
    clock(objects, run).as_secs_f64()
}

/// The work of `run` on input `build(n)` grows ~linearly: size 8n — less than 24 × size n, by the
/// CPU time of the test thread ([`cpu`]).
fn linear(name: &str, n: u32, build: impl Fn(u32) -> Vec<Vec<u8>>, run: impl Fn(&mut Document)) {
    linear_by(cpu, name, n, build, run);
}

/// [`linear`] with the time of each run measured by `clock`.
fn linear_by(
    clock: Clock,
    name: &str,
    n: u32,
    build: impl Fn(u32) -> Vec<Vec<u8>>,
    run: impl Fn(&mut Document),
) {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let small_input = build(n);
    let large_input = build(8 * n);
    // Warm-up: the memory for the large input has already been taken from the system.
    timed(&large_input, &run, clock);
    let (mut small, mut large) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..3 {
        small = small.min(timed(&small_input, &run, clock));
        large = large.min(timed(&large_input, &run, clock));
    }
    let ratio = large / small;
    eprintln!(
        "{name}: n = {n} — {small:.3} s, 8n = {} — {large:.3} s, ratio {ratio:.2}",
        8 * n
    );
    assert!(
        ratio < 24.0,
        "{name}: the work is not linear: n = {n} — {small:.3} s, 8n — {large:.3} s"
    );
}

/// S1 (a): `n` not-printed annotations with a common transparent appearance and `n` popups at them
/// — all are removed; the removal record is one rewrite of the page's `/Annots`, not an array edit
/// per annotation.
#[test]
fn bomb_dropped_annotations() {
    let build = |n: u32| {
        let view = 5 + 2 * n;
        let annots: Vec<String> = (0..2 * n).map(|i| format!("{} 0 R", 5 + i)).collect();
        let mut objects = single(
            "",
            &format!("/Annots [{}]", annots.join(" ")),
            OPAQUE,
            Vec::new(),
        );
        for i in 0..n {
            let markup = 5 + 2 * i;
            objects.push(obj(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /Popup {} 0 R \
                 /AP << /N {view} 0 R >> >>",
                markup + 1
            )));
            objects.push(obj(&format!(
                "<< /Type /Annot /Subtype /Popup /Rect [60 10 90 40] /Parent {markup} 0 R >>"
            )));
        }
        objects.push(common::form(
            &format!("<< /ExtGState << /G {} 0 R >> >>", view + 1),
            "/G gs 0 0 0 1 k 0 0 40 40 re f",
        ));
        objects.push(obj("<< /Type /ExtGState /ca 0.5 >>"));
        objects
    };
    linear("removal of annotations", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("flattening");
        assert!(!report.dropped_annotations.is_empty());
        let page = doc.page(1).expect("page").expect("the page is readable");
        assert!(page.dict().get(b"Annots").is_none(), "all removed");
    });
}

/// S1 (b): 20 not-printed annotations with a common state dictionary `/AP /N` of `n` streams — the
/// list of appearance streams without repeats by a set, not by a search in a list.
#[test]
fn bomb_appearance_states() {
    const ANNOTATIONS: u32 = 20;
    let build = |n: u32| {
        let states = 5 + ANNOTATIONS;
        let annots: Vec<String> = (0..ANNOTATIONS).map(|i| format!("{} 0 R", 5 + i)).collect();
        let mut objects = single(
            "",
            &format!("/Annots [{}]", annots.join(" ")),
            OPAQUE,
            Vec::new(),
        );
        for _ in 0..ANNOTATIONS {
            objects.push(obj(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /AP << /N {states} 0 R >> >>"
            )));
        }
        let entries: Vec<String> = (0..n)
            .map(|i| format!("/S{i} {} 0 R", states + 1 + i))
            .collect();
        objects.push(obj(&format!("<< {} >>", entries.join(" "))));
        for _ in 0..n {
            objects.push(common::form("<< >>", OPAQUE));
        }
        objects
    };
    linear("appearance states", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("flattening");
        assert!(report.neutralized.is_empty() && report.dropped_annotations.is_empty());
    });
}

/// S1 (v): `n` states with `/Font` — a reference to one array of 5n elements — and `n` forms with
/// `/Group` — a reference to one dictionary of 5n pairs: the first element is taken from the array,
/// `/S` from the dictionary, without a copy of the whole object per place.
#[test]
fn bomb_resolved_font_and_group() {
    let build = |n: u32| {
        let states: Vec<String> = (0..n)
            .map(|i| format!("/G{i} << /Font 5 0 R /LW 1 >>"))
            .collect();
        let forms: Vec<String> = (0..n).map(|i| format!("/F{i} {} 0 R", 8 + i)).collect();
        let mut objects = single(
            "",
            &format!(
                "/Resources << /ExtGState << {} >> /XObject << {} >> >>",
                states.join(" "),
                forms.join(" ")
            ),
            OPAQUE,
            Vec::new(),
        );
        let numbers: Vec<String> = (0..5 * n).map(|i| i.to_string()).collect();
        objects.push(obj(&format!("[6 0 R {}]", numbers.join(" "))));
        objects.push(obj(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        ));
        let pairs: Vec<String> = (0..5 * n).map(|i| format!("/K{i} {i}")).collect();
        objects.push(obj(&format!("<< /S /Transparency {} >>", pairs.join(" "))));
        for _ in 0..n {
            objects.push(ifpdf_cos::testing::stream_object(
                OPAQUE.as_bytes(),
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Group 7 0 R",
            ));
        }
        objects
    };
    linear("ссылки /Font и /Group", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("flattening");
        assert!(!report.neutralized.is_empty());
    });
}

/// `n` fills with a direct shading pattern (the pattern has no number — memory by number does not
/// help), its `/ExtGState` is a reference to a dictionary of n pairs: the transparency judgement
/// reads the keys, the dictionary is not copied.
#[test]
fn bomb_direct_shading_pattern_state() {
    let build = |n: u32| {
        let content = "/Pattern cs /P scn 0 0 10 10 re f\n".repeat(n as usize);
        let mut objects = single(
            "",
            "/Resources << /Pattern << /P << /Type /Pattern /PatternType 2 /Shading << \
             /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << \
             /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >> >> \
             /ExtGState 5 0 R >> >> >>",
            &content,
            Vec::new(),
        );
        let pairs: Vec<String> = (0..n).map(|i| format!("/K{i} {i}")).collect();
        objects.push(obj(&format!("<< /ca 1 {} >>", pairs.join(" "))));
        objects
    };
    linear("direct shading pattern", 3_000, build, |doc| {
        let detection = ifpdf_flatten::detect(doc, 0, &common::limits()).expect("detection");
        assert!(!detection.transparent());
    });
}

/// A page's direct `/Resources` with a direct `/ExtGState` of `n` entries `<< /ca 0.5 >>` — `n`
/// edits of one holder with the path `/Resources /ExtGState /Gi`: intermediate dictionaries are
/// edited in place, without a copy per edit. The time is the CPU time of the test thread ([`cpu`]).
///
#[test]
fn bomb_direct_ext_g_state_entries() {
    let build = |n: u32| {
        let states: Vec<String> = (0..n).map(|i| format!("/G{i} << /ca 0.5 >>")).collect();
        single(
            "",
            &format!("/Resources << /ExtGState << {} >> >>", states.join(" ")),
            OPAQUE,
            Vec::new(),
        )
    };
    linear_by(cpu, "прямой /ExtGState", 1_000, build, |doc| {
        let report = ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("flattening");
        assert!(report.pages.is_empty() && !report.neutralized.is_empty());
        let page = doc.page(1).expect("page").expect("the page is readable");
        let Some(Object::Dict(resources)) = page.dict().get(b"Resources") else {
            panic!("direct /Resources");
        };
        let Some(Object::Dict(states)) = resources.get(b"ExtGState") else {
            panic!("direct /ExtGState");
        };
        assert!(
            states
                .iter()
                .all(|(_, state)| state.as_dict().and_then(|s| s.get(b"ca"))
                    == Some(&Object::Int(1))),
            "all /ca neutralized"
        );
    });
}

/// An indirect `/Annots` of `n` direct annotations `/CA 0.5` and one to remove — the array edits
/// move into the page with the path `/Annots i`: the array is not copied per edit.
///
#[test]
fn bomb_direct_annotations_in_rewritten_annots() {
    let build = |n: u32| {
        let annotation = "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
                          /AP << /N 6 0 R >> >>";
        let annots: Vec<&str> = (0..n).map(|_| annotation).collect();
        single(
            "",
            "/Annots 5 0 R",
            OPAQUE,
            vec![
                obj(&format!("[{} 7 0 R]", annots.join(" "))),
                common::form("<< >>", "0 0 0 1 k 0 0 40 40 re f"),
                obj(
                    "<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 0 /AP << /N 8 0 R >> >>",
                ),
                common::form(
                    "<< /ExtGState << /G 9 0 R >> >>",
                    "/G gs 0 0 0 1 k 0 0 40 40 re f",
                ),
                obj("<< /Type /ExtGState /ca 0.5 >>"),
            ],
        )
    };
    linear(
        "прямые аннотации в косвенном /Annots",
        1_000,
        build,
        |doc| {
            let report =
                ifpdf_flatten::flatten(doc, &params(), &common::limits()).expect("flattening");
            assert_eq!(report.dropped_annotations.len(), 1);
            let page = doc.page(1).expect("page").expect("the page is readable");
            let Some(Object::Array(items)) = page.dict().get(b"Annots") else {
                panic!("direct /Annots");
            };
            assert!(
                items
                    .iter()
                    .all(|item| item.as_dict().and_then(|a| a.get(b"CA")) == Some(&Object::Int(1))),
                "all /CA neutralized, the removable one removed"
            );
        },
    );
}
