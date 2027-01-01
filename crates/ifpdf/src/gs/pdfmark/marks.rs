//! The pdfmark kinds of pages, bookmarks and the document view: `/PAGES`, `/PAGE`, `/OUT` and
//! `/DOCVIEW`, and the way of all definitions of a run into an output document.
//!
//! A mark that names no page means the first page written from the next input. Of two values for one
//! key the later on the command line wins, the input's own value standing at its input.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{BoxKind, Corners, Dict, Document, Error, Name, Object, Put, Rect};

use super::{CODE, Definition, Fail, Machine, Node, V, text};
use crate::CliError;
use crate::gs::exec::Lines;
use crate::pdfwrite::join::outline;

/// The edits of the kinds of this module in one definition; each with the line of its mark.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Marks {
    /// `/PAGES /CropBox`: the last one.
    crop: Option<(Rect, u32)>,
    /// `/PAGE`: the last box of each kind.
    boxes: BTreeMap<BoxKind, (Rect, u32)>,
    out: Vec<Bookmark>,
    mode: Option<Name>,
    layout: Option<Name>,
    open: Option<(Dest, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
struct Bookmark {
    title: Vec<u8>,
    dest: Dest,
    count: i64,
    line: u32,
}

/// A destination: the page and the items after it in the array.
#[derive(Clone, Debug, PartialEq)]
struct Dest {
    page: Page,
    view: Vec<Object>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    Current,
    /// A page of the output, from 1; 0 is the null destination of the pdfmark reference.
    Number(usize),
}

/// The views of ISO 32000-2, Table 149: the number of values after the name and whether they may be
/// null.
const VIEWS: [(&[u8], usize, bool); 8] = [
    (b"XYZ", 3, true),
    (b"Fit", 0, false),
    (b"FitH", 1, true),
    (b"FitV", 1, true),
    (b"FitR", 4, false),
    (b"FitB", 0, false),
    (b"FitBH", 1, true),
    (b"FitBV", 1, true),
];

/// ISO 32000-2, Table 29.
const MODES: [&[u8]; 6] = [
    b"UseNone",
    b"UseOutlines",
    b"UseThumbs",
    b"FullScreen",
    b"UseOC",
    b"UseAttachments",
];
const LAYOUTS: [&[u8]; 6] = [
    b"SinglePage",
    b"OneColumn",
    b"TwoColumnLeft",
    b"TwoColumnRight",
    b"TwoPageLeft",
    b"TwoPageRight",
];

// ---------------------------------------------------------------------------------------
// Running

/// A key of a mark in the text of an error.
fn at(kind: &str, key: &str) -> String {
    format!("/{kind} pdfmark: /{key}")
}

impl Machine<'_> {
    fn other(&self, kind: &str, takes: &str, key: &Name) -> Fail {
        self.refuse(format!(
            "/{kind} pdfmark takes {takes}, not /{}",
            text(key.as_bytes())
        ))
    }

    pub(super) fn pages(&mut self, operands: &[V]) -> Result<(), Fail> {
        let mut crop = None;
        for (key, value) in self.pairs(operands)? {
            match key.as_bytes() {
                b"CropBox" => crop = Some((self.rect(&at("PAGES", "CropBox"), value)?, self.line)),
                _ => return Err(self.other("PAGES", "/CropBox", &key)),
            }
        }
        if crop.is_some() {
            self.definition.marks.crop = crop;
        }
        Ok(())
    }

    pub(super) fn page(&mut self, operands: &[V]) -> Result<(), Fail> {
        let mut boxes = Vec::new();
        for (key, value) in self.pairs(operands)? {
            let kind = match key.as_bytes() {
                b"CropBox" => BoxKind::Crop,
                b"TrimBox" => BoxKind::Trim,
                b"BleedBox" => BoxKind::Bleed,
                _ => return Err(self.other("PAGE", "/CropBox, /TrimBox and /BleedBox", &key)),
            };
            let what = at("PAGE", &text(key.as_bytes()));
            boxes.push((kind, (self.rect(&what, value)?, self.line)));
        }
        self.definition.marks.boxes.extend(boxes);
        Ok(())
    }

    pub(super) fn out(&mut self, operands: &[V]) -> Result<(), Fail> {
        let (mut title, mut page, mut view, mut count) = (None, None, None, 0);
        for (key, value) in self.pairs(operands)? {
            match key.as_bytes() {
                b"Title" => {
                    let V::Str(bytes) = value else {
                        return Err(self.ps("typecheck", at("OUT", "Title")));
                    };
                    self.charge(bytes.len())?;
                    title = Some(bytes.to_vec());
                }
                b"Page" => page = Some(self.number("OUT", value)?),
                b"View" => view = Some(self.view("OUT", value)?),
                b"Count" => {
                    let V::Int(n) = value else {
                        return Err(self.ps("typecheck", at("OUT", "Count")));
                    };
                    count = *n;
                }
                _ => return Err(self.other("OUT", "/Title, /Page, /View and /Count", &key)),
            }
        }
        // Required: ISO 32000-2, Table 151.
        let title = title.ok_or_else(|| self.ps("rangecheck", at("OUT", "Title is missing")))?;
        self.definition.marks.out.push(Bookmark {
            title,
            dest: dest(page, view),
            count,
            line: self.line,
        });
        Ok(())
    }

    pub(super) fn docview(&mut self, operands: &[V]) -> Result<(), Fail> {
        let (mut mode, mut layout, mut page, mut view) = (None, None, None, None);
        for (key, value) in self.pairs(operands)? {
            match key.as_bytes() {
                b"PageMode" => mode = Some(self.one_of("PageMode", &MODES, value)?),
                b"PageLayout" => layout = Some(self.one_of("PageLayout", &LAYOUTS, value)?),
                b"Page" => page = Some(self.number("DOCVIEW", value)?),
                b"View" => view = Some(self.view("DOCVIEW", value)?),
                _ => {
                    let takes = "/PageMode, /PageLayout, /Page and /View";
                    return Err(self.other("DOCVIEW", takes, &key));
                }
            }
        }
        let open = (page.is_some() || view.is_some()).then(|| (dest(page, view), self.line));
        let marks = &mut self.definition.marks;
        marks.mode = mode.or(marks.mode.take());
        marks.layout = layout.or(marks.layout.take());
        marks.open = open.or(marks.open.take());
        Ok(())
    }

    /// Four numbers, corners in any order (ISO 32000-2, 7.9.5).
    fn rect(&self, what: &str, value: &V) -> Result<Rect, Fail> {
        let V::Array(items) = value else {
            return Err(self.ps("typecheck", what));
        };
        if items.items.len() != 4 {
            return Err(self.ps("rangecheck", what));
        }
        let corners: Vec<f64> = items
            .items
            .iter()
            .map(|item| match item {
                V::Int(n) => Ok(*n as f64),
                V::Real(r) => Ok(*r),
                _ => Err(self.ps("typecheck", what)),
            })
            .collect::<Result<_, _>>()?;
        match <[f64; 4]>::try_from(corners) {
            Ok(corners) => Ok(Corners(corners).normalized()),
            Err(_) => Err(self.ps("rangecheck", what)),
        }
    }

    fn number(&self, kind: &str, value: &V) -> Result<Page, Fail> {
        match value {
            V::Int(n) => usize::try_from(*n)
                .map(Page::Number)
                .map_err(|_| self.ps("rangecheck", at(kind, "Page"))),
            V::Name(name) => Err(self.refuse(format!(
                "/{kind} pdfmark takes /Page with a page number of the output, not /Page /{}",
                text(name)
            ))),
            _ => Err(self.ps("typecheck", at(kind, "Page"))),
        }
    }

    fn view(&self, kind: &str, value: &V) -> Result<Vec<Object>, Fail> {
        let fail = |error| self.ps(error, at(kind, "View"));
        let V::Array(items) = value else {
            return Err(fail("typecheck"));
        };
        let Some((V::Name(name), values)) = items.items.split_first() else {
            return Err(fail("rangecheck"));
        };
        let known = VIEWS.iter().find(|(view, ..)| view == &&name[..]);
        let Some((_, _, null)) = known.filter(|(_, count, _)| *count == values.len()) else {
            return Err(fail("rangecheck"));
        };
        let mut view = vec![Object::Name(Name::new(name.to_vec()))];
        for value in values {
            match (value, self.node(value)?) {
                (V::Int(_) | V::Real(_), Node::Leaf(value)) => view.push(value),
                (V::Null, Node::Leaf(value)) if *null => view.push(value),
                _ => return Err(fail("rangecheck")),
            }
        }
        Ok(view)
    }

    fn one_of(&self, key: &str, names: &[&[u8]], value: &V) -> Result<Name, Fail> {
        match value {
            V::Name(name) if names.contains(&&name[..]) => Ok(Name::new(name.to_vec())),
            V::Name(_) => Err(self.ps("rangecheck", at("DOCVIEW", key))),
            _ => Err(self.ps("typecheck", at("DOCVIEW", key))),
        }
    }
}

