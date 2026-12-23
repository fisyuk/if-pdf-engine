//! `I` advances 278, so `-27.8 Tc` at 100 pt puts the second `I` on the first: their overlap
//! shows whether the text object is a knockout group. Page 100 × 100 pt; `/A` is `ca 0.5 CA
//! 0.5`, `/N` is `TK false`, `/Y` is `TK true`.
//!
//!
//!

/// (name, content).
pub const T5: [(&str, &str); 5] = [
    ("t5_def", "/A gs BT /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET"),
    (
        "t5_out",
        "/A gs /N gs BT /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET",
    ),
    (
        "t5_in",
        "/A gs BT /N gs /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET",
    ),
    (
        "t5_after",
        "/A gs BT /N gs ET BT /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET",
    ),
    (
        "t5_mid",
        "/A gs BT /F 100 Tf -27.8 Tc 30 10 Td (I) Tj /N gs (I) Tj ET",
    ),
];

/// The PDF of a t5 scene by name.
pub fn scene(name: &str) -> Vec<u8> {
    let content = T5
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, c)| *c)
        .expect("t5 scene");
    pdf(content)
}

/// One page with the t5 resources and `content`.
pub fn pdf(content: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");
    let program = std::fs::read(&path).expect("Liberation Sans");
    let stream = |dict: String, data: &[u8]| {
        let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /Font << /F 5 0 R \
>> /ExtGState << /A 6 0 R /N 7 0 R /Y 8 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream(String::new(), content.as_bytes()),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans /Encoding /WinAnsiEncoding \
/FontDescriptor 9 0 R >>"
            .to_vec(),
        b"<< /ca 0.5 /CA 0.5 >>".to_vec(),
        b"<< /TK false >>".to_vec(),
        b"<< /TK true >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 /FontBBox [-543 -303 1301 \
980] /ItalicAngle 0 /Ascent 905 /Descent -212 /CapHeight 729 /StemV 80 /FontFile2 10 0 R >>"
            .to_vec(),
        stream(format!("/Length1 {}", program.len()), &program),
    ];
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}
