//! The document: catalog, version, trailer `/Info`, page tree (§7.7).
use std::collections::{BTreeMap, BTreeSet};
use std::mem::replace;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_cos::filter::Work;
use ifpdf_cos::{
    Body, Bytes, Decoded, Dict, Error, ErrorKind, ExternalFiles, File, Limits, ObjId, Object,
    Parsed, Put, Repair, SaveOptions, Spools, Store, Stream, Version, Warning,
};

use crate::edit::Watch;
use crate::intents;
use crate::page::{BoxKind, Page};
use crate::read::{
    self, ABSENT, Defect, Ends, Got, NullItem, Reader, Refusal, STOP, kind_of, malformed, number,
    warning,
};
use crate::tree::{self, End, Tree};
use crate::value::{Value, empty};

/// An open document. Shared between threads; pages and other lazy calls read objects through the
/// change layer [`Store`] and the shared `ifpdf-cos` cache.
#[derive(Debug)]
pub struct Document {
    pub(crate) store: Store,
    pub(crate) limits: Limits,
    pub(crate) catalog: Value,
    info: Option<Info>,
    version: Version,
    warnings: Vec<Warning>,
    //
    pub(crate) refusals: Vec<Refusal>,
    /// Objects read on opening: their warnings are only in `warnings()`.
    pub(crate) opened: BTreeSet<ObjId>,
    pub(crate) tree: Tree,
    /// Numbers whose edit touches the opening view (R3).
    pub(crate) watch: Watch,
    /// The end memo of reference chains: filled by the open view build and every later read,
    /// emptied by every edit.
    pub(crate) ends: Ends,
    /// Document save parameters by the operation registry.
    save_options: SaveOptions,
    /// Where the saves write ([`Document::set_spools`]).
    pub(crate) spools: Place,
    /// The instance number in the process.
    instance: u64,
    /// The gs reading ([`Document::open_gs_reading`]).
    gs_reading: bool,
    /// Its stop variant ([`Document::open_gs_reading_stop`]).
    gs_stop: bool,
    /// A drawing copy ([`Document::edits_for_drawing`]).
    drawing_copy: bool,
    /// The open [`Document::all_or_nothing`] calls, the innermost last.
    pub(crate) asides: Vec<Aside>,
    /// The run set by [`Document::set_run`]; `None` — all pages in order.
    run: Option<Vec<usize>>,
    /// The start size of [`Document::set_page_sizes`]: the size of a page with no `/MediaBox` as
    /// Ghostscript reads it that the walk does not reach.
    start: [f64; 2],
    /// The sizes of the pages with no `/MediaBox` as Ghostscript reads it, by page number, that
    /// the walk of [`Document::set_page_sizes`] reached.
    sizes: BTreeMap<usize, [f64; 2]>,
}

/// The spools of a document; `None`: its saves write into the memory.
#[derive(Clone, Default)]
pub(crate) struct Place(pub(crate) Option<Arc<dyn Spools>>);

impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "spools" } else { "memory" })
    }
}

/// Where a reference leads past a reference chain ([`Document::follow`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Chain {
    /// The object at the chain's end, whose value is no reference, or an undefined object.
    End(ObjId),
    /// The chain loops: the object a walk meets a second time.
    Loop(ObjId),
}

/// The default gs page size, Letter: the start size of
/// [`Document::set_page_sizes`] after open and [`Document::set_run`].
const LETTER: [f64; 2] = [612.0, 792.0];

/// The counter of [`Document`] instances in the process: `open` and `new` take the next number.
static INSTANCES: AtomicU64 = AtomicU64::new(0);

impl Document {
    /// Open: the catalog, `/Version`, the trailer `/Info`, the type of `/OutputIntents` and the
    /// whole page tree. The view build parses each object, except the objects of leaf pages, at
    /// most once at any `cache_items`; its reads count against `Limits::open_items`, beyond it —
    /// `Limit`.
    ///
    /// A page object that stands in the page tree more than once, with `/MediaBox`, `/CropBox`,
    /// `/Rotate` or `/Resources` differing on its paths, opens with a `pdf.gs_repair` note per
    /// object and key and is read as Ghostscript reads it, by the run ([`Document::set_run`]; all
    /// pages after open): ISO 32000-2 Table 31 gives a page one parent and no reading for such a
    /// tree. An edit of an occurrence refuses until [`Document::split_repeated_pages`].
    ///
    ///
    /// A `/Kids` item that is a direct `null` or refers to an undefined object (ISO 32000-2
    /// §7.3.10), and an item of a `/Kids` (the root's or any node's) that refers to a
    /// single-reference member of an object stream or to a reference chain that loops, is read as
    /// [`Document::open_gs_reading`] reads it: skipped, with its note (`pdf.gs_repair`,
    /// `pdf.beyond_gs` where items follow, `pdf.by_standard`); the pages are the page objects
    /// found. [`Document::null_kids`] names the nodes that hold such items; the page tree edits
    /// refuse such a tree until [`Document::drop_null_kids`] drops them; the checks
    /// (`ifpdf_conform::check`) read the pages found and list such a tree unchecked
    /// (`conform.page_tree`). Such items of `/Annots`, `/AS`, `/OutputIntents` and `/Contents`
    /// keep the refusal.
    ///
    /// So is every other odd item of a `/Kids`: a value of another kind, a dictionary or a stream
    /// without a `/Type` name, a node that leads back to itself, and, with `body` or `objstm` in
    /// the repair set, an object that does not read. A limit always fails the open. The pages are
    /// the leaves of `/Kids`, whatever the `/Count` (Table 30): one that does not fit gives a
    /// `pdf.page_tree` warning, one per document. Another `/Type` than `/Page` and `/Pages` is a
    /// node when there is a `/Kids` array, otherwise a page; a stream is read by its dictionary; a
    /// `/Kids` below the root that is no array has no pages. A tree without pages opens with 0
    /// pages when no item was skipped and every node has a `/Kids` array or the root's `/Count` is 0.
    /// [`Document::mends_page_tree`] says whether the tree holds one of these. A catalog without
    /// `/Type /Catalog` is read as the catalog, a trailer `/Info` as far as it is a dictionary, an
    /// `/OutputIntents` that is no array as none, a `/Version` reference chain that loops as
    /// absent, each with its note.
    ///
    /// The page boxes Ghostscript reads on silently are read as [`Document::open_gs_reading`]
    /// reads them: a page's `/CropBox` with a null or undefined item and no `/CropBox` above its
    /// entry is the media box, and a member of an object stream whose value is a single reference `N
    /// G R`, named by a page box, `/Rotate`, `/UserUnit` or a box item, and at the end of a
    /// reference chain under an ancestor's `/CropBox` or `/Rotate`, is the integer N, each with its
    /// `pdf.gs_repair` note; a `/CropBox`, `/BleedBox`, `/TrimBox` or `/ArtBox` with an item that
    /// refers to a reference chain that loops, a page's own `/BleedBox`, `/TrimBox`, `/ArtBox`,
    /// `/Rotate` or `/UserUnit` that refers to a chain ending at such a member, and a page's own
    /// `/CropBox`, `/BleedBox`, `/TrimBox` or `/ArtBox` with an item that refers to such a chain, is
    /// the absent key, with `pdf.gs_reading`; such an item of an ancestor's `/CropBox` is the
    /// integer N (D1 (c)). A `/MediaBox` gs reads as no box or with an item it reads as no number
    /// keeps the refusal at [`Document::page`].
    ///
    ///
    /// A compressed object of an object stream numbered above the trailer's `/Size` is missing
    /// (ISO 32000-2 Table 15, `pdf.size`), as an object numbered above it is.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_model::{Bytes, Document, Limits};
    ///
    /// let bytes = std::fs::read("input.pdf")?;
    /// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    /// for warning in doc.warnings() {
    ///     eprintln!("Warning: {warning}");
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn open(bytes: Bytes, limits: &Limits) -> Result<Document, Error> {
        Document::open_with(bytes, limits, Repair::off())
    }