/// The current page without `/Page`, `/XYZ null null null` without `/View`.
fn dest(page: Option<Page>, view: Option<Vec<Object>>) -> Dest {
    let xyz = || {
        let mut view = vec![Object::Name(Name::new("XYZ"))];
        view.resize(4, Object::Null);
        view
    };
    Dest {
        page: page.unwrap_or(Page::Current),
        view: view.unwrap_or_else(xyz),
    }
}

// ---------------------------------------------------------------------------------------
// Applying

/// The place of a definition on the command line.
#[derive(Clone, Copy, Debug)]
pub enum Place {
    /// A program of `-c` with this number of inputs before it.
    Before(usize),
    /// A definition file, by its input number.
    At(usize),
}

impl Place {
    /// The place on one scale with the inputs, where input `i` stands at `(i, 1)`.
    pub fn key(self) -> (usize, u8) {
        match self {
            Place::Before(at) => (at, 0),
            Place::At(input) => (input, 1),
        }
    }
}

/// The pages of the whole run, over all output files.
#[derive(Debug, Default)]
pub struct Pages {
    /// Each input that gives pages and the first of them in the output, from 1, in order.
    first: Vec<(usize, usize)>,
    total: usize,
}

impl Pages {
    /// From the inputs in output order with their numbers of pages; an input may come in parts.
    pub fn of(parts: &[(usize, usize)]) -> Pages {
        let mut out = Pages::default();
        for &(input, pages) in parts.iter().filter(|(_, pages)| *pages > 0) {
            if out.first.last().is_none_or(|(last, _)| *last != input) {
                out.first.push((input, out.total + 1));
            }
            out.total += pages;
        }
        out
    }

