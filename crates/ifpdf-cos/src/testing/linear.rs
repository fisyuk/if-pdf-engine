//! A checker of linearized files by ISO 32000-2, Annex F. It shares no code with the writer: it
//! starts from the linearization dictionary, reads both tables and every hint table by itself and
//! compares them with the objects; only the values of objects come from the reader. Each item of a
//! hint table is read to a byte boundary, as Adobe writes them, not as F.4.1 says.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::Bytes;
use crate::error::Limits;
use crate::file::File;
use crate::filter::Work;
use crate::object::{Body, Dict, ObjId, Object};

/// What a test asserts on beyond "no error".
#[derive(Debug, Default)]
pub struct Checked {
    /// The keys of the hint stream but `/S`.
    pub tables: BTreeSet<String>,
    /// The objects of each generic table, by its key.
    pub groups: BTreeMap<String, Vec<u32>>,
    /// The objects of every page, the first page of the file first.
    pub pages: Vec<Vec<u32>>,
    /// The objects of part 8.
    pub shared: Vec<u32>,
    /// Per page the objects of the entries it refers to.
    pub references: Vec<Vec<u32>>,
    /// The embedded file streams of the `B` table.
    pub files: Vec<u32>,
    /// Per thumbnail entry its objects; the thumbnail shared objects.
    pub thumbs: Vec<Vec<u32>>,
    pub thumbs_shared: Vec<u32>,
    /// `/P`.
    pub first: usize,
}

type Fail<T> = Result<T, String>;

macro_rules! ensure {
    ($condition:expr, $($text:tt)+) => {
        if !$condition {
            return Err(format!($($text)+));
        }
    };
}

struct Reader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl Reader<'_> {
    fn get(&mut self, width: u64) -> Fail<u64> {
        ensure!(width <= 32, "a field of {width} bits");
        let mut value = 0;
        for _ in 0..width {
            let byte = self.bytes.get(self.bit / 8).ok_or("a hint table is cut")?;
            value = value << 1 | u64::from(byte >> (7 - self.bit % 8) & 1);
            self.bit += 1;
        }
        Ok(value)
    }

    fn list(&mut self, count: usize, width: u64) -> Fail<Vec<u64>> {
        (0..count).map(|_| self.get(width)).collect()
    }

    fn row(&mut self) {
        self.bit = self.bit.next_multiple_of(8);
    }

    /// An item of all entries, and the rest of its last byte.
    fn many(&mut self, count: usize, width: u64) -> Fail<Vec<u64>> {
        let values = self.list(count, width);
        self.row();
        values
    }

    /// The table ends in this byte.
    fn end(&self) -> usize {
        self.bit.div_ceil(8)
    }
}

/// Every reference inside a value.
fn references(value: &Object, found: &mut impl FnMut(ObjId)) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Object::Ref(id) => found(*id),
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}

/// The attributes a page may inherit in an ordinary file (7.7.3.4).
const ATTRIBUTES: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

struct Checker {
    file: File,
    /// Object number → its bytes in the file.
    extents: BTreeMap<u32, Range<usize>>,
    hint: Range<usize>,
}

/// A line of digits at `at`; the position after the number.
fn number(bytes: &[u8], at: usize) -> Fail<(usize, usize)> {
    let digits = bytes.get(at..).unwrap_or_default();
    let length = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(digits.get(..length).unwrap_or_default())
        .ok()
        .and_then(|text| text.parse().ok())
        .map(|value| (value, at + length))
        .ok_or_else(|| format!("no number at {at}"))
}

fn space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(|b| b.is_ascii_whitespace()) {
        at += 1;
    }
    at
}

/// The first number, the rows (offset, in use) and the position of the first row.
type Table = (u32, Vec<(usize, bool)>, usize);

/// A classic table of one subsection.
fn table(bytes: &[u8], at: usize) -> Fail<Table> {
    ensure!(bytes.get(at..at + 4) == Some(b"xref"), "no xref at {at}");
    let (first, next) = number(bytes, space(bytes, at + 4))?;
    let (count, next) = number(bytes, space(bytes, next))?;
    let start = space(bytes, next);
    let mut rows = Vec::new();
    for index in 0..count {
        let at = start + index * 20;
        let row = bytes.get(at..at + 20).ok_or("a cut table")?;
        ensure!(
            matches!(row.get(17), Some(b'n' | b'f')),
            "row {index} at {at}"
        );
        rows.push((number(row, 0)?.0, row.get(17) == Some(&b'n')));
    }
    let end = space(bytes, start + count * 20);
    let trailer = bytes.get(end..end + 7) == Some(b"trailer");
    ensure!(trailer, "the table at {at} is not one subsection");
    Ok((
        u32::try_from(first).map_err(|e| e.to_string())?,
        rows,
        start,
    ))
}

impl Checker {
    fn value(&self, number: u32) -> Fail<Option<Object>> {
        let parsed = self
            .file
            .get(ObjId::new(number, 0))
            .map_err(|e| e.to_string())?;
        Ok(parsed.map(|parsed| match &parsed.body {
            Body::Object(object) => object.clone(),
            Body::Stream(stream) => Object::Dict(stream.dict.clone()),
        }))
    }

