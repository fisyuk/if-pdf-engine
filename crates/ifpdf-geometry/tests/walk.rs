//! The walk of a page: each object of page S1 with its kind, inks, optional content and
//! visibility.
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
#[path = "../../ifpdf-content/tests/names/mod.rs"]
mod names;
mod support;

use ifpdf_geometry::{Kind, OcEntry, Options, PageGeometry, Paint};

fn inks(paint: Option<&Paint>) -> Vec<(String, Option<f32>)> {
    paint.map_or_else(Vec::new, |paint| {
        paint
            .inks
            .iter()
            .map(|ink| (String::from_utf8_lossy(&ink.name).into_owned(), ink.tint))
            .collect()
    })
}

fn groups(oc: &[OcEntry]) -> Vec<String> {
    oc.iter()
        .map(|entry| match entry {
            OcEntry::Group { name, .. } => name.to_string(),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn objects_of_page_s1() {
    let doc = support::s1();
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let x = |tint: Option<f32>| vec![(String::from("X"), tint)];
    let y = |tint: Option<f32>| vec![(String::from("Y"), tint)];
    let xy = |a: f32, b: f32| vec![(String::from("X"), Some(a)), (String::from("Y"), Some(b))];
    let off = || vec![String::from("Off")];
    let none = Vec::<String>::new;
    // Kind, fill inks, stroke inks, groups, visible.
    type Row = (
        Kind,
        Vec<(String, Option<f32>)>,
        Vec<(String, Option<f32>)>,
        Vec<String>,
        bool,
    );
    let expected: Vec<Row> = vec![
        (Kind::Path, x(Some(0.5)), vec![], none(), true),
        (Kind::Path, xy(0.625, 0.25), vec![], none(), true),
        (Kind::Path, xy(0.0, 0.75), vec![], none(), true),
        (Kind::Path, x(Some(0.0)), vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Form, vec![], vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Path, x(Some(1.0)), y(Some(1.0)), none(), true),
        (Kind::Path, vec![], x(Some(1.0)), none(), true),
        (Kind::Path, vec![], x(Some(1.0)), none(), true),
        (Kind::Path, x(Some(1.0)), vec![], off(), false),
        (Kind::Form, vec![], vec![], off(), false),
        (Kind::Path, x(Some(1.0)), vec![], off(), false),
        (Kind::Form, vec![], vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], off(), false),
        (Kind::Form, vec![], vec![], off(), false),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Path, x(Some(1.0)), vec![], none(), true),
        (Kind::Text, x(Some(1.0)), vec![], none(), true),
        (Kind::Image, x(None), vec![], none(), true),
        (Kind::Shading, x(None), vec![], none(), true),
        (Kind::Path, y(Some(1.0)), vec![], none(), true),
    ];
    let found: Vec<Row> = geometry
        .objects()
        .iter()
        .map(|object| {
            (
                object.kind,
                inks(object.fill.as_ref()),
                inks(object.stroke.as_ref()),
                groups(&object.oc),
                object.visible,
            )
        })
        .collect();
    for (at, (found, expected)) in found.iter().zip(&expected).enumerate() {
        assert_eq!(found, expected, "object {at}");
    }
    assert_eq!(found.len(), expected.len());
    for (at, object) in geometry.objects().iter().enumerate() {
        assert_eq!(object.index as usize, at);
        assert!(!object.in_glyph);
    }
    // The form's fill and the other forms' objects share the interned lists.
    let objects = geometry.objects();
    assert!(std::sync::Arc::ptr_eq(&objects[13].oc, &objects[15].oc));
}

/// The marked-content stack of the interpreter's depth limit, 100 000 nested `BDC`, is released
/// without recursion, on a small stack.
#[test]
fn a_deep_marked_content_stack_is_released() {
    let mut content = "/OC /Off BDC\n".repeat(100_000);
    content.push_str(&"/CX cs 1 scn 0 0 1 1 re f\n".repeat(1_000));
    let doc = support::with_content(&content);
    let walk = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            let page = doc.page(1).expect("page 1").expect("page");
            let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
            let objects = geometry.objects();
            (objects.len(), objects.first().map(|object| object.oc.len()))
        })
        .expect("a thread");
    assert_eq!(walk.join().expect("no overflow"), (1_000, Some(100_000)));
}

