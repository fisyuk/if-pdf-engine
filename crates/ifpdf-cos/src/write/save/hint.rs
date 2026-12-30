//! The hint tables of a linearized file (ISO 32000-2, F.4): the numbers of the layout as a bit
//! stream, high-order bit first, each table from a byte boundary. All positions are counted as if
//! the hint stream were not in the file (F.4.1).
//!
//! Each item of all entries (one column of a table) ends at a byte boundary too. F.4.1 asks for
//! fields "without regard to byte boundaries", but the writers of Adobe pad so, and readers expect
//! it: without the padding they take wrong lengths from the tables.

/// The objects of one page that belong to it alone; of the first page all of part 6.
pub(super) struct PageFacts {
    pub objects: u64,
    pub length: u64,
    /// The content streams: the offset from the page object and the length, objects included.
    pub content: (u64, u64),
    /// Entries of the shared object table and the numerators of Table F.4, item 5; none for the
    /// first page.
    pub shared: Vec<(u64, u64)>,
}

/// An entry of the shared object table: the number of objects and their length.
pub(super) struct GroupFacts {
    pub objects: u64,
    pub length: u64,
}

/// Objects that lie together (Table F.9).
#[derive(Clone, Copy, Default)]
pub(super) struct Together {
    pub first: u64,
    pub at: u64,
    pub objects: u64,
    pub length: u64,
}

/// The thumbnails (Tables F.7 and F.8).
pub(super) struct ThumbFacts {
    pub first: u64,
    pub at: u64,
    /// Per page with a thumbnail: the pages without one before it, its objects, its length.
    pub pages: Vec<(u64, u64, u64)>,
    pub shared: Together,
}

/// An embedded file stream with the objects it refers to (Table F.12).
pub(super) struct FileFacts {
    pub stream: u64,
    pub objects: u64,
    pub length: u64,
}

/// What the tables tell.
pub(super) struct Facts {
    /// The first page, then the others in page order.
    pub pages: Vec<PageFacts>,
    /// The position of the first page's page object.
    pub first_page: u64,
    /// The entries of the first page, then those of part 8.
    pub groups: Vec<GroupFacts>,
    pub first_groups: usize,
    /// The number and the position of the first object of part 8, zeros without one.
    pub shared: (u64, u64),
    pub thumbs: Option<ThumbFacts>,
    /// Tables F.9 and F.10 by their key; the second has the entries its objects refer to.
    pub generic: Vec<(&'static str, Together, Option<Vec<u64>>)>,
    /// The position of the first group and the groups.
    pub files: Option<(u64, Vec<FileFacts>)>,
}

/// Fields of any width, high-order bit first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    /// Bits of the last byte that are taken; 0: it is full.
    taken: u32,
}

impl Bits {
    /// The low `width` bits of `value`; `width` is at most 32.
    fn put(&mut self, value: u64, width: u32) {
        for bit in (0..width).rev() {
            if self.taken == 0 {
                self.bytes.push(0);
            }
            if let Some(last) = self.bytes.last_mut() {
                *last |= u8::from(value >> bit & 1 == 1) << (7 - self.taken);
            }
            self.taken = (self.taken + 1) % 8;
        }
    }

    /// The end of an item of all entries: the next one starts at a byte boundary.
    fn row(&mut self) {
        self.taken = 0;
    }

    /// The start of a table.
    fn table(&mut self) -> usize {
        self.taken = 0;
        self.bytes.len()
    }
}

/// The bits `value` needs.
fn needs(value: u64) -> u32 {
    u64::BITS - value.leading_zeros()
}

/// The least of the values, the bits of the greatest difference to it.
fn spread(values: impl Iterator<Item = u64> + Clone) -> (u64, u32) {
    let least = values.clone().min().unwrap_or(0);
    let most = values.max().unwrap_or(0);
    (least, needs(most - least))
}

fn widest(values: impl Iterator<Item = u64>) -> u32 {
    needs(values.max().unwrap_or(0))
}