    fn stream(&self, number: u32) -> bool {
        let parsed = self.file.get(ObjId::new(number, 0)).ok().flatten();
        parsed.is_some_and(|parsed| matches!(parsed.body, Body::Stream(_)))
    }

    fn resolve(&self, value: Option<&Object>) -> Fail<Option<Object>> {
        match value {
            Some(Object::Ref(id)) => self.value(id.num),
            other => Ok(other.cloned()),
        }
    }

    fn dict(&self, value: Option<&Object>) -> Fail<Dict> {
        Ok(match self.resolve(value)? {
            Some(Object::Dict(dict)) => dict,
            _ => Dict::default(),
        })
    }

    fn items(&self, value: Option<&Object>) -> Fail<Vec<Object>> {
        Ok(match self.resolve(value)? {
            Some(Object::Array(items)) => items,
            Some(Object::Null) | None => Vec::new(),
            Some(other) => vec![other],
        })
    }

    fn at(&self, number: u32) -> Fail<Range<usize>> {
        let extent = self.extents.get(&number).cloned();
        extent.ok_or_else(|| format!("object {number} is in no table"))
    }

    /// A position of a hint table is counted without the hint stream (F.4.1).
    fn real(&self, position: u64) -> usize {
        let position = usize::try_from(position).unwrap_or(usize::MAX);
        if position < self.hint.start {
            position
        } else {
            position + self.hint.len()
        }
    }

    /// `count` objects from `first` lie together from `position` over `length` bytes.
    fn together(
        &self,
        what: &str,
        first: u64,
        position: u64,
        count: u64,
        length: u64,
    ) -> Fail<Vec<u32>> {
        if count == 0 {
            ensure!(length == 0, "{what}: no objects of {length} bytes");
            return Ok(Vec::new());
        }
        let first = u32::try_from(first).map_err(|e| e.to_string())?;
        let count = u32::try_from(count).map_err(|e| e.to_string())?;
        let numbers: Vec<u32> = (first..first + count).collect();
        let mut at = self.real(position);
        let end = at + usize::try_from(length).map_err(|e| e.to_string())?;
        for number in &numbers {
            let extent = self.at(*number)?;
            ensure!(
                extent.start == at,
                "{what}: object {number} is at {}, the table says {at}",
                extent.start
            );
            at = extent.end;
        }
        ensure!(at == end, "{what}: ends at {at}, the table says {end}");
        Ok(numbers)
    }

    /// All a page refers to, to any depth, but page tree nodes, other pages, thumbnails, the field
    /// above a widget, the ring and the thread of a bead (F.3.7, F.3.10).
    fn reached(&self, page: u32, pages: &BTreeSet<u32>) -> Fail<BTreeSet<u32>> {
        let mut found = BTreeSet::new();
        let dict = self.dict(Some(&Object::Ref(ObjId::new(page, 0))))?;
        let special = |key: &[u8]| -> Fail<BTreeSet<u32>> {
            let items = self.items(dict.get(key))?;
            Ok(items
                .iter()
                .filter_map(Object::as_ref_id)
                .map(|id| id.num)
                .collect())
        };
        let (annotations, beads) = (special(b"Annots")?, special(b"B")?);
        let mut stack: Vec<Object> = Vec::new();
        for (key, value) in dict.iter() {
            if !matches!(key.as_bytes(), b"Parent" | b"Thumb") {
                stack.push(value.clone());
            }
        }
        while let Some(value) = stack.pop() {
            match value {
                Object::Ref(id) => {
                    if pages.contains(&id.num) || found.contains(&id.num) {
                        continue;
                    }
                    let Some(mut value) = self.value(id.num)? else {
                        continue;
                    };
                    if let Object::Dict(dict) = &mut value {
                        let kind = dict
                            .get(b"Type")
                            .and_then(Object::as_name)
                            .map(<[u8]>::to_vec);
                        if matches!(kind.as_deref(), Some(b"Pages" | b"DPart" | b"Catalog")) {
                            continue;
                        }
                        if annotations.contains(&id.num) {
                            dict.remove(b"Parent");
                        }
                        if beads.contains(&id.num) {
                            for key in [b"N", b"V", b"T", b"P"] {
                                dict.remove(key);
                            }
                        }
                    }
                    found.insert(id.num);
                    stack.push(value);
                }
                Object::Array(items) => stack.extend(items),
                Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value.clone())),
                _ => {}
            }
        }
        Ok(found)
    }

    /// The pages in page order. A page has itself every attribute a node above it has (F.3.10).
    fn pages(&self, catalog: &Dict) -> Fail<Vec<u32>> {
        let mut pages = Vec::new();
        let root = catalog.get(b"Pages").cloned();
        let mut stack: Vec<(Object, BTreeSet<&str>)> = root
            .map(|root| (root, BTreeSet::new()))
            .into_iter()
            .collect();
        while let Some((value, mut above)) = stack.pop() {
            let dict = self.dict(Some(&value))?;
            let own = |key: &&str| dict.contains_key(key.as_bytes());
            if dict.contains_key(b"Kids") {
                above.extend(ATTRIBUTES.iter().filter(|key| own(key)));
                let kids = self.items(dict.get(b"Kids"))?.into_iter().rev();
                stack.extend(kids.map(|kid| (kid, above.clone())));
            } else if let Object::Ref(id) = value {
                let inherited = above.iter().find(|key| !own(key));
                ensure!(
                    inherited.is_none(),
                    "page {} inherits {inherited:?}",
                    id.num
                );
                pages.push(id.num);
            }
        }
        Ok(pages)
    }

    /// The outline by F.3.10: as displayed, then what the closed items hide.
    fn outline(&self, catalog: &Dict) -> Fail<Vec<u32>> {
        fn below(this: &Checker, dict: &Dict, open: bool, out: &mut Vec<(u32, bool)>) -> Fail<()> {
            let mut next = dict.get(b"First").and_then(Object::as_ref_id);
            while let Some(id) = next {
                let item = this.dict(Some(&Object::Ref(id)))?;
                out.push((id.num, open));
                let closed = item.get(b"Count").and_then(Object::as_int).unwrap_or(0) < 0;
                below(this, &item, open && !closed, out)?;
                next = item.get(b"Next").and_then(Object::as_ref_id);
            }
            Ok(())
        }
        let mut all = Vec::new();
        below(self, &self.dict(catalog.get(b"Outlines"))?, true, &mut all)?;
        let part = |open: bool| {
            all.iter()
                .filter(move |item| item.1 == open)
                .map(|item| item.0)
        };
        Ok(part(true).chain(part(false)).collect())
    }
}

