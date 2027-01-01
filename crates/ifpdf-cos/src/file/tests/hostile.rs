//! A hostile input at `open`: time and memory do not grow as the product of the sizes of the parts
//! of the file (principle 7).
use std::time::Duration;

#[allow(unsafe_code)]
#[path = "../../../tests/cpu_time/mod.rs"]
mod cpu_time;

use super::*;

/// Streams per one indirect `/Length` and the white space in its body.
///
///
const STREAMS: u32 = 4_000;
const PAD: usize = 256 * 1024;

/// `STREAMS` streams with `/Length 3 0 R`; body 3 is an integer and `PAD` white-space characters,
/// direct or a compressed object of the `/ObjStm` 4.
fn shared_length(packed: bool) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let catalog = file.obj(1, 0, CATALOG);
    let pages = file.obj(2, 0, b"<< /Type /Pages /Count 0 /Kids [] >>");
    let mut rows = vec![
        (0, Row::Free(65535)),
        (1, Row::At(catalog, 0)),
        (2, Row::At(pages, 0)),
    ];
    let length = [&b"3"[..], &vec![b' '; PAD]].concat();
    if packed {
        let container = file.obj(4, 0, &object_stream(&[(3, &length)]));
        rows.push((3, Row::Packed(4, 0)));
        rows.push((4, Row::At(container, 0)));
    } else {
        let body = file.obj(3, 0, &length);
        rows.push((3, Row::At(body, 0)));
    }
    for number in 5..5 + STREAMS {
        let at = file.obj(number, 0, b"<< /Length 3 0 R >>\nstream\nabc\nendstream");
        rows.push((number, Row::At(at, 0)));
    }
    let xref = 5 + STREAMS;
    let at = file.stream(
        xref,
        &rows,
        &format!("/Size {} /Root 1 0 R", xref + 1),
        true,
    );
    file.startxref(at);
    file.0
}

#[test]
fn indirect_length_shared_by_many_streams_is_parsed_once() {
    for packed in [false, true] {
        let pdf = shared_length(packed);
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
        // also measures the load of the machine. The work runs on the calling thread.
        //
        let mut last = None;
        let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let (spent, file) = cpu_time::spent(|| open(&pdf).unwrap());
            last = Some(file);
            spent
        });
        let file = last.expect("cpu_time::least takes at least one sample");
        assert!(
            elapsed < Duration::from_secs(1),
            "compressed target {packed}: {elapsed:?}"
        );
        assert!(file.warnings().is_empty(), "{:?}", file.warnings());
        for number in [5, 4 + STREAMS] {
            let Body::Stream(stream) = &get(&file, number, 0).body else {
                panic!("{number} is not a stream");
            };
            assert_eq!(&stream.data[..], b"abc");
        }
    }
}

/// `count` tables: table k+1 lies inside the string `/Pad (…)` of the trailer of table k, and
/// `/Prev` leads to it. Returns the file and the starts of the tables, from the newest.
fn nested(count: usize) -> (Vec<u8>, Vec<usize>) {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let mut starts = Vec::new();
    for k in 0..count {
        starts.push(file.0.len());
        file.0.extend_from_slice(b"xref\n0 5\n");
        for (_, row) in &rows {
            let line = match *row {
                Row::At(offset, generation) => format!("{offset:010} {generation:05} n \n"),
                _ => String::from("0000000000 65535 f \n"),
            };
            file.0.extend_from_slice(line.as_bytes());
        }
        let prev = if k + 1 < count {
            "/Prev 9999999999 "
        } else {
            ""
        };
        file.0
            .extend_from_slice(format!("trailer\n<< /Size 5 /Root 1 0 R {prev}/Pad (").as_bytes());
    }
    for _ in 0..count {
        file.0.extend_from_slice(b") >>\n");
    }
    for start in starts.iter().skip(1) {
        file.patch(*start);
    }
    file.startxref(starts[0]);
    (file.0, starts)
}