    /// The current page of a mark: the first written from the next input that has one.
    fn next(&self, place: Place) -> Option<usize> {
        let behind = |&&(input, _): &&(usize, usize)| (input, 1) > place.key();
        self.first.iter().find(behind).map(|(_, page)| *page)
    }
}

/// The output document the definitions go into.
#[derive(Debug)]
pub struct File<'a> {
    pub pages: &'a Pages,
    /// The number of pages in the output files before this one.
    pub before: usize,
    /// The input whose document the output is: its values are the input's own.
    pub first: usize,
    /// The top-level bookmarks each later input brought.
    pub tops: &'a [(usize, usize)],
}

impl File<'_> {
    /// The page of this document that is page `n` of the output.
    fn own(&self, doc: &Document, n: usize) -> Option<usize> {
        n.checked_sub(self.before)
            .filter(|n| (1..=doc.page_count()).contains(n))
    }

    /// The destination as an array; `Ok(None)`: the null destination; `Err`: why there is none.
    fn dest(
        &self,
        doc: &Document,
        place: Place,
        dest: &Dest,
    ) -> Result<Result<Option<Object>, String>, Error> {
        let n = match dest.page {
            Page::Number(0) => return Ok(Ok(None)),
            Page::Number(n) if n > self.pages.total => {
                let last = self.pages.total;
                return Ok(Err(format!("page {n} is behind the last page, {last}")));
            }
            Page::Number(n) => n,
            Page::Current => match self.pages.next(place) {
                Some(n) => n,
                None => return Ok(Err("no page of an input follows".into())),
            },
        };
        let id = match self.own(doc, n).and_then(|n| doc.page_value(n)) {
            Some(page) => page?.id(),
            None => None,
        };
        Ok(match id {
            Some(id) => {
                let mut array = vec![Object::Ref(id)];
                array.extend(dest.view.iter().cloned());
                Ok(Some(Object::Array(array)))
            }
            None => Err(format!("page {n} is no object of its own")),
        })
    }
}

/// Under `%d` the page of a bookmark or of the opening view lies in another file: refused by name
/// before anything is written.
pub fn check_file_per_page(definition: &Definition) -> Result<(), CliError> {
    let marks = &definition.marks;
    let found = match (marks.out.first(), &marks.open) {
        (Some(item), _) => ("/OUT", item.line),
        (None, Some((_, line))) => ("/DOCVIEW with /Page or /View", *line),
        (None, None) => return Ok(()),
    };
    Err(CliError::new(
        CODE,
        format!(
            "{}:{}: {} pdfmark names a page of the whole output; it is not supported with a file \
             per page (%d)",
            definition.label, found.1, found.0
        ),
    ))
}

/// The warnings of [`apply`]: a line once, and of a kind of mark without its page the first alone.
#[derive(Default)]
struct Warned {
    lines: Vec<String>,
    /// The same lines, for [`Warned::line`].
    known: Lines,
    kinds: BTreeSet<&'static str>,
}

impl Warned {
    fn line(&mut self, text: String) {
        let line = format!("Warning: {CODE}: {text}");
        self.known.once(&mut self.lines, line);
    }

    fn page(&mut self, kind: &'static str, definition: &Definition, line: u32, text: &str) {
        if self.kinds.insert(kind) {
            self.line(format!(
                "{}:{line}: {kind} pdfmark: {text}",
                definition.label
            ));
        }
    }
}

