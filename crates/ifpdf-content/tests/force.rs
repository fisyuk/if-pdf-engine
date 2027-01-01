//! `Force`: what a run with a forced rule gives its sink is what the twin page gives — the page
//! without the operators of the dropped kind, without the overprint keys, without transparency.
//! The events are compared as a trace: every paint with the state it paints in, and every scope
//! with its group.
mod common;

use std::collections::BTreeSet;

use common::{Page, form, open, stream};
use ifpdf_content::{
    Clip, Feature, Flow, Force, Interpreter, Operator, Options, Outcome, Paint, PaintKind,
    PaintName, PaintNames, Pos, Scope, Sink, Span,
};
use ifpdf_model::ObjId;

/// The trace of a run: paints and scopes.
#[derive(Default)]
struct Trace {
    lines: Vec<String>,
}

fn clip_of(clip: &Clip) -> String {
    match clip {
        Clip::Page => "page".to_string(),
        Clip::Path { parent, .. } => format!("{}>path", clip_of(parent)),
        Clip::Text { parent, glyphs, .. } => format!("{}>text({})", clip_of(parent), glyphs.len()),
    }
}

fn group_of(group: Option<&ifpdf_content::Group>) -> &'static str {
    match group {
        Some(group) if group.transparency => "transparency group",
        Some(_) => "group",
        None => "no group",
    }
}

fn scope_of(scope: &Scope<'_>) -> String {
    match scope {
        Scope::Page { group } => format!("page, {}", group_of(*group)),
        Scope::Form { group, .. } => format!("form, {}", group_of(*group)),
        Scope::Pattern { .. } => "pattern".to_string(),
        Scope::Glyph { .. } => "glyph".to_string(),
        Scope::SoftMask { .. } => "mask".to_string(),
        Scope::Annotation { .. } => "annotation".to_string(),
    }
}

/// A paint with the state it paints in.
fn line_of(paint: &Paint<'_>) -> String {
    let state = paint.state;
    let kind = match &paint.kind {
        PaintKind::Path {
            fill, stroke, clip, ..
        } => format!(
            "path fill {} stroke {stroke} clip {}",
            fill.is_some(),
            clip.is_some()
        ),
        PaintKind::Text { glyphs, .. } => {
            format!("text of {} in Tr {}", glyphs.len(), state.text.render)
        }
        PaintKind::Image(image) => format!(
            "image stencil {} soft {}",
            image.masks.stencil, image.masks.soft
        ),
        PaintKind::Shading { .. } => "shading".to_string(),
    };
    format!(
        "{kind}; overprint {:?}; alpha {:?}; blend {:?}; mask {}; width {}; clip {}",
        state.overprint,
        state.alpha,
        state.blend,
        state.soft_mask.is_some(),
        state.line.width,
        clip_of(&state.clip),
    )
}

impl Sink for Trace {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.lines.push(line_of(paint));
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.lines.push(format!("enter {}", scope_of(scope)));
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.lines.push(format!("leave {}", scope_of(scope)));
    }
}

fn run(page: &Page, force: Force) -> (Vec<String>, Outcome) {
    let doc = open(&page.bytes());
    let mut interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    interpreter.set_force(force);
    let first = doc.page(1).unwrap().unwrap();
    let mut trace = Trace::default();
    let outcome = interpreter.run(&first, &mut trace).unwrap();
    (trace.lines, outcome)
}

fn trace(page: &Page, force: Force) -> Vec<String> {
    run(page, force).0
}

fn plain(page: &Page) -> Vec<String> {
    trace(page, Force::default())
}

const VECTOR: Force = Force {
    drop_vector: true,
    drop_image: false,
    drop_text: false,
    overprint_off: false,
    opaque: false,
};
const IMAGE: Force = Force {
    drop_image: true,
    drop_vector: false,
    ..VECTOR
};
const TEXT: Force = Force {
    drop_text: true,
    drop_vector: false,
    ..VECTOR
};

const FONT: &str = "/F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 73 \
                    /LastChar 73 /Widths [278] >>";
/// Type 3 fonts: `/F3` — the glyph is a fill (object 5), `/F4` — a stencil mask (6).
const TYPE3: &str = "/F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix \
                     [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding \
                     /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> \
                     /F4 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix \
                     [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding \
                     /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >>";
const IMAGE_XOBJECT: &[u8] =
    b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8";
const INLINE: &str = "q 10 0 0 10 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q";
const STENCIL: &str = "q 10 0 0 10 0 0 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q";

