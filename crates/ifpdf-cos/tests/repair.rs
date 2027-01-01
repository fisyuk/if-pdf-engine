//! Input repair: reading by the standard with any set and writing the inputs of step 2 (step 6,
//! check (zh)).
//!
//! Catches: a repaired file whose objects or kinds ≠ gs, and repair work that grows faster than
//! the input; axes: the repair set (standard, gs) — the reading path; the damage kind (header
//! offset, zero offsets, startxref, truncated bodies) — the repair branch; input size ×2–×4 — the
//! work of that branch, by the CPU time of the test thread.
mod cpu_time;

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ifpdf_cos::testing::compare::roundtrip;
use ifpdf_cos::{
    Body, Bytes, Entry, Error, ErrorKind, File, Limits, ObjId, Repair, RepairKind, SaveOptions,
};

/// A classic PDF: `prefix`, `%PDF-1.7`, the bodies `objects` (number, body) in order, the table by
/// subsections of consecutive numbers, a trailer with `/Size size`. The offsets are from `%`
/// (`from_zero = false`, §7.5.2) or from byte 0.
fn pdf(prefix: &[u8], from_zero: bool, objects: &[(u32, &str)], size: u32) -> Vec<u8> {
    let base = if from_zero { 0 } else { prefix.len() };
    let mut out = prefix.to_vec();
    out.extend_from_slice(b"%PDF-1.7\n");
    let mut rows = vec![(0u32, None)];
    for &(number, body) in objects {
        rows.push((number, Some(out.len() - base)));
        out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    rows.sort_unstable();
    let xref = out.len() - base;
    out.extend_from_slice(b"xref\n");
    let mut runs: Vec<Vec<(u32, Option<usize>)>> = Vec::new();
    for row in rows {
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|last| last.0 + 1 == row.0) => run.push(row),
            _ => runs.push(vec![row]),
        }
    }
    for run in runs {
        out.extend_from_slice(format!("{} {}\n", run[0].0, run.len()).as_bytes());
        for (_, offset) in run {
            let line = match offset {
                Some(offset) => format!("{offset:010} 00000 n \n"),
                None => String::from("0000000000 65535 f \n"),
            };
            out.extend_from_slice(line.as_bytes());
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &str = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
const PAGE: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R >>";
const CONTENT: &str = "<< /Length 10 >>\nstream\n0 0 1 1 re\nendstream";

fn four() -> Vec<(u32, &'static str)> {
    vec![(1, CATALOG), (2, PAGES), (3, PAGE), (4, CONTENT)]
}

fn open(bytes: &[u8], repair: Repair) -> Result<File, Error> {
    File::open_with(Bytes::from(bytes.to_vec()), &Limits::default(), repair)
}

fn codes(file: &File) -> BTreeSet<&'static str> {
    file.warnings().iter().map(|warning| warning.code).collect()
}

/// The values of all live objects: equality of two files by content.
fn values(file: &File) -> Vec<(u32, String)> {
    file.index()
        .entries
        .keys()
        .filter_map(|&number| {
            let parsed = file.get(ObjId::new(number, 0)).ok()??;
            let text = match &parsed.body {
                Body::Object(object) => format!("{object:?}"),
                Body::Stream(stream) => format!("{:?} {:?}", stream.dict, &stream.data[..]),
            };
            Some((number, text))
        })
        .collect()
}

fn sets() -> [Repair; 2] {
    [Repair::off(), Repair::gs()]
}

/// Garbage before `%PDF-`: offsets from `%` — by the standard (T1), from byte 0 — case 2 (T7); with
/// any set the file is read as the same one without the garbage.
#[test]
fn bytes_before_header_keep_the_objects() {
    let clean = open(&pdf(b"", false, &four(), 5), Repair::off()).unwrap();
    for repair in sets() {
        for (from_zero, code) in [(false, "pdf.header"), (true, "pdf.offset_base")] {
            let bytes = pdf(b"junk junk (\n", from_zero, &four(), 5);
            let file = open(&bytes, repair).unwrap();
            assert!(
                codes(&file).contains(code),
                "{from_zero}: {:?}",
                codes(&file)
            );
            assert!(!file.repaired(), "{from_zero}");
            assert_eq!(values(&file), values(&clean), "{from_zero}");
            assert_eq!(&file.input()[..], &bytes[..], "{from_zero}");
        }
    }
}

/// The header window is `Limits::header_window` (T4): `%` at `window − 1` is read, at `window` —
/// not; a wider window — read.
#[test]
fn header_window_is_the_limit() {
    let limits = Limits::default();
    let at = |offset: usize| pdf(&vec![b' '; offset], false, &four(), 5);
    let open =
        |bytes: Vec<u8>, limits: &Limits| File::open_with(Bytes::from(bytes), limits, Repair::gs());
    assert!(open(at(limits.header_window - 1), &limits).is_ok());
    let error = open(at(limits.header_window), &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    let wider = Limits {
        header_window: limits.header_window + 1,
        ..limits
    };
    assert!(open(at(limits.header_window), &wider).is_ok());
}

/// A `%PDF-` header whose version does not read as M.m (ISO 32000-2 §7.5.2). With the default set
/// the four measured shapes open as 1.0: `1.` with `pdf.header`, `a.4`, `x` and the empty version
/// with `pdf.repair_header`; with the set of the `stop()` kinds the three refuse with
/// `pdf.malformed`, as gs stops, and `1.` opens. Catches a shape missed by the parse, a default set
/// without the kind, and the kind put into `stop()`.
#[test]
fn header_without_version_digits() {
    let clean = pdf(b"", false, &four(), 5);
    // The header line of `pdf` (`%PDF-1.7` and EOL) replaced by one of the same length: the
    // shape, EOL, a comment line, so the offsets stay.
    let with = |shape: &str| {
        let line = b"%PDF-1.7\n".len();
        let mut head = format!("%PDF-{shape}\n").into_bytes();
        match line - head.len() {
            0 => {}
            1 => head.push(b'\n'),
            pad => {
                head.extend(std::iter::repeat_n(b'%', pad - 1));
                head.push(b'\n');
            }
        }
        let mut bytes = clean.clone();
        bytes[..line].copy_from_slice(&head);
        bytes
    };
    let by_default = Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.by_default()));
    let stop = Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.stop()));
    let read = open(&clean, Repair::off()).expect("the clean file");
    let one_zero = ifpdf_cos::Version { major: 1, minor: 0 };
    for (shape, code) in [
        ("1.", "pdf.header"),
        ("a.4", "pdf.repair_header"),
        ("x", "pdf.repair_header"),
        ("", "pdf.repair_header"),
        ("\x1b[3", "pdf.repair_header"),
    ] {
        let bytes = with(shape);
        let file = open(&bytes, by_default).unwrap_or_else(|error| panic!("{shape:?}: {error}"));
        assert_eq!(file.header(), one_zero, "{shape:?}");
        assert!(codes(&file).contains(code), "{shape:?}: {:?}", codes(&file));
        assert_eq!(values(&file), values(&read), "{shape:?}");
        // The text is one line without the control characters of the file.
        let control = |warning: &ifpdf_cos::Warning| warning.text.contains(char::is_control);
        assert!(!file.warnings().iter().any(control), "{shape:?}");
        let stopped = open(&bytes, stop);
        if code == "pdf.header" {
            if let Err(error) = stopped {
                panic!("{shape:?}: {error}");
            }
        } else {
            let error = stopped.err().unwrap_or_else(|| panic!("{shape:?}: opened"));
            assert_eq!(error.code(), "pdf.malformed", "{shape:?}: {error}");
            assert!(
                error
                    .message
                    .contains("the %PDF- header has no version number"),
                "{shape:?}: {error}"
            );
        }
    }
}

/// A number greater than `/Size` — no such object (Table 15, T3) with any set: reading gives
/// `None`, as for a number without an entry; the file layout without gaps.
#[test]
fn number_above_size_is_absent() {
    let mut objects = four();
    objects.push((6, "(beyond)"));
    for repair in sets() {
        let file = open(&pdf(b"", false, &objects, 5), repair).unwrap();
        assert!(codes(&file).contains("pdf.size"), "{:?}", codes(&file));
        assert!(!codes(&file).contains("pdf.gap"), "{:?}", codes(&file));
        assert_eq!(file.get(ObjId::new(6, 0)).unwrap(), None);
        assert_eq!(
            file.get(ObjId::new(6, 0)).unwrap(),
            file.get(ObjId::new(7, 0)).unwrap()
        );
        assert_eq!(file.index().size, 5);
    }
}

/// A number equal to `/Size` is the kind `size` (T3): without the kind a refusal, with the kind the
/// object is read.
#[test]
fn number_equal_to_size_is_a_kind() {
    let mut objects = four();
    objects.push((5, "(equal)"));
    let bytes = pdf(b"", false, &objects, 5);
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Size),
    );
    for repair in [Repair::off(), without] {
        let error = open(&bytes, repair).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    }
    for repair in [Repair::only([RepairKind::Size]), Repair::gs()] {
        let file = open(&bytes, repair).unwrap();
        assert!(codes(&file).contains("pdf.repair_size"));
        assert!(file.repaired());
        assert!(file.get(ObjId::new(5, 0)).unwrap().is_some());
        assert_eq!(file.index().size, 6);
    }
}

/// Writing the inputs of step 2 (R5, check (zh)): a full one — with `%PDF-` at byte 0, without
/// header warnings. The half about appending (the input bytes whole and the new section in the same
/// base) is a test of the appending crate: it is outside this repository.
#[test]
fn writes_of_bytes_before_header() {
    for from_zero in [false, true] {
        let bytes = pdf(b"junk\n", from_zero, &four(), 5);
        let full = roundtrip(
            &bytes,
            &SaveOptions::default(),
            &BTreeSet::new(),
            |_| Ok(()),
        )
        .unwrap_or_else(|failure| panic!("{from_zero}: {failure:?}"));
        assert!(full.saved.bytes.starts_with(b"%PDF-"), "{from_zero}");
        let warnings = codes(&full.output);
        assert!(
            !warnings.contains("pdf.header") && !warnings.contains("pdf.offset_base"),
            "{from_zero}: {warnings:?}"
        );
    }
}

// --- Xref rebuild (R3, step 3) ---

use ifpdf_cos::testing::broken;
use ifpdf_cos::{Object, Parsed};

fn case(name: &str) -> Vec<u8> {
    broken::rebuild_cases()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, bytes)| bytes)
        .unwrap_or_default()
}

fn parsed(file: &File, id: ObjId) -> Option<std::sync::Arc<Parsed>> {
    file.get(id).ok().flatten()
}

fn dict_ref(file: &File, id: ObjId, key: &[u8]) -> Option<Object> {
    match &parsed(file, id)?.body {
        Body::Object(Object::Dict(dict)) => dict.get(key).cloned(),
        _ => None,
    }
}

/// The colourants of the content of page `page` (from 1) by the tree from `/Root`: 'C+Y', 'C', 'M',
/// 'K', 'pusto'; 'oshibka' — reading the content failed.
fn ink(file: &File, page: usize) -> String {
    let Some(Object::Ref(pages)) = dict_ref(file, file.root(), b"Pages") else {
        return String::from("нет /Pages");
    };
    let Some(Object::Array(kids)) = dict_ref(file, pages, b"Kids") else {
        return String::from("нет /Kids");
    };
    let Some(Object::Ref(leaf)) = kids.get(page - 1).cloned() else {
        return String::from("нет страницы");
    };
    let Some(Object::Ref(contents)) = dict_ref(file, leaf, b"Contents") else {
        return String::from("нет /Contents");
    };
    let data = match file.get(contents) {
        Err(_) => return String::from("ошибка"),
        Ok(Some(parsed)) => match &parsed.body {
            Body::Stream(stream) => stream.data.to_vec(),
            Body::Object(_) => return String::from("not a stream"),
        },
        Ok(None) => return String::from("no object"),
    };
    let has = |needle: &[u8]| data.windows(needle.len()).any(|window| window == needle);
    String::from(match (has(b"1 0 0 0 k"), has(b"0 0 1 0 k")) {
        (true, true) => "C+Y",
        (true, false) => "C",
        _ if has(b"0 1 0 0 k") => "M",
        _ if has(b"0 0 0 1 k") => "K",
        _ if data.is_empty() => "пусто",
        _ => "другое",
    })
}

