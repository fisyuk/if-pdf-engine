//! A transparency value given by a reference is read as the direct one, at the end of its chain
//! of references (ISO 32000-2 §7.3.10); a `null` and a reference to an undefined object are an
//! absent key (§7.3.7). `common` checks every outcome: the output drawn is the source drawn.
mod common;

use common::{id, limits, obj, open, params, single};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{Detection, Limits, Reason, Report, detect, error};
use ifpdf_model::Name;

/// What stands for `V` in a page: the value itself, or the first of `links` references to it. The
/// objects of the chain follow `objects`.
fn given(objects: &[Vec<u8>], value: &str, links: usize) -> Vec<Vec<u8>> {
    let first = objects.len() + 1;
    let text = match links {
        0 => value.to_string(),
        _ => format!("{first} 0 R"),
    };
    let put = |object: &Vec<u8>| {
        // A `V` of its own in the dictionary; the data of the streams here have none.
        let Some(at) = object.windows(3).position(|bytes| bytes == b" V ") else {
            return object.clone();
        };
        [&object[..=at], text.as_bytes(), &object[at + 2..]].concat()
    };
    let mut out: Vec<Vec<u8>> = objects.iter().map(put).collect();
    for link in 1..links {
        out.push(obj(&format!("{} 0 R", first + link)));
    }
    if links > 0 {
        out.push(obj(value));
    }
    out
}

fn detected(objects: &[Vec<u8>]) -> Detection {
    detect(&open(objects), 0, &limits()).expect("detection")
}

/// Detection and report of the page, its output checked by `common`.
fn converted(objects: &[Vec<u8>]) -> (Detection, Report) {
    let detection = detected(objects);
    let (report, _) = if detection.transparent() {
        common::flattened(objects, &params())
    } else {
        common::neutralized(objects)
    };
    (detection, report)
}

/// A cyan square and one over it painted with the shading pattern 5, its `/ExtGState` `state`.
/// Object 6 is the group of a soft mask.
fn pattern(state: &str) -> Vec<Vec<u8>> {
    single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "1 0 0 0 k 10 10 50 50 re f /Pattern cs /P scn 30 30 50 50 re f",
        vec![
            obj(&format!(
                "<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 \
                 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [0 1 0 0] /C1 [0 1 1 0] /N 1 >> >> /ExtGState {state} >>"
            )),
            stream_object(
                b"0.4 g 0 0 100 100 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Group << /S /Transparency /CS /DeviceGray >>",
            ),
        ],
    )
}

/// The state of a shading pattern with a value of every kind behind one, two and four references is
/// the transparent state of the direct value: the page becomes the same raster. Catches a pattern
/// painted opaque with no message.
#[test]
fn a_pattern_state_by_references_is_the_direct_one() {
    for (state, value) in [
        ("<< /ca V >>", "0.5"),
        ("<< /CA V >>", "0"),
        ("<< /BM V >>", "/Multiply"),
        ("<< /BM V >>", "[/Foo /Multiply]"),
        ("<< /BM [/Foo V ] >>", "/Multiply"),
        ("<< /SMask V >>", "<< /S /Luminosity /G 6 0 R >>"),
        ("V", "<< /ca 0.5 >>"),
    ] {
        let page = pattern(state);
        let (direct, _) = converted(&given(&page, value, 0));
        let sign = Reason::PatternState {
            pattern: Some(id(5)),
        };
        assert_eq!(direct.content, vec![sign], "{state} {value}");
        for links in [1, 2, 4] {
            let (by, _) = converted(&given(&page, value, links));
            assert_eq!(by, direct, "{state} {value}: {links}");
        }
    }
}

/// The state of a direct pattern is read at every drawing with it, so the items of its `/BM` count
/// against `Limits::walk`: references, and the names of an array that is itself given by one.
/// Catches a small file that reads items without end.
#[test]
fn items_by_references_are_under_the_limit() {
    let direct = String::from_utf8(pattern("<< /BM 5 0 R >>").remove(4)).unwrap();
    for item in ["6 0 R ", "/Foo "] {
        let page = single(
            "",
            &format!("/Resources << /Pattern << /P {direct} >> >>"),
            &format!("/Pattern cs /P scn {}", "0 0 9 9 re f ".repeat(40)),
            vec![obj(&format!("[{}]", item.repeat(40))), obj("/Foo")],
        );
        let walk = |walk| detect(&open(&page), 0, &Limits { walk, ..limits() });
        assert_eq!(walk(1599).expect_err(item).code, error::LIMIT);
        assert_eq!(walk(1600).expect(item), Detection::default());
    }
}

