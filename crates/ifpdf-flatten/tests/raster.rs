//! Raster of a page to flatten: (a) equality of plates, (b) no transparency, (v) composite
//! without spot colourants, 'K stays K', predictor, 'spot colourants are not lost', untouched,
//! unreachable, version, determinism.
mod common;

use std::sync::Arc;

use common::{COATED, UNCOATED, flattened, obj, open, params, plates_with, refused, saved, sweep};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{Flatten, Target, error};
use ifpdf_model::{Name, Object};

/// A one-page document: `page` — keys of the page dictionary (without `/Contents`), the content —
/// object 4, `rest` — from number 5.
fn doc(page: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(rest);
    objects
}

/// State `/G` with `ca 0.5` — object 5.
const ALPHA: &str = "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>";
/// Process, then a transparent rectangle in the bleed and inside.
const PAINT: &str = "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 0 0 0.7 0.1 k -5 -5 60 60 re f";

/// Spot colourants: Separation with alternates DeviceCMYK (type 2), Lab (type 2), ICC (type 2) and
/// DeviceCMYK (type 0), DeviceN [SpotC SpotD] with DeviceCMYK (type 4) — objects 6…9.
fn spot_rest() -> Vec<Vec<u8>> {
    vec![
        obj(ALPHA),
        obj(
            "<< /SA [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] \
             /SB [/Separation /SpotB [/Lab << /WhitePoint [0.9505 1 1.089] \
             /Range [-100 100 -100 100] >>] << /FunctionType 2 /Domain [0 1] /C0 [100 0 0] \
             /C1 [50 60 40] /N 1 >>] \
             /SC [/DeviceN [/SpotC /SpotD] /DeviceCMYK 7 0 R] \
             /SE [/Separation /SpotE /DeviceCMYK 8 0 R] \
             /SF [/Separation /SpotF [/ICCBased 9 0 R] << /FunctionType 2 /Domain [0 1] \
             /C0 [1 1 1] /C1 [0.2 0.4 0.8] /N 1 >>] >>",
        ),
        stream_object(
            b"{ 0 exch 0 }",
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        ),
        stream_object(
            &[0, 0, 0, 0, 0x40, 0x80, 0, 0x20],
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] \
             /BitsPerSample 8",
        ),
        stream_object(common::RGB, "/N 3"),
    ]
}

fn spots(content: &str, max_channels: u8) -> (Vec<Vec<u8>>, Flatten) {
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace 6 0 R >>",
        content,
        spot_rest(),
    );
    let mut flatten = params();
    flatten.max_channels = max_channels;
    (objects, flatten)
}

fn names(list: &[Name]) -> Vec<String> {
    list.iter()
        .map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())
        .collect()
}

#[test]
fn process_only_page_is_device_cmyk() {
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >>",
        PAINT,
        vec![obj(ALPHA)],
    );
    let (report, output) = flattened(&objects, &params());
    assert_eq!(report.pages.len(), 1);
    let page = &report.pages[0];
    assert_eq!((page.width, page.height, page.ppi), (100, 100, 72));
    assert!(page.spots.is_empty());
    let (dict, _) = &common::raster_images(&output, &report)[0];
    assert_eq!(
        dict.get(b"ColorSpace"),
        Some(&Object::Name(Name::new("DeviceCMYK")))
    );
    for key in [&b"Interpolate"[..], b"Decode"] {
        assert!(dict.get(key).is_none());
    }
}

#[test]
fn spots_of_all_alternates_become_device_n_channels() {
    // Spot colourants 1 and 3+ (Separation and DeviceN, alternates DeviceCMYK, Lab, ICC; functions
    // 0, 2, 4).
    for (content, expected) in [
        ("/G gs /SA cs 0.8 scn 10 10 50 50 re f", vec!["SpotA"]),
        (
            "/SA cs 1 scn 0 0 30 30 re f /G gs /SB cs 0.5 scn 20 20 30 30 re f \
             /SC cs 0.7 0.3 scn 40 40 30 30 re f /SE cs 1 scn 60 0 30 30 re f \
             /SF cs 0.6 scn 0 60 30 30 re f",
            vec!["SpotA", "SpotB", "SpotC", "SpotD", "SpotE", "SpotF"],
        ),
    ] {
        let (objects, flatten) = spots(content, 32);
        let (report, output) = flattened(&objects, &flatten);
        assert_eq!(names(&report.pages[0].spots), expected);
        let (dict, _) = &common::raster_images(&output, &report)[0];
        let Some(Object::Array(space)) = dict.get(b"ColorSpace") else {
            panic!("DeviceN as an array");
        };
        assert_eq!(space.len(), 4, "no attributes dictionary");
        assert_eq!(space[0], Object::Name(Name::new("DeviceN")));
    }
}

