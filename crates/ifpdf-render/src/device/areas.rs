//! Whole clip areas kept in the prepared page. A put keeps each build of a clip node over the
//! page's base, a rectangle too, under the record's copy of the node; a served call about to
//! make the same build takes the record where its room covers the build's need, and leaves what
//! the build leaves: `far`, the work in the page's count, the same area for the clip cache.
//!
//!
//! The records of the shading draws and of the image readings share the budget and the charge
//! with the areas.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::{Clip, GState};
use ifpdf_raster::clip::{Chains, Facts, Shape, Start, start};
use ifpdf_raster::{Area, Coverage, FIRST_BLOCK, PixelRect, Rule, Work, block_rows};

use super::text::TextClip;
use super::walks::Place;
use super::{Device, Outside, compose, raster_path, raster_rule};
use crate::Error;
use crate::image::KeptReading;
use crate::shading::Kept as KeptShade;

/// One kept build of a clip node over the page's base: the area itself (its memory counts at its
/// capacity, so no copy stands for it), the build's work with its need, the node's `far`.
#[derive(Clone, Debug)]
pub(super) struct KeptArea {
    area: Arc<Area>,
    work: Work,
    far: bool,
    /// A node whose facts alone were found ([`Area::Cut`] that holds no row).
    walk: Option<Walked>,
    /// Built whole for a `d1` glyph past H ([`Device::frame_clip`]): it stands for such a build
    /// alone, not for the rows that another window builds of the node.
    aside: bool,
}

impl KeptArea {
    /// The bytes of the area.
    pub(super) fn memory(&self) -> u64 {
        self.area.memory()
    }
}

/// The walk that found a node's facts, beside its largest block ([`KeptArea::work`]).
#[derive(Clone, Copy, Debug)]
struct Walked {
    /// The work of all its blocks.
    total: u64,
    /// The nodes known by rows above it: their blocks are a part of the work, so another number of
    /// them makes another walk.
    nest: usize,
}

/// The kept areas of a prepared page, in the order of the addresses of the record's nodes.
pub(crate) struct AreaRecord {
    list: Vec<(usize, KeptArea)>,
    /// The records of the shading draws, by the places their sites name ([`Outside::Shade`]).
    shades: Vec<Arc<KeptShade>>,
    /// The records of the image readings, by the places their sites name ([`Outside::Image`]).
    images: Vec<Arc<KeptReading>>,
    /// The bytes as the allocator's blocks.
    pub(crate) bytes: u64,
}

impl AreaRecord {
    /// The clip areas of [`AreaRecord::bytes`], by address, with their blocks: page records of the
    /// level may hold them too.
    pub(crate) fn areas(&self) -> Vec<(usize, u64)> {
        (self.list.iter())
            .map(|(_, KeptArea { area, .. })| {
                (Arc::as_ptr(area) as usize, crate::image::area_blocks(area))
            })
            .collect()
    }
}

/// The clip nodes a put or a replay gave the device and their record copies, by address: shared by
/// the holder of the nodes, which pairs them while it holds them, and the device.
#[derive(Clone, Default)]
pub(crate) struct Nodes(Rc<RefCell<HashMap<usize, usize>>>);

fn address(node: &Arc<Clip>) -> usize {
    Arc::as_ptr(node) as usize
}

impl Nodes {
    /// The device's node `node` stands for the record's `copy`.
    pub(crate) fn pair(&self, node: &Arc<Clip>, copy: &Arc<Clip>) {
        if matches!(**node, Clip::Path { .. }) {
            self.0.borrow_mut().insert(address(node), address(copy));
        }
    }

    /// The holder lets go of `node`: its address names no node of the record from here on.
    pub(crate) fn forget(&self, node: &Arc<Clip>) {
        self.0.borrow_mut().remove(&address(node));
    }

    /// The holder lets go of every node.
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// The record's copy of `node`.
    fn copy_of(&self, node: &Arc<Clip>) -> Option<usize> {
        self.0.borrow().get(&address(node)).copied()
    }
}

/// What the device does with its whole clip builds.
pub(super) struct Areas {
    nodes: Nodes,
    book: Book,
    /// The builds in hand are kept as [`KeptArea::aside`].
    aside: bool,
}

enum Book {
    /// A put: the areas, the shading and the image records so far, their blocks without the
    /// lists', and the bytes they may hold.
    Put {
        kept: HashMap<usize, KeptArea>,
        shades: Vec<Arc<KeptShade>>,
        images: Vec<Arc<KeptReading>>,
        blocks: u64,
        budget: u64,
    },
    /// A served call: the record and the builds taken from it.
    Served { record: Arc<AreaRecord>, count: u64 },
}

