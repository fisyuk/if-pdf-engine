//! A stoppable check: a flag set by the time the call returns gives `conform.cancelled`,
//! whatever way the call would leave by.
mod common;

use common::Base;
use ifpdf_conform::{Limits, Options, Part, Report};
use ifpdf_host::Cancel;
use ifpdf_model::{Bytes, Document};
use ifpdf_pdfx::{X4, check, check_bytes, check_bytes_cancellable, check_cancellable};

fn options(part: Option<&'static Part>) -> Options {
    Options {
        part,
        limits: Limits::default(),
    }
}

/// C2: a file without a claim, a file with one, and an encrypted input with a part given: a report
/// with an unset flag, the same as without one, and a refusal with a set flag.
#[test]
fn a_set_flag_refuses_every_way_out() {
    let mut unclaimed = Base::x4();
    unclaimed.info.clear();
    unclaimed.props.clear();
    let mut encrypted = Base::x4();
    encrypted
        .trailer
        .push_str(" /Encrypt << /Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4 >>");
    let set = Cancel::new();
    set.cancel();
    let json = |report: &Report| serde_json::to_string(report).unwrap();
    for (name, base, part) in [
        ("no claim", unclaimed, None),
        ("a claim", Base::x4(), None),
        ("encrypted", encrypted, Some(&X4)),
    ] {
        let options = options(part);
        let bytes = || Bytes::from(base.bytes());
        let report = check_bytes(bytes(), &options).unwrap();
        assert_eq!(report.claims.is_empty(), name != "a claim", "{name}");
        let same = check_bytes_cancellable(bytes(), &options, &Cancel::new()).unwrap();
        assert_eq!(json(&report), json(&same), "{name}");
        let error = check_bytes_cancellable(bytes(), &options, &set).unwrap_err();
        assert_eq!(error.code, "conform.cancelled", "{name}");
        if part.is_none() {
            let doc = Document::open(bytes(), &ifpdf_model::Limits::default()).unwrap();
            let same = check_cancellable(&doc, &options, &Cancel::new()).unwrap();
            assert_eq!(json(&check(&doc, &options).unwrap()), json(&same), "{name}");
            let error = check_cancellable(&doc, &options, &set).unwrap_err();
            assert_eq!(error.code, "conform.cancelled", "{name}");
        }
    }
}