/// The expectation of `Repair::gs()` (as gs does in §1 and §5): the root, the `pdf.repair_*` codes,
/// the colourants of pages 1 and 2; `None` — a refusal.
type Expected = Option<(u32, &'static [&'static str], &'static [&'static str])>;

fn rebuild_expectations() -> Vec<(&'static str, Expected)> {
    const XREF: &str = "pdf.repair_xref";
    const DUP: &str = "pdf.repair_duplicate";
    const CAT: &str = "pdf.repair_catalog";
    const CHOICE: &str = "pdf.repair_catalog_choice";
    vec![
        ("no_startxref", Some((1, &[XREF], &["C+Y", "M"]))),
        ("xref_shift_all", Some((1, &[XREF], &["C+Y", "M"]))),
        ("cut_after_objs", Some((1, &[XREF, CAT], &["C+Y", "M"]))),
        ("trailer_no_root_shift", None),
        ("root_not_catalog", Some((1, &[XREF, CAT], &["C+Y", "M"]))),
        ("root_missing_obj", None),
        ("dup_broken", Some((1, &[XREF, DUP], &["C+Y", "K"]))),
        (
            "two_trailers_shift",
            Some((7, &[XREF, "pdf.repair_trailer"], &["K"])),
        ),
        ("two_catalogs_cut", Some((7, &[XREF, CHOICE], &["K"]))),
        ("xs_cut_after_objs", None),
        ("emb_shift", Some((1, &[XREF], &["C+Y", "M"]))),
        (
            "unterm_then_dup6_shift",
            Some((1, &[XREF, CAT], &["C+Y", "M"])),
        ),
        ("lin_shift", Some((1, &[XREF], &["C+Y", "M"]))),
        ("inc_cut_size", Some((1, &[XREF, DUP], &["C+Y", "K"]))),
        (
            "Th_cat8_first_in_file_cut",
            Some((8, &[XREF, CHOICE], &["K"])),
        ),
        ("three_catalogs_cut", Some((12, &[XREF, CHOICE], &["C"]))),
    ]
}

fn repair_codes(file: &File) -> BTreeSet<&'static str> {
    codes(file)
        .into_iter()
        .filter(|code| code.starts_with("pdf.repair_"))
        .collect()
}

#[test]
fn rebuild_reads_like_gs() {
    let cases = broken::rebuild_cases();
    assert_eq!(cases.len(), rebuild_expectations().len());
    for (name, expected) in rebuild_expectations() {
        let bytes = case(name);
        assert!(!bytes.is_empty(), "{name}: no builder");
        // R3: in `off()` there is no rebuild — the chain is unreadable. `root_not_catalog` in
        // `off()` opens at the file level, as now (the model checks the catalog).
        let off = open(&bytes, Repair::off());
        if name == "root_not_catalog" {
            assert_eq!(
                off.map(|file| file.root().num).ok(),
                Some(3),
                "{name}: off()"
            );
        } else {
            assert!(off.is_err(), "{name}: off() opened");
        }
        let opened = open(&bytes, Repair::gs());
        let Some((root, want, pages)) = expected else {
            assert!(opened.is_err(), "{name}: expected a refusal");
            continue;
        };
        let file = opened.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(file.root().num, root, "{name}: /Root");
        let want = want.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(repair_codes(&file), want, "{name}: codes");
        assert!(file.repaired(), "{name}: repaired()");
        let inks = (1..=pages.len())
            .map(|page| ink(&file, page))
            .collect::<Vec<_>>();
        assert_eq!(inks, pages, "{name}: colourants");
        let revision = &file.index().revisions;
        assert_eq!(revision.len(), 1, "{name}: one revision");
        assert_eq!(revision[0].kind, ifpdf_cos::SectionKind::Rebuilt);
        assert_eq!(revision[0].offset, 0);
    }
}

/// R2: the default CLI set is the `by_default()` kinds; a 'Choice' kind is needed — a refusal
/// with the name of the kind (R1).
#[test]
fn rebuild_without_choice_kinds() {
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()));
    for (name, expected) in rebuild_expectations() {
        let bytes = case(name);
        let needs_choice = expected.is_some_and(|(_, codes, _)| {
            codes.iter().any(|code| {
                Repair::gs()
                    .kinds()
                    .any(|kind| !kind.by_default() && kind.code() == *code)
            })
        });
        let opened = open(&bytes, no_choice);
        assert_eq!(
            opened.is_ok(),
            expected.is_some() && !needs_choice,
            "{name}: set without Choice kinds"
        );
        if needs_choice {
            let error = opened.err().map(|error| error.message).unwrap_or_default();
            assert!(error.contains("needs kind"), "{name}: {error}");
        }
    }
    // Rollback 22: `Repair::only` without `duplicate` does not read `dup_broken`.
    let error = open(&case("dup_broken"), Repair::only([RepairKind::Xref]))
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(error.contains("duplicate"), "{error}");
}

/// An unreadable rebuild body (R3, 'Index', item 2): the number is in the index, reading is an
/// error, open does not refuse.
#[test]
fn rebuild_keeps_unreadable_bodies() {
    let file =
        open(&case("unterm_then_dup6_shift"), Repair::gs()).unwrap_or_else(|e| panic!("{e}"));
    let seven = ObjId::new(7, 0);
    assert!(file.index().entries.contains_key(&7));
    assert!(matches!(file.get(seven), Err(error) if error.kind == ErrorKind::Malformed));
    assert!(file.raw(seven).is_err());
    assert_eq!(file.unreadable().collect::<Vec<_>>(), vec![seven]);
}

/// R3a: offset 0 — on open as in `off()`, reading the number with the kind `xref_zero` — the body
/// by the scan, a warning in `Parsed::warnings`; without the kind — `Malformed`.
#[test]
fn zero_offset_is_read_by_scan() {
    let mut fixed = broken::classic(&broken::base(), 0, None, true);
    // `xref_zero_off`: entry 6 is `n` at offset 0.
    let (_, offsets) = broken::body(&broken::base());
    let row = format!("{:010} 00000 n \n", offsets.get(&6).map_or(0, |o| o.0));
    let at = fixed
        .windows(row.len())
        .position(|window| window == row.as_bytes())
        .unwrap_or_default();
    fixed.splice(at..at + row.len(), b"0000000000 00000 n \n".iter().copied());
    for (name, bytes, page2) in [
        ("xref_zero_off", fixed, "M"),
        ("dupok_zero5", broken::dup_with_zero(5), "M"),
    ] {
        let off = open(&bytes, Repair::off()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(off.index(), gs.index(), "{name}: index");
        assert_eq!(codes(&off), codes(&gs), "{name}: open warnings");
        assert!(
            codes(&gs).contains("pdf.xref_zero") && !gs.repaired(),
            "{name}"
        );
        assert_eq!(ink(&gs, 2), page2, "{name}: page 2");
        assert_eq!(ink(&gs, 1), "C+Y", "{name}: page 1");
        let zero = if name == "dupok_zero5" { 5 } else { 6 };
        let id = ObjId::new(zero, 0);
        assert!(
            off.get(id).is_err() && off.raw(id).is_err(),
            "{name}: off()"
        );
        let parsed = gs
            .get(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| panic!("{name}"));
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.code == "pdf.repair_xref_zero")
        );
        assert!(
            gs.raw(id)
                .ok()
                .flatten()
                .is_some_and(|raw| raw.starts_with(format!("{zero} 0 obj").as_bytes()))
        );
    }
}

/// A rebuild bomb: one `/XRef` stream with a dictionary of `n` pairs and `n` lines `startxref` to
/// it. The dictionary is parsed once in the shared open budget, the time is linear: size ×4 — time
/// at most ×6 (the minimum of 3 runs; M7). The time is the CPU time of the test thread
/// (`cpu_time::per_run`). The result is the same — root 1.
#[test]
fn startxref_bomb_is_linear() {
    let bomb = |n: usize| -> Vec<u8> {
        let (mut data, _) = broken::body(&broken::base());
        let at = data.len();
        let keys = (0..n).map(|i| format!("/K{i} {i} ")).collect::<String>();
        data.extend_from_slice(
            format!(
                "7 0 obj\n<< /Type /XRef /Root 1 0 R {keys}/Length 0 >>\nstream\n\nendstream\nendobj\n"
            )
            .as_bytes(),
        );
        for _ in 0..n {
            data.extend_from_slice(format!("startxref\n{at}\n").as_bytes());
        }
        data.extend_from_slice(b"%%EOF\n");
        data
    };
    let _timing = timing();
    let time = |n: usize, bytes: &[u8]| {
        let (spent, root) = cpu_time::per_run(
            || (),
            |()| open(bytes, Repair::gs()).map(|file| file.root().num),
        );
        assert_eq!(root.ok(), Some(1), "{n}: result");
        spent
    };
    let (small, large) = (bomb(2_500), bomb(10_000));
    let (small, large) = alternate(|| time(2_500, &small), || time(10_000, &large));
    assert!(
        large <= small * 6,
        "startxref ×4 and dictionary ×4: {small:?} → {large:?}"
    );
}