#[test]
fn nested_sections_are_refused_at_the_first_nested_one() {
    // Sections beyond the limit `Limits::sections`: before, the parse read 256 nested sections and
    // hit the limit; now the refusal is at the first nested one.
    let (pdf, starts) = nested(300);
    let error = refused(
        &pdf,
        ErrorKind::Malformed,
        "bodies and xref sections overlap",
    );
    assert_eq!(error.offset, Some(starts[1]));

    // Reverse order: the newest table inside the trailer of an older one — a refusal at the older
    // one, when its trailer covers one already read.
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let older = file.0.len();
    let table = file.table(&rows, "/Size 5 /Root 1 0 R /Pad (");
    assert_eq!(table, older);
    file.0.truncate(file.0.len() - b" >>\n".len());
    let newer = file.0.len();
    file.0.extend_from_slice(
        format!("xref\n0 0\ntrailer\n<< /Size 5 /Root 1 0 R /Prev {older} >>\n) >>\n").as_bytes(),
    );
    file.startxref(newer);
    let error = refused(
        &file.0,
        ErrorKind::Malformed,
        "bodies and xref sections overlap",
    );
    assert_eq!(error.offset, Some(older));
}

/// Garbage and `count` headers `N 0 obj` between the bodies and the table.
fn orphans(count: u32) -> Vec<u8> {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    file.0.extend_from_slice(b"junk\n");
    for k in 0..count {
        file.0
            .extend_from_slice(format!("{} 0 obj\n", 100 + k).as_bytes());
    }
    let xref = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(xref);
    file.0
}

#[test]
fn bodies_outside_sections_are_limited_and_reported_once_per_gap() {
    let limits = Limits {
        entries: 1_000,
        ..Limits::default()
    };
    let open_with = |pdf: Vec<u8>| File::open(Bytes::from(pdf), &limits);
    for count in [1, 1_000] {
        let file = open_with(orphans(count)).unwrap();
        // The bodies are above /Size with no entry: one `pdf.by_standard`.
        assert_eq!(codes(file.warnings()), ["pdf.gap", "pdf.by_standard"]);
        let text = &file.warnings()[0].text;
        assert!(text.contains(&format!("in them: {count},")), "{text}");
        assert_eq!(file.index().orphans.len(), count as usize);
    }
    let Err(error) = open_with(orphans(1_001)) else {
        panic!("a file beyond the limit of bodies outside the sections was accepted");
    };
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many bodies outside xref sections")
    );
}

#[test]
fn structural_warnings_carry_object_and_offset() {
    let case = synthetic()
        .into_iter()
        .find(|case| case.name == "xs_flate_truncated")
        .unwrap();
    let file = open(&case.bytes).unwrap();
    let revision = &file.index().revisions[0];
    let SectionKind::Stream(id) = revision.kind else {
        panic!("{:?}", revision.kind);
    };
    let warning = file
        .warnings()
        .iter()
        .find(|warning| warning.code == "pdf.flate_truncated")
        .unwrap();
    assert_eq!(warning.object, Some(id));
    // The offset is the start of the xref stream data: right after `stream` and the EOL.
    let data = warning.offset.unwrap();
    assert!(data > revision.offset);
    let before = &case.bytes[..data];
    assert!(before.ends_with(b"stream\n") || before.ends_with(b"stream\r\n"));
}

#[test]
fn extreme_limits_do_not_overflow() {
    let limits = Limits {
        entries: usize::MAX,
        ..Limits::default()
    };
    let pdf = stream_document("1.7", &[CATALOG.to_vec(), PAGES.to_vec()]);
    assert!(File::open(Bytes::from(pdf), &limits).is_ok());
}

