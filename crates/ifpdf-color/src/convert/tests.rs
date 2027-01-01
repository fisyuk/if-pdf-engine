//! The shared link table of the converter: the weak file link record lives only as long as the
//! leaves of its converter, with a table as without one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ifpdf_content::{ColorSpace, Flow, Interpreter, Paint, PaintKind, Sink};
use ifpdf_model::{Bytes, Document};

use super::*;
use crate::testing;

/// The rows of image samples and the forks of the converter.
mod image_rows;

/// A store of a test: a map and the hits.
#[derive(Default)]
struct Store {
    links: Mutex<BTreeMap<LinkKey, SharedLink>>,
    hits: Mutex<u64>,
}

impl LinkStore for Store {
    fn get(&self, key: &LinkKey) -> Option<SharedLink> {
        let found = self.links.lock().unwrap().get(key).cloned();
        if found.is_some() {
            *self.hits.lock().unwrap() += 1;
        }
        found
    }

    fn put(&self, key: LinkKey, link: SharedLink, _bytes: u64) {
        self.links.lock().unwrap().insert(key, link);
    }
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A one-page file with one fill in `/ICCBased` of the CMYK profile `profile`.
fn file(profile: &[u8]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources << /ColorSpace << /P \
          [/ICCBased 5 0 R] >> >> /Contents 4 0 R>>"
            .to_vec(),
    );
    all.insert(4, stream("", b"/P cs 0.2 0.4 0.6 0.1 scn 0 0 1 1 re f"));
    all.insert(5, stream("/N 4", profile));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (number, body) in &all {
        offsets.push(out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f\r\n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size 6 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

#[derive(Default)]
struct Fills(Vec<(Arc<ColorSpace>, Vec<f32>)>);

impl Sink for Fills {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { fill: Some(_), .. } = paint.kind {
            let color = &paint.state.fill;
            let components = color.components.iter().map(|&c| c as f32).collect();
            self.0.push((color.space.clone(), components));
        }
        Flow::Continue
    }
}

/// K9: a converter on the plates paints the fill, its space record (the leaf and its link) is
/// dropped while the weak link record stays, and it paints the fill again: the second paint builds
/// the link again and charges `links`, with a table (served by it) as without one. The profile is
/// PSO: the default output profile is ISO coated, and a source equal to it takes no link.
#[test]
fn weak_link_record_not_kept_alive() {
    let profile = testing::recipe(testing::PSO);
    let doc = Document::open(
        Bytes::from(file(profile.bytes().unwrap())),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = crate::planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut fills = Fills::default();
    interpreter.run(&page, &mut fills).unwrap();
    let (space, components) = fills.0.pop().unwrap();
    assert!(matches!(&*space, ColorSpace::IccBased { .. }));

    let store = Arc::new(Store::default());
    let table = LinkTable::new(store.clone());
    let options = Options::default();
    let mut outputs = Vec::new();
    for table in [None, Some(table)] {
        let mut converter = Converter::with_table(&doc, &planes, &options, table).unwrap();
        assert!(matches!(converter.target, Target::Planes));
        let mut paint = || {
            let mut values = vec![0u16; planes.count()];
            converter
                .convert(
                    &space,
                    &components,
                    Intent::RelativeColorimetric,
                    &mut values,
                )
                .unwrap();
            values
        };
        let first = paint();
        drop(paint);
        let record = converter
            .cache
            .take(&Key::Space(Arc::as_ptr(&space) as usize));
        assert!(matches!(record, Some(Cached::Space(_))));
        drop(record);
        let mut values = vec![0u16; planes.count()];
        converter
            .convert(
                &space,
                &components,
                Intent::RelativeColorimetric,
                &mut values,
            )
            .unwrap();
        assert_eq!(first, values);
        assert_eq!(converter.spent().links, 2);
        outputs.push(values);
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(*store.hits.lock().unwrap(), 1);
}

/// A one-page file with a fill in Lab, with components beyond its `/Range`, and a fill in Indexed.
fn lab_file() -> Vec<u8> {
    let page =
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources << /ColorSpace << /L \
                 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] /I [/Indexed \
                 /DeviceRGB 3 <00000040408080C0C0FFFFFF>] >> >> \
                 /Contents 4 0 R>>";
    let body: [&[u8]; 4] = [
        b"<</Type /Catalog /Pages 2 0 R>>",
        b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
        page,
        &stream(
            "",
            b"/L cs 50 120 -140 scn 0 0 1 1 re f /I cs 1.7 scn 0 0 1 1 re f",
        ),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in body.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size 5 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The cache charge of a held profile ([`held_profile`]) is what its record holds. The key names
/// the bytes and holds none of them, so the record of a profile that does not load (bytes that are
/// no ICC profile) is small, and one that loads is charged with its bytes.
///
#[test]
fn held_profile_charge_is_what_its_record_holds() {
    let doc = Document::open(Bytes::from(lab_file()), &ifpdf_model::Limits::default()).unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = crate::planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let bytes = vec![0u8; 64 << 10];
    let before = c.cache.total();
    assert!(
        c.load_held(&bytes).unwrap().is_err(),
        "zeros are no profile"
    );
    let refused = c.cache.total() - before;
    assert!((1..1024).contains(&refused), "{refused}");
    let profile = crate::builtin_gray_profile();
    let before = c.cache.total();
    assert!(c.load_held(profile).unwrap().is_ok());
    let loaded = c.cache.total() - before;
    assert!(loaded >= profile.len(), "{loaded}");
}

/// A space over a held profile owns its bytes, and the record of the space keeps it alive, so each
/// separate `Arc` of such a space (a new one per paint past the page's held spaces) is charged
/// with them: the cache's limit then evicts them. The profile's own record is charged before.
/// Catches the record charged without its space.
#[test]
fn a_space_over_a_held_profile_is_charged_with_it() {
    let doc = Document::open(Bytes::from(lab_file()), &ifpdf_model::Limits::default()).unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = crate::planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let bytes = vec![0u8; 64 << 10];
    let _ = c.load_held(&bytes).unwrap();
    let mut out = vec![0u16; planes.count()];
    for paint in 0..2 {
        let space = Arc::new(ColorSpace::IccBased {
            n: 3,
            p: None,
            alternate: None,
            alternate_dropped: false,
            profile: held_profile(&bytes),
        });
        let before = c.cache.total();
        c.convert_shade(
            &space,
            &[0.2, 0.4, 0.6],
            Intent::RelativeColorimetric,
            &mut out,
        )
        .unwrap();
        let grown = c.cache.total() - before;
        assert!(grown >= bytes.len(), "paint {paint}: {grown}");
    }
}

/// A row of shading colours through [`Converter::convert_shade_row`] gives the values, notes,
/// marks and `spent` of the same colours through [`Converter::convert_shade`] one by one:
/// `DeviceRGB` to the CMYK planes and to an RGB target, Lab beyond its `/Range` (a space with
/// marks) and Indexed with fractional indices (a space with a note, `pdf.by_standard`). The row
/// repeats colours (the last result of the record, another record memory) and changes them.
///
#[test]
fn shade_row_equals_single_calls() {
    let doc = Document::open(Bytes::from(lab_file()), &ifpdf_model::Limits::default()).unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = crate::planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut fills = Fills::default();
    interpreter.run(&page, &mut fills).unwrap();
    let (indexed, _) = fills.0.pop().unwrap();
    let (lab, _) = fills.0.pop().unwrap();
    assert!(matches!(&*lab, ColorSpace::Lab(_)));
    assert!(matches!(&*indexed, ColorSpace::Indexed { .. }));
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let rgb_row = [
        0.1, 0.2, 0.3, 0.1, 0.2, 0.3, 0.9, 0.5, 0.0, 0.25, 0.75, 1.0, 0.25, 0.75, 1.0, 0.1, 0.2,
        0.3,
    ];
    let lab_row = [
        50.0, 120.0, -140.0, 50.0, 120.0, -140.0, 70.0, 10.0, 20.0, 30.0, -90.0, 90.0, 30.0, -90.0,
        90.0, 50.0, 120.0, -140.0,
    ];
    // 1.499995: the index by the standard is 1, by the rule of gs 2 (a note).
    let indexed_row = [1.499995, 1.499995, 0.2, 2.5, 2.5, 1.499995];
    let rows: [(&Arc<ColorSpace>, &[f32], usize); 3] = [
        (&rgb, &rgb_row, 3),
        (&lab, &lab_row, 3),
        (&indexed, &indexed_row, 1),
    ];
    for (space, row, n) in rows {
        for rgb_target in [false, true] {
            let run = |by_row: bool| {
                let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
                if rgb_target {
                    c.set_target(Target::Process(GroupSpace::device(crate::link::Model::Rgb)));
                }
                let mut values = Vec::new();
                for colour in row.chunks(n) {
                    let mut out = vec![0u16; planes.count()];
                    let intent = Intent::RelativeColorimetric;
                    let painted = if by_row {
                        c.convert_shade_row(space, colour, intent, &mut out)
                    } else {
                        c.convert_shade(space, colour, intent, &mut out)
                    };
                    values.push((format!("{painted:?}"), out));
                }
                if by_row {
                    c.shade_row_end();
                }
                let marks = c.gray_pending;
                let spent = format!("{:?}", c.spent());
                (values, marks, spent, c.finish())
            };
            let single = run(false);
            if std::ptr::eq(space, &lab) && !rgb_target {
                assert!(single.1 != 0, "{single:?}");
            }
            if std::ptr::eq(space, &indexed) {
                assert!(single.3 != Notes::default(), "{single:?}");
            }
            assert_eq!(run(true), single);
        }
    }
}

mod tint_safe {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use ifpdf_content::{ColorSpace, Inks, Interpreter};
    use ifpdf_model::{Bytes, Document};

    use super::*;
    use crate::overrides::{Kind, Overrides};
    use crate::{Intent, Limits, Options, Target, held_profile, planes_device, testing};

    pub(super) fn pdf_with_spaces(
        spaces_dict: &str,
        extra_objs: &[(u32, Vec<u8>)],
        content: &[u8],
    ) -> Vec<u8> {
        let mut all = BTreeMap::new();
        all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
        all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
        all.insert(
            3,
            format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources << /ColorSpace << {spaces_dict} >> >> /Contents 4 0 R>>"
            )
            .into_bytes(),
        );
        all.insert(4, stream("", content));
        for (id, body) in extra_objs {
            all.insert(*id, body.clone());
        }
        let mut out = b"%PDF-1.7\n".to_vec();
        let size = all.keys().max().map_or(1, |max| max + 1);
        let mut offsets = BTreeMap::new();
        for (number, body) in &all {
            offsets.insert(*number, out.len());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
        out.extend_from_slice(b"0000000000 65535 f\r\n");
        for number in 1..size {
            match offsets.get(&number) {
                Some(offset) => {
                    out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes())
                }
                None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
            }
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    pub(super) fn setup(pdf: Vec<u8>) -> (Document, Inks, Vec<Arc<ColorSpace>>) {
        let doc = Document::open(Bytes::from(pdf), &ifpdf_model::Limits::default()).unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let page = doc.page(1).unwrap().unwrap();
        let inks = interpreter.inks(&page).unwrap().inks;
        let mut fills = Fills::default();
        interpreter.run(&page, &mut fills).unwrap();
        let spaces = fills.0.into_iter().map(|(s, _)| s).collect();
        (doc, inks, spaces)
    }

    /// The two spaces of a page, each set `times` times in turn: the names looked at and the memory
    /// of the cache.
    fn set_in_turn(spaces: &[(usize, usize)], times: usize) -> (usize, usize) {
        let names = |prefix: &str, count: usize| -> String {
            (0..count).map(|i| format!("/{prefix}{i} ")).collect()
        };
        let mut dict = String::new();
        let mut content = String::new();
        for (index, &(own, listed)) in spaces.iter().enumerate() {
            let listed: String = names("L", listed)
                .split_whitespace()
                .map(|name| format!("{name} [/Separation {name} /DeviceCMYK 11 0 R] "))
                .collect();
            dict += &format!(
                "/D{index} [/DeviceN [{}] /DeviceCMYK 10 0 R <</Colorants <<{listed}>>>>] ",
                names("N", own)
            );
            content += &format!("/D{index} cs 0 0 1 1 re f ");
        }
        let tint = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>";
        let pdf = pdf_with_spaces(
            &dict,
            &[(10, tint.to_vec()), (11, tint.to_vec())],
            content.as_bytes(),
        );
        let (doc, inks, found) = setup(pdf);
        assert_eq!(found.len(), spaces.len());
        let mut options = Options::default();
        options.limits.spots = 4096;
        let planes = crate::planes(&inks, &options.limits).unwrap();
        let mut converter = Converter::new(&doc, &planes, &options).unwrap();
        LOOKED.with(|looked| looked.set(0));
        for _ in 0..times {
            for space in &found {
                converter.register(space, Intent::Perceptual).unwrap();
            }
        }
        (LOOKED.with(Cell::get), converter.cache.total())
    }

    /// Spaces of many colourants, in the array or in `/Colorants`, are walked once, also when they
    /// take turns.
    #[test]
    fn a_devicen_is_registered_once() {
        let (looked, _) = set_in_turn(&[(1000, 0), (2, 998)], 100);
        assert!((1..=2000).contains(&looked), "{looked} names");
    }

    /// T7, guard: a space of 8 names in both lists together leaves no record.
    #[test]
    fn a_small_devicen_leaves_no_record() {
        assert_eq!(set_in_turn(&[(2, 6)], 3).1, 0);
    }

    #[test]
    fn target_direct_vs_alternate_and_cache_hit() {
        // Separation /Spot (with faulting N -1) and /N (a prefix of None to test Spent::names).
        let pdf = pdf_with_spaces(
            "/S1 [/Separation /Spot /DeviceCMYK 10 0 R] /S2 [/Separation /N /DeviceCMYK 11 0 R]",
            &[
                (
                    10,
                    b"<</FunctionType 2 /Domain [0 1] /N -1 /C0 [0 0 0 0] /C1 [1 1 1 1]>>".to_vec(),
                ),
                (
                    11,
                    b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [1 1 1 1]>>".to_vec(),
                ),
            ],
            b"/S1 cs 0.5 scn 0 0 1 1 re f /S2 cs 0.5 scn 0 0 1 1 re f",
        );
        let (doc, inks, spaces) = setup(pdf);
        let spot_fault = &spaces[0];
        let name_prefix = &spaces[1];
        let planes = crate::planes(&inks, &Limits::default()).unwrap();

        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        // Direct spot on Target::Planes ignores the faulting tint function -> true.
        assert!(c.tint_safe(spot_fault).unwrap());
        // MaskGray uses Alternate -> evaluates N -1 -> false.
        c.set_target(Target::MaskGray);
        assert!(!c.tint_safe(spot_fault).unwrap());
        c.set_target(Target::Planes);

        // Repeated tint_safe calls hit Slot.tint_safe in place and keep Spent::names == [0, 0].
        assert!(c.tint_safe(name_prefix).unwrap());
        assert!(c.tint_safe(name_prefix).unwrap());
        c.event();
        assert_eq!(c.spent().names, [0, 0]);
        // Subsequent image() on the same space triggers slot_of and records names_pending.
        let mut out = Ink::new(&planes);
        let _ = c
            .image(
                name_prefix,
                &[0.5],
                Intent::RelativeColorimetric,
                false,
                0,
                false,
                &mut out,
            )
            .unwrap();
        c.event();
        assert_eq!(c.spent().names, [1, 1]);
    }

    #[test]
    fn overrides_image_set_caching() {
        let pdf = pdf_with_spaces(
            "/S1 [/Separation /Spot /DeviceCMYK 10 0 R]",
            &[(
                10,
                b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [1 0 0 0]>>".to_vec(),
            )],
            b"/S1 cs 0.5 scn 0 0 1 1 re f",
        );
        let (doc, _inks, spaces) = setup(pdf);
        let space = &spaces[0];
        // No spot plates: Separation goes via Alternate (building an ICC link in the active set).
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        let mut overrides = Overrides::default();
        overrides.kind_mut(Kind::Image).output =
            Some(testing::recipe(testing::PSO).bytes().unwrap().into());
        let options = Options {
            overrides: Some(Arc::new(overrides)),
            ..Options::default()
        };
        let mut c = Converter::new(&doc, &planes, &options).unwrap();
        c.set_kind(Some(Kind::Image));
        assert!(c.tint_safe(space).unwrap());
        // Page-wide set (0) stayed untouched; Image set cached the slot and built its link once.
        assert_eq!(c.sets[0].cache.total(), 0);
        let img_set = c.kind_set[Kind::Image.index()];
        assert!(img_set != 0);
        let cached_after_check = c.sets[img_set].cache.total();
        assert!(cached_after_check > 0);
        let links_after_check = c.spent().links;
        let mut out = Ink::new(&planes);
        let _ = c
            .image(
                space,
                &[0.5],
                Intent::RelativeColorimetric,
                false,
                0,
                false,
                &mut out,
            )
            .unwrap();
        // Subsequent image() reuses the slot and link prepared in the Image set.
        assert_eq!(c.sets[0].cache.total(), 0);
        assert_eq!(c.spent().links, links_after_check);
    }

    #[test]
    fn devicen_nchannel_mix() {
        let pdf = pdf_with_spaces(
            "/D1 [/DeviceN [/Spot1 /Cyan] /DeviceCMYK 10 0 R << /Subtype /NChannel /Colorants << /Spot1 [/Separation /Spot1 /DeviceCMYK 11 0 R] >> >>] \
             /D2 [/DeviceN [/Spot1 /Cyan] /DeviceCMYK 10 0 R << /Subtype /NChannel /Colorants << /Spot1 [/Separation /Spot1 /DeviceCMYK 12 0 R] >> >>]",
            &[
                (
                    10,
                    stream(
                        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                        b"{ pop pop 0 0 0 0 }",
                    ),
                ),
                (
                    11,
                    b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 1 0 0]>>".to_vec(),
                ),
                (
                    12,
                    b"<</FunctionType 2 /Domain [0 1] /N -1 /C0 [0 0 0 0] /C1 [0 1 0 0]>>".to_vec(),
                ),
            ],
            b"/D1 cs 0.5 0.5 scn 0 0 1 1 re f /D2 cs 0.5 0.5 scn 0 0 1 1 re f",
        );
        let (doc, inks, spaces) = setup(pdf);
        let planes = planes_device(&inks, &Limits::default(), &[b"Spot1".to_vec()]).unwrap();
        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        assert!(c.tint_safe(&spaces[0]).unwrap());
        assert!(!c.tint_safe(&spaces[1]).unwrap());
    }

    /// The values and the drawn planes of the components `tints` of `space`, its process part.
    fn painted(c: &mut Converter<'_>, space: &Arc<ColorSpace>, tints: &[f32]) -> [u16; 4] {
        let mut out = Ink::new(c.planes());
        let mut prepared = c.prepare(space).unwrap();
        let painted = c.evaluate(
            &mut prepared,
            tints,
            Mode::Normal,
            Intent::RelativeColorimetric,
            false,
            0,
            &mut out,
        );
        assert_eq!(painted.unwrap(), Painted::Ink);
        std::array::from_fn(|plane| out.values[plane])
    }

    /// An NChannel ink off the device goes through the alternate of its own `/Colorants` entry
    /// (ISO 32000-2 8.6.6.5): alone it is its Separation; with a process component the
    /// contributions multiply, in inks on the plates and in light in an RGB group of the same
    /// device; one entry with a function that does not fit gives the whole alternate.
    #[test]
    fn nchannel_ink_through_its_own_alternate() {
        const RGB: &str =
            "/DeviceRGB << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 1 1] /C1 [0 0 1] >>";
        const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] \
                           << /FunctionType 2 /Domain [0 1] /N 1 /C0 [100 0 0] /C1 [40 60 -50] >>";
        const BAD: &str = "/DeviceRGB << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 1] /C1 [0 0] >>";
        const CYAN: &str = "/Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta /Yellow \
                            /Black] >>";
        let lone = |entry: &str| {
            format!(
                "[/DeviceN [/Spot1] /DeviceCMYK 10 0 R << /Subtype /NChannel /Colorants << /Spot1 \
                 [/Separation /Spot1 {entry}] >> >>]"
            )
        };
        let two = |entry: &str| {
            format!(
                "[/DeviceN [/Cyan /Spot1] /DeviceCMYK 11 0 R << /Subtype /NChannel {CYAN} \
                 /Colorants << /Spot1 [/Separation /Spot1 {entry}] >> >>]"
            )
        };
        let spaces = [
            lone(RGB),
            format!("[/Separation /Spot1 {RGB}]"),
            lone(LAB),
            format!("[/Separation /Spot1 {LAB}]"),
            two(RGB),
            two(BAD),
            "/DeviceCMYK".to_owned(),
            format!(
                "[/DeviceN [/Spot1 /Spot2] /DeviceCMYK 11 0 R << /Subtype /NChannel /Colorants << \
                 /Spot1 [/Separation /Spot1 {RGB}] /Spot2 [/Separation /Spot2 {LAB}] >> >>]"
            ),
        ];
        let resources: String = (spaces.iter().enumerate())
            .map(|(k, space)| format!("/S{k} {space} "))
            .collect();
        let tints = ["1", "1", "1", "1", "1 1", "1 1", "0 0 0 1", "1 1"];
        let content: String = (tints.iter().enumerate())
            .map(|(k, tint)| format!("/S{k} cs {tint} scn 0 0 1 1 re f "))
            .collect();
        let yellow = |inputs: usize, pops: &str| {
            stream(
                &format!(
                    "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                    "0 1 ".repeat(inputs)
                ),
                format!("{{ {pops} 0 0 1 0 }}").as_bytes(),
            )
        };
        let pdf = pdf_with_spaces(
            &resources,
            &[(10, yellow(1, "pop")), (11, yellow(2, "pop pop"))],
            content.as_bytes(),
        );
        let (doc, inks, s) = setup(pdf);
        let planes = planes_device(
            &inks,
            &Limits::default(),
            &[b"Spot1".to_vec(), b"Spot2".to_vec()],
        )
        .unwrap();
        let group = Target::Process(crate::targets::GroupSpace::of(
            crate::targets::SpaceKind::Rgb,
        ));
        for (target, additive) in [(Target::Planes, false), (group, true)] {
            let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
            c.set_target(target);
            for (ink, separation) in [(0, 1), (2, 3)] {
                assert_eq!(
                    painted(&mut c, &s[ink], &[0.6]),
                    painted(&mut c, &s[separation], &[0.6]),
                    "space {ink}, additive {additive}"
                );
            }
            let light = |v: u16| f64::from(if additive { v } else { 65535 - v }) / 65535.0;
            let product = |both: [u16; 4], one: [u16; 4], other: [u16; 4]| {
                for k in 0..if additive { 3 } else { 4 } {
                    let want = light(one[k]) * light(other[k]);
                    assert!(
                        (light(both[k]) - want).abs() < 2.0 / 65535.0,
                        "channel {k}, additive {additive}: {both:?} of {one:?} and {other:?}"
                    );
                }
                assert!(one != other && both != one && both != other);
            };
            let both = painted(&mut c, &s[7], &[0.6, 0.4]);
            let one = painted(&mut c, &s[1], &[0.6]);
            product(both, one, painted(&mut c, &s[3], &[0.4]));
            // In a group of its own space a process component takes the whole alternate.
            if additive {
                continue;
            }
            // The process component with the ink; white, the ink at 0, leaves it as it is.
            let both = painted(&mut c, &s[4], &[0.5, 0.6]);
            let cyan = painted(&mut c, &s[4], &[0.5, 0.0]);
            product(both, one, cyan);
            // The entry whose function has two outputs for three: the alternate of the whole space.
            assert_eq!(
                painted(&mut c, &s[5], &[1.0, 1.0]),
                painted(&mut c, &s[6], &[0.0, 0.0, 1.0, 0.0])
            );
        }
    }

    #[test]
    fn indexed_and_short_table_fallback() {
        let pdf = pdf_with_spaces(
            "/I1 [/Indexed [/Separation /Spot /DeviceCMYK 10 0 R] 1 <00FF>] \
             /I2 [/Indexed [/Separation /Spot /DeviceCMYK 11 0 R] 1 <00FF>] \
             /I3 [/Indexed [/Separation /Spot /DeviceCMYK 11 0 R] 5 <00>]",
            &[
                (
                    10,
                    b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [1 0 0 0]>>".to_vec(),
                ),
                (
                    11,
                    b"<</FunctionType 2 /Domain [0 1] /N -1 /C0 [0 0 0 0] /C1 [1 0 0 0]>>".to_vec(),
                ),
            ],
            b"/I1 cs 0 scn 0 0 1 1 re f /I2 cs 0 scn 0 0 1 1 re f /I3 cs 0 scn 0 0 1 1 re f",
        );
        let (doc, _inks, spaces) = setup(pdf);
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        assert!(c.tint_safe(&spaces[0]).unwrap());
        assert!(!c.tint_safe(&spaces[1]).unwrap());
        // Short-table Indexed wraps Prepared::Refused { fallback: Fallback::Space(..) }.
        assert!(!c.tint_safe(&spaces[2]).unwrap());
    }

    #[test]
    fn icc_alternate_and_alternate_dropped() {
        let pdf = pdf_with_spaces(
            "/C1 [/ICCBased 10 0 R] /C2 [/ICCBased 11 0 R]",
            &[
                (
                    10,
                    stream(
                        "/N 1 /Alternate [/Separation /Spot /DeviceCMYK 12 0 R]",
                        b"badicc",
                    ),
                ),
                (
                    11,
                    stream(
                        "/N 1 /Alternate [/Separation /Spot /DeviceCMYK 13 0 R]",
                        b"badicc",
                    ),
                ),
                (
                    12,
                    b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [1 0 0 0]>>".to_vec(),
                ),
                (
                    13,
                    b"<</FunctionType 2 /Domain [0 1] /N -1 /C0 [0 0 0 0] /C1 [1 0 0 0]>>".to_vec(),
                ),
            ],
            b"/C1 cs 0.5 scn 0 0 1 1 re f /C2 cs 0.5 scn 0 0 1 1 re f",
        );
        let (doc, _inks, spaces) = setup(pdf);
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        assert!(c.tint_safe(&spaces[0]).unwrap());
        assert!(!c.tint_safe(&spaces[1]).unwrap());

        let dropped = Arc::new(ColorSpace::IccBased {
            n: 1,
            p: None,
            alternate: None,
            alternate_dropped: true,
            profile: held_profile(b"not an icc profile"),
        });
        assert!(c.tint_safe(&dropped).unwrap());
    }

    /// The Lab `/Alternate` of a profile that is not processed takes the numbers clamped to the
    /// range of the ICCBased space in all three components, L* too (ISO 32000-2 8.6.5.5, Table 65):
    /// its `/Range`; without one, the Lab range where the header names Lab data, whether the link
    /// does not build (no tags), the version or the class is not processed, or the profile does not
    /// open (a tag count over its size). The twin is the Lab space with the operands clamped by
    /// hand.
    #[test]
    fn lab_alternate_takes_the_iccbased_range_with_lightness() {
        const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
        let mut tagless = vec![0u8; 132];
        tagless[..4].copy_from_slice(&132u32.to_be_bytes());
        tagless[8..12].copy_from_slice(&0x0440_0000u32.to_be_bytes());
        tagless[12..24].copy_from_slice(b"spacLab XYZ ");
        tagless[36..40].copy_from_slice(b"acsp");
        let changed = |at: usize, bytes: &[u8]| {
            let mut profile = tagless.clone();
            profile[at..at + bytes.len()].copy_from_slice(bytes);
            stream(&format!("/N 3 /Alternate {LAB}"), &profile)
        };
        let pdf = pdf_with_spaces(
            &format!(
                "/L0 [/ICCBased 10 0 R] /L1 [/ICCBased 11 0 R] /L2 {LAB} /L3 [/ICCBased 12 0 R] \
                 /L4 [/ICCBased 13 0 R] /L5 [/ICCBased 14 0 R]"
            ),
            &[
                (
                    10,
                    stream(
                        &format!("/N 3 /Range [0 50 -20 20 -20 20] /Alternate {LAB}"),
                        b"badicc",
                    ),
                ),
                (11, changed(0, &[])),
                (12, changed(8, &[5, 0])),
                (13, changed(12, b"abst")),
                (14, changed(128, &[0xff; 4])),
            ],
            b"/L0 cs 0 0 0 scn 0 0 1 1 re f /L1 cs 0 0 0 scn 0 0 1 1 re f \
              /L2 cs 0 0 0 scn 0 0 1 1 re f /L3 cs 0 0 0 scn 0 0 1 1 re f \
              /L4 cs 0 0 0 scn 0 0 1 1 re f /L5 cs 0 0 0 scn 0 0 1 1 re f",
        );
        let (doc, _inks, s) = setup(pdf);
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        for (space, operands, clamped) in [
            (0, [80.0, 40.0, -40.0], [50.0, 20.0, -20.0]),
            (0, [30.0, -10.0, 10.0], [30.0, -10.0, 10.0]),
            (1, [80.0, 40.0, -40.0], [80.0, 40.0, -40.0]),
            (1, [30.0, -10.0, 10.0], [30.0, -10.0, 10.0]),
            (3, [80.0, 40.0, -40.0], [80.0, 40.0, -40.0]),
            (4, [80.0, 40.0, -40.0], [80.0, 40.0, -40.0]),
            (5, [80.0, 40.0, -40.0], [80.0, 40.0, -40.0]),
        ] {
            assert_eq!(
                painted(&mut c, &s[space], &operands),
                painted(&mut c, &s[2], &clamped),
                "space {space}, {operands:?}"
            );
        }
    }

    /// A colour of an ICCBased space whose profile is not used is clamped to the `/Range` on the
    /// paths by a formula too (ISO 32000-2 Table 65): gray on the plates, as a fill and as the
    /// alternate of a Separation, and in a CMYK group; four components in a gray group. An image
    /// sample and an entry of an Indexed table are not clamped. The twin is the Device space with
    /// the operands clamped by hand.
    #[test]
    fn formula_paths_take_the_iccbased_range() {
        let tint = |n: usize, c: &str| {
            let zeros = "0 ".repeat(n);
            format!("<</FunctionType 2 /Domain [0 1] /N 1 /C0 [{zeros}] /C1 [{c}]>>")
        };
        let pdf = pdf_with_spaces(
            &format!(
                "/G [/ICCBased 10 0 R] /SG [/Separation /Rare [/ICCBased 10 0 R] {}] \
                 /SD [/Separation /Rare /DeviceGray {}] /I [/Indexed [/ICCBased 10 0 R] 0 <E6>] \
                 /ID [/Indexed /DeviceGray 0 <E6>] /K [/ICCBased 11 0 R]",
                tint(1, ".9"),
                tint(1, ".5"),
            ),
            &[
                (10, stream("/N 1 /Range [0 .5]", b"badicc")),
                (11, stream("/N 4 /Range [0 .5 0 .5 0 .5 0 .5]", b"badicc")),
            ],
            b"/G cs 0 scn 0 0 1 1 re f /DeviceGray cs 0 scn 0 0 1 1 re f /SG cs 0 scn 0 0 1 1 re f \
              /SD cs 0 scn 0 0 1 1 re f /I cs 0 scn 0 0 1 1 re f /ID cs 0 scn 0 0 1 1 re f \
              /K cs 0 0 0 0 scn 0 0 1 1 re f /DeviceCMYK cs 0 0 0 0 scn 0 0 1 1 re f",
        );
        let (doc, _inks, s) = setup(pdf);
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        let group = |kind| Target::Process(crate::targets::GroupSpace::of(kind));
        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        for target in [Target::Planes, group(crate::targets::SpaceKind::Cmyk)] {
            c.set_target(target);
            let half = painted(&mut c, &s[1], &[0.5]);
            assert_eq!(painted(&mut c, &s[0], &[0.9]), half, "fill");
            let (tint, twin) = (
                painted(&mut c, &s[2], &[1.0]),
                painted(&mut c, &s[3], &[1.0]),
            );
            assert_eq!(tint, twin, "tint");
            let light = painted(&mut c, &s[1], &[0.9]);
            assert_ne!(light, half);
            c.sample = true;
            assert_eq!(painted(&mut c, &s[0], &[0.9]), light, "sample");
            c.sample = false;
            let (entry, twin) = (
                painted(&mut c, &s[4], &[0.0]),
                painted(&mut c, &s[5], &[0.0]),
            );
            assert_eq!(entry, twin, "entry");
        }
        c.set_target(group(crate::targets::SpaceKind::Gray));
        assert_eq!(
            painted(&mut c, &s[6], &[0.9, 0.0, 0.0, 0.0]),
            painted(&mut c, &s[7], &[0.5, 0.0, 0.0, 0.0])
        );
    }

    fn mask(model: crate::link::Model) -> Target {
        Target::Process(crate::targets::GroupSpace::mask(model))
    }

    /// An ICCBased space converted into a mask as set explicitly and then as a default space
    /// (marked): the image and the shading get a fork, which gives the marked value. Without it
    /// the page is the same and is drawn on one thread, so no picture shows it.
    #[test]
    fn marked_space_gets_a_fork() {
        let profile = testing::recipe(testing::PSO).bytes().unwrap().to_vec();
        let pdf = pdf_with_spaces(
            "/K [/ICCBased 10 0 R]",
            &[(10, stream("/N 4", &profile))],
            b"/K cs 0 0 0 0 scn 0 0 1 1 re f",
        );
        let (doc, _inks, s) = setup(pdf);
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        const INTENT: Intent = Intent::RelativeColorimetric;
        let probe = [0.0, 0.0, 0.0, 0.5];
        for target in [Target::MaskGray, mask(crate::link::Model::Rgb)] {
            let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
            c.set_target(target.clone());
            let image = |c: &mut Converter<'_>| {
                let mut ink = Ink::default();
                let painted = c.image(&s[0], &probe, INTENT, false, 0, false, &mut ink);
                assert_eq!(painted.unwrap(), Painted::Ink);
                ink.values
            };
            let explicit = image(&mut c);
            let marked = c.with_default_mark(true, image);
            assert_ne!(marked, explicit, "{target:?}");
            assert_eq!(image(&mut c), explicit, "{target:?}: the mark is put back");
            let mut fork = c
                .with_default_mark(true, |c| {
                    c.image_fork(&s[0], &probe, INTENT, false, 0, false, false, true)
                })
                .unwrap_or_else(|| panic!("{target:?}: no fork of the image"));
            let mut ink = Ink::default();
            assert!(fork.image(&probe, &mut ink).is_ok());
            assert_eq!(ink.values, marked, "{target:?}");

            let mut row = vec![0u16; planes.count()];
            let mut fork = c
                .with_default_mark(true, |c| {
                    c.convert_shade_row(&s[0], &probe, INTENT, &mut row)
                        .unwrap();
                    c.shade_row_end();
                    c.shade_fork(&s[0], &probe, INTENT, 1000)
                })
                .unwrap_or_else(|| panic!("{target:?}: no fork of the shading"));
            assert!(fork.shade(&probe, &mut ink).is_ok());
            assert_eq!((&ink.values, &row), (&marked, &marked), "{target:?}");
        }
    }

    /// A default space the converter cannot use as it is loses no paint in a mask. An unreadable
    /// profile over a broken CalGray `/Alternate` gives the value of DeviceGray; a profile
    /// without a usable table for the intent of the colour gives that of the number of
    /// components. The same two set explicitly: refused, as without the mark, and equal.
    #[test]
    fn unbuildable_default_draws_by_count() {
        let mut profile = testing::recipe(testing::PSO).bytes().unwrap().to_vec();
        // The tag table: a count, then a signature, an offset and a size each.
        let word =
            |p: &[u8], at: usize| u32::from_be_bytes(p[at..at + 4].try_into().unwrap()) as usize;
        let tag = (0..word(&profile, 128))
            .map(|k| 132 + 12 * k)
            .find(|&at| &profile[at..at + 4] == b"A2B0")
            .unwrap();
        let at = word(&profile, tag + 4);
        // The number of grid points.
        profile[at + 10] = 0;
        let pdf = pdf_with_spaces(
            "/B [/ICCBased 10 0 R] /K [/ICCBased 11 0 R]",
            &[
                (
                    10,
                    stream(
                        "/N 1 /Alternate [/CalGray << /WhitePoint [0.9 1] >>]",
                        b"badicc",
                    ),
                ),
                (11, stream("/N 4", &profile)),
            ],
            b"/B cs 0 scn 0 0 1 1 re f /K cs 0 0 0 0 scn 0 0 1 1 re f",
        );
        let (doc, _inks, s) = setup(pdf);
        let planes = crate::planes(&Inks::default(), &Limits::default()).unwrap();
        for target in [Target::MaskGray, mask(crate::link::Model::Rgb)] {
            let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
            c.set_target(target.clone());
            let paint = |c: &mut Converter<'_>, space: &Arc<ColorSpace>, colour: &[f32]| {
                let mut out = vec![0u16; planes.count()];
                let painted = c.convert(space, colour, Intent::Perceptual, &mut out);
                (painted.unwrap(), out)
            };
            let device = paint(&mut c, &Arc::new(ColorSpace::DeviceGray), &[0.4]);
            assert_ne!(paint(&mut c, &s[0], &[0.4]).0, Painted::Ink);
            let marked = c.with_default_mark(true, |c| paint(c, &s[0], &[0.4]));
            assert_eq!(marked, device, "{target:?}");

            let colour = [0.1, 0.5, 0.2, 0.3];
            let explicit = paint(&mut c, &s[1], &colour);
            assert_eq!(explicit.0, Painted::Ink);
            let marked = c.with_default_mark(true, |c| paint(c, &s[1], &colour));
            assert_eq!(marked, explicit, "{target:?}");
            let notes = format!("{:?}", c.finish());
            for text in [
                "no usable /Alternate",
                "default colour space in a soft mask",
            ] {
                assert!(notes.contains(text), "{target:?}: {text}: {notes}");
            }
        }
    }
}
