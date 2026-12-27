//! The RDF shape (ISO 16684-1:2012, §7.4–7.9): own packets of the shapes of the examples of the
//! standard have no violations; each violation is exactly its own and in its own place; UTF-32 and
//! DTD are an engine limit (`Unsupported`), not `Malformed`; the model is the same as that of
//! `parse`.
use ifpdf_xmp::{ErrorKind, Fault, RDF, XMP_ATTRS, XMP_DEPTH, parse, shape};

const NS: &str = "http://ns.example/a/";

/// A packet: the wrapper `x:xmpmeta`, `rdf:RDF` with the content `inner`.
fn wrap(inner: &str) -> String {
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:a=\"{NS}\">\
         {inner}</rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    )
}

/// A top `rdf:Description` with `rdf:about="…"` and a body.
fn description(about: &str, body: &str) -> String {
    format!("<rdf:Description rdf:about=\"{about}\">{body}</rdf:Description>")
}

/// Packets of the shapes of §7.4–7.9: a simple value as an element and as an attribute, a URI, a
/// structure of three kinds, arrays of three kinds, qualifiers, several top `rdf:Description`
/// elements, comments and instructions next to them, an empty `rdf:RDF`.
fn forms() -> Vec<String> {
    let bodies = [
        "<a:p>v</a:p>",
        "<a:p rdf:resource=\"http://x/\"/>",
        "<a:p rdf:parseType=\"Resource\"><a:f>1</a:f></a:p>",
        "<a:p><rdf:Description><a:f>1</a:f></rdf:Description></a:p>",
        "<a:p a:f=\"1\"/>",
        "<a:p><rdf:Seq><rdf:li>1</rdf:li><rdf:li>2</rdf:li></rdf:Seq></a:p>",
        "<a:p><rdf:Bag><rdf:li>1</rdf:li></rdf:Bag></a:p>",
        "<a:p><rdf:Alt><rdf:li xml:lang=\"x-default\">d</rdf:li></rdf:Alt></a:p>",
        "<a:p><rdf:Description><rdf:value>v</rdf:value><a:q>1</a:q></rdf:Description></a:p>",
        "<a:p rdf:value=\"v\" a:q=\"1\"/>",
    ];
    let mut out: Vec<String> = bodies
        .iter()
        .map(|body| wrap(&format!("\n {}\n", description("", body))))
        .collect();
    out.push(wrap(
        "<rdf:Description rdf:about=\"\" a:p=\"v\" a:q=\"w\"/>",
    ));
    out.push(wrap(&format!(
        "<!-- c --><?pi x?>{}\n{}",
        description("uuid:1", "<a:p>1</a:p>"),
        description("uuid:1", "<a:q>2</a:q>")
    )));
    out.push(wrap(""));
    out
}

#[test]
fn forms_of_the_standard_have_no_violations() {
    for text in forms() {
        let shape = shape(text.as_bytes()).unwrap();
        assert_eq!(shape.violations, vec![], "{text}");
    }
}

#[test]
fn packet_equals_parse() {
    let deep = XMP_DEPTH + 5;
    let mut inputs: Vec<Vec<u8>> = forms().into_iter().map(String::into_bytes).collect();
    inputs.push(
        wrap(&description(
            "",
            &format!("{}x{}", "<a:p>".repeat(deep), "</a:p>".repeat(deep)),
        ))
        .into_bytes(),
    );
    inputs.push(wrap(&format!("<a:x/>{}", description("uuid:1", "<a:p>1</a:p>"))).into_bytes());
    // The mark of UTF-8, UTF-16 BE and LE.
    let text = wrap(&description("", "<a:p>ж</a:p>"));
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(text.as_bytes());
    inputs.push(bom);
    for big in [true, false] {
        let mut bytes = if big {
            vec![0xFE, 0xFF]
        } else {
            vec![0xFF, 0xFE]
        };
        for unit in text.encode_utf16() {
            let pair = if big {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            };
            bytes.extend_from_slice(&pair);
        }
        inputs.push(bytes);
    }
    for bytes in inputs {
        assert_eq!(shape(&bytes).unwrap().packet, parse(&bytes).unwrap());
    }
    // The refusals are the same kinds as those of `parse`.
    let wide: String = (0..=XMP_ATTRS).map(|i| format!(" a{i}=\"\"")).collect();
    let refused: [Vec<u8>; 3] = [
        format!("<r{wide}/>").into_bytes(),
        "<r>".repeat(1 << 21).into_bytes(),
        b"<r>\xFF</r>".to_vec(),
    ];
    for bytes in refused {
        assert_eq!(
            shape(&bytes).unwrap_err().kind,
            parse(&bytes).unwrap_err().kind
        );
    }
}

