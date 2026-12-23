//! Chains of references (ISO 32000-1, 7.3.10): a file whose references each lead through two more
//! objects is judged and converted as the same file without them.
mod common;

use common::content::{catalogued, file, form, report, stream};
use common::fonts::{SANS, char_width};
use common::{ID, pdf};
use ifpdf_conform::{Limits, Part, Report};
use ifpdf_cos::{Bytes, Layout, ObjId, Object, Put, SaveOptions};
use ifpdf_model::Document;
use ifpdf_pdfa::{A1B, A2A, A2B, A3B, Converted, DeviceDefaults, PdfaTarget, Policy};

const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).expect("opens")
}

/// `bytes` with each reference of its objects led through two new objects, all laid out alike.
/// The objects keep their numbers, so a finding on the twin names the same object.
fn chained(bytes: &[u8]) -> Vec<u8> {
    fn lead(object: &mut Object, links: &std::collections::BTreeMap<ObjId, ObjId>) {
        match object {
            Object::Ref(id) => *id = *links.get(id).unwrap_or(id),
            Object::Array(items) => items.iter_mut().for_each(|item| lead(item, links)),
            Object::Dict(dict) => *dict = led(dict, links),
            _ => {}
        }
    }
    fn led(
        dict: &ifpdf_cos::Dict,
        links: &std::collections::BTreeMap<ObjId, ObjId>,
    ) -> ifpdf_cos::Dict {
        let mut out = ifpdf_cos::Dict::default();
        for (key, value) in dict.iter() {
            let mut value = value.clone();
            // The page tree and the length of a stream are read by the model, not by the check.
            if !matches!(key.as_bytes(), b"Kids" | b"Parent" | b"Pages" | b"Length") {
                lead(&mut value, links);
            }
            out.insert(key.clone(), value);
        }
        out
    }
    let mut doc = open(bytes);
    let ids: Vec<ObjId> = (1..doc.store().next_id().num)
        .map(|num| ObjId::new(num, 0))
        .collect();
    doc.batch(|batch| {
        let mut links = std::collections::BTreeMap::new();
        for id in &ids {
            let second = batch.add(Put::Object(Object::Ref(*id)))?;
            links.insert(*id, batch.add(Put::Object(Object::Ref(second)))?);
        }
        for id in &ids {
            batch.edit(*id, |put| {
                match put {
                    Put::Object(object) => lead(object, &links),
                    Put::Stream { dict, .. } => *dict = led(dict, &links),
                }
                Ok(())
            })?;
        }
        Ok::<_, ifpdf_model::Error>(())
    })
    .expect("leads the references");
    plain(&doc)
}

/// The bytes of `doc` with a classic table and no object streams.
fn plain(doc: &Document) -> Vec<u8> {
    let options = SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    };
    doc.save(&options).expect("saves").bytes.to_vec()
}

/// Rule, object, key and text of each finding and the rules not checked.
fn judged(report: &Report) -> Vec<String> {
    let mut out: Vec<String> = report
        .findings
        .iter()
        .map(|found| {
            format!(
                "{} {:?} {:?} {}",
                found.rule, found.place.object, found.place.key, found.text
            )
        })
        .chain(
            report
                .unchecked
                .iter()
                .map(|rule| format!("unchecked {} {}", rule.rule, rule.reason)),
        )
        .collect();
    out.sort();
    out
}

fn rules(report: &Report) -> Vec<&'static str> {
    let mut out: Vec<_> = report.findings.iter().map(|found| found.rule).collect();
    out.sort_unstable();
    out
}

fn convert(bytes: &[u8], part: &'static Part, policy: Policy) -> Result<Converted, String> {
    let target = PdfaTarget {
        part,
        policy,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten: None,
        fonts: None,
    };
    ifpdf_pdfa::convert(&mut open(bytes), &target, &Limits::default())
        .map_err(|error| error.message)
}