    /// Open with a set of repair kinds: the file by [`File::open_with`], the page tree as in
    /// `Repair::off()` for any set (R9), a page object repeated with differing values as in
    /// [`Document::open`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_model::{Bytes, Document, Limits, Repair};
    ///
    /// let bytes = std::fs::read("broken.pdf")?;
    /// let doc = Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::gs())?;
    /// println!("repaired: {}", doc.repaired());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn open_with(bytes: Bytes, limits: &Limits, repair: Repair) -> Result<Document, Error> {
        Document::opened(File::open_with(bytes, limits, repair)?, false, false)
    }

    /// Open for drawing and reporting, with the gs reading: as [`Document::open_with`], and a null
    /// item of `/Annots`, of `/AS` of the default optional content configuration, of
    /// `/OutputIntents`, of `/Contents` and of `/Kids` (a direct `null` or a reference to an
    /// undefined object, ISO 32000-2 §7.3.10) is read as Ghostscript reads it, with
    /// `pdf.gs_repair`, or, in `/Contents` and `/Kids`, past it (`pdf.beyond_gs`): the item is
    /// skipped and the items after it are read, where Ghostscript reads none of them; the pages
    /// are the page objects found, so a page number can differ from the Ghostscript one. The
    /// malformed parts of the catalog `/OCProperties` and `/OutputIntents` that Ghostscript draws
    /// are read as it reads them too, with `pdf.gs_repair` ([`Document::layers`],
    /// [`Document::output_intents`]). [`Document::open`] and [`Document::open_with`] read the
    /// `/Kids` items so too and refuse the others.
    ///
    /// Such a document is never written: [`Document::save`] and a transfer from it always refuse
    /// with `pdf.unsupported`, since a save would write the repair into the file. Its edits,
    /// [`Document::batch`] and [`Document::edit_pages`], refuse too, unless the document is
    /// declared a drawing copy with [`Document::edits_for_drawing`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_model::{Bytes, Document, Limits, Repair};
    ///
    /// let bytes = std::fs::read("input.pdf")?;
    /// let doc = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())?;
    /// assert!(doc.gs_reading());
    /// println!("pages: {}", doc.page_count());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn open_gs_reading(
        bytes: Bytes,
        limits: &Limits,
        repair: Repair,
    ) -> Result<Document, Error> {
        Document::opened(File::open_with(bytes, limits, repair)?, true, false)
    }

    /// Open with the gs reading as Ghostscript reads under `-dPDFSTOPONERROR`: as
    /// [`Document::open_gs_reading`], except that a direct `null` item of `/Contents`, `/Annots` and
    /// `/Kids`, or one that refers to an object with no cross-reference entry or with one and no
    /// object, refuses as in [`Document::open_with`], the text ending in "; gs stops on it under
    /// -dPDFSTOPONERROR", and that [`Document::skipped_by_gs`] names no page: such a page refuses.
    /// [`Document::gs_reading`] is true; a view rebuilt after an edit keeps the variant.
    pub fn open_gs_reading_stop(
        bytes: Bytes,
        limits: &Limits,
        repair: Repair,
    ) -> Result<Document, Error> {
        Document::opened(File::open_with(bytes, limits, repair)?, true, true)
    }

    /// The document is opened with the gs reading ([`Document::open_gs_reading`],
    /// [`Document::open_gs_reading_stop`]).
    pub fn gs_reading(&self) -> bool {
        self.gs_reading
    }

    /// The document is opened with the stop variant of the gs reading
    /// ([`Document::open_gs_reading_stop`]). The content interpreter reads it too: a content kind
    /// Ghostscript stops on under `-dPDFSTOPONERROR` refuses there.
    pub fn gs_stop(&self) -> bool {
        self.gs_stop
    }

    /// Set the run: the pages to be drawn or written, as numbers from 1 in drawing order. A page
    /// object that stands in the page tree more than once, with an inheritable attribute
    /// (`/MediaBox`, `/CropBox`, `/Rotate`, `/Resources`) that differs on its paths, is read as
    /// Ghostscript reads it, in every reading: the first occurrence in the run whose own path gives
    /// a value stores it, every later occurrence takes the stored value, an earlier one takes its
    /// own path. A page outside the run takes its own path; numbers outside `1..=page_count()` are
    /// ignored. A page number named more than once is read with one value for all its places in the
    /// run, the one its last place gives; Ghostscript is not measured on such a run, which the gs
    /// command line reaches when a `-sPageList` item walks down (`s1126_back`). After open the run
    /// is all pages in order; a view rebuilt after an edit keeps the run. The page sizes of the
    /// pages with no `/MediaBox` ([`Document::set_page_sizes`]) are set anew under the gs reading
    /// only.
    pub fn set_run(&mut self, pages: &[usize]) {
        self.tree.run(pages.iter().copied());
        self.run = Some(pages.to_vec());
        self.set_page_sizes(LETTER, false, true, &|_| BoxKind::Media);
    }

    /// Set the sizes of the pages that have no `/MediaBox` as Ghostscript reads it, under the gs
    /// reading: the page and its ancestors give none (absent, `null` or a reference to an
    /// undefined object, ISO 32000-2 §7.3.9, §7.3.10), the entry the page takes refers to a
    /// compressed object whose value is a single reference (§7.3.10 NOTE) or is of another type
    /// than an array, or the page's own entry refers to a reference chain that loops; a page that
    /// stands more than once with `/MediaBox` differing on its paths, by the chain it reads in the
    /// run ([`Document::set_run`]), when that holds none or one of another type. Such a page has
    /// the media box `[0 0 W H]`, W × H the current page size S, with a page-level `pdf.gs_repair`
    /// note; its own `/Rotate`, `/UserUnit` and boxes then apply as on any page.
    ///
    /// S is kept along the run ([`Document::set_run`]) in drawing order, from `start`: a page
    /// with no `/MediaBox` takes S, then every page drawn sets S to its size on the device, the
    /// box `page_box` names times its `/UserUnit` when `user_unit` is true, the sides swapped at
    /// `/Rotate` 90 and 270. A page [`Document::skipped_by_gs`] names, a page that refuses and a
    /// page whose box refuses leave S as it was. With `fixed` S stays `start`, the canvas. A page
    /// with no `/MediaBox` outside the run takes `start`.
    ///
    /// After open and after [`Document::set_run`] the sizes are those of `start` Letter
    /// (612 × 792), not `fixed`, `user_unit` true and the MediaBox; a view rebuilt after an edit
    /// keeps them. A document with no such page pays one check. Under the default reading it does
    /// nothing: such a page is refused.
    pub fn set_page_sizes(
        &mut self,
        start: [f64; 2],
        fixed: bool,
        user_unit: bool,
        page_box: &dyn Fn(&Page<'_>) -> BoxKind,
    ) {
        if !self.gs_reading {
            return;
        }
        self.start = start;
        self.sizes.clear();
        if self.tree.no_box.is_empty() || fixed {
            return;
        }
        let count = self.page_count();
        let run: Vec<usize> = match &self.run {
            Some(run) => run.clone(),
            None => (1..=count).collect(),
        };
        let no_box = |number: usize| {
            number
                .checked_sub(1)
                .is_some_and(|index| self.tree.no_box.contains_key(&index))
        };
        let Some(end) = run.iter().rposition(|&number| no_box(number)) else {
            return;
        };
        let mut size = start;
        for &number in run.iter().take(end + 1) {
            if number == 0 || number > count || self.skipped_by_gs(number).is_some() {
                continue;
            }
            if no_box(number) {
                self.sizes.insert(number, size);
            }
            let Some(Ok(page)) = self.page(number) else {
                continue;
            };
            let Ok(rect) = page.effective(page_box(&page)) else {
                continue;
            };
            let unit = if user_unit { page.user_unit() } else { 1.0 };
            let (width, height) = (rect.value.width() * unit, rect.value.height() * unit);
            size = if page.rotate() % 180 == 90 {
                [height, width]
            } else {
                [width, height]
            };
        }
    }

    /// The current page size S of the page `number` that has no `/MediaBox` as Ghostscript reads
    /// it ([`Document::set_page_sizes`]).
    pub(crate) fn page_size(&self, number: usize) -> [f64; 2] {
        self.sizes.get(&number).copied().unwrap_or(self.start)
    }

    /// Declare the document a drawing copy: it can be edited in memory, to be drawn, not saved.
    ///
    /// A document with the gs reading ([`Document::open_gs_reading`]) refuses edits by default.
    /// A consumer that edits such a document only to draw it (a colour conversion or a page key
    /// removed before the render) calls this first; [`Document::batch`] and
    /// [`Document::edit_pages`] then pass. It lifts nothing else: [`Document::save`] and a
    /// transfer from the document still refuse, so a repair of the gs reading is never written
    /// through [`Document::save`] or a transfer. On a document without the gs reading it changes
    /// nothing.
    pub fn edits_for_drawing(&mut self) {
        self.drawing_copy = true;
    }

    /// The refusal of an edit of a document with the gs reading that is not a drawing copy
    /// ([`Document::edits_for_drawing`]).
    pub(crate) fn editable(&self) -> Result<(), Error> {
        if self.drawing_copy {
            return Ok(());
        }
        self.writable()
    }

    /// The refusal of a save of, or a transfer from, a document with the gs reading: keyed on
    /// the reading, not on what was skipped or edited, and never lifted.
    pub(crate) fn writable(&self) -> Result<(), Error> {
        if !self.gs_reading {
            return Ok(());
        }
        Err(Error::new(
            ErrorKind::Unsupported,
            "the document is opened for drawing and reporting only: edits and transfers are not \
             supported",
        ))
    }

    /// The set of repair kinds the file is opened with; without a file — `Repair::off()`.
    pub fn repair(&self) -> Repair {
        self.store.file().map_or(Repair::off(), File::repair)
    }

    /// The file is opened with repair: [`File::repaired`]; without a file — `false`.
    pub fn repaired(&self) -> bool {
        self.store.file().is_some_and(File::repaired)
    }

    /// Repair warnings: [`File::repair_warnings`]; without a file — empty.
    pub fn repair_warnings(&self) -> Vec<Warning> {
        self.store
            .file()
            .map_or_else(Vec::new, File::repair_warnings)
    }

    /// A document from the change layer: the opening view by the same [`View::build`]. A tree
    /// without pages is allowed only for a document without a source.
    pub(crate) fn from_store(store: Store, limits: &Limits) -> Result<Document, Error> {
        Document::build(store, limits, false, false)
    }

    /// The document of an opened file, by the limits in force for it and not by those of the caller
    /// ([`Limits::file_bytes`]).
    fn opened(file: File, gs_reading: bool, gs_stop: bool) -> Result<Document, Error> {
        let store = Store::from_file(file);
        let limits = *store.limits();
        Document::build(store, &limits, gs_reading, gs_stop)
    }

    /// [`Document::from_store`] with the gs reading `gs_reading` and its stop variant `gs_stop`.
    fn build(
        store: Store,
        limits: &Limits,
        gs_reading: bool,
        gs_stop: bool,
    ) -> Result<Document, Error> {
        let ends = Ends::default();
        let view = View::build(&store, limits, gs_reading, gs_stop, &ends)?;
        let mut doc = Document {
            store,
            limits: *limits,
            catalog: view.catalog,
            info: view.info,
            version: view.version,
            warnings: view.warnings,
            refusals: view.refusals,
            opened: view.opened,
            tree: view.tree,
            watch: view.watch,
            ends,
            save_options: SaveOptions::default(),
            spools: Place::default(),
            instance: INSTANCES.fetch_add(1, Ordering::Relaxed) + 1,
            gs_reading,
            gs_stop,
            drawing_copy: false,
            asides: Vec::new(),
            run: None,
            start: LETTER,
            sizes: BTreeMap::new(),
        };
        doc.set_page_sizes(LETTER, false, true, &|_| BoxKind::Media);
        Ok(doc)
    }

    /// The instance number in the process: every document from `open` and `new` has its own. It
    /// does not reach the output.
    pub fn instance(&self) -> u64 {
        self.instance
    }

    /// The parameters with which the document is saved by a caller that has none of its own; by
    /// default `SaveOptions::default()` — `Auto`, with compression, without cleanup.
    ///
    pub fn save_options(&self) -> &SaveOptions {
        &self.save_options
    }

    /// Save parameters by the registry: the operation sets them by the ticket. Appending is the
    /// product's (`pdfe-incremental`; a ticket flag, decision 2026-11-27).
    pub fn set_save_options(&mut self, options: SaveOptions) {
        self.save_options = options;
    }

    /// Where every later [`Document::save`] of this document writes, the ones inside a guard or a
    /// conversion included; `None`, as at first: into the memory. The bytes are the same.
    ///
    pub fn set_spools(&mut self, spools: Option<Arc<dyn Spools>>) {
        self.spools = Place(spools);
    }

    /// `Store::get`: the value of an in-use entry with edits; `None` — the object is absent
    /// (§7.3.10).
    pub fn get(&self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        self.store.get(id)
    }

    /// An indirect object as a [`Value`].
    pub fn value(&self, id: ObjId) -> Result<Option<Value>, Error> {
        Ok(self.store.get(id)?.map(|parsed| Value::whole(parsed, id)))
    }

    /// `Store::decode`: stream decompression counted against `budget` and the shared counter
    /// `work`.
    pub fn decode(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
    ) -> Result<Decoded, Error> {
        self.store.decode(stream, budget, work, append)
    }

    /// `Store::decode_indexed`: [`Document::decode`] that also builds the Flate restart index of
    /// the stream's data; the same bytes, warnings, work and logs.
    #[doc(hidden)]
    pub fn decode_indexed(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
        row_bytes: usize,
        span: u64,
    ) -> Result<(Decoded, Option<ifpdf_cos::filter::FlateIndex>), Error> {
        self.store
            .decode_indexed(stream, budget, work, append, row_bytes, span)
    }

    /// `Store::resume`: the rows of the stream's data from row `from` on, resumed from
    /// `index`.
    #[doc(hidden)]
    pub fn resume(
        &self,
        stream: &Stream,
        index: &ifpdf_cos::filter::FlateIndex,
        from: u64,
        row: impl FnMut(u64, &[u8]) -> bool,
    ) -> Result<(), Error> {
        self.store.resume(stream, index, from, row)
    }

    /// Set where the external files of streams with `/F` (ISO 32000-2, 7.3.8.2) are read from. A
    /// document opened through the API reads none ([`ExternalFiles::Off`], the default): only the
    /// caller knows the folder of the input. [`ExternalFiles::InFolder`] names that folder, and only
    /// files inside it are read. [`ExternalFiles::Permitted`] reads only the files its permits
    /// ([`crate::Permit`]) name and [`ExternalFiles::Anywhere`] any local file, as the gs file-access
    /// keys (`--permit-file-read`, `--permit-file-all`, `-dNOSAFER`) of whoever runs the engine. A
    /// server that takes untrusted files leaves it `Off`, or permits single files. The reasons a file
    /// gives no data are those of [`ExternalFiles`] and `File::external_file` of `ifpdf-cos`.
    ///
    pub fn set_external_files(&mut self, external_files: ExternalFiles) {
        self.store.set_external_files(external_files);
    }

    /// Whether no external file is read ([`ExternalFiles::Off`], or no source file).
    #[doc(hidden)]
    pub fn external_files_off(&self) -> bool {
        (self.store.file()).is_none_or(ifpdf_cos::File::external_files_off)
    }

    /// The attempts so far to find or open an external file
    /// ([`ifpdf_cos::File::external_reads`]); 0 without a source file.
    #[doc(hidden)]
    pub fn external_reads(&self) -> u64 {
        (self.store.file()).map_or(0, ifpdf_cos::File::external_reads)
    }

    /// Whether a decode of `stream` repaired its checksum by this time
    /// ([`ifpdf_cos::File::repaired_checksum`]); false without a source file.
    #[doc(hidden)]
    pub fn repaired_checksum(&self, stream: &ifpdf_cos::Stream) -> bool {
        (self.store.file()).is_some_and(|file| file.repaired_checksum(stream))
    }

    /// The external file of a stream dictionary without reading its data, as
    /// [`ifpdf_cos::File::external_file`]: `None` for a stream with no file specification in
    /// `/F`, else the path or the text "<path>: <reason>"; `budget` is what the reading call has
    /// left of its decode budget. `None` for a document with no source file.
    pub fn external_file(
        &self,
        dict: &Dict,
        budget: usize,
    ) -> Option<Result<std::path::PathBuf, String>> {
        self.store.external_file(dict, budget)
    }

    /// The data of the external file of a stream dictionary read within `budget`, as
    /// [`ifpdf_cos::File::external_bytes`].
    pub fn external_bytes(&self, dict: &Dict, budget: usize) -> Option<Result<Vec<u8>, String>> {
        self.store.external_bytes(dict, budget)
    }

    /// The version from the file header.
    pub fn header(&self) -> Version {
        self.store.header()
    }

    pub fn catalog(&self) -> &Dict {
        self.catalog.dict().unwrap_or_else(|| empty())
    }

    /// The larger of the header and the catalog `/Version` (§7.7.2) and not lower than the required
    /// one ([`Document::require_version`]).
    pub fn version(&self) -> Version {
        self.store
            .required()
            .map_or(self.version, |required| required.max(self.version))
    }

    /// Set the document version to `version`: in one batch a catalog `/Version` above it is removed
    /// and [`Store::set_header`] makes `version` the header and the cap of the output. The
    /// requirements recorded before are replaced; a later `require_version` above `version` makes the
    /// full save refuse instead of raising the header. [`Document::version`] is `version` right
    /// after, also when no object changed.
    pub fn set_version(&mut self, version: Version) -> Result<(), Error> {
        let entry = match self.catalog().get(b"Version") {
            Some(Object::Ref(id)) => match self.store.get(*id)?.as_deref() {
                Some(Parsed {
                    body: Body::Object(Object::Name(name)),
                    ..
                }) => Some(name.as_bytes().to_vec()),
                _ => None,
            },
            Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
            _ => None,
        };
        let above = entry
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|entry| entry > version);
        self.batch(|batch| {
            if above && let Some(root) = batch.store().root() {
                batch.edit(root, |put| {
                    if let Put::Object(Object::Dict(catalog)) = put {
                        catalog.remove(b"Version");
                    }
                    Ok(())
                })?;
            }
            batch.set_header(version);
            Ok(())
        })?;
        self.version = version;
        Ok(())
    }

    /// The trailer `/Info` dictionary, read on opening past a reference chain (ISO 32000-2
    /// §7.3.10) and also where it stands in the trailer itself; `None` for no information, a value
    /// of another kind included.
    pub fn info(&self) -> Option<&Dict> {
        self.info.as_ref().map(Info::dict)
    }

    /// The object that is the dictionary of [`Document::info`], at the end of its reference chain;
    /// `None` where there is none or it stands in the trailer itself.
    pub fn info_id(&self) -> Option<ObjId> {
        self.info.as_ref().and_then(Info::id)
    }

    /// Opening warnings: `File::warnings()`, then its own and the warnings of the values of the
    /// objects read on opening, in reading order. Rebuilding the opening view after an edit
    /// replaces its own warnings (R3).
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The number of pages with repeats.
    pub fn page_count(&self) -> usize {
        self.tree.pages.len()
    }

    /// The page tree objects of the open view, pages and nodes, that are indirect objects, in
    /// ascending order, each once; a page or node dictionary direct in `/Kids` or in the catalog is
    /// not among them. No object is read.
    pub fn page_tree_objects(&self) -> Vec<ObjId> {
        let ids: BTreeSet<ObjId> = self
            .tree
            .records
            .iter()
            .filter_map(|record| record.id())
            .collect();
        ids.into_iter().collect()
    }

    /// The page tree nodes of the open view whose `/Kids` holds items every reading skips (a
    /// direct `null`, a reference to an undefined object, an item that refers to a
    /// single-reference member of an object stream or to a reference chain that loops), in the order
    /// the walk meets them, each as the object that holds the node with the number of such items. The
    /// pages are those found; until [`Document::drop_null_kids`] the page tree edits refuse such a
    /// tree. No object is read.
    ///
    pub fn null_kids(&self) -> Vec<(ObjId, usize)> {
        self.tree
            .null_kids
            .iter()
            .filter_map(|(record, items)| {
                let record = self.tree.records.get(*record)?;
                Some((record.holder, items.len()))
            })
            .collect()
    }

    /// Whether [`Document::drop_null_kids`] has something to mend in the page tree: the object that
    /// holds the first such entry and what is wrong there, a verb first. Ghostscript can read other
    /// pages in such a tree. A `/Count` written as a real, a direct dictionary and a `/Parent` do not
    /// count. `None` for a tree that stays as it is. No object is read.
    pub fn mends_page_tree(&self) -> Option<(ObjId, String)> {
        let skipped = self.tree.null_kids.first();
        let mend = self.tree.mends.iter().find(|(_, mend)| mend.told());
        let holder = |record: usize| Some(self.tree.records.get(record)?.holder);
        match (skipped, mend) {
            (Some((record, items)), mend) if mend.is_none_or(|(at, _)| record <= at) => Some((
                holder(*record)?,
                format!("holds {} skipped /Kids items", items.len()),
            )),
            (_, Some((record, mend))) => {
                let text = if mend.stream {
                    "is a stream, not a dictionary"
                } else if mend.kind {
                    "has a /Type other than that of the page or node it is read as"
                } else if mend.kids {
                    "has no /Kids array"
                } else {
                    "has a /Count that does not fit its pages"
                };
                Some((holder(*record)?, text.into()))
            }
            _ => None,
        }
    }

    /// The page objects of the open view that stand in the page tree more than once with an
    /// inheritable attribute (`/MediaBox`, `/CropBox`, `/Rotate`, `/Resources`) written
    /// differently on their paths, each with the keys of those attributes (without the slash, in
    /// that order of `Resources`, `MediaBox`, `CropBox`, `Rotate`): the model reads such a page as
    /// Ghostscript does, the standard gives it no value. The values are compared as written: equal
    /// rectangles written differently differ. A page object that is not there has no such
    /// attribute; one map for all, so a caller asks once per document. No object is read.
    ///
    pub fn repeated_differing(&self) -> BTreeMap<ObjId, Vec<&'static str>> {
        let mut out = BTreeMap::new();
        for record in self.tree.repeats.keys() {
            let Some(id) = self.tree.records.get(*record).and_then(tree::Record::id) else {
                continue;
            };
            let keys: Vec<&'static str> = tree::ATTRIBUTES
                .iter()
                .enumerate()
                .filter(|(key, _)| self.tree.differs(*record, *key))
                .map(|(_, name)| *name)
                .collect();
            if !keys.is_empty() {
                out.insert(id, keys);
            }
        }
        out
    }

    pub(crate) fn catalog_value(&self) -> &Value {
        &self.catalog
    }

    /// Where the reference to object `id` leads past a reference chain, objects whose value is a
    /// reference (ISO 32000-2 §7.3.10): [`Chain::End`] with the object at the chain's end, `id`
    /// itself when its value is no reference, or [`Chain::Loop`] with the object the chain comes
    /// back to, the object a walk from `id` meets a second time. Each chain is walked once per
    /// document: the ends are remembered until the next edit. A read that fails on `id` is its
    /// error; on a later link the chain ends there, and the read of that end fails. An object
    /// that was read and has more than 1,024 items is an end without a further read.
    pub fn follow(&self, id: ObjId) -> Result<Chain, Error> {
        let mut reader = self.reader();
        Ok(match reader.end(id)? {
            End::At(end) => Chain::End(end),
            End::Loop(at) => Chain::Loop(at),
        })
    }

    /// Whether the reference to object `id` names a number with an in-use cross-reference entry
    /// above `/Size` and no object: missing by ISO 32000-2 Table 15 (also an xref stream's
    /// `/Size`, Table 17), where Ghostscript reads the object. Judged from the cross-reference
    /// index, no object read; `id` is the end of a reference chain ([`Document::follow`]).
    pub fn above_size(&self, id: ObjId) -> bool {
        matches!(read::shape(&self.store, id), NullItem::AboveSize(_))
    }

    /// The context of a lazy step.
    pub(crate) fn reader(&self) -> Reader<'_> {
        let mut reader = Reader::new(&self.store, Some(&self.opened), &self.ends);
        reader.gs_reading = self.gs_reading;
        reader.gs_stop = self.gs_stop;
        reader
    }

    /// [`Document::reader`] with a memory and the budget `Limits::items` for the configurations of
    /// `/Configs`. The warnings of the objects `seen` are given already.
    pub(crate) fn configs_reader(&self, seen: BTreeSet<ObjId>) -> Reader<'_> {
        let mut reader = self.reader().counting(
            self.limits.items,
            ("the configurations of /Configs", "Limits::items"),
        );
        reader.seen = seen;
        reader
    }

    /// A new opening view after an edit (R3); the one it replaces is returned.
    pub(crate) fn set_view(&mut self, view: View) -> View {
        let before = View {
            catalog: replace(&mut self.catalog, view.catalog),
            info: replace(&mut self.info, view.info),
            version: replace(&mut self.version, view.version),
            warnings: replace(&mut self.warnings, view.warnings),
            refusals: replace(&mut self.refusals, view.refusals),
            opened: replace(&mut self.opened, view.opened),
            tree: replace(&mut self.tree, view.tree),
            watch: replace(&mut self.watch, view.watch),
        };
        // The new view has the run of all pages; the run set before applies again. The page sizes
        // of `set_page_sizes` stay: they were taken before the edit, with the keys of the caller.
        if let Some(run) = &self.run {
            self.tree.run(run.iter().copied());
        }
        // The links are numbers of the tree before.
        self.ends.forget_links();
        before
    }

    /// Note what an [`Document::all_or_nothing`] that starts now puts back.
    pub(crate) fn put_aside(&mut self) {
        self.asides.push(Aside {
            view: None,
            version: self.version,
        });
    }

    /// The opening view and the version of [`Aside`] again.
    pub(crate) fn put_back(&mut self, aside: Aside) {
        if let Some(view) = aside.view {
            self.set_view(view);
        }
        self.version = aside.version;
    }
}