/// Operators of the four kinds, `parts` in this order: text, fill, image XObject,
/// inline image, stencil mask, shading, stroke, `B`, Type 3 text (fill), Type 3 text
/// (stencil mask). A part left out is replaced by nothing.
fn kinds(skip: &[usize]) -> Page {
    let parts = [
        "BT /F1 20 Tf 1 0 0 1 5 5 Tm (I) Tj ET".to_string(),
        "10 10 20 20 re f".to_string(),
        "q 10 0 0 10 40 40 cm /Im0 Do Q".to_string(),
        INLINE.to_string(),
        STENCIL.to_string(),
        "/Sh0 sh".to_string(),
        "10 50 m 60 50 l S".to_string(),
        "50 50 20 20 re B".to_string(),
        "BT /F3 20 Tf 1 0 0 1 5 60 Tm (a) Tj ET".to_string(),
        "BT /F4 20 Tf 1 0 0 1 5 80 Tm (a) Tj ET".to_string(),
    ];
    // The colour and the line width are set for every variant of the page.
    let content: Vec<String> = std::iter::once("0.1 0.9 0.2 rg 3 w".to_string())
        .chain(
            parts
                .iter()
                .enumerate()
                .filter(|(index, _)| !skip.contains(index))
                .map(|(_, part)| part.clone()),
        )
        .collect();
    let resources = format!(
        "<< /Font << {FONT} {TYPE3} >> /XObject << /Im0 7 0 R >> /Shading << /Sh0 << \
         /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 \
         /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>"
    );
    Page::new(content.join("\n").as_bytes(), resources.as_bytes())
        .obj(5, &stream(b"", b"1000 0 d0 0 0 1000 1000 re f"))
        .obj(
            6,
            &stream(
                b"",
                b"1000 0 d0 q 1000 0 0 1000 0 0 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q",
            ),
        )
        .obj(7, &stream(IMAGE_XOBJECT, b"\x1a\xe6\x33"))
}

/// The lines of `all` that paint, without the scopes.
fn paints(all: &[String]) -> Vec<&String> {
    all.iter()
        .filter(|line| !line.starts_with("enter") && !line.starts_with("leave"))
        .collect()
}

/// `drop_image`: images, inline images and stencil masks are gone — on the page and
/// inside a Type 3 glyph procedure; everything else is as on the page without them.
#[test]
fn drop_image_equals_the_page_without_images() {
    let with = trace(&kinds(&[]), IMAGE);
    assert_eq!(
        with.iter().filter(|line| line.starts_with("image")).count(),
        0
    );
    // The twin: no image operators on the page; the Type 3 text of `/F4` still enters
    // its glyph, which paints nothing.
    let mut twin = plain(&kinds(&[2, 3, 4]));
    twin.retain(|line| !line.starts_with("image"));
    assert_eq!(with, twin);
    assert_ne!(with, plain(&kinds(&[])));
}

/// `drop_vector`: fills, strokes, `B`, `sh` and the fill of a Type 3 glyph are gone.
#[test]
fn drop_vector_equals_the_page_without_paths() {
    let with = trace(&kinds(&[]), VECTOR);
    let mut twin = plain(&kinds(&[1, 5, 6, 7]));
    // The fill inside the glyph of `/F3`.
    twin.retain(|line| !line.starts_with("path"));
    assert_eq!(with, twin);
    assert!(with.iter().any(|line| line.starts_with("text")));
    assert!(with.iter().any(|line| line.starts_with("image")));
}

/// `drop_text`: no glyph is painted and no Type 3 procedure runs.
#[test]
fn drop_text_equals_the_page_without_text() {
    let with = trace(&kinds(&[]), TEXT);
    assert_eq!(with, plain(&kinds(&[0, 8, 9])));
    assert!(!with.iter().any(|line| line.contains("glyph")));
}

/// The clip of a path stays under `drop_vector`: `W f` is `W n`.
#[test]
fn drop_vector_keeps_the_path_clip() {
    let resources = b"<< >>";
    let page = |paint: &str| {
        let content = format!("q 4 15 20 70 re W {paint} {INLINE} Q {INLINE}");
        Page::new(content.as_bytes(), resources)
    };
    let with = trace(&page("f"), VECTOR);
    assert_eq!(with, plain(&page("n")));
    let images: Vec<_> = with.iter().filter(|l| l.starts_with("image")).collect();
    assert!(images[0].ends_with("clip page>path"), "{}", images[0]);
    assert!(images[1].ends_with("clip page"), "{}", images[1]);
}

/// Text shown with a stroke is vector for `drop_vector`: `Tr` 1 and 2 paint nothing,
/// `Tr` 5 and 6 paint nothing and keep their clip (gs: measure p3_step0); filled text
/// (`Tr` 0, 4) stays. `drop_text` leaves an empty clip where a glyph was shown in a
/// clipping mode, and no clip where none was.
#[test]
fn text_modes_and_clips() {
    let resources = format!("<< /Font << {FONT} >> >>");
    let page = |tr: u8, shown: &str| {
        let content = format!("q BT /F1 20 Tf {tr} Tr 1 0 0 1 5 5 Tm {shown} ET {INLINE} Q");
        Page::new(content.as_bytes(), resources.as_bytes())
    };
    let show = "(I) Tj";
    for tr in 0..8u8 {
        let base = plain(&page(tr, show));
        let vector = trace(&page(tr, show), VECTOR);
        if matches!(tr, 1 | 2 | 5 | 6) {
            let image: Vec<_> = paints(&vector);
            assert_eq!(image.len(), 1, "Tr {tr}: only the image paints");
            // The image is painted under the clip the text leaves without the key.
            assert_eq!(Some(image[0]), paints(&base).last().copied(), "Tr {tr}");
            assert_eq!(image[0].ends_with("clip page>text(1)"), tr >= 4, "Tr {tr}");
        } else {
            assert_eq!(vector, base, "Tr {tr}");
        }

        let text = trace(&page(tr, show), TEXT);
        let image = paints(&text);
        assert_eq!(image.len(), 1, "Tr {tr}: only the image paints");
        let want = if tr >= 4 {
            "clip page>text(0)"
        } else {
            "clip page"
        };
        assert!(image[0].ends_with(want), "Tr {tr}: {}", image[0]);
        // No glyph shown: no clip, as without the key (ISO 32000-2 §9.3.6).
        assert_eq!(trace(&page(tr, ""), TEXT), plain(&page(tr, "")), "Tr {tr}");
    }
}

