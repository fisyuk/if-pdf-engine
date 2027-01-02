//! Decoded page parts kept between renders: the ICC links of the colour converter and the
//! decoded image rows of one document, in a bounded store.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use ifpdf_color::{LinkKey, LinkStore, LinkTable, SharedLink};
use ifpdf_model::{Body, Document, ObjId};

use crate::image::Kept;
use crate::kept_key::{self, Source, Tables};
use crate::kept_record::{self, ImageRecord, ImageRecords};
use crate::{CensusRecord, ColorLimits, KeepBlack, Options, PageRecord, PreparedPage, Profiles};

/// What a render decodes once and can serve again, kept for one document: the ICC links of the
/// colour converter and the decoded image rows at any resolution, and per page and options the
/// page record: what the render derived from the page's content before rasterisation.
///
/// A render whose [`Options::kept`] names the store gives the same result as a fresh render of the
/// same document, page and options, byte for byte: the same plates, warnings, repairs, counters
/// and refusals. A served entry replaces only its creation (the link build, the image decode);
/// every counter and limit check of the creation runs as in a fresh render. Only the actual work
/// that the `*_measured` functions report as their second value is lower.
///
/// - **One document.** A render uses the store only when its `doc` is the kept document (the same
///   `Document` value, [`KeptDocument::document`]); another document renders as without the store.
///   The store holds an `Arc` of the document: while it lives the document cannot be edited or
///   dropped.
/// - **Both pages of a viewer.** One store serves the page without its comments and the page with
///   them ([`crate::AnnotationChoice`], [`Options::annotations`]): the decoded images are shared,
///   the page records are kept per choice.
/// - **One `Profiles` value.** A link is kept for the colour configuration of the render
///   ([`Options::profiles`], [`Options::color`] but its spot ceiling, [`Options::draft`],
///   [`Options::bpc`], [`Options::keep_black`], the colour keys, [`Options::color_gs`] and its
///   rollback). `Profiles` compares by pointer: a caller reuses one `Profiles` value across the
///   renders of a store; a new one is another configuration and builds its links again.
/// - **Bound.** The store holds at most `limit` bytes (the links' transform memory, the image rows
///   and their notes, and the images being captured), the least recently used entries evicted first
///   (under a set [`crate::Limits::cut_page_bytes`], the cut page records it kept leave before
///   every other entry, but for those of a window that holds the whole page); an entry larger than
///   the limit less the captures in progress is not kept, `0` keeps nothing. The names of
///   [`Options::left_out`] that the pages of a set are kept by count too, once for all of them that
///   share the caller's set. The store's bytes are outside the render's `memory` limit. An image
///   record is not reserved before its decode, and an image larger than the limit or
///   [`crate::Limits::image_bytes`] is not captured, unless it has no filter. A capture counts as
///   it grows: in chunks of whole rows, each charged to the limit before it is allocated, evicting
///   entries. A capture whose next chunk does not fit beside the other captures in progress is
///   dropped and the image decoded as without it. A capture that ends early (a stopped or failed
///   decode) may already have evicted entries. An entry evicted while a render still reads it (a
///   record being served) is freed when that render drops it.
/// - **Windows and levels.** A page record is kept per page and per options, [`Options::window`],
///   [`Options::threads`], [`crate::Limits::memory`], [`crate::Limits::cut_page_bytes`] and
///   [`ColorLimits::spots`] aside: every window of one resolution (a zoom level of a viewer) shares
///   it at any thread count, memory limit and spot ceiling, and a tile of a kept level replays only
///   the rasterisation of the page's fill list. [`crate::Spent`] and the refusals are those of a
///   fresh render at the thread count of the render served. So a record serves only its own count
///   where they are not known for another: its page has a JPEG image whose restart markers let it
///   decode in bands on several threads and one of these: it is damaged and was decoded on one
///   thread; it was decoded on several, and [`crate::Limits::codec_memory`] is below their number
///   times one decoder's working set; [`crate::Limits::image_work`] leaves less than one more
///   decode above the page's work. No other page record serves a count of several at which
///   `codec_memory` is below that product. A window's records are those of what it processes
///   (it leaves out the objects that miss it and cuts an image draw to its area), and whatever
///   serves a render gives that render's fresh records:
///   a record put by a window render that left an object out or cut a
///   draw serves that window only; one that left nothing out and cut nothing serves renders
///   without a window and windows that hold its window; one put without a window serves only
///   renders without a window. A window render puts a prepared page: its walk makes every call of
///   the page whatever the window leaves out, and a replay leaves out again what its own window
///   misses. It keeps the answers of the objects its window processed that a window missing them
///   takes (path sites, clip areas, shading draws; an image reading only where its own window
///   misses it too), and no answer of the whole page, whose objects its window leaves out decide
///   it; no text show takes a shortcut in place of its glyphs. Of several such renders at once one
///   records the prepared page and the others only render: the store holds one growing copy of a
///   level, not one per call. [`KeptStats::redone`] counts a served render that took a shading or
///   image record from the prepared page and then refused, or drew a tiling pattern another way
///   than the render that prepared it. Records of several resolutions live at once, evicted least
///   recently used first with the other entries. A record whose render left an object out or cut a
///   draw to its window is not kept when larger than [`crate::Limits::cut_page_bytes`]
///   ([`KeptStats::cut_pages_dropped`]), and the render stops collecting it once it passes them; a
///   record of a window that holds the whole page is not bounded: it serves every repeat of that
///   window.
///
/// - **The ink list.** The census of a page (its inks, features and page group colour space, which
///   choose the plates) is kept per page and per options, with [`Options::ppi`], the window and the
///   limits [`crate::Limits::for_ppi`] and [`ColorLimits::for_ppi`] scale aside, so the first
///   render at another `ppi` does not read the content for it again ([`KeptStats::census`],
///   [`KeptStats::census_hits`]). It is one for every set of [`Options::left_out`]: a page drawn
///   without some of its paints keeps its plates. [`Options::resolution`] is part of the key: each
///   of its values reads the content once. A page with a valid `/FixedPrint`, a document that reads
///   external files and one opened as the stop variant keep none.
/// - **Not served.** A record serves only a render whose fresh path is the fill list in one pass
///   and whose own planes' memory, with the record's largest need of the content's run above it, is
///   within [`crate::Limits::memory`]. The fill list is the path of every window render that is not
///   rough, at any height of the window, the whole page included, and at any thread count; and of a
///   render without a window whose page is taller than one band ([`Options::threads`] above 1 or
///   [`Options::band_rows`] set). A page rendered without a window in one band and a render in
///   several passes ([`crate::render_rows`]) render fresh, with links and images still served, and
///   put no record; a rough window render ([`Options::rough_window`]) neither puts one nor takes
///   one.
///   [`KeptStats::pages`] counts the records, [`KeptStats::page_hits`] the renders served.
/// - **Entries of other crates.** [`KeptDocument::entry`] keeps a value another crate builds for
///   this document (the preview's output link), counted and evicted with the rest.
/// - **Flate restart indexes.** A decode of a large Flate image stream (at least 2 MiB decoded,
///   its chain one `/FlateDecode`, a predictor's row the image row) also keeps the stream's restart
///   points, a few MB, beside its record: while the store is too small for the page's image
///   records, an image drawn again inflates only the rows its window samples, from the latest
///   point before them, instead of the whole stream. The rows, notes and charge are the decode's.
///   [`KeptStats::resumed`] counts the draws served so.
/// - **External data.** An image stream with `/F` (its data in an external file, ISO 32000-2,
///   7.3.8.2), or a JBIG2 one whose `/JBIG2Globals` stream has it, is not kept: it is decoded on
///   every render, so a changed file is never served. A render that looked for an external file,
///   found or not, puts neither its page record nor its prepared page (nor does one beside which
///   another render of the document looked for one); a page that names none keeps both, whatever
///   the document's setting.
/// - **Repaired checksums.** An image whose Flate checksum the document repaired (a warning given
///   once per object) is not kept, nor offered to an [`ImageRecords`] hook: it is decoded in every
///   render.
/// - **Images without a filter**. The rows of an image stream without a filter (`/Filter` absent,
///   null, an empty array, or a `/Crypt` that changes nothing) are the document's own bytes, so
///   its record holds none and points into them: it takes a few hundred bytes and its notes, and
///   is kept whatever the image's size. It is kept by its object, so two objects of equal bytes
///   have two records, its data are not hashed, and an [`ImageRecords`] hook is neither asked for
///   it nor offered it: in a store of [`KeptDocument::with_records`] the first draw of such an
///   image after the file is opened again is not served. A later draw reads the rows from the
///   document's [`ifpdf_model::Bytes`], so a file mapped into memory and overwritten in place
///   changes images already drawn. The record keeps those bytes alone, not the document, and only
///   while the store or a render in progress holds the record.
/// - **Contents**. An image record is kept by the image's content, not its object: images of one
///   content in several objects share one record and one Flate restart index, decoded once, and
///   charged, counted and evicted once. The content is a SHA-256 digest of the image stream's
///   encoded data (with the bytes past it that a decode may read when no filter is in effect) and
///   of its dictionary's entries that ISO 32000-2 defines for an image (Tables 5, 87, 91 and 144),
///   less those that name, structure, describe or hide it (`/Name`, `/StructParent`, `/ID`, `/OPI`,
///   `/Metadata`, `/OC`, `/AF`, `/Measure`, `/PtData`), with every value they reach (masks, colour
///   spaces, profiles, decode parameters) taken by value, never by object number; a private key is
///   left out. An image is kept by its object instead when it has no filter, when a stream it
///   reaches (a mask, an alternate image, a colour profile) has data in an external file, when its
///   colour space is a name other than a device family (a space of the current resources), when
///   what it reaches loops, nests over 32 levels or fails to parse, or when the bytes the store
///   hashes would pass 64 MiB plus 4 × the encoded bytes of the images keyed
///   ([`KeptStats::key_bytes`]). An image with a filter whose record cannot be kept (larger than
///   the limit or [`crate::Limits::image_bytes`]) keeps only its Flate restart index, by its
///   object. The digest is computed at an image's first draw through the store, outside the store's
///   lock; the store remembers it per image, and the digest of every indirect array, dictionary and
///   stream it reached. These tables count in [`KeptStats::held`], not in [`KeptStats::items`], and
///   are dropped whole when the other entries are gone and the limit is still passed. A store of
///   limit 0 keys by object.
/// - **Records outside the process**. A store made by [`KeptDocument::with_records`] keeps decoded
///   image records past its memory and the process through the embedder's [`ImageRecords`]. When a
///   draw reads an image (its rows, a DCT or JPX image's window, its profile header) that the
///   memory misses, the store asks the hook once for the record of the image's
///   [`crate::RecordKey`]; a valid record is served as a memory hit, its rows from the buffer the
///   hook gave, and kept in memory as a decoded record; a missing, short or damaged one is a miss,
///   rejected to the hook when damaged, and the image is decoded. Each record decoded whole is
///   offered to the hook at once, sharing its rows (no copy); a stopped, failed or cancelled
///   decode, or one of a repaired checksum, offers nothing, nor does a record served from memory or
///   from the hook. Only images keyed by their content are asked and offered: not one kept by its
///   object (one without a filter among them), an inline image, one with data in an external file,
///   one whose record is not kept (larger than the limit or [`crate::Limits::image_bytes`]), nor
///   any of a store of limit 0. A key names the record format, the content, the row slicing, mask
///   role and limits, the opened image's layout, whether the document repairs checksums and the
///   engine ([`crate::records_identity`]); a get checks the format, the key, the sizes, the length
///   and a CRC-32 before the record is served. The hook's calls run on the render's threads, never
///   under the store's lock. A render through the hook gives the plates, warnings, repairs,
///   counters and refusals of a fresh render; [`KeptStats::records_asked`],
///   [`KeptStats::records_read`], [`KeptStats::records_rejected`] and [`KeptStats::records_put`]
///   count the calls.
/// - **Threads.** A clone shares the store. Renders of one store may run at once on several
///   threads; the store is locked only to look up, put and evict. No render waits for another: two
///   that draw an image the store misses at once each decode it.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_render::{KeptDocument, Options, render};
///
/// let bytes = std::fs::read("in.pdf").unwrap();
/// let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default()).unwrap());
/// // One store per document, at most 256 MiB.
/// let kept = KeptDocument::new(doc.clone(), 256 << 20);
/// let page = doc.page(1).unwrap().unwrap();
/// for ppi in [72, 150] {
///     let mut options = Options::new(ppi);
///     options.kept = Some(kept.clone());
///     let rendered = render(&doc, &page, &options).unwrap();
///     println!("{ppi} ppi: {} plates", rendered.plates.planes.len());
/// }
/// println!("{:?}", kept.stats());
/// ```
#[derive(Clone)]
pub struct KeptDocument(Arc<Inner>, Option<Arc<Turn>>);