/// What an open [`Document::all_or_nothing`] puts back beside the store.
#[derive(Debug)]
pub(crate) struct Aside {
    /// The opening view of its start, set aside by the first rebuild inside it.
    pub(crate) view: Option<View>,
    /// The version of its start: [`Document::set_version`] changes it without a rebuild.
    version: Version,
}

/// The open view: what `open` reads and checks at once.
#[derive(Debug)]
pub(crate) struct View {
    catalog: Value,
    info: Option<Info>,
    version: Version,
    warnings: Vec<Warning>,
    refusals: Vec<Refusal>,
    opened: BTreeSet<ObjId>,
    tree: Tree,
    watch: Watch,
}

impl View {
    /// The catalog, `/Version`, trailer `/Info`, the type of `/OutputIntents` and the whole page
    /// tree. The build memory and the `Limits::open_items` budget are for this build; an overflow
    /// is a refusal, even if the reader that got the error swallowed it. `gs_reading` — the
    /// document's ([`Document::gs_reading`]): the null `/Kids` items; `gs_stop` — its stop variant
    /// ([`Document::open_gs_reading_stop`]).
    pub(crate) fn build(
        store: &Store,
        limits: &Limits,
        gs_reading: bool,
        gs_stop: bool,
        ends: &Ends,
    ) -> Result<View, Error> {
        let mut reader = Reader::building(store, limits.open_items, ends);
        reader.gs_reading = gs_reading;
        reader.gs_stop = gs_stop;
        let catalog = catalog(&mut reader)?;
        let version = version(&mut reader, &catalog)?;
        let info = info(&mut reader)?;
        output_intents_kind(&mut reader, &catalog)?;
        let tree = tree::read(&mut reader, &catalog, limits, store.file().is_none());
        if let Some(overflow) = reader.take_overflow() {
            return Err(overflow);
        }
        let tree = tree?;
        let mut warnings = store.warnings().to_vec();
        warnings.extend(reader.warnings);
        let watch = Watch::new(info.as_ref().and_then(Info::id), &tree, &reader.chained);
        Ok(View {
            catalog,
            info,
            version,
            warnings,
            refusals: reader.refusals,
            opened: reader.seen,
            tree,
            watch,
        })
    }