/// The data of the hint stream and the key and the position of every table but the first, which
/// stands at 0.
pub(super) fn tables(facts: &Facts) -> (Vec<u8>, Vec<(&'static str, usize)>) {
    let mut out = Bits::default();
    let mut keys = Vec::new();
    page_offsets(&mut out, facts);
    keys.push(("S", out.table()));
    shared_objects(&mut out, facts);
    if let Some(thumbs) = &facts.thumbs {
        keys.push(("T", out.table()));
        thumbnails(&mut out, thumbs);
    }
    for (key, group, shared) in &facts.generic {
        keys.push((key, out.table()));
        together(&mut out, group);
        if let Some(shared) = shared {
            let width = widest(shared.iter().copied());
            out.put(shared.len() as u64, 32);
            out.put(width.into(), 16);
            for entry in shared {
                out.put(*entry, width);
            }
        }
    }
    if let Some((at, files)) = &facts.files {
        keys.push(("B", out.table()));
        embedded_files(&mut out, *at, files);
    }
    (out.bytes, keys)
}

/// Tables F.3 and F.4.
fn page_offsets(out: &mut Bits, facts: &Facts) {
    let pages = &facts.pages;
    let shared = || pages.iter().flat_map(|page| &page.shared);
    let (objects, objects_width) = spread(pages.iter().map(|page| page.objects));
    let (length, length_width) = spread(pages.iter().map(|page| page.length));
    let (start, start_width) = spread(pages.iter().map(|page| page.content.0));
    let (content, content_width) = spread(pages.iter().map(|page| page.content.1));
    let count_width = widest(pages.iter().map(|page| page.shared.len() as u64));
    let entry_width = widest(shared().map(|(entry, _)| *entry));
    let place_width = widest(shared().map(|(_, place)| *place));
    out.put(objects, 32);
    out.put(facts.first_page, 32);
    out.put(objects_width.into(), 16);
    out.put(length, 32);
    out.put(length_width.into(), 16);
    out.put(start, 32);
    out.put(start_width.into(), 16);
    out.put(content, 32);
    out.put(content_width.into(), 16);
    out.put(count_width.into(), 16);
    out.put(entry_width.into(), 16);
    out.put(place_width.into(), 16);
    // The denominator: a page is one part, so 0 is "in the contents" and 2 "after the page".
    out.put(1, 16);
    for page in pages {
        out.put(page.objects - objects, objects_width);
    }
    out.row();
    for page in pages {
        out.put(page.length - length, length_width);
    }
    out.row();
    for page in pages {
        out.put(page.shared.len() as u64, count_width);
    }
    out.row();
    for (entry, _) in shared() {
        out.put(*entry, entry_width);
    }
    out.row();
    for (_, place) in shared() {
        out.put(*place, place_width);
    }
    out.row();
    for page in pages {
        out.put(page.content.0 - start, start_width);
    }
    out.row();
    for page in pages {
        out.put(page.content.1 - content, content_width);
    }
    out.row();
}

/// Tables F.5 and F.6.
fn shared_objects(out: &mut Bits, facts: &Facts) {
    let groups = &facts.groups;
    let (length, length_width) = spread(groups.iter().map(|group| group.length));
    let objects_width = widest(groups.iter().map(|group| group.objects));
    out.put(facts.shared.0, 32);
    out.put(facts.shared.1, 32);
    out.put(facts.first_groups as u64, 32);
    out.put(groups.len() as u64, 32);
    out.put(objects_width.into(), 16);
    out.put(length, 32);
    out.put(length_width.into(), 16);
    for group in groups {
        out.put(group.length - length, length_width);
    }
    out.row();
    for _ in groups {
        // No signature.
        out.put(0, 1);
    }
    out.row();
    for group in groups {
        out.put(group.objects.saturating_sub(1), objects_width);
    }
    out.row();
}

/// Tables F.7 and F.8.
fn thumbnails(out: &mut Bits, facts: &ThumbFacts) {
    let pages = &facts.pages;
    let gap_width = widest(pages.iter().map(|page| page.0));
    let (objects, objects_width) = spread(pages.iter().map(|page| page.1));
    let (length, length_width) = spread(pages.iter().map(|page| page.2));
    out.put(facts.first, 32);
    out.put(facts.at, 32);
    out.put(pages.len() as u64, 32);
    out.put(gap_width.into(), 16);
    out.put(length, 32);
    out.put(length_width.into(), 16);
    out.put(objects, 32);
    out.put(objects_width.into(), 16);
    together(out, &facts.shared);
    for page in pages {
        out.put(page.0, gap_width);
    }
    out.row();
    for page in pages {
        out.put(page.1 - objects, objects_width);
    }
    out.row();
    for page in pages {
        out.put(page.2 - length, length_width);
    }
    out.row();
}

/// Table F.9; items 9 to 12 of Table F.7 are the same four.
fn together(out: &mut Bits, group: &Together) {
    out.put(group.first, 32);
    out.put(group.at, 32);
    out.put(group.objects, 32);
    out.put(group.length, 32);
}

/// Tables F.11 and F.12. A group "shall contain no objects at all if it contains shared object
/// references" (F.4.7), and it has objects, so it lists no reference.
fn embedded_files(out: &mut Bits, at: u64, files: &[FileFacts]) {
    let number_width = widest(files.iter().map(|file| file.stream));
    let objects_width = widest(files.iter().map(|file| file.objects));
    let length_width = widest(files.iter().map(|file| file.length));
    out.put(files.first().map_or(0, |file| file.stream), 32);
    out.put(at, 32);
    out.put(files.len() as u64, 32);
    out.put(number_width.into(), 16);
    out.put(objects_width.into(), 16);
    out.put(length_width.into(), 16);
    out.put(0, 16);
    for file in files {
        out.put(file.stream, number_width);
    }
    out.row();
    for file in files {
        out.put(file.objects, objects_width);
    }
    out.row();
    for file in files {
        out.put(file.length, length_width);
    }
    out.row();
}