impl Device<'_> {
    /// A put: the whole clip areas of the nodes `nodes` pairs are kept from here on, at most
    /// `budget` bytes.
    pub(crate) fn keep_areas(&mut self, nodes: Nodes, budget: u64) {
        self.areas = Some(Areas {
            nodes,
            book: Book::Put {
                kept: HashMap::new(),
                shades: Vec::new(),
                images: Vec::new(),
                blocks: 0,
                budget,
            },
            aside: false,
        });
    }

    /// A put: the areas and the records kept, `None` where there is none; no more are kept.
    pub(crate) fn take_areas(&mut self) -> Option<AreaRecord> {
        let Book::Put {
            kept,
            mut shades,
            mut images,
            blocks,
            ..
        } = self.areas.take()?.book
        else {
            return None;
        };
        if kept.is_empty() && shades.is_empty() && images.is_empty() {
            return None;
        }
        let mut list: Vec<(usize, KeptArea)> = kept.into_iter().collect();
        list.sort_unstable_by_key(|(copy, _)| *copy);
        crate::kept::fit(&mut list);
        crate::kept::fit(&mut shades);
        crate::kept::fit(&mut images);
        let bytes = blocks
            .saturating_add(crate::kept::vec_block(&list))
            .saturating_add(crate::kept::vec_block(&shades))
            .saturating_add(crate::kept::vec_block(&images));
        Some(AreaRecord {
            list,
            shades,
            images,
            bytes,
        })
    }

    /// A replay: the whole clip builds of the nodes `nodes` pairs are taken from `record`.
    pub(crate) fn serve_areas(&mut self, nodes: Nodes, record: Arc<AreaRecord>) {
        self.areas = Some(Areas {
            nodes,
            book: Book::Served { record, count: 0 },
            aside: false,
        });
    }

    /// The clip builds taken from the record so far, taken.
    pub(crate) fn take_areas_served(&mut self) -> u64 {
        match self.areas.as_mut().map(|areas| &mut areas.book) {
            Some(Book::Served { count, .. }) => std::mem::take(count),
            _ => 0,
        }
    }

    /// The whole area of `node` from the record in place of its build, where the record holds it
    /// and the room covers the build's need: under that room the build gives the same area and
    /// work ([`ifpdf_raster::clip::clip`]). Below the need the caller builds, and refuses as a
    /// fresh render.
    pub(super) fn kept_area(&mut self, node: &Arc<Clip>) -> Result<Option<Arc<Area>>, Error> {
        match self.kept(node).filter(|kept| kept.walk.is_none()) {
            Some(kept) => self.take_kept(kept, 0),
            None => Ok(None),
        }
    }

    /// The record of `node` in a served call.
    fn kept(&self, node: &Arc<Clip>) -> Option<KeptArea> {
        match &self.areas {
            Some(Areas {
                nodes,
                book: Book::Served { record, .. },
                ..
            }) => nodes.copy_of(node).and_then(|copy| {
                let at = (record.list.binary_search_by_key(&copy, |(copy, _)| *copy)).ok()?;
                record.list.get(at).map(|(_, kept)| kept.clone())
            }),
            _ => None,
        }
    }

    /// The area of the record `kept`, where the room covers its need beside `held` bytes, charged as
    /// its build.
    fn take_kept(&mut self, kept: KeptArea, held: u64) -> Result<Option<Arc<Area>>, Error> {
        let served = self.charge_kept(kept, held)?;
        if served.is_some()
            && let Some(Areas {
                book: Book::Served { count, .. },
                ..
            }) = &mut self.areas
        {
            *count += 1;
        }
        Ok(served)
    }

    /// The area of `kept`, a build or a walk made before, as [`Device::take_kept`] gives it.
    fn charge_kept(&mut self, kept: KeptArea, held: u64) -> Result<Option<Arc<Area>>, Error> {
        let KeptArea {
            area,
            mut work,
            far,
            walk,
            ..
        } = kept;
        let room = self.limits_beside(held);
        if work.need.work > room.work || work.need.memory > room.memory {
            return Ok(None);
        }
        self.far |= far;
        let rest = walk.map_or(0, |walk| walk.total.saturating_sub(work.total()));
        self.spent.work = self.spent.work.saturating_add(rest);
        work.memory = work.memory.saturating_add(held);
        self.account(&work)?;
        Ok(Some(area))
    }

    /// A put keeps the whole area `area` of `node`, built with `work`, where the budget holds it. A
    /// rectangle costs a slot of the list and its block, less than its path's walk at every call.
    ///
    pub(super) fn keep_area(&mut self, node: &Arc<Clip>, area: &Arc<Area>, work: &Work, far: bool) {
        self.keep(node, area, work, far, None);
    }

    fn keep(
        &mut self,
        node: &Arc<Clip>,
        area: &Arc<Area>,
        work: &Work,
        far: bool,
        walk: Option<Walked>,
    ) {
        let Some(Areas {
            nodes,
            book:
                Book::Put {
                    kept,
                    shades,
                    images,
                    blocks,
                    budget,
                },
            aside,
        }) = &mut self.areas
        else {
            return;
        };
        let Some(copy) = nodes.copy_of(node) else {
            return;
        };
        if kept.contains_key(&copy) {
            return;
        }
        let more = blocks.saturating_add(crate::image::area_blocks(area));
        if more.saturating_add(lists(kept.len() + 1, shades.len(), images.len())) > *budget {
            return;
        }
        *blocks = more;
        let area = Arc::clone(area);
        let work = *work;
        kept.insert(
            copy,
            KeptArea {
                area,
                work,
                far,
                walk,
                aside: *aside,
            },
        );
    }

    /// The site of a draw by a shading: in a put its place in the drawing's log, in a served call
    /// its record. Neither where the draw's pixels do not land in page device coordinates, nor the
    /// record where the painting would change state that a later drawing or a note reads
    /// ([`Device::draw_reads`]): there it is drawn.
    pub(crate) fn shade_site(
        &mut self,
        state: &GState<'_>,
    ) -> (Option<usize>, Option<Arc<KeptShade>>) {
        let (at, planned) = self.site(false);
        if !self.cuttable() {
            return (None, None);
        }
        match &self.areas {
            Some(Areas {
                book: Book::Put { .. },
                ..
            }) => (at, None),
            Some(Areas {
                book: Book::Served { record, .. },
                ..
            }) if self.sites.records => {
                let kept = match planned {
                    Some(Outside::Shade(k)) => record.shades.get(k as usize).map(Arc::clone),
                    _ => None,
                };
                let kept = kept.filter(|_| !self.draw_reads(&compose::Look::of(state)));
                (None, kept)
            }
            _ => (None, None),
        }
    }

    /// A put keeps the record `kept` of the shading draw at the site `at`, where the budget it
    /// shares with the clip areas holds it.
    pub(crate) fn keep_shade(&mut self, at: usize, shade: KeptShade) {
        let Some(Areas {
            book:
                Book::Put {
                    kept,
                    shades,
                    images,
                    blocks,
                    budget,
                },
            ..
        }) = &mut self.areas
        else {
            return;
        };
        let more = blocks.saturating_add(shade.blocks());
        if more.saturating_add(lists(kept.len(), shades.len() + 1, images.len())) > *budget {
            return;
        }
        let Ok(k) = u32::try_from(shades.len()) else {
            return;
        };
        *blocks = more;
        shades.push(Arc::new(shade));
        self.keep_site(at, Outside::Shade(k));
    }

    /// The site of an image reading, the pass over one stream's rows: in a put its place in the
    /// drawing's log, in a served call its record where the window misses `vis`, the area the
    /// uncut reading samples. Neither where the reading is not `eligible`.
    pub(crate) fn image_site(
        &mut self,
        eligible: bool,
        vis: &PixelRect,
    ) -> (Option<usize>, Option<Arc<KeptReading>>) {
        let (at, planned) = self.site(false);
        if !eligible {
            return (None, None);
        }
        match &self.areas {
            // A put keeps the record of a reading its own window misses alone. A window that meets
            // the area evaluates the samples of its rows over `held`, which a window that misses
            // it does not (`images_under_a_mask_beside_the_window`).
            Some(Areas {
                book: Book::Put { .. },
                ..
            }) => (at.filter(|_| self.image_cut.misses(vis)), None),
            Some(Areas {
                book: Book::Served { record, .. },
                ..
            }) if self.sites.records && self.image_cut.misses(vis) => {
                let kept = match planned {
                    Some(Outside::Image(k)) => record.images.get(k as usize).map(Arc::clone),
                    _ => None,
                };
                (None, kept)
            }
            _ => (None, None),
        }
    }

    /// A put keeps the record `image` of the image reading at the site `at`, where the budget it
    /// shares with the clip areas holds it.
    pub(crate) fn keep_image(&mut self, at: usize, image: KeptReading) {
        let Some(Areas {
            book:
                Book::Put {
                    kept,
                    shades,
                    images,
                    blocks,
                    budget,
                },
            ..
        }) = &mut self.areas
        else {
            return;
        };
        let more = blocks.saturating_add(image.blocks());
        if more.saturating_add(lists(kept.len(), shades.len(), images.len() + 1)) > *budget {
            return;
        }
        let Ok(k) = u32::try_from(images.len()) else {
            return;
        };
        *blocks = more;
        images.push(Arc::new(image));
        self.keep_site(at, Outside::Image(k));
    }

    /// The shading draws and the image readings of this call take the records of the
    /// prepared page.
    pub(crate) fn serve_records(&mut self) {
        self.sites.records = true;
    }

    /// A shading draw is answered from its record.
    pub(crate) fn shade_served(&mut self) {
        self.sites.shades_taken += 1;
    }

    /// The shading draws answered from their records so far.
    pub(crate) fn shades_taken(&self) -> u64 {
        self.sites.shades_taken
    }

    /// An image reading is answered from its record.
    pub(crate) fn image_served(&mut self) {
        self.sites.images_taken += 1;
    }

    /// The image readings answered from their records so far.
    pub(crate) fn images_taken(&self) -> u64 {
        self.sites.images_taken
    }
}