/// The counters of a [`KeptDocument`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeptStats {
    /// The bytes the entries hold now. The image captures in progress are not in it, though they
    /// count against the limit. Entries are counted as the system allocator's blocks (the macOS
    /// class table; an estimate elsewhere), not as data lengths. A clip area that the prepared page
    /// ([`KeptStats::clip_areas`]) and the image draws of page records share counts once, as long as
    /// one of them holds it.
    pub held: u64,
    /// The entries now.
    pub items: u64,
    /// Lookups that found an entry. An image record over the `image_work` left is still counted,
    /// though the image is then decoded as without the store.
    pub hits: u64,
    /// Lookups that found no entry: the sum of [`KeptStats::image_misses`],
    /// [`KeptStats::page_misses`], [`KeptStats::link_misses`] and [`KeptStats::entry_misses`].
    pub misses: u64,
    /// Of [`KeptStats::misses`], the lookups of image records.
    pub image_misses: u64,
    /// Of [`KeptStats::misses`], the lookups of page records.
    pub page_misses: u64,
    /// Of [`KeptStats::misses`], the lookups of colour links.
    pub link_misses: u64,
    /// Of [`KeptStats::misses`], the lookups of [`KeptDocument::entry`].
    pub entry_misses: u64,
    /// Entries evicted by the limit.
    pub evicted: u64,
    /// The page records now (of [`KeptStats::items`]).
    pub pages: u64,
    /// Renders served from a page record: phase A skipped.
    pub page_hits: u64,
    /// Image draws served from a Flate restart index: the image's record was not held, and only
    /// the rows the draw samples were inflated. Its lookups count in neither
    /// [`KeptStats::hits`] nor [`KeptStats::misses`].
    pub resumed: u64,
    /// The prepared pages now (of [`KeptStats::items`], not of [`KeptStats::pages`]): the calls of
    /// a window render's walk (every call, whatever the window leaves out).
    ///
    pub prepared: u64,
    /// The bytes the prepared pages hold now (of [`KeptStats::held`]).
    pub prepared_held: u64,
    /// Renders served from a prepared page, the walk replayed.
    pub prepared_hits: u64,
    /// The ink lists of pages now (of [`KeptStats::items`], not of [`KeptStats::pages`]): one per
    /// page and options, whatever [`Options::ppi`].
    pub census: u64,
    /// The censuses taken from an ink list, one per pass of a render that needs it. Its lookups
    /// count in neither [`KeptStats::hits`] nor [`KeptStats::misses`].
    pub census_hits: u64,
    /// Path sites of those renders served by the outside work on record: a fill or stroke whose box
    /// misses the window, under room no smaller than its need, took the put's answer without the
    /// walker or the stroker, a text paint's glyph strokes too. No text show takes it in place of
    /// its glyphs. A render adds its count when it returns, a refused one included.
    ///
    pub shortcuts: u64,
    /// Paints those renders passed without a visit: a path paint, an image or a shading whose box
    /// misses the window, with the operators before it, in runs of such paints; on pages with
    /// transparency too. A text show, a paint with a pattern or a soft mask and a paint whose own
    /// check keeps it are visited one by one and not counted. A render adds its count when it
    /// returns, a refused one included.
    pub units_skipped: u64,
    /// Renders from a prepared page rendered again: the render took a shading or image record from
    /// the prepared page and then refused; the second one takes none, since a fresh render may
    /// refuse in another order. Also one that near [`crate::Limits::work`] drew the cells of a
    /// tiling pattern another way than the render that prepared the page: the second one reads the
    /// content.
    pub redone: u64,
    /// Clip areas those renders took from the prepared page instead of building them: the put
    /// keeps the areas it built over the whole page, rectangles too, within the smaller of 512
    /// MiB and an eighth of the store's limit. A render adds its count when it returns, a refused
    /// one included.
    pub clip_areas: u64,
    /// Draws by a shading those renders answered from the prepared page: a fill with a shading
    /// pattern or `sh`, of types 2 to 7, that misses the window, or whose area is empty, under
    /// room no smaller than its need: the fill, the `/BBox` clip and the evaluation are the put's.
    /// The records share the budget of [`KeptStats::clip_areas`]. A render adds its count when it
    /// returns, a refused one included.
    pub shadings: u64,
    /// Passes over an image's samples, or over its `/SMask`'s, those renders answered from the
    /// prepared page: the window misses the image, and the stream is not decoded nor its rows
    /// read. The records share the budget of [`KeptStats::clip_areas`].
    ///
    /// Kept only where the putting window also missed the image's area, for an image whose sides
    /// lie along the page's, in a Device or ICCBased space or an Indexed one over them, drawn onto
    /// CMYK plates (outside a group whose own colour space is not a Device one) or into a soft
    /// mask, its own `/SMask` included. A DCT or JPX image takes its record only while the store
    /// holds its rows. None is kept, and the stream is read for every window, for an image in a
    /// tiling cell or a Type 3 glyph, one with a colour key in effect or smoothed by the
    /// `/Interpolate` filter, a stencil mask, a `/Mask` stream (the image under it keeps its own),
    /// an image whose clip is empty, a JPX image whose own `colr` 17 (gray) is its space, one with
    /// data in an external file, and a 16-bit gray one of more than 4,096 distinct values.
    ///
    /// A render adds its count when it returns, a refused one included.
    pub images: u64,
    /// The token bytes hashed to key image records by their contents: dictionaries, data and the
    /// values they reach. Per store at most 64 MiB plus 4 × the encoded bytes of the image streams
    /// keyed; an image whose key would pass it is kept by its object. Nothing is hashed for an
    /// image without a filter: it is kept by its object.
    pub key_bytes: u64,
    /// The asks of the hook of image records ([`KeptDocument::with_records`]): its `get` calls.
    ///
    pub records_asked: u64,
    /// The records the hook gave that were valid and served.
    pub records_read: u64,
    /// The records the hook gave that were rejected ([`crate::Rejected`]).
    pub records_rejected: u64,
    /// The records offered to the hook: its `put` calls.
    pub records_put: u64,
    /// Page records whose render left an object out or cut a draw to its window, not kept because
    /// their bytes passed [`crate::Limits::cut_page_bytes`]: refused at the put, or dropped as
    /// they grew.
    pub cut_pages_dropped: u64,
}

impl KeptStats {
    /// A lookup that found no entry, counted in [`KeptStats::misses`] and in its kind's field.
    fn miss(&mut self, kind: fn(&mut KeptStats) -> &mut u64) {
        self.misses += 1;
        *kind(self) += 1;
    }
}

/// What one render through a store notes at its first lookup, for all its passes and attempts: made
/// by [`KeptDocument::in_turn`], held by [`crate::Pass`] and by the render's own handle of the
/// store; a handle the host holds has none.
#[derive(Debug)]
pub(crate) struct Turn {
    /// [`Document::external_reads`] then (D1).
    external: u64,
}

struct Inner {
    doc: Arc<Document>,
    limit: u64,
    store: Mutex<Store>,
    /// [`KeptDocument::replay_whole`].
    whole: std::sync::atomic::AtomicBool,
    /// The embedder's storage of image records outside the process.
    records: Option<Arc<dyn ImageRecords>>,
}

#[derive(Default)]
struct Store {
    tick: u64,
    stats: KeptStats,
    /// The bytes of the captures in progress, charged by their [`Charge`]s: after every
    /// operation `held + pending ≤ limit`.
    pending: u64,
    /// The levels being recorded: at most one live claim of a key.
    claims: Vec<Claim>,
    /// The colour configurations with their link entries, by id.
    confs: BTreeMap<u64, Conf>,
    next: u64,
    entries: BTreeMap<EntryKey, Entry>,
    /// The clip areas of the entries by address: the blocks of each and how many entries hold it.
    /// `stats.held` counts one from its first holder to its last.
    areas: BTreeMap<usize, (u64, usize)>,
    /// The keys compared by equality only (page records, values of other crates), by the id of
    /// their [`EntryKey::Keyed`] entry.
    keys: BTreeMap<u64, Box<dyn Any + Send + Sync>>,
    /// The entries by their last use: the least recent first.
    order: BTreeMap<u64, EntryKey>,
    /// The marked entries of `order`, which leave first.
    marked: BTreeMap<u64, EntryKey>,
    /// The rows the wanted-rows scans of the draws served from an index examined.
    ///
    scanned: u64,
    /// The content keys' tables, outside `entries`.
    tables: Tables,
    /// The bytes of `tables`, in `stats.held`.
    table_bytes: u64,
    /// The encoded bytes of the image streams keyed: the variable part of the cap of
    /// [`KeptStats::key_bytes`].
    reached: u64,
}

