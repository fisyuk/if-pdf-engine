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