/// Inside a tiling pattern cell nothing is dropped; the operator painted with the
/// pattern goes by its own kind and then runs no cell.
#[test]
fn tiling_cell_is_not_filtered() {
    let cell = |body: &[u8]| {
        stream(
            b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
              /YStep 10 /Resources << >>",
            body,
        )
    };
    let resources = format!("<< /Font << {FONT} >> /Pattern << /P0 8 0 R /P1 9 0 R >> >>");
    let page = |content: &str| {
        Page::new(content.as_bytes(), resources.as_bytes())
            .obj(8, &cell(b"0.1 0.9 0.2 rg 0 0 10 10 re f"))
            .obj(9, &cell(INLINE.as_bytes()))
    };
    let fills = page("/Pattern cs /P0 scn 10 10 20 20 re f /P1 scn 40 10 20 20 re f");
    let base = plain(&fills);
    assert!(base.iter().any(|line| line == "enter pattern"));
    // The cells keep their fill and their image under the keys of the other kinds.
    assert_eq!(trace(&fills, IMAGE), base);
    assert_eq!(trace(&fills, TEXT), base);
    // The fill painted with the pattern is vector: nothing is left, no cell runs.
    assert_eq!(trace(&fills, VECTOR), plain(&page("/Pattern cs /P0 scn")));

    let text = page("/Pattern cs /P0 scn BT /F1 20 Tf 1 0 0 1 5 5 Tm (I) Tj ET");
    let base = plain(&text);
    assert!(base.iter().any(|line| line == "enter pattern"));
    // Filled text with a pattern: the fill inside its cell stays under `drop_vector`.
    assert_eq!(trace(&text, VECTOR), base);
    assert_eq!(trace(&text, TEXT), plain(&page("/Pattern cs /P0 scn")));
}

/// The keys act inside a form and inside a soft mask group.
#[test]
fn drops_act_in_forms_and_mask_groups() {
    let page = |body: &str| {
        let resources =
            b"<< /XObject << /Fm0 8 0 R >> /ExtGState << /GS0 << /SMask << /Type /Mask \
                          /S /Luminosity /G 9 0 R >> >> >> >>";
        let group = b" /Group << /S /Transparency /CS /DeviceGray >>";
        Page::new(b"/Fm0 Do /GS0 gs 0 0 5 5 re f", resources)
            .obj(8, &form(body.as_bytes(), Some(b"<< >>"), b""))
            .obj(9, &form(body.as_bytes(), Some(b"<< >>"), group))
    };
    let both = format!("0.5 g 0 0 50 50 re f {INLINE}");
    let mut twin = plain(&page(INLINE));
    // The fill of the page itself.
    twin.retain(|line| !line.starts_with("path"));
    assert_eq!(trace(&page(&both), VECTOR), twin);
    assert_eq!(
        trace(&page(&both), IMAGE),
        plain(&page("0.5 g 0 0 50 50 re f"))
    );
}

const OVER: Force = Force {
    overprint_off: true,
    drop_vector: false,
    ..VECTOR
};
const OPAQUE: Force = Force {
    opaque: true,
    drop_vector: false,
    ..VECTOR
};

/// `overprint_off`: `/OP`, `/op`, `/OPM` are not applied, the other keys of the same
/// ExtGState are; the counting passes follow.
#[test]
fn overprint_off_equals_the_page_without_overprint_keys() {
    let page = |keys: &str| {
        let resources = format!("<< /ExtGState << /GS0 << {keys} /LW 3 >> >> >>");
        Page::new(
            b"/GS0 gs 0 0 0 1 k 10 10 20 20 re f 0 0 0 1 K 10 50 m 60 50 l S",
            resources.as_bytes(),
        )
    };
    let keyed = page("/OP true /op true /OPM 1");
    let (with, outcome) = run(&keyed, OVER);
    assert_eq!(with, plain(&page("")));
    assert_ne!(with, plain(&keyed));
    assert!(paints(&with).iter().all(|line| line.contains("width 3")));
    assert!(!outcome.features.contains(&Feature::Overprint));
    // Each key alone.
    for keys in ["/OP true", "/op true", "/OPM 1", "/OP true /OPM 1"] {
        assert_eq!(trace(&page(keys), OVER), plain(&page("")), "{keys}");
    }
    assert!(!counted(&keyed, OVER).features.contains(&Feature::Overprint));
    assert!(
        counted(&keyed, Force::default())
            .features
            .contains(&Feature::Overprint)
    );
}

/// `Interpreter::inks` of the page under `force`.
fn counted(page: &Page, force: Force) -> Outcome {
    let doc = open(&page.bytes());
    let mut interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    interpreter.set_force(force);
    let first = doc.page(1).unwrap().unwrap();
    interpreter.inks(&first).unwrap()
}