/// The claim of a recording in progress on the prepared page of its level: it lives as long as
/// the [`Charge`] of `owner`.
struct Claim {
    owner: u64,
    key: PreparedKey,
    /// The cancel flag of the recording's render: once set, the claim holds nobody back.
    cancel: ifpdf_host::Cancel,
}

struct Conf {
    config: Arc<Config>,
    /// The link entries of the configuration.
    links: u64,
}

/// The colour configuration of a render: the [`Options`] fields from which the render builds the
/// options of its colour converter. A link is served only to a render of an equal configuration,
/// compared by the equality of `Options`; the store holds the clones, so a field compared by
/// pointer ([`Profiles`]) cannot match a new value at a reused address.
///
/// [`Options::icc_cmyk`] is not here: it chooses which links a render asks for, nothing a link
/// holds, so renders of both modes share them. The records of the page compare the whole
/// [`Options`].
#[derive(Clone, PartialEq)]
struct Config {
    profiles: Profiles,
    /// `icc_memory` and `profile_bytes` refuse inside the link build, whose peak `ifpdf-icc` does
    /// not report, so a hit could not replay their refusal. `spots` is 0 here: the ceiling refuses
    /// the page's planes before any link and chooses nothing a link holds.
    color: ColorLimits,
    draft: bool,
    bpc: bool,
    keep_black: KeepBlack,
    keys_color: Option<Arc<ifpdf_color::Overrides>>,
    color_gs: ifpdf_color::ColorGs,
    rollback_color_gs: ifpdf_color::ColorGs,
}

impl Config {
    fn of(options: &Options) -> Config {
        Config {
            profiles: options.profiles.clone(),
            color: ColorLimits {
                spots: 0,
                ..options.color
            },
            draft: options.draft,
            bpc: options.bpc,
            keep_black: options.keep_black,
            keys_color: options.keys.color.clone(),
            color_gs: options.color_gs,
            rollback_color_gs: options.rollback.color_gs,
        }
    }
}

/// The key of a decoded image record. The rows of a decode depend on:
/// - `source`: the image stream after the choice of `/Alternates` (for a mask, the mask stream),
///   by its content or its object ([`KeptDocument::source`]);
/// - `row_bytes`, `height`: the row slicing, as in the key of the pass record;
/// - `mask`: the stream is decoded as a soft or stencil mask, whose decoding faults refuse where
///   an image's are drawn;
/// - `image_bytes`, `codec_memory` ([`crate::Limits`]): the decode reads them as budgets inside
///   the codecs (the Flate output budget, the DCT and JPX decoder caps), not only as a final
///   check; they are not resolution limits ([`crate::Limits::for_ppi`] keeps them).
///
/// The [`ifpdf_image::Layout`] of the opened image (the dictionary, the codec header, the colour
/// space after `/Default*`) is held by the record and must be equal at a hit. `image_work` is not
/// in the key: a hit is served only when the work left covers the record's charge, else the image
/// is decoded as without the store.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ImageKey {
    pub(crate) source: Source,
    pub(crate) row_bytes: usize,
    pub(crate) height: u32,
    pub(crate) mask: bool,
    pub(crate) image_bytes: u64,
    pub(crate) codec_memory: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EntryKey {
    Link(u64, LinkKey),
    Image(ImageKey),
    /// The Flate restart index of the image of the same key.
    Index(ImageKey),
    /// A key compared by equality only ([`Store::keys`]): a page record or a value of another
    /// crate.
    Keyed(u64),
}

enum Value {
    Link(SharedLink),
    Image(ifpdf_image::Layout, Arc<Kept>),
    /// A value of another crate (D15).
    Other(Arc<dyn Any + Send + Sync>),
    /// A page record (P2, D9).
    Page(Arc<PageRecord>),
    /// A prepared page.
    Prepared(Arc<PreparedPage>),
    /// The census of a page.
    Census(Arc<CensusRecord>),
    /// The Flate restart index of an image stream.
    Index(ifpdf_image::Layout, Arc<Index>),
}

/// The Flate restart index of an image stream with what the decode that built it gave, as an
/// image record holds them: its notes and its `image_work` charge.
pub(crate) struct Index {
    pub(crate) index: ifpdf_image::FlateIndex,
    pub(crate) notes: ifpdf_image::Notes,
    pub(crate) work: u64,
    /// The bytes in the store: the index's and the notes'.
    pub(crate) bytes: u64,
}

/// The bytes of an entry: its own and, by address with their blocks, the clip areas it holds,
/// which other entries may hold too, as the names of its key are ([`PageKey::sized`]).
///
#[derive(Default)]
pub(crate) struct Size {
    own: u64,
    /// Each area one time; the entry keeps it alive, so its address names it.
    areas: Vec<(usize, u64)>,
}

impl Size {
    /// The size of an entry of `bytes` that count every one of `areas`.
    pub(crate) fn new(bytes: u64, mut areas: Vec<(usize, u64)>) -> Size {
        let own = areas.iter().map(|(_, blocks)| blocks);
        let own = bytes.saturating_sub(own.sum::<u64>());
        areas.sort_unstable();
        areas.dedup_by_key(|(area, _)| *area);
        Size { own, areas }
    }

    /// The entry also holds the block at `address`, of `blocks` bytes with what it holds.
    fn holding(mut self, address: usize, blocks: u64) -> Size {
        self.areas.push((address, blocks));
        self
    }

    /// The bytes of the entry alone in a store.
    fn full(&self) -> u64 {
        (self.areas.iter()).fold(self.own, |sum, (_, blocks)| sum.saturating_add(*blocks))
    }
}

impl From<u64> for Size {
    fn from(own: u64) -> Size {
        Size {
            own,
            areas: Vec::new(),
        }
    }
}

struct Entry {
    value: Value,
    size: Size,
    tick: u64,
    /// A cut page record kept under a set [`crate::Limits::cut_page_bytes`]: in
    /// [`Store::marked`].
    marked: bool,
}

impl KeptDocument {
    /// A store for `doc` holding at most `limit` bytes; `0` keeps nothing. Entries are counted as
    /// the system allocator's blocks (the macOS class table; an estimate elsewhere), not as data
    /// lengths.
    pub fn new(doc: Arc<Document>, limit: u64) -> KeptDocument {
        KeptDocument::made(doc, limit, None)
    }

    fn made(
        doc: Arc<Document>,
        limit: u64,
        records: Option<Arc<dyn ImageRecords>>,
    ) -> KeptDocument {
        let inner = Inner {
            doc,
            limit,
            store: Mutex::new(Store::default()),
            whole: std::sync::atomic::AtomicBool::new(false),
            records,
        };
        KeptDocument(Arc::new(inner), None)
    }

    /// [`KeptDocument::new`] with `records`, the embedder's storage of image records outside the
    /// process ("Records outside the process" above). One hook may serve any number of stores
    /// and documents: a record's key names no document or object.
    pub fn with_records(
        doc: Arc<Document>,
        limit: u64,
        records: Arc<dyn ImageRecords>,
    ) -> KeptDocument {
        KeptDocument::made(doc, limit, Some(records))
    }