#[test]
fn zero_spot_plane_is_written() {
    // A spot colourant set by `cs` and not drawn — a zero plane is written (T5).
    let (objects, flatten) = spots("/SA cs /G gs 0 0 0 1 k 10 10 50 50 re f", 8);
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(names(&report.pages[0].spots), vec!["SpotA"]);
}

/// A page with a spot flattened to DeviceRGB and to DeviceGray: additive planes, the spot
/// through its alternate, no count of colourants. Catches inverted planes, paper written as 0,
/// the DeviceN image or the `flatten.spots` refusal of a CMYK raster.
#[test]
fn additive_targets_write_their_planes() {
    let (objects, mut flatten) = spots(
        "0 0 1 rg 0 0 30 30 re f /SA cs 1 scn 0 40 30 30 re f \
         0 0 1 rg /G gs 40 0 30 30 re f",
        4,
    );
    for (target, space, planes) in [
        (Target::Rgb, "DeviceRGB", 3),
        (Target::Gray, "DeviceGray", 1),
    ] {
        flatten.color.target = target;
        let mut doc = open(&objects);
        let report = ifpdf_flatten::flatten(&mut doc, &flatten, &common::limits()).expect(space);
        assert!(report.pages[0].spots.is_empty(), "{space}");
        let (dict, rows) = &common::raster_images(&saved(&doc), &report)[0];
        let name = Object::Name(Name::new(space));
        assert_eq!(dict.get(b"ColorSpace"), Some(&name));
        let Some(Object::Dict(parms)) = dict.get(b"DecodeParms") else {
            panic!("{space}: /DecodeParms");
        };
        assert_eq!(parms.get(b"Colors"), Some(&Object::Int(planes)));
        // PNG Up (ISO 32000-2, 7.4.4.4): a filter byte, then the difference from the row above.
        let planes = planes as usize;
        let mut picture = vec![0u8; 100 * planes];
        let mut lines = Vec::new();
        for row in rows.chunks(1 + 100 * planes) {
            for (sample, up) in picture.iter_mut().zip(&row[1..]) {
                *sample = sample.wrapping_add(*up);
            }
            lines.push(picture.clone());
        }
        let at = |x: usize, y: usize| lines[99 - y][x * planes..][..planes].to_vec();
        assert_eq!(at(90, 90), vec![255; planes], "{space}: paper");
        let blue = at(15, 15);
        match target {
            Target::Rgb => assert_eq!(blue, [0, 0, 255]),
            _ => assert!((1..128).contains(&blue[0]), "{space}: {blue:?}"),
        }
        // Half of the blue over the paper (ISO 32000-2, 11.3.3).
        for (half, full) in at(55, 15).into_iter().zip(blue) {
            let want = (255 + i32::from(full)) / 2;
            assert!(
                (i32::from(half) - want).abs() <= 1,
                "{space}: {half} for {want}"
            );
        }
        assert_ne!(at(15, 55), vec![255; planes], "{space}: the spot is drawn");
    }
}

/// A gray and an RGB raster follow `Color::bpc` (ISO 18619, black point to black point): with it
/// the darkest CMYK becomes the darkest of the target, without it lighter. The CMYK raster:
/// `cmyk_raster_follows_black_point_compensation` of `ifpdf`.
#[test]
fn additive_rasters_follow_black_point_compensation() {
    let (objects, mut flatten) = spots("1 1 1 1 k 0 0 100 100 re f /G gs 0 0 1 1 re f", 4);
    for target in [Target::Rgb, Target::Gray] {
        flatten.color.target = target;
        let [without, with] = [false, true].map(|bpc| {
            flatten.color.bpc = bpc;
            let mut doc = open(&objects);
            let report = ifpdf_flatten::flatten(&mut doc, &flatten, &common::limits()).unwrap();
            // The first sample of the first row, after its filter byte: Up over nothing.
            common::raster_images(&saved(&doc), &report)[0].1[1]
        });
        assert!(with <= 1 && without > 1, "{target:?}: {with}, {without}");
    }
}