#[test]
fn each_violation_is_its_own() {
    let ok = description("", "<a:p>1</a:p>");
    let typed = "<a:Thing rdf:about=\"\"><a:p>1</a:p></a:Thing>";
    let li = "<rdf:li>1</rdf:li>";
    let cases: Vec<(String, Fault, &str)> = vec![
        (
            wrap(&ok).replace(
                "</x:xmpmeta>",
                &format!("<rdf:RDF xmlns:rdf=\"{RDF}\"/></x:xmpmeta>"),
            ),
            Fault::RdfCount,
            "<rdf:RDF xmlns:rdf=",
        ),
        (wrap(&format!("{ok}{typed}")), Fault::TypedNode, typed),
        (wrap(&format!("{ok}{li}")), Fault::TypedNode, li),
        (wrap(&format!("{ok}stray")), Fault::Text, "stray"),
        (
            wrap(&description("", "<a:p>1</a:p>word")),
            Fault::Text,
            "word",
        ),
        (
            wrap(&format!(
                "{}{}",
                description("uuid:1", "<a:p>1</a:p>"),
                description("uuid:2", "<a:q>1</a:q>")
            )),
            Fault::About,
            "<rdf:Description rdf:about=\"uuid:2\"",
        ),
        // A repeat is by the namespace URI, across the descriptions, whatever the form and the value;
        // a field counts within its own structure.
        (
            wrap(&format!(
                "{ok}<rdf:Description rdf:about=\"\" xmlns:b=\"http://ns.example/a/\" b:p=\"2\"/>"
            )),
            Fault::Repeated,
            " b:p=",
        ),
        (
            wrap(&description(
                "",
                "<a:s><rdf:Bag><rdf:li rdf:parseType=\"Resource\"><a:p>1</a:p></rdf:li>\
                 <rdf:li rdf:parseType=\"Resource\"><a:p>1</a:p><a:p >1</a:p></rdf:li></rdf:Bag></a:s>",
            )),
            Fault::Repeated,
            "<a:p >",
        ),
    ];
    for (text, fault, at) in cases {
        let found = shape(text.as_bytes()).unwrap().with_repeats().violations;
        assert_eq!(found.len(), 1, "{text}: {found:?}");
        assert_eq!(found[0].fault, fault, "{text}");
        assert!(
            text[found[0].at.clone()].starts_with(at),
            "{text}: {:?}",
            &text[found[0].at.clone()]
        );
    }
    // Stopped, the walk of the names adds none.
    let twice = wrap(&description("", "<a:p>1</a:p><a:p>1</a:p>"));
    let stopped = |stop| {
        let shape = shape(twice.as_bytes()).unwrap();
        shape.with_repeats_until(&|| stop).violations.len()
    };
    assert_eq!((stopped(false), stopped(true)), (1, 0));
    // No `rdf:RDF` is also not exactly one.
    let none = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>";
    let found = shape(none.as_bytes()).unwrap().violations;
    assert_eq!(
        found.iter().map(|v| v.fault).collect::<Vec<_>>(),
        [Fault::RdfCount]
    );
    // An empty and a missing `rdf:about` next to a non-empty one are tolerated (§7.4).
    let mixed = wrap(&format!(
        "{}{}<rdf:Description><a:r>1</a:r></rdf:Description>",
        description("uuid:1", "<a:p>1</a:p>"),
        description("", "<a:q>1</a:q>")
    ));
    assert_eq!(shape(mixed.as_bytes()).unwrap().violations, vec![]);
}

#[test]
fn place_is_in_input_bytes_for_utf16() {
    let text = wrap(&format!("ж{}", description("", "<a:p>1</a:p>")));
    let mut bytes = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    let found = shape(&bytes).unwrap().violations;
    assert_eq!(found.len(), 1);
    let units: Vec<u16> = bytes[found[0].at.clone()]
        .chunks(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    assert_eq!(String::from_utf16(&units).unwrap(), "ж");
}

#[test]
fn utf32_and_dtd_are_engine_limits() {
    let dtd = format!("<!DOCTYPE r>{}", wrap(&description("", "<a:p>1</a:p>")));
    for bytes in [
        vec![0xFF, 0xFE, 0, 0, b'<', 0, 0, 0],
        vec![0, 0, 0xFE, 0xFF, 0, 0, 0, b'<'],
        dtd.into_bytes(),
    ] {
        assert_eq!(shape(&bytes).unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(parse(&bytes).unwrap_err().kind, ErrorKind::Malformed);
    }
}

/// UTF-16 and UTF-32 without a mark (ISO 16684-1, 7.1: the mark is a 'should') are an engine limit;
/// the same packet with a UTF-16 mark is read.
#[test]
fn unmarked_utf16_and_utf32_are_engine_limits() {
    let text = wrap(&description("", "<a:p>1</a:p>"));
    let units: Vec<u16> = text.encode_utf16().collect();
    let le: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    let be: Vec<u8> = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
    let wide = |big: bool| -> Vec<u8> {
        text.chars()
            .flat_map(|symbol| {
                let code = u32::from(symbol);
                if big {
                    code.to_be_bytes()
                } else {
                    code.to_le_bytes()
                }
            })
            .collect()
    };
    for bytes in [le.clone(), be.clone(), wide(false), wide(true)] {
        assert_eq!(shape(&bytes).unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(parse(&bytes).unwrap_err().kind, ErrorKind::Malformed);
    }
    let marked: Vec<u8> = [0xFF, 0xFE].into_iter().chain(le).collect();
    assert!(shape(&marked).unwrap().violations.is_empty());
}