/// Bodies 1–4 of the base file and `streams`; entries of the numbers `zero` — `n` at offset 0.
fn zero_file(streams: &[(u32, String)], zero: &[u32]) -> Vec<u8> {
    let mut objs = broken::base();
    objs.truncate(4);
    objs.extend(
        streams
            .iter()
            .map(|(num, value)| (*num, 0u16, value.clone().into_bytes())),
    );
    let (mut data, mut offsets) = broken::body(&objs);
    for num in zero {
        offsets.insert(*num, (0, 0));
    }
    let rows = objs.iter().map(|obj| obj.0 + 1).max().unwrap_or(1);
    let xref = data.len();
    data.extend_from_slice(&broken::table(&offsets, rows));
    data.extend_from_slice(
        format!("trailer\n<< /Size {rows} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    data
}

/// R3a, principle 7: the indirect `/Length` of a body at offset 0 pointing to a similar body does
/// not go into recursion — a self-reference, a cycle of two streams, a chain of 10 000 streams give
/// `Malformed` with a place, not a stack overflow.
#[test]
fn zero_offset_length_does_not_recurse() {
    let stream = |length: String| format!("<< /Length {length} >>\nstream\nX\nendstream");
    let chain_len = 10_000u32;
    let mut chain = (5..5 + chain_len)
        .map(|k| (k, stream(format!("{} 0 R", k + 1))))
        .collect::<Vec<_>>();
    chain.push((5 + chain_len, String::from("1")));
    let cases = [
        (
            "self",
            zero_file(
                &[(5, stream("5 0 R".into())), (6, stream("1".into()))],
                &[5],
            ),
        ),
        (
            "cycle",
            zero_file(
                &[(5, stream("6 0 R".into())), (6, stream("5 0 R".into()))],
                &[5, 6],
            ),
        ),
        (
            "chain",
            zero_file(&chain, &(5..=5 + chain_len).collect::<Vec<_>>()),
        ),
    ];
    for (name, bytes) in cases {
        // With the kind `length` an unresolved `/Length` — the boundary is by `endstream` (R4).
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            gs.get(ObjId::new(5, 0))
                .is_ok_and(|parsed| parsed.is_some()),
            "{name}"
        );
        let file = open(&bytes, Repair::only([RepairKind::XrefZero]))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let id = ObjId::new(5, 0);
        for result in [file.get(id).map(|_| ()), file.raw(id).map(|_| ())] {
            let error = result
                .err()
                .unwrap_or_else(|| panic!("{name}: expected an error"));
            assert_eq!(error.kind, ErrorKind::Malformed, "{name}: {error}");
            assert!(
                error.object.is_some() && error.offset.is_some(),
                "{name}: place"
            );
        }
    }
}

/// Principle 7: the target of an indirect `/Length` of many bodies at offset 0 is parsed once, and
/// a target that is not an integer is rejected by the first token, without parsing the container.
/// 10 000 streams: half — `/Length` to an array of 100 000 items, half — to an integer.
#[test]
fn zero_offset_length_target_is_parsed_once() {
    let streams = 10_000u32;
    let (array, integer) = (5, 6);
    let mut objs = vec![
        (array, format!("[{}]", "0 ".repeat(100_000))),
        (integer, String::from("1")),
    ];
    objs.extend((0..streams).map(|k| {
        let target = if k % 2 == 0 { array } else { integer };
        (
            7 + k,
            format!("<< /Length {target} 0 R >>\nstream\nX\nendstream"),
        )
    }));
    let zero = (7..7 + streams).collect::<Vec<_>>();
    let bytes = zero_file(&objs, &zero);
    // With the kind `length` a target that is not an integer — the boundary is by `endstream` (R4):
    // the reads succeed, and there is likewise one resolution per target.
    let gs = open(&bytes, Repair::gs()).expect("open");
    for k in 0..streams {
        let id = ObjId::new(7 + k, 0);
        assert!(gs.get(id).is_ok_and(|parsed| parsed.is_some()), "{k}");
    }
    assert_eq!(
        gs.length_resolutions().0,
        2,
        "gs(): one resolution per target"
    );
    let file = open(&bytes, Repair::only([RepairKind::XrefZero])).expect("open");
    for k in 0..streams {
        let id = ObjId::new(7 + k, 0);
        let (got, raw) = (file.get(id), file.raw(id));
        if k % 2 == 0 {
            let error = got.expect_err("the target is an array");
            assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
            assert_eq!(error.object, Some(id), "the place is the owner");
            assert!(raw.is_err());
        } else {
            assert!(got.is_ok_and(|parsed| parsed.is_some()), "{k}");
            assert!(raw.is_ok_and(|raw| raw.is_some()), "{k}");
        }
    }
    let (resolutions, tokens) = file.length_resolutions();
    assert_eq!(resolutions, 2, "one resolution per target");
    assert!(tokens <= 4, "{tokens} tokens: the array target is parsed");
}

/// Principle 7: reading `n` bodies at offset 0 is linear — the body of a number is looked up in the
/// scan index, not by walking all the headers: bodies ×4 — time at most ×6 (the minimum of 3 runs).
/// The time is the CPU time of the test thread (`cpu_time`), one run on a freshly opened file,
/// repeated up to `cpu_time::FLOOR`.
#[test]
fn zero_offset_reads_are_linear() {
    let _timing = timing();
    let build = |n: u32| {
        let objs = (0..n)
            .map(|k| (5 + k, String::from("<< /Length 1 >>\nstream\nX\nendstream")))
            .collect::<Vec<_>>();
        zero_file(&objs, &(5..5 + n).collect::<Vec<_>>())
    };
    let time = |n: u32, bytes: &[u8]| {
        let (spent, _file) = cpu_time::per_run(
            || open(bytes, Repair::gs()).expect("open"),
            // The file is returned: it is dropped outside the measurement.
            |file| {
                for k in 0..n {
                    let id = ObjId::new(5 + k, 0);
                    assert!(file.get(id).is_ok_and(|parsed| parsed.is_some()), "{k}");
                }
                file
            },
        );
        spent
    };
    let (small, large) = (build(2_500), build(10_000));
    let (small, large) = alternate(|| time(2_500, &small), || time(10_000, &large));
    eprintln!("zero offset reads, bodies ×4: {small:?} → {large:?}");
    assert!(large <= small * 6, "bodies ×4: {small:?} → {large:?}");
}

/// The data of stream 4 or the kind of the read error.
fn data4(file: &File, id: ObjId) -> Result<Option<Vec<u8>>, ErrorKind> {
    match file.get(id) {
        Err(error) => Err(error.kind),
        Ok(None) => Ok(None),
        Ok(Some(parsed)) => match &parsed.body {
            Body::Stream(stream) => Ok(Some(stream.data.to_vec())),
            Body::Object(_) => Ok(Some(b"<object>".to_vec())),
        },
    }
}

/// Replace the first occurrence of `from` with `to` of the same length: the offsets do not change.
fn patch(bytes: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .unwrap_or_else(|| panic!("no {}", String::from_utf8_lossy(from)));
    bytes[at..at + to.len()].copy_from_slice(to);
}

/// The kinds of the body level and of writing. `off()` — a refusal, `gs()` — the data of stream
/// 4 and the kind code; a correct `/Length` is taken with any set.
#[test]
fn body_kinds_read_like_gs() {
    const DATA: &[u8] = b"0 0 1 1 re";
    let with4 = |content: &str| {
        let mut objects = four();
        objects[3] = (4, Box::leak(content.to_owned().into_boxed_str()));
        pdf(b"", false, &objects, 5)
    };
    let stream = |dict: &str, after: &str| format!("<< {dict} >>\nstream{after}");
    let mut no_endobj_stream = with4(CONTENT);
    patch(
        &mut no_endobj_stream,
        b"endstream\nendobj",
        b"endstream\n      ",
    );
    let mut no_endobj_dict = pdf(b"", false, &four(), 5);
    patch(
        &mut no_endobj_dict,
        b"/Contents 4 0 R >>\nendobj",
        b"/Contents 4 0 R >>\n      ",
    );
    let mut stream_cr = with4(CONTENT);
    patch(&mut stream_cr, b"stream\n0 0", b"stream\r0 0");
    let mut entry19 = pdf(b"", false, &four(), 5);
    let table = entry19
        .windows(4)
        .position(|w| w == b"xref")
        .unwrap_or_default();
    let tail = entry19.split_off(table);
    entry19.extend(
        String::from_utf8_lossy(&tail)
            .replace(" n \n", " n\n")
            .bytes(),
    );
    let mut obj0_n = pdf(b"", false, &four(), 5);
    patch(&mut obj0_n, b"65535 f \n", b"65535 n \n");
    let in_data = format!("endstream {} xx", String::from_utf8_lossy(DATA));
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "len_short",
            with4(&stream("/Length 5", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_long",
            with4(&stream("/Length 30", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_short_crlf",
            with4(&stream("/Length 5", "\r\n0 0 1 1 re\r\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_missing",
            with4(&stream("", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_ref_missing",
            with4(&stream("/Length 9 0 R", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "no_endstream",
            with4(&stream("/Length 10", "\n0 0 1 1 re")),
            "pdf.repair_length",
        ),
        ("stream_cr", stream_cr, "pdf.repair_stream_keyword"),
        ("no_endobj_stream", no_endobj_stream, "pdf.repair_endobj"),
        ("no_endobj_dict", no_endobj_dict, "pdf.repair_endobj"),
        ("xref_entry19", entry19, "pdf.repair_xref_entry"),
        ("xref_obj0_n", obj0_n, "pdf.repair_xref_entry"),
    ];
    for (name, bytes, code) in cases {
        let id = ObjId::new(4, 0);
        assert!(open(&bytes, Repair::off()).is_err(), "{name}: off()");
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(codes(&gs).contains(code), "{name}: {:?}", codes(&gs));
        assert!(!codes(&gs).contains("pdf.repair_xref"), "{name}: rebuild");
        assert_eq!(data4(&gs, id), Ok(Some(DATA.to_vec())), "{name}");
        // A kind outside the set — a refusal, as in `off()`.
        //
        let kind = RepairKind::ALL
            .into_iter()
            .find(|kind| kind.code() == code)
            .unwrap_or(RepairKind::Xref);
        let without = Repair::only(RepairKind::ALL.into_iter().filter(|other| {
            *other != kind && *other != RepairKind::Xref && *other != RepairKind::Body
        }));
        assert!(open(&bytes, without).is_err(), "{name}: without a kind");
    }
    // A correct `/Length` is taken with any set, even if there is `endstream` in the data.
    let body = stream(
        &format!("/Length {}", in_data.len()),
        &format!("\n{in_data}\nendstream"),
    );
    for repair in [Repair::off(), Repair::gs()] {
        let file = open(&with4(&body), repair).expect("correct /Length");
        assert_eq!(
            data4(&file, ObjId::new(4, 0)),
            Ok(Some(in_data.clone().into_bytes()))
        );
    }
}

/// T2: the kind `generation` — `open` accepts the mismatch, `get` tells the three cases apart.
#[test]
fn generation_kind_three_cases() {
    let base = pdf(b"", false, &four(), 5);
    let mut mismatch = base.clone();
    patch(&mut mismatch, b"4 0 obj", b"4 1 obj");
    let row = |bytes: &[u8]| {
        let at = bytes
            .windows(7)
            .position(|w| w == b"4 0 obj")
            .unwrap_or_default();
        format!("{at:010} 00000 n \n")
    };
    let mut entry1_body0 = base.clone();
    let from = row(&base);
    patch(
        &mut entry1_body0,
        from.as_bytes(),
        from.replace("00000 n", "00001 n").as_bytes(),
    );
    let mut entry1_body1 = entry1_body0.clone();
    patch(&mut entry1_body1, b"4 0 obj", b"4 1 obj");
    let id = ObjId::new(4, 0);
    for (name, bytes, off_opens, expected) in [
        (
            "gen_mismatch",
            mismatch,
            false,
            Some(b"0 0 1 1 re".to_vec()),
        ),
        (
            "gen_entry1_body0",
            entry1_body0,
            false,
            Some(b"0 0 1 1 re".to_vec()),
        ),
        ("gen_entry1_body1", entry1_body1, true, None),
    ] {
        assert_eq!(
            open(&bytes, Repair::off()).is_ok(),
            off_opens,
            "{name}: off()"
        );
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(data4(&gs, id), Ok(expected), "{name}");
        assert_eq!(
            codes(&gs).contains("pdf.repair_generation"),
            !off_opens,
            "{name}: {:?}",
            codes(&gs)
        );
    }
}

/// R4: the boundary is the first `endstream` (`endstream_in_data_badlen`); a stream cut by the end
/// of the file — empty data with the kind `truncated`, without it — an unreadable body (R3).
#[test]
fn first_endstream_and_truncated() {
    let mut objects = four();
    objects[3] = (
        4,
        "<< /Length 3 >>\nstream\n1 0 0 0 k\nendstream 0 1 0 0 k\nendstream",
    );
    let bytes = pdf(b"", false, &objects, 5);
    let gs = open(&bytes, Repair::gs()).expect("endstream_in_data_badlen");
    assert_eq!(
        data4(&gs, ObjId::new(4, 0)),
        Ok(Some(b"1 0 0 0 k".to_vec()))
    );
    let whole = pdf(b"", false, &four(), 5);
    let cut = whole
        .windows(11)
        .position(|w| w == b"stream\n0 0 ")
        .map_or(whole.len(), |at| at + 10);
    let cut = &whole[..cut];
    let gs = open(cut, Repair::gs()).expect("cut_mid_obj4");
    let repairs = repair_codes(&gs);
    assert!(
        repairs.contains("pdf.repair_truncated") && repairs.contains("pdf.repair_xref"),
        "{repairs:?}"
    );
    assert_eq!(data4(&gs, ObjId::new(4, 0)), Ok(Some(Vec::new())));
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Truncated),
    );
    let file = open(cut, without).expect("without truncated: the body is unreadable");
    assert!(file.get(ObjId::new(4, 0)).is_err());
    assert_eq!(file.unreadable().collect::<Vec<_>>(), [ObjId::new(4, 0)]);
}

/// A stream without `endstream` with a readable table (the gs measurement `tt_*`): the body is
/// limited by the next table offset, the rest is read. If there is `endobj` — the data up to it;
/// if not — up to the boundary; a whole `/Length` and neither `endstream` nor `endobj` to the end
/// of the file — the data is empty. One EOL before the boundary is not part of the data.
///
#[test]
fn truncated_with_table_is_bounded() {
    const NEXT: &str = "<< /Length 9 >>\nstream\n1 0 0 0 k\nendstream";
    let build = |content: &'static str, last: bool| {
        let mut objects = vec![(1, CATALOG), (2, PAGES), (4, content), (3, PAGE), (5, NEXT)];
        if last {
            objects = vec![(1, CATALOG), (2, PAGES), (3, PAGE), (4, content)];
        }
        pdf(b"", false, &objects, 6)
    };
    // The data by the file bytes: from `stream\n` of body 4 to `to`, without one EOL before it.
    let between = |bytes: &[u8], to: &[u8]| {
        let find = |needle: &[u8], from: usize| {
            bytes[from..]
                .windows(needle.len())
                .position(|window| window == needle)
                .map(|at| at + from)
                .unwrap_or_else(|| panic!("no {}", String::from_utf8_lossy(needle)))
        };
        let start = find(b"stream\n", find(b"4 0 obj", 0)) + 7;
        bytes[start..find(to, start) - 1].to_vec()
    };
    let no_endobj = |bytes: &mut Vec<u8>| {
        let at = bytes
            .windows(13)
            .position(|window| window == b"4 0 obj\n<< /L" || window == b"4 0 obj\n<< >>")
            .expect("body 4");
        let end = bytes[at..]
            .windows(6)
            .position(|window| window == b"endobj")
            .expect("endobj of body 4");
        bytes[at + end..at + end + 6].copy_from_slice(b"      ");
    };
    let four_id = ObjId::new(4, 0);
    // There is `endobj`: the data up to it with any `/Length` that does not match `endstream`.
    for content in [
        "<< >>\nstream\n0 0 1 1 re",
        "<< /Length 3 >>\nstream\n0 0 1 1 re",
    ] {
        let bytes = build(content, false);
        assert!(open(&bytes, Repair::off()).is_err(), "{content}: off()");
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{content}: {e}"));
        assert_eq!(
            repair_codes(&gs),
            BTreeSet::from(["pdf.repair_truncated"]),
            "{content}"
        );
        assert_eq!(data4(&gs, four_id), Ok(Some(between(&bytes, b"endobj"))));
        assert_eq!(data4(&gs, four_id), Ok(Some(b"0 0 1 1 re".to_vec())));
        // The rest is read: both the dictionary and the stream beyond the boundary.
        assert!(matches!(gs.get(ObjId::new(3, 0)), Ok(Some(_))), "{content}");
        assert_eq!(
            data4(&gs, ObjId::new(5, 0)),
            Ok(Some(b"1 0 0 0 k".to_vec()))
        );
        let without = Repair::only(
            RepairKind::ALL
                .into_iter()
                .filter(|kind| *kind != RepairKind::Truncated),
        );
        assert!(
            open(&bytes, without).is_err(),
            "{content}: without truncated"
        );
    }
    // No `endobj`: the data up to the next table offset, the `endstream` of body 5 is foreign.
    for content in [
        "<< >>\nstream\n0 0 1 1 re",
        "<< /Length 3 >>\nstream\n0 0 1 1 re",
    ] {
        let mut bytes = build(content, false);
        no_endobj(&mut bytes);
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{content}: {e}"));
        assert_eq!(repair_codes(&gs), BTreeSet::from(["pdf.repair_truncated"]));
        assert_eq!(data4(&gs, four_id), Ok(Some(between(&bytes, b"3 0 obj"))));
        assert_eq!(
            data4(&gs, ObjId::new(5, 0)),
            Ok(Some(b"1 0 0 0 k".to_vec()))
        );
    }
    // The last body without `endobj`, and after it neither `endstream` nor `endobj`: without
    // `/Length` — up to the xref section, with a whole `/Length` — empty (gs:
    // `tt_last_noendobj_*`).
    let mut bytes = build("<< >>\nstream\n0 0 1 1 re", true);
    no_endobj(&mut bytes);
    let gs = open(&bytes, Repair::gs()).expect("the last body without /Length");
    assert_eq!(data4(&gs, four_id), Ok(Some(between(&bytes, b"xref"))));
    for length in [3, 10] {
        let content: &'static str =
            Box::leak(format!("<< /Length {length} >>\nstream\n0 0 1 1 re").into_boxed_str());
        let mut bytes = build(content, true);
        no_endobj(&mut bytes);
        let gs = open(&bytes, Repair::gs()).expect("the last body with /Length");
        assert_eq!(repair_codes(&gs), BTreeSet::from(["pdf.repair_truncated"]));
        assert_eq!(
            data4(&gs, four_id),
            Ok(Some(Vec::new())),
            "/Length {length}"
        );
        assert!(matches!(gs.get(ObjId::new(3, 0)), Ok(Some(_))));
    }
}

/// The timing tests run one at a time: in parallel in one process they would measure the neighbours
/// too. The first line of each is `let _timing = timing();`.
static TIMING: Mutex<()> = Mutex::new(());

fn timing() -> MutexGuard<'static, ()> {
    TIMING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The small and the large runs in turn, each the minimum of 3 (M7): the load of neighbouring
/// processes falls on both sizes, not on one.
fn alternate(
    mut small: impl FnMut() -> Duration,
    mut large: impl FnMut() -> Duration,
) -> (Duration, Duration) {
    let (mut t1, mut t2) = (Duration::MAX, Duration::MAX);
    for _ in 0..3 {
        t1 = t1.min(small());
        t2 = t2.min(large());
    }
    (t1, t2)
}

/// The open time and the result.
type Timed = (Duration, Result<(), ErrorKind>);

/// How long one run takes.
type Clock = fn(&mut dyn FnMut()) -> Duration;

/// CPU time of the test thread in one `run` (`cpu_time`): other processes loading the
/// machine do not count; `run` repeats until the sample reaches `cpu_time::FLOOR`, so
/// a coarse clock cannot read 0.
fn cpu(run: &mut dyn FnMut()) -> Duration {
    cpu_time::per_run(|| (), |()| run()).0
}

/// The open time of the small and the large input, each the least of `rounds` samples taken in turns
/// (`cpu_time::least`, as `alternate`), and the result of each; the time is by `clock`.
fn open_time(
    small: &[u8],
    large: &[u8],
    limits: &Limits,
    clock: Clock,
    rounds: u32,
) -> (Timed, Timed) {
    let inputs = [small, large];
    let mut results = [Ok(()), Ok(())];
    let [t1, t2] = cpu_time::least(rounds, |index| {
        // Every run's file is kept, so none is dropped inside the next run's measurement.
        let mut opened = Vec::new();
        let spent = clock(&mut || {
            opened.push(File::open_with(
                Bytes::from(inputs[index].to_vec()),
                limits,
                Repair::gs(),
            ));
        });
        let last = opened.pop().expect("opened");
        results[index] = last.map(|_| ()).map_err(|error| error.kind);
        spent
    });
    let [r1, r2] = results;
    ((t1, r1), (t2, r2))
}

/// The base bodies 1–4 without a table and trailer and the `n` bodies that `body(k)` gives.
fn noxref(n: usize, body: impl Fn(usize) -> String) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    for (num, value) in four() {
        out.extend_from_slice(format!("{num} 0 obj\n{value}\nendobj\n").as_bytes());
    }
    for k in 0..n {
        out.extend_from_slice(body(k).as_bytes());
    }
    out
}

/// Streams 5 to 4 + `n` of `inner` bytes each; the `/Length` of every one ends `past` bytes after the
/// data of the last. For a file where a body ends with `\nendobj\n`.
fn reaching(n: usize, inner: usize, past: usize) -> Vec<(u32, String)> {
    let value = |length: usize| {
        let data = "x".repeat(inner);
        format!("<< /Length {length:010} >>\nstream\n{data}\nendstream")
    };
    let mut length = inner + past;
    let mut out = Vec::new();
    for num in (5..5 + n as u32).rev() {
        out.push((num, value(length)));
        length += format!("{num} 0 obj\n{}\nendobj\n", value(0)).len();
    }
    out.reverse();
    out
}

/// What a read of the bodies `ids` gives, by number: the bytes of the stream or the kind of the
/// error.
fn raw_sizes(file: &File, ids: impl Iterator<Item = u32>) -> Vec<(u32, Result<usize, ErrorKind>)> {
    let mut sizes: Vec<_> = ids
        .map(|num| {
            let size = data4(file, ObjId::new(num, 0)).map(|data| data.expect("a body").len());
            (num, size)
        })
        .collect();
    sizes.sort_unstable_by_key(|(num, _)| *num);
    sizes
}

/// Of `reaching` in a file of `len` bytes each stream is whole or refused, the first and the last
/// are whole, and all the raw bytes are at most 5 times the file.
fn whole_or_refused(
    streams: &[(u32, String)],
    sizes: &[(u32, Result<usize, ErrorKind>)],
    len: usize,
) {
    let declared = |value: &str| value[11..21].parse::<usize>().expect("/Length");
    for ((num, value), (read, size)) in streams.iter().zip(sizes) {
        assert_eq!(num, read);
        assert!(
            matches!(size, Err(ErrorKind::Malformed)) || *size == Ok(declared(value)),
            "{num}: {size:?}"
        );
    }
    assert!(sizes[0].1.is_ok() && sizes[sizes.len() - 1].1.is_ok());
    let raw: usize = sizes.iter().filter_map(|(_, size)| size.ok()).sum();
    assert!(raw <= 5 * len, "{raw} raw bytes of a file of {len}");
}

/// After a rebuild the streams that reach over the bodies of others share one room of 4 lengths of
/// the file. Catches: a sum with no bound, a bound for each body alone, and a cut at the next
/// header (the five streams, each as long as a file inside a file may be).
#[test]
fn rebuilt_streams_over_other_bodies_are_bounded() {
    let build = |n: usize| {
        let streams = reaching(n, 100, 0);
        let mut out = noxref(0, |_| String::new());
        for (num, value) in &streams {
            out.extend_from_slice(format!("{num} 0 obj\n{value}\nendobj\n").as_bytes());
        }
        let last = 5 + n;
        out.extend_from_slice(format!("{last} 0 obj\n<< /Last true >>\nendobj\n").as_bytes());
        out.extend_from_slice(b"trailer\n<< /Root 1 0 R >>\nstartxref\n0\n%%EOF\n");
        (out, streams)
    };
    let (bytes, streams) = build(400);
    let file = open(&bytes, Repair::gs()).expect("open");
    let sizes = raw_sizes(&file, 5..405);
    whole_or_refused(&streams, &sizes, bytes.len());
    let refused = sizes.iter().find(|(_, size)| size.is_err());
    let (num, _) = refused.expect("a body without room");
    let error = file.get(ObjId::new(*num, 0)).expect_err("refused");
    assert!(error.message.contains("/Length"), "{error}");
    assert_eq!(error.object, Some(ObjId::new(*num, 0)));
    assert!(dict_ref(&file, ObjId::new(405, 0), b"Last").is_some());

    let (bytes, streams) = build(5);
    let sizes = raw_sizes(&open(&bytes, Repair::gs()).expect("open"), 5..10);
    whole_or_refused(&streams, &sizes, bytes.len());
    assert!(sizes.iter().all(|(_, size)| size.is_ok()), "{sizes:?}");
}

/// The bodies with offset 0 share one room by their offsets, not by the order of the reads; only
/// a body that is read enters the repair warnings.
#[test]
fn zero_offset_streams_share_one_room() {
    let streams = reaching(400, 100, 0);
    let bytes = zero_file(&streams, &(5..405).collect::<Vec<_>>());
    let up = raw_sizes(&open(&bytes, Repair::gs()).expect("open"), 5..405);
    let down = raw_sizes(&open(&bytes, Repair::gs()).expect("open"), (5..405).rev());
    assert_eq!(up, down);
    whole_or_refused(&streams, &up, bytes.len());

    let file = open(&bytes, Repair::gs()).expect("open");
    let id = ObjId::new(404, 0);
    assert!(file.get(id).is_ok_and(|parsed| parsed.is_some()));
    let named: BTreeSet<_> = file.repair_warnings().iter().map(|w| w.object).collect();
    assert_eq!(named, BTreeSet::from([Some(id)]));
}

/// Catalog 1 and stream 2, after whose `stream` comes `body`.
fn after_stream(body: &[u8]) -> Vec<u8> {
    let head = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n2 0 obj\n<< >>\nstream\n";
    [&head[..], body].concat()
}

/// Size ×4 — time at most ×8; the result at both sizes is the same. The bombs give `pdf.limit` or a
/// read, not a hang. The time is the CPU time of the test thread ([`cpu`]), the least of
/// `cpu_time::ROUNDS` samples per size. The bound ×8 lies a factor 2 from a linear rebuild (×4; up
/// to ×4.7 measured) and from a quadratic one (×16).
///
#[test]
fn rebuild_bombs_are_linear() {
    let _timing = timing();
    let defaults = Limits::default();
    let small_chain = Limits {
        chain_entries: 100_000,
        ..Limits::default()
    };
    type Build = Box<dyn Fn(usize) -> Vec<u8>>;
    type Case<'a> = (&'a str, usize, Build, &'a Limits, Result<(), ErrorKind>);
    let cases: Vec<Case> = vec![
        (
            "big_noxref",
            12_500,
            Box::new(|n| noxref(n, |k| format!("{} 0 obj\n<< /K {k} >>\nendobj\n", k + 5))),
            &defaults,
            Ok(()),
        ),
        (
            "many_dup",
            25_000,
            Box::new(|n| noxref(n, |k| format!("5 0 obj\n<< /V {k} >>\nendobj\n"))),
            &defaults,
            Ok(()),
        ),
        (
            "obj_repeats",
            4 << 20,
            Box::new(|size| [&b"%PDF-1.7\n"[..], &b"1 0 obj\n".repeat(size / 8)].concat()),
            &small_chain,
            Err(ErrorKind::Limit),
        ),
        (
            "no_endstream",
            4 << 20,
            Box::new(|size| {
                let item = |k: usize| format!("{} 0 obj\n<< >>\nstream\nxxxx\n", k + 5);
                noxref(size / item(0).len(), item)
            }),
            &defaults,
            Ok(()),
        ),
        // After `endstream` — a long string or a comment with `endobj` and `stream` inside: the
        // look-ahead of the scan goes only to the first `endobj` by bytes, otherwise the tail would
        // be read again at every `stream`.
        (
            "endstream_hex",
            16_000,
            Box::new(|n| {
                let body = b"endstream< endobj stream\n".repeat(n);
                after_stream(&[&body[..], b"endstream\n>\nendobj\n"].concat())
            }),
            &defaults,
            Ok(()),
        ),
        (
            "endstream_lit",
            16_000,
            Box::new(|n| {
                let body = b"endstream( endobj stream\n".repeat(n);
                let close = b")".repeat(n);
                after_stream(&[&body[..], b"endstream\n", &close, b"\nendobj\n"].concat())
            }),
            &defaults,
            Ok(()),
        ),
        (
            "endstream_com2",
            16_000,
            Box::new(|n| {
                let body = b"endobj stream endstream %".repeat(n);
                after_stream(&[&b"endstream %"[..], &body, b"\nX\nendobj\n"].concat())
            }),
            &defaults,
            Ok(()),
        ),
        // The `/Length` of `n` streams ends where one run of blanks starts, with no keyword after
        // it: the look over the blanks is bounded for the whole file.
        (
            "length_to_blanks",
            500,
            Box::new(|n| {
                let after = "\nendstream\nendobj\n".len();
                let mut out = noxref(0, |_| String::new());
                for (num, value) in reaching(n, 1, after) {
                    out.extend_from_slice(format!("{num} 0 obj\n{value}\nendobj\n").as_bytes());
                }
                out.extend(std::iter::repeat_n(b' ', 200 * n));
                out.extend_from_slice(b"x\n");
                out
            }),
            &defaults,
            Ok(()),
        ),
    ];
    // A table of `n` streams without `/Length` and without `endstream`: the boundary of each is a
    // search for `endstream` in the collected positions, not forward from `stream` (rollback 14).
    let streams: Build = Box::new(|n| {
        let mut objects = four();
        objects.extend((0..n).map(|k| (5 + k as u32, "<< >>\nstream\nxxxx")));
        pdf(b"", false, &objects, 5 + n as u32)
    });
    let mut cases = cases;
    // With a readable table a stream body without `endstream` is limited by the next table offset
    // (T9): the file opens; what matters is that the result is the same and no longer than ×8.
    cases.push(("streams_no_endstream", 2_500, streams, &defaults, Ok(())));
    for (name, small, build, limits, expected) in cases {
        let ((t1, r1), (t4, r4)) = open_time(
            &build(small),
            &build(small * 4),
            limits,
            cpu,
            cpu_time::ROUNDS,
        );
        assert_eq!((r1, r4), (expected, expected), "{name}: result");
        eprintln!("{name}: ×4 — {t1:?} → {t4:?}");
        assert!(t4 <= t1 * 8, "{name}: ×4 — {t1:?} → {t4:?}");
    }
    // `pdf.limit` by `entries`: 2 000 bodies with a limit of 1 000.
    let limits = Limits {
        entries: 1_000,
        ..Limits::default()
    };
    let bytes = noxref(2_000, |k| format!("{} 0 obj\n<< >>\nendobj\n", k + 5));
    let error = File::open_with(Bytes::from(bytes), &limits, Repair::gs()).map(|_| ());
    assert_eq!(error.map_err(|e| e.kind), Err(ErrorKind::Limit));
}

/// The base bodies 1–4, a stretch of `m` bytes of `filler` and a line break, body 5 and `n` xref
/// sections along `/Prev`: in each an entry of number 5 at its own place of the stretch, from which
/// to the header `5 0 obj` there is only white space or a comment. With `endobj_entry` the entry 6
/// of the first section points at the `endobj` of body 5 — not at the header (reason 4 of R3 for
/// the last entry by offset); without it reason 4 is only for the entries whose header is closed by
/// the next boundary of the stretch.
fn entries_in_trivia(n: usize, m: usize, filler: u8, endobj_entry: bool) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut rows = vec![String::from("0000000000 65535 f \n")];
    for (num, value) in four() {
        rows.push(format!("{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{num} 0 obj\n{value}\nendobj\n").as_bytes());
    }
    let start = out.len();
    out.extend_from_slice(&vec![filler; m]);
    out.push(b'\n');
    let places = (0..n).map(|k| start + k * (m / n)).collect::<Vec<_>>();
    out.extend_from_slice(b"5 0 obj\n<< >>\n");
    rows.push(format!("{:010} 00000 n \n", places[0]));
    if endobj_entry {
        rows.push(format!("{:010} 00000 n \n", out.len()));
    }
    out.extend_from_slice(b"endobj\n");
    let size = rows.len();
    let mut prev = out.len();
    out.extend_from_slice(
        format!(
            "xref\n0 {size}\n{}trailer\n<< /Size {size} /Root 1 0 R >>\n",
            rows.concat()
        )
        .as_bytes(),
    );
    for place in &places[1..] {
        let at = out.len();
        out.extend_from_slice(
            format!(
                "xref\n5 1\n{place:010} 00000 n \ntrailer\n<< /Size {size} /Root 1 0 R /Prev {prev} >>\n"
            )
            .as_bytes(),
        );
        prev = at;
    }
    out.extend_from_slice(format!("startxref\n{prev}\n%%EOF\n").as_bytes());
    out
}

/// R8, before part 1 (a finding of the commit security check): the check of reason 4 of R3 before
/// the body parse leads the lexer from each entry only to the next boundary, like the body parse.
/// Otherwise `n` entries inside one stretch of white space or a comment of length `m` give n·m; in
/// one section such entries are one number, `n` — up to `Limits::sections`. Input ×2 — CPU time
/// of the test thread less than ×3; the result at both sizes is a rebuild.
#[test]
fn entry_checks_are_linear() {
    let _timing = timing();
    let limits = Limits::default();
    for (name, filler) in [("пробельные", b' '), ("комментарий", b'%')] {
        let small = entries_in_trivia(120, 1_000_000, filler, true);
        let large = entries_in_trivia(240, 2_000_000, filler, true);
        let ((t1, r1), (t2, r2)) = open_time(&small, &large, &limits, cpu, 3);
        assert!(t2 < t1 * 3, "{name}: ×2 — {t1:?} → {t2:?}");
        assert_eq!((r1, r2), (Ok(()), Ok(())), "{name}: result");
        let file = open(&small, Repair::gs()).expect("rebuild");
        assert!(codes(&file).contains("pdf.repair_xref"), "{name}: kind");
    }
}

/// Deviation 10 (pass 7): without entry 6 reason 4 is given only by the boundary. The entry of
/// number 5 of the first section stands at the start of the stretch, the entry of the second in its
/// middle: the header `5 0 obj` of the first is closed by the boundary of the second. With the kind
/// `xref` — a rebuild; without it a refusal, as before (a body error at the entry boundary).
///
#[test]
fn entry_check_stops_at_boundary() {
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Xref && *kind != RepairKind::Body),
    );
    for (name, filler) in [("пробельные", b' '), ("комментарий", b'%')] {
        let bytes = entries_in_trivia(2, 1_000, filler, false);
        let file = open(&bytes, Repair::gs()).expect("rebuild");
        assert!(codes(&file).contains("pdf.repair_xref"), "{name}: kind");
        assert_eq!(file.root().num, 1, "{name}: catalog");
        assert!(
            matches!(file.get(ObjId::new(5, 0)), Ok(Some(_))),
            "{name}: body 5"
        );
        for repair in [Repair::off(), without] {
            assert!(open(&bytes, repair).is_err(), "{name}: {repair:?}");
        }
    }
}

/// The base bodies 1–4 without a table, a stretch of `m` bytes of `filler` and a line break, and
/// `n` words `startxref` with different numbers — places of the stretch from which to the next
/// token there is only white space or a comment: the chain is unreadable, a rebuild.
fn startxrefs_in_trivia(n: usize, m: usize, filler: u8) -> Vec<u8> {
    let mut out = noxref(0, |_| String::new());
    let start = out.len();
    out.extend_from_slice(&vec![filler; m]);
    out.push(b'\n');
    for k in 0..n {
        out.extend_from_slice(format!("startxref\n{}\n", start + k * (m / n)).as_bytes());
    }
    out.extend_from_slice(b"%%EOF\n");
    out
}

/// R8, before part 1: the rebuild looks for the xref stream after white space and comments from the
/// number of each `startxref` — in one pass forward, not by a lexer from each number anew: `n`
/// numbers inside one stretch of length `m` would give n·m (`n` — up to `Limits::chain_entries`).
/// Input ×2 — CPU time of the test thread less than ×3; the result at both sizes is the same.
///
#[test]
fn rebuild_startxrefs_are_linear() {
    let _timing = timing();
    let limits = Limits::default();
    for (name, filler) in [("пробельные", b' '), ("комментарий", b'%')] {
        let small = startxrefs_in_trivia(1_000, 200_000, filler);
        let large = startxrefs_in_trivia(2_000, 400_000, filler);
        let ((t1, r1), (t2, r2)) = open_time(&small, &large, &limits, cpu, 3);
        assert!(t2 < t1 * 3, "{name}: ×2 — {t1:?} → {t2:?}");
        assert_eq!((r1, r2), (Ok(()), Ok(())), "{name}: result");
    }
}

/// The inputs of `scan::tests::comment_after_endstream_is_whitespace` on open. A comment after
/// `endstream` is white space both in the scan and in the parse of the rebuild bodies (`skip_gap`):
/// the catalog is 3 by the trailer, there is no body 7 from the comment.
///
#[test]
fn comment_after_endstream_on_open() {
    for tail in [
        " % endobj (draft",
        " % endobj 7 0 obj << /Type /Catalog >> endobj",
        " % (draft",
    ] {
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\n\
             2 0 obj << /Length 1 >> stream\nX\nendstream{tail}\nendobj\n\
             3 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 3 0 R >>\n"
        );
        let file = open(bytes.as_bytes(), Repair::gs()).expect(tail);
        assert_eq!(file.root().num, 3, "{tail}");
        assert!(matches!(file.get(ObjId::new(7, 0)), Ok(None)), "{tail}");
    }
}

/// A body at a correct entry that cannot be read. With `body` the open goes on with
/// `pdf.repair_body` naming the number, `get` of it is `Malformed`, every other number reads;
/// without the kind the refusal of `off()`.
#[test]
fn unreadable_bodies_at_correct_entries() {
    use ifpdf_cos::testing::broken::cases;
    for (name, bytes, lost) in [
        ("body_gt", cases::body_gt(), 5),
        ("body_unterm", cases::body_unterm(), 3),
    ] {
        let refusal = open(&bytes, Repair::off()).unwrap_err();
        let without = Repair::only(
            RepairKind::ALL
                .into_iter()
                .filter(|kind| *kind != RepairKind::Body),
        );
        assert_eq!(open(&bytes, without).unwrap_err(), refusal, "{name}");
        let file = open(&bytes, Repair::only([RepairKind::Body])).unwrap();
        let body = file
            .warnings()
            .iter()
            .filter(|warning| warning.code == RepairKind::Body.code())
            .map(|warning| warning.object)
            .collect::<Vec<_>>();
        assert_eq!(body, [Some(ObjId::new(lost, 0))], "{name}");
        let error = file.get(ObjId::new(lost, 0)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{name}");
        assert_eq!(file.unreadable().collect::<Vec<_>>(), [ObjId::new(lost, 0)]);
        for number in (1..=6).filter(|number| *number != lost) {
            assert!(
                matches!(file.get(ObjId::new(number, 0)), Ok(Some(_))),
                "{name}: {number}"
            );
        }
    }
}

/// `Number` through `File`. The warning reaches `repair_warnings()` once after `get` of the form;
/// an untouched body is written as its source bytes, and in `Compact` the non-stream body holding
/// `5e1` stays a direct body (`verify` reads members in `off()`); without the kind `get` refuses.
///
#[test]
fn exponent_numbers_are_read_and_written_as_source_bytes() {
    let bytes = ifpdf_cos::testing::broken::cases::exp_bbox();
    let number = Repair::only([RepairKind::Number]);
    let file = open(&bytes, number).unwrap();
    assert!(file.repair_warnings().is_empty());
    let form = file.get(ObjId::new(7, 0)).unwrap().unwrap();
    assert!(matches!(form.body, Body::Stream(_)));
    let listed = file
        .repair_warnings()
        .iter()
        .map(|warning| (warning.code, warning.object))
        .collect::<Vec<_>>();
    assert_eq!(
        listed,
        [(RepairKind::Number.code(), Some(ObjId::new(7, 0)))]
    );
    let has = |out: &[u8], needle: &[u8]| out.windows(needle.len()).any(|w| w == needle);
    for layout in [ifpdf_cos::Layout::Auto, ifpdf_cos::Layout::Compact] {
        let options = SaveOptions {
            layout,
            ..SaveOptions::default()
        };
        let file = open(&bytes, number).unwrap();
        let saved = ifpdf_cos::Store::from_file(file).save(&options).unwrap();
        assert!(has(&saved.bytes, b"/BBox [0 0 1e2 100]"), "{layout:?}");
        assert!(has(&saved.bytes, b"<< /A 5e1 >>"), "{layout:?}");
    }
    let error = open(&bytes, Repair::off())
        .unwrap()
        .get(ObjId::new(7, 0))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("1e2"), "{error}");
}

/// `Objstm` and the `Xref` cause. (a) A readable xref stream, the `/ObjStm` 7 with `/XXXDecode`:
/// with the kind its object 9 reads as an undefined object, one `pdf.repair_objstm`, the other
/// objects read, a full save refuses by R8 (page 4 refers to 9); without the kind
/// `pdf.unsupported`. (b) The xref stream with `/XXXDecode`: with `xref` a rebuild, with
/// `/DCTDecode` `pdf.unsupported`. (c) The rebuild finds the `/XXXDecode` `/ObjStm`: with `objstm`
/// no members and no refusal, without it the refusal as before; a full save refuses as in (a),
/// though object 9 has no index entry. An image filter on the `/ObjStm` is the row of
/// `image_and_crypt_filters_on_structural_streams`.
#[test]
fn object_streams_with_an_unknown_filter() {
    use ifpdf_cos::testing::broken::cases::objstm_filter;
    let member = ObjId::new(9, 0);
    let objstm = |file: &File| {
        file.warnings()
            .iter()
            .filter(|warning| warning.code == RepairKind::Objstm.code())
            .map(|warning| warning.object)
            .collect::<Vec<_>>()
    };
    let others_read =
        |file: &File| (1..=6).all(|number| matches!(file.get(ObjId::new(number, 0)), Ok(Some(_))));
    // (a)
    let bytes = objstm_filter("XXXDecode", "FlateDecode");
    let refusal = open(&bytes, Repair::off()).unwrap_err();
    assert_eq!(refusal.kind, ErrorKind::Unsupported, "{refusal}");
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Objstm),
    );
    assert_eq!(open(&bytes, without).unwrap_err(), refusal);
    let file = open(&bytes, Repair::only([RepairKind::Objstm])).unwrap();
    assert_eq!(objstm(&file), [Some(ObjId::new(7, 0))]);
    assert!(file.get(member).unwrap().is_none());
    assert!(file.raw(member).unwrap().is_none());
    assert!(others_read(&file));
    let save = |file: File| {
        ifpdf_cos::Store::from_file(file)
            .save(&SaveOptions::default())
            .unwrap_err()
    };
    let saved = save(file);
    assert!(
        saved.message.contains("reference to object 9 0")
            && saved.message.contains("unknown filter")
            && saved.message.contains("from object 4"),
        "{saved}"
    );
    // (b)
    let bytes = objstm_filter("FlateDecode", "XXXDecode");
    let refusal = open(&bytes, Repair::off()).unwrap_err();
    assert_eq!(refusal.kind, ErrorKind::Unsupported, "{refusal}");
    let file = open(&bytes, Repair::only([RepairKind::Xref])).unwrap();
    assert!(codes(&file).contains(RepairKind::Xref.code()));
    assert!(file.get(member).unwrap().is_some());
    let error = open(&objstm_filter("FlateDecode", "DCTDecode"), Repair::gs()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
    // (c)
    let bytes = objstm_filter("XXXDecode", "XXXDecode");
    let refusal = open(&bytes, Repair::only([RepairKind::Xref])).unwrap_err();
    assert_eq!(refusal.kind, ErrorKind::Unsupported, "{refusal}");
    let file = open(&bytes, Repair::only([RepairKind::Xref, RepairKind::Objstm])).unwrap();
    assert!(codes(&file).contains(RepairKind::Xref.code()));
    assert_eq!(objstm(&file), [Some(ObjId::new(7, 0))]);
    assert!(file.get(member).unwrap().is_none());
    assert!(others_read(&file));
    assert_eq!(save(file), saved);
}