/// A paint does not walk the neutral entries of the stack: 99 999 nested `BMC`, then 10 000
/// paints each in a `BMC` of its own, within 2 s of CPU time in a debug build (a walk of the
/// stack per paint: 5.8 s).
#[test]
fn paints_under_a_deep_neutral_stack() {
    let mut content = "/T BMC\n".repeat(99_999);
    content.push_str("/CX cs 1 scn\n");
    content.push_str(&"/T BMC 0 0 1 1 re f EMC\n".repeat(10_000));
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let start = cpu_time::now();
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let took = cpu_time::now() - start;
    assert_eq!(geometry.objects().len(), 10_000);
    assert!(geometry.objects().iter().all(|object| object.oc.is_empty()));
    assert!(took.as_secs_f64() < 2.0, "the walk took {took:?}");
}

/// The interned membership lists are charged to `Limits::points`, and a run of paints under
/// one stack shares one list.
#[test]
fn membership_lists_are_charged() {
    let nested = "/OC /Off BDC\n".repeat(1_000);
    let mut content = format!("/CX cs 1 scn\n{nested}");
    content.push_str(&"0 0 1 1 re f\n".repeat(100_000));
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let objects = geometry.objects();
    assert_eq!(objects.len(), 100_000);
    let first = &objects[0].oc;
    assert_eq!(first.len(), 1_000);
    assert!(
        objects
            .iter()
            .all(|object| std::sync::Arc::ptr_eq(&object.oc, first))
    );
    // The ink list is interned before the stack grows: only the membership list passes the limit.
    let content = format!("/CX cs 1 scn 0 0 1 1 re f\n{nested}0 0 1 1 re f\n");
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::default();
    options.limits.points = 500;
    let error = PageGeometry::new(&doc, &page, &options).expect_err("over the limit");
    assert_eq!(error.code(), "geometry.limit");
}

/// A `Square` with NoRotate on a page with `/Rotate 90` follows the run's matrix: its 20 × 10
/// bar at `/Rect [5 5 25 15]` turns about the upper-left corner (5, 15) into x 5–15, y 15–35 of
/// default user space; nothing is left out.
#[test]
fn no_rotate_annotation_is_placed() {
    let doc = support::open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Rotate 90 /Contents 4 0 R \
          /Annots [<< /Type /Annot /Subtype /Square /F 20 /Rect [5 5 25 15] /AP << /N 5 0 R >> \
          >>] >>"
            .to_vec(),
        support::stream("", b""),
        support::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 10] /Resources << /Font << /F << /Type \
             /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
            b"0 0 1 rg 0 0 20 10 re f 1 g BT /F 6 Tf 2 2 Td (Up) Tj ET",
        ),
    ]);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let bar = geometry
        .objects()
        .iter()
        .find(|object| object.kind == Kind::Path)
        .expect("the bar");
    let want = [5.0, 15.0, 15.0, 35.0];
    assert!(
        bar.bounds
            .iter()
            .zip(want)
            .all(|(got, want)| (got - want).abs() < 1e-6),
        "{:?}",
        bar.bounds
    );
    let left_out: Vec<_> = geometry
        .warnings()
        .iter()
        .filter(|warning| warning.text.contains("left out"))
        .collect();
    assert!(left_out.is_empty(), "{left_out:?}");
}

/// The objects of `content` on the page of `support::with_content`, and the pixels its render
/// paints in the plate `X` at 72 ppi (0 for a page the render refuses).
fn walked_and_painted(content: &str) -> (PageGeometry, usize) {
    let doc = support::with_content(content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    // A page the render refuses paints nothing.
    let Ok(rendered) = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)) else {
        return (geometry, 0);
    };
    let painted = rendered
        .plates
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == b"X")
        .map_or(0, |plane| match &plane.samples {
            ifpdf_render::Samples::U8(v) => v.iter().filter(|v| **v > 0).count(),
            ifpdf_render::Samples::U16(v) => v.iter().filter(|v| **v > 0).count(),
        });
    (geometry, painted)
}