/// An image 5 with `keys`; object 6 is a mask. `data` are its samples.
fn image(keys: &str, data: &[u8]) -> Vec<Vec<u8>> {
    single(
        "",
        "/Resources << /XObject << /I 5 0 R >> >>",
        "1 0 0 0 k 10 10 50 50 re f q 50 0 0 50 30 30 cm /I Do Q",
        vec![
            stream_object(data, &format!("/Type /XObject /Subtype /Image {keys}")),
            stream_object(
                &[0x80],
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
            ),
        ],
    )
}

const CMYK: &str = "/Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8";

/// The mask of an image behind a chain is the mask; `/SMaskInData` by a reference is the direct
/// one, and has a meaning for a JPX image alone (ISO 32000-2, Table 87). Catches an image taken for
/// opaque, and a page made a raster for a key without a meaning.
#[test]
fn an_image_mask_by_references_is_the_direct_one() {
    let sign = vec![Reason::ImageMask { image: id(5) }];
    let masked = image(&format!("{CMYK} /SMask V "), &[0, 255, 0, 0]);
    for links in [1, 2, 4] {
        // The value is a stream, an object of its own: object 6 stands at the end of the chain.
        let page = given(&masked, "6 0 R", links - 1);
        let (by, _) = converted(&page);
        assert_eq!(by.content, sign, "/SMask: {links}");
    }
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-jpx/tests/fixtures/cmyk8_53.jp2"
    );
    let data = std::fs::read(file).expect("the fixture");
    let keys = "/Width 40 /Height 30 /Filter /JPXDecode /SMaskInData V ";
    // Any integer but 0 counts, as for the readers of the image.
    for (value, links) in [("1", 0), ("1", 1), ("1", 2), ("-1", 0)] {
        // The renderer reads no alpha of a JPX, so there is no raster to check: the sign alone.
        let by = detected(&given(&image(keys, &data), value, links));
        assert_eq!(by.content, sign, "/SMaskInData {value}: {links}");
    }
    for links in [0, 1] {
        let keys = format!("{CMYK} /SMaskInData V ");
        let (by, report) = converted(&given(&image(&keys, &[0, 255, 0, 0]), "1", links));
        assert_eq!(by, Detection::default(), "no JPX: {links}");
        assert_eq!(report, Report::default(), "no JPX: {links}");
    }
}

/// A value that is no transparency stays as it is written: 1, `/Normal`, `/None`, another `/S` by a
/// reference, a `null`, a reference to nothing and a ring of references. Catches an object changed
/// that nobody asked to change.
#[test]
fn a_value_that_is_no_transparency_is_not_rewritten() {
    const NOTHING: [&str; 4] = ["null", "99 0 R", "13 0 R", "14 0 R"];
    let nothing = NOTHING.map(|value| [value; 4]);
    for [one, normal, none, group] in [["9 0 R", "10 0 R", "11 0 R", "12 0 R"]]
        .into_iter()
        .chain(nothing)
    {
        let page = single(
            "",
            "/Resources << /ExtGState << /G 5 0 R >> /XObject << /I 6 0 R /F 7 0 R >> >> \
             /Annots [8 0 R]",
            "0 0 0 1 k 10 10 50 50 re f",
            vec![
                obj(&format!(
                    "<< /Type /ExtGState /ca {one} /CA {one} /BM {normal} /SMask {none} >>"
                )),
                stream_object(
                    &[0, 0, 0, 0],
                    &format!("/Type /XObject /Subtype /Image {CMYK} /SMask {none}"),
                ),
                stream_object(
                    b"",
                    &format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Group {group}"),
                ),
                obj(&format!(
                    "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA {one} \
                     /BM {normal} >>"
                )),
                obj("1.0"),
                obj("/Normal"),
                obj("/None"),
                obj("<< /S 10 0 R >>"),
                obj("99 0 R"),
                obj("14 0 R"),
            ],
        );
        let (report, _) = common::neutralized(&page);
        assert_eq!(report, Report::default(), "{one}");
    }
}

/// A value that cannot be read, an empty object or one nested too deeply, is no neutral one: the key
/// that names it goes, as a wrong value does. Catches a file that converted before and is refused:
/// for the read, or at writing for the broken object it keeps.
#[test]
fn a_value_that_cannot_be_read_goes() {
    for bad in [String::new(), "[".repeat(70) + &"]".repeat(70)] {
        let page = single(
            "",
            "/Resources << /ExtGState << /G 5 0 R >> /Pattern << /P 7 0 R >> >>",
            "0 0 0 1 k 10 10 50 50 re f",
            vec![
                obj("<< /Type /ExtGState /ca 6 0 R >>"),
                obj(&bad),
                obj("<< /Type /Pattern /PatternType 2 /ExtGState << /CA 6 0 R /BM 6 0 R >> >>"),
            ],
        );
        let (report, output) = common::neutralized(&page);
        let gone = [(5, "ca"), (7, "BM"), (7, "CA")].map(|(num, key)| (id(num), Name::new(key)));
        assert_eq!(report.neutralized, gone, "{bad}");
        assert!(output.get(id(6)).expect("reading").is_none());
    }
}

