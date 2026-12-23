//! Coverage of the rules table: the list of veraPDF 1.30.4 profiles
//! (`tests/data/verapdf-1.30.4-rules.tsv`, identifiers only) and [`ifpdf_pdfa::RULES`] match; each
//! row has a class, a landing and a requirements row.
use std::collections::BTreeSet;

use ifpdf_conform::{RuleSet, Status};
use ifpdf_pdfa::{NOT_CHECKED_LINKS, RULES, SET, entry};

const TSV: &str = include_str!("data/verapdf-1.30.4-rules.tsv");
const ATTRIBUTION: &str = "# veraPDF validation profiles v1.30.4 \
     (github.com/veraPDF/veraPDF-validation-profiles), CC BY 4.0";

/// Profile rule ids: `pdfa<part>:<clause>-<number>`.
fn profile_ids() -> Vec<String> {
    let mut lines = TSV.lines();
    assert_eq!(
        lines.next(),
        Some(ATTRIBUTION),
        "the first line is the attribution"
    );
    lines
        .map(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            assert_eq!(cells.len(), 3, "list line: {line}");
            format!("pdfa{}:{}-{}", cells[0], cells[1], cells[2])
        })
        .collect()
}

#[test]
fn every_profile_rule_has_a_row_and_every_row_a_source() {
    let ids = profile_ids();
    assert_eq!(
        ids.len(),
        443,
        "rules of the profiles 1b, 2b, 3b (129 + 144 + 146) and beyond them in 1a, 2a, 2u, \
         3a, 3u (6 + 9 + 9)"
    );
    let unique: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), ids.len(), "repeated id in the list");
    for id in &ids {
        let row = entry(id).unwrap_or_else(|| panic!("profile rule {id} without a RULES row"));
        assert!(!row.own, "{id}: the profile rule is marked as own");
    }
    let mut seen = BTreeSet::new();
    for row in &RULES {
        let id = row.rule.id;
        assert!(seen.insert(id), "repeated id {id} in RULES");
        assert!(
            row.own || unique.contains(id),
            "{id}: a RULES row without a profile rule and not own"
        );
    }
    assert_eq!(SET.rules().len(), RULES.len());
}

#[test]
fn every_row_has_class_landing_requirement_and_part_of_its_prefix() {
    for row in &RULES {
        let id = row.rule.id;
        assert!(!row.landing.is_empty(), "{id}: no landing");
        assert!(
            //
            row.own || (1..=59).contains(&row.row),
            "{id}: no row of requirements.md"
        );
        let prefix = id.split(':').next().unwrap_or_default();
        let standard = match prefix {
            "pdfa1" => "ISO 19005-1:2005",
            "pdfa2" => "ISO 19005-2:2011",
            "pdfa3" => "ISO 19005-3:2012",
            other => panic!("{id}: prefix {other}"),
        };
        assert!(!row.rule.clauses.is_empty(), "{id}: no clauses");
        for (part, _) in row.rule.clauses {
            assert_eq!(
                part.standard, standard,
                "{id}: part {} is not its own part",
                part.name
            );
        }
        match row.rule.status {
            Status::NotChecked { reason } => {
                assert!(!reason.is_empty(), "{id}: 'not checked' without a reason");
                let links: Vec<&str> = NOT_CHECKED_LINKS
                    .iter()
                    .filter(|(rule, _)| *rule == id)
                    .map(|(_, link)| *link)
                    .collect();
                assert!(
                    matches!(links.as_slice(), [link] if names_t_line(link)),
                    "{id}: 'not checked' without one link to a T row: {links:?}"
                );
            }
            Status::NotImplemented { landing } => {
                assert_eq!(
                    landing, row.landing,
                    "{id}: landing of the status and the row"
                )
            }
            Status::Checked => {}
        }
    }
    for (id, _) in NOT_CHECKED_LINKS {
        assert!(
            entry(id).is_some_and(|row| matches!(row.rule.status, Status::NotChecked { .. })),
            "{id}: a link without a 'not checked' row"
        );
    }
}

/// A T-line of a design (`T138`): a Latin `T` followed by a digit.
fn names_t_line(link: &str) -> bool {
    link.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'T' && pair[1].is_ascii_digit())
}

//
//
fn level_rule_levels(id: &str) -> Option<&'static [&'static str]> {
    let (prefix, tail) = id.split_once(':')?;
    let clause = tail.rsplit_once('-').map_or(tail, |(clause, _)| clause);
    match prefix {
        "pdfa1" if clause == "6.3.8" || clause.starts_with("6.8.") => Some(&["PDF/A-1a"]),
        "pdfa2" | "pdfa3" if clause == "6.2.11.7.2" => Some(if prefix == "pdfa2" {
            &["PDF/A-2a", "PDF/A-2u"]
        } else {
            &["PDF/A-3a", "PDF/A-3u"]
        }),
        "pdfa2" if clause == "6.2.11.7.3" || clause.starts_with("6.7.") => Some(&["PDF/A-2a"]),
        "pdfa3" if clause == "6.2.11.7.3" || clause.starts_with("6.7.") => Some(&["PDF/A-3a"]),
        _ => None,
    }
}

#[test]
fn profile_rule_lists_every_level_of_its_part() {
    for row in RULES.iter().filter(|row| !row.own) {
        let names: BTreeSet<&str> = row.rule.clauses.iter().map(|(part, _)| part.name).collect();
        let every: &[&str] = match row.rule.id.split(':').next() {
            Some("pdfa1") => &["PDF/A-1a", "PDF/A-1b"],
            Some("pdfa2") => &["PDF/A-2a", "PDF/A-2b", "PDF/A-2u"],
            _ => &["PDF/A-3a", "PDF/A-3b", "PDF/A-3u"],
        };
        let expected = level_rule_levels(row.rule.id).unwrap_or(every);
        assert_eq!(names, expected.iter().copied().collect(), "{}", row.rule.id);
        let clauses: BTreeSet<&str> = row.rule.clauses.iter().map(|(_, clause)| *clause).collect();
        assert_eq!(
            clauses.len(),
            1,
            "{}: one clause for all levels",
            row.rule.id
        );
    }
}