// Structural streams under the general filters (D1, D2) ---

/// What two encodings of one content share: per number the kind of the index entry and the value.
/// The `/ObjStm` 7 and the xref stream 8 differ by their data, a direct body by its offset, the
/// free entry 0 by the width of its generation field.
fn sight(file: &File) -> Vec<(u32, String)> {
    let kinds = file.index().entries.iter().map(|(&number, entry)| {
        let kind = match entry {
            Entry::Packed { stream, index } => format!("packed {stream} {index}"),
            Entry::Direct { r#gen, .. } => format!("direct {gen}"),
            other => format!("{other:?}"),
        };
        (number, kind)
    });
    kinds
        .chain(values(file))
        .filter(|(number, _)| !matches!(number, 0 | 7 | 8))
        .collect()
}

/// The members of the T1 files: 9 is the `/Resources` of page 4; 10 is a string long enough for
/// LZW codes to pass the first width change; with 11 the table has an even number of rows.
fn t1_members() -> [(u32, Vec<u8>); 3] {
    let noise = ifpdf_cos::testing::noise(900, 60, 7);
    let text: Vec<u8> = noise.iter().map(|byte| b'A' + byte % 26).collect();
    [
        (9, b"<< /ProcSet [/PDF] >>".to_vec()),
        (10, [b"(".as_slice(), &text, b")"].concat()),
        (11, b"true".to_vec()),
    ]
}

/// T1, F1 on an `/ObjStm`: with `Repair::off()` a chain with a parallel `/DecodeParms` array, LZW
/// with `/EarlyChange 0` and LZW with a PNG predictor read as the Flate control does, with no
/// warning; Flate with a PNG predictor cut inside its last row is `pdf.malformed`.
#[test]
fn object_stream_under_general_filters_reads_as_the_flate_control() {
    use ifpdf_cos::testing::broken::cases::{
        Encode, FLATE_XREF, objstm_raw, png_up, structural, structural_flate,
    };
    use ifpdf_cos::testing::{ascii85, lzw_encode, zlib};
    let members = t1_members();
    let members: Vec<(u32, &[u8])> = members.iter().map(|(n, v)| (*n, v.as_slice())).collect();
    let control = open(&structural_flate(&members, &[]), Repair::off()).unwrap();
    assert!(control.warnings().is_empty(), "{:?}", control.warnings());
    let build = |objstm: Encode<'_>| structural(&members, &[], objstm, FLATE_XREF, b"");
    // A whole number of 16-byte rows: the white space after the last member is not a part of it.
    let padded = |raw: &[u8]| {
        let mut raw = raw.to_vec();
        raw.resize(raw.len().next_multiple_of(16), b' ');
        raw
    };
    let early = lzw_encode(&objstm_raw(&members), false, 0);
    assert!(
        early.widths.contains(&10),
        "the codes pass the first change"
    );
    assert_ne!(
        early.bytes,
        lzw_encode(&objstm_raw(&members), true, 0).bytes
    );
    let rows: [(&str, Vec<u8>); 3] = [
        (
            "a85fl",
            build(&|raw| {
                (
                    ascii85(&zlib(raw)),
                    " /Filter [/ASCII85Decode /FlateDecode] /DecodeParms [null null]".into(),
                )
            }),
        ),
        (
            "lzw0",
            build(&|raw| {
                (
                    lzw_encode(raw, false, 0).bytes,
                    " /Filter /LZWDecode /DecodeParms << /EarlyChange 0 >>".into(),
                )
            }),
        ),
        (
            "lzwp12",
            build(&|raw| {
                (
                    lzw_encode(&png_up(&padded(raw), 16), true, 0).bytes,
                    " /Filter /LZWDecode /DecodeParms << /Predictor 12 /Columns 16 >>".into(),
                )
            }),
        ),
    ];
    for (name, bytes) in rows {
        let file = open(&bytes, Repair::off()).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(file.warnings().is_empty(), "{name}: {:?}", file.warnings());
        assert_eq!(sight(&file), sight(&control), "{name}");
    }
    let cut = build(&|raw| {
        let rows = png_up(&padded(raw), 16);
        (
            zlib(&rows[..rows.len() - 5]),
            " /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 16 >>".into(),
        )
    });
    for repair in sets() {
        let error = open(&cut, repair).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
        assert!(error.message.contains("predictor row"), "{error}");
    }
}

/// T1, F1 on an xref stream, the three legs that leave the present path, with `Repair::off()`: a
/// chain whose leading link gives more bytes than the table holds; a TIFF predictor; a PNG
/// predictor whose `/Columns` is twice the row width. Each reads as the Flate control.
#[test]
fn xref_stream_under_general_filters_reads_as_the_flate_control() {
    use ifpdf_cos::testing::broken::cases::{
        Encode, FLATE_OBJSTM, png_up, structural, structural_flate, tiff2,
    };
    use ifpdf_cos::testing::{ascii85, zlib};
    let members = t1_members();
    let members: Vec<(u32, &[u8])> = members.iter().map(|(n, v)| (*n, v.as_slice())).collect();
    let control = open(&structural_flate(&members, &[]), Repair::off()).unwrap();
    let build = |xref: Encode<'_>| structural(&members, &[], FLATE_OBJSTM, xref, b"");
    // Rows of `/W [1 2 1]`: the type and the low bytes of the second and the third field.
    let narrow = |table: &[u8]| -> Vec<u8> {
        let rows = table.chunks(7);
        rows.flat_map(|row| [row[0], row[3], row[4], row[6]])
            .collect()
    };
    let rows: [(&str, Vec<u8>); 3] = [
        (
            "a85fl",
            build(&|table| {
                let table = narrow(table);
                let packed = zlib(&table);
                assert!(packed.len() > table.len(), "the leading link gives more");
                (
                    ascii85(&packed),
                    " /W [1 2 1] /Filter [/ASCII85Decode /FlateDecode]".into(),
                )
            }),
        ),
        (
            "flp2",
            build(&|table| {
                (
                    zlib(&tiff2(table, 7)),
                    " /W [1 4 2] /Filter /FlateDecode /DecodeParms << /Predictor 2 /Columns 7 >>"
                        .into(),
                )
            }),
        ),
        (
            "flp12_c14",
            build(&|table| {
                assert_eq!(table.len() % 14, 0, "a whole number of predictor rows");
                (
                    zlib(&png_up(table, 14)),
                    " /W [1 4 2] /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 14 >>"
                        .into(),
                )
            }),
        ),
    ];
    for (name, bytes) in rows {
        let file = open(&bytes, Repair::off()).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(file.warnings().is_empty(), "{name}: {:?}", file.warnings());
        assert_eq!(sight(&file), sight(&control), "{name}");
    }
}

/// T1: an image filter on an `/ObjStm` refuses with every set, naming the filter and the stream;
/// `/Crypt` with no `/DecodeParms` on an `/ObjStm` is `/Identity` and its members read with every
/// set, with `pdf.by_standard`; `/Crypt` on an xref stream (F3, §7.5.8.2) refuses with `off()`
/// and is a rebuild with `pdf.repair_xref` under `gs()`.
#[test]
fn image_and_crypt_filters_on_structural_streams() {
    use ifpdf_cos::testing::broken::cases::objstm_filter;
    for repair in sets() {
        let error = open(&objstm_filter("DCTDecode", "FlateDecode"), repair).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
        assert!(
            error.message.contains("DCTDecode") && error.message.contains("object stream"),
            "{error}"
        );
        let file = open(&objstm_filter("Crypt", "FlateDecode"), repair).unwrap();
        assert!(file.get(ObjId::new(9, 0)).unwrap().is_some());
        assert!(
            file.warnings().iter().any(|w| w.code == "pdf.by_standard"),
            "{:?}",
            file.warnings()
        );
    }
    let bytes = objstm_filter("FlateDecode", "Crypt");
    let error = open(&bytes, Repair::off()).unwrap_err();
    assert!(
        error.message.contains("Crypt") && error.message.contains("xref stream"),
        "{error}"
    );
    let file = open(&bytes, Repair::gs()).unwrap();
    assert!(codes(&file).contains(RepairKind::Xref.code()));
    assert!(file.get(ObjId::new(9, 0)).unwrap().is_some());
}

/// T1, F2: `/Filter` or `/DecodeParms` of an `/ObjStm` by a reference to a plain uncompressed
/// object reads as the direct value; a reference to a compressed object and a reference inside
/// the array are `pdf.unsupported`.
#[test]
fn object_stream_filter_by_reference() {
    use ifpdf_cos::testing::broken::cases::{FLATE_XREF, structural, structural_flate};
    use ifpdf_cos::testing::{lzw_encode, zlib};
    let members = t1_members();
    let members: Vec<(u32, &[u8])> = members.iter().map(|(n, v)| (*n, v.as_slice())).collect();
    let flate = |tail: &'static str| move |raw: &[u8]| (zlib(raw), String::from(tail));
    for (name, target, objstm) in [
        (
            "filter",
            b"/FlateDecode".as_slice(),
            &flate(" /Filter 12 0 R") as &dyn Fn(&[u8]) -> (Vec<u8>, String),
        ),
        ("parms", b"<< /EarlyChange 0 >>", &|raw: &[u8]| {
            (
                lzw_encode(raw, false, 0).bytes,
                String::from(" /Filter /LZWDecode /DecodeParms 12 0 R"),
            )
        }),
    ] {
        let extra = [(12, 0, target.to_vec())];
        let control = open(&structural_flate(&members, &extra), Repair::off()).unwrap();
        let bytes = structural(&members, &extra, objstm, FLATE_XREF, b"");
        let file = open(&bytes, Repair::off()).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(file.warnings().is_empty(), "{name}: {:?}", file.warnings());
        assert_eq!(sight(&file), sight(&control), "{name}");
    }
    let extra = [(12, 0, b"/FlateDecode".to_vec())];
    for (tail, reference) in [
        (" /Filter 11 0 R", "11 0 R"),
        (" /Filter [12 0 R]", "12 0 R"),
    ] {
        let bytes = structural(&members, &extra, &flate(tail), FLATE_XREF, b"");
        for repair in sets() {
            let error = open(&bytes, repair).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
            assert!(error.message.contains(reference), "{error}");
        }
    }
}

/// T1, S1, with `Repair::off()`: a `startxref` offset at white space before the xref stream object
/// or at a comment before the `xref` keyword reads the section there with `pdf.startxref`; white
/// space before an object that is no xref stream refuses, and is a rebuild under `gs()`.
#[test]
fn startxref_at_white_space_or_a_comment_before_the_section() {
    use ifpdf_cos::testing::broken::cases::{
        FLATE_OBJSTM, FLATE_XREF, structural, structural_flate,
    };
    use ifpdf_cos::testing::broken::{Classic, base, find, replace1};
    let start = |file: &File| {
        file.warnings()
            .iter()
            .filter(|warning| {
                warning.code.starts_with("pdf.repair_") || warning.code == "pdf.startxref"
            })
            .map(|warning| (warning.code, warning.text.clone()))
            .collect::<Vec<_>>()
    };
    let members = t1_members();
    let members: Vec<(u32, &[u8])> = members.iter().map(|(n, v)| (*n, v.as_slice())).collect();
    let whole = structural_flate(&members, &[]);
    let control = open(&whole, Repair::off()).unwrap();
    let spaced = structural(&members, &[], FLATE_OBJSTM, FLATE_XREF, b"   ");
    let file = open(&spaced, Repair::off()).unwrap();
    assert_eq!(
        start(&file),
        [(
            "pdf.startxref",
            String::from("startxref points to white-space before the xref stream")
        )]
    );
    assert_eq!(sight(&file), sight(&control));
    // The classic branch: a comment line between the last body and `xref`.
    let plain = Classic::of(base()).build();
    let table = find(&plain, b"xref\n", 0).unwrap();
    let commented = [&plain[..table], b"% a comment\n", &plain[table..]].concat();
    assert!(find(&commented, format!("startxref\n{table}\n").as_bytes(), 0).is_some());
    let file = open(&commented, Repair::off()).unwrap();
    assert_eq!(
        start(&file),
        [(
            "pdf.startxref",
            String::from("startxref points to a comment before xref")
        )]
    );
    assert_eq!(values(&file), values(&open(&plain, Repair::off()).unwrap()));
    // White space before the `/ObjStm` 7.
    let at = find(&whole, b"\n7 0 obj", 0).unwrap();
    let section = find(&whole, b"\n8 0 obj", 0).unwrap() + 1;
    let astray = replace1(
        &whole,
        format!("startxref\n{section}\n").as_bytes(),
        format!("startxref\n{at}\n").as_bytes(),
    );
    assert_ne!(astray, whole);
    let error = open(&astray, Repair::off()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    let file = open(&astray, Repair::gs()).unwrap();
    assert!(codes(&file).contains(RepairKind::Xref.code()));
    assert!(!codes(&file).contains("pdf.startxref"));
}

/// T2: the bytes every link of a chain gives count in `Limits::structural`, the intermediate ones
/// included. Two `/ObjStm` under `[/FlateDecode /ASCIIHexDecode]`, each with a Flate output of
/// about 3,000 bytes of hex text and a final output of a few bytes: over the limit the second is
/// `pdf.limit`; within it the file costs the Flate control plus exactly the two hex texts.
#[test]
fn structural_budget_counts_every_link_of_a_chain() {
    use ifpdf_cos::testing::{Builder, RED, Row, ascii_hex, stream_object, zlib};
    // The `/ObjStm` `number` holds one compressed object, `number + 2`.
    let raw = |number: u32| -> Vec<u8> { format!("{} 0\n(a)", number + 2).into_bytes() };
    let hex = |number: u32| -> Vec<u8> {
        let mut text = Vec::new();
        for byte in ascii_hex(&raw(number)) {
            text.push(byte);
            text.resize(text.len() + 200, b' ');
        }
        text.push(b'>');
        text
    };
    let file = |chain: bool| -> Vec<u8> {
        let mut pdf = Builder::new("1.5");
        let mut rows = pdf.base(RED);
        for number in [5, 6] {
            let (data, filter) = if chain {
                (zlib(&hex(number)), "[/FlateDecode /ASCIIHexDecode]")
            } else {
                (zlib(&raw(number)), "/FlateDecode")
            };
            let first = raw(number).len() - 3;
            let entries = format!("/Type /ObjStm /N 1 /First {first} /Filter {filter}");
            let at = pdf.obj(number, 0, &stream_object(&data, &entries));
            rows.push((number, Row::At(at, 0)));
            rows.push((number + 2, Row::Packed(number, 0)));
        }
        let at = pdf.stream(9, &rows, "/Size 10 /Root 1 0 R", true);
        pdf.startxref(at);
        pdf.0
    };
    let texts = hex(5).len() + hex(6).len();
    assert!((5_000..7_000).contains(&texts), "{texts}");
    let open_with = |bytes: Vec<u8>, structural: usize| {
        let limits = Limits {
            structural,
            ..Limits::default()
        };
        File::open_with(Bytes::from(bytes), &limits, Repair::off())
    };
    let error = open_with(file(true), 4_096).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    let chained = open_with(file(true), 8_192).unwrap();
    let control = open_with(file(false), 8_192).unwrap();
    assert_eq!(values(&chained).len(), values(&control).len());
    assert_eq!(chained.structural_used(), control.structural_used() + texts);
}

// An object stream whose FlateDecode data breaks (D3) ---

/// The `pdf.repair_objstm` texts of an opened file.
fn objstm_texts(file: &File) -> Vec<String> {
    file.warnings()
        .iter()
        .filter(|warning| warning.code == RepairKind::Objstm.code())
        .map(|warning| warning.text.clone())
        .collect()
}

/// The value of a compressed object: `None` — an undefined object.
fn member(file: &File, number: u32) -> Option<String> {
    let parsed = file.get(ObjId::new(number, 0)).unwrap()?;
    match &parsed.body {
        Body::Object(object) => Some(format!("{object:?}")),
        Body::Stream(_) => panic!("a stream as a compressed object"),
    }
}

const BREAKS: &str = "object stream 7 0: FlateDecode data breaks";

/// T3, the two entries (`os_brk_mid`, `os_trunc_mid`): the data breaks after the compressed object
/// 10 and its line feed. With `off()`, a data error and data that end early open, and the first
/// read of 11 refuses naming the kind `objstm`; with `gs()` 9 and 10 read as in the whole stream,
/// 11 and 12 are undefined, one warning. The rebuild route reads the same.
#[test]
fn object_stream_broken_in_the_middle_keeps_the_members_before_the_break() {
    use ifpdf_cos::testing::broken::cases::{
        BROKEN_MEMBERS, objstm_broken, objstm_upto, os_brk_mid, structural_flate,
    };
    use ifpdf_cos::testing::broken::replace1;
    let control = open(&structural_flate(&BROKEN_MEMBERS, &[]), Repair::off()).unwrap();
    let by_default = || Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.by_default()));
    let keep = objstm_upto(&BROKEN_MEMBERS, 1) + 1;
    let partly = format!(
        "{BREAKS}: 2 of 4 compressed objects are read, a reference to another is null (§7.3.10)"
    );
    let check = |file: &File| {
        assert_eq!(objstm_texts(file), std::slice::from_ref(&partly));
        for number in [9, 10] {
            assert_eq!(member(file, number), member(&control, number), "{number}");
        }
        for number in [11, 12] {
            assert_eq!(member(file, number), None, "{number}");
            assert!(file.raw(ObjId::new(number, 0)).unwrap().is_none());
        }
    };
    let lost_refused = |file: &File| {
        assert_eq!(member(file, 9), member(&control, 9));
        let refusal = file.get(ObjId::new(11, 0)).map(|_| ()).unwrap_err();
        assert_eq!(refusal.kind, ErrorKind::Malformed, "{refusal}");
        assert!(refusal.message.contains("needs kind objstm"), "{refusal}");
    };
    for error in [true, false] {
        let bytes = objstm_broken(&BROKEN_MEMBERS, keep, error);
        lost_refused(&open(&bytes, Repair::off()).unwrap());
        lost_refused(&open(&bytes, by_default()).unwrap());
        check(&open(&bytes, Repair::gs()).unwrap());
    }
    // A wrong `startxref`: the rebuild reads the stream by the same rules.
    let bytes = os_brk_mid();
    let astray = replace1(&bytes, b"startxref\n", b"startxref\n1");
    assert_ne!(astray, bytes);
    lost_refused(&open(&astray, by_default()).unwrap());
    let file = open(&astray, Repair::gs()).unwrap();
    assert!(codes(&file).contains(RepairKind::Xref.code()));
    check(&file);
}