    /// While `on`, a prepared page replays every call: no unit is skipped. For tests only.
    #[doc(hidden)]
    pub fn replay_whole(&self, on: bool) {
        self.0.whole.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// [`KeptDocument::replay_whole`].
    pub(crate) fn whole(&self) -> bool {
        self.0.whole.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The kept document: a render uses the store only for it.
    pub fn document(&self) -> &Arc<Document> {
        &self.0.doc
    }

    /// The counters now.
    pub fn stats(&self) -> KeptStats {
        let store = self.0.store.lock().unwrap_or_else(|e| e.into_inner());
        KeptStats {
            held: store.stats.held,
            items: store.entries.len() as u64,
            pages: store
                .entries
                .values()
                .filter(|entry| matches!(entry.value, Value::Page(_)))
                .count() as u64,
            prepared: store
                .entries
                .values()
                .filter(|entry| matches!(entry.value, Value::Prepared(_)))
                .count() as u64,
            prepared_held: store
                .entries
                .values()
                .filter(|entry| matches!(entry.value, Value::Prepared(_)))
                .map(|entry| entry.size.full())
                .sum(),
            census: store
                .entries
                .values()
                .filter(|entry| matches!(entry.value, Value::Census(_)))
                .count() as u64,
            ..store.stats
        }
    }

    /// A test hook: the rows that the draws served from a Flate restart index looked at to find
    /// the rows they want. Not a counter of [`KeptStats`]; it may change or go.
    #[doc(hidden)]
    pub fn scanned_rows(&self) -> u64 {
        self.0
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .scanned
    }

    /// A value another crate keeps for this document, looked up by the type and the equality of
    /// `key`. On a miss `build` gives the value and its bytes; the value is put when the bytes
    /// fit `limit − pending`, `pending` the bytes of the image captures in progress, and counted
    /// and evicted with the store's other entries. A failed build puts nothing. Lookups count as
    /// [`KeptStats::hits`] and [`KeptStats::misses`]. A value of one key type and another value
    /// type is not served: the value is built again and replaces it.
    pub fn entry<K, T, E>(
        &self,
        key: K,
        build: impl FnOnce() -> Result<(T, u64), E>,
    ) -> Result<Arc<T>, E>
    where
        K: Any + PartialEq + Send + Sync,
        T: Any + Send + Sync,
    {
        if let Some(mut store) = self.lock() {
            let found = match store.keyed(&key) {
                Some(id) => match store.get(&EntryKey::Keyed(id)) {
                    Some(Value::Other(value)) => value.clone().downcast::<T>().ok(),
                    _ => None,
                },
                None => None,
            };
            match found {
                Some(value) => {
                    store.stats.hits += 1;
                    return Ok(value);
                }
                None => store.stats.miss(|stats| &mut stats.entry_misses),
            }
        }
        let (value, bytes) = build()?;
        let value = Arc::new(value);
        if let Some(mut store) = self.lock() {
            let shared: Arc<dyn Any + Send + Sync> = value.clone();
            store.put_keyed(self.0.limit, key, Value::Other(shared), bytes, false);
        }
        Ok(value)
    }

    /// Drop every entry; the counters of hits, misses and evictions stay, and the image captures in
    /// progress stay charged to the limit.
    pub fn clear(&self) {
        let mut store = self.0.store.lock().unwrap_or_else(|e| e.into_inner());
        store.entries.clear();
        store.areas.clear();
        store.order.clear();
        store.marked.clear();
        store.confs.clear();
        store.keys.clear();
        store.tables = Tables::default();
        store.table_bytes = 0;
        store.stats.held = 0;
    }

    /// The store lock; `None` when poisoned: the render goes on as without the store.
    fn lock(&self) -> Option<MutexGuard<'_, Store>> {
        self.0.store.lock().ok()
    }

    /// The link table of the configuration of `options`.
    pub(crate) fn links(&self, options: &Options) -> LinkTable {
        let config = Config::of(options);
        let found = self.lock().map(|mut store| {
            match store.confs.iter().find(|(_, conf)| *conf.config == config) {
                Some((id, conf)) => (*id, conf.config.clone()),
                None => {
                    let id = store.next;
                    store.next += 1;
                    let config = Arc::new(config.clone());
                    store.confs.insert(
                        id,
                        Conf {
                            config: config.clone(),
                            links: 0,
                        },
                    );
                    (id, config)
                }
            }
        });
        let (id, config) = found.unwrap_or((u64::MAX, Arc::new(config)));
        LinkTable::new(Arc::new(Links {
            kept: self.clone(),
            id,
            config,
        }))
    }

    /// The source of the image record of the image stream `id`: its content, else its object.
    /// `keepable`: the record holds rows and fits the limit and [`crate::Limits::image_bytes`];
    /// false for an image without a filter. The store is locked only to look up and put rows: the
    /// walk hashes outside the lock, and a row already there wins.
    ///
    pub(crate) fn source(&self, id: ObjId, keepable: bool) -> Source {
        if !keepable || self.0.limit == 0 {
            return Source::Object(id);
        }
        match self.lock().map(|store| store.tables.image(id)) {
            Some(Some(source)) => return source,
            Some(None) => {}
            None => return Source::Object(id),
        }
        let parsed = match self.0.doc.get(id) {
            Ok(Some(parsed)) => parsed,
            _ => return Source::Object(id),
        };
        let Body::Stream(stream) = &parsed.body else {
            return Source::Object(id);
        };
        let encoded = stream.data.len() as u64;
        let Some(room) = self.lock().map(|store| {
            store
                .reached
                .saturating_add(encoded)
                .saturating_mul(4)
                .saturating_add(kept_key::READS)
                .saturating_sub(store.stats.key_bytes)
        }) else {
            return Source::Object(id);
        };
        let look = |object: ObjId| self.lock().and_then(|store| store.tables.row(object));
        let walked = kept_key::key(&self.0.doc, id, stream, room, &look);
        let Some(mut store) = self.lock() else {
            return walked.source;
        };
        store.stats.key_bytes = store.stats.key_bytes.saturating_add(walked.hashed);
        store.reached = store.reached.saturating_add(encoded);
        let source = store.tables.put(id, walked);
        let bytes = store.tables.bytes();
        store.stats.held = store
            .stats
            .held
            .saturating_sub(store.table_bytes)
            .saturating_add(bytes);
        store.table_bytes = bytes;
        store.evict(self.0.limit);
        source
    }

    /// The image record of `key` when its layout is `layout` and it tells the charge of a decode
    /// asked for `threads` ([`Kept::runs_on`]; a hit), else a miss: the decode's record takes its
    /// place.
    pub(crate) fn image(
        &self,
        key: &ImageKey,
        layout: &ifpdf_image::Layout,
        threads: usize,
    ) -> Option<Arc<Kept>> {
        let mut store = self.lock()?;
        let codec_memory = key.codec_memory;
        let key = EntryKey::Image(key.clone());
        let found = match store.get(&key) {
            Some(Value::Image(held, record))
                if held == layout && record.runs_on(threads, codec_memory) =>
            {
                Some(record.clone())
            }
            _ => None,
        };
        match found {
            Some(_) => {
                store.stats.hits += 1;
                // A use of the stream: its index ages with it, uncounted.
                if let EntryKey::Image(key) = key {
                    let _ = store.get(&EntryKey::Index(key));
                }
            }
            None => store.stats.miss(|stats| &mut stats.image_misses),
        }
        found
    }

    /// The Flate restart index of `key` when its layout is `layout`, looked up after the record
    /// missed: its place refreshed, counted in neither hits nor misses.
    pub(crate) fn index(&self, key: &ImageKey, layout: &ifpdf_image::Layout) -> Option<Arc<Index>> {
        let mut store = self.lock()?;
        match store.get(&EntryKey::Index(key.clone())) {
            Some(Value::Index(held, index)) if held == layout => Some(index.clone()),
            _ => None,
        }
    }

    /// Put the Flate restart index of a decode, after its record: the younger entry.
    pub(crate) fn put_index(&self, key: &ImageKey, layout: ifpdf_image::Layout, index: Index) {
        if let Some(mut store) = self.lock() {
            let bytes = index.bytes;
            store.put(
                self.0.limit,
                EntryKey::Index(key.clone()),
                Value::Index(layout, Arc::new(index)),
                bytes,
                None,
                false,
            );
        }
    }

    /// An image draw served from a Flate restart index.
    pub(crate) fn resumed(&self) {
        if let Some(mut store) = self.lock() {
            store.stats.resumed += 1;
        }
    }

    /// The rows a draw served from a Flate restart index looked at to find its wanted rows.
    pub(crate) fn scanned(&self, rows: u64) {
        if let Some(mut store) = self.lock() {
            store.scanned = store.scanned.saturating_add(rows);
        }
    }

    /// The page record of `key` (a hit, its place refreshed), else a miss for a render with the
    /// window's held area `held`: the record of no cut when the area its eligible image draws
    /// sampled lies inside `held`, else the record cut for `held`; either only where it serves
    /// the render's thread count `threads` ([`PageRecord::serves_threads`]): any, but for a page
    /// with a JPEG decoded in bands whose charge there is not known. Only the record that serves
    /// is refreshed: one looked at and left keeps its place.
    ///
    pub(crate) fn page(
        &self,
        key: &PageKey,
        held: Option<ifpdf_raster::PixelRect>,
        threads: usize,
    ) -> Option<Arc<PageRecord>> {
        let mut store = self.lock()?;
        let record = |store: &Store, key: &PageKey| {
            let id = EntryKey::Keyed(store.keyed(key)?);
            match &store.entries.get(&id)?.value {
                Value::Page(record) => Some((id, record.clone())),
                _ => None,
            }
        };
        let found = record(&store, key)
            .filter(|(_, found)| found.serves(held, threads))
            .or_else(|| {
                held.and_then(|held| record(&store, &key.cut(held)))
                    .filter(|(_, found)| found.serves_threads(threads))
            });
        match found {
            Some((id, found)) => {
                let _ = store.get(&id);
                store.stats.hits += 1;
                Some(found)
            }
            None => {
                store.stats.miss(|stats| &mut stats.page_misses);
                None
            }
        }
    }

    /// A render served from a page record.
    pub(crate) fn served(&self) {
        if let Some(mut store) = self.lock() {
            store.stats.page_hits += 1;
        }
    }

    /// The render's own handle of the store with its `turn`, made at the render's first
    /// attempt.
    pub(crate) fn in_turn(&self, turn: &mut Option<Arc<Turn>>) -> KeptDocument {
        let turn = turn.get_or_insert_with(|| {
            Arc::new(Turn {
                external: self.0.doc.external_reads(),
            })
        });
        KeptDocument(Arc::clone(&self.0), Some(Arc::clone(turn)))
    }

    /// Whether this render, or another of the document meanwhile, looked at an external file since
    /// the render's first lookup: what it derived from the whole page may then hold data of a file
    /// that changes, and is not put. A handle outside a render never did.
    pub(crate) fn read_external(&self) -> bool {
        (self.1.as_ref()).is_some_and(|turn| turn.external != self.0.doc.external_reads())
    }

    /// Put a page record of `bytes`: it replaces the record of an equal key. A record of a cut key
    /// is put only within `bound` ([`crate::Limits::cut_page_bytes`]): a larger one is counted and
    /// leaves a record of an equal key in place; one kept under a bound below `u64::MAX` is marked
    /// to leave first. The bound takes the whole size, the areas other entries hold included, but
    /// not the names of the key: it is one of the record.
    ///
    pub(crate) fn put_page(
        &self,
        key: PageKey,
        record: Arc<PageRecord>,
        size: impl Into<Size>,
        bound: u64,
    ) {
        let size = size.into();
        let cut = key.cut.is_some();
        if let Some(mut store) = self.lock() {
            if cut && size.full() > bound {
                store.stats.cut_pages_dropped += 1;
                return;
            }
            let marked = cut && bound < u64::MAX;
            let size = key.sized(size);
            store.put_keyed(self.0.limit, key, Value::Page(record), size, marked);
        }
    }

    /// A cut page record whose capture dropped itself past
    /// [`crate::Limits::cut_page_bytes`]: counted as one [`KeptDocument::put_page`] refuses.
    pub(crate) fn cut_page_dropped(&self) {
        if let Some(mut store) = self.lock() {
            store.stats.cut_pages_dropped += 1;
        }
    }

    /// The prepared page of `key`, with an access; counted in neither [`KeptStats::hits`]
    /// nor [`KeptStats::misses`].
    pub(crate) fn prepared(&self, key: &PageKey) -> Option<Arc<PreparedPage>> {
        let mut store = self.lock()?;
        let id = store.keyed(&PreparedKey(key.clone()))?;
        match store.get(&EntryKey::Keyed(id)) {
            Some(Value::Prepared(page)) => Some(Arc::clone(page)),
            _ => None,
        }
    }

    /// A render served from a prepared page.
    pub(crate) fn prepared_served(&self) {
        if let Some(mut store) = self.lock() {
            store.stats.prepared_hits += 1;
        }
    }

    /// The census record of `key`, with an access; counted in
    /// [`KeptStats::census_hits`] only.
    pub(crate) fn census(&self, key: &CensusKey) -> Option<Arc<CensusRecord>> {
        let mut store = self.lock()?;
        let id = store.keyed(key)?;
        let found = match store.get(&EntryKey::Keyed(id)) {
            Some(Value::Census(record)) => Arc::clone(record),
            _ => return None,
        };
        store.stats.census_hits += 1;
        Some(found)
    }

    /// Put a census record: it replaces the record of an equal key.
    pub(crate) fn put_census(&self, key: CensusKey, record: CensusRecord) {
        let bytes = record.bytes();
        if let Some(mut store) = self.lock() {
            store.put_keyed(
                self.0.limit,
                key,
                Value::Census(Arc::new(record)),
                bytes,
                false,
            );
        }
    }

    /// The path sites a replay served by the shortcut and the paints it passed without a
    /// visit.
    pub(crate) fn shortcuts_taken(&self, (count, units): (u64, u64)) {
        if (count > 0 || units > 0)
            && let Some(mut store) = self.lock()
        {
            store.stats.shortcuts += count;
            store.stats.units_skipped += units;
        }
    }

    /// The clip areas a replay took from the record.
    pub(crate) fn clip_areas_taken(&self, count: u64) {
        if count > 0
            && let Some(mut store) = self.lock()
        {
            store.stats.clip_areas += count;
        }
    }

    /// The shading draws and the image readings (P2 (M)) a replay answered from their records.
    ///
    pub(crate) fn records_taken(&self, shadings: u64, images: u64) {
        if shadings + images > 0
            && let Some(mut store) = self.lock()
        {
            store.stats.shadings += shadings;
            store.stats.images += images;
        }
    }

    /// A render from a prepared page rendered again ([`KeptStats::redone`]).
    pub(crate) fn redone(&self) {
        if let Some(mut store) = self.lock() {
            store.stats.redone += 1;
        }
    }

    /// Put a prepared page of `size`: its recording's `charge` is emptied under the lock, its bytes
    /// leaving `pending` and its claim the list, and the page is put as a keyed entry with all its
    /// bytes; it replaces the prepared page of an equal key.
    pub(crate) fn put_prepared(
        &self,
        key: PageKey,
        page: Arc<PreparedPage>,
        size: Size,
        mut charge: Charge,
    ) {
        if let Some(mut store) = self.lock() {
            if Arc::ptr_eq(&charge.kept.0, &self.0) {
                charge.release(&mut store);
            }
            let size = key.sized(size);
            store.put_keyed(
                self.0.limit,
                PreparedKey(key),
                Value::Prepared(page),
                size,
                false,
            );
        }
    }

    /// Whether the document repairs a wrong Flate checksum: without the repair such data give the
    /// rows before the fault only, so a record of the one does not serve the other.
    ///
    fn repairs(&self) -> bool {
        (self.0.doc.repair()).contains(ifpdf_model::RepairKind::Adler32)
    }

    /// The store has a hook of image records.
    pub(crate) fn records(&self) -> bool {
        self.0.records.is_some()
    }

    /// Ask the hook for the record of `key` opened as `layout`, after the memory missed, outside
    /// the lock. A valid record is put into the memory store as a decode's (no charge; it evicts
    /// as any put) and returned; an invalid one is rejected to the hook, and one that does not
    /// tell the charge of a decode asked for `threads` ([`Kept::runs_on`]) is left: the decode's
    /// record is offered in its place. `None`: no hook, an image kept by its object, a miss, a
    /// reject or a record left.
    pub(crate) fn ask(
        &self,
        key: &ImageKey,
        layout: &ifpdf_image::Layout,
        threads: usize,
    ) -> Option<Arc<Kept>> {
        let hook = self.0.records.as_ref()?;
        let asked = kept_record::record_key(key, layout, self.repairs())?;
        if let Some(mut store) = self.lock() {
            store.stats.records_asked += 1;
        }
        let buffer = hook.get(&asked)?;
        match kept_record::read(buffer, &asked, key.row_bytes, key.height) {
            Ok(record) if !record.runs_on(threads, key.codec_memory) => None,
            Ok(record) => {
                let record = Arc::new(record);
                let bytes = record.held();
                if let Some(mut store) = self.lock() {
                    store.stats.records_read += 1;
                    store.put(
                        self.0.limit,
                        EntryKey::Image(key.clone()),
                        Value::Image(layout.clone(), Arc::clone(&record)),
                        bytes,
                        None,
                        false,
                    );
                }
                Some(record)
            }
            Err(reason) => {
                if let Some(mut store) = self.lock() {
                    store.stats.records_rejected += 1;
                }
                hook.reject(&asked, reason);
                None
            }
        }
    }

    /// Offer the whole record of a decode to the hook, outside the lock. Nothing without a
    /// hook, for an image kept by its object, or for a head over 1 MiB.
    pub(crate) fn offer(&self, key: &ImageKey, layout: &ifpdf_image::Layout, record: &Arc<Kept>) {
        let Some(hook) = self.0.records.as_ref() else {
            return;
        };
        let Some(asked) = kept_record::record_key(key, layout, self.repairs()) else {
            return;
        };
        let Some(offered) = ImageRecord::new(&asked, Arc::clone(record)) else {
            return;
        };
        if let Some(mut store) = self.lock() {
            store.stats.records_put += 1;
        }
        hook.put(&asked, offered);
    }

    /// The limit of the store, bytes.
    pub(crate) fn limit(&self) -> u64 {
        self.0.limit
    }

    /// The charge of a capture that starts: 0 bytes until it grows.
    pub(crate) fn charge(&self) -> Charge {
        Charge {
            kept: self.clone(),
            bytes: 0,
            claim: None,
        }
    }

    /// The charge of the recording of the prepared page of `key` by a render under `cancel`, 0
    /// bytes until it grows: it holds the claim on the key. `None`, and the render goes on without
    /// a recorder, while another recording of an equal key goes on, unless its render is
    /// cancelled, and when the store holds the page by now.
    pub(crate) fn claim(&self, key: &PageKey, cancel: &ifpdf_host::Cancel) -> Option<Charge> {
        let key = PreparedKey(key.clone());
        let mut store = self.lock()?;
        let claimed = |claim: &Claim| claim.key == key && !claim.cancel.is_cancelled();
        if store.claims.iter().any(claimed) || store.keyed(&key).is_some() {
            return None;
        }
        let owner = store.next;
        store.next += 1;
        store.claims.push(Claim {
            owner,
            key,
            cancel: cancel.clone(),
        });
        Some(Charge {
            kept: self.clone(),
            bytes: 0,
            claim: Some(owner),
        })
    }

    /// Put a whole image record of a decode. A capture's `charge` is emptied under the lock, its
    /// bytes leaving `pending`; then the record is put as any entry, with all its bytes (its
    /// chunks, charged already, and its notes). A pass record shared with the store has none.
    pub(crate) fn put_image(
        &self,
        key: &ImageKey,
        layout: ifpdf_image::Layout,
        record: Arc<Kept>,
        mut charge: Option<Charge>,
    ) {
        let bytes = record.held();
        if let Some(mut store) = self.lock() {
            if let Some(charge) = charge.as_mut()
                && Arc::ptr_eq(&charge.kept.0, &self.0)
            {
                charge.release(&mut store);
            }
            store.put(
                self.0.limit,
                EntryKey::Image(key.clone()),
                Value::Image(layout, record),
                bytes,
                None,
                false,
            );
        }
        // The emptied charge drops here, past the lock, and does not lock again; a charge not
        // emptied (a poisoned lock) releases its bytes in its `Drop`.
    }
}

/// The charge of a capture in progress to its store: the bytes of the chunks it was granted, in
/// the store's `pending`. It lives beside the capture, never in an entry: an entry holding it
/// would keep its store alive through itself. Dropped with bytes by any way (an early stop, a
/// decode error, a refused growth, an unwinding panic), it releases them; emptied by
/// [`KeptDocument::put_image`], it never locks again. The charge of a recording holds its claim
/// too ([`KeptDocument::claim`]), released with the bytes; a capture's has none.
pub(crate) struct Charge {
    kept: KeptDocument,
    bytes: u64,
    /// The owner of the claim among the store's.
    claim: Option<u64>,
}

/// The bytes of whole clip areas a prepared page keeps at most.
const AREAS: u64 = 512 << 20;

impl Charge {
    /// The bytes of whole clip areas a prepared page recorded under this charge keeps at most.
    pub(crate) fn areas_budget(&self) -> u64 {
        AREAS.min(self.kept.0.limit / 8)
    }

