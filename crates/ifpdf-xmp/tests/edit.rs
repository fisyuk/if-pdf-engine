//! In-place edit: the output = the input with only the bytes of `span` (`whole`) replaced
//! (removed); a repeated parse gives the new value, the other properties the same values. UTF-8
//! packets (with a mark and without), UTF-16BE, UTF-16LE.
use ifpdf_xmp::{
    ErrorKind, Form, Packet, Property, Value, edit, insert, parse, property, remove, set_text,
};

const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const DC: &str = "http://purl.org/dc/elements/1.1/";

/// A packet with a wrapper and padding: the attribute property `pdf:Trapped`, the elements
/// `xmp:ModifyDate`, `xmp:CreateDate` (non-ASCII next to it: a check of UTF-16 offsets), the array
/// `dc:title`, the empty element `xmp:Label`.
fn packet_text() -> String {
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" xmlns:pdf=\"{PDF}\" xmlns:xmp=\"{XMP}\" xmlns:dc=\"{DC}\"\n   pdf:Trapped='False' pdf:Producer=\"Ж𝄞 writer\">\n\
         <xmp:ModifyDate>2020-01-02T03:04:05+01:00</xmp:ModifyDate>\n\
         <xmp:CreateDate><!--c-->2019-12-31T23:59:59Z</xmp:CreateDate>\n\
         <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Заголовок 𝄞</rdf:li></rdf:Alt></dc:title>\n\
         <xmp:Label/>\n\
         </rdf:Description></rdf:RDF></x:xmpmeta>\n{}\n<?xpacket end=\"w\"?>",
        " ".repeat(100)
    )
}

#[derive(Clone, Copy, Debug)]
enum Enc {
    Utf8,
    Utf8Bom,
    Be,
    Le,
}

const ENCODINGS: [Enc; 4] = [Enc::Utf8, Enc::Utf8Bom, Enc::Be, Enc::Le];

fn encode(text: &str, enc: Enc) -> Vec<u8> {
    match enc {
        Enc::Utf8 => text.as_bytes().to_vec(),
        Enc::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Enc::Be => [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect(),
        Enc::Le => [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
    }
}

/// The bytes of the input in the encoding `enc`, as text.
fn decode(bytes: &[u8], enc: Enc) -> String {
    match enc {
        Enc::Utf8 | Enc::Utf8Bom => String::from_utf8(bytes.to_vec()).unwrap(),
        Enc::Be | Enc::Le => {
            let units: Vec<u16> = bytes
                .chunks(2)
                .map(|pair| match enc {
                    Enc::Be => u16::from_be_bytes([pair[0], pair[1]]),
                    _ => u16::from_le_bytes([pair[0], pair[1]]),
                })
                .collect();
            String::from_utf16(&units).unwrap()
        }
    }
}

fn get<'a>(packet: &'a Packet, uri: &str, name: &str) -> &'a Property {
    packet.get(uri, name).unwrap_or_else(|| panic!("{name}"))
}

/// The values of all top properties except (`uri`, `name`).
fn others(packet: &Packet, uri: &str, name: &str) -> Vec<(String, String, Value)> {
    packet
        .properties()
        .iter()
        .filter(|p| !(p.uri == uri && p.name == name))
        .map(|p| (p.uri.clone(), p.name.clone(), p.value.clone()))
        .collect()
}

/// The output differs from the input only at `range`: the head and the tail are the same bytes.
fn only_changed(before: &[u8], after: &[u8], range: &std::ops::Range<usize>) {
    assert_eq!(after[..range.start], before[..range.start], "head");
    let tail = before.len() - range.end;
    assert!(after.len() >= range.start + tail);
    assert_eq!(after[after.len() - tail..], before[range.end..], "tail");
}

