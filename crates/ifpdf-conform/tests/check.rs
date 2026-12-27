//! The `check` mechanism on the toy set.
use ifpdf_conform::testing::toy::{DONE, FULL, TOY, TOY_OLD, Toy};
use ifpdf_conform::{
    Cause, Claim, Collector, Date, Edit, Error, Level, Options, PART_RULE, Part, RULE_RULE, Report,
    Rule, RuleSet, Scope, Verdict, check, check_cancellable,
};
use ifpdf_cos::testing::{document, page, paint};
use ifpdf_host::Cancel;
use ifpdf_model::{Batch, Bytes, Dict, Document, Limits, Name, Object, Put};

/// A document with `/Info` from the pairs `info` (a new object, a reference in the trailer).
fn doc(info: &[(&str, Object)]) -> Document {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page("4 0 R", ""),
        paint("0 g"),
    ];
    let mut doc = Document::open(Bytes::from(document(&objects)), &Limits::default()).unwrap();
    let mut dict = Dict::default();
    for (key, value) in info {
        dict.insert(Name::new(*key), value.clone());
    }
    let id = doc.add(Put::Object(Object::Dict(dict))).unwrap();
    doc.set_trailer(Name::new("Info"), Some(Object::Ref(id)))
        .unwrap();
    doc
}

fn text(value: &str) -> Object {
    Object::Str(value.as_bytes().to_vec())
}

fn claim(part: &str) -> (&'static str, Object) {
    ("ToyPart", text(part))
}

fn run(set: &Toy, info: &[(&str, Object)]) -> Report {
    check(&doc(info), set, &Options::default()).unwrap()
}

fn rules(report: &Report) -> Vec<&'static str> {
    report
        .unchecked
        .iter()
        .map(|unchecked| unchecked.rule)
        .collect()
}

#[test]
fn error_fails() {
    let report = run(
        &DONE,
        &[
            claim("Toy-1"),
            ("ToyError", Object::Array(vec![Object::Int(1)])),
        ],
    );
    assert_eq!(report.verdict, Verdict::Fails);
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "toy.error");
    assert_eq!(report.findings[0].clause, "1.1");
    assert_eq!(report.findings[0].level, Level::Error);
}

#[test]
fn not_implemented_shall_is_undetermined() {
    let report = run(&FULL, &[claim("Toy-1")]);
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert_eq!(rules(&report), ["toy.pending"]);
    assert_eq!(report.unchecked[0].cause, Cause::Engine);
    assert!(report.unchecked[0].reason.contains("П9"));
    assert!(report.findings.is_empty());
}

#[test]
fn unchecked_shall_is_undetermined() {
    let report = run(&DONE, &[claim("Toy-1"), ("ToyMissing", Object::Null)]);
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert_eq!(rules(&report), ["toy.missing"]);
    assert_eq!(report.unchecked[0].cause, Cause::File);
}

#[test]
fn should_does_not_change_verdict() {
    let clean = run(&DONE, &[claim("Toy-1")]);
    assert_eq!(clean.verdict, Verdict::Conforms);
    let unread = run(&DONE, &[claim("Toy-1"), ("ToyUnread", Object::Null)]);
    assert_eq!(unread.verdict, clean.verdict);
    assert_eq!(rules(&unread), ["toy.unread"]);
    // A finding of a `Should` rule, given at level `Error`, is a warning.
    let warn = run(&DONE, &[claim("Toy-1"), ("ToyWarn", Object::Null)]);
    assert_eq!(warn.verdict, clean.verdict);
    assert_eq!(warn.findings.len(), 1);
    assert_eq!(warn.findings[0].level, Level::Warning);
}

#[test]
fn not_checked_goes_to_not_checked() {
    let report = run(&DONE, &[claim("Toy-1")]);
    assert_eq!(report.verdict, Verdict::Conforms);
    assert_eq!(report.not_checked.len(), 1);
    assert_eq!(report.not_checked[0].rule, "toy.skip");
    assert_eq!(report.not_checked[0].clause, "4");
    assert!(report.unchecked.is_empty());
}

#[test]
fn unsupported_part_is_undetermined() {
    let report = run(
        &FULL,
        &[
            claim("Toy-0"),
            ("ToyError", Object::Array(vec![Object::Int(1)])),
        ],
    );
    assert_eq!(report.part, Some(&TOY_OLD));
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert_eq!(rules(&report), [PART_RULE]);
    assert!(
        report.findings.is_empty(),
        "the rules of an unsupported part do not run"
    );
}

#[test]
fn no_part_is_not_claimed() {
    for info in [vec![], vec![claim("Toy-7")]] {
        let report = run(&FULL, &info);
        assert_eq!(report.part, None);
        assert!(report.claims.is_empty());
        assert_eq!(report.verdict, Verdict::NotClaimed);
        assert!(report.findings.is_empty() && report.unchecked.is_empty());
        assert!(report.not_checked.is_empty() && report.notes.is_empty());
    }
}

#[test]
fn part_from_options_without_claim() {
    let options = Options {
        part: Some(&TOY),
        ..Options::default()
    };
    let unclaimed = check(&doc(&[]), &DONE, &options).unwrap();
    assert!(unclaimed.claims.is_empty());
    assert_eq!(unclaimed.part, Some(&TOY));
    assert_eq!(unclaimed.verdict, Verdict::Conforms);
    // The call's part outranks the file's claim.
    let claimed = check(&doc(&[claim("Toy-0")]), &DONE, &options).unwrap();
    assert_eq!(claimed.claims.len(), 1);
    assert_eq!(claimed.claims[0].part, &TOY_OLD);
    assert_eq!(claimed.part, Some(&TOY));
    assert_eq!(claimed.verdict, Verdict::Conforms);
}