/// `/Annots` lists it behind two references, and its own keys stand behind two.
///
fn annotated(entry: &str) -> Vec<u8> {
    file(
        "",
        &format!("/Resources << >> /Annots [{entry}]"),
        b"0 g",
        vec![
            b"6 0 R".to_vec(),
            b"<< /Type /Annot /Subtype 7 0 R /Rect [10 10 20 20] /F 9 0 R /CA 11 0 R /C [0 1 0] \
              /AP 13 0 R >>"
                .to_vec(),
            b"8 0 R".to_vec(),
            b"/Square".to_vec(),
            b"10 0 R".to_vec(),
            b"6".to_vec(),
            b"12 0 R".to_vec(),
            b"0.5".to_vec(),
            b"14 0 R".to_vec(),
            b"<< /N 15 0 R /D 17 0 R >>".to_vec(),
            b"16 0 R".to_vec(),
            b"17 0 R".to_vec(),
            form("/Interpolate true", b"0 0 1 rg 0 0 9 9 re f"),
        ],
    )
}

/// An annotation behind two references in `/Annots`, with its `/Subtype`, `/F`, `/CA` and `/AP`
/// behind two: every rule judges it as the same annotation written in the array. Catches the claim
/// of PDF/A for a file whose annotations the check passed over.
#[test]
fn an_annotation_behind_two_references() {
    let direct = "<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 6 /CA 0.5 /C [0 1 0] \
                  /AP << /N 17 0 R /D 17 0 R >> >>";
    for (part, named) in [
        (
            &A1B,
            &[
                "pdfa1:6.5.3-1",
                "pdfa1:6.5.3-2",
                "pdfa1:6.5.3-3",
                "pdfa1:6.5.3-4",
            ][..],
        ),
        (&A2B, &["pdfa2:6.3.2-2", "pdfa2:6.3.3-2"]),
        (&A3B, &["pdfa3:6.3.2-2", "pdfa3:6.3.3-2"]),
    ] {
        let found = rules(&report(&annotated("5 0 R"), part));
        assert_eq!(
            found,
            rules(&report(&annotated(direct), part)),
            "{}",
            part.name
        );
        // Two names of one annotation: judged once.
        assert_eq!(rules(&report(&annotated("5 0 R 6 0 R"), part)), found);
        for rule in named {
            assert_eq!(
                found.iter().filter(|id| *id == rule).count(),
                1,
                "{rule}: {found:?}"
            );
        }
    }
}

/// A ring of references stands for nothing: an image whose `/OPI` starts one is judged as the image
/// without the key. Catches a hang and a link read as a value.
#[test]
fn a_ring_is_no_value() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray";
    let file = |key: &str| {
        let image = stream(&format!("{image} {key}"), b"a");
        let extras = [image, b"7 0 R".to_vec(), b"6 0 R".to_vec()];
        page_by(0, ("", "/XObject << /I 5 0 R >>", "/I Do"), &extras)
    };
    for part in [&A1B, &A2B, &A3B] {
        let found = judged(&report(&file("/OPI 6 0 R"), part));
        assert_eq!(found, judged(&report(&file(""), part)), "{}", part.name);
    }
}