/// The value `[[0 0 …×500 000] ×20]`: each array is within the `items` limit, but the whole value
/// is 10 000 000 items. `get` gives `Limit` with the object and the offset, the cache does not
/// hold it.
#[test]
fn a_value_of_many_large_arrays_is_a_limit() {
    let mut value = b"[".to_vec();
    for _ in 0..20 {
        value.push(b'[');
        value.extend(b"0 ".repeat(500_000));
        value.extend(b"] ");
    }
    value.push(b']');
    let pdf = flat(
        "1.7",
        &[
            (1, 0, CATALOG),
            (2, 0, PAGES),
            (3, 0, &page("4 0 R", "")),
            (4, 0, &paint(RED)),
            (5, 0, &value),
        ],
    );
    let file = open(&pdf).unwrap();
    let error = file.get(ObjId::new(5, 0)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error.message.contains("too many elements in a PDF value"),
        "{error}"
    );
    assert_eq!(error.object, Some(ObjId::new(5, 0)));
    let Some(Entry::Direct { span, .. }) = file.index().entries.get(&5) else {
        panic!("object 5 is not direct");
    };
    assert!(error.offset.is_some_and(|at| span.contains(&at)), "{error}");
    assert_eq!(file.cached_items(), 1);
}

/// A trailer with nested arrays of 2 000 000 items — `Limit` at `open`.
#[test]
fn a_trailer_beyond_value_items_is_a_limit() {
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let mut junk = String::from("/Junk [");
    for _ in 0..4 {
        junk.push('[');
        junk.push_str(&"0 ".repeat(500_000));
        junk.push_str("] ");
    }
    junk.push(']');
    let xref = file.table(&rows, &format!("/Size 5 /Root 1 0 R {junk}"));
    file.startxref(xref);
    let error = refused(
        &file.0,
        ErrorKind::Limit,
        "too many elements in a PDF value",
    );
    assert!(error.offset.is_some(), "{error}");
}

/// The open counter is shared: two trailers of 60 items each pass separately within the limit 100,
/// together — `Limit`.
#[test]
fn value_items_at_open_are_shared_by_all_trailers() {
    let limits = Limits {
        value_items: 100,
        ..Limits::default()
    };
    let junk = format!("/Junk [{}]", "0 ".repeat(55));
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, &format!("/Size 5 /Root 1 0 R {junk}"));
    let single = {
        let mut single = Builder(file.0.clone());
        single.startxref(first);
        single.0
    };
    File::open(Bytes::from(single), &limits).unwrap();
    let second = file.table(&rows, &format!("/Size 5 /Root 1 0 R /Prev {first} {junk}"));
    file.startxref(second);
    let error = File::open(Bytes::from(file.0), &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error.message.contains("too many elements in a PDF value"),
        "{error}"
    );
}

/// Five dictionaries of 1,100 pairs in a `/Filter` array push each other out of the cache, and 20
/// questions read each once; the unknown name behind them is found.
#[test]
fn heavy_values_of_a_filter_are_read_once() {
    let heavy = format!(
        "<< {} >>",
        (0..1100).map(|at| format!("/K{at} 0 ")).collect::<String>()
    );
    let stream = |last: &str| {
        let filter = format!("/Length 0 /Filter [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R {last}]");
        format!("<< {filter} >>\nstream\n\nendstream").into_bytes()
    };
    let (known, unknown) = (stream(""), stream("/Foo"));
    let mut objects = vec![
        (1, 0, CATALOG),
        (2, 0, PAGES),
        (3, 0, &known),
        (4, 0, &unknown),
    ];
    objects.extend((5..10).map(|number| (number, 0, heavy.as_bytes())));
    let limits = Limits {
        cache_items: 3000,
        ..Limits::default()
    };
    let file = File::open(Bytes::from(flat("1.7", &objects)), &limits).unwrap();
    let dict = |number| match &get(&file, number, 0).body {
        Body::Stream(stream) => stream.dict.clone(),
        body => panic!("no stream: {body:?}"),
    };
    let (known, unknown) = (dict(3), dict(4));
    let before = file.parse_count();
    for _ in 0..20 {
        assert_eq!(file.unreadable_filter(&known), None);
    }
    assert_eq!(file.parse_count() - before, 5);
    assert_eq!(file.unreadable_filter(&unknown).as_deref(), Some("/Foo"));
}