/// The question of [`Device::search_clip`]: the clip's area, the rows asked for that it holds
/// (`None`: all) and the bytes the clip holds beside the area's.
type Probe<'p, D> = dyn FnMut(&mut D, &Area, (ifpdf_raster::Rows, u64)) -> Result<bool, Error> + 'p;

/// The most nested clip nodes known by rows; the parent of one more is built whole, as
/// [`super::LAZY_WALK`] bounds the boxes.
const TALL_NEST: usize = 8;

/// A clip node taller than a block, known by its facts and maybe in some rows ([`Area::Cut`]).
struct Tall {
    node: Arc<Clip>,
    area: Arc<Area>,
    /// Its path, once a block of it is built.
    shape: Option<Rc<Shape>>,
}

/// A clip chain: the innermost whole area and the nodes known by rows inside it, outermost first.
struct Chain {
    whole: Arc<Area>,
    tall: Vec<Tall>,
    /// The rows of the last of them, once a walk made them.
    rows: Option<Rows>,
}

/// The most bytes that the rows of a node kept for the walk of the next one take: half a block.
const ROWS_BYTES: u64 = 1 << 19;

/// All rows of a node known by rows, for the walk of a node inside it.
struct Rows {
    /// `None` where they take more than [`ROWS_BYTES`]: then a walk builds them a block at a time.
    area: Option<Arc<Area>>,
    /// The work that finds this from the page down. A walk inside the node is charged it with the
    /// rows at hand or not, so that its work does not depend on the calls before.
    tally: Tally,
}

impl Chain {
    fn whole(area: Arc<Area>) -> Chain {
        Chain {
            whole: area,
            tall: Vec::new(),
            rows: None,
        }
    }

    /// The area the next node, or the node at `at`, is built over.
    fn over(&self, at: usize) -> &Arc<Area> {
        at.checked_sub(1)
            .and_then(|at| self.tall.get(at))
            .map_or(&self.whole, |tall| &tall.area)
    }

    /// The bytes held beside a build over the chain: the paths at hand and the rows, which count
    /// at their bound whether they are at hand or not, so that a served call counts as a fresh one.
    fn held(&self) -> u64 {
        match self.tall.is_empty() {
            true => 0,
            false => self.shapes().saturating_add(ROWS_BYTES),
        }
    }