/// The judgement and the conversion of `plain` and of the same file by chains, for each part; with
/// the policy `Remove` the claim holds after the steps `repaired`, or the file is refused (`None`).
fn same_by_chains(name: &str, plain: &[u8], parts: &[(&'static Part, Option<&[&str]>)]) {
    let chained = chained(plain);
    let plain = self::plain(&open(plain));
    for (part, repaired) in parts {
        let one = judged(&report(&plain, part));
        assert_eq!(
            judged(&report(&chained, part)),
            one,
            "{name}, {}",
            part.name
        );
        for policy in [Policy::Keep, Policy::Remove] {
            let done = |bytes: &[u8]| {
                convert(bytes, part, policy).map(|done| (done.claimable, done.fixed, done.removed))
            };
            assert_eq!(
                done(&chained),
                done(&plain),
                "{name}, {} {policy:?}",
                part.name
            );
            if policy == Policy::Remove {
                let steps = done(&plain).map(|(claimable, fixed, removed)| {
                    assert!(claimable, "{name}, {}", part.name);
                    let steps: Vec<_> =
                        fixed.iter().chain(&removed).map(|step| step.kind).collect();
                    steps
                });
                assert_eq!(
                    steps.as_deref().ok(),
                    *repaired,
                    "{name}, {}: {steps:?}",
                    part.name
                );
            }
        }
    }
}

/// A file whose references lead through chains is judged and converted as the same file without
/// them: the same findings at the same objects, the same repairs, the same refusal. Each file holds
/// the places of one walk of the check and of the steps that repair them. Catches a place that reads
/// one reference, and a set of objects seen that holds the number of a link.
#[test]
fn chains_change_no_judgement() {
    let parts = [(&A1B, None), (&A2B, None), (&A3B, None)];
    same_by_chains("annotation", &annotated("6 0 R"), &parts);
    let catalog = "/OutputIntents [9 0 R 10 0 R] /AcroForm 11 0 R /Outlines 13 0 R /OpenAction 15 0 R \
                   /OCProperties 16 0 R /Names 21 0 R /Perms 24 0 R /AA 27 0 R";
    let objects = vec![
        stream("/N 3 /Alternate /DeviceRGB", SRGB),
        stream("/N 3", SRGB),
        b"null".to_vec(),
        b"null".to_vec(),
        b"<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile 5 0 R >>".to_vec(),
        b"<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile 6 0 R >>".to_vec(),
        b"<< /Fields 12 0 R /NeedAppearances true >>".to_vec(),
        b"[28 0 R 28 0 R]".to_vec(),
        b"<< /First 14 0 R /Last 14 0 R >>".to_vec(),
        b"<< /Title (a) /A 15 0 R /Next 14 0 R >>".to_vec(),
        b"<< /S /URI /URI (a) /Next 29 0 R >>".to_vec(),
        b"<< /OCGs 17 0 R /D 18 0 R /Configs 19 0 R >>".to_vec(),
        b"[20 0 R 30 0 R]".to_vec(),
        b"<< /Order 31 0 R >>".to_vec(),
        b"[36 0 R 32 0 R]".to_vec(),
        b"<< /Type /OCG /Name (a) >>".to_vec(),
        b"<< /EmbeddedFiles 22 0 R >>".to_vec(),
        b"<< /Names 23 0 R >>".to_vec(),
        b"[(a) 33 0 R]".to_vec(),
        b"<< /DocMDP 25 0 R /Other 25 0 R >>".to_vec(),
        b"<< /Reference 26 0 R /ByteRange [0 1 2 3] >>".to_vec(),
        b"[<< /DigestMethod /MD5 >>]".to_vec(),
        b"<< /WC 29 0 R >>".to_vec(),
        b"<< /T (f) /FT /Btn /AA 27 0 R /Kids 12 0 R >>".to_vec(),
        b"<< /S /JavaScript /JS (a) >>".to_vec(),
        b"<< /Type /OCG /Name (b) >>".to_vec(),
        b"[20 0 R]".to_vec(),
        b"<< /Name (b) /Order 31 0 R >>".to_vec(),
        b"<< /Type /Filespec /F (a) /EF 34 0 R >>".to_vec(),
        b"<< /F 35 0 R >>".to_vec(),
        stream("/Type /EmbeddedFile", b"a"),
        b"<< /Order 31 0 R >>".to_vec(),
    ];
    // `/Perms` is a signature, which no conversion touches.
    for (catalog, repairable) in [
        (catalog.to_owned(), false),
        (catalog.replace("/Perms 24 0 R", ""), true),
    ] {
        let input = catalogued(&catalog, "", "/Resources << >>", b"", objects.clone());
        let steps: Option<&[&str]> =
            repairable.then_some(&["xmp", "files", "profile", "layers", "actions", "keys"]);
        same_by_chains(
            "catalog",
            &input,
            &[(&A1B, None), (&A2B, None), (&A3B, steps)],
        );
    }
    let page = "/Annots 5 0 R /AA 27 0 R /Resources << /ExtGState << /G 8 0 R /H 8 0 R >> \
                /XObject << /I 9 0 R /F 12 0 R /S 13 0 R >> /ColorSpace << /C 14 0 R /D 16 0 R >> \
                /Pattern << /P 18 0 R /Q 20 0 R >> /Font << /T 22 0 R >> >>";
    let input = file(
        "",
        page,
        b"/G gs /H gs /I Do /F Do /S Do /C cs 1 scn 0 0 9 9 re f /D cs 1 scn 0 0 9 9 re f /Pattern cs \
          /P scn 0 0 9 9 re f /Q scn 0 0 9 9 re f BT /T 9 Tf <0001> Tj ET",
        vec![
            b"[6 0 R 6 0 R]".to_vec(),
            b"<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] /F 0 /A 29 0 R /AP 7 0 R >>".to_vec(),
            b"<< /N 12 0 R >>".to_vec(),
            b"<< /TR2 /Identity /HT 30 0 R /RI /Other /BM /Other /SMask << /S /Alpha /G 12 0 R >> >>"
                .to_vec(),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
                 14 0 R /SMask 10 0 R /Mask 11 0 R",
                b"a",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
                 /DeviceGray /Interpolate true",
                b"a",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent \
                 8 /OPI << >>",
                b"a",
            ),
            form("/Ref << >> /Group 31 0 R /Metadata 35 0 R", b"0 0 1 rg 0 0 1 1 re f"),
            form("/PS 12 0 R", b"/Unknown gs"),
            b"[/ICCBased 15 0 R]".to_vec(),
            stream("/N 1", b"not a profile"),
            b"[/Separation /Ink 17 0 R 32 0 R]".to_vec(),
            b"/DeviceCMYK".to_vec(),
            b"<< /PatternType 2 /Shading 19 0 R /ExtGState 8 0 R >>".to_vec(),
            b"<< /ShadingType 2 /ColorSpace 17 0 R /Coords [0 0 9 0] /Function 32 0 R >>".to_vec(),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 \
                 /Resources 21 0 R",
                b"1 0 0 rg 0 0 1 1 re f",
            ),
            b"<< >>".to_vec(),
            b"<< /Type /Font /Subtype /Type0 /BaseFont /A /Encoding 33 0 R /DescendantFonts 23 0 R >>"
                .to_vec(),
            b"[24 0 R]".to_vec(),
            b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /A /CIDSystemInfo 34 0 R \
              /FontDescriptor 25 0 R >>"
                .to_vec(),
            b"<< /Type /FontDescriptor /FontName /A /Flags 4 /FontFile2 26 0 R /CIDSet 26 0 R >>"
                .to_vec(),
            stream("", b"not a font"),
            b"<< /O 28 0 R >>".to_vec(),
            b"[29 0 R]".to_vec(),
            b"<< /S /Launch >>".to_vec(),
            b"<< /Type /Halftone /HalftoneType 5 /HalftoneName (a) /Default 36 0 R /Red 36 0 R >>"
                .to_vec(),
            b"<< /S /Transparency /CS 17 0 R >>".to_vec(),
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>".to_vec(),
            stream("/Type /CMap /CMapName /A /WMode 1", b"1 begincodespacerange"),
            b"<< /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >>".to_vec(),
            stream("/Type /Metadata /Subtype /XML", b"not a packet"),
            b"<< /Type /Halftone /HalftoneType 3 /TransferFunction /Identity >>".to_vec(),
        ],
    );
    same_by_chains("page", &input, &parts);
    let input = catalogued(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile 5 0 R >>]",
        "",
        "/Annots 6 0 R /AA 17 0 R /Resources << /ExtGState << /G 11 0 R >> /XObject << /I 14 0 R >> \
         /Pattern << /P 19 0 R >> /ColorSpace 21 0 R >>",
        b"/G gs /I Do /Pattern cs /P scn 0 0 9 9 re f",
        vec![
            stream("/N 3", SRGB),
            b"[7 0 R 7 0 R 9 0 R 10 0 R]".to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 0 /CA 1 /AP 8 0 R /Popup 10 0 R >>"
                .to_vec(),
            b"<< /N 16 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (w) /Rect [0 0 9 9] /F 4 /A 18 0 R /AP 8 0 R >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [0 0 9 9] /F 28 >>".to_vec(),
            b"<< /TR2 /Identity /HT 12 0 R /RI /Other >>".to_vec(),
            b"<< /Type /Halftone /HalftoneType 5 /Default 13 0 R >>".to_vec(),
            b"<< /Type /Halftone /HalftoneType 1 /HalftoneName (a) >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
                 /DeviceRGB /Intent /Other /OPI << >> /Mask 15 0 R",
                b"abc",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent \
                 1 /Interpolate true",
                b"a",
            ),
            form("", b"1 0 0 rg 0 0 1 1 re f"),
            b"<< /O 18 0 R >>".to_vec(),
            b"<< /S /Launch >>".to_vec(),
            b"<< /PatternType 2 /Shading 20 0 R >>".to_vec(),
            b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 9 0] /Function << /FunctionType \
              2 /Domain [0 1] /C0 [0 0 0] /C1 [0 0 1] /N 1 >> >>"
                .to_vec(),
            b"<< /DefaultRGB [/ICCBased 5 0 R] >>".to_vec(),
        ],
    );
    let steps: Option<&[&str]> =
        Some(&["xmp", "keys", "shadings", "annotations", "actions", "keys"]);
    same_by_chains(
        "repaired page",
        &input,
        &[(&A1B, steps), (&A2B, steps), (&A3B, steps)],
    );
}