/// A page with a transparency key in every place of the walk, none of them used. `by` writes a
/// value, or the reference that stands for it.
fn every_place(by: &mut dyn FnMut(&str) -> String) -> Vec<Vec<u8>> {
    let image = "/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8";
    single(
        &format!("/AcroForm {}", by("17 0 R")),
        &format!(
            "/Resources << /ExtGState {} /XObject << /F 6 0 R /I {} /J 19 0 R >> \
             /Pattern << /P 9 0 R >> /Font << /T {} >> >> /Annots [12 0 R]",
            by("11 0 R"),
            by("7 0 R"),
            by("14 0 R")
        ),
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(&format!(
                "<< /Type /ExtGState /ca {} /BM {} /SMask {} >>",
                by("0.5"),
                by("[/Multiply]"),
                by("<< /S /Luminosity /G 6 0 R >>")
            )),
            stream_object(
                b"",
                &format!(
                    "/Type /XObject /Subtype {} /BBox [0 0 9 9] /Group {}",
                    by("/Form"),
                    by("<< /S /Transparency >>")
                ),
            ),
            stream_object(
                &[0x80],
                &format!("/Subtype {} {image} /SMask {}", by("/Image"), by("8 0 R")),
            ),
            stream_object(&[0x80], &format!("/Type /XObject /Subtype /Image {image}")),
            obj(&format!(
                "<< /Type /Pattern /PatternType {} /Shading << /ShadingType 2 \
                 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >> >> /ExtGState {} >>",
                by("2"),
                by("10 0 R")
            )),
            obj(&format!("<< /CA {} >>", by("0.5"))),
            obj("<< /G 5 0 R >>"),
            obj(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA {} \
                 /AP << /N {} >> >>",
                by("0.5"),
                by("13 0 R")
            )),
            common::form(
                "<< /ExtGState << /G 16 0 R >> >>",
                "0 0 0 1 k 0 0 40 40 re f",
            ),
            obj(&format!(
                "<< /Type /Font /Subtype {} /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
                 /CharProcs << >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                 /FirstChar 97 /LastChar 97 /Widths [10] /Resources {} >>",
                by("/Type3"),
                by("15 0 R")
            )),
            obj("<< /ExtGState << /H << /ca 0 >> >> >>"),
            obj(&format!("<< /BM {} >>", by("/Screen"))),
            obj(&format!("<< /Fields [] /DR {} >>", by("18 0 R"))),
            obj("<< /ExtGState << /D << /ca 0.3 >> >> >>"),
            stream_object(
                &[0],
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter {} /SMaskInData {}",
                    by("/JPXDecode"),
                    by("1")
                ),
            ),
        ],
    )
}

/// A transparent value by a reference is rewritten in the dictionary that names it, and the
/// dictionary is found behind a chain too; `common` checks that no other object changes, the one
/// the reference leads to among them. Catches the key left where the walk stops at a chain, and
/// an edit of an object others may use.
#[test]
fn every_place_by_references_is_rewritten_as_the_direct_one() {
    let keys = |objects: &[Vec<u8>]| {
        let (report, _) = common::neutralized(objects);
        let key = |key: &[u8]| String::from_utf8_lossy(key).into_owned();
        let keys = report.neutralized.iter();
        keys.map(|(holder, name)| (holder.num, key(name.as_bytes())))
            .collect::<Vec<_>>()
    };
    let direct = every_place(&mut |value| value.to_string());
    let mut chains: Vec<Vec<u8>> = Vec::new();
    let mut by = every_place(&mut |value| {
        let first = direct.len() + chains.len() + 1;
        chains.extend([obj(&format!("{} 0 R", first + 1)), obj(value)]);
        format!("{first} 0 R")
    });
    by.append(&mut chains);
    let expected = [
        (5, "BM"),
        (5, "SMask"),
        (5, "ca"),
        (6, "Group"),
        (7, "SMask"),
        (10, "CA"),
        (12, "CA"),
        (15, "ca"),
        (16, "BM"),
        (18, "ca"),
        (19, "SMaskInData"),
    ]
    .map(|(holder, key)| (holder, key.to_string()));
    assert_eq!(keys(&direct), expected);
    assert_eq!(keys(&by), expected);
}