    /// Grant a new chunk of `bytes` to the capture, under the store lock. Refused at once, evicting
    /// and charging nothing, when `pending + bytes > limit` or the lock is poisoned; else the least
    /// recently used entries leave while `held + pending + bytes > limit`, and `pending` grows by
    /// `bytes`.
    pub(crate) fn grow(&mut self, bytes: u64) -> bool {
        let limit = self.kept.0.limit;
        let Some(mut store) = self.kept.lock() else {
            return false;
        };
        if store.pending.saturating_add(bytes) > limit {
            return false;
        }
        store.evict(limit.saturating_sub(bytes));
        store.pending = store.pending.saturating_add(bytes);
        self.bytes = self.bytes.saturating_add(bytes);
        true
    }

    /// The bytes leave `pending` and the claim, by its owner, the list; nothing is left to release.
    fn release(&mut self, store: &mut Store) {
        store.pending = store.pending.saturating_sub(self.bytes);
        self.bytes = 0;
        if let Some(owner) = self.claim.take() {
            store.claims.retain(|claim| claim.owner != owner);
        }
    }
}

impl Drop for Charge {
    /// The capture ends without its put: its bytes leave `pending`, its claim the list. A charge of
    /// 0 bytes and no claim does not lock, so the one a put emptied under the lock drops anywhere.
    fn drop(&mut self) {
        if self.bytes == 0 && self.claim.is_none() {
            return;
        }
        let kept = self.kept.clone();
        let mut store = kept.0.store.lock().unwrap_or_else(|e| e.into_inner());
        self.release(&mut store);
    }
}

/// The key of a page record: the page (its number and every field a render reads), the pass mode
/// (in memory or streaming), and the whole [`Options`] except `window`, `cancel`, `kept`,
/// `limits.memory`, `limits.cut_page_bytes`, `color.spots` and `threads`, compared by equality. The
/// clone holds no store: a key holding `kept` would hold its own store in an `Arc` cycle, and no
/// store or document would ever be freed. `cut` is the window's held area of a record whose phase A
/// cut an image draw's sampling, `None` for a record that cut none.
///
///
/// The memory limit is left out: within one pass, no read of it changes what a page record or a
/// prepared page holds (each read refuses, or chooses only for the render that makes it: its pass
/// plan, its bands, the image pass cache of a plan of several passes), and a render served by
/// either checks its own allocations against its own limit (a page record serves only within it,
/// [`crate::render`]; a prepared page's calls go to a device of the render's own limits).
///
///
/// The spot ceiling is left out: it only refuses a page with more spot planes, and a render
/// whose head comes from the store makes the same check itself ([`crate::render`]).
///
///
/// The thread count is left out: it chooses the bands of a render (whether a record serves it,
/// 'Not served' above) and who runs them, not the commands a record holds. One read changes
/// what a record counts: the bands of a DCT decode, whose memory and charge the record gives
/// for the count of the render served where they are known ([`PageRecord::serves_threads`]).
///
///
#[derive(Clone, PartialEq)]
pub(crate) struct PageKey {
    number: usize,
    id: Option<ObjId>,
    media: ifpdf_model::Rect,
    crop: ifpdf_model::Rect,
    rotate: u16,
    user_unit: f64,
    streaming: bool,
    options: Options,
    cut: Option<ifpdf_raster::PixelRect>,
}

impl PageKey {
    pub(crate) fn of(page: &ifpdf_model::Page<'_>, options: &Options, streaming: bool) -> PageKey {
        PageKey {
            number: page.number(),
            id: page.id(),
            media: page.media_box(),
            crop: page.crop_box(),
            rotate: page.rotate(),
            user_unit: page.user_unit(),
            streaming,
            options: Options {
                kept: None,
                window: None,
                // A render with a key is an exact one, whatever the option says.
                rough_window: false,
                cancel: ifpdf_host::Cancel::default(),
                limits: crate::Limits {
                    memory: 0,
                    cut_page_bytes: 0,
                    ..options.limits
                },
                color: ColorLimits {
                    spots: 0,
                    ..options.color
                },
                threads: 0,
                ..options.clone()
            },
            cut: None,
        }
    }

