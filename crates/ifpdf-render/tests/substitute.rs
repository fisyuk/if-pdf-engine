//! A6 and A7 of the brief S1-41 (R6, R12): substitution of non-embedded simple fonts outside the
//! map.
//!
//! - `rollback_fit`: the rollback of A6 'width fitting removed' (`FontLimits::no_fit`): the own
//!   render of the A4 cases (`S1-41-*`, `§19-174…180`, `187`; `tiffsep`) against the gs hash from
//!   `tests/text.tsv` fails the cases with fitting; the number is in `measurements.md`.
//! - `info_matches_render`: A7: the file of the substitution information (`Font::substitute`, read
//!   by `ifpdf-info`) equals the file of the render note 'substituted F'.
//! - `note_marks`: the marks of the note by which the stand (`render_stand`) counts the row 'text
//!   by substitution' (diff review of landing 1, M3): by flags [`SUBSTITUTE_FLAGS`], `Helv`
//!   [`SUBSTITUTE_ALIAS`], a name from the map neither.

#[path = "text/build.rs"]
mod build;
#[path = "text/cases.rs"]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
#[allow(dead_code)]
mod contour;
#[path = "text/families.rs"]
mod families;

use std::collections::BTreeMap;
use std::sync::Arc;

use cases::Expect;
use common::*;
use ifpdf_content::{Flow, Font, Interpreter, Paint, PaintKind, Sink, Substitute};
use ifpdf_model::Warning;
use ifpdf_render::{Bits, Options, SUBSTITUTE_ALIAS, SUBSTITUTE_CJK, SUBSTITUTE_FLAGS, render};

const FILE: &str = include_str!("text.tsv");

/// The A4 substitution cases.
fn substituted(name: &str) -> bool {
    name.starts_with("S1-41-")
        || ["174", "175", "176", "177", "178", "179", "180", "187"]
            .iter()
            .any(|n| name == format!("§19-{n}"))
}

/// The gs `tiffsep` hashes from `text.tsv`: (name, ppi) → hash.
fn gs_hashes() -> BTreeMap<(String, u32), String> {
    FILE.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c.get(1) == Some(&"tiffsep")).then(|| {
                (
                    (c[0].to_string(), c[2].parse().unwrap()),
                    c[5].trim_start_matches("std:").to_string(),
                )
            })
        })
        .collect()
}

fn hash(pdf: &[u8], options: &Options) -> String {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    plates_hash(&to_gsref(&render(&doc, &page, options).unwrap().plates))
}

#[test]
fn rollback_fit() {
    let gs = gs_hashes();
    let (mut total, mut failed) = (0, Vec::new());
    for case in cases::all()
        .into_iter()
        .filter(|c| substituted(&c.name) && matches!(c.expect, Expect::Match))
    {
        // The resolutions `text.tsv` keeps (S1-81-P6: no 600 ppi for S1-41).
        for ppi in case
            .ppis
            .iter()
            .copied()
            .filter(|&ppi| families::at_resolution(&case.name, ppi))
        {
            let theirs = gs.get(&(case.name.clone(), ppi)).expect("row of text.tsv");
            let mut o = common::gs_options(ppi);
            o.bits = Bits::Eight;
            assert_eq!(
                &hash(&case.pdf, &o),
                theirs,
                "{} {ppi}: without the rollback",
                case.name
            );
            o.fonts.no_fit = true;
            total += 1;
            if &hash(&case.pdf, &o) != theirs {
                failed.push(format!("{} {ppi}", case.name));
            }
        }
    }
    eprintln!(
        "rollback 'width fitting removed': failed {} of {total}: {}",
        failed.len(),
        failed.join(", ")
    );
    for name in ["S1-41-fit-sans", "S1-41-fit-serif-bold", "S1-41-fit-nofd"] {
        assert!(failed.iter().any(|f| f.starts_with(name)), "{name}");
    }
    assert!(
        !failed.iter().any(|f| f.starts_with("S1-41-wide")),
        "wide /Widths: without fitting"
    );
}