/// The data breaks right after the body of the last compressed object, 10. After an inflater error
/// an integer or a real there is lost: with `off()` the file opens and its read refuses naming
/// `objstm`, `pdf.repair_objstm` with `gs()`. A name, a dictionary or an integer with one byte of
/// white space inflated after it is kept: nothing is lost, so every set reads the stream as the
/// whole one, with `pdf.flate_broken` and no repair. Data that ends early there reads the integer
/// with every set and no `pdf.repair_objstm`.
///
#[test]
fn object_stream_broken_after_its_last_member() {
    use ifpdf_cos::testing::broken::cases::{objstm_broken, objstm_raw, structural_flate};
    let res: &[u8] = b"<< /ProcSet [/PDF] >>";
    let one = format!(
        "{BREAKS}: 1 of 2 compressed objects are read, a reference to another is null (§7.3.10)"
    );
    let all = format!("{BREAKS} after its last compressed object: all 2 are read");
    let seven = ObjId::new(7, 0);
    let find = |bytes: &[u8], what: &[u8]| {
        let found = bytes.windows(what.len()).position(|window| window == what);
        found.unwrap()
    };
    // The warnings raised at the stream 7, each with its offset.
    let at_stream = |file: &File| -> Vec<(&'static str, String, Option<usize>)> {
        let warnings = file.warnings().iter();
        warnings
            .filter(|warning| warning.object == Some(seven))
            .map(|warning| (warning.code, warning.text.clone(), warning.offset))
            .collect()
    };
    // The file opens; the read of 10 refuses naming the kind.
    let refused = |bytes: &[u8], name: &str| {
        let file = open(bytes, Repair::off())
            .map_err(|e| e.to_string())
            .unwrap();
        let refusal = file.get(ObjId::new(10, 0)).map(|_| ()).unwrap_err();
        assert_eq!(refusal.kind, ErrorKind::Malformed, "{name}: {refusal}");
        assert!(
            refusal.message.contains("needs kind objstm"),
            "{name}: {refusal}"
        );
        // Placed at the lost object and the head of the stream 7.
        let head = find(bytes, b"\n7 0 obj") + 1;
        assert_eq!(refusal.object, Some(ObjId::new(10, 0)), "{name}");
        assert_eq!(refusal.offset, Some(head), "{name}");
    };
    let rows: [(&str, &[u8], bool); 5] = [
        ("ov_int_brk", b"90", false),
        ("ov_real_brk", b"1.5", false),
        ("ov_int_brk_sp", b"90 ", true),
        ("ov_name_brk", b"/Name", true),
        ("ov_dict_brk", b"<< /A 1 >>", true),
    ];
    for (name, last, kept) in rows {
        let members = [(9, res), (10, last)];
        let control = open(&structural_flate(&members, &[]), Repair::off()).unwrap();
        assert!(member(&control, 10).is_some(), "{name}");
        let bytes = objstm_broken(&members, objstm_raw(&members).len(), true);
        if !kept {
            refused(&bytes, name);
            let file = open(&bytes, Repair::gs()).unwrap();
            assert_eq!(member(&file, 10), None, "{name}");
            assert_eq!(member(&file, 9), member(&control, 9), "{name}");
            let place = Some(find(&bytes, b"\n7 0 obj") + 1);
            let repair = (RepairKind::Objstm.code(), one.clone(), place);
            assert_eq!(at_stream(&file), [repair], "{name}");
            continue;
        }
        for repair in sets() {
            let file = open(&bytes, repair).unwrap();
            for number in [9, 10] {
                assert_eq!(member(&file, number), member(&control, number), "{name}");
            }
            let place = Some(find(&bytes, b"\n7 0 obj") + 1);
            let broken = ("pdf.flate_broken", all.clone(), place);
            assert_eq!(at_stream(&file), [broken], "{name}");
            assert!(objstm_texts(&file).is_empty(), "{name}");
            assert!(!file.repaired(), "{name}");
            assert_eq!(file.structural_used(), control.structural_used(), "{name}");
        }
    }
    // A number in exponent form reads only with the kind `number`: with `off()` the last object
    // does not read, so the stream is the inflater's refusal; the default set keeps every object.
    let members = [(9, res), (10, b"5e1 ".as_slice())];
    let bytes = objstm_broken(&members, objstm_raw(&members).len(), true);
    refused(&bytes, "5e1");
    let by_default = Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.by_default()));
    let control = open(&structural_flate(&members, &[]), by_default).unwrap();
    let file = open(&bytes, by_default).unwrap();
    assert_eq!(member(&file, 10), member(&control, 10));
    let place = Some(find(&bytes, b"\n7 0 obj") + 1);
    assert_eq!(at_stream(&file), [("pdf.flate_broken", all, place)]);
    // `ov_int_trunc`: the data ends right after the integer.
    let members = [(9, res), (10, b"90".as_slice())];
    let control = open(&structural_flate(&members, &[]), Repair::off()).unwrap();
    let bytes = objstm_broken(&members, objstm_raw(&members).len(), false);
    for repair in sets() {
        let file = open(&bytes, repair).unwrap();
        assert_eq!(member(&file, 10), member(&control, 10));
        assert!(codes(&file).contains("pdf.flate_truncated"));
        assert!(objstm_texts(&file).is_empty());
    }
    // The data ends inside the last dictionary, which nothing refers to: as before with `off()`
    // (the value fails when read), lost with `gs()`.
    let members = [(9, res), (10, b"<< /A 1 /B 2 >>".as_slice())];
    let bytes = objstm_broken(&members, objstm_raw(&members).len() - 3, false);
    let file = open(&bytes, Repair::off()).unwrap();
    assert!(file.get(ObjId::new(10, 0)).is_err());
    let file = open(&bytes, Repair::gs()).unwrap();
    assert_eq!(member(&file, 10), None);
    assert_eq!(objstm_texts(&file), [one]);
}