/// A page with every kind of transparency `opaque` takes away: ExtGState `/CA`, `/ca`,
/// `/BM`, `/SMask`, an image with `/SMask`, a form with `/Group`, the page `/Group`.
/// `on` — the page has them; the twin has none.
fn transparent(on: bool) -> Page {
    let keys = if on {
        "/CA 0.5 /ca 0.5 /BM /Multiply /SMask << /Type /Mask /S /Luminosity /G 9 0 R >>"
    } else {
        ""
    };
    let resources = format!(
        "<< /ExtGState << /GS0 << {keys} /LW 3 >> /GS1 << {} >> >> /XObject << /Fm0 8 0 R /Im0 7 0 R >> >>",
        if on { "/SMask /None /ca 1" } else { "" }
    );
    let group: &[u8] = if on {
        b" /Group << /S /Transparency /CS /DeviceCMYK >>"
    } else {
        b""
    };
    let mut image = IMAGE_XOBJECT.to_vec();
    if on {
        image.extend_from_slice(b" /SMask 10 0 R");
    }
    let page_group: &[u8] = if on {
        b" /Group << /S /Transparency /CS /DeviceCMYK >>"
    } else {
        b""
    };
    Page::new(
        b"/GS0 gs 0 0 0 1 k 10 10 20 20 re f 10 50 m 60 50 l S /Fm0 Do \
          q 10 0 0 10 40 40 cm /Im0 Do Q /GS1 gs 0 0 5 5 re f",
        resources.as_bytes(),
    )
    .obj(7, &stream(&image, b"\x1a\xe6\x33"))
    .obj(8, &form(b"0.5 g 0 0 50 50 re f", Some(b"<< >>"), group))
    .obj(
        9,
        &form(
            b"0.5 g 0 0 100 100 re f",
            Some(b"<< >>"),
            b" /Group << /S /Transparency /CS /DeviceGray >>",
        ),
    )
    .obj(
        10,
        &stream(
            b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
              /BitsPerComponent 8",
            b"\x80",
        ),
    )
    .page_extra(page_group)
}

const TRANSPARENCY: [Feature; 5] = [
    Feature::ConstantAlpha,
    Feature::BlendMode,
    Feature::FormGroup,
    Feature::PageGroup,
    Feature::ImageSoftMask,
];

/// `opaque`: the page is its twin without transparency; the other keys of the
/// ExtGState apply; no feature of transparency is announced, in the run and in the
/// counting passes.
#[test]
fn opaque_equals_the_page_without_transparency() {
    let (with, outcome) = run(&transparent(true), OPAQUE);
    assert_eq!(with, plain(&transparent(false)));
    let base = plain(&transparent(true));
    assert_ne!(with, base);
    assert!(base.iter().any(|line| line == "enter mask"));
    assert!(
        base.iter()
            .any(|line| line == "enter form, transparency group")
    );
    assert!(base.iter().any(|line| line.contains("soft true")));
    assert!(with.iter().any(|line| line.contains("width 3")));
    let seen = |outcome: &Outcome| -> Vec<Feature> {
        TRANSPARENCY
            .into_iter()
            .filter(|feature| outcome.features.contains(feature))
            .collect()
    };
    assert_eq!(seen(&outcome), []);
    assert_eq!(seen(&counted(&transparent(true), OPAQUE)), []);
    assert_eq!(
        seen(&counted(&transparent(true), Force::default())),
        TRANSPARENCY
    );
}

/// `opaque`: `/CA`, `/ca`, `/BM` of an annotation are not applied — the annotation is
/// its twin without them and the feature of the mode is not announced. Without `opaque` it is
/// announced for `/BM` alone: ISO 32000-2 Table 166 gives `/CA` and `/ca` no use beside an
/// appearance stream.
#[test]
fn opaque_annotation_equals_its_twin() {
    let page = |keys: &str| {
        let annotation = format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 {keys} /AP << /N 12 0 R >> >>"
        );
        Page::new(b"0 0 5 5 re f", b"<< >>")
            .obj(11, annotation.as_bytes())
            .obj(12, &form(b"0.5 g 0 0 50 50 re f", Some(b"<< >>"), b""))
            .page_extra(b" /Annots [11 0 R]")
            .catalog_extra(b" /Version /2.0")
    };
    for keys in ["/CA 0.5", "/ca 0.5", "/BM /Multiply"] {
        let keyed = page(keys);
        let (with, outcome) = run(&keyed, OPAQUE);
        assert_eq!(with, plain(&page("")), "{keys}");
        assert!(with.iter().any(|line| line == "enter annotation"), "{keys}");
        assert!(
            !outcome.features.contains(&Feature::AnnotationOpacity),
            "{keys}"
        );
        let counted_with = counted(&keyed, OPAQUE);
        assert!(
            !counted_with.features.contains(&Feature::AnnotationOpacity),
            "{keys}"
        );
        let base = counted(&keyed, Force::default());
        assert_eq!(
            base.features.contains(&Feature::AnnotationOpacity),
            keys.starts_with("/BM"),
            "{keys}"
        );
    }
}