    /// The size of an entry of `size` under this key, with the names of [`Options::left_out`] the key
    /// holds: they are the caller's own block, which the keys of other entries may hold too, and
    /// they grow with the page.
    fn sized(&self, size: Size) -> Size {
        let names = self.options.left_out.names();
        if names.is_empty() {
            return size;
        }
        let within = names.iter().map(|name| vec_block(&name.within));
        let blocks = arc_slice_block::<ifpdf_content::PaintName>(names.len());
        size.holding(names.as_ptr().addr(), blocks + within.sum::<u64>())
    }

    /// The key of the record cut for the held area `held`.
    pub(crate) fn cut(&self, held: ifpdf_raster::PixelRect) -> PageKey {
        PageKey {
            cut: Some(held),
            ..self.clone()
        }
    }
}

/// The key of a prepared page: its page key, a type of its own among the keyed entries.
///
#[derive(Clone, PartialEq)]
struct PreparedKey(PageKey);

/// The key of a census record: the page key in memory with the values of a level set to one: `ppi`
/// and the limits [`crate::Limits::for_ppi`] and [`ColorLimits::for_ppi`] scale. The census reads
/// none of them; a census that read a device value is not kept. [`Options::output_pixel`] is one
/// too: the census draws no pixel, so one serves every k of a preview. `resolution` with equal axes
/// is one as `ppi` is: only the scale differs, so `ppi = n` and `[n, n]` share a record. Unequal
/// axes stay: a ratio of the axes other than 1 is not checked there. The paints left out by name
/// ([`Options::left_out`]) are reset too: the census takes no set, so it is equal for every one.
/// [`Options::turn`] is set to 0: the census decides on the exact half of a matrix alone, which
/// starts from the identity (`Matrix::start`), so no turn reaches it; the one census that reads the
/// device, that of a printed watermark with a valid `/FixedPrint`, is not kept.
///
///
#[derive(Clone, PartialEq)]
pub(crate) struct CensusKey(PageKey);

impl CensusKey {
    pub(crate) fn of(page: &ifpdf_model::Page<'_>, options: &Options) -> CensusKey {
        let mut key = PageKey::of(page, options, false);
        key.options.ppi = 0;
        key.options.turn = 0.0;
        key.options.limits = crate::Limits::default();
        key.options.color.function_ops = 0;
        key.options.output_pixel = 1;
        key.options.resolution = key.options.resolution.filter(|[rx, ry]| rx != ry);
        key.options.left_out = ifpdf_content::PaintNames::default();
        CensusKey(key)
    }
}

/// The store a render uses: `options.kept` when `doc` is its document.
pub(crate) fn of(doc: &Document, options: &Options) -> Option<KeptDocument> {
    options
        .kept
        .as_ref()
        .filter(|kept| std::ptr::eq(doc, &**kept.document()))
        .cloned()
}

impl Store {
    /// The value of `key` with an access.
    fn get(&mut self, key: &EntryKey) -> Option<&Value> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.tick);
        if entry.marked {
            self.marked.remove(&entry.tick);
            self.marked.insert(tick, key.clone());
        }
        entry.tick = tick;
        self.order.insert(tick, key.clone());
        Some(&entry.value)
    }

    /// The id of the keyed entry whose key equals `key`.
    fn keyed<K: Any + PartialEq>(&self, key: &K) -> Option<u64> {
        self.keys
            .iter()
            .find(|(_, held)| held.downcast_ref::<K>() == Some(key))
            .map(|(id, _)| *id)
    }

    /// Put a keyed entry: it replaces the entry of an equal key, with the accounting of
    /// [`Store::put`].
    fn put_keyed<K: Any + PartialEq + Send + Sync>(
        &mut self,
        limit: u64,
        key: K,
        value: Value,
        size: impl Into<Size>,
        marked: bool,
    ) {
        let size = size.into();
        let id = match self.keyed(&key) {
            Some(id) => id,
            None => {
                self.next += 1;
                self.next - 1
            }
        };
        let key_of = EntryKey::Keyed(id);
        // The entry it replaces leaves first, with its key.
        let _replaced = self.remove(&key_of);
        if size.full() > limit.saturating_sub(self.pending) {
            return;
        }
        self.keys.insert(id, Box::new(key));
        self.put(limit, key_of, value, size, None, marked);
    }

    /// Remove the entry of `key`: its bytes leave `held`, a link leaves its configuration, and a
    /// configuration without links leaves the store; a keyed entry takes its key along.
    fn remove(&mut self, key: &EntryKey) -> Option<Entry> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.tick);
        if entry.marked {
            self.marked.remove(&entry.tick);
        }
        let mut leaves = entry.size.own;
        for (area, blocks) in &entry.size.areas {
            if let Some((_, holders)) = self.areas.get_mut(area) {
                *holders = holders.saturating_sub(1);
                if *holders == 0 {
                    self.areas.remove(area);
                    leaves = leaves.saturating_add(*blocks);
                }
            }
        }
        self.stats.held = self.stats.held.saturating_sub(leaves);
        if let EntryKey::Keyed(id) = key {
            self.keys.remove(id);
        }
        if let EntryKey::Link(id, _) = key
            && let Some(conf) = self.confs.get_mut(id)
        {
            conf.links = conf.links.saturating_sub(1);
            if conf.links == 0 {
                self.confs.remove(id);
            }
        }
        Some(entry)
    }

    /// Put an entry: it replaces an entry of the same key; an entry larger than `limit − pending`
    /// is not kept; then the least recently used entries leave until `held + pending ≤ limit`.
    /// `config` is the configuration of a link, re-entered when it has left meanwhile. A `marked`
    /// entry leaves before the others.
    ///
    fn put(
        &mut self,
        limit: u64,
        key: EntryKey,
        value: Value,
        size: impl Into<Size>,
        config: Option<&Arc<Config>>,
        marked: bool,
    ) {
        let size = size.into();
        // A second put of one key (two renders created it at once) replaces the first.
        let _replaced = self.remove(&key);
        if size.full() > limit.saturating_sub(self.pending) {
            return;
        }
        if let (EntryKey::Link(id, _), Some(config)) = (&key, config) {
            self.confs
                .entry(*id)
                .or_insert_with(|| Conf {
                    config: config.clone(),
                    links: 0,
                })
                .links += 1;
        }
        self.tick += 1;
        let tick = self.tick;
        self.order.insert(tick, key.clone());
        if marked {
            self.marked.insert(tick, key.clone());
        }
        let mut enters = size.own;
        for (area, blocks) in &size.areas {
            let (_, holders) = self.areas.entry(*area).or_insert((*blocks, 0));
            *holders += 1;
            if *holders == 1 {
                enters = enters.saturating_add(*blocks);
            }
        }
        self.entries.insert(
            key,
            Entry {
                value,
                size,
                tick,
                marked,
            },
        );
        self.stats.held = self.stats.held.saturating_add(enters);
        self.evict(limit);
    }

    /// The least recently used entries leave while `held + pending > limit`, the marked ones
    /// first; with no entry left, the content keys' tables leave whole.
    ///
    fn evict(&mut self, limit: u64) {
        while self.stats.held.saturating_add(self.pending) > limit {
            let Some((_, oldest)) = self.marked.pop_first().or_else(|| self.order.pop_first())
            else {
                self.stats.held = self.stats.held.saturating_sub(self.table_bytes);
                self.tables = Tables::default();
                self.table_bytes = 0;
                break;
            };
            self.remove(&oldest);
            self.stats.evicted += 1;
        }
    }
}

/// The link table of one configuration in one render.
struct Links {
    kept: KeptDocument,
    id: u64,
    config: Arc<Config>,
}

impl LinkStore for Links {
    fn get(&self, key: &LinkKey) -> Option<SharedLink> {
        let mut store = self.kept.lock()?;
        let found = match store.get(&EntryKey::Link(self.id, key.clone())) {
            Some(Value::Link(link)) => Some(link.clone()),
            _ => None,
        };
        match found {
            Some(_) => store.stats.hits += 1,
            None => store.stats.miss(|stats| &mut stats.link_misses),
        }
        found
    }

    fn put(&self, key: LinkKey, link: SharedLink, bytes: u64) {
        if let Some(mut store) = self.kept.lock() {
            store.put(
                self.kept.0.limit,
                EntryKey::Link(self.id, key),
                Value::Link(link),
                bytes,
                Some(&self.config),
                false,
            );
        }
    }
}

impl Drop for Links {
    /// The render ends: a configuration it left without links leaves the store (D6).
    fn drop(&mut self) {
        if let Some(mut store) = self.kept.lock()
            && store
                .confs
                .get(&self.id)
                .is_some_and(|conf| conf.links == 0)
        {
            store.confs.remove(&self.id);
        }
    }
}