#[test]
fn overprint_spot_over_process() {
    for opm in [0, 1] {
        let objects = doc(
            "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R /O 10 0 R >> \
             /ColorSpace 6 0 R >>",
            "0.5 0.5 0 0 k 0 0 100 100 re f /O gs /SA cs 1 scn 20 20 50 50 re f \
             0 0 0.3 0 k 60 60 30 30 re f /G gs 0 0 0 1 k 5 5 20 20 re f",
            {
                let mut rest = spot_rest();
                rest.push(obj(&format!(
                    "<< /Type /ExtGState /OP true /op true /OPM {opm} >>"
                )));
                rest
            },
        );
        flattened(&objects, &params());
    }
}

#[test]
fn transparency_features_of_annex_q() {
    // Q: `ca`, `/BM`, a form group, an image with `/SMask`.
    let cases = [
        (
            "/Resources << /ExtGState << /B 5 0 R >> >>",
            "0 1 0 0 k 0 0 100 100 re f /B gs 1 0 0 0 k 20 20 50 50 re f",
            vec![obj("<< /Type /ExtGState /BM /Multiply >>")],
        ),
        (
            "/Resources << /XObject << /F 5 0 R >> >>",
            "0 0 1 0 k 0 0 100 100 re f /F Do",
            vec![stream_object(
                b"1 0 0 0 k 0 0 40 40 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] \
                 /Group << /S /Transparency >>",
            )],
        ),
        (
            "/Resources << /XObject << /I 5 0 R >> >>",
            "0 0 1 0 k 0 0 100 100 re f q 80 0 0 80 10 10 cm /I Do Q",
            vec![
                stream_object(
                    &[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255],
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
                     /BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 6 0 R",
                ),
                stream_object(
                    &[255, 128, 64, 0],
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
                     /BitsPerComponent 8 /ColorSpace /DeviceGray",
                ),
            ],
        ),
    ];
    for (resources, content, rest) in cases {
        let objects = doc(
            &format!("/MediaBox [0 0 100 100] {resources}"),
            content,
            rest,
        );
        let (report, _) = flattened(&objects, &params());
        assert!(!report.pages[0].reasons.is_empty());
    }
}

#[test]
fn page_group_is_removed() {
    // A page group `/CS /DeviceRGB` and ICC CMYK (T9): removed, the raster is already in its space.
    for cs in ["/DeviceRGB", "[/ICCBased 6 0 R]"] {
        let objects = doc(
            &format!(
                "/MediaBox [0 0 100 100] /Group << /S /Transparency /CS {cs} >> \
                 /Resources << /ExtGState << /G 5 0 R >> >>"
            ),
            "0.2 0.5 0.9 rg 0 0 100 100 re f /G gs 0 0 0 1 k 20 20 50 50 re f",
            vec![obj(ALPHA), stream_object(COATED, "/N 4")],
        );
        let (_, output) = flattened(&objects, &params());
        let page = output.page(1).expect("page").expect("is readable");
        assert!(page.dict().get(b"Group").is_none(), "the group is removed");
    }
}

