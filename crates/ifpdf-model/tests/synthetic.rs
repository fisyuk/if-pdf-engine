//
mod common;

use common::cases::cases;
use common::{run, verify};

#[test]
fn every_row_matches_the_model_column() {
    let mut failures = Vec::new();
    let all = cases();
    let mut names = std::collections::BTreeSet::new();
    for case in &all {
        assert!(names.insert(case.name), "name {} is repeated", case.name);
        let (outcome, document) = run(&case.bytes);
        if let Err(problem) = verify(&outcome, &case.expect) {
            failures.push(format!("{} ({}): {problem}", case.name, case.table));
            continue;
        }
        if let (Some(check), Some(document)) = (&case.check, &document)
            && let Err(problem) = check(document)
        {
            failures.push(format!("{} ({}): {problem}", case.name, case.table));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {}:\n{}",
        failures.len(),
        all.len(),
        failures.join("\n")
    );
}

/// What the readings now go past keeps under `-dPDFSTOPONERROR` the exit of Ghostscript:
/// `false` the refusal with its ending.
#[test]
fn stop_variant_stops_where_gs_does() {
    const ROWS: [(&str, bool); 41] = [
        ("catalog_no_type", false),
        ("catalog_other_type", false),
        ("info_direct", true),
        ("info_chain", true),
        ("info_not_dict", false),
        ("info_string", false),
        ("info_loop", false),
        ("info_stream", false),
        ("ver_loop", true),
        ("oi_not_array", true),
        ("oi_loop", true),
        ("root_type_no_name", true),
        ("kids_int", false),
        ("page_is_stream", false),
        ("page_wrong_type", false),
        ("page_no_type", false),
        ("p2_no_type", false),
        ("node_no_type", false),
        ("node_other_type", false),
        ("node_is_stream", false),
        ("kids_inner_not_array", true),
        ("empty_tree", true),
        ("no_kids_count0", true),
        ("kids_empty_count1", false),
        ("kids_null_only", false),
        ("count_more", false),
        ("count_less", false),
        ("count_negative", false),
        ("count_missing", false),
        ("count_missing_ref", false),
        ("count_fraction", false),
        ("count_inner_wrong", false),
        ("inner_count_less", false),
        ("inner_count_zero", false),
        ("kids_cycle", false),
        ("cyc_root_after_leaf", false),
        ("cyc_before_leaf", false),
        ("kids_cycle_deep", true),
        ("cyc_after_leaf", true),
        ("cyc_self_inner", true),
        ("cyc_mid", true),
    ];
    let all = cases();
    let mut wrong = Vec::new();
    for (name, opens) in ROWS {
        let case = all.iter().find(|case| case.name == name).expect(name);
        let read = ifpdf_model::Document::open_gs_reading_stop(
            ifpdf_model::Bytes::from(case.bytes.clone()),
            &ifpdf_model::Limits::default(),
            ifpdf_model::Repair::off(),
        );
        match read {
            Ok(_) if opens => {}
            Err(error) if !opens && error.message.ends_with(ifpdf_model::GS_STOP) => {}
            Ok(_) => wrong.push(format!("{name}: opens")),
            Err(error) => wrong.push(format!("{name}: {error}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