/// A page of `resources` with `content`; `catalog` — keys of the catalog, the objects `extras` from
/// number 5. A value between `{{` and `}}` stands behind `links` references, 0 — as written.
fn page_by(
    links: usize,
    (catalog, resources, content): (&str, &str, &str),
    extras: &[Vec<u8>],
) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend_from_slice(extras);
    // Marks stand in dictionaries, never in the data of a stream.
    let find = |body: &[u8], mark: &[u8]| {
        let data = body.windows(8).position(|at| at == b"\nstream\n");
        let head = &body[..data.unwrap_or(body.len())];
        head.windows(2).position(|pair| pair == mark)
    };
    for at in 0..objects.len() {
        while let Some(start) = find(&objects[at], b"{{") {
            let end = find(&objects[at], b"}}").expect("a closed mark");
            let mut value = objects[at][start + 2..end].to_vec();
            for _ in 0..links {
                objects.push(value);
                value = format!("{} 0 R", objects.len()).into_bytes();
            }
            objects[at].splice(start..end + 2, value);
        }
    }
    pdf(&objects, ID)
}

/// The marked values of [`page_by`] are judged behind one reference and behind two as where they
/// stand: the same findings, `named` among them.
fn same_behind_references(
    part: &'static Part,
    page: (&str, &str, &str),
    extras: &[Vec<u8>],
    named: &[&str],
) {
    let found = |links| report(&page_by(links, page, extras), part);
    let direct = found(0);
    for rule in named {
        assert!(rules(&direct).contains(rule), "{rule}: {direct:?}");
    }
    for links in [1, 2] {
        assert_eq!(judged(&found(links)), judged(&direct), "{links}");
    }
}