#[test]
fn span_is_value_text_in_every_encoding() {
    for enc in ENCODINGS {
        let bytes = encode(&packet_text(), enc);
        let packet = parse(&bytes).unwrap();
        let trapped = get(&packet, PDF, "Trapped");
        assert_eq!(trapped.form, Form::Attribute);
        assert_eq!(trapped.prefix, "pdf");
        assert_eq!(
            decode(&bytes[trapped.span.clone()], enc),
            "False",
            "{enc:?}"
        );
        assert_eq!(
            decode(&bytes[trapped.whole.clone()], enc),
            "\n   pdf:Trapped='False'",
            "{enc:?}"
        );
        let producer = get(&packet, PDF, "Producer");
        assert_eq!(decode(&bytes[producer.span.clone()], enc), "Ж𝄞 writer");
        let modify = get(&packet, XMP, "ModifyDate");
        assert_eq!(modify.form, Form::Element);
        assert_eq!(
            decode(&bytes[modify.span.clone()], enc),
            "2020-01-02T03:04:05+01:00"
        );
        assert_eq!(
            decode(&bytes[modify.whole.clone()], enc),
            "<xmp:ModifyDate>2020-01-02T03:04:05+01:00</xmp:ModifyDate>"
        );
        let create = get(&packet, XMP, "CreateDate");
        assert_eq!(create.value, Value::Text("2019-12-31T23:59:59Z".into()));
        assert_eq!(
            decode(&bytes[create.span.clone()], enc),
            "<!--c-->2019-12-31T23:59:59Z"
        );
        let label = get(&packet, XMP, "Label");
        assert!(label.span.is_empty());
        assert_eq!(decode(&bytes[label.whole.clone()], enc), "<xmp:Label/>");
    }
}

#[test]
fn set_text_changes_only_span() {
    let new = "a<b&c>\"d'\te";
    for enc in ENCODINGS {
        let bytes = encode(&packet_text(), enc);
        let packet = parse(&bytes).unwrap();
        for (uri, name) in [(PDF, "Trapped"), (XMP, "ModifyDate"), (PDF, "Producer")] {
            let property = get(&packet, uri, name);
            let out = set_text(&bytes, &packet, property, new).unwrap();
            only_changed(&bytes, &out, &property.span);
            let middle = &out[property.span.start..out.len() - (bytes.len() - property.span.end)];
            let middle = decode(middle, enc);
            assert!(!middle.contains('<'), "{enc:?} {name}: {middle}");
            let again = parse(&out).unwrap();
            assert_eq!(
                get(&again, uri, name).value,
                Value::Text(new.into()),
                "{enc:?} {name}"
            );
            assert_eq!(others(&again, uri, name), others(&packet, uri, name));
            assert_eq!(again.header(), packet.header());
        }
    }
}

#[test]
fn remove_drops_only_whole() {
    for enc in ENCODINGS {
        let bytes = encode(&packet_text(), enc);
        let packet = parse(&bytes).unwrap();
        for (uri, name) in [
            (PDF, "Trapped"),
            (PDF, "Producer"),
            (XMP, "ModifyDate"),
            (DC, "title"),
            (XMP, "Label"),
        ] {
            let property = get(&packet, uri, name);
            let out = remove(&bytes, &packet, property).unwrap();
            assert_eq!(
                out,
                [&bytes[..property.whole.start], &bytes[property.whole.end..]].concat()
            );
            let again = parse(&out).unwrap();
            assert!(again.get(uri, name).is_none(), "{enc:?} {name}");
            assert_eq!(others(&again, uri, name), others(&packet, uri, name));
        }
    }
}

#[test]
fn set_text_refuses_non_text_and_empty_tag() {
    let bytes = encode(&packet_text(), Enc::Utf8);
    let packet = parse(&bytes).unwrap();
    let title = get(&packet, DC, "title");
    assert!(matches!(title.value, Value::Alt(_)));
    let error = set_text(&bytes, &packet, title, "x").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    let label = get(&packet, XMP, "Label");
    assert_eq!(label.value, Value::Text(String::new()));
    let error = set_text(&bytes, &packet, label, "x").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    let error = set_text(&bytes, &packet, get(&packet, PDF, "Trapped"), "\u{1}").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    // A property not from these bytes: a place outside the input.
    let short = &bytes[..10];
    let error = set_text(short, &packet, get(&packet, XMP, "ModifyDate"), "x").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    let error = remove(short, &packet, get(&packet, XMP, "ModifyDate")).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
}

