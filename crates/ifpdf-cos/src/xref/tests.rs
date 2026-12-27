//! Xref sections: a classic table by §7.5.4 and xref stream entries by §7.5.8.
use super::*;

fn stream_entries(
    data: &[u8],
    layout: &StreamLayout,
) -> Result<(BTreeMap<u32, Raw>, Vec<Warning>), Error> {
    let read = super::stream_entries(
        &Ledger::new(&Limits::default(), data.len()),
        0,
        data,
        layout,
    );
    read.map(|(entries, warnings)| (entries.into_iter().collect(), warnings))
}

fn read_row(table: &Table, number: u32) -> Option<&Raw> {
    let mut rows = table.entries.iter();
    rows.find_map(|(other, raw)| (*other == number).then_some(raw))
}

fn table(rows: &[&str], trailer: &str) -> Vec<u8> {
    let mut bytes = b"xref\n".to_vec();
    for row in rows {
        bytes.extend_from_slice(row.as_bytes());
    }
    bytes.extend_from_slice(format!("trailer\n{trailer}\nstartxref\n0\n%%EOF\n").as_bytes());
    bytes
}

fn read(bytes: &[u8]) -> Result<Table, Error> {
    read_table(bytes, 0, bytes.len(), &Limits::default(), &mut 400_000)
}

fn codes(table: &Table) -> Vec<&'static str> {
    table.warnings.iter().map(|warning| warning.code).collect()
}

