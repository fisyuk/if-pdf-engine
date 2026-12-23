//
//
use super::*;

fn check(case: &Case) {
    let name = case.name;
    let opened = open(&case.bytes);
    let file = match (case.step, case.outcome, opened) {
        (Step::Open, Outcome::Refuse(kind, text), Err(error)) => {
            assert_eq!(error.kind, kind, "{name}: {error}");
            assert!(error.message.contains(text), "{name}: {error}");
            assert!(error.offset.is_some(), "{name}: {error}");
            return;
        }
        (_, _, Err(error)) => panic!("{name}: refusal at open: {error}"),
        (Step::Open, Outcome::Refuse(..), Ok(_)) => panic!("{name}: opened"),
        (_, _, Ok(file)) => file,
    };
    let opening = codes(file.warnings());
    match (case.step, case.outcome) {
        (Step::Open, Outcome::Clean) => {
            assert!(opening.is_empty(), "{name}: {opening:?}");
            read_everything(&file, name);
        }
        (Step::Open, Outcome::Warn(code)) => {
            assert!(opening.contains(&code), "{name}: {opening:?}");
        }
        (Step::Get(number), outcome) => {
            let result = file.get(ObjId::new(number, 0));
            match (outcome, result) {
                (Outcome::Clean, Ok(Some(parsed))) => {
                    assert!(parsed.warnings.is_empty(), "{name}: {:?}", parsed.warnings);
                }
                (Outcome::Warn(code), Ok(Some(parsed))) => {
                    assert!(codes(&parsed.warnings).contains(&code), "{name}");
                    assert!(!opening.contains(&code), "{name}: {opening:?}");
                }
                (Outcome::Refuse(kind, text), Err(error)) => {
                    assert_eq!(error.kind, kind, "{name}: {error}");
                    assert!(error.message.contains(text), "{name}: {error}");
                    assert_eq!(
                        error.object.map(|id| id.num),
                        Some(number),
                        "{name}: {error}"
                    );
                    assert!(error.offset.is_some(), "{name}: {error}");
                }
                (Outcome::Absent, Ok(None)) => {}
                (outcome, result) => panic!("{name}: {outcome:?} against {result:?}"),
            }
        }
        (Step::Decode(number), outcome) => {
            let parsed = get(&file, number, 0);
            let Body::Stream(stream) = &parsed.body else {
                panic!("{name}: not a stream")
            };
            let result = file.decode(stream, 1 << 20, &mut Work::new(usize::MAX), |_| {});
            match (outcome, result) {
                (Outcome::Clean, Ok(decoded)) => {
                    assert!(
                        decoded.warnings.is_empty(),
                        "{name}: {:?}",
                        decoded.warnings
                    );
                }
                (Outcome::Warn(code), Ok(decoded)) => {
                    assert_eq!(codes(&decoded.warnings), [code], "{name}");
                    let warning = &decoded.warnings[0];
                    assert_eq!(warning.object, Some(ObjId::new(number, 0)), "{name}");
                    assert!(!opening.contains(&code), "{name}: {opening:?}");
                }
                (Outcome::Refuse(kind, text), Err(error)) => {
                    assert_eq!(error.kind, kind, "{name}: {error}");
                    assert!(error.message.contains(text), "{name}: {error}");
                    assert_eq!(error.object, Some(ObjId::new(number, 0)), "{name}: {error}");
                    assert!(error.offset.is_some(), "{name}: {error}");
                }
                (outcome, result) => panic!("{name}: {outcome:?} against {result:?}"),
            }
        }
        (step, outcome) => panic!("{name}: {step:?} {outcome:?}"),
    }
}

/// Every live entry is read, every stream is decoded without warnings.
fn read_everything(file: &File, name: &str) {
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let parsed = file.get(id).unwrap().unwrap();
        assert!(parsed.warnings.is_empty(), "{name}: {id:?}");
        if let Body::Stream(stream) = &parsed.body {
            let decoded = file
                .decode(stream, 1 << 20, &mut Work::new(usize::MAX), |_| {})
                .unwrap();
            assert!(decoded.warnings.is_empty(), "{name}: {id:?}");
        }
    }
}

#[test]
fn every_synthetic_row_has_its_outcome_and_step() {
    let cases = synthetic();
    let mut names = std::collections::BTreeSet::new();
    for case in &cases {
        assert!(names.insert(case.name), "{}", case.name);
        check(case);
    }
}