#[derive(Default)]
struct Fonts(Vec<Arc<Font>>);

impl Sink for Fonts {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    /// This sink collects the fonts the renderer draws, the stand-in of an unknown CMap included.
    /// What `ifpdf info` reports is pinned by `cid_field` of `ifpdf-info/tests/substitute.rs`.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind {
            self.0.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// The font substitutions of a page (information, `Font::substitute`) and the warnings of its
/// render (72 ppi, draft) for the A4 cases and the non-embedded ones.
fn observed() -> Vec<(String, Vec<Substitute>, Vec<Warning>)> {
    cases::all()
        .into_iter()
        .filter(|c| substituted(&c.name) || c.unembedded)
        .map(|case| {
            let doc = open(&case.pdf);
            let page = doc.page(1).unwrap().unwrap();
            let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
                .unwrap()
                .value;
            let mut sink = Fonts::default();
            interpreter.run(&page, &mut sink).unwrap();
            let subs = sink.0.iter().filter_map(|f| f.substitute).collect();
            let mut o = common::gs_options(72);
            o.draft = true;
            let rendered = render(&doc, &page, &o).unwrap();
            (case.name, subs, rendered.warnings)
        })
        .collect()
}

#[test]
fn info_matches_render() {
    let mut seen = 0;
    for (name, subs, warnings) in observed() {
        let info: Vec<&str> = subs.iter().filter_map(|s| s.file()).collect();
        let noted: Vec<&str> = warnings
            .iter()
            .filter_map(|w| w.text.split_once(" is not embedded: substituted with "))
            .map(|(_, rest)| rest.split([' ', ',']).next().unwrap())
            .collect();
        let mut a = info.clone();
        a.sort_unstable();
        a.dedup();
        let mut b = noted.clone();
        b.sort_unstable();
        b.dedup();
        assert_eq!(a, b, "{name}");
        seen += usize::from(!a.is_empty());
    }
    assert!(seen > 10, "cases with a substitution: {seen}");
}

#[test]
fn note_marks() {
    let mut seen = [0usize; 3];
    for (name, subs, warnings) in observed() {
        // The substitution notes, as the stand selects them.
        let notes: Vec<&str> = warnings
            .iter()
            .filter(|w| {
                w.code == "pdf.content" && w.text.contains("is not embedded: substituted with")
            })
            .map(|w| w.text.as_str())
            .collect();
        let counted = notes
            .iter()
            .filter(|t| t.contains(SUBSTITUTE_FLAGS) || t.contains(SUBSTITUTE_ALIAS))
            .count();
        let mut outside = false;
        for sub in &subs {
            let (slot, file, mark) = match *sub {
                Substitute::Flags(file) => (0, file, SUBSTITUTE_FLAGS),
                Substitute::Alias(file) => (1, file, SUBSTITUTE_ALIAS),
                Substitute::Named(file) => (2, file, " (class 2)"),
                // Symbol, ZapfDingbats (brief S1-74, R5): the note is as for the map.
                Substitute::Symbolic(file) => (2, file, " (class 2)"),
                Substitute::Refused => continue,
                // A non-embedded CID (R7): its own note, the class 'by decision'.
                Substitute::Cjk => {
                    assert!(
                        notes.iter().any(|t| t.contains(SUBSTITUTE_CJK)),
                        "{name}: no CJK note: {notes:?}"
                    );
                    continue;
                }
            };
            outside |= slot < 2;
            seen[slot] += 1;
            let want = format!("substituted with {file}{mark}");
            assert!(
                notes.iter().any(|t| t.contains(&want)),
                "{name}: no note '{want}': {notes:?}"
            );
        }
        assert_eq!(
            counted > 0,
            outside,
            "{name}: bench count {counted}: {notes:?}"
        );
    }
    assert!(
        seen.iter().all(|n| *n > 0),
        "by flags, Helv, from the map: {seen:?}"
    );
}