#[test]
fn geometry_of_page_space() {
    // `CropBox` smaller than `MediaBox` with content in the bleed; `/Rotate`; `/UserUnit 2`; a
    // `MediaBox` with a non-zero origin and fractional sides (T3).
    for page in [
        "/MediaBox [0 0 100 100] /CropBox [10 10 90 90]",
        "/MediaBox [0 0 100 60] /Rotate 90",
        "/MediaBox [0 0 100 60] /Rotate 180",
        "/MediaBox [0 0 100 60] /Rotate 270",
        "/MediaBox [0 0 50 40] /UserUnit 2",
        "/MediaBox [10.5 20.25 110.8 70.95]",
    ] {
        let objects = doc(
            &format!("{page} /Resources << /ExtGState << /G 5 0 R >> >>"),
            PAINT,
            vec![obj(ALPHA)],
        );
        for ppi in [72, 150] {
            let mut flatten = params();
            flatten.ppi = ppi;
            let (report, output) = flattened(&objects, &flatten);
            let source = open(&objects);
            let before = source.page(1).expect("page").expect("is readable");
            let after = output.page(1).expect("page").expect("is readable");
            assert_eq!(after.rotate(), before.rotate(), "{page}");
            assert_eq!(after.media_box(), before.media_box(), "{page}");
            assert_eq!(after.crop_box(), before.crop_box(), "{page}");
            let media = before.media_box();
            let side =
                |v: f64| (v * before.user_unit() * f64::from(ppi) / 72.0 - 1e-6).ceil() as u32;
            assert_eq!(
                (report.pages[0].width, report.pages[0].height),
                (
                    side(media.right - media.left),
                    side(media.top - media.bottom)
                ),
                "{page}: W, H rounded up"
            );
            // The bleed beyond `CropBox` is in the raster (T3): pixel (2, 2) from the top carries
            // Cyan 0.2 of the fill of the whole page. The sample is from the image data (the Up
            // predictor removed).
            let (_, raw) = &common::raster_images(&output, &report)[0];
            let stride = report.pages[0].width as usize * 4 + 1;
            let cyan = (0..=2).fold(0u8, |sum, row| {
                sum.wrapping_add(raw[row * stride + 1 + 2 * 4])
            });
            assert!(cyan > 0, "{page}: overflow in the raster");
        }
    }
}

#[test]
fn two_pages_only_transparent_is_flattened() {
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources << /ExtGState << /G 7 0 R >> >> >>",
        ),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R >>"),
        stream_object(PAINT.as_bytes(), ""),
        stream_object(b"0 0 0 1 k 10 10 50 50 re f", ""),
        obj(ALPHA),
    ];
    let (report, output) = flattened(&objects, &params());
    assert_eq!(
        report.pages.iter().map(|p| p.page).collect::<Vec<_>>(),
        vec![0]
    );
    // An untouched page — the same numbers and bytes (checked in `flattened`), the content — the
    // former stream 6.
    let page = output.page(2).expect("page").expect("is readable");
    assert_eq!(
        page.dict().get(b"Contents"),
        Some(&Object::Ref(common::id(6)))
    );
}

#[test]
fn forced_group_only_page_is_flattened() {
    // T19: page `group_only` (a group without transparent drawing) from `force`.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>",
        "0.1 0.2 0.3 rg 0 0 100 100 re f",
        Vec::new(),
    );
    let mut flatten = params();
    flatten.force = vec![0];
    let (report, output) = flattened(&objects, &flatten);
    assert!(report.pages[0].forced);
    assert!(report.pages[0].reasons.is_empty());
    let page = output.page(1).expect("page").expect("is readable");
    assert!(page.dict().get(b"Group").is_none());
}

#[test]
fn black_stays_black() {
    // 'K stays K': P ≠ the built-in CMYK, K 100 % on a page to flatten — [0 0 0 255].
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> \
         /Font << /F 6 0 R >> >>",
        "q /G gs 0.3 0 0 0 k 0 0 40 40 re f Q 0 0 0 1 k 50 50 40 40 re f \
         BT /F 30 Tf 0 0 0 1 k 45 10 Td (K) Tj ET",
        vec![
            obj(ALPHA),
            obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ],
    );
    let mut flatten = params();
    flatten.color.cmyk = Arc::from(UNCOATED);
    let (_, output) = flattened(&objects, &flatten);
    let plates = plates_with(&output, &sweep(&flatten));
    let at = |c: usize, x: usize, y: usize| match &plates[0].planes[c].samples {
        ifpdf_render::Samples::U8(v) => v[y * 100 + x],
        ifpdf_render::Samples::U16(_) => unreachable!(),
    };
    // Pixel (70, 30) from the top — inside the K 100 % rectangle.
    assert_eq!(
        [at(0, 70, 30), at(1, 70, 30), at(2, 70, 30), at(3, 70, 30)],
        [0, 0, 0, 255]
    );
}