/// Apply the definitions of a run, sorted by [`Place::key`], to an output document; the answer is
/// its warnings. What the input holds is read once, before the first edit.
pub fn apply(
    doc: &mut Document,
    definitions: &[(Place, &Definition)],
    file: &File<'_>,
) -> Result<Vec<String>, Error> {
    let empty = Definition::default();
    let definitions: Vec<_> = (definitions.iter())
        .filter(|(_, d)| d.marks != empty.marks || !d.info.is_empty() || d.intents.is_some())
        .collect();
    let mut warned = Warned::default();
    if definitions.is_empty() {
        return Ok(warned.lines);
    }
    let own = (file.first, 1);
    let mut info: BTreeSet<Vec<u8>> = BTreeSet::new();
    if definitions.iter().any(|(_, d)| !d.info.is_empty()) {
        let held = doc.info().into_iter().flat_map(Dict::iter);
        info.extend(held.map(|(key, _)| key.as_bytes().to_vec()));
        // ISO 32000-2, 14.3.1 prefers the packet, so a title there alone is the input's own.
        info.extend(
            ifpdf_pdfa::packet_keys(doc)
                .into_iter()
                .map(|key| key.as_bytes().to_vec()),
        );
    }
    let boxes = boxes(doc, &definitions, file, &mut warned)?;
    let view = view(doc, &definitions, file, &mut warned)?;
    let groups = bookmarks(doc, &definitions, file, &mut warned)?;

    let mut written: BTreeMap<&str, &str> = BTreeMap::new();
    for (place, definition) in &definitions {
        let keeps = |key: &[u8]| place.key() < own && info.contains(key);
        super::apply(doc, definition, keeps)?;
        for (key, _) in &definition.info {
            if let Ok(name) = std::str::from_utf8(key.as_bytes())
                && !keeps(key.as_bytes())
            {
                written.insert(name, &definition.label);
            }
        }
    }
    packet(doc, &written, &mut warned)?;
    if !boxes.is_empty() {
        // A box partly outside MediaBox is written as given, without a line (D6).
        doc.set_boxes(&boxes)?;
    }
    if !view.is_empty() {
        doc.batch(|batch| {
            let root = batch
                .store()
                .root()
                .ok_or_else(|| Error::new(ifpdf_model::ErrorKind::Malformed, "no catalog"))?;
            batch.edit(root, |put| {
                if let Put::Object(Object::Dict(catalog)) = put {
                    for (key, value) in view {
                        catalog.insert(Name::new(key), value);
                    }
                }
                Ok(())
            })
        })?;
    }
    if !groups.is_empty() {
        outline::insert(doc, groups)?;
    }
    Ok(warned.lines)
}

/// The final values of the Info keys the definitions wrote, into the XMP packet (D5).
fn packet(
    doc: &mut Document,
    written: &BTreeMap<&str, &str>,
    warned: &mut Warned,
) -> Result<(), Error> {
    let info = doc.info().cloned().unwrap_or_default();
    let values: Vec<(&str, Option<&[u8]>)> = written
        .keys()
        .map(|key| match info.get(key.as_bytes()) {
            Some(Object::Str(bytes)) => (*key, Some(&bytes[..])),
            _ => (*key, None),
        })
        .collect();
    if values.is_empty() {
        return Ok(());
    }
    let stayed = ifpdf_pdfa::info_into_packet(doc, &values)
        .map_err(|e| Error::new(ifpdf_model::ErrorKind::Malformed, e.message))?;
    if let (Some(reason), Some(label)) = (stayed, written.values().next()) {
        warned.line(format!(
            "{label}: /DOCINFO is written to Info only: {reason}"
        ));
    }
    Ok(())
}