/// Every rule of Annex F that the bytes alone show; the first broken one is the error.
pub fn check(bytes: &[u8]) -> Result<Checked, String> {
    let file =
        File::open(Bytes::from(bytes.to_vec()), &Limits::default()).map_err(|e| e.to_string())?;

    // Part 2, by the first object of the file and not by a table.
    let head = bytes.get(..bytes.len().min(1024)).unwrap_or_default();
    let mark = head
        .windows(4)
        .position(|w| w == b" obj")
        .ok_or("no object in 1024 bytes")?;
    let line = head.get(..mark).unwrap_or_default();
    let start = line
        .iter()
        .rposition(|b| matches!(b, b'\n' | b'\r'))
        .map_or(0, |at| at + 1);
    let (lin, _) = number(bytes, start)?;
    let lin = u32::try_from(lin).map_err(|e| e.to_string())?;
    let end = head
        .windows(6)
        .position(|w| w == b"endobj")
        .ok_or("the linearization dictionary does not end in 1024 bytes")?;
    let Some(Object::Dict(dict)) = file
        .get(ObjId::new(lin, 0))
        .map_err(|e| e.to_string())?
        .and_then(|parsed| match &parsed.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(_) => None,
        })
    else {
        return Err(String::from("the first object is no dictionary"));
    };
    ensure!(dict.contains_key(b"Linearized"), "no /Linearized");
    let entry = |key: &str| -> Fail<usize> {
        dict.get(key.as_bytes())
            .and_then(Object::as_int)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| format!("/{key} is no direct number"))
    };
    ensure!(
        entry("L")? == bytes.len(),
        "/L {} of {}",
        entry("L")?,
        bytes.len()
    );
    let Some(Object::Array(hint)) = dict.get(b"H") else {
        return Err(String::from("no /H"));
    };
    let hint: Vec<usize> = hint
        .iter()
        .filter_map(|value| usize::try_from(value.as_int()?).ok())
        .collect();
    let [hint_at, hint_length] = hint[..] else {
        return Err(format!(
            "/H {hint:?}: an overflow hint stream is not read here"
        ));
    };
    let first = if dict.contains_key(b"P") {
        entry("P")?
    } else {
        0
    };

    // Parts 3 and 11.
    let first_table = space(bytes, end + 6);
    let (from, first_rows, _) = table(bytes, first_table)?;
    let trailer = file
        .index()
        .revisions
        .first()
        .ok_or("no section")?
        .trailer
        .clone();
    let main = trailer
        .get(b"Prev")
        .and_then(Object::as_int)
        .ok_or("no /Prev")?;
    let main = usize::try_from(main).map_err(|e| e.to_string())?;
    let (zero, main_rows, main_start) = table(bytes, main)?;
    ensure!(
        zero == 0 && main_rows.first().is_some_and(|row| !row.1),
        "the main table begins at 0 with a free entry"
    );
    ensure!(
        entry("T")? + 1 == main_start,
        "/T {} of rows at {main_start}",
        entry("T")?
    );
    ensure!(
        main_rows.iter().skip(1).all(|row| row.1),
        "a free entry in the main table"
    );
    ensure!(
        first_rows.iter().all(|row| row.1),
        "a free entry in the first table"
    );
    ensure!(
        from as usize == main_rows.len(),
        "the first table begins at {from}"
    );
    let size = main_rows.len() + first_rows.len();
    ensure!(
        trailer.get(b"Size").and_then(Object::as_int) == i64::try_from(size).ok(),
        "/Size is not {size}"
    );
    let last = bytes
        .windows(9)
        .rposition(|w| w == b"startxref")
        .ok_or("no startxref")?;
    ensure!(
        number(bytes, space(bytes, last + 9))?.0 == first_table,
        "startxref is not the first table"
    );

    // The bytes of the objects: up to the next object, a table or the end of the bodies.
    let mut starts: Vec<(usize, u32)> = Vec::new();
    for (number, row) in (0u32..)
        .zip(&main_rows)
        .skip(1)
        .chain((from..).zip(&first_rows))
    {
        starts.push((row.0, number));
    }
    starts.sort_unstable();
    let mut extents = BTreeMap::new();
    for (index, &(at, object)) in starts.iter().enumerate() {
        ensure!(
            number(bytes, at)?.0 == object as usize,
            "object {object} is not at {at}"
        );
        let next = starts.get(index + 1).map_or(main, |next| next.0);
        let end = if at < first_table { first_table } else { next };
        extents.insert(object, at..end);
    }
    let this = Checker {
        file,
        extents,
        hint: hint_at..hint_at + hint_length,
    };
    let hint_number = from + u32::try_from(first_rows.len()).unwrap_or(0) - 1;
    ensure!(
        lin == from,
        "the linearization dictionary is object {lin}, not {from}"
    );
    ensure!(
        this.at(hint_number)? == this.hint,
        "/H is not object {hint_number}, the last one"
    );
    for &(_, number) in &starts {
        let mut bad = false;
        if let Some(value) = this.value(number)? {
            references(&value, &mut |id| {
                bad |= [lin, hint_number].contains(&id.num)
            });
        }
        ensure!(
            !bad,
            "object {number} refers to the hint stream or the linearization dictionary"
        );
    }

    let catalog = this.dict(trailer.get(b"Root"))?;
    let root = trailer
        .get(b"Root")
        .and_then(Object::as_ref_id)
        .ok_or("no /Root")?;
    let pages = this.pages(&catalog)?;
    ensure!(entry("N")? == pages.len(), "/N of {} pages", pages.len());
    let first_page = u32::try_from(entry("O")?).map_err(|e| e.to_string())?;
    ensure!(
        pages.get(first) == Some(&first_page),
        "/O is not page {first}"
    );
    // F.3.7: the first page has the required attributes itself.
    let dict = this.dict(Some(&Object::Ref(ObjId::new(first_page, 0))))?;
    for key in ["Resources", "MediaBox"] {
        ensure!(
            dict.contains_key(key.as_bytes()),
            "the first page has no /{key}"
        );
    }
    let mut order = vec![first_page];
    order.extend(pages.iter().copied().filter(|page| *page != first_page));

    // The hint stream.
    let parsed = this
        .file
        .get(ObjId::new(hint_number, 0))
        .map_err(|e| e.to_string())?;
    let Some(Body::Stream(stream)) = parsed.as_ref().map(|parsed| &parsed.body) else {
        return Err(String::from("the hint stream is no stream"));
    };
    let mut data = Vec::new();
    this.file
        .decode(stream, 1 << 28, &mut Work::new(1 << 28), |part| {
            data.extend_from_slice(part)
        })
        .map_err(|e| e.to_string())?;
    let data = &data[..];
    let mut tables: Vec<(usize, String)> = vec![(0, String::new())];
    for (key, value) in stream.dict.iter() {
        let key = String::from_utf8_lossy(key.as_bytes()).into_owned();
        if key.len() == 1 {
            let at = value.as_int().and_then(|at| usize::try_from(at).ok());
            tables.push((at.ok_or("a table without a position")?, key));
        }
    }
    let mut out = Checked {
        first,
        ..Checked::default()
    };
    let find = |wanted: &str| {
        tables
            .iter()
            .find(|(_, key)| key == wanted)
            .map(|(at, _)| *at)
    };
    let read = |at: usize| Reader {
        bytes: data,
        bit: at * 8,
    };
    let mut ends = Vec::new();

    // The shared object table first: the pages refer to it.
    let mut r = read(find("S").ok_or("no /S")?);
    let (part8, part8_at) = (r.get(32)?, r.get(32)?);
    let (first_groups, all_groups) = (r.get(32)? as usize, r.get(32)? as usize);
    let count_width = r.get(16)?;
    let least = r.get(32)?;
    let length_width = r.get(16)?;
    ensure!(
        first_groups <= all_groups,
        "{first_groups} of {all_groups} entries"
    );
    let lengths = r.many(all_groups, length_width)?;
    ensure!(
        r.many(all_groups, 1)?.iter().all(|flag| *flag == 0),
        "a signature is not read here"
    );
    let counts = r.many(all_groups, count_width)?;
    ends.push(r.end());
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut place = (u64::from(first_page), 0u64);
    for (index, (length, count)) in lengths.iter().zip(&counts).enumerate() {
        if index == 0 {
            // Without the hint stream if it stands before the page.
            let at = this.at(first_page)?.start;
            place.1 = (at - if at >= this.hint.end { hint_length } else { 0 }) as u64;
        }
        if index == first_groups {
            place = (part8, part8_at);
        }
        let numbers = this.together(
            &format!("shared entry {index}"),
            place.0,
            place.1,
            count + 1,
            length + least,
        )?;
        place = (place.0 + count + 1, place.1 + length + least);
        groups.push(numbers);
    }
    out.shared = groups
        .iter()
        .skip(first_groups)
        .flatten()
        .copied()
        .collect();

    // The page offset table.
    let mut r = read(0);
    let least_objects = r.get(32)?;
    let page_at = r.get(32)?;
    let objects_width = r.get(16)?;
    let least_length = r.get(32)?;
    let length_width = r.get(16)?;
    let least_start = r.get(32)?;
    let start_width = r.get(16)?;
    let least_content = r.get(32)?;
    let content_width = r.get(16)?;
    let (count_width, entry_width, place_width) = (r.get(16)?, r.get(16)?, r.get(16)?);
    let denominator = r.get(16)?;
    let count = order.len();
    let objects = r.many(count, objects_width)?;
    let lengths = r.many(count, length_width)?;
    let shared_counts = r.many(count, count_width)?;
    ensure!(
        shared_counts.first() == Some(&0),
        "the first page lists shared objects"
    );
    let mut entries = Vec::new();
    for count in &shared_counts {
        entries.push(r.list(*count as usize, entry_width)?);
    }
    r.row();
    for count in &shared_counts {
        let places = r.list(*count as usize, place_width)?;
        ensure!(
            places.iter().all(|place| *place <= denominator + 1),
            "a numerator over {denominator}"
        );
    }
    r.row();
    let content_starts = r.many(count, start_width)?;
    let contents = r.many(count, content_width)?;
    ends.push(r.end());
    ensure!(
        this.real(page_at) == this.at(first_page)?.start,
        "the first page is not at {page_at}"
    );
    let set: BTreeSet<u32> = pages.iter().copied().collect();
    let mut reached = BTreeMap::new();
    for &page in &order {
        reached.insert(page, this.reached(page, &set)?);
    }
    let mut place = (1u64, 0u64);
    let first_end = this.real(page_at + least_length + lengths.first().copied().unwrap_or(0));
    ensure!(
        entry("E")? == first_end,
        "/E {} and the first page to {first_end}",
        entry("E")?
    );
    for (index, &page) in order.iter().enumerate() {
        let pick = |values: &[u64], least: u64| values.get(index).copied().unwrap_or(0) + least;
        let (count, length) = (pick(&objects, least_objects), pick(&lengths, least_length));
        if index == 1 {
            let at = this.at(1)?.start;
            place.1 = (at - if at >= this.hint.end { hint_length } else { 0 }) as u64;
        }
        let at = if index == 0 {
            (first_page.into(), page_at)
        } else {
            place
        };
        let own = this.together(&format!("page entry {index}"), at.0, at.1, count, length)?;
        if index > 0 {
            place = (place.0 + count, place.1 + length);
        }
        ensure!(
            own.first() == Some(&page),
            "entry {index} begins with {:?}, not {page}",
            own.first()
        );
        let own_set: BTreeSet<u32> = own.iter().copied().collect();
        let named: BTreeSet<u32> = entries
            .get(index)
            .into_iter()
            .flatten()
            .map(|entry| {
                groups
                    .get(*entry as usize)
                    .ok_or(format!("no shared entry {entry}"))
            })
            .collect::<Fail<Vec<_>>>()?
            .into_iter()
            .flatten()
            .copied()
            .collect();
        let all = reached.get(&page).ok_or("no page")?;
        for number in all {
            let early = this.at(*number)?.end <= this.hint.start.min(this.at(first_page)?.start);
            ensure!(
                own_set.contains(number) || named.contains(number) || early,
                "page {page} needs {number}, which is neither its own nor listed"
            );
        }
        if index > 0 {
            for number in own.iter().filter(|number| **number != page) {
                ensure!(
                    all.contains(number),
                    "page {page} has {number} and does not need it"
                );
                let other = reached
                    .iter()
                    .find(|(other, all)| **other != page && all.contains(number));
                ensure!(
                    other.is_none(),
                    "{number} of page {page} is needed by {other:?}"
                );
            }
            for number in &named {
                ensure!(
                    all.contains(number),
                    "page {page} lists {number} and does not need it"
                );
            }
        }
        // The contents of its own: from the first to the last stream.
        let dict = this.dict(Some(&Object::Ref(ObjId::new(page, 0))))?;
        let mut streams = Vec::new();
        let value = dict.get(b"Contents");
        match value {
            Some(Object::Ref(id)) if this.stream(id.num) => streams.push(id.num),
            _ => streams.extend(
                this.items(value)?
                    .iter()
                    .filter_map(Object::as_ref_id)
                    .map(|id| id.num),
            ),
        }
        streams.retain(|number| own_set.contains(number));
        let (start, length) = (
            pick(&content_starts, least_start),
            pick(&contents, least_content),
        );
        let base = this.at(page)?.start;
        let expected = match (streams.first(), streams.last()) {
            (Some(first), Some(last)) => {
                let (first, last) = (this.at(*first)?, this.at(*last)?);
                (first.start - base, last.end - first.start)
            }
            _ => (0, 0),
        };
        ensure!(
            (start as usize, length as usize) == expected,
            "contents of page {page} at {start}, {length} long, not {expected:?}"
        );
        out.pages.push(own);
        out.references.push(named.into_iter().collect());
    }

    // The entries of the first page (F.4.3) and part 8.
    let first_objects = out.pages.first().cloned().unwrap_or_default();
    let listed: Vec<u32> = groups
        .iter()
        .take(first_groups)
        .flatten()
        .copied()
        .collect();
    ensure!(
        listed == first_objects,
        "the first page has {first_objects:?}, its entries {listed:?}"
    );
    for group in groups.iter().take(first_groups) {
        let shared = |number: &u32| {
            order.len() == 1
                || reached
                    .iter()
                    .any(|(page, all)| *page != first_page && all.contains(number))
        };
        ensure!(
            group.len() == 1 || !group.iter().any(shared),
            "the entry {group:?} of the first page holds a shared object"
        );
    }
    for number in &out.shared {
        let users = reached.values().filter(|all| all.contains(number)).count();
        ensure!(users > 1, "{number} of part 8 is needed by {users} pages");
    }

    // Threads and beads (F.3.5, F.3.7 b).
    let mut informed = false;
    for thread in this.items(catalog.get(b"Threads"))? {
        let id = thread.as_ref_id().ok_or("a direct thread")?;
        ensure!(
            this.at(id.num)?.end <= this.at(first_page)?.start,
            "thread {} is not in part 4",
            id.num
        );
        let dict = this.dict(Some(&thread))?;
        informed |= matches!(dict.get(b"I"), Some(Object::Ref(_)));
        let start = dict.get(b"F").and_then(Object::as_ref_id);
        let mut next = start;
        while let Some(bead) = next {
            let dict = this.dict(Some(&Object::Ref(bead)))?;
            ensure!(
                dict.get(b"T").and_then(Object::as_ref_id) == Some(id),
                "bead {} without /T",
                bead.num
            );
            next = dict
                .get(b"N")
                .and_then(Object::as_ref_id)
                .filter(|next| Some(*next) != start);
        }
    }

    let in_pages: BTreeSet<u32> = out
        .pages
        .iter()
        .chain([&out.shared])
        .flatten()
        .copied()
        .collect();
    // The other tables: each where Table F.2 asks for it.
    let names = this.dict(catalog.get(b"Names"))?;
    let indirect = |value: Option<&Object>| matches!(value, Some(Object::Ref(_)));
    let destinations =
        !this.dict(catalog.get(b"Dests"))?.is_empty() || names.contains_key(b"Dests");
    let form = this.dict(catalog.get(b"AcroForm"))?;
    let has_form = !this.items(form.get(b"Fields"))?.is_empty();
    let thumbs: Vec<(usize, u32)> = pages
        .iter()
        .enumerate()
        .filter_map(|(index, page)| {
            let dict = this.dict(Some(&Object::Ref(ObjId::new(*page, 0)))).ok()?;
            Some((index, dict.get(b"Thumb")?.as_ref_id()?.num))
        })
        .collect();
    for (key, wanted) in [
        ("O", indirect(catalog.get(b"Outlines"))),
        ("A", informed),
        ("E", destinations),
        ("I", indirect(trailer.get(b"Info"))),
        ("V", has_form),
        ("C", indirect(catalog.get(b"StructTreeRoot"))),
        ("R", names.contains_key(b"Renditions")),
        ("T", !thumbs.is_empty()),
    ] {
        // A category whose objects all stand with the pages has no table: Table F.9 asks for the
        // first object and has none to name.
        let absent = find(key).is_none() && this.nothing_else(key, &catalog, &in_pages)?;
        ensure!(
            find(key).is_some() == wanted || wanted && absent,
            "table {key}: needed {wanted}"
        );
    }
    let file_streams = this.embedded(&starts)?;
    for (at, key) in tables
        .iter()
        .filter(|(_, key)| !key.is_empty() && key != "S")
    {
        out.tables.insert(key.clone());
        let mut r = read(*at);
        match key.as_str() {
            "O" | "A" | "E" | "I" | "L" | "V" | "C" | "R" => {
                let (first, position, count, length) =
                    (r.get(32)?, r.get(32)?, r.get(32)?, r.get(32)?);
                ensure!(count > 0, "table {key} of no objects");
                let numbers =
                    this.together(&format!("table {key}"), first, position, count, length)?;
                let foreign = numbers.iter().find(|number| {
                    let part6 = key == "O" && first_objects.contains(number);
                    !part6
                        && (out.shared.contains(number)
                            || out.pages.iter().any(|page| page.contains(number)))
                });
                ensure!(foreign.is_none(), "table {key} holds {foreign:?} of a page");
                if matches!(key.as_str(), "V" | "C" | "R") {
                    let count = r.get(32)? as usize;
                    let width = r.get(16)?;
                    let listed: BTreeSet<u64> = r.many(count, width)?.into_iter().collect();
                    let mut needed = BTreeSet::new();
                    for number in &numbers {
                        let mut refs = Vec::new();
                        if let Some(value) = this.value(*number)? {
                            references(&value, &mut |id| refs.push(id.num));
                        }
                        for target in refs.iter().filter(|target| **target != first_page) {
                            let entry = groups.iter().position(|group| group.contains(target));
                            needed.extend(entry.map(|entry| entry as u64));
                        }
                    }
                    ensure!(
                        listed == needed,
                        "table {key} lists {listed:?}, its objects need {needed:?}"
                    );
                }
                out.groups.insert(key.clone(), numbers);
            }
            "T" => {
                let (first, position) = (r.get(32)?, r.get(32)?);
                let count = r.get(32)? as usize;
                let gap_width = r.get(16)?;
                let (least_length, length_width) = (r.get(32)?, r.get(16)?);
                let (least_objects, objects_width) = (r.get(32)?, r.get(16)?);
                let shared = (r.get(32)?, r.get(32)?, r.get(32)?, r.get(32)?);
                let gaps = r.many(count, gap_width)?;
                let objects = r.many(count, objects_width)?;
                let lengths = r.many(count, length_width)?;
                out.thumbs_shared = this.together(
                    "thumbnail shared objects",
                    shared.0,
                    shared.1,
                    shared.2,
                    shared.3,
                )?;
                let mut place = (first, position);
                let mut page = 0;
                ensure!(
                    count == thumbs.len(),
                    "{count} thumbnails of {}",
                    thumbs.len()
                );
                for (index, (own, thumb)) in thumbs.iter().enumerate() {
                    let pick = |values: &[u64], least: u64| {
                        values.get(index).copied().unwrap_or(0) + least
                    };
                    page += pick(&gaps, 0) as usize;
                    ensure!(
                        page == *own,
                        "thumbnail {index} is of page {page}, not {own}"
                    );
                    page += 1;
                    let (count, length) =
                        (pick(&objects, least_objects), pick(&lengths, least_length));
                    let numbers = this.together(
                        &format!("thumbnail {index}"),
                        place.0,
                        place.1,
                        count,
                        length,
                    )?;
                    place = (place.0 + count, place.1 + length);
                    ensure!(
                        numbers.first() == Some(thumb)
                            || numbers.is_empty() && out.thumbs_shared.contains(thumb),
                        "thumbnail {thumb} is not in its entry {numbers:?}"
                    );
                    out.thumbs.push(numbers);
                }
            }
            "B" => {
                let (first, position) = (r.get(32)?, r.get(32)?);
                let count = r.get(32)? as usize;
                let widths = (r.get(16)?, r.get(16)?, r.get(16)?, r.get(16)?);
                let streams = r.many(count, widths.0)?;
                let objects = r.many(count, widths.1)?;
                let lengths = r.many(count, widths.2)?;
                let shared = r.many(count, widths.3)?;
                let mut place = (first, position);
                for (index, stream) in streams.iter().enumerate() {
                    let pick = |values: &[u64]| values.get(index).copied().unwrap_or(0);
                    ensure!(
                        pick(&objects) == 0 || pick(&shared) == 0,
                        "embedded file {index} has objects and shared references"
                    );
                    let numbers = this.together(
                        &format!("embedded file {index}"),
                        place.0,
                        place.1,
                        pick(&objects),
                        pick(&lengths),
                    )?;
                    place = (place.0 + pick(&objects), place.1 + pick(&lengths));
                    let stream = u32::try_from(*stream).map_err(|e| e.to_string())?;
                    ensure!(
                        numbers.is_empty() || numbers.contains(&stream),
                        "embedded file {stream} is not in {numbers:?}"
                    );
                    out.files.push(stream);
                }
            }
            other => return Err(format!("an unknown hint table {other}")),
        }
        ends.push(r.end());
    }
    let wanted: BTreeSet<u32> = file_streams.difference(&in_pages).copied().collect();
    let listed: BTreeSet<u32> = out.files.iter().copied().collect();
    ensure!(
        wanted == listed,
        "embedded files {wanted:?}, the table has {listed:?}"
    );

    // The tables lie side by side from byte 0 and fill the stream.
    let mut table_starts: Vec<usize> = tables.iter().map(|(at, _)| *at).collect();
    table_starts.sort_unstable();
    ends.sort_unstable();
    ensure!(
        ends.iter()
            .zip(table_starts.iter().skip(1).chain([&data.len()]))
            .all(|(end, start)| end <= start),
        "the tables at {table_starts:?} end at {ends:?}"
    );

    // F.3.10: the order of the outline; its place by /PageMode; the first object of each group.
    let outline = this.outline(&catalog)?;
    let head = |key: &str| out.groups.get(key).and_then(|group| group.first().copied());
    if let Some(group) = out.groups.get("O") {
        let mut expected = vec![head("O").unwrap_or(0)];
        expected.extend(&outline);
        let items: Vec<u32> = group
            .iter()
            .copied()
            .filter(|number| expected.contains(number))
            .collect();
        ensure!(
            items == expected,
            "the outline stands as {items:?}, displayed as {expected:?}"
        );
        let use_outlines =
            catalog.get(b"PageMode").and_then(Object::as_name) == Some(b"UseOutlines");
        let inside = group.iter().all(|number| first_objects.contains(number));
        ensure!(
            inside == use_outlines,
            "the outline is in part 6: {inside}, /UseOutlines: {use_outlines}"
        );
    }
    let id = |value: Option<&Object>| value.and_then(Object::as_ref_id).map(|id| id.num);
    ensure!(head("O") == id(catalog.get(b"Outlines")), "the group O");
    ensure!(
        head("C") == id(catalog.get(b"StructTreeRoot")),
        "the group C"
    );
    ensure!(head("I") == id(trailer.get(b"Info")), "the group I");
    ensure!(head("L") == id(catalog.get(b"PageLabels")), "the group L");

    // The structure elements stand in no other table and, if no page needs them, in C.
    let mut elements = BTreeSet::new();
    let mut stack: Vec<Object> = catalog
        .get(b"StructTreeRoot")
        .cloned()
        .into_iter()
        .collect();
    while let Some(value) = stack.pop() {
        match value {
            Object::Ref(id) => {
                if elements.insert(id.num) {
                    stack.extend(this.dict(Some(&Object::Ref(id)))?.get(b"K").cloned());
                }
            }
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => stack.extend(dict.get(b"K").cloned()),
            _ => {}
        }
    }
    for element in elements.difference(&in_pages) {
        let inside = out
            .groups
            .get("C")
            .is_some_and(|group| group.contains(element));
        ensure!(inside, "the structure element {element} is not in C");
    }

    // Part 4: the catalog and what F.3.5 names, before the first page.
    for value in [
        Some(&Object::Ref(root)),
        catalog.get(b"ViewerPreferences"),
        catalog.get(b"Threads"),
        catalog.get(b"OpenAction"),
        catalog.get(b"AcroForm"),
    ] {
        if let Some(number) = id(value) {
            ensure!(
                this.at(number)?.end <= this.at(first_page)?.start,
                "{number} is not in part 4"
            );
        }
    }
    Ok(out)
}