#[test]
fn table_entries_are_exactly_twenty_bytes() {
    let bytes = table(
        &[
            "0 3\n",
            "0000000000 65535 f \n",
            "0000000017 00000 n\r\n",
            "0000000081 00002 n \r",
            "5 1\r\n",
            "0000000000 00001 f \n",
        ],
        "<< /Size 6 /Root 1 0 R >>",
    );
    let table = read(&bytes).unwrap();
    assert!(codes(&table).is_empty());
    assert_eq!(table.subsections, [(0, 3), (5, 1)]);
    assert_eq!(
        table.entries,
        [
            (0, Raw::Free { r#gen: 65535 }),
            (
                1,
                Raw::Direct {
                    offset: 17,
                    r#gen: 0
                }
            ),
            (
                2,
                Raw::Direct {
                    offset: 81,
                    r#gen: 2
                }
            ),
            (5, Raw::Free { r#gen: 1 }),
        ]
    );
    assert_eq!(table.trailer.get(b"Size"), Some(&Object::Int(6)));
    assert_eq!(&bytes[table.end - 2..table.end], b">>");
}

#[test]
fn malformed_rows_are_refused() {
    for rows in [
        // 19 bytes: an EOL of one LF (Ghostscript: 'xref entry not exactly 20 bytes').
        &["0 2\n", "0000000000 65535 f\n", "0000000017 00000 n\n"][..],
        &["0 1\n", "000000000 65535 f \n"],
        &["0 1\n", "0000000000 65535 x \n"],
        // A generation above 65535 in an in-use entry: the refusal stays.
        &["0 2\n", "0000000000 65535 f \n", "0000000017 65536 n \n"],
        &["0 1\n", "0000000000 65535 f\n\n"],
        &["0 2\n", "0000000000 65535 f \n"],
        &[
            "0 1\n",
            "0000000000 65535 f \n",
            "0 1\n",
            "0000000000 65535 f \n",
        ],
        &["0 1 2\n", "0000000000 65535 f \n"],
        &["0\n", "0000000000 65535 f \n"],
    ] {
        let error = read(&table(rows, "<< /Size 1 >>")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{rows:?}");
        assert!(
            error.message.contains("classic xref table"),
            "{rows:?}: {error}"
        );
    }
}

/// A free entry with a generation above 65535 (ISO 32000-1 §7.5.4: 'The maximum generation number
/// is 65,535', gs is silent — measurement Sh0.5): generation 65535 and a warning by the value from
/// the file — for object 0 the former `pdf.xref_free0`, for the others `pdf.xref_free_gen`. Was:
/// `0000000000 99999 f` — a refusal.
#[test]
fn free_generation_above_limit_is_clamped() {
    for row in ["0000000000 65536 f \n", "0000000000 99999 f \n"] {
        let read_back = read(&table(&["0 1\n", row], "<< /Size 1 >>")).unwrap();
        assert_eq!(codes(&read_back), ["pdf.xref_free0"], "{row}");
        assert_eq!(
            read_row(&read_back, 0),
            Some(&Raw::Free { r#gen: u16::MAX })
        );
    }
    let rows = ["0 2\n", "0000000000 65535 f \n", "0000000000 65536 f \n"];
    let read_back = read(&table(&rows, "<< /Size 2 >>")).unwrap();
    assert_eq!(codes(&read_back), ["pdf.xref_free_gen"]);
    assert_eq!(
        read_row(&read_back, 1),
        Some(&Raw::Free { r#gen: u16::MAX })
    );
    assert!(read_back.warnings[0].text.contains("65536"));
    // Exactly 65535 — without a warning.
    let rows = ["0 2\n", "0000000000 65535 f \n", "0000000000 65535 f \n"];
    assert!(codes(&read(&table(&rows, "<< /Size 2 >>")).unwrap()).is_empty());
}

/// An xref stream (§7.5.8): a free entry with a generation above 65535 — 65535 and
/// `pdf.xref_free_gen` for any number (and for 0); an in-use one — a refusal (R6).
#[test]
fn stream_free_generation_above_limit_is_clamped() {
    let layout = |width: usize| StreamLayout {
        widths: [1, 1, width],
        row: 2 + width,
        ranges: vec![(0, 2)],
        predictor: false,
    };
    let row = |kind: u8, field: u8, generation: u64, width: usize| {
        let mut out = vec![kind, field];
        out.extend_from_slice(&generation.to_be_bytes()[8 - width..]);
        out
    };
    for (gen0, gen1, width) in [
        (65536, 65535, 3),
        (65535, 65536, 3),
        (65535, 4_294_967_296, 5),
    ] {
        let data = [row(0, 0, gen0, width), row(0, 0, gen1, width)].concat();
        let (entries, warnings) = stream_entries(&data, &layout(width)).unwrap();
        assert_eq!(entries.get(&0), Some(&Raw::Free { r#gen: u16::MAX }));
        assert_eq!(entries.get(&1), Some(&Raw::Free { r#gen: u16::MAX }));
        let codes: Vec<_> = warnings.iter().map(|w| w.code).collect();
        assert_eq!(codes, ["pdf.xref_free_gen"], "{gen0} {gen1}");
    }
    let data = [row(0, 0, 65535, 3), row(1, 9, 65536, 3)].concat();
    assert!(stream_entries(&data, &layout(3)).is_err());
}

/// An xref stream `/Index` may reach above `/Size` (Table 15 is the caller's rule), but an object
/// number is a `u32`: a range that ends beyond it is refused, not truncated or overflowed.
#[test]
fn stream_index_beyond_u32_is_refused() {
    let int = |value: i64| Object::Int(value);
    let dict = Dict::from_pairs(vec![
        (Name::new("W"), Object::Array(vec![int(1), int(1), int(1)])),
        (
            Name::new("Index"),
            Object::Array(vec![int(i64::from(u32::MAX)), int(2)]),
        ),
    ])
    .unwrap();
    let Err(error) = stream_layout(&dict, 8, 100) else {
        panic!("/Index [4294967295 2] is read");
    };
    assert!(
        error
            .to_string()
            .contains("overlapping or invalid /Index ranges"),
        "{error}"
    );
}

#[test]
fn object_zero_and_zero_offsets() {
    // `n` for object 0 (`Bears.pdf`, Ghostscript: 'not a free entry') — case 3.
    let error = read(&table(&["0 1\n", "0000000000 65535 n \n"], "<< /Size 1 >>")).unwrap_err();
    assert!(error.message.contains("object 0"), "{error}");
    // Object 0 with generation 0 and an entry `n` at offset 0 — case 2.
    let read_back = read(&table(
        &["0 2\n", "0000000000 00000 f \n", "0000000000 00000 n \n"],
        "<< /Size 2 >>",
    ))
    .unwrap();
    assert_eq!(codes(&read_back), ["pdf.xref_free0", "pdf.xref_zero"]);
    assert_eq!(read_row(&read_back, 1), Some(&Raw::Zero { r#gen: 0 }));
    assert_eq!(read_back.warnings[1].offset, Some(29));
}

#[test]
fn trailer_is_parsed_whole() {
    let rows = ["0 1\n", "0000000000 65535 f \n"];
    let read_back = read(&table(&rows, "<< /Size 1 /Size 2 >>")).unwrap();
    assert_eq!(codes(&read_back), ["pdf.duplicate_key"]);
    assert_eq!(read_back.trailer.get(b"Size"), Some(&Object::Int(1)));
    for trailer in ["<< /Size 1e0 >>", "<< /Size 1", "[1]"] {
        let error = read(&table(&rows, trailer)).unwrap_err();
        assert!(error.message.contains("trailer"), "{trailer}: {error}");
    }
    let mut bytes = table(&rows, "");
    bytes.truncate(bytes.len() - 27);
    let error = read(&bytes).unwrap_err();
    assert!(error.message.contains("missing trailer"), "{error}");
}

#[test]
fn table_counts_are_limited() {
    let rows = ["0 2\n", "0000000000 65535 f \n", "0000000000 65535 f \n"];
    let bytes = table(&rows, "<< /Size 2 >>");
    let limits = Limits {
        entries: 1,
        ..Limits::default()
    };
    let error = read_table(&bytes, 0, bytes.len(), &limits, &mut 10).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    let error = read_table(&bytes, 0, bytes.len(), &Limits::default(), &mut 1).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
}

/// An object stream field of a type 2 entry that does not fit a `u32` (`/W [1 5 2]` allows 2^32 + 7)
/// names a stream above every `/Size`, not the stream of its low 32 bits.
#[test]
fn stream_object_stream_beyond_u32_is_not_truncated() {
    let layout = StreamLayout {
        widths: [1, 5, 2],
        row: 8,
        ranges: vec![(0, 2)],
        predictor: false,
    };
    let field: u64 = (1 << 32) + 7;
    let mut data = vec![0, 0, 0, 0, 0, 0, 0xff, 0xff, 2];
    data.extend_from_slice(&field.to_be_bytes()[3..]);
    data.extend_from_slice(&[0, 0]);
    let (entries, _) = stream_entries(&data, &layout).unwrap();
    assert!(
        !matches!(entries.get(&1), Some(Raw::Packed { stream: 7, .. })),
        "{:?}",
        entries.get(&1)
    );
}