/// The features that compose a page where gs finds no sign: a state with `/ca`, an image with
/// `/SMask` and a form group with `/I true` or `/K true` announce one in an annotation's appearance
/// and another elsewhere, none of them under `opaque` or in a layer that is off; a plain group
/// announces none. Catches a feature of what is not drawn, one under `opaque`, one of the wrong
/// place, and one of a plain group: the raster of each is the same.
#[test]
fn features_that_compose_the_page() {
    const NEW: [Feature; 2] = [Feature::AnnotationComposes, Feature::ContentComposes];
    let objects = "/XObject << /I 13 0 R /F 15 0 R /K 16 0 R >> /Properties << /L 20 0 R >> \
                   /ExtGState << /G << /ca 0.5 >> >>";
    let page = |content: &[u8], view: &[u8], group: &str| {
        let resources = format!("<< {objects} >>");
        let knockout = b" /Group << /S /Transparency /K true >>";
        Page::new(content, resources.as_bytes())
            .obj(
                11,
                b"<< /Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP << /N 12 0 R >> >>",
            )
            .obj(
                12,
                &form(view, Some(resources.as_bytes()), group.as_bytes()),
            )
            .obj(
                13,
                &stream(
                    b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                      /BitsPerComponent 8 /SMask 14 0 R",
                    b"\x40",
                ),
            )
            .obj(
                14,
                &stream(
                    b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                      /BitsPerComponent 8",
                    b"\x80",
                ),
            )
            .obj(
                15,
                &form(b"0 0 9 9 re f", None, b" /Group << /S /Transparency >>"),
            )
            .obj(16, &form(b"0 0 9 9 re f", None, knockout))
            .obj(20, b"<< /Type /OCG /Name (L) >>")
            .page_extra(b" /Annots [11 0 R]")
            .catalog_extra(b" /OCProperties << /OCGs [20 0 R] /D << /OFF [20 0 R] >> >>")
    };
    let own = " /Group << /S /Transparency /I true >>";
    let mut rows = vec![("own group /I", page(b"", b"", own), Some(NEW[0]))];
    for (name, content, composes) in [
        (
            "an off layer",
            &b"/OC /L BDC /I Do /F Do /K Do EMC"[..],
            false,
        ),
        ("a plain group", b"/F Do", false),
        ("a knockout group", b"/K Do", true),
        ("an image with /SMask", b"/I Do", true),
        ("a state with /ca", b"/G gs 0 0 9 9 re f", true),
    ] {
        rows.push((name, page(content, b"", ""), composes.then_some(NEW[1])));
        rows.push((name, page(b"", content, ""), composes.then_some(NEW[0])));
    }
    for (name, page, expected) in rows {
        let seen = |force| -> Vec<Feature> {
            let outcome = counted(&page, force);
            let new = NEW.into_iter();
            new.filter(|feature| outcome.features.contains(feature))
                .collect()
        };
        assert_eq!(seen(Force::default()), Vec::from_iter(expected), "{name}");
        assert_eq!(seen(OPAQUE), [], "{name}: opaque");
    }
}

/// Overprint is unchanged by `opaque`, transparency by `overprint_off`.
#[test]
fn opaque_and_overprint_off_are_independent() {
    let resources = b"<< /ExtGState << /GS0 << /OP true /op true /OPM 1 /ca 0.5 >> >> >>";
    let page = Page::new(b"/GS0 gs 0 0 0 1 k 10 10 20 20 re f", resources);
    let opaque = trace(&page, OPAQUE);
    assert!(
        opaque[1].contains("fill: true, stroke: true, mode: 1"),
        "{}",
        opaque[1]
    );
    assert!(opaque[1].contains("fill: 1.0"), "{}", opaque[1]);
    let over = trace(&page, OVER);
    assert!(
        over[1].contains("fill: false, stroke: false, mode: 0"),
        "{}",
        over[1]
    );
    assert!(over[1].contains("fill: 0.5"), "{}", over[1]);
}

/// The counting passes ignore the three `drop_*`: the inks and features of dropped
/// objects stay, and a census sink sees every paint.
#[test]
fn counting_passes_drop_nothing() {
    let page = kinds(&[]);
    let all = Force {
        drop_vector: true,
        drop_image: true,
        drop_text: true,
        overprint_off: false,
        opaque: false,
    };
    let base = counted(&page, Force::default());
    let with = counted(&page, all);
    assert_eq!(with.features, base.features);
    assert_eq!(format!("{:?}", with.inks), format!("{:?}", base.inks));

    let census = |force: Force| {
        let doc = open(&page.bytes());
        let mut interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
        interpreter.set_force(force);
        let first = doc.page(1).unwrap().unwrap();
        let mut trace = Trace::default();
        interpreter.census(&first, &mut trace).unwrap();
        trace.lines
    };
    assert_eq!(census(all), census(Force::default()));
    // The run itself paints nothing under the three keys.
    assert_eq!(paints(&trace(&page, all)).len(), 0);
}

