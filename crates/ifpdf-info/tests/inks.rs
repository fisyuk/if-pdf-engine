//! `kind`, `plates`, `painted`, `dropped`; in every case `plates` and `dropped` equal `inks` of
//! the interpreter, `painted` ⊆ `plates` ∪ `dropped`.
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use ifpdf_info::{InkKind, Limits, Pages, Request, Screening, Work, info_request, inks_with};

const SPOT: &str = "/ColorSpace <</S /SPOT>>";

fn spot_res(extra: &str) -> String {
    format!("<<{} {extra}>>", SPOT.replace("/SPOT", &sep("Spot")))
}

fn page1() -> Option<Pages> {
    Some(vec![[1, 1]])
}

/// Ink `Spot` of kind `spot`: (plates, painted, dropped).
fn spot(bytes: &[u8]) -> Option<(Option<Pages>, Option<Pages>, Option<Pages>)> {
    check_plates(bytes);
    let data = data(bytes);
    ink(&data, InkKind::Spot, "Spot")
        .map(|ink| (ink.plates.clone(), ink.painted.clone(), ink.dropped.clone()))
}

#[test]
fn painted_separation() {
    let bytes = Doc::one(b"/S cs 1 scn 0 0 10 10 re f", &spot_res("")).bytes();
    assert_eq!(spot(&bytes), Some((page1(), page1(), None)));
}

#[test]
fn separation_only_in_resources() {
    let bytes = Doc::one(b"0 0 1 rg 0 0 10 10 re f", &spot_res("")).bytes();
    assert_eq!(spot(&bytes), None);
}

#[test]
fn set_but_painted_in_rgb() {
    let bytes = Doc::one(b"/S cs 1 scn 0 0 1 rg 0 0 10 10 re f", &spot_res("")).bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
}

#[test]
fn form_under_layer_off_for_print() {
    let bytes = Doc::one(b"/F Do", "<</XObject <</F 100 0 R>>>>")
        .obj(
            100,
            &form(b"/S cs 1 scn 0 0 10 10 re f", &spot_res(""), " /OC 101 0 R"),
        )
        .obj(101, b"<</Type /OCG /Name (L)>>")
        .catalog(" /OCProperties <</OCGs [101 0 R] /D <</OFF [101 0 R]>>>>")
        .bytes();
    assert_eq!(spot(&bytes), None);
}

#[test]
fn hidden_bdc_sets_but_does_not_paint() {
    let bytes = Doc::one(
        b"/OC /L BDC /S cs 1 scn 0 0 10 10 re f EMC",
        &spot_res("/Properties <</L 101 0 R>>"),
    )
    .obj(101, b"<</Type /OCG /Name (L)>>")
    .catalog(" /OCProperties <</OCGs [101 0 R] /D <</OFF [101 0 R]>>>>")
    .bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
}

#[test]
fn k5_two_separations_inherited_in_form() {
    let resources = format!(
        "<</ColorSpace <</A {} /B {}>> /XObject <</F 100 0 R>>>>",
        sep("SpotA"),
        sep("SpotB")
    );
    let bytes = Doc::one(b"/A cs 1 sc /F Do /B cs 1 sc /F Do", &resources)
        .obj(100, &form(b"0 0 10 10 re f", "<<>>", ""))
        .bytes();
    check_plates(&bytes);
    let data = data(&bytes);
    for name in ["SpotA", "SpotB"] {
        let found = ink(&data, InkKind::Spot, name).expect("ink");
        assert_eq!(found.painted, page1(), "{name}");
    }
}

#[test]
fn spot_only_under_soft_mask_group() {
    let resources = "<</ExtGState <</G <</SMask <</S /Luminosity /G 100 0 R>>>>>>>>";
    let bytes = Doc::one(b"/G gs 0 0 1 rg 0 0 10 10 re f", resources)
        .obj(
            100,
            &form(
                b"/S cs 1 scn 0 0 10 10 re f",
                &spot_res(""),
                " /Group <</S /Transparency /CS /DeviceGray>>",
            ),
        )
        .bytes();
    assert_eq!(spot(&bytes), None);
}

/// A soft mask group in the appearance of a print annotation: the mask outweighs the annotation —
/// context `smask`, the spot ink is not painted in the group (R3, R5); the appearance sets the spot
/// ink with `cs` and paints in DeviceCMYK.
#[test]
fn soft_mask_in_annotation_appearance() {
    let mask = "/ExtGState <</G <</SMask <</S /Luminosity /G 102 0 R>>>>>>";
    let bytes = Doc::new(vec![
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP <</N 101 0 R>>>>",
    )
    .obj(
        101,
        &form(
            b"/S cs 1 scn /G gs 0 0 0 1 k 0 0 10 10 re f",
            &spot_res(mask),
            "",
        ),
    )
    .obj(
        102,
        &form(
            b"0 0 1 rg 0 0 5 5 re f /S cs 1 scn 0 0 5 5 re f",
            &spot_res(""),
            " /Group <</S /Transparency /CS /DeviceGray>>",
        ),
    )
    .bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
    assert_eq!(
        spaces(&data(&bytes)),
        ["DeviceCMYK 4 [annotation]", "DeviceRGB 3 [smask]"]
    );
}

fn annotated(flags: u32) -> Vec<u8> {
    Doc::new(vec![
        Page::new(b"0 0 1 rg 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        format!(
            "<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F {flags} /AP <</N 101 0 R>>>>"
        )
        .as_bytes(),
    )
    .obj(101, &form(b"/S cs 1 scn 0 0 10 10 re f", &spot_res(""), ""))
    .bytes()
}

#[test]
fn printed_annotation_paints_spot() {
    assert_eq!(spot(&annotated(4)), Some((page1(), page1(), None)));
}

#[test]
fn annotation_without_print_has_no_spot() {
    assert_eq!(spot(&annotated(0)), None);
}

fn devn_function(count: usize) -> Vec<u8> {
    let domain = "0 1 ".repeat(count);
    let pops = vec!["pop"; count].join(" ");
    stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{{pops} 0 0 0 0}}").as_bytes(),
    )
}