#[test]
fn spots_are_not_lost() {
    // 5 spot colourants at `max_channels` 8 — `flatten.spots`, also when one of them is set by `cs`
    // and not drawn; at 32 — a DeviceN of 9 components.
    let content = "/G gs /SA cs 1 scn 0 0 30 30 re f /SB cs 0.5 scn 20 20 30 30 re f \
                   /SC cs 0.7 0.3 scn 40 40 30 30 re f /SE cs";
    let (objects, flatten) = spots(content, 8);
    let error = refused(&objects, &flatten);
    assert_eq!(error.code, error::SPOTS, "{error}");
    let (objects, flatten) = spots(content, 32);
    let (report, output) = flattened(&objects, &flatten);
    assert_eq!(report.pages[0].spots.len(), 5);
    let (dict, _) = &common::raster_images(&output, &report)[0];
    let Some(Object::Array(space)) = dict.get(b"ColorSpace") else {
        panic!("DeviceN");
    };
    let Object::Array(channels) = &space[1] else {
        panic!("channel names");
    };
    assert_eq!(channels.len(), 9);

    // `All` does not enter the capacity (the spot colourant names of the static traversal of
    // resources, here SpotB alone), while setting the space registers `All` first, and SpotB
    // does not fit (`Feature::InkDrop`). The refusal is `flatten.spots` with its name before the
    // render, not a render refusal (`flatten.render`).
    //
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace \
         << /DN [/DeviceN [/All /SpotB] /DeviceCMYK 6 0 R] >> >>",
        "/G gs /DN cs 1 1 scn 10 10 30 30 re f",
        vec![
            obj(ALPHA),
            stream_object(
                b"{ pop pop 0 1 0 0 }",
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            ),
        ],
    );
    let error = refused(&objects, &params());
    assert_eq!(error.code, error::SPOTS, "{error}");
    assert!(error.to_string().contains("SpotB"), "{error}");
}

#[test]
fn shading_pattern_state_is_flattened() {
    // T1: the `/ExtGState` of a used shading pattern with transparency keys is a flag.
    //
    //
    //
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 0 0 100 100 re f",
        vec![obj(
            "<< /PatternType 2 /ExtGState << /ca 0.5 >> /Shading << /ShadingType 2 \
             /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << /FunctionType 2 \
             /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>",
        )],
    );
    let (report, _) = flattened(&objects, &params());
    assert!(matches!(
        report.pages[0].reasons[..],
        [ifpdf_flatten::Reason::PatternState { .. }]
    ));
}

#[test]
fn old_content_is_unreachable() {
    // T11: the label of the former stream of the flattened page after writing with
    // `strip_unreachable`.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >>",
        "% MARK-S159\n/G gs 0 0 0 1 k 10 10 50 50 re f",
        vec![obj(ALPHA)],
    );
    let mut doc = open(&objects);
    ifpdf_flatten::flatten(&mut doc, &params(), &common::limits()).expect("flattening");
    let bytes = doc
        .save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("writing")
        .bytes;
    assert!(
        !bytes.windows(9).any(|w| w == b"MARK-S159"),
        "the previous content is in the output"
    );
}

#[test]
fn output_is_deterministic() {
    let (objects, flatten) = spots("/G gs /SA cs 1 scn 0 0 30 30 re f", 8);
    let run = || {
        let mut doc = open(&objects);
        ifpdf_flatten::flatten(&mut doc, &flatten, &common::limits()).expect("flattening");
        saved(&doc);
        doc.save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("writing")
        .bytes
        .to_vec()
    };
    assert_eq!(run(), run());
}

#[test]
fn default_limits_do_not_change_output() {
    // T16: the `Limits::for_ppi` limits do not change the output on an ordinary page — the same
    // output as without limits.
    let (objects, flatten) = spots("/G gs /SA cs 1 scn 0 0 30 30 re f", 8);
    let run = |limits: &ifpdf_flatten::Limits| {
        let mut doc = open(&objects);
        ifpdf_flatten::flatten(&mut doc, &flatten, limits).expect("flattening");
        doc.save(&ifpdf_model::SaveOptions {
            strip_unreachable: true,
            ..ifpdf_model::SaveOptions::default()
        })
        .expect("writing")
        .bytes
        .to_vec()
    };
    let unlimited = ifpdf_flatten::Limits {
        bytes: u64::MAX,
        pixels: u64::MAX,
        ..ifpdf_flatten::Limits::for_ppi(flatten.ppi)
    };
    assert_eq!(
        run(&ifpdf_flatten::Limits::for_ppi(flatten.ppi)),
        run(&unlimited)
    );
}