#[test]
fn part_outside_set_is_refused() {
    // A part of a foreign set: without a refusal the set would give an empty `Conforms`.
    static ALIEN: Part = Part {
        set: "other",
        name: "Other-1",
        standard: "Other 1:2026",
        supported: true,
    };
    for set in [&DONE, &FULL] {
        let options = Options {
            part: Some(&ALIEN),
            ..Options::default()
        };
        let error = check(&doc(&[claim("Toy-1")]), set, &options).unwrap_err();
        assert_eq!(error.code, PART_RULE);
        // The same check with a part of the set passes.
        let own = Options {
            part: Some(&TOY),
            ..Options::default()
        };
        assert!(check(&doc(&[claim("Toy-1")]), set, &own).is_ok());
    }
}

#[test]
fn rule_outside_set_is_unchecked() {
    let clean = run(&DONE, &[claim("Toy-1")]);
    assert_eq!(clean.verdict, Verdict::Conforms);
    // A finding and `unchecked` with an id not from the set are not silently dropped: `Conforms` →
    // `Undetermined`. The finding `toy.skip` (a rule of the set that does not run) is discarded.
    let typo = run(&DONE, &[claim("Toy-1"), ("ToyTypo", Object::Null)]);
    assert_eq!(typo.verdict, Verdict::Undetermined);
    assert!(typo.findings.is_empty());
    assert_eq!(rules(&typo), [RULE_RULE, RULE_RULE]);
    let reasons: Vec<&str> = typo.unchecked.iter().map(|u| u.reason.as_str()).collect();
    assert!(
        reasons.iter().any(|reason| reason.contains("toy.eror")),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|reason| reason.contains("toy.mising")),
        "{reasons:?}"
    );
    assert!(typo.unchecked.iter().all(|u| u.cause == Cause::Engine));
}

#[test]
fn findings_are_ordered_and_report_is_deterministic() {
    let info = [
        claim("Toy-1"),
        ("ToyWarn", Object::Null),
        ("ToyMissing", Object::Null),
        ("ToyUnread", Object::Null),
        (
            "ToyError",
            Object::Array(vec![Object::Int(3), Object::Int(1), Object::Int(2)]),
        ),
    ];
    let report = run(&FULL, &info);
    let order: Vec<_> = report
        .findings
        .iter()
        .map(|finding| (finding.place.page, finding.rule))
        .collect();
    assert_eq!(
        order,
        [
            (None, "toy.warn"),
            (Some(1), "toy.error"),
            (Some(2), "toy.error"),
            (Some(3), "toy.error"),
        ]
    );
    assert_eq!(rules(&report), ["toy.missing", "toy.pending", "toy.unread"]);
    let json = serde_json::to_string(&report).unwrap();
    assert_eq!(json, serde_json::to_string(&run(&FULL, &info)).unwrap());
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["part"], "Toy-1");
    assert_eq!(value["claims"][0]["part"], "Toy-1");
    assert_eq!(value["verdict"], "fails");
}

#[test]
fn maintain_and_drop_claim_edit_info() {
    let mut doc = doc(&[claim("Toy-1")]);
    let claims = FULL
        .claims(&doc, &ifpdf_conform::Limits::default())
        .unwrap();
    let date = Date::new(2026, 12, 4, 10, 0, 0, Some(0)).unwrap();
    doc.batch(|batch| {
        FULL.maintain(batch, &claims[0], Edit::Content, &date)
            .map_err(|e| ifpdf_model::Error::new(ifpdf_model::ErrorKind::Argument, e.message))
    })
    .unwrap();
    let info = doc.info().unwrap();
    assert_eq!(
        info.get(b"ModDate"),
        Some(&Object::Str(date.pdf().unwrap()))
    );
    doc.batch(|batch| {
        FULL.drop_claim(batch, &claims[0])
            .map_err(|e| ifpdf_model::Error::new(ifpdf_model::ErrorKind::Argument, e.message))
    })
    .unwrap();
    let report = check(&doc, &FULL, &Options::default()).unwrap();
    assert_eq!(report.verdict, Verdict::NotClaimed);
}

/// The toy set whose walk sets the flag of the check, then returns `end`.
struct Stops(Cancel, Option<Error>);

impl RuleSet for Stops {
    fn set(&self) -> &'static str {
        DONE.set()
    }

    fn parts(&self) -> &'static [&'static Part] {
        DONE.parts()
    }

    fn rules(&self) -> Vec<&'static Rule> {
        DONE.rules()
    }

    fn claims(&self, doc: &Document, limits: &ifpdf_conform::Limits) -> Result<Vec<Claim>, Error> {
        DONE.claims(doc, limits)
    }

    fn run(
        &self,
        _: &Document,
        _: &'static Part,
        _: &[Scope],
        _: &ifpdf_conform::Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        assert!(!out.cancel().is_cancelled());
        self.0.cancel();
        assert!(out.cancel().is_cancelled(), "the flag of the call");
        self.1.clone().map_or(Ok(()), Err)
    }

    fn maintain(&self, _: &mut Batch<'_>, _: &Claim, _: Edit, _: &Date) -> Result<(), Error> {
        Ok(())
    }

    fn drop_claim(&self, _: &mut Batch<'_>, _: &Claim) -> Result<(), Error> {
        Ok(())
    }
}

/// A flag set during the walk of the set wins over the report and over an error of the set; the
/// set reads it through the collector.
#[test]
fn flag_set_in_the_walk_wins() {
    for end in [None, Some(Error::new("toy.refused", "an error of the set"))] {
        let cancel = Cancel::new();
        let set = Stops(cancel.clone(), end);
        let found = check_cancellable(&doc(&[claim("Toy-1")]), &set, &Options::default(), &cancel);
        assert_eq!(found.unwrap_err().code, "conform.cancelled");
    }
}
