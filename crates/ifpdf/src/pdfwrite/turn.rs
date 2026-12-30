//! `-dAutoRotatePages=/PageByPage` and `=/All`: `/Rotate` of the pages by the direction of their
//! text. ISO 32000-2 has no rule for the key, so the rule is that of gs 10.08.0 but for two
//! departures: of a string that leaves the page or the clip only the characters inside count, and
//! of the annotations only those that print.
//!

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_content::{Flow, Font, Glyph, Interpreter, Options, Paint, PaintKind, Scope, Sink};
use ifpdf_model::{Document, Name, ObjId, Object, Omitted, Put, Rect};
use ifpdf_render::{Gauge, GaugeFonts};

/// The bytes of the character codes by the quarter their text is written in: 0, 90, 180 and 270
/// degrees counter-clockwise in the default user space of the page.
type Sums = [u64; 4];

/// Every point: a tiling cell runs at the pattern's own place, which may lie off the page while
/// its tiles are on it.
const EVERYWHERE: Rect = Rect {
    left: f64::NEG_INFINITY,
    bottom: f64::NEG_INFINITY,
    right: f64::INFINITY,
    top: f64::INFINITY,
};

/// Sets `/Rotate` of the pages, `all` by one turn for the document, else each by its own text.
/// The answer: the pages that could not be read, with the reason; they neither count nor turn.
pub(super) fn run(
    doc: &mut Document,
    all: bool,
    threads: usize,
) -> Result<Vec<(usize, String)>, ifpdf_model::Error> {
    // What refuses the whole document refuses once, not on every page.
    Interpreter::new(doc, Options::default())?;
    let pages = read(doc, threads);
    let turns = turns(&pages, all);
    let mut edits: BTreeMap<ObjId, u16> = BTreeMap::new();
    let mut left = Vec::new();
    for (index, (page, turn)) in pages.into_iter().zip(turns).enumerate() {
        let number = index + 1;
        match page {
            Err(text) => left.push((number, text)),
            Ok(page) if turn == page.rotate => {}
            Ok(_) => match doc.page_value(number).transpose()?.and_then(|v| v.id()) {
                Some(id) => _ = edits.insert(id, turn),
                None => left.push((number, "the page dictionary is no object".to_owned())),
            },
        }
    }
    if !edits.is_empty() {
        doc.batch(|batch| {
            for (id, turn) in edits {
                batch.edit(id, |page| {
                    if let Put::Object(Object::Dict(page)) = page {
                        page.insert(Name::new(b"Rotate"), Object::Int(turn.into()));
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })?;
    }
    Ok(left)
}

/// A page read: its `/Rotate` and its text.
#[derive(Clone, Copy, Debug)]
struct Read {
    rotate: u16,
    sums: Sums,
}

/// `/Rotate` of every page after the turn; a page without its own answer keeps the value 0 here
/// and is not written.
fn turns(pages: &[Result<Read, String>], all: bool) -> Vec<u16> {
    let shown = |page: &Read| {
        let mut sums = page.sums;
        sums.rotate_left(usize::from(page.rotate / 90));
        sums
    };
    let mut together: Sums = [0; 4];
    for page in pages.iter().flatten() {
        for (sum, own) in together.iter_mut().zip(shown(page)) {
            *sum = sum.saturating_add(own);
        }
    }
    pages
        .iter()
        .map(|page| {
            let Ok(page) = page else { return 0 };
            let sums = if all { together } else { shown(page) };
            (page.rotate + prevailing(&sums)) % 360
        })
        .collect()
}

/// The angle with the most bytes, of equal ones the smallest; 0 without text.
fn prevailing(sums: &Sums) -> u16 {
    let most = sums.iter().max().copied().unwrap_or(0);
    let quarter = sums.iter().position(|sum| *sum == most).unwrap_or(0);
    quarter as u16 * 90
}

/// The text of every page, read on `threads`. A font library is a thread's own: `GaugeFonts` is
/// not `Sync`.
fn read(doc: &Document, threads: usize) -> Vec<Result<Read, String>> {
    let count = doc.page_count();
    let next = AtomicUsize::new(0);
    let work = || {
        // Without a library the glyphs of a font without `/Widths` have no place and count.
        let fonts = GaugeFonts::new(&ifpdf_render::Options::default()).ok();
        let interpreter = Interpreter::new(doc, Options::default()).map(|read| read.value);
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= count {
                return done;
            }
            let read = match &interpreter {
                Ok(interpreter) => page(doc, interpreter, fonts.as_ref(), index + 1),
                Err(e) => Err(e.message.clone()),
            };
            done.push((index, read));
        }
    };
    let class = ifpdf_host::ThreadClass::current();
    let mut done = std::thread::scope(|scope| {
        let spawned: Vec<_> = (1..threads.min(count))
            .map_while(|_| {
                std::thread::Builder::new()
                    .spawn_scoped(scope, || {
                        class.apply();
                        work()
                    })
                    .ok()
            })
            .collect();
        let mut done = work();
        for handle in spawned {
            match handle.join() {
                Ok(part) => done.extend(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        done
    });
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, read)| read).collect()
}

fn page<'d>(
    doc: &'d Document,
    interpreter: &Interpreter<'d>,
    fonts: Option<&'d GaugeFonts>,
    number: usize,
) -> Result<Read, String> {
    let at = |e: ifpdf_model::Error| e.message;
    let page = doc.page(number).ok_or("no such page")?.map_err(at)?;
    let mut count = Count {
        gauge: fonts.map(|fonts| fonts.gauge(doc)),
        crop: page.crop_box(),
        cells: BTreeSet::new(),
        cell: 0,
        sums: [0; 4],
    };
    interpreter.run(&page, &mut count).map_err(at)?;
    Ok(Read {
        rotate: page.rotate(),
        sums: count.sums,
    })
}

/// The sink that counts the characters of a page.
struct Count<'d> {
    /// Program widths: without them only the first glyph of a string in a font without `/Widths`
    /// has a place.
    gauge: Option<Gauge<'d>>,
    crop: Rect,
    /// The tiling patterns whose cell has run: a cell counts once, however many fills and tiles.
    cells: BTreeSet<ObjId>,
    /// The tiling cells around the content.
    cell: usize,
    sums: Sums,
}

impl Sink for Count<'_> {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Text { font, glyphs } = paint.kind else {
            return Flow::Continue;
        };
        let state = paint.state;
        // The x axis of glyph space through `/FontMatrix` of a Type 3 font, the text state and
        // the CTM (ISO 32000-2, 9.2.4, 9.4.4); one direction for the whole string.
        let (x, y) = font.type3.as_ref().map_or((1.0, 0.0), |type3| {
            let [a, b, ..] = type3.matrix;
            (a, b)
        });
        let axis = (
            x * state.text.size * state.text.scale / 100.0,
            y * state.text.size,
        );
        let axis = linear(&state.ctm.exact, linear(&state.text.matrix.exact, axis));
        let Some(quarter) = quarter(axis) else {
            return Flow::Continue;
        };
        let media = if self.cell > 0 { EVERYWHERE } else { self.crop };
        let window = state.clip_box(media);
        let bytes: u64 = glyphs
            .iter()
            .filter(|glyph| inside(glyph, window))
            .map(|glyph| u64::from(glyph.len))
            .sum();
        let sum = &mut self.sums[quarter];
        *sum = sum.saturating_add(bytes);
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Pattern { pattern, .. } = scope {
            // `leave` comes after a region that is skipped too.
            self.cell += 1;
            if pattern.id().is_some_and(|id| !self.cells.insert(id)) {
                return Flow::Skip;
            }
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if let Scope::Pattern { .. } = scope {
            self.cell = self.cell.saturating_sub(1);
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        self.gauge.as_mut()?.width(font, code, hidden)
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        self.gauge.as_mut()?.marked(font, glyphs)
    }

    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    /// What is not drawn has no text to count.
    fn omitted(&mut self, _: Omitted) {}
}

/// A vector through the linear part of a matrix.
fn linear(&[a, b, c, d, ..]: &[f64; 6], (x, y): (f64, f64)) -> (f64, f64) {
    (a * x + c * y, b * x + d * y)
}

/// The nearest quarter of the direction `(x, y)`; `None` for an exact diagonal and a length of 0.
fn quarter((x, y): (f64, f64)) -> Option<usize> {
    if x.abs() > y.abs() {
        Some(if x > 0.0 { 0 } else { 2 })
    } else if y.abs() > x.abs() {
        Some(if y > 0.0 { 1 } else { 3 })
    } else {
        None
    }
}

/// The box of the glyph meets `window`, the part of the page the clip leaves. The box is one for
/// every font: from a quarter of an em under the baseline to one em over it, as wide as the glyph.
/// A glyph without a known place or width is inside.
fn inside(glyph: &Glyph, window: Option<Rect>) -> bool {
    let (Some(matrix), Some(width)) = (glyph.matrix, glyph.width) else {
        return true;
    };
    let Some(window) = window else { return false };
    let [.., e, f] = matrix.exact;
    let points = [(0.0, -0.25), (width, -0.25), (0.0, 1.0), (width, 1.0)].map(|at| {
        let (x, y) = linear(&matrix.exact, at);
        (x + e, y + f)
    });
    let least = |of: fn(&(f64, f64)) -> f64| points.iter().map(of).fold(f64::INFINITY, f64::min);
    let most = |of: fn(&(f64, f64)) -> f64| points.iter().map(of).fold(f64::NEG_INFINITY, f64::max);
    least(|p| p.0) <= window.right
        && most(|p| p.0) >= window.left
        && least(|p| p.1) <= window.top
        && most(|p| p.1) >= window.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(dict: &str, content: &str) -> Vec<u8> {
        format!(
            "<< {dict} /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .into_bytes()
    }

    /// `count` letters of Helvetica at 10 pt from (x, y), `angle` degrees counter-clockwise. The
    /// font has neither `/Widths` nor a descriptor; a letter advances 5.56 pt.
    fn text(angle: f64, count: usize, x: f64, y: f64) -> String {
        shown(
            "/H 10 Tf",
            angle,
            &format!("({}) Tj", "n".repeat(count)),
            x,
            y,
        )
    }

    fn shown(font: &str, angle: f64, show: &str, x: f64, y: f64) -> String {
        let (sin, cos) = angle.to_radians().sin_cos();
        format!(
            "BT {font} {cos:.6} {sin:.6} {:.6} {cos:.6} {x} {y} Tm {show} ET ",
            -sin
        )
    }

    /// Pages of 200 x 200 pt, each by its content and its entries, over common resources.
    fn document(pages: &[(String, &str)]) -> Document {
        const FIRST: usize = 14;
        let kids: String = (0..pages.len())
            .map(|i| format!("{} 0 R ", FIRST + 2 * i))
            .collect();
        let group = "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources \
                     << /Font << /H 3 0 R >> >>";
        let cell = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
                    /YStep 100 /Resources << /Font << /H 3 0 R >> >>";
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] \
              >> >> >>"
                .to_vec(),
            format!(
                "<< /Type /Pages /Count {} /Kids [{kids}] /MediaBox [0 0 200 200] /Resources << \
                 /Font << /H 3 0 R /W 4 0 R /T 5 0 R >> /XObject << /F 7 0 R >> \
                 /Pattern << /P 8 0 R /O 9 0 R >> /Properties << /L 10 0 R >> \
                 /ExtGState << /M << /SMask << /S /Luminosity /G 11 0 R >> >> >> >> >>",
                pages.len()
            )
            .into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            b"<< /Type /Font /Subtype /Type0 /BaseFont /Helvetica /Encoding /Identity-H \
              /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Helvetica /DW 500 \
              /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >>"
                .to_vec(),
            // Its glyph space is turned by 90 degrees.
            b"<< /Type /Font /Subtype /Type3 /FontMatrix [0 0.001 -0.001 0 0 0] \
              /FontBBox [0 0 1000 1000] /CharProcs << /a 6 0 R >> /FirstChar 97 /LastChar 97 \
              /Widths [500] /Encoding << /Differences [97 /a] >> >>"
                .to_vec(),
            stream("", "500 0 d0 0 0 100 100 re f"),
            stream(group, &text(90.0, 5, 100.0, 10.0)),
            stream(cell, &text(90.0, 5, 50.0, 10.0)),
            stream(
                &format!("{cell} /Matrix [1 0 0 1 5000 5000]"),
                &text(90.0, 5, 50.0, 10.0),
            ),
            b"<< /Type /OCG /Name (layer) >>".to_vec(),
            stream(
                &format!("{group} /Group << /S /Transparency /CS /DeviceGray >>"),
                &text(90.0, 20, 100.0, 10.0),
            ),
            // Hidden: ISO 32000-2, Table 167, bit 2.
            b"<< /Type /Annot /Subtype /Stamp /F 6 /Rect [0 0 200 200] /AP << /N 13 0 R >> >>"
                .to_vec(),
            stream(group, &text(90.0, 20, 100.0, 10.0)),
        ];
        for (i, (content, entries)) in pages.iter().enumerate() {
            let content_id = FIRST + 2 * i + 1;
            objects.push(
                format!("<< /Type /Page /Parent 2 0 R /Contents {content_id} 0 R {entries} >>")
                    .into_bytes(),
            );
            objects.push(stream("", content));
        }
        let bytes = ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects));
        Document::open(bytes, &ifpdf_model::Limits::default()).expect("the document opens")
    }

    /// `/Rotate` of the pages after the step.
    fn turned(pages: &[(String, &str)], all: bool) -> Vec<u16> {
        let mut doc = document(pages);
        assert_eq!(run(&mut doc, all, 2).expect("the step"), Vec::new());
        (1..=pages.len())
            .map(|n| doc.page(n).expect("a page").expect("it reads").rotate())
            .collect()
    }

    /// Catches characters taken for bytes, every tile counted, only the first glyph of a string
    /// placed, a `TJ` taken whole, a tie by the unturned angle, the turn added to the old
    /// `/Rotate`.
    #[test]
    fn page_by_page() {
        let up = |count| text(0.0, count, 10.0, 50.0);
        let left = |count| text(90.0, count, 100.0, 10.0);
        let clipped = |path: &str, inner: String| format!("q {path} W n {inner} Q ");
        let fill = |pattern: &str| format!("/Pattern cs /{pattern} scn 0 0 10 10 re f ");
        // The y where 20 letters upwards leave the page after `count` of them.
        let leaves = |count: f64| 200.0 - (count - 0.5) * 5.56;
        let cases: Vec<(&str, String, &str, u16)> = vec![
            ("44 degrees", text(44.0, 5, 50.0, 50.0), "", 0),
            ("46 degrees", text(46.0, 5, 50.0, 50.0), "", 90),
            ("diagonal", text(45.0, 5, 50.0, 50.0), "/Rotate 90", 90),
            ("tie, up", up(10) + &left(10), "", 0),
            (
                "tie, sideways",
                left(10) + &text(270.0, 10, 50.0, 190.0),
                "",
                90,
            ),
            (
                "spaces",
                left(5) + &shown("/H 10 Tf", 0.0, "(            n) Tj", 10.0, 50.0),
                "",
                0,
            ),
            (
                "bytes of a code",
                shown(
                    "/W 10 Tf",
                    90.0,
                    "<000100020003000400050006> Tj",
                    100.0,
                    10.0,
                ) + &up(9),
                "",
                90,
            ),
            (
                "Type 3",
                shown("/T 10 Tf", 0.0, "(aaa) Tj", 50.0, 50.0),
                "",
                90,
            ),
            (
                "negative size",
                shown("/H -6 Tf", 0.0, "(nnn) Tj", 100.0, 50.0),
                "",
                180,
            ),
            (
                "negative scale",
                shown("/H 6 Tf -100 Tz", 0.0, "(nnn) Tj", 100.0, 50.0),
                "",
                180,
            ),
            (
                "size 0",
                shown("/H 0 Tf", 90.0, "(nnnnnnnnnnnnnnnnnnnn) Tj", 100.0, 10.0) + &up(3),
                "",
                0,
            ),
            (
                "a form at every Do",
                "/F Do /F Do /F Do ".to_owned() + &up(10),
                "",
                90,
            ),
            ("a cell once", fill("P").repeat(3) + &up(10), "", 0),
            ("a cell off the page", fill("O") + &up(3), "", 90),
            (
                "9 on the page",
                text(90.0, 20, 100.0, leaves(9.0)) + &up(12),
                "",
                0,
            ),
            (
                "15 on the page",
                text(90.0, 20, 100.0, leaves(15.0)) + &up(12),
                "",
                90,
            ),
            (
                "outside the crop box",
                text(90.0, 20, 100.0, 110.0) + &up(12),
                "/CropBox [0 0 200 100]",
                0,
            ),
            (
                "in the bounds of a clip",
                clipped("0 0 m 200 0 l 0 200 l h", text(90.0, 20, 150.0, 80.0)) + &up(12),
                "",
                90,
            ),
            (
                "a clip 0.1 em under the baseline",
                clipped("101 0 99 200 re", left(20)) + &up(3),
                "",
                90,
            ),
            (
                "a clip 0.4 em under the baseline",
                clipped("104 0 96 200 re", left(20)) + &up(3),
                "",
                0,
            ),
            (
                "a hidden layer",
                format!("/OC /L BDC {}EMC ", left(20)) + &up(3),
                "",
                90,
            ),
            ("a soft mask", "/M gs ".to_owned() + &up(3), "", 90),
            ("a hidden annotation", up(3), "/Annots [12 0 R]", 0),
            (
                "a TJ that leaves the page",
                shown(
                    "/H 10 Tf",
                    90.0,
                    "[(nnnnn) (nnnnnnnnnnnnnnn)] TJ",
                    100.0,
                    leaves(5.0),
                ) + &up(10),
                "",
                0,
            ),
            ("up on a turned page", up(5), "/Rotate 90", 0),
            ("no text", String::new(), "/Rotate 90", 90),
            ("tie on a turned page", up(10) + &left(10), "/Rotate 90", 90),
        ];
        let pages: Vec<(String, &str)> = cases.iter().map(|c| (c.1.clone(), c.2)).collect();
        let got = turned(&pages, false);
        for ((name, _, _, want), got) in cases.iter().zip(got) {
            assert_eq!(got, *want, "{name}");
        }
    }

    /// T7, D7: one turn of the document by the sums of the angles as the pages are shown; a page
    /// without text turns with the others, a document without text keeps its bytes.
    #[test]
    fn all_pages() {
        let up = |count| text(0.0, count, 10.0, 50.0);
        assert_eq!(
            turned(&[(up(30), "/Rotate 90"), (up(5), "")], true),
            [0, 270]
        );
        let left = text(90.0, 30, 100.0, 10.0);
        assert_eq!(turned(&[(left, ""), (String::new(), "")], true), [90, 90]);
        let mut doc = document(&[(String::new(), ""), (String::new(), "/Rotate 90")]);
        let bytes = |doc: &Document| {
            let saved = doc.save(&ifpdf_model::SaveOptions::default());
            saved.expect("it saves").bytes.to_vec()
        };
        let before = bytes(&doc);
        assert_eq!(run(&mut doc, true, 2).expect("the step"), Vec::new());
        assert_eq!(bytes(&doc), before);
    }
}