    /// The view rebuilt after an edit: an edit creates no defect the reading only tolerates. Under
    /// the default reading, a defect beyond the number of its kind that its object held in the view
    /// `before` the edit (one of a new object included) refuses as the open refused it before; the
    /// defects read at open stay readable, those of the page tree leave by
    /// [`Document::drop_null_kids`].
    pub(crate) fn refuse_new(&self, before: &[Refusal]) -> Result<(), Error> {
        if self.refusals.is_empty() {
            return Ok(());
        }
        let mut held: BTreeMap<(Option<ObjId>, Defect), usize> = BTreeMap::new();
        for refusal in before {
            *held.entry((refusal.object, refusal.defect)).or_default() += 1;
        }
        for refusal in &self.refusals {
            match held.get_mut(&(refusal.object, refusal.defect)) {
                Some(left) if *left > 0 => *left -= 1,
                _ => return Err(refusal.error.clone()),
            }
        }
        Ok(())
    }
}

/// The catalog: the dictionary of the trailer's `/Root` (Table 15), which says what it is. A `/Type`
/// that is absent or no `/Catalog` (Table 29) is read past with `pdf.gs_repair`.
fn catalog(reader: &mut Reader<'_>) -> Result<Value, Error> {
    let file = reader.file();
    let id = file
        .root()
        .ok_or_else(|| malformed(file, None, "no /Root in the trailer"))?;
    let refuse = |message: &str| malformed(file, Some(id), message);
    let catalog = reader
        .value(id)?
        .ok_or_else(|| refuse("the /Root catalog is missing"))?;
    if catalog.stream().is_some() {
        return Err(refuse("catalog is a stream, not a dictionary"));
    }
    if catalog.dict().is_none() {
        return Err(refuse(&format!(
            "catalog is not a dictionary: {}",
            kind_of(catalog.object())
        )));
    }
    let error = match reader.key_usable(&catalog, b"Type") {
        Ok(Ok(Got::Found(value)))
            if value.object().and_then(Object::as_name) == Some(b"Catalog") =>
        {
            return Ok(catalog);
        }
        Ok(Ok(Got::Absent)) => refuse("catalog has no /Type"),
        Ok(Ok(Got::Missing(target))) => refuse(&format!(
            "catalog /Type refers to a missing object {}",
            number(target)
        )),
        Ok(Ok(Got::Found(_))) => refuse("catalog /Type is not /Catalog"),
        Ok(Err(unusable)) => refuse(&unusable.text("catalog /Type")),
        Err(error) => reader.unread(error)?,
    };
    let text = format!(
        "{}: /Root names it, it is read as the catalog",
        error.message
    );
    reader.tolerate(Some(id), Defect::Catalog, error)?;
    reader.warn(warning(file, read::GS_REPAIR, Some(id), text));
    Ok(catalog)
}

