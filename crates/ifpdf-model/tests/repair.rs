//! The model and the full write of a repaired input. The cases are
//! `ifpdf_cos::testing::broken::cases`: `all()` and `save_p2()`.
use std::collections::BTreeSet;

use ifpdf_cos::testing::broken::{cases, ink, inks};
use ifpdf_cos::{Entry, File};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Bytes, Document, Error, ErrorKind, Layout, Limits, ObjId, Object, Repair, RepairKind,
    SaveOptions, Saved,
};

/// A model refusal by the page tree under any set (R9): the tree is not repaired.
const M: &[&str] = &[
    "catalog_no_pages",
    "catalog_no_pages_shift",
    "cut_mid_obj3",
    "root_page_cat_notype",
];

/// A model refusal by the tree only under `off()`: the file opens, while the catalog is a page
/// (`root_not_catalog`) or a tree leaf is unreadable without `xref_zero` (`dupok_zero3`, R9: a
/// `/Kids` item to an unreadable object).
const M_OFF: &[&str] = &["root_not_catalog", "dupok_zero3"];

/// A model refusal by the tree under every set without `body`: page 2 does not read, and only
/// `--repair` may lose it.
const M_NO_BODY: &[&str] = &["unterm_string", "cut_mid_obj4"];

/// The kind codes of a body repair (R5).
const BODY: [RepairKind; 5] = [
    RepairKind::Length,
    RepairKind::Truncated,
    RepairKind::Endobj,
    RepairKind::StreamKeyword,
    RepairKind::Generation,
];

fn no_choice() -> Repair {
    Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()))
}

fn bytes(data: &[u8]) -> Bytes {
    Bytes::from(data.to_vec())
}

fn file(data: &[u8], repair: Repair) -> Result<File, Error> {
    File::open_with(bytes(data), &Limits::default(), repair)
}

fn doc(data: &[u8], repair: Repair) -> Result<Document, Error> {
    Document::open_with(bytes(data), &Limits::default(), repair)
}

/// The colourants of the decompressed `/Contents` of each page through `Page`. A read error —
/// 'oshibka'; a reference to a missing object — 'no object': the model reads `/Contents` that
/// refers to one as null with `pdf.missing_object` and refuses such an item (A7).
fn model_inks(doc: &Document) -> Vec<String> {
    (1..=doc.page_count())
        .map(|number| {
            let page = match doc.page(number) {
                Some(Ok(page)) => page,
                _ => return String::from("ошибка"),
            };
            let streams = match page.contents() {
                Ok(read)
                    if read
                        .warnings
                        .iter()
                        .any(|warning| warning.code == "pdf.missing_object") =>
                {
                    return String::from("no object");
                }
                Ok(read) => read.value,
                Err(error) if error.message.contains("missing object") => {
                    return String::from("no object");
                }
                Err(_) => return String::from("ошибка"),
            };
            let mut data = Vec::new();
            let mut failed = false;
            for value in streams {
                let Some(stream) = value.stream() else {
                    return String::from("not a stream");
                };
                if stream.dict.get(b"Filter").is_none() {
                    data.extend_from_slice(&stream.data);
                    continue;
                }
                let mut work = Work::new(1 << 24);
                let decoded = doc.decode(stream, 1 << 24, &mut work, |block| {
                    data.extend_from_slice(block);
                });
                failed |= decoded.is_err();
            }
            if failed {
                format!("{} (ошибка распаковки)", ink(&data))
            } else {
                ink(&data)
            }
        })
        .collect()
}

/// The file-level colourants in the dictionary `model_inks`.
fn file_inks(file: &File) -> Vec<String> {
    inks(file)
        .into_iter()
        .map(|ink| match ink.as_str() {
            "нечитаемо" => String::from("ошибка"),
            "нет /Contents" => String::from("пусто"),
            _ => ink,
        })
        .collect()
}