impl fmt::Debug for KeptDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptDocument")
            .field("limit", &self.0.limit)
            .field("stats", &self.stats())
            .finish()
    }
}

/// Any two stores compare equal, as [`Options::cancel`]: the equality of `Options` compares the
/// settings.
impl PartialEq for KeptDocument {
    fn eq(&self, _: &KeptDocument) -> bool {
        true
    }
}

const _: fn() = || {
    fn shared<T: Clone + Send + Sync>() {}
    shared::<KeptDocument>();
};

/// The largest request of the allocator's quarter classes; above it a block is rounded up
/// to [`BLOCK_PAGE`].
const BLOCK_MEDIUM: u64 = 32 * 1024;

/// The quantum of a block above [`BLOCK_MEDIUM`].
const BLOCK_PAGE: u64 = 16 * 1024;

/// The block the system allocator gives a request of `n` bytes: 0 for an empty buffer; up to 128
/// bytes `n` rounded up to 16; up to 32 KiB the least of 1.25, 1.5, 1.75 and 2 × 2^m at or above
/// `n` (2^m < `n` ≤ 2^(m+1)); above, `n` rounded up to 16 KiB. The same function serves every
/// target, so the charge does not depend on the platform (elsewhere it is an estimate).
///
pub(crate) fn block(n: u64) -> u64 {
    match n {
        0 => 0,
        1..=128 => n.div_ceil(16) * 16,
        129..=BLOCK_MEDIUM => {
            let quarter = 1u64 << (61 - (n - 1).leading_zeros());
            n.div_ceil(quarter) * quarter
        }
        _ => n.div_ceil(BLOCK_PAGE).saturating_mul(BLOCK_PAGE),
    }
}

/// [`block`] of `n` elements of `T`.
pub(crate) fn block_of<T>(n: usize) -> u64 {
    block((n as u64).saturating_mul(std::mem::size_of::<T>() as u64))
}

/// [`block`] of a vector at its capacity.
pub(crate) fn vec_block<T>(v: &Vec<T>) -> u64 {
    block_of::<T>(v.capacity())
}

/// [`block`] of an `Arc<T>`: the value and the two counts.
pub(crate) fn arc_block<T>() -> u64 {
    block(std::mem::size_of::<T>() as u64 + 16)
}

/// [`block`] of an `Arc<[T]>` of `n` elements: the two counts and the elements.
pub(crate) fn arc_slice_block<T>(n: usize) -> u64 {
    block((n as u64).saturating_mul(std::mem::size_of::<T>() as u64) + 16)
}

/// `v` in a block of its length, for a store path: it replaces `shrink_to_fit` and
/// `into_boxed_slice` of a `Vec` whose capacity exceeds its length. Up to a capacity of 32 KiB the
/// elements move to a block of exactly their size (a shrink of such a block to more than half its
/// size keeps the old block); above it `v` shrinks in place, and the allocator trims the block to
/// [`block`] of its length.
pub(crate) fn fit<T>(v: &mut Vec<T>) {
    if v.capacity() == v.len() {
        return;
    }
    let bytes = (v.capacity() as u64).saturating_mul(std::mem::size_of::<T>() as u64);
    if bytes > BLOCK_MEDIUM {
        v.shrink_to_fit();
        return;
    }
    let mut exact = Vec::with_capacity(v.len());
    exact.append(v);
    *v = exact;
}

/// `v` as a boxed slice in a block of its length ([`fit`]).
pub(crate) fn boxed<T>(mut v: Vec<T>) -> Box<[T]> {
    fit(&mut v);
    v.into_boxed_slice()
}

/// T-block: [`block`] and [`fit`] against the system allocator.
#[cfg(all(test, target_os = "macos"))]
#[allow(unsafe_code)]
mod block_tests {
    use super::{block, fit};

    /// The allocator's block of a fresh request of `n` bytes.
    fn malloc_block(n: usize) -> u64 {
        // SAFETY: `malloc` of `n` > 0 bytes, its size read and the block freed at once.
        unsafe {
            let p = libc::malloc(n);
            assert!(!p.is_null(), "malloc({n})");
            let size = libc::malloc_size(p);
            libc::free(p);
            size as u64
        }
    }

    /// 2^m - 1, 2^m and 2^m + 1 up to 2^`top`.
    fn edges(top: u32) -> impl Iterator<Item = usize> {
        (1..=top).flat_map(|m| [(1usize << m) - 1, 1 << m, (1 << m) + 1])
    }

    /// Exact up to 2 MiB. Above it the allocator may serve a large request from a larger block
    /// freed earlier in the process (2^21 + 1 bytes get 2,113,536 in a fresh process and
    /// 2,408,448 inside this test binary), so [`block`], the fresh process's block, is a lower
    /// bound there.
    #[test]
    fn block_is_the_allocators() {
        for n in (1..=40_000).chain(edges(24)) {
            let real = malloc_block(n);
            if n <= 1 << 21 {
                assert_eq!(block(n as u64), real, "a request of {n} bytes");
            } else {
                assert!(real >= block(n as u64), "a request of {n} bytes: {real}");
            }
        }
    }

    #[test]
    fn fit_leaves_the_block_of_its_length() {
        for n in (1..=40_000).step_by(7).chain(edges(20)) {
            let mut v: Vec<u8> = Vec::new();
            for k in 0..n {
                v.push(k as u8);
            }
            fit(&mut v);
            // SAFETY: the pointer of a live allocation of `v` (n > 0), read only.
            let size = unsafe { libc::malloc_size(v.as_ptr().cast()) } as u64;
            assert_eq!(size, block(n as u64), "{n} bytes after fit");
            assert!(
                v.iter().enumerate().all(|(k, &b)| b == k as u8),
                "{n}: the bytes"
            );
        }
    }
}

/// The charge of the captures in progress.
#[cfg(test)]
mod charge_tests {
    use std::sync::Arc;

    use ifpdf_model::{Bytes, Document, Limits, ObjId};

    use super::{CensusKey, ImageKey, KeptDocument, PageKey};
    use crate::image::Kept;
    use crate::{ImageFilter, Options};