/// Text filled under a text clip of the same glyphs at the same places gets the box of its glyphs
/// within the clip, and its edges. The relation: its bounds lie within those of the same show
/// filled without a clip (the box of the clip glyphs), and are not the empty box `[inf, inf, -inf,
/// -inf]`, which a containment check alone would pass. A variant whose render paints nothing has
/// no defect (D7): there the walk gives no filled show or an empty box. The implicit form (`7 Tr …
/// Tj 0 Tr … Tj` in one `BT`) is not here: the render refuses that page, which leaves nothing to
/// agree with (U1).
#[test]
fn text_under_its_own_text_clip() {
    let place = "/CX cs 1 scn 1 0 0 1 100 100 cm";
    let (alone, _) = walked_and_painted(&format!("q {place} BT /F 48 Tf (HI) Tj ET Q"));
    let clip = alone.objects().first().expect("the show alone").bounds;
    // `Tr` is a parameter of the graphics state: set inside the second `BT`, it changes 7 to 0
    // there, which the interpreter reads as an implicit `ET` with no glyph, a clip of nothing.
    //
    for (name, content) in [
        (
            "standard",
            format!("q {place} BT /F 48 Tf 7 Tr (HI) Tj ET 0 Tr BT /F 48 Tf (HI) Tj ET Q"),
        ),
        (
            "Tr inside the second BT",
            format!("q {place} BT /F 48 Tf 7 Tr (HI) Tj ET BT /F 48 Tf 0 Tr (HI) Tj ET Q"),
        ),
    ] {
        let (geometry, painted) = walked_and_painted(&content);
        let text = geometry
            .objects()
            .iter()
            .find(|object| object.kind == Kind::Text);
        if painted == 0 {
            // The clip of nothing: the walk agrees with the render, no filled show or an empty box.
            let b = text.map_or([f64::INFINITY, 0.0, f64::NEG_INFINITY, 0.0], |t| t.bounds);
            assert!(
                !(b[0] < b[2] && b[1] < b[3]),
                "{name}: {b:?}, the render paints nothing"
            );
            continue;
        }
        let text = text.unwrap_or_else(|| panic!("{name}: the filled show"));
        let b = text.bounds;
        assert!(b[0] < b[2] && b[1] < b[3], "{name}: empty bounds {b:?}");
        let slack = 1e-9;
        assert!(
            b[0] >= clip[0] - slack
                && b[1] >= clip[1] - slack
                && b[2] <= clip[2] + slack
                && b[3] <= clip[3] + slack,
            "{name}: {b:?} outside the clip glyphs' box {clip:?}"
        );
        let mut hits = 0;
        geometry
            .edges(&ifpdf_geometry::Query::default(), &mut |hit| {
                if hit.object.index == text.index && !hit.edges.is_empty() {
                    hits += 1;
                }
                ifpdf_geometry::Flow::Continue
            })
            .expect("an edges query");
        assert!(hits > 0, "{name}: no edges");
    }
}

/// Text in a font with an unknown `/Encoding` name, which the render draws in a stand-in, has the
/// bounds of the page whose `Tf` name is found nowhere. Catches the walk leaving the show out.
///
#[test]
fn text_of_an_unknown_cmap_has_the_bounds_of_its_stand_in() {
    let bounds = |name: &str| {
        let doc = support::open(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << \
              /Font << /U << /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding /Foo-H \
              /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTest \
              /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >> >> \
              >> >>"
                .to_vec(),
            support::stream(
                "",
                format!("BT /{name} 48 Tf 20 20 Td (HI) Tj ET").as_bytes(),
            ),
        ]);
        let page = doc.page(1).expect("page 1").expect("page");
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let text = geometry.objects().iter().find(|o| o.kind == Kind::Text);
        text.unwrap_or_else(|| panic!("{name}: the show")).bounds
    };
    let unknown = bounds("U");
    assert!(unknown[0] < unknown[2] && unknown[1] < unknown[3]);
    assert_eq!(unknown, bounds("Nope"));
}