/// The type 4 function of the first DeviceN image space of page 1.
fn alternate(doc: &ifpdf_model::Document) -> Vec<u8> {
    let mut found = None;
    for number in 1..100 {
        let Ok(Some(parsed)) = doc.get(common::id(number)) else {
            continue;
        };
        let ifpdf_cos::Body::Stream(stream) = &parsed.body else {
            continue;
        };
        if let Some(Object::Array(space)) = stream.dict.get(b"ColorSpace")
            && let [_, _, _, Object::Ref(function)] = &space[..]
        {
            found = Some(*function);
        }
    }
    let function = found.expect("a DeviceN image");
    let parsed = doc.get(function).expect("reads").expect("a function");
    let ifpdf_cos::Body::Stream(stream) = &parsed.body else {
        panic!("a type 4 function");
    };
    let mut out = Vec::new();
    let budget = 1 << 20;
    doc.decode(
        stream,
        budget,
        &mut ifpdf_model::filter::Work::new(budget),
        |b| out.extend_from_slice(b),
    )
    .expect("decodes");
    out
}

/// The source with every spot colourant unavailable and the raster in a reader without them give
/// the same CMYK plates within a level (Normal, no overprint). Catches an alternate that is a
/// line where the tint transform is a curve, and a curve of another intent.
///
///
#[test]
fn composite_without_spots_follows_the_tints() {
    let mut content = String::from(
        "0.1 0.2 0 0 k 0 0 100 100 re f /SA cs 0.9 scn 0 0 60 60 re f q /G gs \
         /SG cs 0.8 scn 30 30 60 60 re f /SC cs 0.6 0.9 scn 10 50 50 40 re f \
         0 0.5 0 0 k 50 0 40 40 re f Q 0 0 0 0 k 0 90 100 10 re f q /Perceptual ri /SL cs",
    );
    for tenth in 1..=10 {
        let tint = f64::from(tenth) / 10.0;
        content.push_str(&format!(" {tint} scn {} 90 10 5 re f", tenth * 10 - 10));
    }
    content.push_str(" Q /SE cs");
    for tenth in 1..=10 {
        let tint = f64::from(tenth) / 10.0;
        content.push_str(&format!(" {tint} scn {} 95 10 5 re f", tenth * 10 - 10));
    }
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace 6 0 R >>",
        &content,
        vec![
            obj(ALPHA),
            obj(
                "<< /SA [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] \
                 /SG [/Separation /SpotG /DeviceGray << /FunctionType 2 /Domain [0 1] \
                 /C0 [1] /C1 [0.3] /N 1 >>] \
                 /SC [/DeviceN [/SpotC /SpotD] /DeviceCMYK 7 0 R] \
                 /SL [/Separation /SpotL [/Lab << /WhitePoint [0.9642 1 0.8249] \
                 /Range [-128 127 -128 127] >>] << /FunctionType 2 /Domain [0 1] \
                 /C0 [100 0 0] /C1 [35 60 40] /N 1 >>] \
                 /SE [/Separation /SpotE /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.1] /N 2 >>] >>",
            ),
            stream_object(
                b"{ 0.3 mul exch 0.5 mul exch 0 0 }",
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            ),
        ],
    );
    let mut flatten = params();
    flatten.max_channels = 32;
    let (report, output) = flattened(&objects, &flatten);
    let mut options = sweep(&flatten);
    options.unavailable = report.pages[0]
        .spots
        .iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
    assert_eq!(options.unavailable.len(), 6);
    let before = plates_with(&open(&objects), &options);
    let after = plates_with(&output, &options);
    for (b, a) in before[0].planes.iter().zip(&after[0].planes).take(4) {
        let (ifpdf_render::Samples::U8(b), ifpdf_render::Samples::U8(a)) = (&b.samples, &a.samples)
        else {
            unreachable!()
        };
        let worst = b.iter().zip(a).map(|(x, y)| x.abs_diff(*y)).max();
        assert!(worst <= Some(1), "composite: divergence {worst:?}");
    }
}

