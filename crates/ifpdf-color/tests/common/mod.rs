//! Common to the `ifpdf-color` tests: a PDF builder, reading of functions, number parsing by
//! the gs rule (§5.1).
#![allow(dead_code)]

pub mod cells;
pub mod table;

use std::collections::BTreeMap;

use ifpdf_color::function::{Broken, Function, Node, Reader};
use ifpdf_color::{Error, Limits, Reading};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, ObjId};

/// A real from a stream by §5.1 (as gs reads it; one rounding in 10·n + c).
pub fn gs(token: &str) -> f32 {
    let (negative, token) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (int, frac) = token.split_once('.').unwrap_or((token, ""));
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = n.mul_add(10.0, f32::from(digit - b'0'));
        d *= 10.0;
    }
    let value = whole as f32 + n / d;
    if negative { -value } else { value }
}

/// A stream: the dictionary `dict` and the data.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A file from object bodies: 1 — catalog, 2 — tree, 3 — page with resources `resources`, 4 —
/// content `content`; the others — `objects` (numbers from 10).
pub fn file(content: &[u8], resources: &str, objects: &BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
    file_with(content, resources, objects, "0 0 16 16")
}

/// Like [`file`], with `/MediaBox [media]`.
pub fn file_with(
    content: &[u8],
    resources: &str,
    objects: &BTreeMap<u32, Vec<u8>>,
    media: &str,
) -> Vec<u8> {
    let mut all = objects.clone();
    all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [{media}] /Resources {resources} /Contents 4 0 R>>"
        )
        .into_bytes(),
    );
    all.insert(4, stream("", content));
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let size = all.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in &all {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f\r\n");
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// A document from a file.
pub fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("document")
}

/// A document with one object 10 — the body `body`.
pub fn with_object(body: Vec<u8>) -> Document {
    let mut objects = BTreeMap::new();
    objects.insert(10, body);
    open(file(b"", "<<>>", &objects))
}

/// Parsing a function — the object 10 of the document — with limits `limits`.
pub fn parse_in(
    doc: &Document,
    limits: &Limits,
    reading: Reading,
) -> Result<Result<Function, Broken>, Error> {
    let value = doc
        .value(ObjId::new(10, 0))
        .expect("read")
        .expect("object 10");
    let mut work = Work::new(limits.decoded);
    let mut reader = Reader {
        doc,
        limits,
        work: &mut work,
        reading,
    };
    Function::parse(&mut reader, Node::Value(value))
}

/// Parsing a function from an object body.
pub fn parse(body: Vec<u8>, reading: Reading) -> Result<Function, Broken> {
    let doc = with_object(body);
    parse_in(&doc, &Limits::default(), reading).expect("without a read error")
}

/// A type 4 function with one input, `/Domain [0 1]`, outputs by `range`.
pub fn calc(program: &str, range: &str) -> Vec<u8> {
    stream(
        &format!("/FunctionType 4 /Domain [0 1] /Range [{range}]"),
        program.as_bytes(),
    )
}

/// A type 0 function with one input, 8 bit, samples by nodes (n = the length of the sample string).
pub fn sampled(size: &[u32], bits: u8, samples: &[u32], outputs: usize, extra: &str) -> Vec<u8> {
    let mut data = Vec::new();
    let mut acc: u64 = 0;
    let mut filled = 0u32;
    for &sample in samples {
        acc = (acc << bits) | u64::from(sample);
        filled += u32::from(bits);
        while filled >= 8 {
            filled -= 8;
            data.push((acc >> filled) as u8);
            acc &= (1u64 << filled) - 1;
        }
    }
    if filled > 0 {
        data.push((acc << (8 - filled)) as u8);
    }
    let sizes: Vec<String> = size.iter().map(u32::to_string).collect();
    let domain = vec!["0 1"; size.len()].join(" ");
    let range = vec!["0 1"; outputs].join(" ");
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{}] /BitsPerSample {bits} {extra}",
            sizes.join(" ")
        ),
        &data,
    )
}

/// The C output of the DeviceCMYK alternate with the reference profiles: clamp to [0, 1], path C
/// (§2.3).
pub fn alternate_c(value: f32) -> u16 {
    ifpdf_color::quant::path_c(ifpdf_color::quant::unit(value.clamp(0.0, 1.0)))
}