impl Checker {
    /// Whether the form fields, destinations or renditions have no object outside the pages and
    /// part 4.
    fn nothing_else(&self, key: &str, catalog: &Dict, in_pages: &BTreeSet<u32>) -> Fail<bool> {
        let names = self.dict(catalog.get(b"Names"))?;
        let form = self.dict(catalog.get(b"AcroForm"))?;
        let mut stack: Vec<Object> = match key {
            "V" => form.get(b"Fields").cloned().into_iter().collect(),
            "E" => [catalog.get(b"Dests"), names.get(b"Dests")]
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            "R" => names.get(b"Renditions").cloned().into_iter().collect(),
            _ => return Ok(false),
        };
        let mut seen = BTreeSet::new();
        while let Some(value) = stack.pop() {
            match value {
                Object::Ref(id) if in_pages.contains(&id.num) || !seen.insert(id.num) => {}
                Object::Ref(id) => {
                    if self.at(id.num)?.start > self.hint.end {
                        return Ok(false);
                    }
                    stack.extend(self.value(id.num)?);
                }
                Object::Array(items) => stack.extend(items),
                Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value.clone())),
                _ => {}
            }
        }
        Ok(true)
    }

    /// The streams that `/EF` and `/RF` of the file specifications name.
    fn embedded(&self, objects: &[(usize, u32)]) -> Fail<BTreeSet<u32>> {
        let mut found = BTreeSet::new();
        for (_, number) in objects {
            let mut stack: Vec<Object> = self.value(*number)?.into_iter().collect();
            while let Some(value) = stack.pop() {
                match value {
                    Object::Array(items) => stack.extend(items),
                    Object::Dict(dict) => {
                        if dict.get(b"Type").and_then(Object::as_name) == Some(b"Filespec") {
                            for key in [b"EF", b"RF"] {
                                let mut refs = Vec::new();
                                let named = Object::Dict(self.dict(dict.get(key))?);
                                references(&named, &mut |id| refs.push(id.num));
                                found
                                    .extend(refs.into_iter().filter(|number| self.stream(*number)));
                            }
                        }
                        stack.extend(dict.iter().map(|(_, value)| value.clone()));
                    }
                    _ => {}
                }
            }
        }
        Ok(found)
    }
}
