//! Writing a packet anew from its model, model edits and the guard of
//! losslessness.
use ifpdf_xmp::{
    Encoding, ErrorKind, Packet, Property, Value, XMP_BUDGET, XMP_DEPTH, empty, parse, property,
    within_model, write,
};

const DC: &str = "http://purl.org/dc/elements/1.1/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// A packet of `body` inside one `rdf:Description` (with the `dc`, `xmp` and `q`
/// namespaces).
fn packet(attributes: &str, body: &str) -> String {
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\">\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"{DC}\" xmlns:xmp=\"{XMP}\" \
         xmlns:q=\"http://example.org/q/\" {attributes}>{body}</rdf:Description>\
         </rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    )
}

/// Properties by namespace URI, name and value: prefix, form and byte ranges aside.
fn plain(properties: &[Property]) -> Vec<(String, String, Value)> {
    properties
        .iter()
        .map(|property| {
            (
                property.uri.clone(),
                property.name.clone(),
                plain_value(&property.value),
            )
        })
        .collect()
}

fn plain_value(value: &Value) -> Value {
    match value {
        Value::Struct(fields) => Value::Struct(
            fields
                .iter()
                .map(|field| property(&field.uri, "", &field.name, plain_value(&field.value)))
                .collect(),
        ),
        Value::Seq(items) => Value::Seq(items.iter().map(plain_value).collect()),
        Value::Bag(items) => Value::Bag(items.iter().map(plain_value).collect()),
        Value::Alt(items) => Value::Alt(
            items
                .iter()
                .map(|(lang, item)| (lang.clone(), plain_value(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Every form the model reads: attribute properties, text with markup characters and a
/// CR, `rdf:resource`, `Seq`, `Bag`, `Alt` with languages, structures (`parseType`,
/// nested `rdf:Description`, attribute fields), arrays of structures and of arrays, a
/// qualified value as a structure with `rdf:value`, a field in another namespace.
fn rich() -> String {
    packet(
        "xmp:CreatorTool=\"a &amp; b &lt; &quot;c&quot;\"",
        "<dc:format>application/pdf</dc:format>\
         <xmp:Text>1 &lt; 2 &amp;&amp; 3 &gt; 2&#xD;\nnext</xmp:Text>\
         <xmp:Empty></xmp:Empty>\
         <q:link rdf:resource=\"http://example.org/a?b=1&amp;c=2\"/>\
         <dc:creator><rdf:Seq><rdf:li>One</rdf:li><rdf:li>Two</rdf:li></rdf:Seq></dc:creator>\
         <dc:subject><rdf:Bag><rdf:li>x</rdf:li></rdf:Bag></dc:subject>\
         <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">T</rdf:li>\
         <rdf:li xml:lang=\"de\">Titel</rdf:li><rdf:li>no lang</rdf:li></rdf:Alt></dc:title>\
         <q:s rdf:parseType=\"Resource\"><q:a>1</q:a><dc:b>2</dc:b></q:s>\
         <q:d><rdf:Description q:f=\"3\"><q:g>4</q:g></rdf:Description></q:d>\
         <q:e q:h=\"5\" q:i=\"6\"/>\
         <q:list><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><q:a>7</q:a></rdf:li>\
         <rdf:li><rdf:Bag><rdf:li>8</rdf:li></rdf:Bag></rdf:li>\
         <rdf:li rdf:resource=\"urn:9\"/></rdf:Seq></q:list>\
         <q:v rdf:parseType=\"Resource\"><rdf:value>10</rdf:value><q:unit>mm</q:unit></q:v>\
         <q:value rdf:value=\"11\"/>\
         <q:none rdf:parseType=\"Resource\"/>",
    )
}

/// A packet within the model: the written packet holds every input property with its
/// value, in UTF-8; writing its own model again gives the same bytes.
#[test]
fn written_packet_holds_every_property() {
    let input = rich();
    let model = within_model(input.as_bytes()).expect("within the model");
    assert_eq!(model.properties().len(), 15);
    let written = write(&model).expect("written");
    let back = parse(&written).expect("parses");
    assert_eq!(back.encoding(), Encoding::Utf8);
    assert_eq!(plain(back.properties()), plain(model.properties()));
    assert!(
        written.starts_with(
            "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>".as_bytes()
        )
    );
    assert!(written.ends_with(b"<?xpacket end=\"w\"?>"));
    let header = back.header().expect("header");
    assert_eq!(
        (header.bytes.as_ref(), header.encoding.as_ref()),
        (None, None)
    );
    assert_eq!(write(&model).expect("again"), written);
    assert_eq!(
        write(&within_model(&written).expect("within")).expect("third"),
        written
    );
}

/// A UTF-16 packet that parses is within the model and is written in UTF-8.
#[test]
fn utf16_packet_is_written_in_utf8() {
    let text = packet(
        "",
        "<dc:format>application/pdf</dc:format><xmp:A>ä€</xmp:A>",
    );
    let mut bytes = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    let model = within_model(&bytes).expect("within the model");
    assert_eq!(model.encoding(), Encoding::Utf16Be);
    let written = write(&model).expect("written");
    let back = parse(&written).expect("parses");
    assert_eq!(back.encoding(), Encoding::Utf8);
    assert_eq!(plain(back.properties()), plain(model.properties()));
}

/// One prefix bound to two URIs in two descriptions: both namespaces keep their
/// properties.
#[test]
fn clashing_prefixes_keep_their_namespaces() {
    let input = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\">\
         <rdf:Description rdf:about=\"\" xmlns:a=\"urn:one/\"><a:p>1</a:p></rdf:Description>\
         <rdf:Description rdf:about=\"\" xmlns:a=\"urn:two/\"><a:p>2</a:p></rdf:Description>\
         <rdf:Description rdf:about=\"\" xmlns=\"urn:three/\"><p>3</p></rdf:Description>\
         </rdf:RDF></x:xmpmeta>"
    );
    let model = within_model(input.as_bytes()).expect("within the model");
    let back = parse(&write(&model).expect("written")).expect("parses");
    assert_eq!(plain(back.properties()), plain(model.properties()));
    let uris: Vec<&str> = back.properties().iter().map(|p| p.uri.as_str()).collect();
    assert_eq!(uris, ["urn:one/", "urn:two/", "urn:three/"]);
}

/// Edits: the re-parse gives the model's properties plus the edits; adding a property
/// that is there is `Unsupported`.
#[test]
fn edits_are_what_the_rewrite_gives() {
    let mut model = within_model(rich().as_bytes()).expect("within the model");
    let before = plain(model.properties());
    model.declare("pdfaid", PDFAID).expect("declared");
    model
        .add(property(PDFAID, "pdfaid", "part", Value::Text("2".into())))
        .expect("added");
    model
        .add(property(
            PDFAID,
            "pdfaid",
            "conformance",
            Value::Text("B".into()),
        ))
        .expect("added");
    let again = model
        .add(property(PDFAID, "other", "part", Value::Text("3".into())))
        .expect_err("a repeat");
    assert_eq!(again.kind, ErrorKind::Unsupported);
    model
        .replace(DC, "format", Value::Text("application/x".into()))
        .expect("replaced");
    assert_eq!(
        model
            .replace(DC, "nothing", Value::Text(String::new()))
            .expect_err("absent")
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(model.remove_property(XMP, "Empty"), 1);
    assert_eq!(model.remove_property(XMP, "Empty"), 0);
    let written = write(&model).expect("written");
    let text = String::from_utf8(written.clone()).expect("UTF-8");
    assert!(text.contains("xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\""));
    let back = parse(&written).expect("parses");
    let mut expected = before;
    expected.retain(|(uri, name, _)| !(uri == XMP && name == "Empty"));
    for (uri, name, value) in &mut expected {
        if uri == DC && name == "format" {
            *value = Value::Text("application/x".into());
        }
    }
    expected.push((PDFAID.into(), "part".into(), Value::Text("2".into())));
    expected.push((PDFAID.into(), "conformance".into(), Value::Text("B".into())));
    assert_eq!(plain(back.properties()), expected);
    assert_eq!(
        model.declare("pdfaid", DC).expect_err("bound").kind,
        ErrorKind::Unsupported
    );
}

/// A file without a packet: a new model from nothing.
#[test]
fn empty_model_takes_new_properties() {
    let mut model: Packet = empty();
    model
        .add(property(
            DC,
            "dc",
            "title",
            Value::Alt(vec![(Some("x-default".into()), Value::Text("T".into()))]),
        ))
        .expect("added");
    let back = parse(&write(&model).expect("written")).expect("parses");
    assert_eq!(plain(back.properties()), plain(model.properties()));
    let none = parse(&write(&empty()).expect("empty")).expect("parses");
    assert!(none.properties().is_empty());
}

/// Packets outside the model: qualifiers it drops and a value cut at [`XMP_DEPTH`].
#[test]
fn packets_outside_the_model_are_refused() {
    for body in [
        // `xml:lang` qualifier of a simple value.
        "<dc:source xml:lang=\"en\">s</dc:source>",
        // Qualifiers beside `rdf:value` and beside `rdf:resource`.
        "<q:v rdf:value=\"1\" q:unit=\"mm\"/>",
        "<q:r rdf:resource=\"urn:x\" q:k=\"1\"/>",
        // Text beside elements; text beside `rdf:resource`.
        "<q:m>text<q:a>1</q:a></q:m>",
        "<q:r rdf:resource=\"urn:x\">text</q:r>",
        // A typed node and an attribute on an array.
        "<q:t><rdf:Seq q:k=\"1\"><rdf:li>1</rdf:li></rdf:Seq></q:t>",
        "<q:l><rdf:Bag><rdf:li xml:lang=\"en\">1</rdf:li></rdf:Bag></q:l>",
        "<q:p rdf:parseType=\"Literal\"><b>1</b></q:p>",
    ] {
        let error = within_model(packet("", body).as_bytes()).expect_err(body);
        assert_eq!(error.kind, ErrorKind::Unsupported, "{body}");
        // The same packet parses: the model just does not hold all of it.
        assert!(parse(packet("", body).as_bytes()).is_ok(), "{body}");
    }
    let typed = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:q=\"urn:q/\">\
         <q:Thing rdf:about=\"\"><q:a>1</q:a></q:Thing></rdf:RDF></x:xmpmeta>"
    );
    assert_eq!(
        within_model(typed.as_bytes()).expect_err("typed").kind,
        ErrorKind::Unsupported
    );
    let deep = XMP_DEPTH + 2;
    let body = format!(
        "{}1{}",
        "<q:s rdf:parseType=\"Resource\">".repeat(deep),
        "</q:s>".repeat(deep)
    );
    let input = packet("", &body);
    let cut = parse(input.as_bytes()).expect("parses");
    assert!(cut.truncated());
    assert_eq!(write(&cut).expect_err("cut").kind, ErrorKind::Unsupported);
    assert_eq!(
        within_model(input.as_bytes()).expect_err("cut").kind,
        ErrorKind::Unsupported
    );
}

/// A property with no namespace, or a value XML cannot hold, cannot be written: the
/// re-parse guard refuses it.
#[test]
fn property_without_namespace_is_refused() {
    let mut model = empty();
    model
        .add(property(DC, "dc", "control", Value::Text("\u{1}".into())))
        .expect("added");
    assert_eq!(
        write(&model).expect_err("control").kind,
        ErrorKind::Unsupported
    );
    let mut model = empty();
    model
        .add(property("", "", "bare", Value::Text("1".into())))
        .expect("added");
    assert_eq!(
        write(&model).expect_err("bare").kind,
        ErrorKind::Unsupported
    );
    let mut model = empty();
    model
        .add(property(RDF, "rdf", "value", Value::Text("1".into())))
        .expect("added");
    let back = parse(&write(&model).expect("written")).expect("parses");
    assert_eq!(plain(back.properties()), plain(model.properties()));
}

/// An element with both `rdf:parseType` and the bare `parseType` is refused in either
/// order (the guard and the model could walk it differently); with one spelling the guard
/// holds it as the model does, as a structure.
#[test]
fn both_parse_type_spellings_are_refused() {
    for attributes in [
        "rdf:parseType=\"Resource\" parseType=\"Literal\"",
        "parseType=\"Literal\" rdf:parseType=\"Resource\"",
        "parseType=\"Resource\" rdf:parseType=\"Resource\"",
    ] {
        let body = format!("<q:s {attributes}><q:a>1</q:a></q:s>");
        let error = within_model(packet("", &body).as_bytes()).expect_err(&body);
        assert_eq!(error.kind, ErrorKind::Unsupported, "{body}");
    }
    for attributes in ["rdf:parseType=\"Resource\"", "parseType=\"Resource\""] {
        let body = format!("<q:s {attributes}><q:a>1</q:a></q:s>");
        let held = within_model(packet("", &body).as_bytes()).expect("held");
        let parsed = parse(packet("", &body).as_bytes()).expect("parses");
        assert_eq!(plain(held.properties()), plain(parsed.properties()));
        assert!(matches!(held.properties()[0].value, Value::Struct(_)));
    }
}

/// A structure nested `depth` levels around one text field.
fn nested(depth: usize) -> Packet {
    let q = "http://example.org/q/";
    let mut value = Value::Text("1".into());
    for _ in 0..depth {
        value = Value::Struct(vec![property(q, "q", "s", value)]);
    }
    let mut model = empty();
    model.add(property(q, "q", "s", value)).expect("added");
    model
}

/// The written packet grows linearly with nesting: past the indentation clamp each level
/// adds the same bytes, at 100 levels as at 200.
#[test]
fn nesting_grows_the_packet_linearly() {
    let len = |depth| write(&nested(depth)).expect("written").len();
    let step = len(101) - len(100);
    assert_eq!(len(201) - len(200), step);
}

/// A packet whose writing passes [`XMP_BUDGET`] is `Limit`, before the re-parse; the same
/// packet with half the text is written.
#[test]
fn written_packet_over_the_budget_is_a_limit() {
    let model = |count: usize| {
        let mut model = empty();
        model
            .add(property(DC, "dc", "source", Value::Text("&".repeat(count))))
            .expect("added");
        model
    };
    // `&` is written as `&amp;`: 5 bytes each, 1.25 times the budget.
    let over = write(&model(XMP_BUDGET / 4)).expect_err("over");
    assert_eq!(over.kind, ErrorKind::Limit);
    assert!(write(&model(XMP_BUDGET / 8)).is_ok());
}

/// The prefix asked for is the one the writer gives, also after another prefix of the namespace. A
/// binding of it to another namespace leaves where nothing needs it; where that one is in use under
/// this prefix alone the packet stays as it was. Catches a claim written under a foreign prefix,
/// and a prefix found right at its first binding alone.
#[test]
fn a_declared_prefix_is_the_one_written() {
    const OTHER: &str = "http://example.org/other/";
    let written =
        |model: &Packet| String::from_utf8(write(model).expect("written")).expect("UTF-8");
    let model = |attributes: &str, body: &str| {
        within_model(packet(attributes, body).as_bytes()).expect("within the model")
    };

    let mut second = model(&format!("xmlns:id=\"{PDFAID}\""), "<id:part>2</id:part>");
    second.declare("pdfaid", PDFAID).expect("declared");
    let text = written(&second);
    assert!(
        text.contains("pdfaid:part") && !text.contains("id:part>2</id:"),
        "{text}"
    );

    let mut unused = model(&format!("xmlns:pdfaid=\"{OTHER}\""), "");
    unused.declare("pdfaid", PDFAID).expect("declared");
    let claim = property(PDFAID, "pdfaid", "part", Value::Text("2".into()));
    unused.add(claim).expect("added");
    let text = written(&unused);
    assert!(
        text.contains("pdfaid:part") && !text.contains(OTHER),
        "{text}"
    );

    let mut later = model(
        &format!("xmlns:pdfaid=\"{PDFAID}\""),
        &format!(
            "<dc:format>a</dc:format></rdf:Description><rdf:Description rdf:about=\"\" \
                  xmlns:pdfaid=\"{OTHER}\"><pdfaid:thing>1</pdfaid:thing>"
        ),
    );
    let before = written(&later);
    let refused = later.declare("pdfaid", PDFAID).expect_err("in use");
    assert_eq!(refused.kind, ErrorKind::Unsupported);
    assert_eq!(written(&later), before);
}