/// The document version: the catalog's `/Version` — a name 'digits.digits', takes effect if greater
/// than the header; anything else — `pdf.version` and the header version (§7.7.2, Table 28).
fn version(reader: &mut Reader<'_>, catalog: &Value) -> Result<Version, Error> {
    let file = reader.file();
    let header = file.header();
    let id = catalog.holder();
    let got = match reader.key_usable(catalog, b"Version")? {
        Ok(got) => got,
        // gs draws on, under the stop variant too.
        Err(unusable) => {
            let error = malformed(file, Some(id), unusable.text("/Version"));
            let text = format!("catalog {}: version from the header", error.message);
            reader.remember(Some(id), Defect::Version, error);
            reader.warn(warning(file, "pdf.version", Some(id), text));
            return Ok(header);
        }
    };
    let found = match got {
        // A null value is the absent key (§7.3.7); a reference to a missing object is null
        // (§7.3.10), the key absent with a warning.
        Got::Absent => return Ok(header),
        Got::Found(value) if matches!(value.object(), Some(Object::Null)) => return Ok(header),
        Got::Missing(target) => {
            reader.warn(warning(
                file,
                "pdf.version",
                Some(id),
                format!(
                    "catalog /Version refers to a missing object {}: null (§7.3.10), the key is absent",
                    number(target)
                ),
            ));
            return Ok(header);
        }
        Got::Found(value) => value,
    };
    match found
        .object()
        .and_then(Object::as_name)
        .and_then(parse_version)
    {
        Some(version) => Ok(version.max(header)),
        None => {
            reader.warn(warning(
                file,
                "pdf.version",
                Some(id),
                format!(
                    "catalog /Version is not a name of the form 'digits.digits' ({}): version from the header",
                    kind_of(found.object())
                ),
            ));
            Ok(header)
        }
    }
}

