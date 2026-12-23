//! The substitution of a non-embedded simple font outside the map.
//!
//! - `as_gs`: on every case of grid 1.1 (`tests/substitute.tsv`, the gs answer from the log) the
//!   engine file (`Font::substitute`, read also by the render and the information) equals the gs
//!   file; the exact `Symbol`, `ZapfDingbats` are its own Type 1 font (in the gs grid without
//!   symbol map rows), with a subset prefix as gs does, by the flags.
//!
//!

mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{
    Flow, Font, Interpreter, Options, Paint, PaintKind, Sink, Substitute, substitute,
};

const TABLE: &str = include_str!("substitute.tsv");

struct Row<'a> {
    id: &'a str,
    subtype: &'a str,
    base: &'a str,
    /// `None`: without a descriptor; the second are the descriptor keys beyond `/Flags`.
    flags: Option<(i64, String)>,
    italic: &'a str,
    widths: &'a str,
    gs: &'a str,
}

fn rows() -> Vec<Row<'static>> {
    TABLE
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let flags = (c[3] != "-").then(|| {
                let (n, extra) = c[3].split_once('_').unwrap_or((c[3], ""));
                (n.parse().unwrap(), extra.replace('_', " "))
            });
            Row {
                id: c[0],
                subtype: c[1],
                base: c[2],
                flags,
                italic: c[4],
                widths: c[5],
                gs: c[6],
            }
        })
        .collect()
}

/// A page with the font of a case: the same dictionaries as in `grid1.py`.
fn pdf(row: &Row<'_>) -> Vec<u8> {
    let widths = match row.widths {
        "none" => String::new(),
        w => {
            let v = if w == "wide" { "600" } else { "400" };
            format!(
                " /FirstChar 32 /LastChar 126 /Widths [{}]",
                [v; 95].join(" ")
            )
        }
    };
    let mut page = Page::new(
        b"BT /F 24 Tf 10 20 Td (Hamburgefonstiv) Tj ET",
        b"<< /Font << /F 10 0 R >> >>",
    );
    let descriptor = match &row.flags {
        Some((flags, extra)) => {
            page = page.obj(
                11,
                format!(
                    "<< /Type /FontDescriptor /FontName /{} /Flags {flags} /FontBBox [-200 -250 \
                     1200 950] /ItalicAngle {} /Ascent 750 /Descent -250 /CapHeight 700 /StemV \
                     80 {extra} >>",
                    row.base, row.italic
                )
                .as_bytes(),
            );
            " /FontDescriptor 11 0 R"
        }
        None => "",
    };
    page.obj(
        10,
        format!(
            "<< /Type /Font /Subtype /{} /BaseFont /{}{widths}{descriptor} /Encoding \
             /WinAnsiEncoding >>",
            row.subtype, row.base
        )
        .as_bytes(),
    )
    .bytes()
}

#[derive(Default)]
struct Fonts(Vec<Arc<Font>>);

impl Sink for Fonts {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind {
            self.0.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

fn font_of(bytes: &[u8]) -> Arc<Font> {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Fonts::default();
    interpreter.run(&page, &mut sink).unwrap();
    sink.0.into_iter().next().expect("show")
}

//
fn symbolic(base: &str) -> Option<&'static str> {
    substitute::SYMBOLIC
        .iter()
        .find(|(name, _)| *name == base.as_bytes())
        .map(|(_, file)| *file)
}

#[test]
fn as_gs() {
    let rows = rows();
    assert_eq!(rows.len(), 500, "grid 1.1");
    for row in &rows {
        let chosen = font_of(&pdf(row))
            .substitute
            .expect("an unembedded simple one");
        if let Some(file) = symbolic(row.base) {
            assert_eq!(
                chosen,
                Substitute::Symbolic(file),
                "{} {}",
                row.id,
                row.base
            );
        } else {
            assert_eq!(chosen.file(), Some(row.gs), "{} {}", row.id, row.base);
        }
    }
}

#[test]
fn rollback_force_bold() {
    let mut failed = Vec::new();
    for row in rows().iter().filter(|r| symbolic(r.base).is_none()) {
        let flags = row.flags.as_ref().map_or(0, |(f, _)| *f);
        let chosen = substitute::choose_with(row.base.as_bytes(), flags, true);
        if chosen.file() != Some(row.gs) {
            failed.push((row.id, row.base, flags));
        }
    }
    eprintln!(
        "rollback 'ForceBold removed': {} grid cases failed",
        failed.len()
    );
    assert!(
        failed
            .iter()
            .any(|(_, base, flags)| *base == "Myriad-Bold" && flags & 0x40000 != 0),
        "Myriad-Bold with ForceBold"
    );
    assert!(failed.iter().all(|(_, _, flags)| flags & 0x40000 != 0));
}