/// T3, D3.2: the compressed objects of a broken stream count toward `Limits::value_items` one by
/// one, as when fetched, not together. Two arrays of 300 integers in data that ends early after
/// the last, under a limit of 400 items: every set opens the file and reads both as the whole
/// stream does, with no `pdf.repair_objstm`.
#[test]
fn object_stream_broken_counts_each_member_on_its_own() {
    use ifpdf_cos::testing::broken::cases::{objstm_broken, objstm_raw, structural_flate};
    let array = format!("[{}]", "7 ".repeat(300));
    let members = [(9, array.as_bytes()), (10, array.as_bytes())];
    let limits = Limits {
        value_items: 400,
        ..Limits::default()
    };
    let open_with =
        |bytes: Vec<u8>, repair: Repair| File::open_with(Bytes::from(bytes), &limits, repair);
    let control = open_with(structural_flate(&members, &[]), Repair::off()).unwrap();
    assert!(member(&control, 10).is_some());
    let bytes = objstm_broken(&members, objstm_raw(&members).len(), false);
    for repair in sets() {
        let file = open_with(bytes.clone(), repair).unwrap();
        for number in [9, 10] {
            assert_eq!(member(&file, number), member(&control, number), "{number}");
        }
        assert!(objstm_texts(&file).is_empty());
    }
}