/// `checks/color.rs`: the family and the name of a Separation, the colourants and the attributes of
/// DeviceN, the `/Subtype` and the filter of an image. Catches a colour space passed over.
#[test]
fn names_of_colours_behind_references() {
    let tint = |n: usize, last: u8| {
        format!("<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0] /C1 [{n} 0 {last}] >>")
    };
    let image = "/Type /XObject /Subtype {{/Image}} /Width 1 /Height 1 /BitsPerComponent 8";
    let resources = format!(
        "/ColorSpace << /A [{{{{/Separation}}}} {{{{/Ink}}}} /DeviceRGB {}] \
         /B [/Separation /Ink {{{{/DeviceRGB}}}} {}] \
         /C [/DeviceN [{{{{/One}}}} /Spot] /DeviceRGB 7 0 R << /Subtype {{{{/NChannel}}}} \
         /Process << /ColorSpace /DeviceRGB /Components [{{{{/One}}}}] >> >>] >> \
         /XObject << /I 5 0 R /J 6 0 R >>",
        tint(1, 0),
        tint(1, 1)
    );
    same_behind_references(
        &A2B,
        (
            "",
            &resources,
            "/A cs 1 sc 0 0 9 9 re f /B cs 1 sc 0 0 9 9 re f /C cs 1 1 sc 0 0 9 9 re f /I Do /J Do",
        ),
        &[
            stream(&format!("{image} /ColorSpace /DeviceCMYK"), b"aaaa"),
            stream(&format!("{image} /Filter [{{{{/JPXDecode}}}}]"), b"a"),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
                b"{0}",
            ),
        ],
        &["pdfa2:6.2.4.4-2", "pdfa2:6.2.4.4-1", "pdfa2:6.2.4.3-3"],
    );
}

/// `checks/graphics.rs`: an item of `/Filter`. Catches a JPX image passed over in part 1.
#[test]
fn a_filter_behind_references() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter [{{/JPXDecode}}]";
    same_behind_references(
        &A1B,
        ("", "/XObject << /I 5 0 R >>", "/I Do"),
        &[stream(image, b"a")],
        &["pdfa1:5.1-1"],
    );
}