/// The text of a `FreeText` without `/AP` has the box of the same text in the page content whose
/// baseline is the height of "Hy" below the top line (398).
#[test]
fn own_text_has_the_bounds_of_page_text() {
    let bounds = |annot: &str, content: &str| {
        let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
        let doc = support::open(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 900 400] /Contents 4 0 R /Resources \
                 << /Font << /F {font} >> >> {annot} >>"
            )
            .into_bytes(),
            support::stream("", content.as_bytes()),
        ]);
        let page = doc.page(1).expect("page 1").expect("page");
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let text = geometry.objects().iter().find(|o| o.kind == Kind::Text);
        text.unwrap_or_else(|| panic!("{annot}: the show")).bounds
    };
    for da in ["/F 12 Tf", "/F 97 Tf 400 Tz"] {
        let page = |y: f64| bounds("", &format!("BT {da} 2 {y} Td (Hy) Tj ET"));
        let [_, bottom, _, top] = page(0.0);
        let own = bounds(
            &format!(
                "/Annots [<< /Type /Annot /Subtype /FreeText /Rect [0 0 900 400] /F 4 /DA ({da}) \
                 /Contents (Hy) /Border [0 0 0] >>]"
            ),
            "",
        );
        let twin = page(398.0 - (top - bottom));
        for (own, twin) in own.iter().zip(twin) {
            assert!((own - twin).abs() < 0.01, "{da}: {own}, {twin}");
        }
    }
}

/// An entry names the groups the model reads (ISO 32000-2 8.11.2.2), the last two operands of
/// `BDC` carry it, and the reading of the memberships is bounded.
#[test]
fn membership_entries() {
    // 5 and 6: the groups `Off` and `On`; 7 and 8: the OCMDs `/A` and `/B`; from 10 on the OCMDs
    // `/S0` to `/S9` on the array 9.
    let shared: String = (0..10)
        .map(|at| format!("/S{at} {} 0 R ", 10 + at))
        .collect();
    let open = |content: &str| {
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R] \
               /D << /OFF [5 0 R] >> >> >>"
                .to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
                 /Resources << /Properties << /A 7 0 R /B 8 0 R {shared} >> >> >>"
            )
            .into_bytes(),
            support::stream("", content.as_bytes()),
            b"<< /Type /OCG /Name (Off) >>".to_vec(),
            b"<< /Type /OCG /Name (On) >>".to_vec(),
            b"<< /Type /OCMD /OCGs 20 0 R >>".to_vec(),
            b"<< /Type /OCMD /OCGs [5 0 R] /VE [/And 6 0 R] >>".to_vec(),
            format!("[{}]", "6 0 R ".repeat(1_000)).into_bytes(),
        ];
        objects.extend((0..10).map(|_| b"<< /Type /OCMD /OCGs 9 0 R >>".to_vec()));
        objects.push(b"[5 0 R 6 0 R]".to_vec());
        support::open(&objects)
    };
    let walk = |content: &str, options: &Options| {
        let doc = open(content);
        let page = doc.page(1).expect("page 1").expect("page");
        PageGeometry::new(&doc, &page, options)
    };
    let geometry = walk(
        "/OC /A BDC 0 0 1 1 re f EMC /OC /B BDC 0 0 1 1 re f EMC /Foo /OC /B BDC 0 0 1 1 re f EMC",
        &Options::default(),
    )
    .expect("a walk");
    let (off, on) = (([5, 0], "Off".to_owned()), ([6, 0], "On".to_owned()));
    let membership = |object: u32, named: &[&([u32; 2], String)]| {
        let groups: Vec<_> = named.iter().map(|&group| group.clone()).collect();
        format!("{:?}", (Some([object, 0]), groups))
    };
    let found: Vec<_> = geometry
        .objects()
        .iter()
        .map(|object| match &object.oc[..] {
            [OcEntry::Membership { object: at, groups }] => {
                (format!("{:?}", (at, groups)), object.visible)
            }
            other => panic!("{other:?}"),
        })
        .collect();
    let expression = (membership(8, &[&on]), true);
    assert_eq!(
        found,
        [
            (membership(7, &[&off, &on]), true),
            expression.clone(),
            expression
        ]
    );
    // The interpreter reads the shared array once, the walk for every membership.
    let content: String = (0..10)
        .map(|at| format!("/OC /S{at} BDC 0 0 1 1 re f EMC "))
        .collect();
    let mut options = Options::default();
    options.limits.content.items = 5_000;
    let error = walk(&content, &options).expect_err("over the limit");
    assert_eq!(error.code(), "geometry.limit");
    assert!(error.to_string().contains("optional content"), "{error}");
}