    /// A one-page PDF of 72 × 72 pt drawing one DeviceGray 8-bit image of `side` × `side` samples
    /// over the whole page, under `/ASCIIHexDecode`: a record of an image without a filter has no
    /// rows to capture.
    fn gray_page(side: u32) -> Arc<Document> {
        let stream = |dict: &str, data: &[u8]| {
            [
                format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(),
                data,
                b"\nendstream",
            ]
            .concat()
        };
        let samples: String = (0..side * side)
            .map(|i| format!("{:02x}", (i as u8).wrapping_mul(37)))
            .chain([">".to_string()])
            .collect();
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << /XObject \
              << /Im 5 0 R >> >> /Contents 4 0 R >>"
                .to_vec(),
            stream("", b"q 72 0 0 72 0 0 cm /Im Do Q"),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace \
                     /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode"
                ),
                samples.as_bytes(),
            ),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        let size = objects.len() + 1;
        pdf.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        Arc::new(Document::open(Bytes::from(pdf), &Limits::default()).expect("the file opens"))
    }

    fn store(limit: u64) -> KeptDocument {
        KeptDocument::new(gray_page(4), limit)
    }

    fn pending(kept: &KeptDocument) -> u64 {
        kept.0.store.lock().expect("the store").pending
    }

    /// The page record of `page` and its key, put by a render on the fill list in one pass: two
    /// threads, bands of 32 rows on a page of 72.
    fn page_record(
        doc: &Arc<Document>,
        page: &ifpdf_model::Page<'_>,
    ) -> (PageKey, Arc<crate::PageRecord>) {
        let probe = KeptDocument::new(doc.clone(), u64::MAX);
        let mut options = Options::new(72);
        options.threads = 2;
        options.band_rows = 32;
        options.kept = Some(probe.clone());
        crate::render(doc, page, &options).expect("renders");
        assert_eq!(probe.stats().pages, 1, "the page record is put");
        [true, false]
            .into_iter()
            .find_map(|streaming| {
                let key = PageKey::of(page, &options, streaming);
                probe.page(&key, None, 2).map(|record| (key, record))
            })
            .expect("the page record")
    }

    /// Put a value of another crate of `bytes` under `key`.
    fn put(kept: &KeptDocument, key: u32, bytes: u64) {
        kept.entry(key, || Ok::<_, ()>(((), bytes))).expect("built");
    }

    /// Whether the value of `key` is held (a hit; a miss builds nothing).
    fn has(kept: &KeptDocument, key: u32) -> bool {
        kept.entry(key, || Err::<((), u64), ()>(())).is_ok()
    }

    /// Two renders that differ in [`Options::image_filter`] share no page record and no
    /// prepared page ([`super::PreparedKey`] holds the same key).
    #[test]
    fn image_filter_is_in_the_page_key() {
        let doc = gray_page(4);
        let page = doc.page(1).expect("the page").expect("the page reads");
        let key = |filter| {
            let mut options = Options::new(72);
            options.image_filter = filter;
            PageKey::of(&page, &options, false)
        };
        let filters = [
            ImageFilter::Document,
            ImageFilter::Off,
            ImageFilter::Greatest,
        ];
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            assert!(key(filters[a]) != key(filters[b]));
        }
    }

    /// Two renders that differ in [`Options::crop_clip`] share no page record, no prepared page
    /// and no census: every key is made by [`PageKey::of`].
    #[test]
    fn crop_clip_is_in_the_page_key() {
        let doc = gray_page(4);
        let page = doc.page(1).expect("the page").expect("the page reads");
        let key = |crop_clip| {
            let mut options = Options::new(72);
            options.crop_clip = crop_clip;
            PageKey::of(&page, &options, false)
        };
        assert!(key(true) != key(false));
    }

    /// The output pixel is in the page key and not in the census key; 0 and 17 are refused.
    ///
    #[test]
    fn output_pixel_is_in_the_page_key() {
        let doc = gray_page(4);
        let page = doc.page(1).expect("the page").expect("the page reads");
        let options = |side| {
            let mut options = Options::new(72);
            options.output_pixel = side;
            options
        };
        let key = |side| PageKey::of(&page, &options(side), false);
        assert!(key(1) != key(4));
        let census = |side| CensusKey::of(&page, &options(side));
        assert!(census(1) == census(4));
        for side in [0, 17] {
            let error = crate::render(&doc, &page, &options(side)).expect_err("refused");
            assert!(matches!(error, crate::Error::Options(_)), "{side}: {error}");
        }
    }

    /// (a) A growth evicts the least recently used entries until `held + pending ≤ limit`.
    #[test]
    fn growth_evicts_least_recent() {
        let kept = store(100);
        for key in [1, 2, 3] {
            put(&kept, key, 30);
        }
        assert!(has(&kept, 1));
        let mut charge = kept.charge();
        assert!(charge.grow(40));
        let stats = kept.stats();
        assert_eq!((stats.held, pending(&kept), stats.evicted), (60, 40, 1));
        assert!(stats.held + pending(&kept) <= 100);
        assert_eq!([1, 2, 3].map(|key| has(&kept, key)), [true, false, true]);
    }

    /// [`crate::Limits::cut_page_bytes`] in the store. A cut record of N bytes is kept and one of
    /// N + 1 is not (counted, the record of an equal key left in place); a record of no cut is
    /// kept whatever N is; and a cut record kept under a set bound leaves before an older entry,
    /// while at the default it leaves in the order of last use.
    #[test]
    fn cut_page_bytes_bound_and_order() {
        let doc = gray_page(4);
        let page = doc.page(1).expect("a page").expect("the page");
        let (key, record) = page_record(&doc, &page);
        let cut = key.cut(ifpdf_raster::PixelRect {
            x0: 0,
            y0: 0,
            x1: 36,
            y1: 36,
        });
        let counts = |kept: &KeptDocument| {
            let stats = kept.stats();
            (stats.pages, stats.cut_pages_dropped)
        };
        // The boundary: N kept, N + 1 dropped and counted, the kept one left in place.
        let n = 10;
        let kept = store(1000);
        kept.put_page(cut.clone(), record.clone(), n, n);
        assert_eq!(counts(&kept), (1, 0), "a cut record of N bytes");
        kept.put_page(cut.clone(), record.clone(), n + 1, n);
        assert_eq!(counts(&kept), (1, 1), "a cut record of N + 1 bytes");
        // A record of no cut is kept under any bound.
        for bound in [0, n] {
            let kept = store(1000);
            kept.put_page(key.clone(), record.clone(), n + 1, bound);
            assert_eq!(counts(&kept), (1, 0), "a record of no cut under {bound}");
        }
        // The order: an entry, the cut record, then two puts over the limit.
        let evicted = |bound: u64| {
            let kept = store(100);
            put(&kept, 1, 30);
            kept.put_page(cut.clone(), record.clone(), 30, bound);
            put(&kept, 2, 30);
            put(&kept, 3, 30);
            (kept.stats().pages, has(&kept, 1))
        };
        assert_eq!(evicted(1000), (0, true), "a marked cut record leaves first");
        assert_eq!(evicted(u64::MAX), (1, false), "at the default, by last use");
    }

    /// A page record looked up and found not to serve the window keeps its place, so it leaves
    /// before what the window used after it.
    #[test]
    fn a_page_record_that_does_not_serve_is_no_use() {
        let doc = gray_page(4);
        let page = doc.page(1).expect("a page").expect("the page");
        let (key, record) = page_record(&doc, &page);
        let held = ifpdf_raster::PixelRect {
            x0: 0,
            y0: 0,
            x1: 9,
            y1: 9,
        };
        // A record put without a window serves no window.
        assert!(!record.serves(Some(held), 2), "the record serves");
        let kept = store(100);
        kept.put_page(key.clone(), record, 40, u64::MAX);
        put(&kept, 1, 40);
        assert!(kept.page(&key, Some(held), 2).is_none());
        put(&kept, 2, 40);
        assert_eq!((kept.stats().pages, has(&kept, 1)), (0, true));
    }

    /// An area two entries hold counts once, until the last one leaves.
    #[test]
    fn a_shared_area_counts_once() {
        let kept = store(100);
        let put = |key: u32| {
            let mut store = kept.0.store.lock().expect("the store");
            let value = super::Value::Other(Arc::new(()));
            // 10 bytes of its own and one area of 40.
            store.put_keyed(100, key, value, super::Size::new(50, vec![(7, 40)]), false);
        };
        let leave = |key: u32| {
            let mut store = kept.0.store.lock().expect("the store");
            let id = store.keyed(&key).expect("held");
            store.remove(&super::EntryKey::Keyed(id));
        };
        let held = || kept.stats().held;
        put(1);
        assert_eq!(held(), 50);
        put(2);
        assert_eq!(held(), 60);
        leave(1);
        assert_eq!(held(), 50);
        leave(2);
        assert_eq!(held(), 0);
    }

    /// (b) A growth past `limit − pending` is refused before any eviction.
    #[test]
    fn refused_growth_evicts_nothing() {
        let kept = store(100);
        put(&kept, 1, 30);
        let mut first = kept.charge();
        assert!(first.grow(50));
        let before = (kept.stats(), pending(&kept));
        let mut second = kept.charge();
        assert!(!second.grow(60));
        assert_eq!(second.bytes, 0);
        assert_eq!((kept.stats(), pending(&kept)), before);
        assert_eq!((before.0.held, before.1, before.0.evicted), (30, 50, 0));
        assert!(has(&kept, 1));
    }

    /// (c) A dropped charge releases its bytes: a record of the whole limit is kept after it.
    #[test]
    fn dropped_charge_releases() {
        let kept = store(100);
        let mut charge = kept.charge();
        assert!(charge.grow(40));
        drop(charge);
        assert_eq!(pending(&kept), 0);
        put(&kept, 1, 100);
        assert!(has(&kept, 1));
        assert_eq!(kept.stats().held, 100);
    }

    /// (d) A guarded put empties the charge and holds the record's bytes, its rows and its note;
    /// the store keeps no reference to itself.
    #[test]
    fn guarded_put_holds_the_record() {
        let kept = store(1 << 20);
        let (row_bytes, height) = (8usize, 4u32);
        let rows: Vec<Vec<u8>> = (0..height as usize)
            .map(|y| (0..row_bytes).map(|x| (y * row_bytes + x) as u8).collect())
            .collect();
        let note = "a note of the decode";
        let record = Kept::built(row_bytes, &rows, note);
        let bytes = record.bytes();
        let rows_bytes = (row_bytes * height as usize) as u64;
        assert_eq!(bytes, rows_bytes + note.len() as u64);
        let mut charge = kept.charge();
        assert!(charge.grow(rows_bytes));
        let key = ImageKey {
            source: crate::kept_key::Source::Object(ObjId::new(5, 0)),
            row_bytes,
            height,
            mask: false,
            image_bytes: 1 << 30,
            codec_memory: 1 << 30,
        };
        let layout = ifpdf_image::Layout {
            width: row_bytes as u32,
            height,
            components: 1,
            bits: 8,
            row_bytes,
            stencil: false,
            branch: ifpdf_image::Branch::Mono,
            codec: ifpdf_image::Codec::None,
            jpx: None,
            codec_memory: 0,
        };
        kept.put_image(&key, layout, Arc::new(record), Some(charge));
        let stats = kept.stats();
        assert_eq!((stats.held, stats.items, pending(&kept)), (bytes, 1, 0));
        assert_eq!(Arc::strong_count(&kept.0), 1);
    }

    /// (e) A render whose capture the store refuses keeps nothing and paints what a fresh render
    /// paints; once the charge holding the whole limit drops, the same render keeps the image.
    #[test]
    fn refused_capture_draws_as_fresh() {
        let side = 32u32;
        let doc = gray_page(side);
        let page = doc.page(1).expect("a page").expect("the page");
        let limit = 4 * u64::from(side * side);
        let kept = KeptDocument::new(doc.clone(), limit);
        let mut options = crate::Options::new(72);
        let fresh = crate::render(&doc, &page, &options);
        assert!(fresh.is_ok(), "{fresh:?}");
        let fresh = format!("{fresh:?}");
        options.kept = Some(kept.clone());
        let mut charge = kept.charge();
        assert!(charge.grow(limit));
        let refused = format!("{:?}", crate::render(&doc, &page, &options));
        assert_eq!(refused, fresh, "the refused capture cut the image");
        assert_eq!((kept.stats().items, pending(&kept)), (0, limit));
        drop(charge);
        crate::render(&doc, &page, &options).expect("renders");
        let stats = kept.stats();
        assert_eq!((stats.items - stats.census, pending(&kept)), (1, 0));
    }

    /// A claim holds back an equal key and no other; the drop of a charge without bytes frees
    /// it; a cancelled render's claim holds nobody back, and its drop leaves the claim made
    /// after it.
    #[test]
    fn one_recording_per_key() {
        let kept = store(100);
        let doc = gray_page(4);
        let page = doc.page(1).expect("a page").expect("the page");
        let key = |ppi| PageKey::of(&page, &Options::new(ppi), false);
        let cancel = ifpdf_host::Cancel::new();
        let live = ifpdf_host::Cancel::new();
        let first = kept.claim(&key(72), &cancel).expect("the first claim");
        assert!(kept.claim(&key(72), &live).is_none(), "an equal key");
        assert!(kept.claim(&key(144), &live).is_some(), "another key");
        drop(first);
        let first = kept.claim(&key(72), &cancel).expect("free after the drop");
        cancel.cancel();
        let second = kept.claim(&key(72), &live).expect("the first is cancelled");
        drop(first);
        assert!(kept.claim(&key(72), &live).is_none(), "the second's claim");
        drop(second);
        assert!(kept.claim(&key(72), &live).is_some(), "free again");
    }

    /// A window render at a level another recording holds the claim of records nothing and
    /// paints what a fresh one paints; after the claim it records.
    #[test]
    fn claimed_level_is_not_recorded() {
        let doc = gray_page(32);
        let page = doc.page(1).expect("a page").expect("the page");
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let mut options = Options::new(72);
        options.window = Some(crate::Window {
            x: 8,
            y: 8,
            width: 40,
            height: 40,
        });
        let fresh = format!("{:?}", crate::render(&doc, &page, &options));
        let claim = kept
            .claim(&PageKey::of(&page, &options, false), &options.cancel)
            .expect("the claim");
        options.kept = Some(kept.clone());
        let beside = format!("{:?}", crate::render(&doc, &page, &options));
        assert_eq!(beside, fresh, "beside a recording");
        assert_eq!(kept.stats().prepared, 0, "{:?}", kept.stats());
        drop(claim);
        kept.clear();
        crate::render(&doc, &page, &options).expect("renders");
        assert_eq!(kept.stats().prepared, 1, "{:?}", kept.stats());
    }
}