type Definitions<'d> = [&'d (Place, &'d Definition)];

/// The boxes of `/PAGES`, on the pages without a crop box, and of `/PAGE`, which come over them.
fn boxes(
    doc: &Document,
    definitions: &Definitions<'_>,
    file: &File<'_>,
    warned: &mut Warned,
) -> Result<Vec<(usize, BoxKind, Option<Rect>)>, Error> {
    let mut found: BTreeMap<(usize, BoxKind), Rect> = BTreeMap::new();
    let mut set = |n: usize, kind, rect: &Rect, media: Rect, outside: String| {
        let across = rect.left.max(media.left) < rect.right.min(media.right);
        let up = rect.bottom.max(media.bottom) < rect.top.min(media.top);
        if across && up {
            found.insert((n, kind), *rect);
        } else {
            warned.line(outside);
        }
    };
    let page = |n: usize| match doc.page(n) {
        Some(page) => page.map(Some),
        None => Ok(None),
    };
    let crop = (definitions.iter().rev())
        .find_map(|(_, d)| d.marks.crop.as_ref().map(|crop| (&d.label, crop)));
    if let Some((label, (rect, line))) = crop {
        for n in 1..=doc.page_count() {
            let Some(page) = page(n)? else { continue };
            if page.declared(BoxKind::Crop)?.value.is_none() {
                let text = format!(
                    "{label}:{line}: /CropBox of the /PAGES pdfmark lies outside MediaBox; such \
                     pages keep their boxes"
                );
                set(n, BoxKind::Crop, rect, page.media_box(), text);
            }
        }
    }
    let mut nowhere = None;
    for (place, definition) in definitions {
        for (kind, (rect, line)) in &definition.marks.boxes {
            let Some(n) = file.pages.next(*place) else {
                nowhere.get_or_insert((definition, *line));
                continue;
            };
            let Some(n) = file.own(doc, n) else { continue };
            let Some(page) = page(n)? else { continue };
            let key = match kind {
                BoxKind::Trim => "TrimBox",
                BoxKind::Bleed => "BleedBox",
                _ => "CropBox",
            };
            let text = format!(
                "{}:{line}: /{key} of the /PAGE pdfmark lies outside MediaBox; the page keeps its \
                 boxes",
                definition.label
            );
            set(n, *kind, rect, page.media_box(), text);
        }
    }
    if let Some((definition, line)) = nowhere {
        let text = "no page of an input follows; it changes nothing";
        warned.page("/PAGE", definition, line, text);
    }
    Ok(found
        .into_iter()
        .map(|((n, kind), rect)| (n, kind, Some(rect)))
        .collect())
}

/// The catalog keys of `/DOCVIEW` with their last values, without those the input keeps.
fn view(
    doc: &Document,
    definitions: &Definitions<'_>,
    file: &File<'_>,
    warned: &mut Warned,
) -> Result<BTreeMap<&'static str, Object>, Error> {
    let held = |key: &str| !matches!(doc.catalog().get(key.as_bytes()), None | Some(Object::Null));
    let held = ["PageMode", "PageLayout", "OpenAction"].map(|key| (key, held(key)));
    let mut out = BTreeMap::new();
    for (place, definition) in definitions {
        let wins = |key: &str| {
            place.key() > (file.first, 1) || !held.iter().any(|(name, held)| *name == key && *held)
        };
        let marks = &definition.marks;
        for (key, name) in [("PageMode", &marks.mode), ("PageLayout", &marks.layout)] {
            if let Some(name) = name.as_ref().filter(|_| wins(key)) {
                out.insert(key, Object::Name(name.clone()));
            }
        }
        if let Some((dest, line)) = marks.open.as_ref().filter(|_| wins("OpenAction")) {
            match file.dest(doc, *place, dest)? {
                Ok(Some(dest)) => {
                    out.insert("OpenAction", dest);
                }
                Ok(None) => {}
                Err(reason) => {
                    let text = format!("{reason}; /OpenAction is not set");
                    warned.page("/DOCVIEW", definition, *line, &text);
                }
            }
        }
    }
    Ok(out)
}

