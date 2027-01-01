//! An ink that `Data::ink_values` tells empty has no ink on its plate, on the files of T1 and T2
//! (`ifpdf-info/tests/common/values.rs`) drawn by `Separate`. An ink with ink on its plate is in
//! `painted`, on those files and on its own (`painted.rs`).
//!

#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod files;

#[path = "../examples/ink_values/check.rs"]
#[allow(dead_code)] // the stand prints more of what is told
mod check;

use files::{painted, values};
use ifpdf_info::info_request;

/// The files whose `painted` is checked, of those that name an output intent and of those left out.
#[derive(Default)]
struct Seen {
    intents: usize,
    left_out: usize,
}

/// The report of `request` beside the plates of page 1 at 10 ppi; the inks painted with zeros alone.
/// `painted` compares with the first PDF/X output intent, else the first one, so a file where that one
/// holds another profile than `output`, the one drawn in, is left out of its check.
fn compare(
    name: &str,
    bytes: &[u8],
    request: &ifpdf_info::Request<'_>,
    (output, profiles): (&[u8], &ifpdf_render::Profiles),
    seen: &mut Seen,
    wrong: &mut Vec<String>,
) -> usize {
    let doc = files::open(bytes);
    let own = check::own_profile(&doc);
    let same = (own.as_ref()).is_none_or(|(place, bytes)| *place == 0 && bytes == output);
    seen.intents += usize::from(own.is_some() && same);
    seen.left_out += usize::from(!same);
    let report = info_request(&doc, request, &ifpdf_host::Cancel::new()).expect("no refusal");
    let plates = check::plates(&doc, 1, 10, profiles, 1).expect("the plates");
    let mut empty = 0;
    for told in check::told(&report.data, 1, &plates).expect("the page is told") {
        empty += usize::from(told.empty && told.painted);
        if told.empty && told.most > 0 {
            wrong.push(format!("{name}: {} {}", told.ink, told.most));
        }
        if same && told.lost {
            wrong.push(format!("{name}: {} {} not painted", told.ink, told.most));
        }
    }
    empty
}

/// Both ways round: the output profile is the built-in one while the files name another, and then
/// the other one.
#[test]
fn ink_values_against_plates() {
    let built_in = check::profiles(None);
    let built_in = built_in.bytes().output;
    let intent: &[u8] =
        include_bytes!("../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let (mut wrong, mut seen) = (Vec::new(), Seen::default());
    for (output, other) in [(built_in, intent), (intent, built_in)] {
        let profiles = check::profiles(Some(output));
        let mut empty = 0;
        for row in values::rule_rows(output, other)
            .into_iter()
            .chain(values::repeat_rows(output, other))
        {
            let request = row.request(output, ifpdf_inks::extent, ifpdf_inks::white);
            let drawn = (output, &profiles);
            empty += compare(
                &row.name, &row.bytes, &request, drawn, &mut seen, &mut wrong,
            );
        }
        // The check is of something: inks painted with zeros alone are told so.
        assert!(empty > 0);
    }
    // One round: no path of the marks changes with the pair of profiles.
    let profiles = check::profiles(Some(built_in));
    let mut request = ifpdf_info::Request::default();
    request.ink_values = ifpdf_info::InkValues::Colors;
    request.output_profile = Some(built_in);
    for row in painted::group_rows(built_in, intent)
        .into_iter()
        .chain(painted::repeat_rows(built_in, intent))
    {
        let drawn = (built_in, &profiles);
        compare(
            &row.name, &row.bytes, &request, drawn, &mut seen, &mut wrong,
        );
    }
    println!(
        "{} with the intent drawn in, {} left out",
        seen.intents, seen.left_out
    );
    assert!(seen.intents > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