/// T3: a data error past `Limits::structural` is the limit, as for whole data, not a break at an
/// earlier byte. Under a limit of 1,024 bytes a stream that breaks after a 3-byte first object
/// reads it with `gs()`; with a first object of about 3,000 bytes the broken stream and the whole
/// one are both `pdf.limit` with every set.
#[test]
fn object_stream_broken_past_the_structural_limit_is_the_limit() {
    use ifpdf_cos::testing::broken::cases::{objstm_broken, objstm_upto, structural_flate};
    let limits = Limits {
        structural: 1_024,
        ..Limits::default()
    };
    let open_with =
        |bytes: Vec<u8>, repair: Repair| File::open_with(Bytes::from(bytes), &limits, repair);
    let files = |first: &str| {
        let members = [(9, first.as_bytes()), (10, b"90".as_slice())];
        let keep = objstm_upto(&members, 0) + 1;
        [
            objstm_broken(&members, keep, true),
            structural_flate(&members, &[]),
        ]
    };
    let [broken, _] = files("(a)");
    let file = open_with(broken, Repair::gs()).unwrap();
    assert!(member(&file, 9).is_some() && member(&file, 10).is_none());
    for repair in sets() {
        for bytes in files(&format!("({})", "a".repeat(3_000))) {
            let error = open_with(bytes, repair).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        }
    }
}