/// The `/OUT` items of each definition as a tree by `/Count`, with the number of the top-level
/// bookmarks of the inputs behind it.
fn bookmarks(
    doc: &Document,
    definitions: &Definitions<'_>,
    file: &File<'_>,
    warned: &mut Warned,
) -> Result<Vec<(usize, Vec<outline::New>)>, Error> {
    let mut groups = Vec::new();
    for (place, definition) in definitions {
        let mut items = Vec::new();
        // The items whose children are still to come, and how many.
        let mut open: Vec<(usize, u64)> = Vec::new();
        for (index, item) in definition.marks.out.iter().enumerate() {
            let mut dict = Dict::default();
            dict.insert(Name::new("Title"), Object::Str(item.title.clone()));
            match file.dest(doc, *place, &item.dest)? {
                Ok(Some(dest)) => {
                    dict.insert(Name::new("Dest"), dest);
                }
                Ok(None) => {}
                Err(reason) => {
                    let text = format!("{reason}; the bookmark has no destination");
                    warned.page("/OUT", definition, item.line, &text);
                }
            }
            while open.last().is_some_and(|(_, left)| *left == 0) {
                open.pop();
            }
            let parent = open.last_mut().map(|(parent, left)| {
                *left -= 1;
                *parent
            });
            if item.count != 0 {
                open.push((index, item.count.unsigned_abs()));
            }
            items.push(outline::New {
                dict,
                parent,
                open: item.count > 0,
            });
        }
        if items.is_empty() {
            continue;
        }
        let behind = if place.key() < (file.first, 1) {
            usize::MAX
        } else {
            (file.tops.iter())
                .filter(|(input, _)| (*input, 1) > place.key())
                .map(|(_, count)| count)
                .sum()
        };
        groups.push((behind, items));
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ifpdf_model::{Body, Bytes, Limits, ObjId};

    use super::super::{Context, Run, run_args};
    use super::*;

    fn run(text: &str) -> Result<Run, CliError> {
        let context = Context {
            label: "-c",
            switches: &[],
            cwd: Path::new("."),
            permits: Some(&[]),
        };
        run_args(&[text.to_owned()], &context)
    }

    /// The edits of each key of the four kinds, and each class of refusal. Catches a key dropped in
    /// silence, a broken box or view written as given.
    #[test]
    fn kinds_and_refusals() {
        let marks = |text: &str| run(text).expect(text).definition.marks;
        let square = Corners([1.0, 2.0, 30.0, 40.5]).normalized();
        let crop = marks("[ /CropBox [30 40.5 1 2] /PAGES pdfmark [ /PAGES pdfmark quit");
        assert_eq!(crop.crop, Some((square, 1)));
        let page = marks(
            "[ /CropBox [0 0 9 9] /PAGE pdfmark\n\
             [ /CropBox [1 2 30 40.5] /TrimBox [1 2 30 40.5] /BleedBox [1 2 30 40.5] /PAGE pdfmark",
        );
        let kinds = [BoxKind::Crop, BoxKind::Bleed, BoxKind::Trim];
        assert_eq!(page.boxes, kinds.map(|kind| (kind, (square, 2))).into());

        let name = |name: &str| Object::Name(Name::new(name));
        let xyz = vec![name("XYZ"), Object::Null, Object::Null, Object::Null];
        let out = marks(
            "[ /Title (A) /Page 3 /View [/FitR 1 2 3 4] /Count -2 /OUT pdfmark\n\
             [ /Title (B) /OUT pdfmark",
        );
        let item = |title: &str, page, view, count, line| Bookmark {
            title: title.as_bytes().to_vec(),
            dest: Dest { page, view },
            count,
            line,
        };
        let mut fit = vec![name("FitR")];
        fit.extend((1..=4).map(Object::Int));
        assert_eq!(
            out.out,
            [
                item("A", Page::Number(3), fit, -2, 1),
                item("B", Page::Current, xyz.clone(), 0, 2)
            ]
        );
        let mode = marks("[ /PageMode /UseOutlines /DOCVIEW pdfmark");
        assert_eq!(
            (mode.mode, mode.open),
            (Some(Name::new("UseOutlines")), None)
        );
        let view = marks("[ /PageLayout /OneColumn /Page 2 /DOCVIEW pdfmark");
        assert_eq!(view.layout, Some(Name::new("OneColumn")));
        let page = Page::Number(2);
        assert_eq!(view.open, Some((Dest { page, view: xyz }, 1)));

        for (text, want) in [
            (
                "[ /TrimBox [0 0 1 1] /PAGES pdfmark",
                "/PAGES pdfmark takes /CropBox, not /TrimBox",
            ),
            (
                "[ /MediaBox [0 0 1 1] /PAGE pdfmark",
                "/PAGE pdfmark takes /CropBox, ",
            ),
            (
                "[ /Title (A) /Action /GoTo /OUT pdfmark",
                "/OUT pdfmark takes /Title, ",
            ),
            (
                "[ /Dest /x /DOCVIEW pdfmark",
                "/DOCVIEW pdfmark takes /PageMode, ",
            ),
            (
                "[ /Title (A) /Page /Next /OUT pdfmark",
                "/OUT pdfmark takes /Page with a page",
            ),
            (
                "[ /CropBox [0 0 1] /PAGES pdfmark",
                "rangecheck in /PAGES pdfmark: /CropBox",
            ),
            (
                "[ /CropBox [(a) 0 1] /PAGE pdfmark",
                "rangecheck in /PAGE pdfmark: /CropBox",
            ),
            (
                "[ /CropBox [0 0 1 (1)] /PAGE pdfmark",
                "typecheck in /PAGE pdfmark: /CropBox",
            ),
            (
                "[ /CropBox 5 /PAGES pdfmark",
                "typecheck in /PAGES pdfmark: /CropBox",
            ),
            (
                "[ /Page 1 /OUT pdfmark",
                "rangecheck in /OUT pdfmark: /Title is missing",
            ),
            (
                "[ /Title (A) /Page -1 /OUT pdfmark",
                "rangecheck in /OUT pdfmark: /Page",
            ),
            (
                "[ /Title (A) /View [/XYZ 1 2] /OUT pdfmark",
                "rangecheck in /OUT pdfmark: /View",
            ),
            (
                "[ /View [/FitR 1 2 3 null] /DOCVIEW pdfmark",
                "rangecheck in /DOCVIEW pdfmark: /View",
            ),
            (
                "[ /View [/Fill] /DOCVIEW pdfmark",
                "rangecheck in /DOCVIEW pdfmark: /View",
            ),
            (
                "[ /PageMode /Best /DOCVIEW pdfmark",
                "rangecheck in /DOCVIEW pdfmark: /PageMode",
            ),
            (
                "[ /PageLayout (One) /DOCVIEW pdfmark",
                "typecheck in /DOCVIEW pdfmark: /PageLayout",
            ),
        ] {
            let e = run(text).expect_err(text);
            assert_eq!(e.code, CODE);
            let got = e.text.strip_prefix("-c:1: ").unwrap_or("no label");
            assert!(got.starts_with(want), "{text}: {}", e.text);
        }
    }

    const PACKET: &str = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
        <rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>\
        <dc:creator><rdf:Seq><rdf:li>InA</rdf:li></rdf:Seq></dc:creator>\
        </rdf:Description></rdf:RDF>";

    /// Three pages of two inputs (pages 1 and 2, page 3), a crop on page 1, a bookmark to page 1,
    /// `/PageMode`, the packet `xmp`, no Info.
    fn document(xmp: &str) -> Document {
        let page = |more: &str| format!("<< /Type /Page /Parent 2 0 R {more} >>");
        let bodies: [String; 8] = [
            "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R /PageMode /UseThumbs \
             /Metadata 8 0 R >>"
                .into(),
            "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] /MediaBox [0 0 200 300] >>".into(),
            page("/CropBox [10 10 190 290]"),
            page(""),
            page(""),
            "<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>".into(),
            "<< /Title (In) /Parent 6 0 R /Dest [3 0 R /Fit] >>".into(),
            format!(
                "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream",
                xmp.len()
            ),
        ];
        let pdf = ifpdf_cos::testing::document(&bodies.map(String::into_bytes));
        Document::open(Bytes::from(pdf), &Limits::default()).expect("open")
    }

    /// The document after the programs, each with its number of inputs before it, and the warnings;
    /// `tops`: the bookmarks the second input brought.
    fn applied(xmp: &str, programs: &[(usize, &str)], tops: usize) -> (Document, Vec<String>) {
        let runs: Vec<(usize, Run)> = (programs.iter())
            .map(|(at, text)| (*at, run(text).expect(text)))
            .collect();
        let list: Vec<(Place, &Definition)> = (runs.iter())
            .map(|(at, run)| (Place::Before(*at), &run.definition))
            .collect();
        let file = File {
            pages: &Pages::of(&[(0, 2), (1, 1)]),
            before: 0,
            first: 0,
            tops: &[(1, tops)],
        };
        let mut doc = document(xmp);
        let warnings = apply(&mut doc, &list, &file).expect("apply");
        (doc, warnings)
    }

    fn crops(doc: &Document) -> Vec<Option<[f64; 4]>> {
        (1..=doc.page_count())
            .map(|n| {
                let page = doc.page(n).expect("page").expect("reads");
                let crop = page.declared(BoxKind::Crop).expect("crop").value;
                crop.map(|corners| corners.0)
            })
            .collect()
    }

    fn dict(doc: &Document, id: ObjId) -> Dict {
        match doc.get(id).expect("get").as_deref().map(|p| &p.body) {
            Some(Body::Object(Object::Dict(dict))) => dict.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn link(dict: &Dict, key: &str) -> Option<ObjId> {
        match dict.get(key.as_bytes()) {
            Some(Object::Ref(id)) => Some(*id),
            _ => None,
        }
    }

    /// The items under `parent` as `title count >page`, a level in brackets; the links back are
    /// checked on the way.
    fn level(doc: &Document, parent: ObjId) -> String {
        let up = dict(doc, parent);
        let (mut out, mut before) = (Vec::new(), None);
        let mut next = link(&up, "First");
        while let Some(id) = next {
            let item = dict(doc, id);
            assert_eq!(link(&item, "Parent"), Some(parent));
            assert_eq!(link(&item, "Prev"), before);
            let Some(Object::Str(title)) = item.get(b"Title") else {
                panic!("no title")
            };
            let mut line = text(title);
            if let Some(Object::Int(n)) = item.get(b"Count") {
                line += &format!(" {n}");
            }
            if let Some(Object::Array(dest)) = item.get(b"Dest") {
                let page = (1..=doc.page_count()).find(|n| {
                    let page = doc.page_value(*n).expect("page").expect("reads");
                    page.id().map(Object::Ref).as_ref() == dest.first()
                });
                line += &format!(" >{}", page.expect("a page of the document"));
            }
            if item.contains_key(b"First") {
                line += &level(doc, id);
            }
            out.push(line);
            before = Some(id);
            next = link(&item, "Next");
        }
        assert_eq!(link(&up, "Last"), before);
        format!("[{}]", out.join(", "))
    }

    /// The bookmarks and `/Count` of the root.
    fn outline(doc: &Document) -> (String, Option<Object>) {
        let root = link(doc.catalog(), "Outlines").expect("outlines");
        (level(doc, root), dict(doc, root).get(b"Count").cloned())
    }

    /// T3. Catches the default crop over a page's own, `/Count` of children instead of shown items,
    /// a dangling destination, the value of the input lost or kept on the wrong side, the value of
    /// an earlier mark taken for the input's own.
    #[test]
    fn applied_to_a_document() {
        let own = Some([10.0, 10.0, 190.0, 290.0]);
        let (a, b) = (
            Some([20.0, 20.0, 120.0, 120.0]),
            Some([5.0, 5.0, 50.0, 50.0]),
        );
        let pages = |b: &str| format!("[ /CropBox [{b}] /PAGES pdfmark ");
        let page = |b: &str| format!("[ /CropBox [{b}] /PAGE pdfmark ");
        let (big, small, off) = ("20 20 120 120", "5 5 50 50", "400 400 500 500");

        let (doc, lines) = applied(PACKET, &[(0, &pages(big))], 0);
        assert_eq!((crops(&doc), lines.len()), (vec![own, a, a], 0));
        // `/PAGE` stays over a later `/PAGES`; between the inputs it means page 3.
        let programs = [(1, &page(small)[..]), (2, &pages(big))];
        assert_eq!(crops(&applied(PACKET, &programs, 0).0), [own, a, b]);
        let (doc, lines) = applied(
            PACKET,
            &[(0, &(page(off) + &pages(off))), (2, &page(big))],
            0,
        );
        assert_eq!(crops(&doc), [own, None, None]);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].contains("-c:1: /CropBox of the /PAGES pdfmark"));
        assert!(lines[1].contains("-c:1: /CropBox of the /PAGE pdfmark"));
        assert!(lines[2].contains("-c:1: /PAGE pdfmark: no page of an input follows"));

        // A shows B, closed over C and D, in the last row open; E runs past the end.
        let tree = "[ /Title (A) /Page 1 /Count 1 /OUT pdfmark \
            [ /Title (B) /Page 2 /Count -2 /OUT pdfmark [ /Title (C) /Page 0 /OUT pdfmark \
            [ /Title (D) /Page 9 /OUT pdfmark [ /Title (E) /Count 3 /OUT pdfmark \
            [ /Title (F) /Page 8 /OUT pdfmark";
        let open = tree.replace("/Count -2", "/Count 2");
        for (at, tops, page, before, tree, (a, b, root)) in [
            (0, 0, " >1", false, tree, (1, -2, 5)),
            (1, 0, " >3", true, tree, (1, -2, 5)),
            (1, 1, " >3", false, tree, (1, -2, 5)),
            (2, 1, "", true, tree, (1, -2, 5)),
            (2, 1, "", true, &open, (3, 2, 7)),
        ] {
            let (doc, lines) = applied(PACKET, &[(at, tree)], tops);
            let new = format!("A {a} >1[B {b} >2[C, D]], E 1{page}[F]");
            let want = match before {
                true => format!("[In >1, {new}]"),
                false => format!("[{new}, In >1]"),
            };
            assert_eq!(outline(&doc), (want, Some(Object::Int(root))));
            assert_eq!(lines.len(), 1, "one line of the kind: {lines:?}");
            assert!(lines[0].contains("/OUT pdfmark: page 9 is behind the last page, 3"));
        }

        let view = "[ /PageMode /UseOutlines /PageLayout /OneColumn /View [/Fit] /DOCVIEW pdfmark";
        for (at, mode, opens) in [(0, "UseThumbs", Some(1)), (2, "UseOutlines", None)] {
            let (doc, lines) = applied(PACKET, &[(at, view)], 0);
            let name = |key: &str| doc.catalog().get(key.as_bytes()).cloned();
            assert_eq!(name("PageMode"), Some(Object::Name(Name::new(mode))));
            assert_eq!(
                name("PageLayout"),
                Some(Object::Name(Name::new("OneColumn")))
            );
            let want = opens.map(|n| {
                let id = doc.page_value(n).expect("page").expect("reads").id();
                let fit = Object::Name(Name::new("Fit"));
                Object::Array(vec![Object::Ref(id.expect("id")), fit])
            });
            assert_eq!(name("OpenAction"), want);
            assert_eq!(lines.is_empty(), want.is_some(), "{lines:?}");
        }

        // Two definitions before the input: the later one wins, the input holds neither title.
        let title = |t: &str| format!("[ /Title ({t}) /DOCINFO pdfmark ");
        let one = title("One") + &pages(small) + &page(small);
        let two = title("Two") + &pages(big);
        let (doc, _) = applied(PACKET, &[(0, &one), (0, &two)], 0);
        let kept = |doc: &Document| doc.info().and_then(|info| info.get(b"Title")).cloned();
        assert_eq!(kept(&doc), Some(Object::Str(b"Two".to_vec())));
        assert_eq!(crops(&doc), [b, a, a]);
        let xmp = packet_of(&doc);
        assert!(xmp.contains("Two") && !xmp.contains("One"), "{xmp}");

        // A title in the packet alone is the input's own.
        let titled = PACKET.replace(
            "<dc:creator>",
            "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>InT</rdf:li></rdf:Alt></dc:title>\
             <dc:creator>",
        );
        let (doc, _) = applied(&titled, &[(0, &title("New"))], 0);
        assert_eq!((kept(&doc), packet_of(&doc)), (None, titled));
    }

    fn packet_of(doc: &Document) -> String {
        let id = link(doc.catalog(), "Metadata").expect("packet");
        let parsed = doc.get(id).expect("get").expect("present");
        let Body::Stream(stream) = &parsed.body else {
            panic!("a stream")
        };
        let mut data = Vec::new();
        let mut work = ifpdf_cos::filter::Work::new(1 << 16);
        doc.store()
            .decode(stream, 1 << 16, &mut work, |block| {
                data.extend_from_slice(block)
            })
            .expect("decoded");
        String::from_utf8(data).expect("UTF-8")
    }
}