/// `/Interpolate true` of an image's own `/SMask` is a feature of its own, apart from the key of
/// the image; a mask that is not read under `opaque` announces nothing.
#[test]
fn interpolated_soft_mask_is_a_feature() {
    let page = |image: &str, mask: &str| {
        let key = |on: &str| {
            format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 {on}"
            )
        };
        Page::new(
            b"q 10 0 0 10 40 40 cm /Im0 Do Q",
            b"<< /XObject << /Im0 7 0 R >> >>",
        )
        .obj(
            7,
            &stream(key(&format!("/SMask 10 0 R {image}")).as_bytes(), b"\x80"),
        )
        .obj(10, &stream(key(mask).as_bytes(), b"\x80"))
        .obj(11, b"true")
        .obj(12, b"13 0 R")
        .obj(13, b"12 0 R")
    };
    let seen = |page: &Page, force: Force| {
        let features = counted(page, force).features;
        [
            Feature::ImageSoftMask,
            Feature::ImageInterpolate,
            Feature::ImageSmaskInterpolate,
        ]
        .map(|feature| features.contains(&feature))
    };
    let none = Force::default();
    assert_eq!(seen(&page("", ""), none), [true, false, false]);
    assert_eq!(
        seen(&page("/Interpolate true", ""), none),
        [true, true, false]
    );
    assert_eq!(
        seen(&page("", "/Interpolate false"), none),
        [true, false, false]
    );
    assert_eq!(
        seen(&page("", "/Interpolate true"), none),
        [true, false, true]
    );
    // A reference is followed, as in the render; a loop is no value, and the page runs.
    for (mask, on) in [
        ("/Interpolate 11 0 R", true),
        ("/Interpolate 12 0 R", false),
    ] {
        assert_eq!(seen(&page("", mask), none), [true, false, on], "{mask}");
    }
    assert_eq!(
        seen(&page("", "/Interpolate true"), OPAQUE),
        [false, false, false]
    );
}

/// Where a line of [`Named`] belongs: the operator it comes from, by the start of its span, as a
/// record gives it, and the `Do`s above.
#[derive(Clone, Debug, PartialEq)]
struct Under {
    annotation: Option<usize>,
    within: Vec<Span>,
    at: Option<(ObjId, u64)>,
}

#[derive(Clone, Debug)]
struct Line {
    under: Under,
    text: String,
    /// Of a path that clips too: the line of the same path painting nothing.
    clips: Option<String>,
}

/// A region open in a run, as [`Named`] leaves it.
enum Open {
    Do(Span),
    /// A cell, a glyph or a mask group: what it holds belongs to the paint that uses it.
    Used,
    Annotation,
    Other,
}

/// A sink that names every operator by the rules of [`PaintName`] and keeps the trace of the run,
/// each line with the operator it belongs to.
#[derive(Default)]
struct Named {
    annotation: Option<usize>,
    within: Vec<Span>,
    last: Option<Span>,
    open: Vec<Open>,
    users: Vec<Under>,
    lines: Vec<Line>,
    /// The paints and the `Do`s that have a name.
    names: BTreeSet<PaintName>,
    /// The same built inside a cell, a glyph or a mask group.
    inner: BTreeSet<PaintName>,
    /// `ET` and the paths that paint nothing.
    quiet: BTreeSet<PaintName>,
}

fn at_of(pos: Pos) -> Option<(ObjId, u64)> {
    Some((pos.stream.id(), pos.offset))
}

impl Named {
    fn name(&self, operator: Span) -> PaintName {
        PaintName {
            annotation: self.annotation,
            within: self.within.clone(),
            operator,
        }
    }

    fn keep(&mut self, operator: Span) {
        let name = self.name(operator);
        if self.users.is_empty() {
            self.names.insert(name);
        } else {
            self.inner.insert(name);
        }
    }

    fn line(&mut self, at: Option<(ObjId, u64)>, text: String, clips: Option<String>) {
        let under = self.users.first().cloned().unwrap_or_else(|| Under {
            annotation: self.annotation,
            within: self.within.clone(),
            at,
        });
        self.lines.push(Line { under, text, clips });
    }

    fn record(&mut self, stream: Option<ObjId>, offset: Option<usize>, text: String) {
        self.line(stream.zip(offset.map(|at| at as u64)), text, None);
    }
}

impl Sink for Named {
    fn omitted(&mut self, record: ifpdf_content::Omitted) {
        self.record(record.stream, record.offset, format!("{record:?}"));
    }

    fn takes_repairs(&self) -> bool {
        true
    }

    fn repaired(&mut self, record: ifpdf_content::Repaired) {
        self.record(record.stream, record.offset, format!("{record:?}"));
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.last = (op.name == b"Do").then_some(op.span);
        match op.name {
            b"Do" => self.keep(op.span),
            b"ET" => {
                self.quiet.insert(self.name(op.span));
            }
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let span = *paint.spans.last().expect("the span of the operator");
        let (paints, clips) = match paint.kind {
            PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            } => {
                let quiet = Paint {
                    kind: PaintKind::Path {
                        path,
                        fill: None,
                        stroke: false,
                        clip,
                    },
                    ..*paint
                };
                let clips = clip.is_some().then(|| line_of(&quiet));
                (fill.is_some() || stroke, clips)
            }
            _ => (true, None),
        };
        if paints {
            self.keep(span);
        } else {
            self.quiet.insert(self.name(span));
        }
        let text = format!("{}; Tm {:?}", line_of(paint), paint.state.text.matrix);
        let clips = clips.map(|line| format!("{line}; Tm {:?}", paint.state.text.matrix));
        self.line(at_of(span.from), text, clips);
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let text = format!("enter {}", scope_of(scope));
        let open = match scope {
            Scope::Form { .. } => match self.last {
                Some(span) => {
                    self.line(at_of(span.from), text, None);
                    self.within.push(span);
                    Open::Do(span)
                }
                None => {
                    self.line(None, text, None);
                    Open::Other
                }
            },
            Scope::Pattern { outer, .. } | Scope::Glyph { outer, .. } => {
                let at = outer.stream.zip(outer.offset.map(|at| at as u64));
                self.line(at, text, None);
                let under = self.lines.last().expect("the line").under.clone();
                self.users.push(under);
                Open::Used
            }
            Scope::SoftMask { .. } => {
                self.line(None, text, None);
                let under = self.lines.last().expect("the line").under.clone();
                self.users.push(under);
                Open::Used
            }
            Scope::Annotation { annotation, .. } => {
                self.annotation = Some(annotation.index);
                self.line(None, text, None);
                Open::Annotation
            }
            Scope::Page { .. } => {
                self.line(None, text, None);
                Open::Other
            }
        };
        self.last = None;
        self.open.push(open);
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        let text = format!("leave {}", scope_of(scope));
        match self.open.pop().expect("a region is open") {
            Open::Do(span) => {
                self.within.pop();
                self.line(at_of(span.from), text, None);
            }
            Open::Used => {
                let under = self.users.pop().expect("a paint uses it");
                self.line(under.at, text, None);
            }
            Open::Annotation => {
                self.line(None, text, None);
                self.annotation = None;
            }
            Open::Other => self.line(None, text, None),
        }
    }
}

