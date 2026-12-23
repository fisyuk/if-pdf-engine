//! The test synthetics of `ifpdf-pdfa`: a file with a classic table, a header with a binary comment
//! and `/ID`; XMP packets with a claim.
#![allow(dead_code)]

pub mod content;
pub mod fonts;
pub mod verapdf;

/// The header per ISO 19005-2, 6.1.2: `%PDF-1.7`, an EOL, `%` and four bytes > 127.
pub const HEADER: &[u8] = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n";

/// A single-revision PDF: the objects in order from number 1 (the catalog is 1), a trailer with
/// `/Size`, `/Root 1 0 R` and `extra`.
pub fn pdf(objects: &[Vec<u8>], extra: &str) -> Vec<u8> {
    let framed: Vec<Vec<u8>> = objects
        .iter()
        .enumerate()
        .map(|(index, body)| {
            let mut object = format!("{} 0 obj\n", index + 1).into_bytes();
            object.extend_from_slice(body);
            object.extend_from_slice(b"\nendobj\n");
            object
        })
        .collect();
    framed_pdf(&framed, extra)
}

/// Like [`pdf`], but the objects are whole with the frame `N G obj … endobj` (the number — in order
/// from 1, the xref entry offset — the start of the piece).
pub fn framed_pdf(objects: &[Vec<u8>], extra: &str) -> Vec<u8> {
    let mut pdf = HEADER.to_vec();
    let mut offsets = Vec::new();
    for object in objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(object);
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", offsets.len() + 1).as_bytes(),
    );
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R {extra} >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

/// An `/ID` of two non-empty strings.
pub const ID: &str = "/ID [<0123456789ABCDEF0123456789ABCDEF> <0123456789ABCDEF0123456789ABCDEF>]";

/// A `/Metadata` stream without a filter with packet `packet`.
pub fn metadata(packet: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n",
        packet.len()
    )
    .into_bytes();
    body.extend_from_slice(packet);
    body.extend_from_slice(b"\nendstream");
    body
}

/// An XMP packet: `description` — the content of `rdf:RDF`.
pub fn packet(description: &str) -> Vec<u8> {
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         {description}\n\
         </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>"
    )
    .into_bytes()
}

/// A claim by elements: `pdfaid:part`, `pdfaid:conformance`.
pub fn claim_elements(part: &str, conformance: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
         <pdfaid:part>{part}</pdfaid:part><pdfaid:conformance>{conformance}</pdfaid:conformance>\
         </rdf:Description>\n\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:format>application/pdf</dc:format></rdf:Description>"
    )
}

/// A claim by attributes of `rdf:Description`.
pub fn claim_attributes(part: &str, conformance: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" pdfaid:part=\"{part}\" \
         pdfaid:conformance=\"{conformance}\"><dc:format>application/pdf</dc:format>\
         </rdf:Description>"
    )
}

/// A minimal document: a catalog, `/Pages`, one empty A4 page; `metadata` — a packet in the catalog
/// `/Metadata` (object 4).
pub fn minimal(metadata_packet: Option<&[u8]>) -> Vec<u8> {
    let mut objects = vec![
        if metadata_packet.is_some() {
            b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec()
        } else {
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()
        },
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
    ];
    if let Some(packet) = metadata_packet {
        objects.push(metadata(packet));
    }
    pdf(&objects, ID)
}

/// A stream with dictionary `dict` and data `data`, `/Length` by the data.
fn plain_stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// The method's `full.pdf`.
pub fn full() -> Vec<u8> {
    let content = b"q 1 0 0 rg 10 10 100 100 re f Q\n\
        q /GS1 gs 0 0 1 rg 60 60 100 100 re f Q\n\
        BT /F1 12 Tf 20 200 Td (Hello) Tj ET\n\
        q 50 0 0 50 200 200 cm /Im1 Do Q\n";
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OpenAction 7 0 R /Names << /EmbeddedFiles << /Names [(a.txt) 8 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
          /Resources << /Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >> /ExtGState << /GS1 << /ca 0.5 >> >> >> \
          /Annots [10 0 R 12 0 R] >>".to_vec(),
        plain_stream("", content),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        plain_stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            b"\x00\x80\x80\xff",
        ),
        b"<< /S /JavaScript /JS (app.alert\\('x'\\);) >>".to_vec(),
        b"<< /Type /Filespec /F (a.txt) /UF (a.txt) /EF << /F 9 0 R >> >>".to_vec(),
        plain_stream("/Type /EmbeddedFile", b"hello"),
        b"<< /Type /Annot /Subtype /Text /Rect [10 250 30 270] /F 0 /Contents (note) /AP << /N 11 0 R >> >>".to_vec(),
        plain_stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20]", b"0 g 0 0 20 20 re f"),
        b"<< /Type /Annot /Subtype /Link /Rect [100 250 150 270] /Border [0 0 0] /A << /S /URI /URI (http://example.com) >> >>".to_vec(),
    ];
    pdf(&objects, ID)
}