/// T3: a break inside the pairs gives no objects (`os_brk_pairs`); a lost catalog refuses with
/// every set (`os_cat_last_brk_mid`); broken data under `/LZWDecode` refuses with every set.
#[test]
fn object_stream_broken_in_its_pairs_or_before_the_catalog() {
    use ifpdf_cos::testing::broken::cases::{
        BROKEN_MEMBERS, objstm_broken, objstm_filter, objstm_upto,
    };
    let bytes = objstm_broken(&BROKEN_MEMBERS, 3, true);
    let refusal = open(&bytes, Repair::off()).unwrap_err();
    assert_eq!(refusal.kind, ErrorKind::Malformed, "{refusal}");
    // The inflater's refusal at the start of the data of the stream 7, not the error of the pairs.
    assert!(
        refusal.message.contains("unreadable FlateDecode"),
        "{refusal}"
    );
    let find = |from: usize, what: &[u8]| {
        let found = bytes[from..].windows(what.len()).position(|w| w == what);
        from + found.unwrap()
    };
    let data = find(find(0, b"\n7 0 obj"), b"stream\n") + b"stream\n".len();
    assert_eq!(refusal.object, Some(ObjId::new(7, 0)));
    assert_eq!(refusal.offset, Some(data));
    let file = open(&bytes, Repair::gs()).unwrap();
    assert_eq!(
        objstm_texts(&file),
        [format!(
            "{BREAKS}: 0 of 4 compressed objects are read, a reference to another is null \
             (§7.3.10)"
        )]
    );
    assert!((9..=12).all(|number| member(&file, number).is_none()));
    let members: [(u32, &[u8]); 3] = [
        (9, b"<< /ProcSet [/PDF] >>"),
        (10, b"90"),
        (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
    ];
    let keep = objstm_upto(&members, 1) + 1;
    let lost_catalog = objstm_broken(&members, keep, true);
    let unencoded = objstm_filter("LZWDecode", "FlateDecode");
    for repair in sets() {
        // Without `objstm` the file opens and the catalog's read refuses.
        let error = match open(&lost_catalog, repair) {
            Ok(file) if !repair.contains(RepairKind::Objstm) => {
                file.get(ObjId::new(1, 0)).map(|_| ()).unwrap_err()
            }
            opened => opened.map(|_| ()).unwrap_err(),
        };
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
        let error = open(&unencoded, repair).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
        assert!(error.message.contains("LZWDecode"), "{error}");
    }
}