/// Paints left out by name give no object, a clipping path among them still clips, and one of two
/// places of a form goes alone.
#[test]
fn left_out_paints_give_no_object() {
    let doc = support::with_content(
        "/CX cs 1 scn 10 10 20 20 re f q 100 100 30 30 re W f 90 90 100 100 re f Q \
         /Fm Do q 1 0 0 1 200 0 cm /Fm Do Q",
    );
    let page = doc.page(1).expect("page 1").expect("page");
    let walk = |names: &[ifpdf_content::PaintName]| {
        let mut options = Options::default();
        options.left_out = names.iter().cloned().collect();
        let geometry = PageGeometry::new(&doc, &page, &options).expect("a walk");
        let objects = geometry.objects().iter();
        objects
            .map(|object| (object.kind, object.bounds))
            .collect::<Vec<_>>()
    };
    let names = names::Names::of(&doc);
    let all = walk(&[]);
    let kinds: Vec<Kind> = all.iter().map(|(kind, _)| *kind).collect();
    use Kind::{Form, Path};
    assert_eq!(kinds, [Path, Path, Path, Form, Path, Form, Path]);
    assert_eq!(names.len(), all.len(), "a name for each object");
    assert_eq!(all[2].1, [100.0, 100.0, 130.0, 130.0], "cut by the clip");
    // The first path, the path that clips, and the second place of the form with its content.
    let some = [names[0].clone(), names[1].clone(), names[5].clone()];
    assert_eq!(walk(&some), all[2..5]);
    // The path inside the second place alone: the form itself stays.
    assert_eq!(walk(&names[6..]), all[..6]);
}

/// A Type 3 glyph shown in the rendering modes 3 and 7 is not rendered (ISO 32000-2, 9.3.6):
/// the paints of its procedure are no objects, in the walk of `new` as in any other.
#[test]
fn hidden_type_3_glyphs_give_no_object() {
    let shows: String = [(0, 20), (3, 120), (7, 220)]
        .map(|(mode, x)| format!("BT {mode} Tr /F 40 Tf {x} 30 Td (b) Tj ET\n"))
        .concat();
    let doc = support::open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Contents 4 0 R /Resources << \
          /Font << /F << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /b 5 0 R >> /Encoding << /Type /Encoding \
          /Differences [98 /b] >> /FirstChar 98 /LastChar 98 /Widths [1000] /Resources << >> >> \
          >> >> >>"
            .to_vec(),
        support::stream("", shows.as_bytes()),
        support::stream("", b"1000 0 d0 200 200 300 300 re f"),
    ]);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let objects = geometry.objects();
    assert_eq!(objects.len(), 1, "{objects:?}");
    // The square of the glyph of mode 0: 200 to 500 thousandths of 40 pt from (20, 30).
    let near = objects[0]
        .bounds
        .iter()
        .zip([28.0, 38.0, 40.0, 50.0])
        .all(|(found, wanted)| (found - wanted).abs() < 1e-3);
    assert!(objects[0].in_glyph && near, "{objects:?}");
}