fn parse_version(name: &[u8]) -> Option<Version> {
    let text = std::str::from_utf8(name).ok()?;
    let (major, minor) = text.split_once('.')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(major) || !digits(minor) {
        return None;
    }
    Some(Version {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
    })
}

/// The document information dictionary the trailer `/Info` gives.
#[derive(Clone, Debug)]
pub(crate) enum Info {
    /// The object at the end of the reference chain.
    At(Value),
    /// A dictionary in the trailer itself.
    Direct(Dict),
}

impl Info {
    fn dict(&self) -> &Dict {
        match self {
            Info::At(value) => value.dict().unwrap_or_else(|| empty()),
            Info::Direct(dict) => dict,
        }
    }

    fn id(&self) -> Option<ObjId> {
        match self {
            Info::At(value) => value.id(),
            Info::Direct(_) => None,
        }
    }
}

/// The trailer `/Info` as every reader takes it: the dictionary, with its object, or `None` for
/// no information.
pub(crate) fn info_in(store: &Store, ends: &Ends) -> Result<Option<(Option<ObjId>, Dict)>, Error> {
    let info = info(&mut Reader::new(store, None, ends))?;
    Ok(info.map(|info| (info.id(), info.dict().clone())))
}

/// The trailer `/Info`: an indirect reference to a dictionary (Table 15). `null`, a reference to
/// a null and a reference to a missing object — no document information (§7.3.7, §7.3.10). A
/// reference chain is followed to its end (§7.3.10) and a direct dictionary is read, under the stop
/// variant too; any other value is no information, with `pdf.gs_repair`.
fn info(reader: &mut Reader<'_>) -> Result<Option<Info>, Error> {
    let file = reader.file();
    // The place is the trailer section of the original if the trailer was not edited: for an edited
    // one the old offset would point to the wrong trailer.
    let offset = file
        .file()
        .filter(|source| source.trailer() == file.trailer())
        .and_then(|source| source.index().revisions.first())
        .map(|revision| revision.offset);
    let refuse = |object: Option<ObjId>, message: String| Error {
        kind: ErrorKind::Malformed,
        message,
        object,
        offset,
    };
    // The defect belongs to the trailer, whatever object the refusal names.
    let nothing = |reader: &mut Reader<'_>, error: Error| {
        let (object, text) = (error.object, error.message.clone());
        reader.tolerate(None, Defect::Info, error)?;
        let text = format!("{text}: no document information");
        reader.warn(warning(file, read::GS_REPAIR, object, text));
        Ok(None)
    };
    let id = match file.trailer().get(b"Info") {
        // Under the stop variant a null `/Info` refuses (`info_n`).
        Some(Object::Null) if reader.gs_stop => {
            return Err(refuse(None, format!("trailer /Info is null{STOP}")));
        }
        None | Some(Object::Null) => return Ok(None),
        Some(Object::Ref(id)) => *id,
        Some(Object::Dict(dict)) => {
            let text = "trailer /Info is a direct dictionary, not an indirect reference";
            reader.remember(None, Defect::Info, refuse(None, text.into()));
            let text = format!("{text}: it is read");
            reader.warn(warning(file, read::GS_REPAIR, None, text));
            return Ok(Some(Info::Direct(dict.clone())));
        }
        Some(other) => {
            let kind = kind_of(Some(other));
            let text = format!("trailer /Info is not a reference to a dictionary: {kind}");
            return nothing(reader, refuse(None, text));
        }
    };
    // An edit of the object the trailer names reads the information anew, also where it gives none.
    reader.chained.insert(id);
    let (end, parsed) = match reader.usable(id, true) {
        Ok(Ok(Got::Found(value))) => (value.holder(), value),
        Ok(Ok(Got::Missing(target))) => {
            // A free entry does not stop (`info_m`); a number with no cross-reference entry is
            // not measured and stops as the other keys.
            if reader.stop_got(&Got::Missing(target), false) {
                return Err(refuse(
                    None,
                    format!(
                        "trailer /Info refers to a missing object {}{STOP}",
                        number(target)
                    ),
                ));
            }
            reader.missing(None, "trailer /Info", target, ABSENT);
            return Ok(None);
        }
        Ok(Ok(Got::Absent)) => return Ok(None),
        Ok(Err(unusable)) => return nothing(reader, refuse(None, unusable.text("trailer /Info"))),
        Err(error) => {
            let error = reader.unread(error)?;
            return nothing(reader, error);
        }
    };
    match parsed.object() {
        Some(Object::Dict(_)) => {}
        Some(Object::Null) => return Ok(None),
        Some(other) => {
            let kind = kind_of(Some(other));
            let text = format!("trailer /Info is not a dictionary: {kind}");
            return nothing(reader, refuse(Some(end), text));
        }
        None => {
            return nothing(
                reader,
                refuse(Some(end), "trailer /Info is a stream".into()),
            );
        }
    }
    if end != id {
        let text = "trailer /Info is not a dictionary: reference".into();
        reader.remember(None, Defect::Info, refuse(Some(id), text));
        // gs reads the information behind two references, not behind more.
        let two = matches!(
            file.get(id)?.as_deref().map(|parsed| &parsed.body),
            Some(Body::Object(Object::Ref(next))) if *next == end
        );
        if !two {
            let text = format!(
                "standard: trailer /Info refers to object {}, whose value is a reference: the \
                 value is object {} at the chain's end (§7.3.10)",
                number(id),
                number(end)
            );
            reader.warn(warning(file, read::BY_STANDARD, None, text));
        }
    }
    Ok(Some(Info::At(parsed)))
}

/// The catalog's `/OutputIntents` is an array (§14.11.5); the items are read by `output_intents`.
/// Another kind and a looping chain are no output intents, with a `pdf.gs_repair` note, in every
/// reading.
fn output_intents_kind(reader: &mut Reader<'_>, catalog: &Value) -> Result<(), Error> {
    let file = reader.file();
    let id = Some(catalog.holder());
    match intents::array_of(reader, catalog)? {
        Ok(_) => {}
        Err(text) => {
            let error = malformed(file, id, text.clone());
            reader.remember(id, Defect::OutputIntents, error);
            let text = format!("{text}: no output intents");
            reader.warn(warning(file, read::GS_REPAIR, id, text));
        }
    }
    Ok(())
}