    /// The bytes of the paths at hand.
    fn shapes(&self) -> u64 {
        (self.tall.iter())
            .filter_map(|tall| tall.shape.as_ref())
            .fold(0, |sum, shape| sum.saturating_add(shape.memory()))
    }
}

/// The work of the blocks of one walk: the largest of each count with the need of them all in a
/// row, and their sum.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Tally {
    pub(crate) peak: Work,
    pub(crate) total: u64,
}

impl From<Work> for Tally {
    fn from(work: Work) -> Tally {
        Tally {
            peak: work,
            total: work.total(),
        }
    }
}

/// Clips cut to the held area H. A node of more rows than a block and than H is known by its facts,
/// found by one walk in blocks of rows, and by its pixels in H.
impl Device<'_> {
    /// The clip of `node` for a reader of its pixels in H and of its outer box and emptiness: in a
    /// window under half of the page's rows and a draw in page device coordinates a taller node is
    /// built in H's rows alone ([`Area::Cut`]), which cuts the record as every other thing the
    /// window leaves out ([`ImageCut::mark_cut`](super::ImageCut::mark_cut)); otherwise
    /// [`Device::area`].
    pub(crate) fn held_clip(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        // The part of a tall tile's area that its paths read.
        if matches!((&**node, &*self.base), (Clip::Page, Area::Cut { .. })) {
            return Ok(Arc::clone(&self.base));
        }
        let area = match self.clip_rows() {
            Some(rows) => self.rows_clip(node, rows, rows)?,
            None => self.frame_clip(node)?,
        };
        if matches!(*area, Area::Cut { .. }) {
            self.image_cut.mark_cut();
        }
        Ok(area)
    }

    /// The clip of `node` with the rows `wide`, which hold H's `rows`.
    fn rows_clip(
        &mut self,
        node: &Arc<Clip>,
        rows: (i32, i32),
        wide: (i32, i32),
    ) -> Result<Arc<Area>, Error> {
        if let Some(area) = self.cache.get(node) {
            return Ok(area);
        }
        if let Some(area) = self.known_clip(node)
            && area.holds(wide)
        {
            return Ok(area);
        }
        let mut chain = self.clip_chain(node, rows)?;
        self.clip_part(&mut chain, wide, None).map(|(area, _)| area)
    }

    /// The clip of `node` for a paint that the frame of a `d1` glyph cuts, [`Device::area`] for
    /// any other. A frame that meets H takes its own rows and H's, with those built before; past
    /// H, where nobody reads what is painted, all glyphs share H's part, and otherwise the whole
    /// clip.
    pub(super) fn frame_clip(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        let (Some(frame), &Area::Rect(page)) = (self.frame_rect(), &*self.base) else {
            return self.area(node);
        };
        if self.image_cut.rough || self.in_tile() || self.offset != (0, 0) {
            return self.area(node);
        }
        // The counters depend on the side of [`ImageCut::rows_cut`].
        self.note_unbuilt(true, node);
        let held = self.image_cut.held.intersect(&page);
        let rows = (held.y0, held.y1);
        let meets = frame.y0.max(rows.0) < frame.y1.min(rows.1);
        if !self.image_cut.rows_cut() {
            return self.area(node);
        }
        if !meets && self.frame_reads {
            self.keep_aside(true);
            let area = self.area(node);
            self.keep_aside(false);
            return area;
        }
        let mut wide = rows;
        if meets {
            wide = (rows.0.min(frame.y0), rows.1.max(frame.y1));
            if let Some(Area::Cut { held, .. }) = self.known_clip(node).as_deref()
                && held.y0 <= rows.0
                && held.y1 >= rows.1
            {
                wide = (wide.0.min(held.y0), wide.1.max(held.y1));
            }
        }
        let mut area = self.rows_clip(node, rows, wide)?;
        // Whole or in rows by what an earlier paint or a put built of it, so past H, where the
        // notes of an object hang on it, its part in H is all that is read.
        if !meets
            && let Area::Runs(runs) = &*area
            && !runs.is_empty()
        {
            let outer = area.outer();
            let y0 = rows.0.clamp(outer.y0, outer.y1);
            let y1 = rows.1.clamp(y0, outer.y1);
            let held = PixelRect { y0, y1, ..outer };
            let runs = runs.clip_rect(&held);
            area = Arc::new(Area::Cut { outer, held, runs });
        }
        // What is painted under it past H is lost, as in [`Device::held_clip`].
        if matches!(*area, Area::Cut { .. }) {
            self.image_cut.mark_cut();
        }
        Ok(area)
    }

    /// A put keeps the whole builds from here on as [`KeptArea::aside`], or as any other.
    fn keep_aside(&mut self, aside: bool) {
        if let Some(areas) = &mut self.areas {
            areas.aside = aside;
        }
    }

    /// A paint by the colours of `state` (`stroke`: by that of strokes too) in the frame of a `d1`
    /// glyph asks, before it reads its clip, whether a later state may read what it paints past H
    /// ([`Device::uncut_reads`]). The cell of a tiling and a shading's box are not told by a look.
    pub(crate) fn frame_asks(&mut self, state: &GState<'_>, stroke: bool) {
        if !self.in_glyph_frame() {
            return;
        }
        let pattern = |color: &ifpdf_content::Color<'_>| {
            matches!(&*color.space, ifpdf_content::ColorSpace::Pattern { .. })
        };
        let look = self.path_look(compose::Look::of(state));
        let held = self.image_cut.held;
        let misses = (self.frame_rect()).is_some_and(|f| f.y0.max(held.y0) >= f.y1.min(held.y1));
        self.frame_reads = pattern(&state.fill)
            || self.frame_reads_look(&look, misses)
            || stroke
                && (pattern(&state.stroke)
                    || self
                        .frame_reads_look(&self.path_look(compose::Look::stroke(state)), misses));
        if !self.frame_reads {
            // The union of the glyph is painted by the look of its first part.
            self.collect_look(look);
        }
    }

    /// The clip of `node` for a path beyond the fixed range, which is built whole.
    pub(super) fn whole_area(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        self.whole_base()?;
        self.draw_area(node)
    }

    /// The clip of `node` with the rows `wide` around H's, for the area a tiling pattern paints.
    pub(crate) fn wide_clip(
        &mut self,
        node: &Arc<Clip>,
        wide: (i32, i32),
    ) -> Result<Arc<Area>, Error> {
        let area = self.held_clip(node)?;
        if area.holds(wide) {
            return Ok(area);
        }
        let Some(rows) = self.clip_rows() else {
            return self.area(node);
        };
        let mut chain = self.clip_chain(node, rows)?;
        self.clip_part(&mut chain, wide, None).map(|(area, _)| area)
    }

    /// H's rows on the page where clips are cut to them.
    fn clip_rows(&self) -> Option<(i32, i32)> {
        let Area::Rect(page) = *self.base else {
            return None;
        };
        // The box of a clip in the frame of a `d1` glyph is not known without its pixels.
        let cut = self.image_cut.rows_cut()
            && !self.in_glyph_frame()
            && (!self.image_cut.rough || self.in_tile())
            && (self.on_page() || self.gather.is_some());
        let held = self.image_cut.held.intersect(&page);
        cut.then_some((held.y0, held.y1))
    }

    /// The facts of `node` in the cache of the cut areas, with the rows built so far.
    fn known_clip(&mut self, node: &Arc<Clip>) -> Option<Arc<Area>> {
        (self.cut_cache.get(node)).filter(|area| matches!(**area, Area::Cut { .. }))
    }

    /// Whether an object that the clip `node` may hide paints a pixel outside the rows `window`:
    /// `probe` tells it of the rows given (`None`: of all of them) under an area that holds them,
    /// beside the bytes given. A clip cut to H is built again a block of rows at a time.
    pub(super) fn search_clip(
        &mut self,
        node: &Arc<Clip>,
        window: (i32, i32),
        probe: &mut Probe<'_, Self>,
    ) -> Result<bool, Error> {
        // A tall tile's own area is read past H here.
        self.whole_base()?;
        let area = self.held_clip(node)?;
        let (Some(rows), Area::Cut { outer, .. }) = (self.clip_rows(), &*area) else {
            let area = self.glyph_cut(area);
            return Ok(!area.is_empty() && probe(self, &area, (None, 0))?);
        };
        let mut chain = self.clip_chain(node, rows)?;
        let mut chains = Vec::new();
        let (mut at, mut block) = (outer.y0, FIRST_BLOCK);
        while at < outer.y1 {
            if (window.0..window.1).contains(&at) {
                at = window.1;
                continue;
            }
            let end = at.saturating_add(block).min(outer.y1);
            let end = if at < window.0 && window.0 < window.1 {
                end.min(window.0)
            } else {
                end
            };
            let walk = Some((&mut chains, None));
            let (part, bytes) = self.clip_part(&mut chain, (at, end), walk)?;
            let empty = matches!(&*part, Area::Cut { runs, .. } if runs.is_empty());
            let held = part.memory().saturating_add(chain.held());
            if !empty && probe(self, &part, (Some((at, end)), held))? {
                return Ok(true);
            }
            block = block_rows(bytes, end - at);
            at = end;
        }
        Ok(false)
    }

    /// The chain of `node`, every node of it whole or with its facts known; `rows`: H's.
    fn clip_chain(&mut self, node: &Arc<Clip>, rows: (i32, i32)) -> Result<Chain, Error> {
        let mut pending = Vec::new();
        let mut current = Arc::clone(node);
        let whole = loop {
            if let Some(area) = self.cache.get(&current) {
                break area;
            }
            let Some(parent) = current.parent().map(Arc::clone) else {
                break Arc::clone(&self.base);
            };
            let same = (self.same.iter())
                .find(|(same, _)| std::ptr::eq(same.as_ptr(), Arc::as_ptr(&current)));
            if let Some((_, stands)) = same {
                current = stands.upgrade().unwrap_or(parent);
                continue;
            }
            let known = self.known_clip(&current);
            pending.push((current, known));
            current = parent;
        };
        let mut chain = Chain::whole(whole);
        while let Some((node, known)) = pending.pop() {
            match known {
                Some(area) => {
                    chain.rows = None;
                    chain.tall.push(Tall {
                        node,
                        area,
                        shape: None,
                    });
                }
                None => self.clip_link(&mut chain, node, rows)?,
            }
        }
        Ok(chain)
    }

    /// The path of the clip `node` over `over`, not filled yet, and whether it goes beyond the
    /// fixed range; `held`: the bytes of the chain held beside it.
    fn clip_start(&mut self, node: &Clip, over: &Area, held: u64) -> Result<(Start, bool), Error> {
        let (path, rule, coverage, flatness) = match node {
            Clip::Page => return Ok((Start::Same, false)),
            Clip::Path {
                path,
                ctm,
                rule,
                flatness,
                ..
            } => {
                let path = raster_path(&path.segments, ctm.gs, self.offset);
                (path, raster_rule(*rule), Coverage::AnyPart, *flatness)
            }
            Clip::Text {
                glyphs,
                flatness,
                implicit,
                ..
            } => match self.text_clip_path(glyphs, *implicit, held)? {
                TextClip::Same => {
                    self.account(&Work {
                        edges: glyphs.len(),
                        memory: held,
                        ..Work::default()
                    })?;
                    return Ok((Start::Same, false));
                }
                TextClip::Empty => {
                    let empty = Area::Runs(ifpdf_raster::Runs::default());
                    return Ok((Start::Area(empty, Work::default()), false));
                }
                TextClip::Path(path) => (path, Rule::NonZero, Coverage::Center, *flatness),
            },
        };
        let far = path.beyond_fixed();
        self.far |= far;
        let limits = self.limits_beside(held);
        let start = start(over, &path, rule, coverage, flatness, &self.frame, &limits)
            .map_err(|e| self.raster_error(e))?;
        Ok((start, far))
    }

    /// `node` as the next one of `chain`: whole where it takes no more rows than a block or H, by
    /// its facts otherwise.
    fn clip_link(
        &mut self,
        chain: &mut Chain,
        node: Arc<Clip>,
        rows: (i32, i32),
    ) -> Result<(), Error> {
        // In the frame of a `d1` glyph the node's parents are whole in one window and in rows in
        // another, so no whole build here is another window's.
        let framed = self.in_glyph_frame();
        loop {
            // A record that a build over a cut parent would make without reading its rows.
            let kept = self.kept(&node).filter(|kept| {
                kept.walk.is_none()
                    && !(kept.aside || framed)
                    && (chain.tall.is_empty()
                        || matches!(*kept.area, Area::Rect(_))
                        || kept.area.is_empty())
            });
            if let Some(kept) = kept
                && let Some(area) = self.take_kept(kept, chain.held())?
            {
                self.whole_link(chain, node, area);
                return Ok(());
            }
            let nest = chain.tall.len();
            let over = Arc::clone(chain.over(nest));
            let (start, far) = self.clip_start(&node, &over, chain.held())?;
            // A rectangle around a parent known by rows changes nothing, and is not walked.
            let around = match &start {
                Start::Shape(shape) if nest > 0 && !far => shape.covers(&over.outer()),
                _ => None,
            };
            let start = match around {
                Some(work) => {
                    self.account(&Work {
                        memory: work.memory.saturating_add(chain.held()),
                        ..work
                    })?;
                    Start::Same
                }
                None => start,
            };
            let shape: Rc<Shape> = match start {
                Start::Same if chain.tall.is_empty() => {
                    self.whole_link(chain, node, over);
                    return Ok(());
                }
                Start::Same => {
                    self.same.retain(|(same, _)| same.strong_count() > 0);
                    if self.same.len() >= super::CACHE_ENTRIES {
                        self.same.remove(0);
                    }
                    // The last node known by rows: one step past any number of such nodes.
                    if let Some(tall) = chain.tall.last() {
                        (self.same).push((Arc::downgrade(&node), Arc::downgrade(&tall.node)));
                    }
                    return Ok(());
                }
                Start::Area(area, work) => {
                    self.account(&Work {
                        memory: work.memory.saturating_add(chain.held()),
                        ..work
                    })?;
                    let area = Arc::new(area);
                    if !framed {
                        self.keep_area(&node, &area, &work, far);
                    }
                    self.whole_link(chain, node, area);
                    return Ok(());
                }
                Start::Shape(shape) => Rc::from(shape),
            };
            let (top, end) = shape.rows(&over.outer());
            if end.saturating_sub(top) <= FIRST_BLOCK.max(rows.1 - rows.0) {
                let part = self.near_part(chain, (top, end), rows)?;
                let held = match chain.tall.is_empty() {
                    true => 0,
                    false => part.memory().saturating_add(chain.held()),
                };
                let limits = self.limits_beside(held);
                let kept = (self.kept(&node)).filter(|kept| {
                    kept.walk.is_none()
                        && !(kept.aside || framed)
                        && kept.work.need.memory <= limits.memory
                });
                let served = match kept {
                    Some(kept) => self.take_kept(kept, held)?,
                    None => None,
                };
                let area = match served {
                    Some(area) => area,
                    None => {
                        let (area, work) = (shape.whole(&part, &self.frame, &limits))
                            .map_err(|e| self.raster_error(e))?;
                        self.account(&Work {
                            memory: work.memory.saturating_add(held),
                            ..work
                        })?;
                        let area = Arc::new(area);
                        if !framed {
                            self.keep_area(&node, &area, &work, far);
                        }
                        area
                    }
                };
                self.whole_link(chain, node, area);
                return Ok(());
            }
            if nest >= TALL_NEST
                && let Some(parent) = chain.tall.last()
            {
                let parent = Arc::clone(&parent.node);
                *chain = Chain::whole(self.area(&parent)?);
                continue;
            }
            let kept =
                (self.kept(&node)).filter(|kept| kept.walk.is_some_and(|walk| walk.nest == nest));
            let served = match kept {
                Some(kept) => self.take_kept(kept, 0)?,
                None => None,
            };
            // A node of the same paths walked before in this render.
            let place = match *self.base {
                Area::Rect(page) => Some(Place {
                    page,
                    offset: self.offset,
                    frame: self.frame,
                    held: rows,
                    rows: (top, end),
                    nest,
                }),
                _ => None,
            };
            let served = match (served, &place) {
                (None, Some(place)) => match self.walks.find(&node, place) {
                    Some(found) => {
                        let (area, work, walk) = (Arc::clone(&found.area), found.work, found.walk);
                        let served = self.charge_kept(found, 0)?;
                        if served.is_some() {
                            self.keep(&node, &area, &work, far, walk);
                        }
                        served
                    }
                    None => None,
                },
                (served, _) => served,
            };
            let mut rows = None;
            let area = match served {
                Some(area) => area,
                None => {
                    let tally = self.parent_rows(chain)?;
                    let (facts, tally, found) =
                        self.clip_walk(chain, &shape, (top, end), tally, false)?;
                    let area = facts.area();
                    rows = Some(found);
                    let area = Arc::new(area);
                    let walk = matches!(*area, Area::Cut { .. }).then_some(Walked {
                        total: tally.total,
                        nest,
                    });
                    if walk.is_some() {
                        self.keep(&node, &area, &tally.peak, far, walk);
                        if let Some(place) = place {
                            let kept = KeptArea {
                                area: Arc::clone(&area),
                                work: tally.peak,
                                far,
                                walk,
                                aside: false,
                            };
                            self.walks.add(&node, place, kept);
                        }
                    }
                    area
                }
            };
            if matches!(*area, Area::Cut { .. }) {
                self.cut_cache.insert(Arc::clone(&node), Arc::clone(&area));
                chain.tall.push(Tall {
                    node,
                    area,
                    shape: Some(shape),
                });
                chain.rows = rows;
            } else {
                self.whole_link(chain, node, area);
            }
            return Ok(());
        }
    }

    /// `node` is whole: the chain starts from it.
    fn whole_link(&mut self, chain: &mut Chain, node: Arc<Clip>, area: Arc<Area>) {
        self.cache.insert(node, Arc::clone(&area));
        self.spent.memory = self.spent.memory.max(self.memory_now());
        *chain = Chain::whole(area);
    }

    /// Makes the rows of the last node of `chain` known by rows for a walk inside it, and gives the
    /// work that finds them, charged whether they are at hand or not.
    fn parent_rows(&mut self, chain: &mut Chain) -> Result<Tally, Error> {
        if let Some(Rows { tally, .. }) = &chain.rows {
            let (tally, room) = (*tally, self.raster_limits());
            // Below the need the walks are made again, and refuse as those of a fresh chain.
            if tally.peak.need.work <= room.work && tally.peak.need.memory <= room.memory {
                self.account_tally(&tally)?;
                return Ok(tally);
            }
        }
        chain.rows = None;
        let mut tally = Tally::default();
        for tall in std::mem::take(&mut chain.tall) {
            let over = Arc::clone(chain.over(chain.tall.len()));
            let shape = match tall.shape {
                Some(shape) => shape,
                None => match self.clip_start(&tall.node, &over, chain.held())? {
                    (Start::Shape(shape), _) => Rc::from(shape),
                    // Not met: a node known by rows had a path to fill.
                    _ => continue,
                },
            };
            let range = shape.rows(&over.outer());
            let (_, _, rows) = self.clip_walk(chain, &shape, range, tally, true)?;
            tally = rows.tally;
            chain.tall.push(Tall {
                shape: Some(shape),
                ..tall
            });
            chain.rows = Some(rows);
        }
        Ok(tally)
    }

    /// The work of walks made before, charged again.
    pub(crate) fn account_tally(&mut self, tally: &Tally) -> Result<(), Error> {
        let rest = tally.total.saturating_sub(tally.peak.total());
        self.spent.work = self.spent.work.saturating_add(rest);
        self.account(&tally.peak)
    }

    /// One walk of the rows [`top`, `end`) of the set `shape` inside `chain`, in blocks: the set's
    /// facts, the work with that of the parents before it (`tally`), and the set's rows. `rows_only`:
    /// the walk ends once the rows are past their bound, and gives no facts.
    fn clip_walk(
        &mut self,
        chain: &mut Chain,
        shape: &Shape,
        (top, end): (i32, i32),
        mut tally: Tally,
        rows_only: bool,
    ) -> Result<(Facts, Tally, Rows), Error> {
        let parent = chain.rows.as_ref().and_then(|rows| rows.area.clone());
        let parent = parent.or_else(|| chain.tall.is_empty().then(|| Arc::clone(&chain.whole)));
        let (mut chains, mut own) = (Vec::new(), Chains::default());
        let mut facts = Facts::default();
        // The rows so far, or the work at the end of the block that took them past the bound.
        let mut kept = Ok(ifpdf_raster::Runs::default());
        let (mut at, mut block) = (top, FIRST_BLOCK);
        while at < end {
            let next = at.saturating_add(block).min(end);
            let (over, most) = match &parent {
                Some(parent) => (Arc::clone(parent), 0),
                None => {
                    let walk = Some((&mut chains, Some(&mut tally)));
                    self.clip_part(chain, (at, next), walk)?
                }
            };
            let extra = (chain.shapes()).saturating_add(match &kept {
                Ok(rows) => rows.memory(),
                Err(_) => 0,
            });
            let (runs, bytes) = self.clip_block(
                shape,
                &over,
                (at, next),
                (&mut own, extra),
                Some(&mut tally),
            )?;
            facts.add(&runs);
            if let Ok(rows) = &mut kept {
                rows.append(runs);
                if rows.memory() > ROWS_BYTES {
                    kept = Err(tally);
                    if rows_only {
                        break;
                    }
                }
            }
            block = block_rows(bytes.max(most), next - at);
            at = next;
        }
        let rows = match kept {
            Ok(runs) => {
                let outer = runs.bounds().unwrap_or(PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: 0,
                    y1: 0,
                });
                let held = outer;
                Rows {
                    area: Some(Arc::new(Area::Cut { outer, held, runs })),
                    tally,
                }
            }
            Err(tally) => Rows { area: None, tally },
        };
        Ok((facts, tally, rows))
    }

    /// The pixels of `shape` in `rows` over `over`, and the bytes the block took; `extra`: the
    /// bytes held beside them.
    fn clip_block(
        &mut self,
        shape: &Shape,
        over: &Area,
        rows: (i32, i32),
        (chains, extra): (&mut Chains, u64),
        tally: Option<&mut Tally>,
    ) -> Result<(ifpdf_raster::Runs, u64), Error> {
        let extra = extra.saturating_add(over.memory());
        let mut limits = self.raster_limits();
        limits.memory = limits.memory.saturating_sub(extra);
        let (runs, mut work) = (shape.part(over, &self.frame, &limits, rows, chains))
            .map_err(|e| self.raster_error(e))?;
        let bytes = work.memory.saturating_sub(shape.memory());
        work.memory = work.memory.saturating_add(extra);
        self.account(&work)?;
        if let Some(tally) = tally {
            work.need.work = work.need.work.saturating_add(tally.total);
            work.need.memory = work.need.memory.saturating_add(extra);
            tally.total = tally.total.saturating_add(work.total());
            work.need.work = work.need.work.max(tally.total);
            tally.peak = tally.peak.max(work);
        }
        Ok((runs, bytes))
    }

    /// The innermost area of `chain` for a node of the rows `range`: with them, where they meet H's
    /// `rows`, its rows of H and those of the nodes before, so that small clips across H's edge
    /// share one part.
    fn near_part(
        &mut self,
        chain: &mut Chain,
        range: (i32, i32),
        rows: (i32, i32),
    ) -> Result<Arc<Area>, Error> {
        let held = match chain.tall.last().map(|tall| &*tall.area) {
            Some(area) if area.holds(range) => return Ok(Arc::clone(chain.over(chain.tall.len()))),
            Some(Area::Cut { held, .. }) => *held,
            _ => return Ok(Arc::clone(&chain.whole)),
        };
        if range.0 >= rows.1 || range.1 <= rows.0 {
            let walk = Some((&mut Vec::new(), None));
            return self.clip_part(chain, range, walk).map(|(area, _)| area);
        }
        let mut want = (range.0.min(rows.0), range.1.max(rows.1));
        if held.y0 < held.y1 {
            want = (want.0.min(held.y0), want.1.max(held.y1));
        }
        self.clip_part(chain, want, None).map(|(area, _)| area)
    }

    /// The innermost area of `chain` with the rows `rows`, each node's rows built over its
    /// parent's, and the most bytes a node's took. The parts stay in the chain and in the cache of the cut areas; a block of a
    /// `walk` does not, and reads none of them, so that its work does not depend on the window.
    fn clip_part(
        &mut self,
        chain: &mut Chain,
        rows: (i32, i32),
        mut walk: Option<(&mut Vec<Chains>, Option<&mut Tally>)>,
    ) -> Result<(Arc<Area>, u64), Error> {
        let count = chain.tall.len();
        let from = match walk {
            Some(_) => 0,
            None => (0..count)
                .rev()
                .find(|&at| chain.tall.get(at).is_some_and(|tall| tall.area.holds(rows)))
                .map_or(0, |at| at + 1),
        };
        let mut area = Arc::clone(chain.over(from));
        let mut most = 0;
        for at in from..count {
            let over = Arc::clone(chain.over(at));
            let Some(tall) = chain.tall.get(at) else {
                break;
            };
            let outer = tall.area.outer();
            let shape = match &tall.shape {
                Some(shape) => Rc::clone(shape),
                None => {
                    let node = Arc::clone(&tall.node);
                    let (Start::Shape(shape), _) = self.clip_start(&node, &over, chain.held())?
                    else {
                        // Not met: a node known by rows had a path to fill.
                        let last = chain.tall.last().map(|tall| Arc::clone(&tall.node));
                        let whole = last.map_or(Ok(area), |node| self.area(&node))?;
                        return Ok((whole, most));
                    };
                    let shape: Rc<Shape> = Rc::from(shape);
                    if let Some(tall) = chain.tall.get_mut(at) {
                        tall.shape = Some(Rc::clone(&shape));
                    }
                    shape
                }
            };
            let top = rows.0.clamp(outer.y0, outer.y1);
            let own = (top, rows.1.clamp(top, outer.y1));
            let extra = chain.held();
            let mut fresh = Chains::default();
            let (chains, tally) = match &mut walk {
                Some((chains, tally)) => {
                    if chains.len() <= at {
                        chains.resize_with(at + 1, Chains::default);
                    }
                    (chains.get_mut(at), tally.as_deref_mut())
                }
                None => (None, None),
            };
            let chains = chains.unwrap_or(&mut fresh);
            let (runs, bytes) = self.clip_block(&shape, &area, own, (chains, extra), tally)?;
            most = most.max(bytes);
            let held = PixelRect {
                y0: own.0,
                y1: own.1,
                ..outer
            };
            area = Arc::new(Area::Cut { outer, held, runs });
            if walk.is_none()
                && let Some(tall) = chain.tall.get_mut(at)
            {
                tall.area = Arc::clone(&area);
                self.cut_cache
                    .insert(Arc::clone(&tall.node), Arc::clone(&area));
                self.image_cut.mark_cut();
                self.spent.memory = self.spent.memory.max(self.memory_now());
            }
        }
        Ok((area, most))
    }
}

/// The blocks of the lists of `areas` clip areas, `shades` shading and `images` image records.
fn lists(areas: usize, shades: usize, images: usize) -> u64 {
    crate::kept::block_of::<(usize, KeptArea)>(areas)
        .saturating_add(crate::kept::block_of::<Arc<KeptShade>>(shades))
        .saturating_add(crate::kept::block_of::<Arc<KeptReading>>(images))
}
