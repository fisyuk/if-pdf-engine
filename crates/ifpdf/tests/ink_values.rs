//! An ink that `Data::ink_values` tells empty has no ink on its plate, on the files of T1 and T2
//! (`ifpdf-info/tests/common/values.rs`) drawn by `Separate`.

#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod files;

#[path = "../examples/ink_values/check.rs"]
#[allow(dead_code)] // the stand prints more of what is told
mod check;

use files::values;
use ifpdf_info::info_request;

/// Both ways round: the output profile is the built-in one while the files name another, and then
/// the other one.
#[test]
fn ink_values_against_plates() {
    let built_in = check::profiles(None);
    let built_in = built_in.bytes().output;
    let intent: &[u8] =
        include_bytes!("../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let mut wrong = Vec::new();
    for (output, other) in [(built_in, intent), (intent, built_in)] {
        let profiles = check::profiles(Some(output));
        let mut empty = 0;
        for row in values::rule_rows(output, other)
            .into_iter()
            .chain(values::repeat_rows(output, other))
        {
            let doc = files::open(&row.bytes);
            let request = row.request(output, ifpdf_inks::extent, ifpdf_inks::white);
            let report =
                info_request(&doc, &request, &ifpdf_host::Cancel::new()).expect("no refusal");
            let plates = check::plates(&doc, 1, 10, &profiles, 1).expect("the plates");
            for told in check::told(&report.data, 1, &plates).expect("the page is told") {
                empty += usize::from(told.empty && told.painted);
                if told.empty && told.most > 0 {
                    wrong.push(format!("{}: {} {}", row.name, told.ink, told.most));
                }
            }
        }
        // The check is of something: inks painted with zeros alone are told so.
        assert!(empty > 0);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