/// `checks/content/facts.rs`: the family of `/DefaultRGB`. Catches a default space passed over.
#[test]
fn the_family_of_a_default_space_behind_references() {
    same_behind_references(
        &A2B,
        (
            "",
            "/ColorSpace << /DefaultRGB [{{/ICCBased}} 5 0 R] >>",
            "0 0 1 rg 0 0 9 9 re f",
        ),
        &[stream("/N 3", SRGB)],
        &[],
    );
}

/// `checks/fonts.rs`: the items of `/Differences`. Catches a glyph named `.notdef` passed over.
#[test]
fn differences_behind_references() {
    let width = char_width(SANS, b'B');
    same_behind_references(
        &A2B,
        ("", "/Font << /F 5 0 R >>", "BT /F 9 Tf (B) Tj ET"),
        &[
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 66 \
                 /LastChar 66 /Widths [{width}] /FontDescriptor 6 0 R /Encoding << \
                 /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                 /Differences [{{{{66}}}} {{{{/.notdef}}}}] >> >>"
            )
            .into_bytes(),
            b"<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>"
                .to_vec(),
            stream(&format!("/Length1 {}", SANS.len()), SANS),
        ],
        &["pdfa2:6.2.11.6-2", "pdfa2:6.2.11.8-1"],
    );
}

/// `checks/structure.rs`: a standard type the role map sends on, the `/Type` of a marked content
/// reference. Catches a role passed over and a reference read as an element.
#[test]
fn roles_behind_references() {
    same_behind_references(
        &A2A,
        ("/MarkInfo << /Marked true >> /StructTreeRoot 5 0 R", "", ""),
        &[
            b"<< /Type /StructTreeRoot /K 6 0 R /RoleMap << /P {{/Own}} >> >>".to_vec(),
            b"<< /Type /StructElem /S /P /P 5 0 R /K [<< /Type {{/MCR}} /MCID 0 /S /Odd >>] >>"
                .to_vec(),
        ],
        &["pdfa2:6.7.3.4-3"],
    );
}

/// `checks/structure.rs`: the kids of an element, and of the root, in an array of its own. Catches
/// the elements below such an array passed over.
#[test]
fn an_array_of_kids_behind_references() {
    same_behind_references(
        &A2A,
        ("/MarkInfo << /Marked true >> /StructTreeRoot 5 0 R", "", ""),
        &[
            b"<< /Type /StructTreeRoot /K {{[6 0 R << /S /First /Lang (?) >>]}} >>".to_vec(),
            b"<< /S /P /P 5 0 R /K {{[7 0 R << /S /Second >>]}} >>".to_vec(),
            b"<< /S /Third /P 6 0 R >>".to_vec(),
        ],
        &["pdfa2:6.7.3.4-1", "pdfa2:6.7.4-1"],
    );
}

/// `convert/layers.rs`: the `/Order` array that lacks a layer is also `/OFF`, the `/OCGs` of an OCMD
/// or a set of `/RBGroups`. The three arrays stay as they are, so the same layers are drawn; the
/// configurations get the whole list. Catches the missing layer written into the shared array.
#[test]
fn an_order_array_shared_with_another_key() {
    let drawn = |doc: &Document| {
        let layers = doc.layers().expect("reads the layers");
        [5, 6, 7].map(|num| {
            let layer = Object::Ref(ObjId::new(num, 0));
            layers.visible(&layer).expect("a layer").value
        })
    };
    let arrays = |doc: &Document| {
        [8, 9, 10].map(|num| {
            let held = doc.get(ObjId::new(num, 0)).expect("reads").expect("held");
            format!("{:?}", held.body)
        })
    };
    // Every key by one reference; then `/Order` by three and the other keys by two.
    for ([off, member, group], [off_key, member_key, group_key]) in
        [([8, 9, 10], [8, 9, 10]), ([12, 14, 16], [11, 13, 15])]
    {
        let catalog = format!(
            "/OCProperties << /OCGs [5 0 R 6 0 R] /D << /Name (a) /Order {off} 0 R /OFF {off_key} 0 R \
             /RBGroups [{group_key} 0 R] >> /Configs [<< /Name (b) /Order {off} 0 R >> \
             << /Name (c) /Order {member} 0 R >> << /Name (d) /Order {group} 0 R >>] >>"
        );
        let mut extras = vec![
            b"<< /Type /OCG /Name (a) >>".to_vec(),
            b"<< /Type /OCG /Name (b) >>".to_vec(),
            format!("<< /Type /OCMD /OCGs {member_key} 0 R /P /AllOff >>").into_bytes(),
        ];
        extras.extend([
            b"[5 0 R]".to_vec(),
            b"[5 0 R]".to_vec(),
            b"[5 0 R]".to_vec(),
        ]);
        extras.extend([8, 11, 9, 13, 10, 15].map(|to| format!("{to} 0 R").into_bytes()));
        let input = page_by(0, (&catalog, "/Properties << /M 7 0 R >>", ""), &extras);
        let before = open(&input);
        let mut doc = open(&input);
        let target = PdfaTarget {
            part: &A2B,
            policy: Policy::Keep,
            output_intent: None,
            device_defaults: None,
            date: None,
            flatten: None,
            fonts: None,
        };
        let done = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
        assert!(rules(&done.before).contains(&"pdfa2:6.9-3"), "{off}");
        assert!(done.claimable, "{off}: {:?}", done.after.findings);
        assert_eq!(drawn(&before), [false, true, true], "{off}");
        assert_eq!(drawn(&doc), drawn(&before), "{off}");
        assert_eq!(arrays(&doc), arrays(&before), "{off}");
    }
}

