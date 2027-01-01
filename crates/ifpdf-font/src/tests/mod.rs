//! Rules without gs on internal functions: programs and FontMatrix, the map, AGL, encodings, the
//! threshold and the decomposition.

#[path = "../../../ifpdf-render/tests/text/bombfonts.rs"]
mod bombfonts;
mod programs;
mod tables;

use std::path::PathBuf;
use std::sync::Arc;

use ifpdf_content::{Flow, Font, Interpreter, Omitted, Options, Paint, PaintKind, Sink};
use ifpdf_freetype::{Face, Library, Limits};
use ifpdf_model::Document;

pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn library() -> Library {
    Library::new(&Limits::default()).unwrap()
}

pub(crate) fn face<'l>(lib: &'l Library, bytes: &[u8]) -> Face<'l> {
    Face::new(lib, Arc::from(bytes)).unwrap()
}

/// The file of `objects`, from number 1.
pub(crate) fn document(objects: &[String]) -> Document {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = out.len();
    let size = objects.len() + 1;
    out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    let limits = ifpdf_model::Limits::default();
    Document::open(ifpdf_model::Bytes::from(out), &limits).expect("opens")
}

pub(crate) fn stream(dict: &str, data: &str) -> String {
    let length = data.len();
    format!("<< {dict} /Length {length} >>\nstream\n{data}\nendstream")
}

/// A document of `pages`, the resources and the content of each, with the objects `rest` from number 3
/// on; `catalog` are keys of the catalog.
pub(crate) fn book(catalog: &str, pages: &[(String, String)], rest: &[String]) -> Document {
    let first = 3 + rest.len();
    let kids: String = (0..pages.len())
        .map(|at| format!("{} 0 R ", first + 2 * at))
        .collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
    ];
    objects.extend_from_slice(rest);
    for (at, (resources, content)) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents {} 0 R \
             /Resources << {resources} >> >>",
            first + 2 * at + 1
        ));
        objects.push(stream("", content));
    }
    document(&objects)
}

/// The fonts of the texts of `doc`, one for each showing.
pub(crate) fn shown_fonts(doc: &Document) -> Vec<Arc<Font>> {
    struct Shown(Vec<Arc<Font>>);
    impl Sink for Shown {
        fn omitted(&mut self, _: Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, .. } = &paint.kind {
                self.0.push(Arc::clone(font));
            }
            Flow::Continue
        }
    }
    let interpreter = Interpreter::new(doc, Options::default()).unwrap().value;
    let mut shown = Shown(Vec::new());
    for number in 1..=doc.page_count() {
        let page = doc.page(number).unwrap().unwrap();
        interpreter.run(&page, &mut shown).unwrap();
    }
    shown.0
}