fn named(page: &Page, force: Force, names: PaintNames) -> Named {
    let doc = open(&page.bytes());
    let mut interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    interpreter.set_force(force);
    interpreter.set_left_out(names);
    let first = doc.page(1).unwrap().unwrap();
    let mut sink = Named::default();
    interpreter.run(&first, &mut sink).unwrap();
    sink
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(|line| line.text.clone()).collect()
}

/// `lines` less all that stands under one of `names`; of a named path that clips, the path that
/// paints nothing stays.
fn less<'n>(lines: &[Line], names: impl Iterator<Item = &'n PaintName> + Clone) -> Vec<String> {
    let mut left = Vec::new();
    for line in lines {
        let under = &line.under;
        let same = |name: &&PaintName| name.annotation == under.annotation;
        let above = |name: &PaintName| {
            under.within.starts_with(&name.within)
                && under.within.get(name.within.len()) == Some(&name.operator)
        };
        let own =
            |name: &PaintName| under.within == name.within && under.at == at_of(name.operator.from);
        if names.clone().filter(same).any(above) {
            continue;
        }
        if names.clone().filter(same).any(own) {
            left.extend(line.clips.clone());
        } else {
            left.push(line.text.clone());
        }
    }
    left
}

/// A tiling pattern cell.
fn tiling(body: &[u8]) -> Vec<u8> {
    stream(
        b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
          /YStep 10 /Resources << >>",
        body,
    )
}

/// An annotation with the appearance stream 13.
fn stamp(left: u32) -> Vec<u8> {
    format!(
        "<< /Type /Annot /Subtype /Stamp /Rect [{left} 10 {} 60] /F 4 /AP << /N 13 0 R >> >>",
        left + 40
    )
    .into_bytes()
}

/// Each paint of the page left out by its name takes away what stands under the name and nothing
/// else: not the other copy of a form, not the same stream of another annotation, not the clip, the
/// pen or the state after it. Then all but the `Do`s at once, with a name before them in every
/// frame that no operator has.
#[test]
fn a_named_paint_is_left_out_alone() {
    let first = [
        "10 10 5 5 re f",
        "q 4 15 20 70 re W f 20 20 5 5 re f Q",
        "/Pattern cs /P0 scn 30 10 10 10 re B 0 g",
        "/Sh0 sh",
        "BT /F1 20 Tf 1 0 0 1 5 5 Tm 14 TL [(I) -100 (I)] TJ (I) Tj (I) ' (I) Tj 3 1 (I) \" (I) Tj ET",
        "q BT 5 Tr 1 0 0 1 5 5 Tm (I) Tj ET 50 10 5 5 re f Q",
        "q BT 7 Tr 1 0 0 1 5 5 Tm (I) Tj ET 51 10 5 5 re f Q",
        "BT /F3 20 Tf 1 0 0 1 5 60 Tm (a) Tj (a) Tj ET",
        // The dictionary of the second image has a key without a value.
        "52 10 5 5 re f BI /W ID 00 EI",
        INLINE,
        // The stroke is drawn with the repair of `w`.
        "q /X w 53 10 5 5 re S Q",
        "q 3 w /Fm0 Do 54 10 5 5 re f /Fm0 Do 55 10 5 5 re f Q",
        "/Fm1",
    ]
    .join("\n");
    let resources = format!(
        "<< /Font << {FONT} {TYPE3} >> /XObject << /Fm0 8 0 R /Fm1 9 0 R >> /Pattern << /P0 10 0 R \
         >> /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function \
         << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >> >>"
    );
    let inner = b"<< /XObject << /Fm1 9 0 R >> >>";
    let page = Page::parts(
        &[first.as_bytes(), b"Do 56 10 5 5 re f"],
        resources.as_bytes(),
    )
    .obj(5, &stream(b"", b"1000 0 d0 0 0 1000 1000 re f"))
    .obj(6, &stream(b"", b"1000 0 d0"))
    .obj(
        8,
        &form(
            b"5 w 0 0 5 5 re f /Fm1 Do 1 1 5 5 re f /Fm1 Do 2 2 5 5 re f",
            Some(inner),
            b"",
        ),
    )
    .obj(9, &form(b"7 w 3 3 5 5 re f", Some(b"<< >>"), b""))
    .obj(10, &tiling(b"0 0 9 9 re f"))
    .obj(11, &stamp(10))
    .obj(12, &stamp(50))
    .obj(
        13,
        &form(b"4 4 5 5 re f /Fm1 Do 5 5 5 5 re f", Some(inner), b""),
    )
    .page_extra(b" /Annots [11 0 R 12 0 R]");

    let base = named(&page, Force::default(), PaintNames::default());
    let all = texts(&base.lines);
    for what in ["Omitted", "Repaired", "enter pattern", "enter glyph"] {
        assert!(all.iter().any(|line| line.starts_with(what)), "{what}");
    }
    for name in &base.names {
        let without = less(&base.lines, std::iter::once(name));
        assert_ne!(without, all, "{name:?}");
        let run = named(
            &page,
            Force::default(),
            [name.clone()].into_iter().collect(),
        );
        assert_eq!(texts(&run.lines), without, "{name:?}");
    }

    // A form is entered by a `Do` that has names under it.
    let does = |name: &PaintName| {
        let mut under = base
            .names
            .iter()
            .filter(|other| other.annotation == name.annotation);
        under.any(|other| {
            other.within.starts_with(&name.within)
                && other.within.get(name.within.len()) == Some(&name.operator)
        })
    };
    let paints: Vec<_> = base.names.iter().filter(|name| !does(name)).collect();
    let unknown = paints.iter().map(|name| {
        let from = Pos {
            offset: 0,
            ..name.operator.from
        };
        PaintName {
            operator: Span { from, to: from },
            ..(*name).clone()
        }
    });
    let set = paints.iter().map(|name| (*name).clone()).chain(unknown);
    let run = named(&page, Force::default(), set.collect());
    assert_eq!(texts(&run.lines), less(&base.lines, paints.iter().copied()));
}