//
//
#[test]
fn linear_tint_writes_no_curve() {
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /ColorSpace 6 0 R >>",
        "/G gs /SA cs 0.9 scn 0 0 60 60 re f",
        vec![
            obj(ALPHA),
            obj(
                "<< /SA [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] >>",
            ),
        ],
    );
    let (_, output) = flattened(&objects, &params());
    let program = String::from_utf8(alternate(&output)).expect("text");
    let clip = "dup 1 gt { pop 1 } if";
    assert_eq!(
        program,
        format!(
            "{{ 4 index {clip} 4 index 2 index 0.6 mul add {clip} 4 index 3 index 1 mul add {clip} \
             4 index {clip} 9 4 roll pop pop pop pop pop }}"
        )
    );
}

#[test]
fn kept_annotation_keeps_page_resource_names() {
    // Step 6: the appearance of a kept annotation without its own `/Resources` takes `/K` from the
    // page resources — the name is carried into a new dictionary by the same reference; a printed
    // opaque annotation is drawn over the raster the same way as over the source.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Annots [6 0 R] \
         /Resources << /ExtGState << /G 5 0 R /K 8 0 R >> >>",
        PAINT,
        vec![
            obj(ALPHA),
            obj("<< /Type /Annot /Subtype /Square /Rect [20 20 60 60] /F 4 \
                 /AP << /N 7 0 R >> >>"),
            stream_object(
                b"/K gs 0 0 0 1 k 0 0 40 40 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
            ),
            obj("<< /Type /ExtGState /LW 2 >>"),
        ],
    );
    let flatten = params();
    let (_, output) = flattened(&objects, &flatten);
    let page = output.page(1).expect("page").expect("is readable");
    let Some(Object::Dict(resources)) = page.dict().get(b"Resources") else {
        panic!("direct /Resources");
    };
    let Some(Object::Dict(states)) = resources.get(b"ExtGState") else {
        panic!("/ExtGState is moved");
    };
    assert_eq!(states.get(b"K"), Some(&Object::Ref(common::id(8))));
    assert!(
        states.get(b"G").is_none(),
        "/G is not taken by the appearance"
    );
    let mut options = sweep(&flatten);
    options.annotations = ifpdf_model::AnnotationChoice::Print;
    common::same_plates(
        &plates_with(&open(&objects), &options),
        &plates_with(&output, &options),
    );
}

#[test]
fn raster_limits_refuse_before_writing() {
    // T16: `pixels` per page, `bytes` per document — `flatten.limit`, the document as before.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >>",
        PAINT,
        vec![obj(ALPHA)],
    );
    for (pixels, bytes) in [(9_999, u64::MAX), (u64::MAX, 10)] {
        let mut doc = open(&objects);
        let limits = ifpdf_flatten::Limits {
            pixels,
            bytes,
            ..common::limits()
        };
        let error = ifpdf_flatten::flatten(&mut doc, &params(), &limits).expect_err("limit");
        assert_eq!(error.code, error::LIMIT, "{error}");
        assert!(common::changed(&doc).is_empty());
    }
}

#[test]
fn broken_input_is_an_error() {
    // Principle 7: a broken content stream of a page to flatten — an error, not a panic.
    let objects = doc(
        "/MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> /XObject << /F 6 0 R >> >>",
        "/G gs /F Do",
        vec![
            obj(ALPHA),
            stream_object(
                b"\x78\x9c garbage",
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Filter /FlateDecode",
            ),
        ],
    );
    let mut doc = open(&objects);
    let error = ifpdf_flatten::flatten(&mut doc, &params(), &common::limits())
        .expect_err("a broken form stream is an error");
    // A form stream is not read: a kernel code with the object number and the page; the document as
    // before.
    assert_eq!(error.code, "pdf.malformed");
    assert_eq!(error.object.map(|id| id.num), Some(6));
    assert_eq!(error.pages.first().map(|(page, _)| *page), Some(0));
    assert!(common::changed(&doc).is_empty());
}