/// The insertion stands before the last of two end tags of `rdf:RDF`, with the `rdf:about` of the
/// packet, and every byte of the input stays. Catches an offset of the text taken for one of UTF-16
/// bytes, the first `rdf:RDF` taken, the subject lost (a second subject in one packet).
///
#[test]
fn insert_before_the_last_rdf_end() {
    let rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    // The second `rdf:RDF` has another prefix for RDF: the insertion declares its own.
    let head = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{rdf}\">\
         <rdf:Description rdf:about=\"uuid:Ж&amp;1\" xmlns:xmp=\"{XMP}\" xmp:Label=\"𝄞\"/></rdf:RDF>\
         <r:RDF xmlns:r=\"{rdf}\"><r:Description r:about=\"uuid:Ж&amp;1\" xmlns:pdf=\"{PDF}\">\
         <pdf:Trapped>True</pdf:Trapped></r:Description>"
    );
    let tail = "</r:RDF></x:xmpmeta>\n     <?xpacket end='w'?>";
    let before = [encode(&head, Enc::Be), encode(tail, Enc::Be)[2..].to_vec()].concat();
    let packet = parse(&before).unwrap();
    let title = Value::Alt(vec![(
        Some("x-default".to_owned()),
        Value::Text("Ж <&> 𝄞".to_owned()),
    )]);
    let new = [property(DC, "dc", "title", title.clone())];
    let after = insert(&before, &packet, &new).unwrap();
    let at = encode(&head, Enc::Be).len();
    only_changed(&before, &after, &(at..at));
    let back = parse(&after).unwrap();
    assert_eq!(get(&back, DC, "title").value, title);
    assert_eq!(others(&back, DC, "title"), others(&packet, DC, "title"));
    assert!(decode(&after[at..], Enc::Be).contains("rdf:about=\"uuid:Ж&amp;1\""));
}

/// An `rdf:RDF` inside another one. Catches an insertion before a property of the outer one, whose
/// place would then be wrong, and two edits that write into each other.
#[test]
fn rdf_inside_rdf() {
    let rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    let inner =
        "<rdf:RDF><rdf:Description><pdf:Trapped>True</pdf:Trapped></rdf:Description></rdf:RDF>";
    let packet_with = |inside: &str| {
        format!(
            "<rdf:RDF xmlns:rdf=\"{rdf}\" xmlns:xmp=\"{XMP}\" xmlns:pdf=\"{PDF}\">{inside}\
             <rdf:Description><xmp:Label>Later</xmp:Label></rdf:Description></rdf:RDF>"
        )
    };
    let title = [property(DC, "dc", "title", Value::Text("T".to_owned()))];

    let before = packet_with(inner);
    let packet = parse(before.as_bytes()).unwrap();
    let label = get(&packet, XMP, "Label");
    let after = edit(before.as_bytes(), &packet, &[(label, Some("New"))], &title).unwrap();
    let after = String::from_utf8(after).unwrap();
    let head = before.strip_suffix("</rdf:RDF>").unwrap();
    assert!(after.starts_with(&head.replace("Later", "New")), "{after}");
    assert_eq!(
        get(&parse(after.as_bytes()).unwrap(), DC, "title").value,
        title[0].value
    );

    let before = packet_with(&format!(
        "<rdf:Description><xmp:Thumbnails>{inner}</xmp:Thumbnails></rdf:Description>"
    ));
    let packet = parse(before.as_bytes()).unwrap();
    let both = [
        get(&packet, XMP, "Thumbnails"),
        get(&packet, PDF, "Trapped"),
    ]
    .map(|p| (p, None));
    let error = edit(before.as_bytes(), &packet, &both, &[]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
}