/// Check (a): `Document::open_with` opens if and only if `File::open_with` opens (except M); the
/// page colourants and the set are as for the file.
#[test]
fn model_opens_like_file() {
    let sets = [
        ("off", Repair::off()),
        ("gs", Repair::gs()),
        ("gs-choice", no_choice()),
    ];
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        for (set, repair) in sets {
            let (f, d) = (file(&data, repair), doc(&data, repair));
            if M.contains(&name)
                || (set == "off" && M_OFF.contains(&name))
                || (set != "gs" && M_NO_BODY.contains(&name))
            {
                if d.is_ok() {
                    failures.push(format!("{name} {set}: the model opened case M"));
                }
                continue;
            }
            match (f, d) {
                (Ok(f), Ok(d)) => {
                    let (mut left, right) = (file_inks(&f), model_inks(&d));
                    if let Some(item) = skipped_kid(name) {
                        // The model skips the `/Kids` item the file walk lists.
                        let all = left.len();
                        left.retain(|ink| ink != item);
                        let skipped: usize = d.null_kids().iter().map(|(_, count)| count).sum();
                        if skipped == 0 || all - left.len() != skipped {
                            failures.push(format!("{name} {set}: skipped /Kids items {skipped}"));
                        }
                    }
                    if left != right {
                        failures.push(format!("{name} {set}: file {left:?}, model {right:?}"));
                    }
                    if d.repair() != f.repair() || d.repaired() != f.repaired() {
                        failures.push(format!("{name} {set}: set or repaired"));
                    }
                }
                (Err(_), Err(_)) => {}
                (f, d) => failures.push(format!(
                    "{name} {set}: file {:?}, model {:?}",
                    f.err().map(|e| e.message),
                    d.err().map(|e| e.message)
                )),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A catalog without `/Type` opens by `/Root` without a rebuild (D7), and a page in an object
/// stream whose data breaks before it still refuses (D2 (c): the loss of an object stays behind
/// `--repair`).
#[test]
fn the_default_kinds_lose_nothing() {
    let mut data = case("ok");
    let at = data
        .windows(14)
        .position(|part| part == b"/Type /Catalog")
        .expect("the catalog");
    data[at..at + 5].copy_from_slice(b"/Tipe");
    let document = doc(&data, no_choice()).expect("opens");
    assert_eq!(document.page_count(), 2);
    assert!(!document.repaired(), "{:?}", document.repair_warnings());
    let numbers: Vec<String> = (0..2000u32).map(|n| (n * n % 9973).to_string()).collect();
    let filler = format!("[{}]", numbers.join(" "));
    let broken = cases::structural(
        &[
            (9, filler.as_bytes()),
            (4, &ifpdf_cos::testing::broken::page(6)),
        ],
        &[],
        &|raw| {
            let (mut data, tail) = cases::FLATE_OBJSTM(raw);
            data.truncate(data.len() / 2);
            (data, tail)
        },
        cases::FLATE_XREF,
        b"",
    );
    assert!(doc(&broken, no_choice()).is_err());
    let repaired = doc(&broken, Repair::gs()).expect("opens with --repair");
    assert_eq!(repaired.page_count(), 1);
}

fn save(doc: &Document, layout: Layout, strip: bool) -> Result<Saved, Error> {
    doc.save(&SaveOptions {
        layout,
        strip_unreachable: strip,
        ..SaveOptions::default()
    })
}

fn refused(result: &Result<Saved, Error>, text: &str) -> bool {
    matches!(result, Err(error) if error.kind == ErrorKind::Malformed
        && error.message.starts_with(text))
}

const REPAIRED: &str = "save.repaired";
const DEFECTIVE: &str = "reference to object";

/// The numbers with a body repair in the input: the open warnings and the read warnings of the
/// number.
fn body_fixed(file: &File) -> BTreeSet<u32> {
    let codes: Vec<&str> = BODY.iter().map(|kind| kind.code()).collect();
    let mut warnings = file.warnings().to_vec();
    for (&num, entry) in &file.index().entries {
        if let Entry::ZeroOffset { r#gen } = entry
            && let Ok(Some(parsed)) = file.get(ObjId::new(num, *r#gen))
        {
            warnings.extend(parsed.warnings.iter().cloned());
        }
    }
    // Only the warnings of a body in use: the offset within the bounds of the entry's body (a
    // closed segment); a body not in use of the same number does not mark the number.
    //
    let in_live = |num: u32, at: Option<usize>| match (file.index().entries.get(&num), at) {
        (Some(Entry::Direct { span, .. }), Some(at)) => span.start <= at && at <= span.end,
        _ => true,
    };
    warnings
        .iter()
        .filter(|warning| codes.contains(&warning.code))
        .filter_map(|warning| warning.object.map(|id| (id.num, warning.offset)))
        .filter(|&(num, at)| in_live(num, at))
        .map(|(num, _)| num)
        .collect()
}

/// The output is opened by `File::open_with` and `Document::open_with` under `Repair::off()`, plus
/// the `adler32` kind when the input's set holds it: the same pages and colourants as the input for
/// the set; the bytes of numbers without a body repair are the original.
fn check_output(name: &str, input: &File, before: &[String], saved: &Saved) -> Vec<String> {
    let mut failures = Vec::new();
    // The save copies an untouched stream byte for byte (engine principle 1), so a wrong adler32 in
    // its data (`flate_badsum`) stays in the output, and only the `adler32` kind reads it. Every
    // other kind is still read under `off()`: a broken structure in the output stays a failure.
    let repair = Repair::only(
        input
            .repair()
            .contains(RepairKind::Adler32)
            .then_some(RepairKind::Adler32),
    );
    let out = match File::open_with(saved.bytes.clone(), &Limits::default(), repair) {
        Ok(out) => out,
        Err(error) => return vec![format!("{name}: the output does not open: {error}")],
    };
    match Document::open_with(saved.bytes.clone(), &Limits::default(), repair) {
        Ok(out_doc) => {
            let after = model_inks(&out_doc);
            if after != before {
                failures.push(format!(
                    "{name}: colourants of the input {before:?}, of the output {after:?}"
                ));
            }
        }
        Err(error) => failures.push(format!("{name}: model of the output: {error}")),
    }
    if file_inks(&out) != before {
        failures.push(format!(
            "{name}: colourants of the output file {:?}",
            file_inks(&out)
        ));
    }
    let fixed = body_fixed(input);
    let classic = saved.summary.layout == Layout::Classic;
    for (&num, entry) in &input.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } | Entry::ZeroOffset { r#gen } => ObjId::new(num, *r#gen),
            Entry::Packed { .. } => ObjId::new(num, 0),
            _ => continue,
        };
        let live = |file: &File, num: u32| {
            matches!(
                file.index().entries.get(&num),
                Some(Entry::Direct { .. } | Entry::Packed { .. })
            )
        };
        if fixed.contains(&num) || !live(&out, num) {
            continue;
        }
        if input
            .length_ref(id)
            .is_some_and(|target| !live(&out, target.num))
        {
            continue;
        }
        let direct = matches!(entry, Entry::Direct { .. } | Entry::ZeroOffset { .. });
        let same = if classic && direct {
            input.raw(id).ok().flatten() == out.raw(id).ok().flatten()
        } else {
            input.raw_value(id).ok().flatten() == out.raw_value(id).ok().flatten()
        };
        if !same {
            failures.push(format!(
                "{name}: bytes of object {num} in the output are not the original"
            ));
        }
    }
    failures
}

/// Write refusals for a set; `None` — the write succeeds.
fn expected_refusal(name: &str, repair: Repair, strip: bool) -> Option<&'static str> {
    match name {
        "unterm_then_dup6_shift" if !strip => Some(REPAIRED),
        // The last two: the skipped `/Kids` item still refers to the unreadable page 2.
        "unterm_ref7" | "gen_refs_both" | "unterm_string" | "cut_mid_obj4" => Some(REPAIRED),
        "gen_refs_dead" if !strip => Some(REPAIRED),
        "xref_zero_nobody" => Some(DEFECTIVE),
        "zero_dup6" if !repair.contains(RepairKind::Duplicate) => Some(DEFECTIVE),
        _ => None,
    }
}

/// A case whose `/Kids` item the model skips and the save keeps byte for byte (engine principle
/// 1): what the file-level ink walk, which knows neither `/Type` nor a cycle, says of the item.
/// That walk of the output is the input file's, where the model's has no such page.
///
fn skipped_kid(name: &str) -> Option<&'static str> {
    match name {
        "kids_missing_ref" => Some("no object"),
        //
        "unterm_string" | "cut_mid_obj4" => Some("ошибка"),
        "kids_cycle" => Some("пусто"),
        "page_no_type" => Some("M"),
        _ => None,
    }
}

/// Check (b): the write of every case that the model opens under `gs()` and under `gs()` without
/// 'Choice', in `Auto` and `Compact`, without cleaning and with it.
#[test]
fn repaired_documents_save() {
    let mut failures = Vec::new();
    for (name, data) in [cases::all(), cases::save_p2()].concat() {
        for (set, repair) in [("gs", Repair::gs()), ("gs-choice", no_choice())] {
            let (Ok(input), Ok(document)) = (file(&data, repair), doc(&data, repair)) else {
                continue;
            };
            let before = model_inks(&document);
            for layout in [Layout::Auto, Layout::Compact] {
                for strip in [false, true] {
                    let label = format!("{name} {set} {layout:?} strip={strip}");
                    let result = save(&document, layout, strip);
                    match (expected_refusal(name, repair, strip), &result) {
                        (Some(text), _) if refused(&result, text) => {}
                        (Some(text), _) => failures.push(format!(
                            "{label}: expected the refusal '{text}', result {:?}",
                            result.as_ref().err().map(|e| &e.message)
                        )),
                        (None, Ok(saved)) if skipped_kid(name).is_some() => {
                            // The one difference: the output file's walk is the input file's.
                            let kept = format!(
                                "{label}: colourants of the output file {:?}",
                                file_inks(&input)
                            );
                            let found = check_output(&label, &input, &before, saved);
                            if found != [kept] {
                                failures.push(format!("{label}: {found:?}"));
                            }
                        }
                        (None, Ok(saved)) => {
                            failures.extend(check_output(&label, &input, &before, saved));
                        }
                        (None, Err(error)) => failures.push(format!("{label}: {error}")),
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn case(name: &str) -> Vec<u8> {
    [cases::all(), cases::save_p2()]
        .concat()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, data)| data)
        .unwrap_or_else(|| panic!("no case {name}"))
}

fn saved_file(name: &str, repair: Repair, layout: Layout, strip: bool) -> File {
    let document = doc(&case(name), repair).expect("open");
    let saved = save(&document, layout, strip).expect("write");
    File::open(saved.bytes, &Limits::default()).expect("output")
}

fn generation(file: &File, num: u32) -> Option<u16> {
    match file.index().entries.get(&num) {
        Some(Entry::Direct { r#gen, .. }) => Some(*r#gen),
        _ => None,
    }
}

/// T10: the output generation is the generation of the references before cleaning; without
/// references — the entries'.
#[test]
fn generation_of_output() {
    for name in ["gen_mismatch", "gen_entry1_body0"] {
        for strip in [false, true] {
            let out = saved_file(name, Repair::gs(), Layout::Auto, strip);
            assert_eq!(generation(&out, 6), Some(0), "{name} strip={strip}");
            assert_eq!(inks(&out).get(1).map(String::as_str), Some("M"), "{name}");
        }
    }
    let out = saved_file("gen_unref", Repair::gs(), Layout::Auto, false);
    assert_eq!(generation(&out, 9), Some(0));
    let out = saved_file("gen_refs_dead", Repair::gs(), Layout::Auto, true);
    assert_eq!(generation(&out, 6), Some(0));
}

/// A linearization parameter dictionary with a body repair is dropped the same way as without it
/// (linearization as before P2).
#[test]
fn repaired_linearization_dropped() {
    let dropped = |name: &str| {
        let document = doc(&case(name), Repair::gs()).expect("open");
        save(&document, Layout::Auto, false)
            .expect("write")
            .summary
            .dropped
            .linearization
    };
    let clean = dropped("lin_endobj");
    assert!(
        !clean.is_empty(),
        "lin_endobj: the dictionary was not dropped"
    );
    assert_eq!(dropped("lin_noendobj"), clean);
}

/// T11: for a stream without `length`/`truncated` the dictionary is the input bytes.
#[test]
fn stream_dict_bytes_kept() {
    for (name, num) in [
        ("stream_cr", 5),
        ("stream_cr_tight", 5),
        ("no_endobj_stream", 5),
        ("gen_mismatch", 6),
    ] {
        let input = file(&case(name), Repair::gs()).expect("input");
        let out = saved_file(name, Repair::gs(), Layout::Auto, false);
        let id = ObjId::new(num, 0);
        let entry_id = match input.index().entries.get(&num) {
            Some(Entry::Direct { r#gen, .. }) => ObjId::new(num, *r#gen),
            _ => id,
        };
        assert_eq!(
            input.raw_value(entry_id).expect("input").as_deref(),
            out.raw_value(id).expect("output").as_deref(),
            "{name}"
        );
    }
}

/// R3a: a found body is written, p. 2 — M; without references it is not written.
#[test]
fn zero_offset_bodies() {
    for name in ["xref_zero_off", "dupok_zero5", "dupok_zero3", "zero_lenbad"] {
        let document = doc(&case(name), Repair::gs()).expect("open");
        let saved = save(&document, Layout::Auto, false).expect(name);
        assert_eq!(saved.summary.dropped.not_live, 0, "{name}");
        let out = File::open(saved.bytes, &Limits::default()).expect("output");
        assert_eq!(inks(&out).get(1).map(String::as_str), Some("M"), "{name}");
    }
    let data = case("xref_zero_unref");
    let gs = save(&doc(&data, Repair::gs()).expect("gs"), Layout::Auto, false).expect("gs");
    let off = save(
        &doc(&data, Repair::off()).expect("off"),
        Layout::Auto,
        false,
    )
    .expect("off");
    assert_eq!(gs.bytes, off.bytes);

    let out = saved_file("zero_dict_compact", Repair::gs(), Layout::Compact, false);
    assert!(matches!(
        out.index().entries.get(&7),
        Some(Entry::Packed { .. })
    ));
    assert_eq!(
        out.raw_value(ObjId::new(7, 0)).expect("7").as_deref(),
        Some(&b"<< /X 1 >>"[..])
    );

    let mut document = doc(&case("zero_lenref"), Repair::gs()).expect("open");
    document.free(ObjId::new(9, 0)).expect("free");
    let saved = save(&document, Layout::Auto, false).expect("write");
    let out = File::open(saved.bytes, &Limits::default()).expect("output");
    let parsed = out.get(ObjId::new(6, 0)).expect("6").expect("6");
    let Body::Stream(stream) = &parsed.body else {
        panic!("6 is not a stream");
    };
    assert!(matches!(stream.dict.get(b"Length"), Some(Object::Int(_))));

    let gs = doc(&case("zero_dup6"), Repair::gs()).expect("gs");
    let out = save(&gs, Layout::Auto, false).expect("zero_dup6");
    let out = File::open(out.bytes, &Limits::default()).expect("output");
    assert_eq!(inks(&out).get(1).map(String::as_str), Some("K"));
    let only = Repair::only([RepairKind::XrefZero]);
    let document = doc(&case("zero_dup6"), only).expect("only");
    assert!(refused(&save(&document, Layout::Auto, false), DEFECTIVE));
}

/// An unreadable body: the refusal `save.repaired`; an unreachable one is dropped at cleaning;
/// `put` lifts the refusal.
#[test]
fn unreadable_bodies() {
    let mut document = doc(&case("unterm_then_dup6_shift"), Repair::gs()).expect("open");
    assert!(refused(&save(&document, Layout::Auto, false), REPAIRED));
    assert!(save(&document, Layout::Auto, true).is_ok());
    document
        .put(ObjId::new(7, 0), ifpdf_model::Put::Object(Object::Int(1)))
        .expect("put");
    assert!(save(&document, Layout::Auto, false).is_ok());
    let document = doc(&case("unterm_ref7"), Repair::gs()).expect("open");
    assert!(refused(&save(&document, Layout::Auto, true), REPAIRED));
}

/// The codes of [`Document::repair_warnings`].
fn repair_codes(doc: &Document) -> Vec<&'static str> {
    doc.repair_warnings()
        .iter()
        .map(|warning| warning.code)
        .collect()
}

/// Read a page and its `/Contents`.
fn read_page(doc: &Document, number: usize) {
    let page = doc
        .page(number)
        .expect("the page exists")
        .expect("the page is readable");
    page.contents().expect("the content is readable");
}

/// The repair warnings — of the open, then of the bodies with offset 0 read by that point; under
/// `off()` — empty.
#[test]
fn repair_warnings_follow_reads() {
    let len_short = doc(&case("len_short"), Repair::gs()).expect("open");
    assert_eq!(repair_codes(&len_short), ["pdf.repair_length"]);

    let zero = doc(&case("xref_zero_off"), Repair::gs()).expect("open");
    assert!(
        !repair_codes(&zero).contains(&"pdf.repair_xref_zero"),
        "before reading page 2: {:?}",
        repair_codes(&zero)
    );
    read_page(&zero, 2);
    assert!(
        repair_codes(&zero).contains(&"pdf.repair_xref_zero"),
        "after reading page 2: {:?}",
        repair_codes(&zero)
    );

    let lenbad = doc(&case("zero_lenbad"), Repair::gs()).expect("open");
    read_page(&lenbad, 2);
    assert_eq!(
        repair_codes(&lenbad),
        ["pdf.repair_length", "pdf.repair_xref_zero"]
    );

    for (name, data) in [cases::all(), cases::save_p2()].concat() {
        let Ok(document) = doc(&data, Repair::off()) else {
            continue;
        };
        for number in 1..=document.page_count() {
            if let Some(Ok(page)) = document.page(number) {
                let _ = page.contents();
            }
        }
        assert!(
            document.repair_warnings().is_empty(),
            "{name}: {:?}",
            repair_codes(&document)
        );
    }
}

/// A classic PDF 1.7 with one empty page; `extra` goes into the catalog.
fn catalog_pdf(extra: &str) -> Vec<u8> {
    let objects = [
        format!("<< /Type /Catalog /Pages 2 0 R {extra} >>"),
        String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        String::from("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>"),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// Optional catalog keys that are `null` or refer to a missing object read as absent in
/// `Repair::off()`; a null without a warning, a missing object with the reader's code (`/OCGs` is
/// required by Table 98: its absence is `pdf.oc`).
#[test]
fn null_and_missing_catalog_keys_are_absent() {
    for (extra, code) in [
        ("/OCProperties null", None),
        ("/OCProperties 99 0 R", Some("pdf.oc")),
        ("/OCProperties << /OCGs 99 0 R /D << >> >>", Some("pdf.oc")),
        ("/OCProperties << /OCGs null /D << >> >>", Some("pdf.oc")),
        ("/OCProperties << /OCGs [] /D 99 0 R >>", Some("pdf.oc")),
        ("/OutputIntents null", None),
        ("/OutputIntents 99 0 R", Some("pdf.output_intent")),
        ("/Version null", None),
        ("/Version 99 0 R", Some("pdf.version")),
    ] {
        let document = Document::open(Bytes::from(catalog_pdf(extra)), &Limits::default())
            .unwrap_or_else(|error| panic!("{extra}: {error}"));
        let layers = document
            .layers()
            .unwrap_or_else(|error| panic!("{extra}: {error}"));
        let intents = document
            .output_intents()
            .unwrap_or_else(|error| panic!("{extra}: {error}"));
        assert!(intents.value.is_empty(), "{extra}");
        assert_eq!(document.version(), document.header(), "{extra}");
        let mut codes = document
            .warnings()
            .iter()
            .chain(layers.warnings())
            .chain(&intents.warnings)
            .map(|warning| warning.code)
            .collect::<Vec<_>>();
        codes.dedup();
        match code {
            None => assert!(codes.is_empty(), "{extra}: {codes:?}"),
            Some(code) => assert_eq!(codes, [code], "{extra}"),
        }
    }
}