/// Names that name no paint leave the page as it is: what a sink sees inside a cell, a glyph and a
/// mask group, an `ET`, a `W n`, a span no operator has, a right operator under another `Do` or of
/// another annotation. Under `drop_text` they leave what it leaves, the empty clip of the text
/// included.
#[test]
fn names_that_name_no_paint() {
    let resources = format!(
        "<< /Font << {FONT} {TYPE3} >> /XObject << /Fm0 8 0 R >> /Pattern << /P0 10 0 R >> \
         /ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G 9 0 R >> >> >> >>"
    );
    let page = Page::new(
        b"/Pattern cs /P0 scn 30 10 10 10 re f 0 g \
          BT /F3 20 Tf 1 0 0 1 5 60 Tm (aa) Tj ET \
          /Fm0 Do 1 1 5 5 re f \
          q 4 15 20 70 re W n 20 20 5 5 re f Q \
          q BT /F1 20 Tf 7 Tr 1 0 0 1 5 5 Tm (I) Tj ET 50 10 5 5 re f Q \
          /GS0 gs 51 10 5 5 re f",
        resources.as_bytes(),
    )
    .obj(5, &stream(b"", b"1000 0 d0 0 0 1000 1000 re f"))
    .obj(6, &stream(b"", b"1000 0 d0"))
    .obj(8, &form(b"0 0 5 5 re f", Some(b"<< >>"), b""))
    .obj(
        9,
        &form(
            b"0.5 g 0 0 100 100 re f",
            Some(b"<< >>"),
            b" /Group << /S /Transparency /CS /DeviceGray >>",
        ),
    )
    .obj(10, &tiling(b"0 0 9 9 re f"))
    .obj(11, &stamp(10))
    .obj(13, &form(b"4 4 5 5 re f", Some(b"<< >>"), b""))
    .page_extra(b" /Annots [11 0 R]");

    let base = named(&page, Force::default(), PaintNames::default());
    let inside: BTreeSet<_> = (base.inner.iter())
        .map(|name| name.operator.from.stream.id())
        .collect();
    assert_eq!(inside.len(), 3, "a cell, a glyph and a mask group");
    assert_eq!(base.quiet.len(), 3, "two `ET` and a `W n`");
    let mut names: Vec<PaintName> = base.inner.iter().chain(&base.quiet).cloned().collect();
    let within = |name: &&PaintName| !name.within.is_empty();
    let in_form = base.names.iter().find(within).expect("a paint in the form");
    let in_view = (base.names.iter())
        .find(|name| name.annotation.is_some())
        .expect("a paint of the annotation");
    let here = |name: &&PaintName| name.annotation.is_none() && name.within.is_empty();
    let page_paint = base.names.iter().find(here).expect("a paint of the page");
    let from = page_paint.operator.from;
    names.extend([
        PaintName {
            operator: Span { from, to: from },
            ..page_paint.clone()
        },
        PaintName {
            within: vec![page_paint.operator],
            ..in_form.clone()
        },
        PaintName {
            annotation: Some(1),
            ..in_view.clone()
        },
        PaintName {
            annotation: Some(0),
            ..page_paint.clone()
        },
    ]);
    let set: PaintNames = names.into_iter().collect();
    let run = named(&page, Force::default(), set.clone());
    assert_eq!(texts(&run.lines), texts(&base.lines));
    let dropped = named(&page, TEXT, PaintNames::default());
    assert!(
        dropped
            .lines
            .iter()
            .any(|line| line.text.contains("text(0)"))
    );
    assert_eq!(texts(&named(&page, TEXT, set).lines), texts(&dropped.lines));
}