#[test]
fn devicen_cyan_spot_none() {
    let resources = "<</ColorSpace <</D [/DeviceN [/Cyan /Spot /None] /DeviceCMYK 102 0 R]>>>>";
    let bytes = Doc::one(b"/D cs 1 1 1 scn 0 0 10 10 re f", resources)
        .obj(102, &devn_function(3))
        .bytes();
    assert_eq!(spot(&bytes), Some((page1(), page1(), None)));
    let data = data(&bytes);
    let cyan = ink(&data, InkKind::Process, "Cyan").expect("Cyan");
    assert_eq!((cyan.plates.clone(), cyan.painted.clone()), (None, page1()));
    assert!(data.inks.iter().all(|ink| ink.name != "None"));
}

#[test]
fn separation_black_and_spot() {
    let resources = format!("<</ColorSpace <</K {} /S {}>>>>", sep("Black"), sep("Spot"));
    let bytes = Doc::one(
        b"/K cs 1 scn 0 0 10 10 re f /S cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    check_plates(&bytes);
    let data = data(&bytes);
    let kinds: Vec<(InkKind, &str)> = data
        .inks
        .iter()
        .map(|ink| (ink.kind, ink.name.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [(InkKind::Spot, "Spot"), (InkKind::Process, "Black")]
    );
}

#[test]
fn separation_all_comes_last() {
    let resources = format!("<</ColorSpace <</A {} /S {}>>>>", sep("All"), sep("Spot"));
    let bytes = Doc::one(
        b"/A cs 1 scn 0 0 10 10 re f /S cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    check_plates(&bytes);
    let data = data(&bytes);
    let last = data.inks.last().expect("inks");
    assert_eq!((last.kind, last.name.as_str()), (InkKind::All, "All"));
    assert_eq!(
        (last.plates.clone(), last.painted.clone()),
        (page1(), page1())
    );
}

/// Ts5a (a): `""`, `N`, `No`, `Non` — spot inks of their own name by the standard (§8.6.6.4); in gs
/// — the alternate (scene 9). `None` is not an ink.
#[test]
fn none_prefix_names_are_spots() {
    let resources = format!(
        "<</ColorSpace <</A {} /B {} /C {} /D {} /E [/Separation / /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>>>>",
        sep("N"),
        sep("No"),
        sep("Non"),
        sep("None")
    );
    let bytes = Doc::one(
        b"/A cs 1 scn 0 0 10 10 re f /B cs 1 scn 0 0 10 10 re f /C cs 1 scn 0 0 10 10 re f /D cs 1 scn 0 0 10 10 re f /E cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    check_plates(&bytes);
    let report = report(&bytes);
    for name in ["", "N", "No", "Non"] {
        let found = ink(&report.data, InkKind::Spot, name).expect("spot ink (a)");
        assert_eq!(
            (found.plates.clone(), found.painted.clone()),
            (page1(), page1()),
            "{name:?}"
        );
    }
    assert!(
        report.data.inks.iter().all(|ink| ink.name != "None"),
        "{:?}",
        report.data.inks
    );
    assert_eq!(report.data.inks.len(), 4, "{:?}", report.data.inks);
    assert!(!codes(&report).iter().any(|code| code == "pdf.gs_reading"));
}

#[test]
fn nchannel_process_names_as_plates() {
    let resources = "<</ColorSpace <</D [/DeviceN [/ProcR /ProcG /ProcB] /DeviceCMYK 102 0 R <</Subtype /NChannel /Process <</ColorSpace /DeviceRGB /Components [/ProcR /ProcG /ProcB]>>>>]>>>>";
    let bytes = Doc::one(b"/D cs 1 1 1 scn 0 0 10 10 re f", resources)
        .obj(102, &devn_function(3))
        .bytes();
    check_plates(&bytes);
    let report = report(&bytes);
    let (spots, ..) = interpreter_inks(&bytes, 1);
    for name in &spots {
        let found = ink(&report.data, InkKind::Spot, name).expect("plate");
        assert_eq!(found.painted, page1());
    }
    // A non-CMYK `/Process` keeps its names as spots; the `/Process` note of
    // `pdf.gs_reading` is gone.
    assert!(!codes(&report).iter().any(|code| code == "pdf.gs_reading"));
}

#[test]
fn spot_through_every_path() {
    let shading = "<</ShadingType 2 /ColorSpace 103 0 R /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "Indexed",
            Doc::one(
                b"/I cs 0 sc 0 0 10 10 re f",
                "<</ColorSpace <</I [/Indexed 103 0 R 0 <ff>]>>>>",
            )
            .obj(103, sep("Spot").as_bytes())
            .bytes(),
        ),
        (
            "неокрашенный паттерн",
            Doc::one(
                b"/P cs 1 /T scn 0 0 10 10 re f",
                "<</ColorSpace <</P [/Pattern 103 0 R]>> /Pattern <</T 104 0 R>>>>",
            )
            .obj(103, sep("Spot").as_bytes())
            .obj(
                104,
                &stream(
                    "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
                    b"0 0 5 5 re f",
                ),
            )
            .bytes(),
        ),
        (
            "шейдинг",
            Doc::one(b"/Sh sh", &format!("<</Shading <</Sh {shading}>>>>"))
                .obj(103, sep("Spot").as_bytes())
                .bytes(),
        ),
        (
            "изображение",
            Doc::one(b"q 10 0 0 10 0 0 cm /Im Do Q", "<</XObject <</Im 104 0 R>>>>")
                .obj(103, sep("Spot").as_bytes())
                .obj(
                    104,
                    &stream(
                        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace 103 0 R",
                        b"\x80",
                    ),
                )
                .bytes(),
        ),
        (
            "inline image",
            Doc::one(
                b"q 10 0 0 10 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /S ID \x80 EI Q",
                "<</ColorSpace <</S 103 0 R>>>>",
            )
            .obj(103, sep("Spot").as_bytes())
            .bytes(),
        ),
        (
            "Type 3 glyph d0",
            Doc::one(b"BT /T 10 Tf (a) Tj ET", "<</Font <</T 104 0 R>>>>")
                .obj(103, sep("Spot").as_bytes())
                .obj(104, b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 105 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources <</ColorSpace <</S 103 0 R>>>>>>")
                .obj(105, &stream("", b"10 0 d0 /S cs 1 scn 0 0 10 10 re f"))
                .bytes(),
        ),
        (
            "three nested forms",
            Doc::one(b"/F1 Do", "<</XObject <</F1 104 0 R>>>>")
                .obj(103, sep("Spot").as_bytes())
                .obj(104, &form(b"/F2 Do", "<</XObject <</F2 105 0 R>>>>", ""))
                .obj(105, &form(b"/F3 Do", "<</XObject <</F3 106 0 R>>>>", ""))
                .obj(
                    106,
                    &form(b"/S cs 1 scn 0 0 10 10 re f", "<</ColorSpace <</S 103 0 R>>>>", ""),
                )
                .bytes(),
        ),
    ];
    for (name, bytes) in cases {
        assert_eq!(spot(&bytes), Some((page1(), page1(), None)), "{name}");
    }
}

#[test]
fn type3_glyph_in_tr3_sets_but_does_not_paint() {
    let bytes = Doc::one(b"BT /T 10 Tf 3 Tr (a) Tj ET", "<</Font <</T 104 0 R>>>>")
        .obj(103, sep("Spot").as_bytes())
        .obj(104, b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 105 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources <</ColorSpace <</S 103 0 R>>>>>>")
        .obj(105, &stream("", b"10 0 d0 /S cs 1 scn 0 0 10 10 re f"))
        .bytes();
    assert_eq!(spot(&bytes), Some((page1(), None, None)));
}

#[test]
fn state_dictionary_appearance_is_registered_and_painted() {
    //
    let bytes = Doc::new(vec![
        Page::new(b"0 0 1 rg 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
    ])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AS /On /AP <</N <</On 101 0 R /Off 102 0 R>>>>>>",
    )
    .obj(101, &form(b"/S cs 1 scn 0 0 10 10 re f", &spot_res(""), ""))
    .obj(102, &form(b"", "<<>>", ""))
    .bytes();
    assert_eq!(spot(&bytes), Some((page1(), page1(), None)));
}

/// The process names of a set like `"CMK"`, in `PROCESS_NAMES` order.
fn process_set(letters: &str) -> BTreeSet<String> {
    [
        ('C', "Cyan"),
        ('M', "Magenta"),
        ('Y', "Yellow"),
        ('K', "Black"),
    ]
    .into_iter()
    .filter(|(letter, _)| letters.contains(*letter))
    .map(|(_, name)| name.to_string())
    .collect()
}

/// `ExtGState /G` with `/OP`, `/op` and `/OPM` given explicitly.
fn overprint(stroke: bool, fill: bool, mode: u8) -> String {
    format!("/ExtGState <</G <</OP {stroke} /op {fill} /OPM {mode}>>>>")
}

/// The output intent dictionary on profile object `profile`.
fn intent(profile: u32) -> String {
    format!(
        "<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile {profile} 0 R>>"
    )
}

/// Profile X of T1 and Z, whose bytes differ by a `desc` tag.
fn profile_x() -> Vec<u8> {
    stream("/N 4", &Icc::v4().bytes(&[]))
}

fn profile_z() -> Vec<u8> {
    stream("/N 4", &Icc::v4().bytes(&[(b"desc", desc_tag(b"Z"))]))
}

/// Row 20 of T1: the output intent on X (100), and under `op true` OPM 1 a fill in
/// `[/ICCBased X]` with `0 0 0 1 scn`; `page` is the page's extra keys.
fn icc_row(page: &str, content: &[u8], extra: &str) -> Doc {
    Doc::new(vec![
        Page::new(
            &[
                b"/G gs /X cs 0 0 0 1 scn 0 0 10 10 re f".as_slice(),
                content,
            ]
            .concat(),
            &format!(
                "<<{} /ColorSpace <</X [/ICCBased 100 0 R]>>{extra}>>",
                overprint(true, true, 1)
            ),
        )
        .extra(&format!(" /MediaBox [0 0 200 200]{page}")),
    ])
    .obj(100, &profile_x())
    .catalog(&format!(" /OutputIntents [{}]", intent(100)))
}

/// On page 1, the inks of `inks[]` painted, of the screening and of the layer inks of the `[]` set,
/// from one `info_request` call.
fn ink_lists(bytes: &[u8]) -> (ifpdf_info::Report, [BTreeSet<String>; 3]) {
    let doc = open(bytes);
    let mut request = Request::default();
    request.screening = Screening::Pages;
    request.layer_inks = true;
    let report = info_request(&doc, &request, &ifpdf_host::Cancel::new()).expect("no refusal");
    schema::check(&report.data);
    let data = &report.data;
    let on_page1 = |pages: &Pages| pages.iter().any(|&[first, last]| first <= 1 && 1 <= last);
    let list: BTreeSet<String> = data
        .inks
        .iter()
        .filter(|ink| ink.painted.as_ref().is_some_and(on_page1))
        .map(|ink| ink.name.clone())
        .collect();
    let screening: BTreeSet<String> = data
        .screening
        .iter()
        .flatten()
        .flat_map(|screen| &screen.pages)
        .filter(|page| page.page == 1)
        .flat_map(|page| &page.inks)
        .map(|ink| ink.name.clone())
        .collect();
    let layers: BTreeSet<String> = data
        .layer_inks
        .iter()
        .flatten()
        .filter(|set| set.layers.is_empty())
        .flat_map(|set| &set.inks)
        .filter(|ink| on_page1(&ink.pages))
        .map(|ink| ink.name.clone())
        .collect();
    (report, [list, screening, layers])
}

/// The process inks of [`ink_lists`].
fn process_lists(bytes: &[u8]) -> (ifpdf_info::Data, [BTreeSet<String>; 3]) {
    let process = process_set("CMYK");
    let (report, mut lists) = ink_lists(bytes);
    for list in &mut lists {
        list.retain(|name| process.contains(name));
    }
    (report.data, lists)
}

/// Each row of `rows` paints its inks and no others, by each of the three lists.
fn rows_paint(rows: fn(&[u8], &[u8]) -> Vec<painted::Row>) {
    let mut wrong = Vec::new();
    for row in rows(
        &Icc::v4().bytes(&[]),
        &Icc::v4().bytes(&[(b"desc", desc_tag(b"Z"))]),
    ) {
        let mut expected = BTreeSet::new();
        for ink in row.inks.split(' ') {
            match ink.trim_matches(['C', 'M', 'Y', 'K']) {
                "" => expected.extend(process_set(ink)),
                _ => expected.extend([ink.to_string()]),
            }
        }
        let (_, lists) = ink_lists(&row.bytes);
        for (list, found) in ["inks", "screening", "layer_inks"].iter().zip(&lists) {
            if found != &expected {
                wrong.push(format!("{}: {list} {found:?}, not {}", row.name, row.inks));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The groups and the modes a painting stands in.
#[test]
fn painted_in_groups() {
    rows_paint(painted::group_rows);
}

/// Its T4: no ink is lost where a region is painted again.
#[test]
fn painted_of_repeats() {
    rows_paint(painted::repeat_rows);
}

/// The spaces a run keeps by address hold a bounded number of names. Forms that each parse anew one
/// space of 2,000 names (21 each by their length) come before a DeviceN and a Separation: 3 pass no
/// bound, 30 the one of what is kept, and the names are still told; 60 the one of what is gone
/// through again, and the DeviceN is not told, by a note of the page and one of the layer inks.
/// Spaces written in inline images are neither kept nor counted: 600 of 1,800 names hide none.
#[test]
fn held_spaces_are_bounded() {
    let tail = format!("{}#00", "n".repeat(1280));
    let then = "/LN cs 1 1 scn 0 0 9 9 re f /LS cs 1 scn 0 0 9 9 re f";
    let told = |count: usize| {
        let bytes = common::values::alternating_then(count, false, &tail, then, "");
        let (report, lists) = ink_lists(&bytes);
        let notes: Vec<String> = (report.notes.iter())
            .filter(|note| note.code == "info.limit")
            .filter_map(|note| note.text.split_once("the colour spaces of"))
            .map(|(before, _)| before.to_string())
            .collect();
        let last = (report.data.inks.iter()).find(|ink| ink.name == "LastC");
        let last = last.expect("LastC").definitions.clone();
        (lists, last, notes)
    };
    let few = told(3);
    assert_eq!(few.0[0].len(), 2003);
    assert_eq!([&few.0[1], &few.0[2]], [&few.0[0]; 2]);
    assert!(few.2.is_empty(), "{:?}", few.2);
    assert_eq!(told(30), few);
    let (mut lists, last, notes) = told(60);
    for list in &mut lists {
        assert!(list.insert("LastA".into()) && list.insert("LastB".into()));
    }
    assert_eq!((lists, last), (few.0, few.1));
    assert_eq!(notes, ["page 1: inks: ", "layer inks: "]);

    let image = |names: &str, data: usize| {
        let tint = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";
        format!(
            "BI /W 1 /H 1 /BPC 1 /CS [/DeviceN [{names}] /DeviceCMYK {tint}] ID {} EI ",
            "a".repeat(data)
        )
    };
    let wide: String = (0..1800).map(|at| format!("/{at:x} ")).collect();
    let then = image(&wide, 225).repeat(600) + &image("/LastA /LastB", 1);
    let bytes = common::values::alternating_then(0, false, "", &then, "");
    let (report, lists) = ink_lists(&bytes);
    for list in lists {
        assert_eq!(list.len(), 1802);
    }
    assert!((report.notes.iter()).all(|note| note.code != "info.limit"));
}

/// The Separation bases of a page are compared by content within a bound, and a note tells its end.
/// The tint function holds 5,000 numbers, so some 200 comparisons pass it. After 30 forms, as in
/// [`held_spaces_are_bounded`], a run keeps no further space, and every `cs` compares: 600 of one
/// space take no steps, 600 in turn of two that write the same function pass the bound, 100 do not.
/// Inline images compare in every file: a function of their own takes no steps, those of two
/// resources that are their bases do.
#[test]
fn bases_are_compared_within_a_bound() {
    let tail = format!("{}#00", "n".repeat(1280));
    let big = format!(
        "[/Separation /Big /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 /Pad [{}]>>]",
        "1 ".repeat(5000)
    );
    let spaces = format!("/A {big} /B {big}");
    let image = |space: &str| format!("BI /W 1 /H 1 /BPC 1 /CS {space} ID a EI ");
    let [a, b] = ["/A", "/B"].map(|base| image(&format!("[/Indexed {base} 1 <00ff>]")));
    for (what, forms, then, passed) in [
        ("one space", 30, "/A cs ".repeat(600), 0),
        ("two, few", 30, "/A cs /B cs ".repeat(50), 0),
        ("two, many", 30, "/A cs /B cs ".repeat(300), 1),
        ("two, kept", 0, "/A cs /B cs ".repeat(300), 0),
        ("written in the images", 0, image(&big).repeat(600), 0),
        ("one base of images", 0, a.repeat(600), 0),
        ("two bases of images", 0, (a + &b).repeat(300), 1),
    ] {
        let bytes = common::values::alternating_then(forms, false, &tail, &then, &spaces);
        let (report, _) = ink_lists(&bytes);
        let limits: Vec<_> = (report.notes.iter())
            .filter(|note| note.code == "info.limit")
            .collect();
        assert_eq!(limits.len(), passed, "{what}: {limits:?}");
        assert!(
            limits.iter().all(|note| note.text.contains("to compare")),
            "{what}: {limits:?}"
        );
    }
}

/// Rows 29 to 33: a page paints one JPEG 2000 image without `/ColorSpace`; the process inks and
/// the whole of `color_spaces`.
fn jpx_rows() -> impl Iterator<Item = (u32, Doc, &'static str, &'static str)> {
    const CMYK: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/cmyk8_53.jp2");
    const GRAY: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
    const LAB: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/enum14.jp2");
    // An `EnumCS` that no reader has to know (ISO 32000-2 §7.4.9): the space by the channels.
    let mut gray19 = GRAY.to_vec();
    assert_eq!(gray19[0x42..0x4d], *b"colr\x01\0\0\0\0\0\x11");
    gray19[0x4c] = 19;
    let default = format!("/ColorSpace <</DefaultGray {}>>", sep("W"));
    [
        (29, CMYK.to_vec(), (40, 30), "", "CMYK", "DeviceCMYK 4 [page]"),
        (30, GRAY.to_vec(), (37, 23), "", "CMYK", "ICCBased 1 [page]"),
        (31, gray19.clone(), (37, 23), "", "K", "DeviceGray 1 [page]"),
        (32, gray19, (37, 23), &*default, "", ""),
        (33, LAB.to_vec(), (96, 64), "", "CMYK", "Lab 3 [page]"),
    ]
    .map(|(row, bytes, (width, height), resources, inks, spaces)| {
        let doc = Doc::one(
            b"q 10 0 0 10 0 0 cm /Im Do Q",
            &format!("<<{resources} /XObject <</Im 100 0 R>>>>"),
        )
        .obj(
            100,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {width} /Height {height} /Filter /JPXDecode"
                ),
                &bytes,
            ),
        );
        (row, doc, inks, spaces)
    })
    .into_iter()
}

#[test]
fn process_routes() {
    let gray_shading = "<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 10 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";
    let cmyk_shading = "<</ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 10 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>>>";
    let op = overprint(true, true, 1);
    let fill_k = b"/G gs 0 0 0 1 k 0 0 10 10 re f".as_slice();
    let group =
        |space: &str| format!(" /MediaBox [0 0 200 200] /Group <</S /Transparency /CS {space}>>");
    let icc_paint = b"/G gs /X cs 0 0 0 1 scn 0 0 10 10 re f".as_slice();
    let icc_res = format!("<<{op} /ColorSpace <</X [/ICCBased 100 0 R]>>>>");
    let icc_group = |profile: u32| {
        format!(" /Group <</S /Transparency /I true /CS [/ICCBased {profile} 0 R]>>")
    };
    let rows: Vec<(u32, Doc, &str)> = vec![
        (1, Doc::one(b"1 0 0 rg 0 0 10 10 re f", "<<>>"), "CMYK"),
        (
            2,
            Doc::one(b"q 10 0 0 10 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /G ID \x80 EI Q", "<<>>"),
            "K",
        ),
        (
            3,
            Doc::one(b"/Sh sh", &format!("<</Shading <</Sh {cmyk_shading}>>>>")),
            "CMYK",
        ),
        (
            4,
            Doc::one(
                b"/Pattern cs /P scn 0 0 10 10 re f",
                &format!("<</Pattern <</P <</PatternType 2 /Shading {gray_shading}>>>>>>"),
            ),
            "K",
        ),
        (
            5,
            Doc::one(
                b"/P cs 0 0 0 1 /T scn 0 0 10 10 re f",
                "<</ColorSpace <</P [/Pattern /DeviceCMYK]>> /Pattern <</T 100 0 R>>>>",
            )
            .obj(
                100,
                &stream(
                    &format!(
                        "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<{op}>>"
                    ),
                    b"/G gs 0 0 5 5 re f",
                ),
            ),
            "K",
        ),
        (
            6,
            Doc::one(
                b"/M gs",
                "<</ExtGState <</M <</SMask <</S /Luminosity /G 100 0 R>>>>>>>>",
            )
            .obj(
                100,
                &form(
                    b"0 0 0 1 k 0 0 10 10 re f",
                    "",
                    " /Group <</S /Transparency /CS /DeviceGray>>",
                ),
            ),
            "",
        ),
        (
            7,
            Doc::one(b"/G gs 0.2 0 0 1 k 0 0 10 10 re f", &format!("<<{op}>>")),
            "CK",
        ),
        (
            8,
            Doc::one(fill_k, &format!("<<{}>>", overprint(true, true, 0))),
            "CMYK",
        ),
        (
            9,
            Doc::one(fill_k, &format!("<<{}>>", overprint(true, false, 1))),
            "CMYK",
        ),
        (
            10,
            Doc::one(
                b"/G gs 0 0 0 1 K 0 0 10 10 re S",
                &format!("<<{}>>", overprint(true, false, 1)),
            ),
            "K",
        ),
        (
            11,
            Doc::one(
                b"/G gs 0 0 0 1 k BT /F 12 Tf 10 10 Td (a) Tj ET",
                &format!(
                    "<<{op} /Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>"
                ),
            ),
            "K",
        ),
        (
            12,
            Doc::one(
                b"/G gs 0 0 0 1 k q 10 0 0 10 0 0 cm /Im Do Q",
                &format!("<<{op} /XObject <</Im 100 0 R>>>>"),
            )
            .obj(
                100,
                &stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
                    b"\x00",
                ),
            ),
            "K",
        ),
        (
            13,
            Doc::one(
                b"/G gs 0 0 0 1 k q 10 0 0 10 0 0 cm /Im Do Q",
                &format!("<<{op} /XObject <</Im 100 0 R>>>>"),
            )
            .obj(
                100,
                &stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
                    b"\x00\x00\x00\xff",
                ),
            ),
            "CMYK",
        ),
        (
            14,
            Doc::one(
                b"/G gs /I cs 0 scn 0 0 10 10 re f",
                &format!("<<{op} /ColorSpace <</I [/Indexed /DeviceCMYK 0 <000000ff>]>>>>"),
            ),
            "CMYK",
        ),
        (
            15,
            Doc::one(
                b"/G gs /X cs 0 0 0 1 scn 0 0 10 10 re f",
                &format!("<<{op} /ColorSpace <</X [/ICCBased 100 0 R]>>>>"),
            )
            .obj(100, &profile_x()),
            "CMYK",
        ),
        (
            16,
            Doc::new(vec![
                Page::new(fill_k, &format!("<<{op}>>")).extra(&group("/DeviceRGB")),
            ]),
            "CMYK",
        ),
        (
            17,
            Doc::new(vec![
                Page::new(fill_k, &format!("<<{op}>>")).extra(&group("/DeviceCMYK")),
            ]),
            "K",
        ),
        (
            18,
            Doc::new(vec![
                Page::new(fill_k, &format!("<<{op}>>")).extra(&group("[/ICCBased 100 0 R]")),
            ])
            .obj(100, &profile_x()),
            "CMYK",
        ),
        (
            19,
            Doc::one(
                b"/Fm Do /G gs 0 0 0 1 k 0 0 10 10 re f",
                &format!("<<{op} /XObject <</Fm 100 0 R>>>>"),
            )
            .obj(
                100,
                &form(
                    b"/S cs 1 scn 0 0 4 4 re f",
                    &spot_res(""),
                    " /Group <</S /Transparency /I true /CS /DeviceRGB>>",
                ),
            ),
            "K",
        ),
        (20, icc_row("", b"", ""), "K"),
        (
            21,
            Doc::new(vec![
                Page::new(
                    b"/G gs /X cs 0 0 0 1 scn 0 0 10 10 re f",
                    &format!("<<{op} /ColorSpace <</X [/ICCBased 101 0 R]>>>>"),
                ),
            ])
            .obj(100, &profile_x())
            .obj(101, &profile_x())
            .catalog(&format!(" /OutputIntents [{}]", intent(100))),
            "K",
        ),
        (
            22,
            icc_row("", b"", "")
                .obj(102, &profile_z())
                .catalog(&format!(" /OutputIntents [{} {}]", intent(102), intent(100))),
            "CMYK",
        ),
        // The PDF/X intent counts, whatever stands before it.
        (
            22,
            icc_row("", b"", "")
                .obj(102, &profile_z())
                .catalog(&format!(
                    " /OutputIntents [{} {}]",
                    intent(102).replace("GTS_PDFX", "GTS_PDFA1"),
                    intent(100)
                )),
            "K",
        ),
        (
            23,
            icc_row(" /Group <</S /Transparency /CS [/ICCBased 102 0 R]>>", b"", "")
                .obj(102, &profile_z()),
            "CMYK",
        ),
        (
            24,
            icc_row(" /Group <</S /Transparency /CS [/ICCBased 100 0 R]>>", b"", ""),
            "K",
        ),
        (
            25,
            icc_row(
                "",
                b" /OC /L BDC 0.5 g 0 0 5 5 re f EMC",
                " /Properties <</L 103 0 R>>",
            )
            .obj(103, b"<</Type /OCG /Name (L)>>")
            .catalog(&format!(
                " /OutputIntents [{}] /OCProperties <</OCGs [103 0 R] /D <</OFF [103 0 R]>>>>",
                intent(100)
            )),
            "K",
        ),
        // `leave` restores the place. In 26 the second form's group Z is asked anew; in 27 the
        // hidden form's unequal Z ends with the form.
        (
            26,
            icc_row(
                "",
                b" /F1 Do /F2 Do",
                " /XObject <</F1 104 0 R /F2 105 0 R>>",
            )
            .obj(102, &profile_z())
            .obj(104, &form(icc_paint, &icc_res, &icc_group(100)))
            .obj(105, &form(icc_paint, &icc_res, &icc_group(102))),
            "CMYK",
        ),
        (
            27,
            Doc::new(vec![
                Page::new(
                    &[b"/OC /L BDC /F2 Do EMC ".as_slice(), icc_paint].concat(),
                    &format!(
                        "<<{op} /ColorSpace <</X [/ICCBased 100 0 R]>> /XObject <</F2 105 0 R>> /Properties <</L 103 0 R>>>>"
                    ),
                )
                .extra(" /MediaBox [0 0 200 200]"),
            ])
            .obj(100, &profile_x())
            .obj(102, &profile_z())
            .obj(103, b"<</Type /OCG /Name (L)>>")
            .obj(105, &form(icc_paint, &icc_res, &icc_group(102)))
            .catalog(&format!(
                " /OutputIntents [{}] /OCProperties <</OCGs [103 0 R] /D <</OFF [103 0 R]>>>>",
                intent(100)
            )),
            "K",
        ),
        // A group whose `/CS` gives no space converts.
        (
            28,
            Doc::new(vec![
                Page::new(fill_k, &format!("<<{op}>>")).extra(&group("/Foo")),
            ]),
            "CMYK",
        ),
    ];
    let mut rows = rows;
    rows.extend(jpx_rows().map(|(row, doc, expected, _)| (row, doc, expected)));
    let jpx_spaces: BTreeMap<u32, &str> = jpx_rows()
        .map(|(row, _, _, spaces)| (row, spaces))
        .collect();
    // Every row is run, and the rows that differ are listed together.
    let mut wrong = Vec::new();
    for (row, doc, expected) in rows {
        let (data, lists) = process_lists(&doc.bytes());
        let expected = process_set(expected);
        for (list, found) in ["inks", "screening", "layer_inks"].iter().zip(&lists) {
            if found != &expected {
                wrong.push(format!(
                    "row {row}: {list} {found:?}, expected {expected:?}"
                ));
            }
        }
        if row == 15
            && !spaces(&data)
                .iter()
                .any(|space| space.starts_with("ICCBased 4 "))
        {
            wrong.push(format!("row 15: no ICCBased 4 in {:?}", spaces(&data)));
        }
        if let Some(expected) = jpx_spaces.get(&row) {
            let found = spaces(&data).join(", ");
            if &found != expected {
                wrong.push(format!(
                    "row {row}: spaces {found:?}, expected {expected:?}"
                ));
            }
        }
        // `/DefaultGray` in place of the grey of the data: the spot W in each of the three lists.
        if row == 32 {
            let named = [
                ink(&data, InkKind::Spot, "W").is_some_and(|ink| ink.painted == page1()),
                (data.screening.iter().flatten())
                    .flat_map(|screen| &screen.pages)
                    .flat_map(|page| &page.inks)
                    .any(|ink| ink.name == "W"),
                (data.layer_inks.iter().flatten())
                    .flat_map(|set| &set.inks)
                    .any(|ink| ink.name == "W"),
            ];
            if named != [true; 3] {
                wrong.push(format!("row 32: W in the three lists: {named:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What a filter before the JPEG 2000 data gives before the chain fails counts into
/// `ceiling.decoded` for every image object. Five objects over one external file of 16 KB: 1 MiB
/// of spaces, then a byte that is no hexadecimal digit; the ceiling has room for three of them.
///
#[test]
fn failed_filters_of_jpx_are_charged() {
    let folder = std::env::temp_dir().join(format!("s1362-jpx-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let mut packed = [129u8, b' '].repeat(1 << 13);
    packed.extend([0, b'x', 128]);
    std::fs::write(folder.join("d.bin"), &packed).expect("the external file");
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /F (d.bin) \
         /FFilter [/RunLengthDecode /ASCIIHexDecode /JPXDecode]",
        b"",
    );
    let names: String = (0..5).map(|k| format!("/I{k} {} 0 R ", 100 + k)).collect();
    let paints: String = (0..5).map(|k| format!("/I{k} Do ")).collect();
    let doc = (0..5).fold(
        Doc::one(paints.as_bytes(), &format!("<</XObject <<{names}>>>>")),
        |doc, k| doc.obj(100 + k, &image),
    );
    let mut doc = open(&doc.bytes());
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let limits = Limits {
        ceiling: Work {
            decoded: 7 << 19,
            ..Work::default()
        },
        ..Limits::default()
    };
    let list = inks_with(&doc, &limits, None);
    let _ = std::fs::remove_dir_all(&folder);
    let list = list.expect("the inks");
    let of_images = list.notes.iter().filter(|n| n.text.contains("JPEG 2000"));
    let codes: Vec<&str> = of_images.map(|note| &*note.code).collect();
    let (value, limit) = ("info.value", "info.limit");
    assert_eq!(
        codes,
        [value, value, value, limit, limit],
        "{:?}",
        list.notes
    );
}

/// `inks_with` under a `decoded` ceiling of 1 byte.
#[test]
fn intent_ceiling() {
    let limits = Limits {
        ceiling: Work {
            decoded: 1,
            ..Work::default()
        },
        ..Limits::default()
    };
    let run = |doc: Doc| {
        let list = inks_with(&open(&doc.bytes()), &limits, None).expect("the inks");
        let process: BTreeSet<String> = list
            .inks
            .iter()
            .filter(|ink| ink.kind == InkKind::Process && ink.painted == page1())
            .map(|ink| ink.name.clone())
            .collect();
        let limit: Vec<String> = list
            .notes
            .iter()
            .filter(|note| note.code == "info.limit")
            .map(|note| note.text.clone())
            .collect();
        (process, limit)
    };
    // Row 21: the intent's profile is read, its copy finds no room.
    let (process, limit) = run(Doc::new(vec![Page::new(
        b"/G gs /X cs 0 0 0 1 scn 0 0 10 10 re f",
        &format!(
            "<<{} /ColorSpace <</X [/ICCBased 101 0 R]>>>>",
            overprint(true, true, 1)
        ),
    )])
    .obj(100, &profile_x())
    .obj(101, &profile_x())
    .catalog(&format!(" /OutputIntents [{}]", intent(100))));
    assert_eq!(process, process_set("CMYK"));
    assert_eq!(limit.len(), 1, "{limit:?}");
    assert!(
        limit[0].starts_with("call work limit: 1 ICCBased profile objects were not compared"),
        "{limit:?}"
    );
    // Row 23 with a DeviceCMYK paint: the group is compared when it is entered, finds no room and
    // counts as one of another profile.
    let (process, limit) = run(Doc::new(vec![
        Page::new(
            b"/G gs 0 0 0 1 k 0 0 10 10 re f",
            &format!("<<{}>>", overprint(true, true, 1)),
        )
        .extra(" /MediaBox [0 0 200 200] /Group <</S /Transparency /CS [/ICCBased 102 0 R]>>"),
    ])
    .obj(100, &profile_x())
    .obj(102, &profile_z())
    .catalog(&format!(" /OutputIntents [{}]", intent(100))));
    assert_eq!(process, process_set("CMYK"));
    assert_eq!(limit.len(), 1, "{limit:?}");
}

/// What `Data::ink_values` tells of page 1 of each file of `values::rule_rows`.
///
#[test]
fn ink_values_by_rule() {
    let (output, other) = (
        Icc::v4().bytes(&[]),
        Icc::v4().bytes(&[(b"desc", desc_tag(b"Z"))]),
    );
    let mut wrong = Vec::new();
    for row in values::rule_rows(&output, &other) {
        let request = row.request(&output, values::ends, values::whites);
        let report = info_request(&open(&row.bytes), &request, &ifpdf_host::Cancel::new())
            .expect("no refusal");
        schema::check(&report.data);
        let told = values::told(&report.data);
        if told != row.told {
            wrong.push(format!("{}\n  told {told:?}, not {:?}", row.name, row.told));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