/// `convert/shadings.rs`: a page and a form name one shading pattern, each under a `/DefaultRGB` of
/// its own that leads to one profile, or to one space, by another name. The shading gets that space,
/// as where both use one name. Catches two names of one space taken for two spaces.
#[test]
fn one_default_space_by_two_names() {
    let converted = |outer: &str, inner: &str| {
        let input = page_by(
            0,
            (
                "",
                &format!(
                    "/ColorSpace << /DefaultRGB {outer} >> /Pattern << /P 8 0 R >> \
                     /XObject << /F 9 0 R >>"
                ),
                "/Pattern cs /P scn 0 0 9 9 re f /F Do",
            ),
            &[
                stream("/N 3", SRGB),
                b"5 0 R".to_vec(),
                b"[/ICCBased 5 0 R]".to_vec(),
                b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB \
                  /Coords [0 0 9 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] \
                  /C1 [0 0 1] /N 1 >> >> >>"
                    .to_vec(),
                form(
                    &format!(
                        "/Resources << /ColorSpace << /DefaultRGB {inner} >> \
                         /Pattern << /P 8 0 R >> >>"
                    ),
                    b"/Pattern cs /P scn 0 0 9 9 re f",
                ),
                b"7 0 R".to_vec(),
            ],
        );
        convert(&input, &A2B, Policy::Keep).map(|done| (done.claimable, done.fixed))
    };
    for (one, other) in [
        ("[/ICCBased 5 0 R]", "[/ICCBased 6 0 R]"),
        ("7 0 R", "10 0 R"),
    ] {
        let same = converted(one, one);
        assert!(
            same.as_ref().is_ok_and(|(claimable, _)| *claimable),
            "{same:?}"
        );
        assert_eq!(converted(one, other), same, "{one} {other}");
    }
}

/// `convert/fields.rs`: `/DefaultRGB` goes to the resources a page inherits from the node `/Parent`
/// leads to. Catches the edit of a link, which changes nothing and is reported as done.
#[test]
fn device_defaults_of_a_parent_behind_references() {
    let converted = |parent: &str| {
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << >> >>".to_vec(),
            format!("<< /Type /Page /Parent {parent} /MediaBox [0 0 99 99] /Contents 4 0 R >>")
                .into_bytes(),
            stream("", b"1 0 0 rg 0 0 9 9 re f"),
            b"2 0 R".to_vec(),
            b"5 0 R".to_vec(),
        ];
        let target = PdfaTarget {
            part: &A2B,
            policy: Policy::Keep,
            output_intent: None,
            device_defaults: Some(DeviceDefaults {
                rgb: Some(Bytes::from(SRGB.to_vec())),
                ..DeviceDefaults::default()
            }),
            date: None,
            flatten: None,
            fonts: None,
        };
        let mut doc = open(&pdf(&objects, ID));
        let done = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
        (done.claimable, done.fixed, judged(&done.after))
    };
    let direct = converted("2 0 R");
    assert!(direct.0, "{direct:?}");
    assert_eq!(converted("6 0 R"), direct);
}
