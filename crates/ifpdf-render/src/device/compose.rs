//! The transparency compositor in the device: when the compositor is on (the module
//! [`crate::gs_compositor`]), all drawing of the page goes through the stack of `ifpdf-blend`
//! buffers — the page group (§2.2, §6.6), the form groups (§6), the soft masks (§8), the temporary
//! pdfi groups (§7.2, §9.3), overprint (§9), output in place (§11). The types of `ifpdf-blend` and
//! `ifpdf-color` do not go outside.
//!
//! **The state mask and `q`/`Q`**: the mask is built at `gs` (the event `Scope::SoftMask`) and is
//! 'taken' by the first object that needs it. In gs one taken at a deeper `q` level than the level
//! of `gs` is lost at the `Q` that closes this level, until a new `gs`; by the standard it stays
//! (ISO 32000-2 §8.4.2, §11.6.4.3). The level — the `q` of all streams together and the region of a
//! form, cell, glyph or annotation (`Do` in gs — in its own `gsave`).
//!
//!
//! **A ready mask** is held while someone holds its `Arc<SoftMask>` (R12): the entry is a weak
//! reference; the entries without a holder are removed before every new construction.

use crate::list::Strip;
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use ifpdf_blend::{
    Convert, D8, D16, Depth, Drawn, Layout, Mode, PageGroup, Rect, Rules, Stack, Work,
};
use ifpdf_color::{BufferConvert, GroupSpace, Target};
use ifpdf_content::{Clip, ColorSpace, GState, Group, Scope, SoftMask};
use ifpdf_model::Object;
use ifpdf_raster::{PixelRect, Runs};

use super::{Device, OpName};
use crate::Error;
use crate::live::Live;

/// The state of the page compositor.
/// Phase A's state of the compositor in a page record.
#[derive(Clone)]
pub(crate) struct StateA {
    work: Work,
    sealed: bool,
    image_drawn_close: u64,
}

impl StateA {
    /// The compositor's memory peak in phase A.
    pub(crate) fn peak(&self) -> u64 {
        self.work.peak
    }
}

/// What a form group with a forbidden `/CS` draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Forbidden {
    /// The group without its `/CS`: in the space of its parent.
    Ignore,
    /// The form is not drawn.
    Skip,
}

/// What an object the window cull leaves out is to the compositor's `op_seen`
/// ([`Device::cull_overprint`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CullOp {
    /// Nothing.
    Free,
    /// It sets it: an image in a rough render.
    Sets,
    /// It is culled only because `op_seen` is set: before that its draw decides.
    Needs,
}

pub(crate) struct Compose {
    /// The searches past the window made for the page's first paint and for the notes of the soft
    /// masks ([`Device::first_open`], [`Compose::may_search`]).
    searches: Cell<u32>,
    /// [`Device::compose_own_light`].
    own_light: Option<bool>,
    /// The buffer stack; `None` — before the event `Scope::Page` (it is built then).
    stack: Option<Blend>,
    /// The fill list: the stack is built by writing the commands to the bands.
    sink: Option<crate::list::Sink>,
    /// [`Device::sum_lost`].
    sum_lost: bool,
    /// The plate bit depth 16: the stack `D16`.
    sixteen: bool,
    /// The stack rules: the work — `Rules::ENGINE`, `Options::gs_mode` — `Rules::GS`.
    rules: Rules,
    //
    gs_mode: bool,
    /// The closes of an image group with `op` under a mask by a set of drawn channels not equal to
    /// all the channels of the layer (`Spent::image_drawn_close`).
    pub(crate) image_drawn_close: u64,
    pub(crate) work: Work,
    spots: usize,
    width: u32,
    height: u32,
    /// The space of the page buffer without a group: CMYK plates or an RGB or gray device
    /// ([`ifpdf_color::Converter::output_space`]).
    output: GroupSpace,
    /// The output of an RGB or gray device: the device channels and alpha; `None` — plates.
    ///
    device: Option<(u8, bool)>,
    /// gs does not turn its compositor on for the page (`Head::gs_raster` is false): the buffer is
    /// only that of an RGB or gray device, or the engine alone composes, on every device. The gs
    /// raster rules under the compositor (the 'transparent painting' of a path) do not act, the
    /// raster — as without the compositor.
    plain: bool,
    /// A glyph on the CMYK page buffer is the bitmap, as without the compositor: the gs CMYK
    /// composite class (`Options::glyph_bitmap_in_compositor`), or a page where gs does not turn
    /// its compositor on (`Head::gs_raster` is false).
    glyph_bitmap: bool,
    /// The 16-bit buffer is the screen input of a 1-bit gray device (`Options::screen`).
    ///
    screen: bool,
    /// cv → 8 bit of the top buffer: [`ifpdf_color::Converter::eight`] at the target of the top
    /// buffer (set by `Device::set_target`).
    eight: fn(u16) -> u8,
    /// The thresholds of `eight` ([`eight_thresholds`]) for the 8-bit linear rows built by
    /// runs: built by the first row that takes runs, cleared with `eight`.
    thresholds: Option<Box<[u32; 257]>>,
    /// The end of phase A of the fill list is passed ([`Compose::seal`]).
    sealed: bool,
    /// The space of each level of the stack: `Some` — the process colourants of the buffer, `None`
    /// — the mask's gray. The zero one — the page buffer.
    spaces: Vec<Option<GroupSpace>>,
    /// What each region entered opened, with its nesting level, — taken off at the exit. The record
    /// is put by every entry, also a skipped one (`Flow::Skip`): the interpreter calls its exit
    /// too.
    opens: Vec<(usize, Open)>,
    /// The nesting level of the regions (without the page): entries minus exits.
    level: usize,
    /// The `q` level (with the form regions).
    depth: usize,
    masks: Live<SoftMask, Built>,
    /// The masks used deeper than the level of their `gs`, by that level and their numbers, until
    /// it has closed ([`Compose::lower`]).
    deeper: BTreeSet<(usize, usize)>,
    /// The entries of `deeper` that [`Compose::lower`] looked at.
    #[cfg(test)]
    lowered: u64,
    /// An object with `op` was drawn on the page.
    op_seen: bool,
    /// A fill with a shading pattern in a shading group is running
    /// ([`Device::compose_shading_cut`]).
    pattern_group: bool,
    /// A fill with a shading pattern under a mask is running, at a mode not idempotent for shading
    /// ([`Device::compose_shading_cut`]).
    pattern_mask_cut: bool,
    /// The conversion of the page buffer into plates: the page group is not in the output profile,
    /// or the page is composed in a proof profile ([`Compose::set_proof`]).
    page_convert: Option<BufferConvert>,
    /// The gs complaints of the compositor (R13) and the kinds without a model — after the pass.
    pub(crate) repairs: Vec<String>,
    pub(crate) unmodeled: Vec<String>,
    /// The page group's `/CS` is not the space the page is composed in (an ICCBased one took its
    /// fallback): the page drops the `pdf.by_standard` note of kind C9.
    pub(crate) page_cs_dropped: bool,
    /// By the standard, gs differently (`pdf.by_standard`, the decision 2026-11-29).
    pub(crate) standard: Vec<String>,
    /// A group the standard forbids, ignored or not drawn (`pdf.content`).
    pub(crate) content: Vec<String>,
    /// A group the standard forbids, drawn as gs repairs it (`pdf.gs_repair`, never a
    /// refusal).
    pub(crate) repaired: Vec<String>,
    /// An error converting the buffer (the lcms link failed on the buffer data).
    convert_failed: bool,
    /// The image being drawn now (step 5): how each segment is applied.
    object: Option<Marking>,
    /// The state masks under which an image with its own `/SMask` was drawn: an object under the
    /// same mask after it — a `pdf.by_standard` record (gs differently). Each mask — once; it does
    /// not accumulate after the record.
    after_own: Live<SoftMask, ()>,
    /// `BT…ET` by region levels (§10): `ET` and a show belong to the record of their level, a
    /// nested stream (a Type 3 glyph, a form) does not touch another's group.
    texts: Vec<TextLevel>,
    /// The number of the current glyph (`next_glyph`).
    glyph: u64,
    /// The knockout groups of `d0` glyphs shown at `/TK false`: the region level of the glyph and
    /// the address of the show's mask holder (0: none at the show). The group composites at mask
    /// 1; each paint takes the mask of its own state.
    glyph_groups: Vec<(usize, usize)>,
    /// The object's colour in stack samples: 8 bit — cv ≫ 8, 16 bit — cv.
    ink: Vec<u8>,
    ink16: Vec<u16>,
    drawn: Vec<bool>,
    /// The set of drawn and OPM 1 of the last painting (the gs group `TK` at `ET`, error
    /// O8).
    last_drawn: Vec<bool>,
    /// An object left out of an exact window may have moved it ([`Device::last_open`]).
    last_unsure: std::cell::Cell<bool>,
    last_opm1: bool,
    wide: Vec<u16>,
    out: Vec<u16>,
}

//
//
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Alpha {
    d8: u8,
    d16: u16,
    /// A group's alpha is its shape ([`ifpdf_blend::Stack::alpha_is_shape`]).
    shape: bool,
}

/// Alpha 1.
const FULL: Alpha = Alpha {
    d8: 255,
    d16: 65535,
    shape: false,
};

impl Alpha {
    /// Alpha 1 at the stack's bit depth.
    fn full_at(self, sixteen: bool) -> bool {
        if sixteen {
            self.d16 == 65535
        } else {
            self.d8 == 255
        }
    }
}

/// The object's alpha (§3.2, §19.4).
fn object_alpha(opacity: f32, shape: f32) -> Alpha {
    Alpha {
        d8: ifpdf_blend::object_alpha(opacity, shape),
        d16: D16::object_alpha(opacity, shape),
        shape: false,
    }
}

/// The group's alpha (§3.2, §19.4: at 16 bit one formula with the object's alpha).
fn group_alpha(opacity: f32, shape: f32) -> Alpha {
    Alpha {
        d8: ifpdf_blend::group_alpha(opacity, shape),
        d16: D16::group_alpha(opacity, shape, &Rules::GS),
        shape: false,
    }
}

/// The group parameters at both bit depths ([`ifpdf_blend::Params`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Params {
    isolated: bool,
    knockout: bool,
    alpha: Alpha,
    mode: Mode,
}

/// The painting colour ([`ifpdf_blend::Ink`]): constant per object or per pixel, in stack samples.
#[derive(Clone, Copy)]
enum Paint<'a> {
    Const8(&'a [u8]),
    Const16(&'a [u16]),
    Row8(&'a [u8]),
    Row16(&'a [u16]),
}

/// An object to paint at both bit depths ([`ifpdf_blend::Source`]).
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    ink: Paint<'a>,
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    overprint: Option<Drawn<'a>>,
    /// The pixels are painted in part.
    part: Option<InPart>,
    /// The mark is one of an image or a stencil mask, whose spans and clip pieces phase A has
    /// charged: [`Blend::mark`] asks no price of it, for how recorded pieces join depends on the
    /// threads.
    image: bool,
}

/// How a pixel that an image paints in part keeps the further of what is there and what the paint
/// gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InPart {
    /// At the mark, towards the light or more ink ([`ifpdf_blend::Stack::mark_part`]).
    Mark { light: bool },
    /// The image has a group of its own: at its end ([`ifpdf_blend::Stack::pop_between`]).
    Group,
}

/// The ends of a scale an image reduced by its greatest tint goes to.
pub(crate) struct Towards {
    /// The planes, each with whether its least value counts.
    pub(crate) least: Vec<bool>,
    /// Towards the light: in a luminosity mask, unless its `/TR` falls.
    pub(crate) light: bool,
    /// In an alpha mask whose `/TR` falls a pixel is painted only if all of it is.
    pub(crate) whole: bool,
}

/// A ready soft mask of the stack's bit depth.
pub(crate) enum Mask {
    D8(ifpdf_blend::Mask<D8>),
    D16(ifpdf_blend::Mask<D16>),
    /// A mask in the fill list: a number in the band's mask table.
    List(ListMask),
}

/// A fill list mask: the release — a command to the bands before the next one.
pub(crate) struct ListMask {
    id: usize,
    released: Arc<Mutex<Vec<usize>>>,
}

impl Mask {
    pub(crate) fn release(self, work: &mut Work) {
        match self {
            Mask::D8(m) => m.release(work),
            Mask::D16(m) => m.release(work),
            Mask::List(m) => m
                .released
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(m.id),
        }
    }
}

/// The `/TR` table of a soft mask: 256 nodes (8 bit) or 257 (16 bit, §19.9).
#[derive(Clone)]
pub(crate) enum Transfer {
    D8(Box<[u8; 256]>),
    D16(Box<[u16; 257]>),
}

impl Transfer {
    /// It ends lower than it starts.
    fn falls(&self) -> bool {
        match self {
            Transfer::D8(t) => t.last() < t.first(),
            Transfer::D16(t) => t.last() < t.first(),
        }
    }
}

/// The plates of the page buffer.
pub(crate) enum Planes {
    U8(Vec<Vec<u8>>),
    U16(Vec<Vec<u16>>),
}

/// The stack of buffers of the page's bit depth: `Device::compose` — one type, the bit depth —
/// here; the branching — once per stack call (an object, a row), not per pixel.
enum Blend {
    D8(Stack<D8>),
    D16(Stack<D16>),
    /// Phase A of the fill list: the command record and the shadow of the stack structure.
    ///
    List(Recorder),
}

/// The bit depth of a mask or table is not that of the stack.
const DEPTH_MISMATCH: ifpdf_blend::Error =
    ifpdf_blend::Error::Order("mask bit depth is not as in the stack");

/// Bytes per pixel of the compositor's page buffer: `channels` channels (process colourants and
/// spot colourants) and alpha, a sample — `u16` at `sixteen` (the stack `D16`), otherwise `u8`. One
/// formula for the allocation ([`Blend::new`] checks the stack's memory against it) and for the
/// pass plan (`plan_rows`); the group levels — on top of it.
pub(crate) fn pixel_bytes(channels: usize, sixteen: bool) -> u64 {
    let sample = if sixteen {
        std::mem::size_of::<u16>()
    } else {
        std::mem::size_of::<u8>()
    };
    (channels as u64)
        .saturating_add(1)
        .saturating_mul(sample as u64)
}

/// Channels of the compositor page buffer without alpha: process channels of the page
/// group (`group`) when there is one, else of the output (`output`), plus `spots`
/// ([`spot_channels`]). One formula for the allocation ([`Blend::new`]) and the pass plan
/// (`plan_rows`).
pub(crate) fn page_channels(group: Option<usize>, output: usize, spots: usize) -> usize {
    group.unwrap_or(output).saturating_add(spots)
}

/// Spot channels of the compositor buffer: the output spots and, at 16 bits with free
/// places (`psdcmyk16`), one unnamed free-place channel. One formula for the compositor
/// of the device and the pass plan (`plan_rows`).
pub(crate) fn spot_channels(spots: usize, free: usize, sixteen: bool) -> usize {
    spots.saturating_add(usize::from(sixteen && free > 0))
}

impl Blend {
    fn new(
        sixteen: bool,
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        rules: Rules,
        work: &mut Work,
    ) -> Result<Blend, ifpdf_blend::Error> {
        // The page buffer — by [`pixel_bytes`]: the process channels — of the page group, if there
        // is one (as in the stack).
        let channels = page_channels(
            page_group.map(|g| usize::from(g.process)),
            usize::from(layout.process),
            layout.spots,
        );
        let before = work.memory;
        let blend = Blend::with_depth(sixteen, page, layout, page_group, rules, work)?;
        debug_assert_eq!(
            work.memory.saturating_sub(before),
            pixel_bytes(channels, sixteen).saturating_mul(page.area()),
            "compositor page buffer does not follow pixel_bytes"
        );
        Ok(blend)
    }

    fn with_depth(
        sixteen: bool,
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        rules: Rules,
        work: &mut Work,
    ) -> Result<Blend, ifpdf_blend::Error> {
        Ok(if sixteen {
            Blend::D16(Stack::<D16>::with_depth(
                page, layout, page_group, rules, work,
            )?)
        } else {
            Blend::D8(Stack::<D8>::with_depth(
                page, layout, page_group, rules, work,
            )?)
        })
    }

    /// The coverage of the top group's paintings on the whole page.
    fn set_cover(&mut self, cover: Rect) {
        match self {
            Blend::D8(s) => s.set_cover(cover),
            Blend::D16(s) => s.set_cover(cover),
            Blend::List(_) => {}
        }
    }

    /// The page's decision on the first event of the base buffer.
    fn set_base_by_mark(&mut self, by_mark: bool) {
        match self {
            Blend::D8(s) => s.set_base_by_mark(by_mark),
            Blend::D16(s) => s.set_base_by_mark(by_mark),
            Blend::List(_) => {}
        }
    }

    /// The first event of the base buffer: `None`, there was none yet.
    fn base_by_mark(&self) -> Option<bool> {
        match self {
            Blend::D8(s) => s.base_by_mark(),
            Blend::D16(s) => s.base_by_mark(),
            Blend::List(r) => r.base_by_mark,
        }
    }

    /// The first event of the base buffer is one that no row of this render shows.
    fn first_event(&mut self, by_mark: bool) {
        match self {
            Blend::List(r) => r.first_event(by_mark),
            _ => self.set_base_by_mark(by_mark),
        }
    }

    fn depth(&self) -> usize {
        match self {
            Blend::D8(s) => s.depth(),
            Blend::D16(s) => s.depth(),
            Blend::List(r) => r.levels.len().saturating_sub(1),
        }
    }

    fn top_layout(&self) -> Layout {
        match self {
            Blend::D8(s) => s.top_layout(),
            Blend::D16(s) => s.top_layout(),
            Blend::List(r) => r.levels.last().map_or(
                Layout {
                    process: 4,
                    spots: 0,
                },
                |l| l.layout,
            ),
        }
    }

    fn top_frame(&self) -> Rect {
        match self {
            Blend::D8(s) => s.top_frame(),
            Blend::D16(s) => s.top_frame(),
            Blend::List(r) => r.levels.last().map(|l| l.frame).unwrap_or_default(),
        }
    }

    fn top_knockout(&self) -> bool {
        match self {
            Blend::D8(s) => s.top_knockout(),
            Blend::D16(s) => s.top_knockout(),
            Blend::List(r) => r.levels.last().is_some_and(|l| l.knockout),
        }
    }

    /// The 'after a mask' state of the top level: in the object's graphics state `/SMask` is a
    /// dictionary.
    fn mask_state(&mut self, on: bool) {
        match self {
            Blend::D8(s) => s.mask_state(on),
            Blend::D16(s) => s.mask_state(on),
            Blend::List(r) => r.mask_state(on),
        }
    }

    /// Paint [x0, x1) of the row y; `ink8` — the work buffer of the colour reduction to 8 bit. On
    /// a stack a mark that is not an image's has the price of a row ([`Source::image`]).
    fn mark(
        &mut self,
        y: u32,
        x0: u32,
        x1: u32,
        src: &Source<'_>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        let part = src.part;
        let price = |work: &mut Work| match src.image {
            true => Ok(()),
            false => work.spend_row(0),
        };
        match self {
            Blend::D8(s) => {
                price(work)?;
                let ink = match src.ink {
                    Paint::Const8(v) => ifpdf_blend::Ink::Const(v),
                    Paint::Row8(v) => ifpdf_blend::Ink::Row(v),
                    Paint::Const16(_) | Paint::Row16(_) => return Err(DEPTH_MISMATCH),
                };
                let src = ifpdf_blend::Source::<D8> {
                    ink,
                    alpha: src.alpha.d8,
                    shape: src.shape.d8,
                    mode: src.mode,
                    overprint: src.overprint,
                };
                match part {
                    Some(InPart::Mark { light }) => s.mark_part(y, x0, x1, &src, light, work),
                    Some(InPart::Group) => s.mark_noted(y, x0, x1, &src, work),
                    None => s.mark(y, x0, x1, &src, work),
                }
            }
            Blend::D16(s) => {
                price(work)?;
                let ink = match src.ink {
                    Paint::Const16(v) => ifpdf_blend::Ink::Const(v),
                    Paint::Row16(v) => ifpdf_blend::Ink::Row(v),
                    Paint::Const8(_) | Paint::Row8(_) => return Err(DEPTH_MISMATCH),
                };
                let src = ifpdf_blend::Source::<D16> {
                    ink,
                    alpha: src.alpha.d16,
                    shape: src.shape.d16,
                    mode: src.mode,
                    overprint: src.overprint,
                };
                match part {
                    Some(InPart::Mark { light }) => s.mark_part(y, x0, x1, &src, light, work),
                    Some(InPart::Group) => s.mark_noted(y, x0, x1, &src, work),
                    None => s.mark(y, x0, x1, &src, work),
                }
            }
            Blend::List(r) => {
                r.mark(y, x0, x1, src);
                Ok(())
            }
        }
    }

    fn push_group(
        &mut self,
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => {
                let params = ifpdf_blend::Params {
                    isolated: p.isolated,
                    knockout: p.knockout,
                    alpha: p.alpha.d8,
                    mode: p.mode,
                };
                s.push_group(frame, params, layout, work)?;
                if p.alpha.shape {
                    s.alpha_is_shape();
                }
                Ok(())
            }
            Blend::D16(s) => {
                let params = ifpdf_blend::Params {
                    isolated: p.isolated,
                    knockout: p.knockout,
                    alpha: p.alpha.d16,
                    mode: p.mode,
                };
                s.push_group(frame, params, layout, work)?;
                if p.alpha.shape {
                    s.alpha_is_shape();
                }
                Ok(())
            }
            Blend::List(r) => r.push_group(frame, p, layout),
        }
    }

    /// Close the `TK` group (`co` — the set of drawn of the last painting, if there was `op` at the
    /// first show; the gs error O8).
    fn pop_text_group(
        &mut self,
        co: Option<Drawn<'_>>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.pop_text_group(co, work),
            Blend::D16(s) => s.pop_text_group(co, work),
            Blend::List(r) => r.pop(BlendCmd::PopText {
                co: co.map(|d| OwnDrawn::of(&d)),
            }),
        }
    }

    /// Open a nested Type 3 glyph group (the gs error O9) with alpha `alpha`.
    fn push_glyph_group(
        &mut self,
        frame: Rect,
        alpha: Alpha,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.push_glyph_group(frame, alpha.d8, work),
            Blend::D16(s) => s.push_glyph_group(frame, alpha.d16, work),
            Blend::List(r) => {
                let p = Params {
                    isolated: false,
                    knockout: false,
                    alpha,
                    mode: Mode::CompatibleOverprint,
                };
                r.push_group_cmd(frame, p, None, BlendCmd::PushGlyph { frame, alpha })
            }
        }
    }

    /// Close a nested Type 3 glyph group (the gs error O9).
    fn pop_glyph_group(
        &mut self,
        drawn: Drawn<'_>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.pop_glyph_group(drawn, work),
            Blend::D16(s) => s.pop_glyph_group(drawn, work),
            Blend::List(r) => r.pop(BlendCmd::PopGlyph {
                drawn: OwnDrawn::of(&drawn),
            }),
        }
    }

    fn push_mask(
        &mut self,
        frame: Rect,
        backdrop: Option<f32>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.push_mask(frame, backdrop, work),
            Blend::D16(s) => s.push_mask(frame, backdrop, work),
            Blend::List(r) => {
                r.push_mask(frame, backdrop);
                Ok(())
            }
        }
    }

    fn pop_mask(
        &mut self,
        alpha: bool,
        transfer: &Transfer,
        work: &mut Work,
    ) -> Result<Mask, ifpdf_blend::Error> {
        match (self, transfer) {
            (Blend::D8(s), Transfer::D8(t)) => Ok(Mask::D8(s.pop_mask(alpha, t, work)?)),
            (Blend::D16(s), Transfer::D16(t)) => Ok(Mask::D16(s.pop_mask(alpha, t, work)?)),
            (Blend::List(r), transfer) => r.pop_mask(alpha, transfer, work),
            _ => Err(DEPTH_MISMATCH),
        }
    }

    /// The identity `/TR` table of the stack's bit depth.
    fn identity(&self) -> Transfer {
        match self {
            Blend::D8(_) => Transfer::D8(Box::new(D8::identity())),
            Blend::D16(_) => Transfer::D16(Box::new(D16::identity())),
            Blend::List(r) if r.sixteen => Transfer::D16(Box::new(D16::identity())),
            Blend::List(_) => Transfer::D8(Box::new(D8::identity())),
        }
    }

    /// Close a group (`matte` — m₁₆ of `/Matte`, only for an image's own mask; the state mask —
    /// `own` false).
    #[allow(clippy::too_many_arguments)]
    fn pop_group(
        &mut self,
        mask: Option<&Mask>,
        own: bool,
        matte: Option<&[u16]>,
        through: Option<&mut Through<'_>>,
        (matte8, eight): (&mut Vec<u8>, fn(u16) -> u8),
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => {
                let mask = match mask {
                    Some(Mask::D8(m)) => Some(m),
                    Some(Mask::D16(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let matte = matte.map(|m| {
                    matte8.clear();
                    matte8.extend(m.iter().map(|&v| eight(v)));
                    matte8.as_slice()
                });
                let convert = through.map(|t| t as &mut dyn Convert<u8>);
                if own {
                    s.pop_group_matte(mask, matte, convert, work)
                } else {
                    s.pop_group(mask, convert, work)
                }
            }
            Blend::D16(s) => {
                let mask = match mask {
                    Some(Mask::D16(m)) => Some(m),
                    Some(Mask::D8(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let convert = through.map(|t| t as &mut dyn Convert<u16>);
                if own {
                    s.pop_group_matte(mask, matte, convert, work)
                } else {
                    s.pop_group(mask, convert, work)
                }
            }
            Blend::List(r) => {
                let cmd = BlendCmd::PopGroup {
                    mask: list_mask(mask)?,
                    own,
                    matte: matte.map(<[u16]>::to_vec),
                    convert: through.map(|t| t.link.clone()),
                    eight,
                };
                r.pop(cmd)
            }
        }
    }

    /// Close an image group with `op` under a mask ([`Stack::pop_image_group`]): the state mask —
    /// `state`, the own — `matte` (m₁₆); `drawn` — the set of drawn in the parent's channels,
    /// `gs_co` — the gs error O12 is in effect.
    #[allow(clippy::too_many_arguments)]
    fn pop_image_group(
        &mut self,
        mask: Option<&Mask>,
        state: bool,
        matte: Option<&[u16]>,
        through: Option<&mut Through<'_>>,
        (matte8, eight): (&mut Vec<u8>, fn(u16) -> u8),
        (drawn, gs_co): (&[bool], bool),
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        let drawn = Drawn {
            channels: drawn,
            opm1: false,
            flat: false,
        };
        match self {
            Blend::D8(s) => {
                let mask = match mask {
                    Some(Mask::D8(m)) => Some(m),
                    Some(Mask::D16(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let matte = matte.map(|m| {
                    matte8.clear();
                    matte8.extend(m.iter().map(|&v| eight(v)));
                    matte8.as_slice()
                });
                let convert = through.map(|t| t as &mut dyn Convert<u8>);
                s.pop_image_group(mask, matte, state, convert, drawn, gs_co, work)
            }
            Blend::D16(s) => {
                let mask = match mask {
                    Some(Mask::D16(m)) => Some(m),
                    Some(Mask::D8(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let convert = through.map(|t| t as &mut dyn Convert<u16>);
                s.pop_image_group(mask, matte, state, convert, drawn, gs_co, work)
            }
            Blend::List(r) => {
                let cmd = BlendCmd::PopImage {
                    mask: list_mask(mask)?,
                    state,
                    matte: matte.map(<[u16]>::to_vec),
                    convert: through.map(|t| t.link.clone()),
                    drawn: drawn.channels.to_vec(),
                    gs_co,
                    eight,
                };
                r.pop(cmd)
            }
        }
    }

    /// [`ifpdf_blend::Stack::pop_between`].
    fn pop_between(
        &mut self,
        ((mask, least), state, co, to): Between<'_>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        let drawn = co.as_ref().map(|(channels, gs_co)| {
            let drawn = Drawn {
                channels,
                opm1: false,
                flat: false,
            };
            (drawn, *gs_co)
        });
        match self {
            Blend::D8(s) => {
                fn depth(
                    mask: Option<&Mask>,
                ) -> Result<Option<&ifpdf_blend::Mask<D8>>, ifpdf_blend::Error> {
                    match mask {
                        Some(Mask::D8(m)) => Ok(Some(m)),
                        Some(_) => Err(DEPTH_MISMATCH),
                        None => Ok(None),
                    }
                }
                s.pop_between((depth(mask)?, depth(least)?), state, drawn, to, work)
            }
            Blend::D16(s) => {
                fn depth(
                    mask: Option<&Mask>,
                ) -> Result<Option<&ifpdf_blend::Mask<D16>>, ifpdf_blend::Error> {
                    match mask {
                        Some(Mask::D16(m)) => Ok(Some(m)),
                        Some(_) => Err(DEPTH_MISMATCH),
                        None => Ok(None),
                    }
                }
                s.pop_between((depth(mask)?, depth(least)?), state, drawn, to, work)
            }
            Blend::List(r) => {
                let masks = (list_mask(mask)?, list_mask(least)?);
                r.pop(BlendCmd::PopBetween {
                    masks,
                    state,
                    co,
                    to,
                })
            }
        }
    }

    /// Finish the page: plates or, at `device` (the channels of an RGB or gray device and
    /// alpha), the device output ([`Stack::finish_device`]).
    fn finish(
        self,
        through: Option<&mut Through<'_>>,
        device: Option<(u8, bool)>,
        work: &mut Work,
    ) -> Result<Planes, ifpdf_blend::Error> {
        match (self, device) {
            (Blend::D8(s), None) => Ok(Planes::U8(
                s.finish(through.map(|t| t as &mut dyn Convert<u8>), work)?,
            )),
            (Blend::D8(s), Some((to, alpha))) => Ok(Planes::U8(s.finish_device(
                to,
                through.map(|t| t as &mut dyn Convert<u8>),
                alpha,
                work,
            )?)),
            (Blend::D16(s), None) => Ok(Planes::U16(
                s.finish(through.map(|t| t as &mut dyn Convert<u16>), work)?,
            )),
            (Blend::D16(s), Some((to, alpha))) => Ok(Planes::U16(s.finish_device(
                to,
                through.map(|t| t as &mut dyn Convert<u16>),
                alpha,
                work,
            )?)),
            (Blend::List(mut r), device) => {
                if r.levels.len() != 1 {
                    return Err(ifpdf_blend::Error::Order("groups or masks are open"));
                }
                let convert = through.map(|t| t.link.clone());
                r.record(BlendCmd::Finish { convert, device }, 0);
                r.flush();
                Ok(if r.sixteen {
                    Planes::U16(Vec::new())
                } else {
                    Planes::U8(Vec::new())
                })
            }
        }
    }
}

/// A soft mask of the fill list by number (`None` — without a mask).
fn list_mask(mask: Option<&Mask>) -> Result<Option<usize>, ifpdf_blend::Error> {
    match mask {
        None => Ok(None),
        Some(Mask::List(m)) => Ok(Some(m.id)),
        Some(_) => Err(DEPTH_MISMATCH),
    }
}

/// The painting colour as owned (a fill list command).
#[derive(Clone, PartialEq)]
enum OwnPaint {
    Const8(Vec<u8>),
    Const16(Vec<u16>),
    Row8(Vec<u8>),
    Row16(Vec<u16>),
}

/// The set of drawn as owned ([`Drawn`]).
#[derive(Clone, PartialEq)]
pub(crate) struct OwnDrawn {
    channels: Vec<bool>,
    opm1: bool,
    flat: bool,
}

impl OwnDrawn {
    fn of(d: &Drawn<'_>) -> OwnDrawn {
        OwnDrawn {
            channels: d.channels.to_vec(),
            opm1: d.opm1,
            flat: d.flat,
        }
    }

    fn drawn(&self) -> Drawn<'_> {
        Drawn {
            channels: &self.channels,
            opm1: self.opm1,
            flat: self.flat,
        }
    }
}

/// An object to paint as owned ([`Source`]).
#[derive(Clone, PartialEq)]
pub(crate) struct OwnSource {
    ink: OwnPaint,
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    overprint: Option<OwnDrawn>,
    part: Option<InPart>,
    image: bool,
}

impl OwnSource {
    fn of(src: &Source<'_>) -> OwnSource {
        OwnSource {
            ink: match src.ink {
                Paint::Const8(v) => OwnPaint::Const8(v.to_vec()),
                Paint::Const16(v) => OwnPaint::Const16(v.to_vec()),
                Paint::Row8(v) => OwnPaint::Row8(v.to_vec()),
                Paint::Row16(v) => OwnPaint::Row16(v.to_vec()),
            },
            alpha: src.alpha,
            shape: src.shape,
            mode: src.mode,
            overprint: src.overprint.as_ref().map(OwnDrawn::of),
            part: src.part,
            image: src.image,
        }
    }

    /// The same object as `src` — a comparison without a copy (a list record: a copy — only for a
    /// new object).
    fn is(&self, src: &Source<'_>) -> bool {
        let ink = match (&self.ink, src.ink) {
            (OwnPaint::Const8(a), Paint::Const8(b)) | (OwnPaint::Row8(a), Paint::Row8(b)) => {
                a[..] == *b
            }
            (OwnPaint::Const16(a), Paint::Const16(b)) | (OwnPaint::Row16(a), Paint::Row16(b)) => {
                a[..] == *b
            }
            _ => false,
        };
        let overprint = match (&self.overprint, &src.overprint) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.channels[..] == *b.channels && a.opm1 == b.opm1 && a.flat == b.flat
            }
            _ => false,
        };
        ink && overprint
            && self.alpha == src.alpha
            && self.shape == src.shape
            && self.mode == src.mode
            && self.part == src.part
            && self.image == src.image
    }

    fn source(&self) -> Source<'_> {
        Source {
            ink: match &self.ink {
                OwnPaint::Const8(v) => Paint::Const8(v),
                OwnPaint::Const16(v) => Paint::Const16(v),
                OwnPaint::Row8(v) => Paint::Row8(v),
                OwnPaint::Row16(v) => Paint::Row16(v),
            },
            alpha: self.alpha,
            shape: self.shape,
            mode: self.mode,
            overprint: self.overprint.as_ref().map(OwnDrawn::drawn),
            part: self.part,
            image: self.image,
        }
    }

    fn bytes(&self) -> usize {
        match &self.ink {
            OwnPaint::Const8(v) | OwnPaint::Row8(v) => v.len(),
            OwnPaint::Const16(v) | OwnPaint::Row16(v) => v.len() * 2,
        }
    }

    /// The template of a run: `src` with an empty ink of its kind.
    fn template(src: &Source<'_>) -> OwnSource {
        let ink = match src.ink {
            Paint::Const8(_) => Paint::Const8(&[]),
            Paint::Const16(_) => Paint::Const16(&[]),
            Paint::Row8(_) => Paint::Row8(&[]),
            Paint::Row16(_) => Paint::Row16(&[]),
        };
        OwnSource::of(&Source { ink, ..*src })
    }

    /// `src` is this template's object apart from its ink values.
    fn fits(&self, src: &Source<'_>) -> bool {
        let ink = matches!(
            (&self.ink, src.ink),
            (OwnPaint::Const8(_), Paint::Const8(_))
                | (OwnPaint::Const16(_), Paint::Const16(_))
                | (OwnPaint::Row8(_), Paint::Row8(_))
                | (OwnPaint::Row16(_), Paint::Row16(_))
        );
        let overprint = match (&self.overprint, &src.overprint) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.channels[..] == *b.channels && a.opm1 == b.opm1 && a.flat == b.flat
            }
            _ => false,
        };
        ink && overprint
            && self.alpha == src.alpha
            && self.shape == src.shape
            && self.mode == src.mode
            && self.part == src.part
            && self.image == src.image
    }

    /// This template's object with the ink `ink`.
    fn with<'a>(&'a self, ink: Paint<'a>) -> Source<'a> {
        Source {
            ink,
            alpha: self.alpha,
            shape: self.shape,
            mode: self.mode,
            overprint: self.overprint.as_ref().map(OwnDrawn::drawn),
            part: self.part,
            image: self.image,
        }
    }

    /// The heap of its vectors at capacity.
    fn heap(&self) -> usize {
        let ink = match &self.ink {
            OwnPaint::Const8(v) | OwnPaint::Row8(v) => v.capacity(),
            OwnPaint::Const16(v) | OwnPaint::Row16(v) => v.capacity() * 2,
        };
        ink + self.overprint.as_ref().map_or(0, |o| o.channels.capacity())
    }

    /// The allocator's blocks of its vectors at capacity.
    fn heap_blocks(&self) -> u64 {
        let ink = match &self.ink {
            OwnPaint::Const8(v) | OwnPaint::Row8(v) => crate::kept::vec_block(v),
            OwnPaint::Const16(v) | OwnPaint::Row16(v) => crate::kept::vec_block(v),
        };
        ink + (self.overprint.as_ref()).map_or(0, |o| crate::kept::vec_block(&o.channels))
    }

    /// The allocator's blocks of a new shared object, its `Arc` included.
    fn blocks(&self) -> u64 {
        crate::kept::arc_block::<OwnSource>() + self.heap_blocks()
    }
}

/// The data bytes of a mark's ink, as [`OwnSource::bytes`] counts them.
fn ink_bytes(ink: &Paint<'_>) -> usize {
    match ink {
        Paint::Const8(v) | Paint::Row8(v) => v.len(),
        Paint::Const16(v) | Paint::Row16(v) => v.len() * 2,
    }
}

/// The `Const` inks of an image row command's entries in one buffer at the stack's bit depth.
enum EntryInk {
    D8(Box<[u8]>),
    D16(Box<[u16]>),
}

/// The objects of an image row command's palette entries: their inks in one buffer under one
/// template per distinct drawn set, as a [`MarkRun`] keeps a run's.
///
pub(crate) struct EntryInks {
    /// The draw's templates when the row was built ([`OwnSource::template`]), shared by its rows.
    templates: Box<[Arc<OwnSource>]>,
    /// The template of each entry; empty while the draw has one.
    of: Box<[u8]>,
    /// The ink values of an entry.
    width: usize,
    ink: EntryInk,
}

impl EntryInks {
    /// The object of entry `k`.
    pub(crate) fn source(&self, k: u32) -> Option<Source<'_>> {
        let k = k as usize;
        let template = match self.of.is_empty() {
            true => self.templates.first()?,
            false => self.templates.get(usize::from(*self.of.get(k)?))?,
        };
        let at = k.checked_mul(self.width)?;
        let end = at.checked_add(self.width)?;
        let ink = match &self.ink {
            EntryInk::D8(v) => Paint::Const8(v.get(at..end)?),
            EntryInk::D16(v) => Paint::Const16(v.get(at..end)?),
        };
        Some(template.with(ink))
    }

    /// The number of the template of entry `k`: entries of one number differ in their ink alone.
    fn template(&self, k: u32) -> Option<usize> {
        let t = match self.of.is_empty() {
            true => 0,
            false => usize::from(*self.of.get(k as usize)?),
        };
        (t < self.templates.len()).then_some(t)
    }

    /// The ink of entry `k` for `pixels` more pixels of `to`; `false`: the row has no such entry.
    fn append(&self, k: u32, pixels: u32, to: &mut JoinedInk) -> bool {
        fn repeat<S: Copy>(to: &mut Vec<S>, ink: Option<&[S]>, pixels: u32) -> bool {
            let Some(ink) = ink else {
                return false;
            };
            for _ in 0..pixels {
                to.extend_from_slice(ink);
            }
            true
        }
        let at = (k as usize).saturating_mul(self.width);
        let range = at..at.saturating_add(self.width);
        match &self.ink {
            EntryInk::D8(v) => repeat(&mut to.d8, v.get(range), pixels),
            EntryInk::D16(v) => repeat(&mut to.d16, v.get(range), pixels),
        }
    }

    /// The object of template `t` with the ink per pixel of `from`.
    fn joined<'a>(&'a self, t: usize, from: &'a JoinedInk) -> Option<Source<'a>> {
        let ink = match &self.ink {
            EntryInk::D8(_) => Paint::Row8(&from.d8),
            EntryInk::D16(_) => Paint::Row16(&from.d16),
        };
        Some(self.templates.get(t)?.with(ink))
    }

    /// Of a row whose entries are the draw's.
    pub(crate) fn none() -> EntryInks {
        EntryInks {
            templates: Box::new([]),
            of: Box::new([]),
            width: 0,
            ink: EntryInk::D8(Box::new([])),
        }
    }

    /// Its heap: the buffers and the template pointers (a template's own heap is counted once, by
    /// the row that made it: [`EntryBuilder::take`]).
    fn heap(&self) -> usize {
        let ink = match &self.ink {
            EntryInk::D8(v) => v.len(),
            EntryInk::D16(v) => v.len() * 2,
        };
        ink + self.of.len() + self.templates.len() * std::mem::size_of::<usize>()
    }

    /// The allocator's blocks of its buffers and template pointers.
    pub(crate) fn blocks(&self) -> u64 {
        let ink = match &self.ink {
            EntryInk::D8(v) => crate::kept::block_of::<u8>(v.len()),
            EntryInk::D16(v) => crate::kept::block_of::<u16>(v.len()),
        };
        ink + crate::kept::block_of::<u8>(self.of.len())
            + crate::kept::block_of::<Arc<OwnSource>>(self.templates.len())
    }
}

/// The most pixels of a mark with an ink per pixel that [`Joined`] makes.
pub(crate) const JOINED_PIXELS: u32 = 1024;

/// The length from which a piece of an image row, or a flat run of them, is a mark of its own
/// beside another entry: below it one mark with an ink per pixel costs less than a mark per
/// piece. It changes the speed only.
pub(crate) const JOINED_PIECE: u32 = 8;

/// The ink per pixel of the run [`Joined`] has open: at most [`JOINED_PIXELS`] pixels by the
/// channels of the buffer by the bytes of a sample (128 KiB at 64 channels and 16 bits). It is not
/// charged to `limits.memory`, as the stack's scratch is not: a band keeps it for one window of
/// commands ([`Replay::release_joined`]), so at most one is alive per thread that repeats windows.
#[derive(Default)]
pub(crate) struct JoinedInk {
    d8: Vec<u8>,
    d16: Vec<u16>,
}

/// The pieces of an image row command joined into marks. A piece joins the open run where one mark
/// gives what the marks of the pieces give: on the same device row, right after the run's last
/// pixel, with the same object but for the ink (one template), the ink as wide as the top buffer's
/// pixel ([`ifpdf_blend::Ink::Row`] steps by the buffer's channels). Nothing else changes inside a
/// command: groups and masks open and close by commands of their own.
///
pub(crate) struct Joined<'a> {
    inks: &'a EntryInks,
    /// The ink is as wide as the top buffer's pixel; otherwise every piece is a mark.
    full: bool,
    ink: &'a mut JoinedInk,
    run: Option<JoinedRun>,
}

/// The open run of [`Joined`].
struct JoinedRun {
    y: u32,
    x: (u32, u32),
    /// The entry of its first piece: of all of them while the run is flat.
    entry: u32,
    template: usize,
    /// One ink for all pixels: a `Const` mark, and nothing in [`JoinedInk`] yet.
    flat: bool,
}

impl<'a> Joined<'a> {
    /// The walk of one command over a top buffer of `channels` channels.
    pub(crate) fn new(inks: &'a EntryInks, channels: usize, ink: &'a mut JoinedInk) -> Joined<'a> {
        Joined {
            full: inks.width == channels,
            inks,
            ink,
            run: None,
        }
    }

    /// The next piece: the pixels `[a, b)` of the device row `y` with entry `k`.
    pub(crate) fn piece(
        &mut self,
        y: u32,
        (a, b): (u32, u32),
        k: u32,
        mark: &mut impl FnMut(u32, (u32, u32), &Source<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(template) = self.inks.template(k) else {
            return Ok(());
        };
        if let Some(run) = self.run.as_mut()
            && self.full
            && run.y == y
            && run.x.1 == a
            && run.template == template
        {
            if run.flat && run.entry == k {
                run.x.1 = b;
                return Ok(());
            }
            let (len, more) = (run.x.1 - run.x.0, b.saturating_sub(a));
            if more < JOINED_PIECE
                && (!run.flat || len < JOINED_PIECE)
                && len.saturating_add(more) <= JOINED_PIXELS
            {
                let started = !run.flat || {
                    self.ink.start(self.inks);
                    self.inks.append(run.entry, len, self.ink)
                };
                if started && self.inks.append(k, more, self.ink) {
                    run.flat = false;
                    run.x.1 = b;
                    return Ok(());
                }
            }
        }
        self.end(mark)?;
        self.run = Some(JoinedRun {
            y,
            x: (a, b),
            entry: k,
            template,
            flat: true,
        });
        Ok(())
    }

    /// The open run marked: after the last piece, and where a piece does not join.
    pub(crate) fn end(
        &mut self,
        mark: &mut impl FnMut(u32, (u32, u32), &Source<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(run) = self.run.take() else {
            return Ok(());
        };
        let src = match run.flat {
            true => self.inks.source(run.entry),
            false => self.inks.joined(run.template, self.ink),
        };
        src.map_or(Ok(()), |src| mark(run.y, run.x, &src))
    }
}

impl JoinedInk {
    /// Empty, with the room of the longest run of `inks` (it never grows).
    fn start(&mut self, inks: &EntryInks) {
        let values = (JOINED_PIXELS as usize).saturating_mul(inks.width);
        self.d8.clear();
        self.d16.clear();
        match &inks.ink {
            EntryInk::D8(_) => self.d8.reserve_exact(values),
            EntryInk::D16(_) => self.d16.reserve_exact(values),
        }
    }
}

/// The builder of a draw's [`EntryInks`], row by row: the templates of the draw and the row being
/// built.
pub(crate) struct EntryBuilder {
    templates: Vec<Arc<OwnSource>>,
    /// The templates it makes at most.
    most: usize,
    /// The template of the last entry (a row's entries mostly share one).
    last: usize,
    /// The heap of the templates made since the last row taken.
    fresh: usize,
    /// Their allocator's blocks.
    fresh_blocks: u64,
    of: Vec<u8>,
    ink8: Vec<u8>,
    ink16: Vec<u16>,
    /// The row's ink width and bit depth (`true`: 16), from its first entry.
    width: Option<(usize, bool)>,
    entries: u32,
}

impl Default for EntryBuilder {
    fn default() -> EntryBuilder {
        EntryBuilder::new(256)
    }
}

impl EntryBuilder {
    /// A builder of `most` templates, 256 at most (a template's number is a byte).
    fn new(most: usize) -> EntryBuilder {
        EntryBuilder {
            templates: Vec::new(),
            most,
            last: 0,
            fresh: 0,
            fresh_blocks: 0,
            of: Vec::new(),
            ink8: Vec::new(),
            ink16: Vec::new(),
            width: None,
            entries: 0,
        }
    }

    /// The template of `src` among the draw's, made where it is new; `None` past [`Self::most`].
    fn template(&mut self, src: &Source<'_>) -> Option<usize> {
        let t = match self.templates.get(self.last) {
            Some(t) if t.fits(src) => self.last,
            _ => match self.templates.iter().position(|t| t.fits(src)) {
                Some(t) => t,
                None if self.templates.len() < self.most => {
                    let template = OwnSource::template(src);
                    self.fresh += std::mem::size_of::<OwnSource>()
                        + 2 * std::mem::size_of::<usize>()
                        + template.heap();
                    self.fresh_blocks += template.blocks();
                    self.templates.push(Arc::new(template));
                    self.templates.len() - 1
                }
                None => return None,
            },
        };
        self.last = t;
        Some(t)
    }

    /// `src` as the row's next entry: its number; `None` — the row cannot keep it (another ink
    /// width or depth than the row's first entry, or past the templates of the builder).
    fn push(&mut self, src: &Source<'_>) -> Option<u32> {
        let (sixteen, values) = match src.ink {
            Paint::Const8(v) => (false, v.len()),
            Paint::Const16(v) => (true, v.len()),
            Paint::Row8(_) | Paint::Row16(_) => return None,
        };
        if *self.width.get_or_insert((values, sixteen)) != (values, sixteen) {
            return None;
        }
        let t = self.template(src)?;
        if self.templates.len() > 1 {
            self.of.resize(self.entries as usize, 0);
            self.of.push(u8::try_from(t).ok()?);
        }
        match src.ink {
            Paint::Const8(v) => self.ink8.extend_from_slice(v),
            Paint::Const16(v) => self.ink16.extend_from_slice(v),
            Paint::Row8(_) | Paint::Row16(_) => {}
        }
        self.entries += 1;
        Some(self.entries - 1)
    }

    /// The row built, and its bytes: its buffers, its template pointers and the templates it made;
    /// and the allocator's blocks of the templates it made.
    pub(crate) fn take(&mut self) -> (EntryInks, usize, u64) {
        let (width, sixteen) = self.width.unwrap_or((0, false));
        let ink = match sixteen {
            false => EntryInk::D8(crate::kept::boxed(std::mem::take(&mut self.ink8))),
            true => EntryInk::D16(crate::kept::boxed(std::mem::take(&mut self.ink16))),
        };
        let inks = EntryInks {
            templates: self.templates.clone().into_boxed_slice(),
            of: crate::kept::boxed(std::mem::take(&mut self.of)),
            width,
            ink,
        };
        let bytes = inks.heap() + std::mem::take(&mut self.fresh);
        let fresh = std::mem::take(&mut self.fresh_blocks);
        self.abandon();
        (inks, bytes, fresh)
    }

    /// The heap of the entries pushed, as [`EntryBuilder::share`] copies them.
    pub(crate) fn heap(&self) -> usize {
        let ink = self.ink8.len() + self.ink16.len() * 2;
        ink + self.of.len() + self.templates.len() * std::mem::size_of::<usize>()
    }

    /// A copy of the entries pushed so far, for the rows of the draw to share; the bytes and
    /// the allocator's blocks of the templates made since the last copy.
    pub(crate) fn share(&mut self) -> (EntryInks, usize, u64) {
        let (width, sixteen) = self.width.unwrap_or((0, false));
        let inks = EntryInks {
            templates: self.templates.as_slice().into(),
            of: self.of.as_slice().into(),
            width,
            ink: match sixteen {
                false => EntryInk::D8(self.ink8.as_slice().into()),
                true => EntryInk::D16(self.ink16.as_slice().into()),
            },
        };
        let fresh = std::mem::take(&mut self.fresh);
        (inks, fresh, std::mem::take(&mut self.fresh_blocks))
    }

    /// The entries pushed since the last row was taken or dropped.
    pub(crate) fn entries(&self) -> u32 {
        self.entries
    }

    /// The entries pushed after the first `entries` dropped: a row that does not fit the block of
    /// rows being built.
    pub(crate) fn cut(&mut self, entries: u32) {
        let count = entries as usize;
        let values = count.saturating_mul(self.width.map_or(0, |(width, _)| width));
        self.of.truncate(count);
        self.ink8.truncate(values);
        self.ink16.truncate(values);
        self.entries = self.entries.min(entries);
    }

    /// A copy of the entries pushed so far as rows built apart, for [`EntryBuilder::adopt`]; the
    /// buffers stay for the next rows.
    pub(crate) fn apart(&mut self) -> RowInks {
        let (inks, ..) = self.share();
        RowInks {
            inks,
            entries: self.entries,
        }
    }

    /// The row being built dropped (its templates stay with the draw).
    pub(crate) fn abandon(&mut self) {
        self.of.clear();
        self.ink8.clear();
        self.ink16.clear();
        self.width = None;
        self.entries = 0;
    }

    /// `row`, built apart, as the row being built, its template counted as the draw's where it is
    /// the first: `true` where this builder would have made the same of its entries. `false`: the
    /// draw has another template, and the row is to be built here.
    pub(crate) fn adopt(&mut self, row: RowInks) -> bool {
        let RowInks { inks, entries } = row;
        let [template] = &inks.templates[..] else {
            return false;
        };
        let src = template.source();
        let shared = match &self.templates[..] {
            [] => true,
            [own] => own.fits(&src),
            _ => false,
        };
        if !shared || self.template(&src).is_none() {
            return false;
        }
        let sixteen = matches!(inks.ink, EntryInk::D16(_));
        self.width = Some((inks.width, sixteen));
        match inks.ink {
            EntryInk::D8(v) => self.ink8 = v.into_vec(),
            EntryInk::D16(v) => self.ink16 = v.into_vec(),
        }
        self.entries = entries;
        true
    }
}

/// The inks of a row built apart from its draw's builder, on a worker: its entries share one
/// template. [`EntryBuilder::adopt`] makes them the draw's.
pub(crate) struct RowInks {
    inks: EntryInks,
    entries: u32,
}

/// What makes the object of an image row's palette entry besides the entry's colour: the started
/// object, the bit depth, the screen input and the top level's channels. It is the same over a
/// draw, so a worker builds rows from a copy.
#[derive(Clone, Copy)]
pub(crate) struct EntryForm {
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    /// [`Marking::overprint`].
    overprint: Option<bool>,
    /// [`Marking::screen`] on the screen input.
    screen: Option<ScreenValue>,
    /// [`Compose::sixteen`] and [`Compose::eight`].
    depth: (bool, fn(u16) -> u8),
    layout: Layout,
    /// [`Compose::in_mask`]: the ink has no spot colourants.
    in_mask: bool,
}

/// An entry of a row's inks from its colour and drawn planes, as [`Device::compose_entry`] gives it.
pub(crate) type MakeEntry<'a> = dyn FnMut(&[u16], &[bool]) -> Option<Option<u32>> + 'a;

/// The buffers of [`EntryForm::entry`]: the drawn set and the ink at both bit depths.
pub(crate) type EntryScratch<'a> = (&'a mut Vec<bool>, &'a mut Vec<u8>, &'a mut Vec<u16>);

impl EntryForm {
    /// The process and spot channels of an entry's ink.
    fn channels(&self) -> (usize, usize) {
        let spots = if self.in_mask { 0 } else { self.layout.spots };
        (usize::from(self.layout.process), spots)
    }

    /// The object of the colour `values` with the drawn planes `drawn` into the row `inks` builds;
    /// the results are those of [`Device::compose_entry`].
    pub(crate) fn entry(
        &self,
        values: &[u16],
        drawn: &[bool],
        (set, ink, ink16): EntryScratch<'_>,
        inks: &mut EntryBuilder,
    ) -> Option<Option<u32>> {
        let (process, spots) = self.channels();
        if self.overprint.is_some() && !drawn_set(set, process, self.layout.spots, drawn) {
            return Some(None);
        }
        plane_ink(
            self.depth,
            self.screen,
            (&mut *ink, &mut *ink16),
            values,
            (process, spots),
        );
        let src = Source {
            ink: const_paint(self.depth.0, ink, ink16),
            alpha: self.alpha,
            shape: self.shape,
            mode: self.mode,
            overprint: self.overprint.map(|opm1| Drawn {
                channels: set,
                opm1,
                flat: false,
            }),
            part: None,
            image: true,
        };
        inks.push(&src).map(Some)
    }

    /// The most bytes of a row of `entries` entries built apart: its inks and its template.
    pub(crate) fn row_bytes(&self, entries: u64) -> u64 {
        let (process, spots) = self.channels();
        let ink = (process + spots) as u64 * if self.depth.0 { 2 } else { 1 };
        let template = std::mem::size_of::<OwnSource>()
            + 4 * std::mem::size_of::<usize>()
            + usize::from(self.layout.process)
            + self.layout.spots;
        entries.saturating_mul(ink).saturating_add(template as u64)
    }

    /// A builder of entries that share one template, with room for `entries` of them.
    pub(crate) fn builder(&self, entries: usize) -> EntryBuilder {
        let (process, spots) = self.channels();
        let mut inks = EntryBuilder::new(1);
        let values = entries.saturating_mul(process + spots);
        match self.depth.0 {
            false => inks.ink8.reserve_exact(values),
            true => inks.ink16.reserve_exact(values),
        }
        inks
    }

    /// A row of `entries` entries at most built apart: `fill` gives each entry's colour and drawn
    /// planes to the function it is handed. `None` where `fill` gives up or the entries do not
    /// share one template.
    pub(crate) fn row<T>(
        &self,
        entries: usize,
        fill: impl FnOnce(&mut MakeEntry<'_>) -> Option<T>,
    ) -> Option<(T, RowInks)> {
        // Reserved to `row_bytes`: they never grow.
        let mut inks = self.builder(entries);
        let (mut set, mut ink, mut ink16) = (Vec::new(), Vec::new(), Vec::new());
        let made = fill(&mut |values, drawn| {
            let scratch = (&mut set, &mut ink, &mut ink16);
            self.entry(values, drawn, scratch, &mut inks)
        })?;
        let entries = inks.entries;
        let (inks, ..) = inks.take();
        Some((made, RowInks { inks, entries }))
    }
}

/// A run's part to a band: the part, its row, its span and its object; `false` stops the
/// run.
pub(crate) type RunPart<'f> = dyn FnMut(usize, u32, (u32, u32), &Source<'_>) -> bool + 'f;

/// The `Const` values of a mark run at the stack's bit depth.
pub(crate) enum MarkStrip {
    D8(crate::list::Strip<u8>),
    D16(crate::list::Strip<u16>),
}

/// Marks of one template whose `Const` inks differ, contiguous on a row and repeated on the rows
/// below. The template is the first mark's object, shared as a `Mark`'s is: a run that closes with
/// one part is stored as that `Mark`.
pub(crate) struct MarkRun {
    template: Arc<OwnSource>,
    strip: MarkStrip,
}

impl MarkRun {
    /// A run of one part as its `Mark`, with the template's object when its ink is the part's.
    fn single(&self) -> Option<BlendCmd> {
        let mut mark = None;
        let template = &self.template;
        let own = |ink: OwnPaint| match template.ink == ink {
            true => Arc::clone(template),
            false => Arc::new(OwnSource {
                ink,
                ..(**template).clone()
            }),
        };
        let all = (i64::MIN, i64::MAX);
        match &self.strip {
            MarkStrip::D8(strip) if strip.parts() == 1 => strip.each(0..1, all, |_, y, x, v| {
                let src = own(OwnPaint::Const8(v.to_vec()));
                mark = Some((y, x, src));
                false
            }),
            MarkStrip::D16(strip) if strip.parts() == 1 => strip.each(0..1, all, |_, y, x, v| {
                let src = own(OwnPaint::Const16(v.to_vec()));
                mark = Some((y, x, src));
                false
            }),
            _ => {}
        }
        let (y, x, src) = mark?;
        Some(BlendCmd::Mark {
            y: u32::try_from(y).ok()?,
            x,
            src,
        })
    }
}

/// Marks of one template with a `Row` ink, each on the row below the previous one. Per part:
/// x0, x1, the slice's length and its samples coded as runs of equal pixels, or raw.
///
pub(crate) struct MarkRows {
    template: OwnSource,
    y: u32,
    rows: u32,
    data: Vec<u8>,
}

/// A sample of a `Row` ink in [`MarkRows`] coding.
trait Sample: Copy + PartialEq {
    const BYTES: usize;
    fn paint(row: &[Self]) -> Paint<'_>;
    fn put(self, out: &mut Vec<u8>);
    fn get(data: &[u8], at: usize) -> Option<Self>;
}

impl Sample for u8 {
    const BYTES: usize = 1;
    fn paint(row: &[u8]) -> Paint<'_> {
        Paint::Row8(row)
    }
    fn put(self, out: &mut Vec<u8>) {
        out.push(self);
    }
    fn get(data: &[u8], at: usize) -> Option<u8> {
        data.get(at).copied()
    }
}

impl Sample for u16 {
    const BYTES: usize = 2;
    fn paint(row: &[u16]) -> Paint<'_> {
        Paint::Row16(row)
    }
    fn put(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
    fn get(data: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]))
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(data: &[u8], at: &mut usize) -> u64 {
    let (mut v, mut shift) = (0u64, 0u32);
    while let Some(&b) = data.get(*at) {
        *at += 1;
        if shift < 64 {
            v |= u64::from(b & 0x7f) << shift;
        }
        shift += 7;
        if b & 0x80 == 0 {
            break;
        }
    }
    v
}

/// A row of [`MarkRows`]: x0, x1, the length in samples, then the coded size and the runs
/// (count, pixel) of a pixel of `len / (x1 − x0)` samples, or 0 and the raw samples when the
/// coding is not smaller.
fn encode_row<T: Sample>(data: &mut Vec<u8>, x: (u32, u32), row: &[T]) {
    put_varint(data, u64::from(x.0));
    put_varint(data, u64::from(x.1));
    put_varint(data, row.len() as u64);
    let raw = row.len() * T::BYTES;
    let width = x.1.saturating_sub(x.0) as usize;
    let pixel = if width > 0 && row.len().is_multiple_of(width) {
        row.len() / width
    } else {
        0
    };
    // The coding goes after the header, and its size before it once it is smaller than raw.
    let mark = data.len();
    if pixel > 0 {
        let mut i = 0;
        while i < row.len() && data.len() - mark < raw {
            let Some(px) = row.get(i..i + pixel) else {
                break;
            };
            let mut count = 1;
            while row.get(i + count * pixel..i + (count + 1) * pixel) == Some(px) {
                count += 1;
            }
            put_varint(data, count as u64);
            for &v in px {
                v.put(data);
            }
            i += count * pixel;
        }
    }
    let coded = data.len() - mark;
    if pixel > 0 && coded < raw {
        let mut size = Vec::with_capacity(10);
        put_varint(&mut size, coded as u64);
        data.splice(mark..mark, size);
    } else {
        data.truncate(mark);
        put_varint(data, 0);
        for &v in row {
            v.put(data);
        }
    }
}

/// The header of the row at `at`: x0, x1, the length in samples and the coded payload's bytes
/// (0: raw); `at` past the header.
fn row_head(data: &[u8], at: &mut usize) -> ((u32, u32), usize, usize) {
    let x0 = get_varint(data, at) as u32;
    let x1 = get_varint(data, at) as u32;
    let len = get_varint(data, at) as usize;
    let coded = get_varint(data, at) as usize;
    ((x0, x1), len, coded)
}

/// The payload bytes of a row by its header.
fn row_size<T: Sample>(len: usize, coded: usize) -> usize {
    if coded == 0 { len * T::BYTES } else { coded }
}

/// The samples of a row whose payload starts at `at`, into `out`.
fn decode_row<T: Sample>(
    data: &[u8],
    at: usize,
    (x, len, coded): ((u32, u32), usize, usize),
    out: &mut Vec<T>,
) {
    out.clear();
    if coded == 0 {
        for k in 0..len {
            let Some(v) = T::get(data, at + k * T::BYTES) else {
                return;
            };
            out.push(v);
        }
        return;
    }
    let pixel = len / (x.1.saturating_sub(x.0) as usize).max(1);
    let mut i = at;
    while out.len() < len {
        let count = get_varint(data, &mut i) as usize;
        if count == 0 || pixel == 0 {
            return;
        }
        let start = i;
        i += pixel * T::BYTES;
        for _ in 0..count {
            for c in 0..pixel {
                let Some(v) = T::get(data, start + c * T::BYTES) else {
                    return;
                };
                out.push(v);
            }
        }
    }
}

/// An action of the compositor stack in the fill list: the same as a [`Blend`] call in a
/// one-band render; a band repeats it on its own stack ([`Replay`]).
pub(crate) enum BlendCmd {
    Start {
        layout: Layout,
        page_group: Option<PageGroup>,
    },
    /// The page's decision on the first event of the base buffer (R4).
    BaseByMark(bool),
    MaskState(bool),
    /// The segments of a set: the rows of the page, in a band — its rows.
    Runs {
        runs: Runs,
        src: Arc<OwnSource>,
    },
    Mark {
        y: u32,
        x: (u32, u32),
        src: Arc<OwnSource>,
    },
    PushGroup {
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
    },
    PushGlyph {
        frame: Rect,
        alpha: Alpha,
    },
    PopText {
        co: Option<OwnDrawn>,
    },
    PopGlyph {
        drawn: OwnDrawn,
    },
    PushMask {
        frame: Rect,
        backdrop: Option<f32>,
    },
    PopMask {
        alpha: bool,
        transfer: Transfer,
        id: usize,
    },
    PopGroup {
        mask: Option<usize>,
        own: bool,
        matte: Option<Vec<u16>>,
        convert: Option<BufferConvert>,
        /// cv → 8 bit of `matte` ([`Compose::eight`]).
        eight: fn(u16) -> u8,
    },
    PopImage {
        mask: Option<usize>,
        state: bool,
        matte: Option<Vec<u16>>,
        convert: Option<BufferConvert>,
        drawn: Vec<bool>,
        gs_co: bool,
        /// cv → 8 bit of `matte` ([`Compose::eight`]).
        eight: fn(u16) -> u8,
    },
    /// [`ifpdf_blend::Stack::pop_between`]: the greatest and the least mask, `state`, `co`,
    /// `(light, beneath)`.
    PopBetween {
        masks: (Option<usize>, Option<usize>),
        state: bool,
        co: Option<(Vec<bool>, bool)>,
        to: (bool, bool),
    },
    /// The mask is no longer needed.
    Release(usize),
    /// Marks recorded as a run: its parts are `Mark` calls.
    Marks(Box<MarkRun>),
    Rows(Box<MarkRows>),
    /// A fill with a tiling pattern.
    Tiles(Arc<Tiles>),
    /// An image row under the compositor: its marks, by device row then x.
    ImageRow(Box<crate::image::ImageRow>),
    /// The coverage of the top group's paintings on the whole page ([`Stack::set_cover`]).
    Cover(Rect),
    Finish {
        convert: Option<BufferConvert>,
        /// The output of an RGB or gray device ([`Blend::finish`]).
        device: Option<(u8, bool)>,
    },
}

impl BlendCmd {
    /// A run from its first mark, `shared` its object for a `Const` ink; `None` for a row past
    /// `i32`.
    fn run(y: u32, x: (u32, u32), src: &Source<'_>, shared: Arc<OwnSource>) -> Option<BlendCmd> {
        let template = OwnSource::template(src);
        let strip = |strip| {
            BlendCmd::Marks(Box::new(MarkRun {
                template: shared,
                strip,
            }))
        };
        Some(match src.ink {
            Paint::Const8(v) => strip(MarkStrip::D8(Strip::new(i32::try_from(y).ok()?, x, v))),
            Paint::Const16(v) => strip(MarkStrip::D16(Strip::new(i32::try_from(y).ok()?, x, v))),
            Paint::Row8(v) => {
                let mut data = Vec::new();
                encode_row(&mut data, x, v);
                BlendCmd::Rows(Box::new(MarkRows {
                    template,
                    y,
                    rows: 1,
                    data,
                }))
            }
            Paint::Row16(v) => {
                let mut data = Vec::new();
                encode_row(&mut data, x, v);
                BlendCmd::Rows(Box::new(MarkRows {
                    template,
                    y,
                    rows: 1,
                    data,
                }))
            }
        })
    }

    /// The mark as the next part of this run; `false`: it does not fit.
    fn feed(&mut self, y: u32, x: (u32, u32), src: &Source<'_>) -> bool {
        match self {
            BlendCmd::Marks(run) => {
                let Ok(y) = i32::try_from(y) else {
                    return false;
                };
                run.template.fits(src)
                    && match (&mut run.strip, src.ink) {
                        (MarkStrip::D8(strip), Paint::Const8(v)) => strip.feed(y, x, v),
                        (MarkStrip::D16(strip), Paint::Const16(v)) => strip.feed(y, x, v),
                        _ => false,
                    }
            }
            BlendCmd::Rows(run) => {
                if !run.template.fits(src)
                    || u64::from(y) != u64::from(run.y) + u64::from(run.rows)
                    || run.rows == u32::MAX
                {
                    return false;
                }
                match src.ink {
                    Paint::Row8(v) => encode_row(&mut run.data, x, v),
                    Paint::Row16(v) => encode_row(&mut run.data, x, v),
                    _ => return false,
                }
                run.rows += 1;
                true
            }
            _ => false,
        }
    }

    /// The provisional parts of an open mark run as a run of their own.
    pub(crate) fn split(&mut self) -> Option<BlendCmd> {
        let BlendCmd::Marks(run) = self else {
            return None;
        };
        let strip = match &mut run.strip {
            MarkStrip::D8(strip) => MarkStrip::D8(strip.split()?),
            MarkStrip::D16(strip) => MarkStrip::D16(strip.split()?),
        };
        Some(BlendCmd::Marks(Box::new(MarkRun {
            template: Arc::clone(&run.template),
            strip,
        })))
    }

    /// A closed run's vectors shrunk to their length; a mark run of one part becomes its `Mark`.
    pub(crate) fn shrink(&mut self) {
        if let BlendCmd::Marks(run) = self
            && let Some(mark) = run.single()
        {
            *self = mark;
            return;
        }
        match self {
            BlendCmd::Marks(run) => match &mut run.strip {
                MarkStrip::D8(strip) => strip.shrink(),
                MarkStrip::D16(strip) => strip.shrink(),
            },
            BlendCmd::Rows(run) => crate::kept::fit(&mut run.data),
            _ => {}
        }
    }

    /// The heap a run owns at capacity, its box included; 0 for any other command.
    pub(crate) fn heap(&self) -> usize {
        match self {
            BlendCmd::Marks(run) => {
                let strip = match &run.strip {
                    MarkStrip::D8(strip) => strip.heap(),
                    MarkStrip::D16(strip) => strip.heap(),
                };
                std::mem::size_of::<MarkRun>() + strip
            }
            BlendCmd::Mark { src, .. } => src.bytes(),
            BlendCmd::Rows(run) => {
                std::mem::size_of::<MarkRows>() + run.template.heap() + run.data.capacity()
            }
            _ => 0,
        }
    }

    /// The allocator's blocks the command owns, as [`crate::list::Cmd::blocks`].
    pub(crate) fn blocks(&self) -> u64 {
        use crate::kept::vec_block;
        let drawn = |d: &OwnDrawn| vec_block(&d.channels);
        match self {
            BlendCmd::Runs { runs, .. } => crate::list::runs_blocks(runs),
            BlendCmd::PopText { co } => co.as_ref().map_or(0, drawn),
            BlendCmd::PopGlyph { drawn: d } => drawn(d),
            BlendCmd::PopGroup { matte, .. } => matte.as_ref().map_or(0, vec_block),
            BlendCmd::PopImage {
                matte, drawn: d, ..
            } => matte.as_ref().map_or(0, vec_block) + vec_block(d),
            BlendCmd::PopBetween { co, .. } => co.as_ref().map_or(0, |(d, _)| vec_block(d)),
            BlendCmd::Marks(run) => {
                let strip = match &run.strip {
                    MarkStrip::D8(strip) => strip.blocks(),
                    MarkStrip::D16(strip) => strip.blocks(),
                };
                crate::kept::block(std::mem::size_of::<MarkRun>() as u64) + strip
            }
            BlendCmd::Rows(run) => {
                crate::kept::block(std::mem::size_of::<MarkRows>() as u64)
                    + vec_block(&run.data)
                    + run.template.heap_blocks()
            }
            BlendCmd::ImageRow(row) => row.blocks(),
            BlendCmd::Tiles(tiles) => tiles.blocks(),
            _ => 0,
        }
    }

    /// The parts of a run; `None` for any other command.
    pub(crate) fn parts(&self) -> Option<usize> {
        match self {
            BlendCmd::Marks(run) => Some(match &run.strip {
                MarkStrip::D8(strip) => strip.parts(),
                MarkStrip::D16(strip) => strip.parts(),
            }),
            BlendCmd::Rows(run) => Some(run.rows as usize),
            _ => None,
        }
    }

    /// The rows of a run or of an image row, [first, end); `None` for any other command.
    pub(crate) fn rows(&self) -> Option<(i64, i64)> {
        match self {
            BlendCmd::Marks(run) => Some(match &run.strip {
                MarkStrip::D8(strip) => strip.rows(),
                MarkStrip::D16(strip) => strip.rows(),
            }),
            BlendCmd::Rows(run) => Some((i64::from(run.y), i64::from(run.y) + i64::from(run.rows))),
            // Not a run: one part, routed by its device rows.
            BlendCmd::ImageRow(row) => Some(row.rows()),
            BlendCmd::Tiles(tiles) => {
                let b = tiles.region.outer();
                Some((i64::from(b.y0), i64::from(b.y1)))
            }
            _ => None,
        }
    }

    /// The row of a run's part `part` and the data bytes [`OwnSource::bytes`] gave its
    /// mark; `offset` — the reading position, from part 0 on in order.
    pub(crate) fn part(&self, part: usize, offset: &mut usize) -> (i64, usize) {
        match self {
            BlendCmd::Mark { y, src, .. } => (i64::from(*y), src.bytes()),
            BlendCmd::Marks(run) => match &run.strip {
                MarkStrip::D8(strip) => (strip.row(part), strip.width()),
                MarkStrip::D16(strip) => (strip.row(part), strip.width() * 2),
            },
            BlendCmd::Rows(run) => {
                let sample = match run.template.ink {
                    OwnPaint::Row16(_) => 2,
                    _ => 1,
                };
                let (_, len, coded) = row_head(&run.data, offset);
                *offset += if coded == 0 { len * sample } else { coded };
                (i64::from(run.y) + part as i64, len * sample)
            }
            _ => (0, 0),
        }
    }

    /// The data bytes [`Self::part`] gives a run's last part; mark rows are read from part 0
    /// on, as `part` reads them.
    fn last_bytes(&self) -> usize {
        let parts = self.parts().unwrap_or(1);
        let mut offset = 0;
        match self {
            BlendCmd::Rows(_) => (0..parts).fold(0, |_, i| self.part(i, &mut offset).1),
            _ => self.part(parts.saturating_sub(1), &mut offset).1,
        }
    }

    /// `f(part, y, x, src)` for a run's parts in `parts` on the rows `rows`, in order, while it
    /// answers `true`; a row's slice is decoded into a buffer of this call.
    pub(crate) fn each_part(
        &self,
        parts: std::ops::Range<usize>,
        rows: (i64, i64),
        f: &mut RunPart<'_>,
    ) {
        match self {
            BlendCmd::Marks(run) => match &run.strip {
                MarkStrip::D8(strip) => strip.each(parts, rows, |i, y, x, v| {
                    f(i, y as u32, x, &run.template.with(Paint::Const8(v)))
                }),
                MarkStrip::D16(strip) => strip.each(parts, rows, |i, y, x, v| {
                    f(i, y as u32, x, &run.template.with(Paint::Const16(v)))
                }),
            },
            BlendCmd::Rows(run) => match run.template.ink {
                OwnPaint::Row16(_) => rows_each::<u16>(run, parts, rows, f),
                _ => rows_each::<u8>(run, parts, rows, f),
            },
            _ => {}
        }
    }
}

/// [`BlendCmd::each_part`] of [`MarkRows`]: rows above `rows` or before `parts` are skipped by
/// their coded length.
fn rows_each<T: Sample>(
    run: &MarkRows,
    parts: std::ops::Range<usize>,
    rows: (i64, i64),
    f: &mut RunPart<'_>,
) {
    let mut buf: Vec<T> = Vec::new();
    let mut at = 0;
    for i in 0..run.rows as usize {
        let y = i64::from(run.y) + i as i64;
        if i >= parts.end || y >= rows.1 {
            return;
        }
        let head = row_head(&run.data, &mut at);
        let size = row_size::<T>(head.1, head.2);
        if i < parts.start || y < rows.0 {
            at += size;
            continue;
        }
        decode_row(&run.data, at, head, &mut buf);
        at += size;
        if !f(i, y as u32, head.0, &run.template.with(T::paint(&buf))) {
            return;
        }
    }
}

/// A fill with a tiling pattern under the compositor: the marks of the cell in order, in the
/// raster of the cell, on every tile of the lattice, clipped by the region.
pub(crate) struct Tiles {
    marks: Vec<(Runs, Arc<OwnSource>)>,
    pub(crate) lattice: crate::tiling::Lattice,
    /// The shift of the pattern drawing frame, px.
    pub(crate) frame: (i64, i64),
    pub(crate) region: Arc<ifpdf_raster::Area>,
}

impl Tiles {
    /// The spans of the marks within `bounds`, tile by tile in drawing order and mark by mark: the
    /// row, the columns, the number of the mark. A tile whose part of the bounds `known` answers
    /// `true` for is left out. What it goes over is counted in `walked` as it goes, and the walk ends
    /// with an error past what that may come to.
    fn each(
        &self,
        bounds: Rect,
        cancel: &ifpdf_host::Cancel,
        mut span: impl FnMut(u32, (u32, u32), usize) -> Result<(), Error>,
        mut known: impl FnMut(&Rect) -> bool,
        walked: &mut Walked,
    ) -> Result<(), Error> {
        let mut outer = self.region.outer();
        // A region cut to the window has no pixels outside the rows it holds.
        if let ifpdf_raster::Area::Cut { held, .. } = &*self.region {
            (outer.y0, outer.y1) = (outer.y0.max(held.y0), outer.y1.min(held.y1));
        }
        let (x0, y0) = (
            i64::from(bounds.x0).max(i64::from(outer.x0)),
            i64::from(bounds.y0).max(i64::from(outer.y0)),
        );
        let (x1, y1) = (
            i64::from(bounds.x1).min(i64::from(outer.x1)),
            i64::from(bounds.y1).min(i64::from(outer.y1)),
        );
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        let (dx, dy) = self.frame;
        let at = [x0 - dx, y0 - dy, x1 - dx, y1 - dy];
        (self.lattice).over(at, cancel, |(x, y), [a, c, b, d]| {
            walked.count(8)?;
            let (x, y) = (x + dx, y + dy);
            let (a, b) = ((a + dx).max(x0), (b + dx).min(x1));
            let (c, d) = ((c + dy).max(y0), (d + dy).min(y1));
            // Inside `bounds`: the numbers fit `u32` and `i32`.
            if a >= b || c >= d || known(&Rect::new(a as u32, c as u32, b as u32, d as u32)) {
                return Ok(());
            }
            walked.count(walked.tile)?;
            for (n, (runs, _)) in self.marks.iter().enumerate() {
                let Some(rows) = runs.bounds() else {
                    continue;
                };
                for row in c.max(y + i64::from(rows.y0))..d.min(y + i64::from(rows.y1)) {
                    for &[from, to] in runs.row((row - y) as i32) {
                        let from = (x + i64::from(from)).max(a) as i32;
                        let to = (x + i64::from(to)).min(b) as i32;
                        if from >= to {
                            continue;
                        }
                        match &*self.region {
                            ifpdf_raster::Area::Rect(_) => {
                                span(row as u32, (from as u32, to as u32), n)?;
                            }
                            ifpdf_raster::Area::Runs(area)
                            | ifpdf_raster::Area::Cut { runs: area, .. } => {
                                let area = area.row(row as i32);
                                let first = area.partition_point(|&[_, end]| end <= from);
                                let area = area.get(first..).unwrap_or_default();
                                for &[c, d] in area.iter().take_while(|&&[c, _]| c < to) {
                                    let part = (from.max(c) as u32, to.min(d) as u32);
                                    span(row as u32, part, n)?;
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        })
    }

    /// The marks of the tiles into the buffers `stack`, in the pixels `rect`.
    fn paint(
        &self,
        stack: &mut Blend,
        rect: Rect,
        cancel: &ifpdf_host::Cancel,
        work: &mut Work,
    ) -> Result<(), Error> {
        let sources: Vec<Source<'_>> = self.marks.iter().map(|(_, src)| src.source()).collect();
        let mark = |y, (a, b), n: usize| match sources.get(n) {
            Some(src) => stack.mark(y, a, b, src, work).map_err(blend_error),
            None => Ok(()),
        };
        self.each(rect, cancel, mark, |_| false, &mut Walked::new(0, u64::MAX))
    }

    /// The bytes of the marks, a source shared by neighbours once.
    fn bytes(marks: &[(Runs, Arc<OwnSource>)]) -> usize {
        let mut last = None;
        marks.iter().fold(0, |sum, (runs, src)| {
            let own = last.replace(Arc::as_ptr(src)) != Some(Arc::as_ptr(src));
            let own = if own {
                std::mem::size_of::<OwnSource>() + src.heap()
            } else {
                0
            };
            sum + std::mem::size_of::<(Runs, Arc<OwnSource>)>() + runs.memory() as usize + own
        })
    }

    /// The allocator's blocks it owns.
    fn blocks(&self) -> u64 {
        let mut last = None;
        let marks = self.marks.iter().fold(0, |sum, (runs, src)| {
            let own = last.replace(Arc::as_ptr(src)) != Some(Arc::as_ptr(src));
            sum + crate::list::runs_blocks(runs) + if own { src.blocks() } else { 0 }
        });
        crate::kept::arc_block::<Tiles>() + crate::kept::vec_block(&self.marks) + marks
    }
}

/// What a walk over the tiles ([`Tiles::each`]) has come to, in units of [`CellMarks::work`]: 8 a
/// tile looked at, and the work of the cell a tile whose marks are read.
pub(crate) struct Walked {
    pub(crate) units: u64,
    /// The work of the cell.
    tile: u64,
    /// The units past which the walk ends.
    most: u64,
}

impl Walked {
    pub(super) fn new(tile: u64, most: u64) -> Walked {
        Walked {
            units: 0,
            tile,
            most,
        }
    }

    /// `units` more, before they are walked; past the most an error that ends the walk, told from a
    /// cancel by [`Walked::past`].
    fn count(&mut self, units: u64) -> Result<(), Error> {
        self.units = self.units.saturating_add(units);
        match self.past() {
            true => Err(Error::Cancelled),
            false => Ok(()),
        }
    }

    fn past(&self) -> bool {
        self.units > self.most
    }
}

/// The marks of one execution of a cell ([`Recorder::cell`]).
pub(crate) struct CellMarks {
    marks: Vec<(Runs, Arc<OwnSource>)>,
    /// The 'after the mask' state every mark was made in ([`Blend::mask_state`]).
    masked: Option<bool>,
}

impl CellMarks {
    /// No mark paints a pixel.
    pub(crate) fn is_empty(&self) -> bool {
        self.marks.iter().all(|(runs, _)| runs.is_empty())
    }

    /// The units, before [`super::tiles`] weighs them, of painting them in a tile of `rows` rows:
    /// the pixels of their spans and 64 a span, since a mark on the stack costs far more than a
    /// copied span; for each row 8 to find the tile and 1 a mark, since every band walks the tiles
    /// that meet it and may be of one row, and the number of bands is not in the charge. Of an empty
    /// cell 0: nothing walks its tiles.
    pub(crate) fn work(&self, rows: i64) -> u64 {
        if self.is_empty() {
            return 0;
        }
        let mut sum = u64::try_from(rows)
            .unwrap_or(0)
            .saturating_mul(self.row_walk());
        self.each_row(&mut |_, units| sum = sum.saturating_add(units));
        sum
    }

    /// [`CellMarks::work`] of every part of the `rows` rows of a tile; of an empty cell 0.
    pub(crate) fn row_sums(&self, rows: i64) -> crate::tiling::RowSums {
        let walk = if self.is_empty() { 0 } else { self.row_walk() };
        crate::tiling::RowSums::new(rows, walk, |row| self.each_row(row))
    }

    /// The units of a row of a tile whatever is in it.
    fn row_walk(&self) -> u64 {
        self.marks.len() as u64 + 8
    }

    /// The units of the spans of each mark on each row.
    fn each_row(&self, row: &mut dyn FnMut(i32, u64)) {
        for (at, spans) in self.marks.iter().flat_map(|(runs, _)| runs.rows()) {
            row(
                at,
                spans.iter().fold(0, |sum: u64, &[from, to]| {
                    let pixels = u64::try_from(i64::from(to) - i64::from(from)).unwrap_or(0);
                    sum.saturating_add(pixels).saturating_add(64)
                }),
            );
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        Tiles::bytes(&self.marks) as u64
    }
}

/// The cell being recorded in place of the page's commands: the recorder's state before it.
struct CellRecord {
    levels: Vec<Shadow>,
    base_by_mark: Option<bool>,
    last: Option<Arc<OwnSource>>,
    marks: Vec<(Runs, Arc<OwnSource>)>,
    /// The bytes of the runs, and the most there may be.
    bytes: u64,
    most: u64,
    masked: Option<bool>,
    /// Something else than the segments of a set was recorded.
    other: bool,
}

/// What the compositor remembers of its last painting, before a cell ([`Device::cell_begin`]).
pub(crate) struct CellBefore {
    op_seen: bool,
    drawn: Vec<bool>,
    unsure: bool,
    opm1: bool,
    /// The counts of the page's `pdf.by_standard` messages: the compositor's, the strokes', their
    /// kinds and the strokes of text.
    gs_differs: [u64; ifpdf_blend::GS_ERRORS],
    strokes: (u64, ifpdf_raster::StrokeKinds, u64),
    /// The buffers of a page that has no fill list: a recorder stands in for them.
    held: Option<Blend>,
}

/// The stack shadow level: what phase A reads of the stack.
#[derive(Clone, Copy)]
struct Shadow {
    frame: Rect,
    layout: Layout,
    knockout: bool,
    mask: bool,
    /// The frame of the touched pixels of a level (16 bit: the coverage O7 of
    /// [`Stack::set_cover`]).
    bbox: Option<Rect>,
}

/// The frame of two frames.
fn hull(a: Option<Rect>, b: Rect) -> Option<Rect> {
    Some(match a {
        None => b,
        Some(a) => Rect::new(
            a.x0.min(b.x0),
            a.y0.min(b.y0),
            a.x1.max(b.x1),
            a.y1.max(b.y1),
        ),
    })
}

/// Phase A of the fill list compositor: the commands — into the list, the stack structure (depth,
/// channels, frames, knockout, the first event of the base buffer) — as a shadow by the rules of
/// [`Stack`] on the whole page.
pub(crate) struct Recorder {
    /// `None`: it records one cell alone, on a page without a fill list ([`Recorder::beside`]).
    sink: Option<crate::list::Sink>,
    sixteen: bool,
    page: Rect,
    levels: Vec<Shadow>,
    base_by_mark: Option<bool>,
    masks: usize,
    released: Arc<Mutex<Vec<usize>>>,
    last: Option<Arc<OwnSource>>,
    /// A cell is recorded alone.
    cell: Option<Box<CellRecord>>,
    /// A walk of [`Recorder::tiles`] ended by its most.
    walk_lost: bool,
}

impl Recorder {
    fn new(
        sink: crate::list::Sink,
        sixteen: bool,
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
    ) -> Result<Recorder, ifpdf_blend::Error> {
        let mut base = layout;
        if let Some(g) = page_group {
            base.process = g.process;
        }
        if !matches!(base.process, 1 | 3 | 4) {
            return Err(ifpdf_blend::Error::Order(
                "process colourant count is not 1, 3 or 4",
            ));
        }
        let mut recorder = Recorder {
            sink: Some(sink),
            sixteen,
            page,
            levels: vec![Shadow {
                frame: page,
                layout: base,
                knockout: page_group.is_some_and(|g| g.knockout),
                mask: false,
                bbox: None,
            }],
            base_by_mark: page_group.is_some().then_some(false),
            masks: 0,
            released: Arc::new(Mutex::new(Vec::new())),
            last: None,
            cell: None,
            walk_lost: false,
        };
        recorder.record(BlendCmd::Start { layout, page_group }, 0);
        Ok(recorder)
    }

    /// A recorder for one cell over the buffers `stack` of the page `page`: as deep as they are,
    /// with the top level alone as it is, for nothing reads the others while a cell runs.
    fn beside(stack: &Blend, sixteen: bool, page: Rect) -> Recorder {
        let top = Shadow {
            frame: stack.top_frame(),
            layout: stack.top_layout(),
            knockout: stack.top_knockout(),
            mask: false,
            bbox: None,
        };
        Recorder {
            sink: None,
            sixteen,
            page,
            levels: vec![top; stack.depth() + 1],
            base_by_mark: stack.base_by_mark(),
            masks: 0,
            released: Arc::new(Mutex::new(Vec::new())),
            last: None,
            cell: None,
            walk_lost: false,
        }
    }

    /// From here to [`Recorder::cell_end`] the commands go into a record of their own, of at most
    /// `most` bytes: nothing of them reaches the list.
    fn cell_begin(&mut self, most: u64) {
        self.cell = Some(Box::new(CellRecord {
            levels: self.levels.clone(),
            base_by_mark: self.base_by_mark,
            last: self.last.take(),
            marks: Vec::new(),
            bytes: 0,
            most,
            masked: None,
            other: false,
        }));
    }

    /// The recorder as before [`Recorder::cell_begin`], but for the number of the next mask: one made
    /// in the cell is dropped later than here, and must not release another by its number. The marks
    /// of the cell, if it recorded nothing else.
    fn cell_end(&mut self) -> Option<CellMarks> {
        let cell = *self.cell.take()?;
        self.levels = cell.levels;
        self.base_by_mark = cell.base_by_mark;
        self.last = cell.last;
        (!cell.other).then_some(CellMarks {
            marks: cell.marks,
            masked: cell.masked,
        })
    }

    /// A fill of tiles into the list: the shadow takes what its marks would have changed. What it
    /// walks for that, on the whole page whatever the window since both are facts of the page, is
    /// counted in `walked`; past the most of that nothing is recorded: `false`. What such a walk
    /// went over is charged to nobody, so a list has one: after it a walk that may end by its most
    /// does not start. `masked`: the mask state of the marks ([`CellMarks::masked`]).
    fn tiles(
        &mut self,
        tiles: Tiles,
        masked: Option<bool>,
        cancel: &ifpdf_host::Cancel,
        walked: &mut Walked,
    ) -> Result<bool, Error> {
        let Some(top) = self.levels.last().copied() else {
            return Ok(true);
        };
        if self.walk_lost && walked.most < u64::MAX {
            return Ok(false);
        }
        if self.levels.len() == 1 && self.base_by_mark.is_none() {
            let found = Cell::new(false);
            // The first mark answers, and its error ends the walk.
            let mark = |_, _, _| {
                found.set(true);
                Err(Error::Cancelled)
            };
            let walk = tiles.each(self.page, cancel, mark, |_| false, walked);
            if walked.past() {
                self.walk_lost = true;
                return Ok(false);
            }
            match found.get() {
                true => self.first_event(true),
                false => walk?,
            }
        }
        if self.sixteen && self.levels.len() > 1 {
            // A tile inside the hull so far adds nothing to it.
            let bbox = Cell::new(top.bbox);
            let mark = |y: u32, (a, b): (u32, u32), _| {
                bbox.set(hull(bbox.get(), Rect::new(a, y, b, y + 1)));
                Ok(())
            };
            let known = |r: &Rect| {
                (bbox.get())
                    .is_some_and(|b| b.x0 <= r.x0 && b.y0 <= r.y0 && r.x1 <= b.x1 && r.y1 <= b.y1)
            };
            let walk = tiles.each(self.page.intersect(&top.frame), cancel, mark, known, walked);
            if walked.past() {
                self.walk_lost = true;
                return Ok(false);
            }
            walk?;
            if let Some(top) = self.levels.last_mut() {
                top.bbox = bbox.get();
            }
        }
        if let Some(on) = masked {
            self.mask_state(on);
        }
        let bytes = Tiles::bytes(&tiles.marks);
        self.record(BlendCmd::Tiles(Arc::new(tiles)), bytes);
        Ok(true)
    }

    /// A command into the list; the masks released before it — earlier than it.
    fn record(&mut self, cmd: BlendCmd, bytes: usize) {
        if let Some(cell) = self.cell.as_mut() {
            cell.other = true;
            return;
        }
        self.releases();
        if let Some(sink) = self.sink.as_mut() {
            sink.push(crate::list::Cmd::Blend(cmd), bytes);
        }
    }

    fn flush(&mut self) {
        if let Some(sink) = self.sink.as_mut() {
            sink.flush();
        }
    }

    /// [`Blend::mask_state`]; of a cell once, for its marks are repeated in one state.
    fn mask_state(&mut self, on: bool) {
        match self.cell.as_mut() {
            Some(cell) => cell.other |= *cell.masked.get_or_insert(on) != on,
            None => self.record(BlendCmd::MaskState(on), 0),
        }
    }

    /// The masks released since the last command, into the list.
    fn releases(&mut self) {
        // Nothing to release until there was a single mask (without a lock on every command).
        if let Some(sink) = self.sink.as_mut()
            && self.masks > 0
        {
            let released =
                std::mem::take(&mut *self.released.lock().unwrap_or_else(|e| e.into_inner()));
            for id in released {
                sink.push(crate::list::Cmd::Blend(BlendCmd::Release(id)), 0);
            }
        }
    }

    /// The first event of the base buffer (§6.3): the page decides (R4).
    fn first_event(&mut self, by_mark: bool) {
        if self.levels.len() == 1 && self.base_by_mark.is_none() {
            self.base_by_mark = Some(by_mark);
            self.record(BlendCmd::BaseByMark(by_mark), 0);
        }
    }

    /// An object as owned: the same `Arc` as the previous one's, if it is the same.
    fn source(&mut self, src: &Source<'_>) -> Arc<OwnSource> {
        if let Some(last) = &self.last
            && last.is(src)
        {
            return Arc::clone(last);
        }
        let own = Arc::new(OwnSource::of(src));
        // A new shared object: its blocks charged once, here.
        if let Some(sink) = self.sink.as_mut() {
            sink.charge(0, own.blocks());
        }
        self.last = Some(Arc::clone(&own));
        own
    }

    fn mark(&mut self, y: u32, x0: u32, x1: u32, src: &Source<'_>) {
        if let Some(cell) = self.cell.as_mut() {
            cell.other = true;
            return;
        }
        if let Some(top) = self.levels.last_mut()
            && y >= top.frame.y0
            && y < top.frame.y1
            && x0.max(top.frame.x0) < x1.min(top.frame.x1)
        {
            if self.sixteen {
                let span = Rect::new(x0.max(top.frame.x0), y, x1.min(top.frame.x1), y + 1);
                top.bbox = hull(top.bbox, span);
            }
            if self.levels.len() == 1 {
                self.first_event(true);
            }
        }
        // A part of the open run, or of a new one, counted as its mark was.
        self.releases();
        let x = (x0, x1);
        let fed = |sink: &mut crate::list::Sink| match sink.open_mut() {
            Some(crate::list::Cmd::Blend(cmd)) => cmd.feed(y, x, src),
            _ => false,
        };
        let joined = |sink: &mut crate::list::Sink| fed(sink) || sink.split() && fed(sink);
        if !self.sink.as_mut().is_some_and(joined) {
            let fresh = !self.last.as_ref().is_some_and(|last| last.is(src));
            let shared = self.source(src);
            if fresh && matches!(src.ink, Paint::Const8(_) | Paint::Const16(_)) {
                // A new shared object: its allocation joins the record's count.
                let arc = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<OwnSource>();
                if let Some(sink) = self.sink.as_mut() {
                    sink.charge(arc + shared.heap(), 0);
                }
            }
            let Some(run) = BlendCmd::run(y, x, src, Arc::clone(&shared)) else {
                let bytes = shared.bytes();
                self.record(BlendCmd::Mark { y, x, src: shared }, bytes);
                return;
            };
            if let Some(sink) = self.sink.as_mut() {
                sink.open(crate::list::Cmd::Blend(run));
            }
        }
        let bytes = ink_bytes(&src.ink);
        let Some(sink) = self.sink.as_mut() else {
            return;
        };
        // D5: what `push_kept` derives for this part is what the base counted for its mark. A
        // cancelled sink (a record past its bound) takes no new run and keeps the last one open.
        if cfg!(debug_assertions)
            && !sink.is_cancelled()
            && let Some(crate::list::Cmd::Blend(cmd)) = sink.open_mut()
        {
            debug_assert_eq!(cmd.last_bytes(), bytes, "a run part's data bytes");
        }
        sink.part(i64::from(y), bytes);
    }

    /// The `runs` segments of the page `width × height` ([`Compose::mark_runs`]).
    fn mark_runs(&mut self, runs: &Runs, src: &Source<'_>, width: u32, height: u32) {
        if let Some(cell) = self.cell.as_mut() {
            cell.bytes = cell.bytes.saturating_add(runs.memory());
            cell.other |= cell.bytes > cell.most;
            if !cell.other && !runs.is_empty() {
                let src = match cell.marks.last() {
                    Some((_, last)) if last.is(src) => Arc::clone(last),
                    _ => Arc::new(OwnSource::of(src)),
                };
                cell.marks.push((runs.clone(), src));
            }
            return;
        }
        if self.sixteen
            && self.levels.len() > 1
            && let Some(top) = self.levels.last_mut()
        {
            let f = top.frame;
            for (row, spans) in runs.rows() {
                let Ok(y) = u32::try_from(row) else {
                    continue;
                };
                if y >= height || y < f.y0 || y >= f.y1 {
                    continue;
                }
                for &[a, b] in spans {
                    let a = (a.clamp(0, width as i32) as u32).max(f.x0);
                    let b = (b.clamp(0, width as i32) as u32).min(f.x1);
                    if a < b {
                        top.bbox = hull(top.bbox, Rect::new(a, y, b, y + 1));
                    }
                }
            }
        }
        if self.levels.len() == 1 && self.base_by_mark.is_none() {
            let any = runs.rows().any(|(row, spans)| {
                u32::try_from(row).is_ok_and(|y| y < height)
                    && spans
                        .iter()
                        .any(|&[a, b]| a.clamp(0, width as i32) < b.clamp(0, width as i32))
            });
            if any {
                self.first_event(true);
            }
        }
        let src = self.source(src);
        let bytes = src.bytes() + runs.memory() as usize;
        self.record(
            BlendCmd::Runs {
                runs: runs.clone(),
                src,
            },
            bytes,
        );
    }

    fn push_group(
        &mut self,
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
    ) -> Result<(), ifpdf_blend::Error> {
        self.push_group_cmd(frame, p, layout, BlendCmd::PushGroup { frame, p, layout })
    }

    /// [`Stack::push_group`] as a shadow; `cmd` — a command to the bands.
    fn push_group_cmd(
        &mut self,
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
        cmd: BlendCmd,
    ) -> Result<(), ifpdf_blend::Error> {
        let Some(parent) = self.levels.last().copied() else {
            return Err(ifpdf_blend::Error::Order("no buffer"));
        };
        self.first_event(false);
        let layout = match layout {
            Some(l) if p.isolated => {
                if !matches!(l.process, 1 | 3 | 4) || l.spots != parent.layout.spots {
                    return Err(ifpdf_blend::Error::Order("group channels"));
                }
                l
            }
            _ => parent.layout,
        };
        self.levels.push(Shadow {
            frame: frame.intersect(&parent.frame),
            layout,
            knockout: p.knockout,
            mask: false,
            bbox: None,
        });
        self.record(cmd, 0);
        Ok(())
    }

    fn push_mask(&mut self, frame: Rect, backdrop: Option<f32>) {
        self.levels.push(Shadow {
            frame: frame.intersect(&self.page),
            layout: Layout {
                process: 1,
                spots: 0,
            },
            knockout: false,
            mask: true,
            bbox: None,
        });
        self.record(BlendCmd::PushMask { frame, backdrop }, 0);
    }

    fn pop_mask(
        &mut self,
        alpha: bool,
        transfer: &Transfer,
        work: &mut Work,
    ) -> Result<Mask, ifpdf_blend::Error> {
        if !self.levels.last().is_some_and(|l| l.mask) || self.levels.len() < 2 {
            return Err(ifpdf_blend::Error::Order("no mask under construction"));
        }
        self.levels.pop();
        work.masks += 1;
        let id = self.masks;
        self.masks += 1;
        self.record(
            BlendCmd::PopMask {
                alpha,
                transfer: transfer.clone(),
                id,
            },
            0,
        );
        Ok(Mask::List(ListMask {
            id,
            released: Arc::clone(&self.released),
        }))
    }

    /// Closing a group of any kind: the top level is a group.
    fn pop(&mut self, cmd: BlendCmd) -> Result<(), ifpdf_blend::Error> {
        if self.levels.len() < 2 || self.levels.last().is_some_and(|l| l.mask) {
            return Err(ifpdf_blend::Error::Order("no open group"));
        }
        // The coverage O7 (16 bit) — from the page; the composition touches the parent on the
        // group's rows.
        if let Some(bbox) = self.levels.pop().and_then(|l| l.bbox) {
            if matches!(
                cmd,
                BlendCmd::PopGroup { .. } | BlendCmd::PopImage { .. } | BlendCmd::PopBetween { .. }
            ) {
                self.record(BlendCmd::Cover(bbox), 0);
            }
            if self.levels.len() > 1
                && let Some(parent) = self.levels.last_mut()
            {
                parent.bbox = hull(parent.bbox, bbox);
            }
        }
        self.record(cmd, 0);
        Ok(())
    }
}

/// Phase B of the compositor: the stack of the band [y0, y1) of the page and the repeat of the
/// commands [`BlendCmd`] on it — the same [`Blend`] calls as in a one-band render.
pub(crate) struct Replay {
    stack: Option<Blend>,
    pub(crate) work: Work,
    sixteen: bool,
    rules: Rules,
    /// The band's page buffer: its rows and the page columns it holds (all of them).
    ///
    rect: Rect,
    height: u32,
    /// The live masks by their numbers.
    masks: HashMap<usize, Mask>,
    wide: Vec<u16>,
    out: Vec<u16>,
    /// The ink of the image row run being joined, given back after a window of commands.
    joined: JoinedInk,
    matte8: Vec<u8>,
    /// The lcms link of the group buffer failed (the check — at the end, as for a page).
    pub(crate) failed: bool,
    /// The band plates and the page composition error ([`BlendCmd::Finish`]).
    pub(crate) planes: Option<Result<Planes, Error>>,
    /// The work `pixels` of the page composition: counted only when a one-band render reaches it
    /// (`Device::finish`, after the refusals of the pass).
    pub(crate) finish_pixels: u64,
}

impl Replay {
    /// The stack of the band `rows` and the columns `cols` of a page of height `height`; the memory
    /// limit — as for the page, the limit `pixels` — a shared atomic ([`crate::list::Pipeline`]);
    /// the rules — as in [`Compose::new`] (`gs`, `softlight16_gs`, `luminosity_gs`).
    pub(crate) fn new(
        cols: std::ops::Range<u32>,
        height: u32,
        rows: std::ops::Range<u32>,
        (sixteen, gs, softlight16_gs, luminosity_gs): (bool, bool, bool, bool),
        memory: u64,
    ) -> Replay {
        let mut rules = if gs { Rules::GS } else { Rules::ENGINE };
        rules.gs_softlight16 |= softlight16_gs;
        rules.luminosity_int |= luminosity_gs;
        Replay {
            stack: None,
            work: Work::new(memory, u64::MAX),
            sixteen,
            rules,
            rect: Rect::new(cols.start, rows.start, cols.end, rows.end),
            height,
            masks: HashMap::new(),
            wide: Vec::new(),
            out: Vec::new(),
            joined: JoinedInk::default(),
            matte8: Vec::new(),
            failed: false,
            planes: None,
            finish_pixels: 0,
        }
    }

    /// The buffer of joined image row pieces given back: at the end of a window of commands, since
    /// a pass keeps a `Replay` per band to its end.
    pub(crate) fn release_joined(&mut self) {
        self.joined = JoinedInk::default();
    }

    /// A run's part: what [`Replay::apply`] does with its mark.
    pub(crate) fn mark_part(
        &mut self,
        y: u32,
        x: (u32, u32),
        src: &Source<'_>,
    ) -> Result<(), Error> {
        let Some(stack) = self.stack.as_mut() else {
            return Err(blend_error(ifpdf_blend::Error::Order("no page buffer")));
        };
        if y < self.rect.y0 || y >= self.rect.y1 {
            return Ok(());
        }
        stack
            .mark(y, x.0, x.1, src, &mut self.work)
            .map_err(blend_error)
    }

    /// The work `pixels` of the band stack.
    pub(crate) fn pixels(&self) -> u64 {
        self.work.pixels
    }

    /// A repeat of a command on the band stack.
    pub(crate) fn apply(
        &mut self,
        cmd: &BlendCmd,
        band: &mut crate::band::Band,
    ) -> Result<(), Error> {
        if let BlendCmd::Start { layout, page_group } = cmd {
            let stack = Blend::new(
                self.sixteen,
                self.rect,
                *layout,
                *page_group,
                self.rules,
                &mut self.work,
            )
            .map_err(blend_error)?;
            self.stack = Some(stack);
            return Ok(());
        }
        if let BlendCmd::Finish { convert, device } = cmd {
            let before = self.work.pixels;
            let result = match self.stack.take() {
                Some(stack) => {
                    let mut through = convert.as_ref().map(|link| Through {
                        link,
                        wide: &mut self.wide,
                        out: &mut self.out,
                        failed: &mut self.failed,
                    });
                    stack
                        .finish(through.as_mut(), *device, &mut self.work)
                        .map_err(blend_error)
                }
                None => Err(blend_error(ifpdf_blend::Error::Order("no buffer"))),
            };
            self.finish_pixels = self.work.pixels.saturating_sub(before);
            self.planes = Some(result);
            return Ok(());
        }
        if let BlendCmd::Release(id) = cmd {
            if let Some(mask) = self.masks.remove(id) {
                mask.release(&mut self.work);
            }
            return Ok(());
        }
        let Some(stack) = self.stack.as_mut() else {
            return Err(blend_error(ifpdf_blend::Error::Order("no page buffer")));
        };
        let work = &mut self.work;
        let result = match cmd {
            BlendCmd::Start { .. }
            | BlendCmd::Finish { .. }
            | BlendCmd::Release(_)
            | BlendCmd::Marks(_)
            | BlendCmd::Rows(_) => Ok(()),
            BlendCmd::BaseByMark(by_mark) => {
                stack.set_base_by_mark(*by_mark);
                Ok(())
            }
            BlendCmd::Cover(cover) => {
                stack.set_cover(*cover);
                Ok(())
            }
            BlendCmd::MaskState(on) => {
                stack.mask_state(*on);
                Ok(())
            }
            BlendCmd::Tiles(tiles) => {
                let bottom = self.rect.y1.min(self.height);
                let rect = Rect::new(self.rect.x0, self.rect.y0, self.rect.x1, bottom);
                return tiles.paint(stack, rect, band.cancel(), work);
            }
            BlendCmd::Runs { runs, src } => {
                let src = src.source();
                let (left, right, height) = (self.rect.x0, self.rect.x1, self.height);
                let Some(b) = runs.bounds() else {
                    return Ok(());
                };
                let y0 = b.y0.max(self.rect.y0 as i32);
                let y1 = b.y1.min(self.rect.y1.min(height) as i32);
                for row in y0.max(0)..y1 {
                    for &[a, b] in runs.row(row) {
                        let a = a.clamp(left as i32, right as i32) as u32;
                        let b = b.clamp(left as i32, right as i32) as u32;
                        if a < b {
                            stack
                                .mark(row as u32, a, b, &src, work)
                                .map_err(blend_error)?;
                        }
                    }
                }
                Ok(())
            }
            BlendCmd::Mark { y, x, src } => {
                if *y < self.rect.y0 || *y >= self.rect.y1 {
                    return Ok(());
                }
                stack.mark(*y, x.0, x.1, &src.source(), work)
            }
            BlendCmd::ImageRow(row) => {
                return crate::image::image_row_marks(
                    row,
                    (self.rect.y0, self.rect.y1),
                    (stack.top_layout().channels(), &mut self.joined),
                    |y, x, src| stack.mark(y, x.0, x.1, src, work).map_err(blend_error),
                );
            }
            BlendCmd::PushGroup { frame, p, layout } => stack.push_group(*frame, *p, *layout, work),
            BlendCmd::PushGlyph { frame, alpha } => stack.push_glyph_group(*frame, *alpha, work),
            BlendCmd::PopText { co } => {
                stack.pop_text_group(co.as_ref().map(OwnDrawn::drawn), work)
            }
            BlendCmd::PopGlyph { drawn } => stack.pop_glyph_group(drawn.drawn(), work),
            BlendCmd::PushMask { frame, backdrop } => stack.push_mask(*frame, *backdrop, work),
            BlendCmd::PopMask {
                alpha,
                transfer,
                id,
            } => stack.pop_mask(*alpha, transfer, work).map(|mask| {
                self.masks.insert(*id, mask);
            }),
            BlendCmd::PopGroup {
                mask,
                own,
                matte,
                convert,
                eight,
            } => {
                let mask = mask.and_then(|id| self.masks.get(&id));
                let mut through = convert.as_ref().map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.failed,
                });
                stack.pop_group(
                    mask,
                    *own,
                    matte.as_deref(),
                    through.as_mut(),
                    (&mut self.matte8, *eight),
                    work,
                )
            }
            BlendCmd::PopImage {
                mask,
                state,
                matte,
                convert,
                drawn,
                gs_co,
                eight,
            } => {
                let mask = mask.and_then(|id| self.masks.get(&id));
                let mut through = convert.as_ref().map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.failed,
                });
                stack.pop_image_group(
                    mask,
                    *state,
                    matte.as_deref(),
                    through.as_mut(),
                    (&mut self.matte8, *eight),
                    (drawn, *gs_co),
                    work,
                )
            }
            BlendCmd::PopBetween {
                masks,
                state,
                co,
                to,
            } => {
                let mask = |id: Option<usize>| id.and_then(|id| self.masks.get(&id));
                let ends = ((mask(masks.0), mask(masks.1)), *state, co.clone(), *to);
                stack.pop_between(ends, work)
            }
        };
        result.map_err(blend_error)
    }
}

/// What an object needs from the graphics state: alpha and `AIS`, the mode, overprint, the colour
/// space, the soft mask. Kept for a Type 3 glyph with a cache until its end (step 5b).
#[derive(Clone, Debug)]
pub(crate) struct Look {
    alpha: f64,
    is_shape: bool,
    mode: Mode,
    overprint: bool,
    /// The `op` flag of the state (for a stroke — for the gs error O10).
    fill_op: bool,
    space: Arc<ColorSpace>,
    soft_mask: Option<Arc<SoftMask>>,
    /// In the object's graphics state `/SMask` is a dictionary: an object without a gs mask buffer
    /// is put into an implicit group. Inside the object's implicit group ([`Look::inner`]) — off.
    ///
    masked_state: bool,
    /// For a stroke — the `ca` of the state: in the object's temporary group gs takes it instead of
    /// `CA` (a 'by the standard' record, [`STROKE_TEMP_CA`]).
    stroke_ca: Option<f64>,
    /// `/SMask` missing `/G` (or non-stream `/G`): standard paints with `CA` ([`MASK_NO_G_STROKE_CA`]),
    /// gs paints with `ca`.
    mask_no_g: bool,
}

impl Look {
    /// The look of a part of `B`, `b`: the mask is left to the pair's group; a pair under
    /// `/BM /CompatibleOverprint` has none ([`Device::fill_stroke_open`]).
    pub(crate) fn of_part(self) -> Look {
        match self.mode {
            Mode::CompatibleOverprint => self,
            _ => self.unmasked(),
        }
    }

    /// The look without the state's mask.
    pub(crate) fn unmasked(self) -> Look {
        Look {
            soft_mask: None,
            ..self
        }
    }

    /// Fill: `ca`, `op`, the fill space.
    pub(crate) fn of(state: &GState<'_>) -> Look {
        Look {
            alpha: state.alpha.fill,
            is_shape: state.alpha.is_shape,
            mode: mode_of(&state.blend),
            overprint: state.overprint.fill,
            fill_op: state.overprint.fill,
            space: state.fill.space.clone(),
            soft_mask: state.soft_mask.clone(),
            masked_state: state.soft_mask.is_some(),
            stroke_ca: None,
            mask_no_g: state.mask_no_g,
        }
    }

    /// Stroke (step 5v): `CA` (§7.1; ISO 32000-1 §11.6.4.4, Table 58 — also in the object's
    /// temporary group, where gs takes `ca`), the flag `OP`, the stroke space.
    ///
    pub(crate) fn stroke(state: &GState<'_>) -> Look {
        Look {
            alpha: state.alpha.stroke,
            overprint: state.overprint.stroke,
            space: state.stroke.space.clone(),
            stroke_ca: Some(state.alpha.fill),
            ..Look::of(state)
        }
    }

    /// An object inside an implicit group (`B` by ISO 32000-1 §11.7.4.4, `B` under a mask §7.2):
    /// the alpha `alpha` and the mode `mode`, the mask — with the group. The stroke's own alpha
    /// keeps the check against `ca`, the group's alpha does not.
    fn inner(&self, alpha: f64, mode: Mode) -> Look {
        Look {
            alpha,
            mode,
            soft_mask: None,
            masked_state: false,
            stroke_ca: self.stroke_ca.filter(|_| alpha == self.alpha),
            ..self.clone()
        }
    }

    /// The graphics state a pattern part of `B` paints with inside the implicit group:
    /// `state` with the part's inner alpha (`ca` of the fill, `CA` of the stroke) and blend
    /// mode, without the soft mask (the mask belongs to the group).
    pub(crate) fn part_state<'d>(&self, state: &GState<'d>, stroke: bool) -> GState<'d> {
        let mut inner = state.clone();
        if stroke {
            inner.alpha.stroke = self.alpha;
        } else {
            inner.alpha.fill = self.alpha;
        }
        if self.mode == Mode::Normal && mode_of(&state.blend) != Mode::Normal {
            inner.blend = Arc::new(Object::Name(ifpdf_model::Name::new(b"Normal")));
        }
        inner.soft_mask = None;
        inner
    }
}

//
//
pub(crate) struct Part {
    pub(crate) runs: Runs,
    pub(crate) ink: ifpdf_color::Ink,
    pub(crate) opm1: bool,
    pub(crate) look: Look,
    /// The pixels painted twice by the raster ([`ifpdf_raster::Work::double`]).
    pub(crate) double: u64,
    /// [`Device::uncut`] of the part.
    pub(crate) uncut: bool,
    /// The area of a part that a pattern paints, where `runs` are its pixels in H's rows.
    pub(crate) area: Option<super::tiles::Built>,
}

/// 'By the standard' records: the stroke alpha in the object's temporary group (ISO 32000-1
/// §11.6.4.4, Table 58; measurement G1–G3, K9–K15).
const STROKE_TEMP_CA: &str = "stroke: by the standard (ISO 32000-1 §11.6.4.4, Table 58): in the temporary group of the object (soft mask; overprint at a mode other than Normal) the stroke alpha is CA";
/// 'By the standard' record: `/SMask` missing `/G` leaves no active mask; gs still strokes with
/// `ca`, while the standard (ISO 32000-2 Table 57) uses `CA`.
pub(crate) const MASK_NO_G_STROKE_CA: &str = "stroke with /SMask missing /G: by the standard (ISO 32000-2 Table 57): with no active soft mask the stroke alpha is CA";
/// 'By the standard' record: an object under a state mask that gs has already dropped at a `Q`
/// ([`Built::gs_lost`]).
pub(crate) const MASK_AFTER_Q: &str = "soft mask: by the standard (ISO 32000-2 §8.4.2, §11.6.4.3): the mask stays in the graphics state after the Q of a deeper level where an object has used it";
/// 'By the standard' record of [`crate::Spent::ko_iso_zero`]: gs leaves such a pixel as it was.
/// Written from the count of the whole page: with a fill list the groups close in the bands.
///
pub(crate) const KO_ISO_ZERO: &str = "isolated group in a knockout group at an alpha other than 1: by the standard (ISO 32000-2 §11.4.6): where the group is painted with opacity 0 the initial backdrop shows";
/// A pixel that gs's row-by-row variant paints twice (a narrow cut-out narrower than a pixel: two
/// row segments touch it; measurement of step 5v, stand s112) — gs composes it twice; an object by
/// the standard — one alpha and one mode per pixel (ISO 32000-1 §11.3.3, §11.6.2).
pub(crate) const DOUBLE_PAINT: &str = "fill or stroke: by the standard (ISO 32000-1 §11.3.3, §11.6.2): a pixel touched by two segments of a line of the scanline painting (a narrow notch) is composed once";
/// The modes `Tr` 1, 2, 5, 6: the glyphs of a show overlapped where the show object and the glyph
/// objects give a different result (measurement of step 5g).
const TEXT_GLYPHS: &str = "text in modes 1, 2, 5, 6: by the standard (ISO 32000-1 §9.3.6, §9.3.8, §11.7.4.4) a glyph is its own object, fill and stroke by glyph";
/// The modes 2 and 6 with `op`, `OP` and `ca` = `CA` ≠ 1 (measurement of step 5g): over a painted
/// background gs does not apply the stroke (the stroke plates are as the background), over an empty
/// one — it applies it; a `B` path with the same state — applies it.
///
const TEXT_OP_GROUP: &str = "text in modes 2, 6 with op, OP and ca = CA ≠ 1: by the standard (ISO 32000-1 §11.7.4.4) an implicit non-knockout group, fill and stroke with CompatibleOverprint";
const FILL_STROKE_MASK_CA: &str = "fill and stroke by one operator: by the standard (ISO 32000-1 §11.7.4.4, §11.6.4.4): under a soft mask at ca ≠ CA a knockout group, fill with ca, stroke with CA";

/// A fill with a shading pattern in the shading's temporary group (`ca` ≠ 1 or a mode not
/// idempotent for shading; measurement of step 5g): gs loses the edge pixels — the coverage is cut
/// by a rectangle — and overprint; `sh` with the same clip draws as without a group.
///
pub(crate) const SHADING_PATTERN_GROUP: &str = "fill with a shading pattern at ca ≠ 1 or a mode that is not idempotent for a shading: by the standard (ISO 32000-1 §8.7.4.4, §11.7.4.3) the coverage is as for a fill, overprint works";

/// A fill with a shading pattern under a soft mask at a mode not idempotent for shading: gs
/// cuts what the pattern draws by the frame of the shading group.
///
pub(crate) const PATTERN_MASK_CUT: &str = "fill with a shading pattern under a soft mask at a mode that is not idempotent for a shading: by the standard (ISO 32000-1 §8.7.4.4) the coverage is as for a fill";

/// The `pdf.content` note of a fill and stroke by one operator (`B`, `B*`, `b`, `b*`, text `Tr` 2,
/// 6) under `/BM /CompatibleOverprint`: ISO 32000-2 11.6.3 allows only the names of Tables 134,
/// 135 (or an array of them). The object is drawn as two elementary objects, the fill and then the
/// stroke (11.7.4.4), each by the mode's arm of a lone `f` or `S`.
const FILL_STROKE_COMPATIBLE: &str = "fill and stroke by one operator with /BM \
     /CompatibleOverprint: the blend mode names none of ISO 32000-2 11.6.3, Tables 134 and 135: \
     drawn as the fill, then the stroke";

/// A soft mask whose group `/BBox` is turned or skewed under its effective matrix (`ISO 32000-2
/// §10.7.4, §11.6.5.1`): gs clips to the axis-aligned bounding box of the transformed `/BBox`,
/// while the standard clips to the transformed rectangle itself.
const MASK_EDGE_ROTATED: &str = "soft mask: by the standard (ISO 32000-2 §10.7.4, §11.6.5.1): a turned or skewed soft mask /BBox clips to the transformed rectangle, not its axis-aligned bounding box";

fn matrix_turned_or_skewed(m: &[f64; 6]) -> bool {
    let scale = m[0].abs().max(m[1].abs()).max(m[2].abs()).max(m[3].abs());
    let eps = 1e-6 * scale;
    (m[1].abs() > eps || m[2].abs() > eps) && (m[0].abs() > eps || m[3].abs() > eps)
}

/// 'By the standard' records of images: `/Mask` and the own `/SMask` against the state mask.
const MASK_OVER_STATE: &str = "image: by the standard (ISO 32000-1 §11.6.4.3): the /Mask of an image (a stream or a key) cancels the mask of the state";
const SMASK_OVER_STATE: &str = "image: by the standard (ISO 32000-1, Table 89, SMask): its own /SMask cancels the mask of the state only for the image";

/// The 'by the standard' record of an image under a soft mask of the state, with its own `/SMask`,
/// in a group under one or in the content of a mask, where the fit of gs paints other pixels or
/// takes other samples. Worded for a later object too, which gs does not fit.
///
pub(crate) const IMAGE_MASK_FIT: &str = "image: by the standard (ISO 32000-2 §10.7.4): under a soft mask of the state, with its own /SMask, and in the content of a mask, an image paints the pixels whose centres lie inside it";

/// 'By the standard' records: text under a state mask (ISO 32000-1 §9.3.8, §11.6.4.3 NOTE). gs puts
/// each show under a mask into its own group.
const TK_MASK: &str = "text: by the standard (ISO 32000-1 §9.3.8): at TK true and a soft mask each glyph is masked, a later one knocks out an earlier one";
/// A Type 3 `d0` glyph shown at `/TK false` with no soft mask in force at the show: its paints
/// compose as one knockout group, where gs composes them one by one (the overlap twice; at 16 bits
/// the rounding of one part too).
pub(crate) const GLYPH_D0_GROUP: &str = "text: by the standard (ISO 32000-2 §9.3.8, §11.4.6): at TK false a Type 3 d0 glyph is one elementary object, its paints compose as a knockout group, composited once";
const TK_FALSE_MASK: &str = "text: by the standard (ISO 32000-1 §9.3.8, §11.6.4.3 NOTE): at TK false and a soft mask each glyph is its own object under the mask, the overlap of glyphs of one show is masked twice";
/// The parts of one Type 3 glyph whose procedure runs neither `d0` nor `d1` before them (ISO
/// 32000-2 Table 110 requires one as its first operator), shown under a soft mask at `/TK false`:
/// no operator opens the glyph's knockout group ([`Device::compose_glyph_group`]).
const GLYPH_BARE_MASK: &str = "text: by the standard (ISO 32000-2 §9.6.4, Table 110, §11.6.4.3 NOTE): at TK false and a soft mask a Type 3 glyph with neither d0 nor d1 is not one object, each of its paints is its own object under the mask, their overlap is masked twice";

const NESTED_ET: &str = "text: by the standard (ISO 32000-1 §9.3.8): ET of a nested text (a Type 3 glyph, a form) does not release the TK group of the outer text";

/// How many last glyphs (their parts: for a fill with a stroke — two) under a mask the overlap
/// accounting remembers (for the `pdf.by_standard` record; an overlap with an earlier glyph gives
/// no record).
const OVERLAP_KEEP: usize = 256;

/// `BT…ET` of the region level `level` (§10).
struct TextLevel {
    level: usize,
    /// The `TK` group: the stack depth with it.
    group: Option<usize>,
    /// A show under a mask is running (until the event of its operator); the show number (grows at
    /// the show operator's event), the show has not started yet and the `TK` of the show.
    showing: bool,
    show: u32,
    fresh: bool,
    tk: bool,
    /// The `TK` group is open at `op` (gs will compose it in `CompatibleOverprint` — the error O8).
    co: bool,
    /// The glyphs under a mask: the show number, the glyph number, the frame and the segments — for
    /// the 'by the standard' record where the output differs from gs (an overlap of glyphs of
    /// different shows at `TK` true, of different glyphs of one show at `TK` false, or there of
    /// the parts of one Type 3 glyph outside a knockout group).
    /// The last — the bytes of the segment copy (the estimate before allocation).
    seen: std::collections::VecDeque<(u32, u64, PixelRect, Runs, u64)>,
    /// The bytes of the segments `seen` — into the compositor's `Work::memory`.
    ///
    bytes: u64,
}

impl TextLevel {
    /// Forget the glyphs `seen`; the bytes — to be released by the caller.
    fn forget(&mut self) -> u64 {
        self.seen.clear();
        std::mem::take(&mut self.bytes)
    }
}

/// A soft mask established in a `d0` Type 3 glyph procedure: drawn by the mask path outside
/// glyphs. The glyph inherits the state of the text-showing operator but the CTM (ISO 32000-2
/// §9.6.4), so the mask group starts from the text colour; painted into the group it is converted
/// into the group space (§11.6.6, Table 145, `CS`) and then into luminosity (§11.6.5.1). gs puts
/// the first component of the device colour into the mask (K 153 for `0.6 0 0 0 k` where the
/// standard and the same mask outside a glyph give 208); where the glyph or the mask content sets
/// its own colour gs agrees. The note is written for every such mask: telling the two apart needs
/// per-glyph colour tracking.
///
const GLYPH_MASK_STANDARD: &str = "soft mask in a Type 3 d0 glyph: by the standard (ISO 32000-2 §9.6.4, §11.6.5.1, §11.6.6) the text colour inherited by the mask group is converted into the group colour space and into luminosity";

/// The note of a paint in a `d0` glyph under a mask the glyph set itself inside a show under a
/// mask at `/TK false` ([`Device::glyph_own_mask_note`]).
const GLYPH_OWN_MASK: &str = "text: by the standard (ISO 32000-2 §9.3.8, §11.6.5.1): a paint of a Type 3 d0 glyph under a soft mask the glyph sets itself takes that mask only, its glyph's group composited at mask 1, not under the show's soft mask";

/// The searches of [`Device::first_open`] and [`Compose::may_search`] together, one for both where
/// both ask: one walks all rows of a clip, and 4 give every note of a mask that all of them would on
/// 60,000 random pages of each of two shapes.
const SEARCHES: u32 = 4;

/// The built state mask.
struct Built {
    mask: Option<Mask>,
    /// The `q` level at `gs`.
    set: usize,
    /// The level where the first object took the mask.
    used: Option<usize>,
    /// Dropped at a `Q` in gs: used deeper than `set`, and that level has closed. The mask serves
    /// all the same, unless `Rules::gs_mask_lost`.
    gs_lost: bool,
    /// Dropped here: `gs_lost` under `Rules::gs_mask_lost`.
    lost: bool,
    /// An object past the window may be its first user, and no search was made for it: the notes
    /// that hang on `used` are not given ([`MASK_AFTER_Q`], [`MASK_OVER_STATE`]).
    unsure: Cell<bool>,
}

/// What a region opened.
enum Open {
    Nothing {
        depth: usize,
    },
    Group {
        depth: usize,
        mask: Option<usize>,
        convert: Option<BufferConvert>,
        target: Target,
    },
    Mask {
        depth: usize,
        holder: Weak<SoftMask>,
        alpha: bool,
        transfer: Transfer,
        target: Target,
    },
}

/// An image in the compositor (step 5; §7.2, §7.3, §8.6, §9): the painting of each segment and what
/// to close at the end.
struct Marking {
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    /// Overprint: `Some(opm1)`.
    overprint: Option<bool>,
    close: Close,
    /// An image or stencil with `op` under a mask: the set of drawn and the close.
    image: Option<ImageOp>,
    /// The gs mode: the gs shading group frame for a fill with a pattern — outside it the
    /// object's segments are not painted.
    cut: Option<PixelRect>,
    /// The value of its [`SpanInk::Planes`] on the screen input ([`Compose::screen_input`]).
    screen: ScreenValue,
}

/// The 16-bit value a paint gives the screen input of a 1-bit device: the producer of the paint
/// chooses it (`image::screen_value` for an image, the same inside a coloured tiling cell).
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScreenValue {
    /// Fills, strokes, glyphs, stencil masks, shadings and tiling patterns (any such paint inside
    /// a coloured tiling cell too), images of 1, 2, 4 and 16 bits, and the 8-bit images that take
    /// the fill level of their number (RGB, CMYK, Separation and DeviceN on the `tiffsep1` plates;
    /// Separation and DeviceN on `pngmono`, `pbmraw`): `quant::screen_w` of its cv, the level of
    /// the 16-bit colour.
    Solid,
    /// The other 8-bit images (Gray and `Indexed` everywhere, RGB and CMYK on `pngmono`,
    /// `pbmraw`), and the images that rule B turns into bytes: 257 · `eight`(cv), its 8-bit
    /// sample.
    Eight,
    /// An [`ScreenValue::Eight`] image on the `tiffsep1` plates that gs screens by its 8-bit
    /// plate byte (`image::screen_value` holds the gate): the code of `eight`(cv)
    /// ([`ifpdf_plates::Screen::byte_code`]), which the plate screen decodes.
    ///
    Code,
}

impl ScreenValue {
    /// The screen input of cv; `eight` — [`Compose::eight`].
    pub(crate) fn of(self, cv: u16, eight: fn(u16) -> u8) -> u16 {
        match self {
            ScreenValue::Solid => screen_w(cv),
            ScreenValue::Eight => 257 * u16::from(eight(cv)),
            ScreenValue::Code => ifpdf_plates::Screen::byte_code(eight(cv)),
        }
    }
}

/// [`ifpdf_color::quant::screen_w`] of `cv` by a table of all 65,536 values built once: the
/// screen input maps every pixel of a shading row, of a tiling cell and of a fill of the 16-bit
/// plates.
pub(crate) fn screen_w(cv: u16) -> u16 {
    static TABLE: OnceLock<Box<[u16]>> = OnceLock::new();
    let table = TABLE.get_or_init(|| (0..=u16::MAX).map(ifpdf_color::quant::screen_w).collect());
    table.get(usize::from(cv)).copied().unwrap_or(cv)
}

#[cfg(test)]
mod screen_value_tests {
    use super::{ScreenValue, screen_w};

    /// No fill and no ungated 8-bit image writes a code: the 256 codes avoid `screen_w` of
    /// every 16-bit value (every [`ScreenValue::Solid`] value) and every 257·s (every
    /// [`ScreenValue::Eight`] value), so the plate screen reads each value as it was
    /// written.
    #[test]
    fn codes_avoid_values() {
        let mut taken = vec![false; 65_536];
        for v in 0..=u16::MAX {
            taken[usize::from(screen_w(v))] = true;
        }
        for s in 0..=255u8 {
            taken[usize::from(
                ScreenValue::Eight.of(257 * u16::from(s), ifpdf_color::quant::eight),
            )] = true;
        }
        for b in 0..=255u8 {
            let code = ScreenValue::Code.of(257 * u16::from(b), ifpdf_color::quant::eight);
            assert_eq!(ifpdf_plates::Screen::code_byte(code), Some(b), "byte {b}");
            assert!(
                !taken[usize::from(code)],
                "the code {code} of byte {b} is a value"
            );
        }
    }
}

/// An image or stencil with `op` under a mask — its own `/SMask` or a state mask: the set of
/// drawn segments and how to close the group.
struct ImageOp {
    /// The union of the drawn channels of the segments in the channels of the top buffer (group).
    seen: Vec<bool>,
    /// The channels of the group's parent.
    parent: Layout,
    /// OPM 1 in CMYK (spot colourants are not drawn; for a stencil — as for a fill).
    opm1: bool,
    /// A group is closed by R1 — as an elementary object with overprint (`op` is in effect, the
    /// inner group — Normal); otherwise — as before (by all channels).
    close: bool,
    /// The gs error O12 applies to the group: its own `/SMask` in the gs overprint space.
    gs_co: bool,
    /// R2 by the standard: an outer non-isolated group with a mode and `ca` — close after.
    outer: bool,
    /// A state mask (R3): a record if the set of drawn is not all the channels.
    state_note: bool,
}

impl ImageOp {
    /// The set of drawn in the parent's channels (OPM 1 taken into account); `None` — empty or all
    /// channels: there are no undrawn ones, closing by all channels gives the same.
    fn drawn(&self) -> Option<Vec<bool>> {
        let parent = self.parent;
        let process = usize::from(parent.process);
        let own = self.seen.len().saturating_sub(parent.spots);
        let any = self.seen.iter().take(own).any(|&d| d);
        let mut out: Vec<bool> = (0..process)
            .map(|p| {
                if own == process {
                    self.seen.get(p).copied().unwrap_or(false)
                } else {
                    any
                }
            })
            .collect();
        out.extend((0..parent.spots).map(|i| {
            !(self.opm1 && process == 4) && self.seen.get(own + i).copied().unwrap_or(false)
        }));
        let all = out.iter().all(|&d| d);
        (!all && out.iter().any(|&d| d)).then_some(out)
    }
}

enum Close {
    Nothing,
    /// A temporary group: with a state mask (the record index) or without.
    Group(Option<usize>),
    /// A group of an image with its own `/SMask`: the mask, the m₈ of `/Matte` by the channels of
    /// the group buffer, the conversion of the group to the parent's space and the target before
    /// the group.
    Own(Own),
}

struct Own {
    mask: Mask,
    /// [`OwnMask::least`].
    least: Option<Box<Mask>>,
    /// The m₁₆ of `/Matte` (8 bit — ≫ 8 at composition).
    matte: Option<Vec<u16>>,
    convert: Option<BufferConvert>,
    target: Target,
}

/// How [`Blend::pop_between`] closes a group: the greatest and the least mask, `state`, `co`,
/// `(light, beneath)`.
type Between<'a> = (
    (Option<&'a Mask>, Option<&'a Mask>),
    bool,
    Option<(Vec<bool>, bool)>,
    (bool, bool),
);

fn pop_between(stack: Option<&mut Blend>, ends: Between<'_>, work: &mut Work) -> Result<(), Error> {
    match stack {
        Some(stack) => stack.pop_between(ends, work).map_err(blend_error),
        None => Ok(()),
    }
}

/// The own mask of an image (§8.6): the ready mask and `/Matte`.
pub(crate) struct OwnMask {
    pub(crate) mask: Mask,
    /// The least values of the mask's samples in each pixel, `mask` the greatest; `None`: the
    /// same.
    pub(crate) least: Option<Box<Mask>>,
    /// The m₁₆ of `/Matte` by the channels of the group buffer: ⌊65535·v + ½⌋ (8 bit — ≫ 8).
    pub(crate) matte: Option<Vec<u16>>,
    /// The image group of the `/Matte`, built once by [`Device::matte_group`].
    pub(crate) group: MatteGroup,
}

/// The image group of a `/Matte` image: built before the image draws, once (the buffer link
/// counts events), and handed to [`Device::compose_image_begin`].
pub(crate) enum MatteGroup {
    /// No group: no `/Matte`, or no buffer space to hold one in.
    Unneeded,
    /// The image space under the top buffer and the link of its buffer into it (`None`: one
    /// profile).
    Built(GroupSpace, Option<BufferConvert>),
}

/// The conversion of `ifpdf-blend` through the link of the `ifpdf-color` buffer.
struct Through<'a> {
    link: &'a BufferConvert,
    wide: &'a mut Vec<u16>,
    out: &'a mut Vec<u16>,
    failed: &'a mut bool,
}

impl Convert<u8> for Through<'_> {
    fn convert(&mut self, _from: u8, _to: u8, src: &[u8], dst: &mut [u8]) {
        if self.link.convert(src, dst, self.wide, self.out).is_err() {
            *self.failed = true;
            dst.fill(0);
        }
    }
}

impl Convert<u16> for Through<'_> {
    fn convert(&mut self, _from: u8, _to: u8, src: &[u16], dst: &mut [u16]) {
        if self.link.convert16(src, dst).is_err() {
            *self.failed = true;
            dst.fill(0);
        }
    }
}

/// The work `work` — into the page's count before it; beyond the limit — `Limit` `work`.
fn charge_work(spent: &mut crate::Spent, limits: &crate::Limits, work: u64) -> Result<(), Error> {
    spent.work = spent.work.saturating_add(work);
    if spent.work > limits.work {
        return Err(Error::Limit {
            what: "work",
            need: spent.work,
            limit: limits.work,
        });
    }
    Ok(())
}

/// Rows in the frame.
fn rows_of(rect: &PixelRect) -> u64 {
    (i64::from(rect.y1) - i64::from(rect.y0)).max(0) as u64
}

fn blend_error(error: ifpdf_blend::Error) -> Error {
    match error {
        ifpdf_blend::Error::Limit { what, need, limit } => Error::Limit { what, need, limit },
        ifpdf_blend::Error::Order(what) => Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("compositor: {what}"),
        )),
    }
}

/// The `/BM` mode of the state (R3 item 5): a name — the mode (`Compatible` — Normal; an unknown
/// one is already rejected by the interpreter); an array — the first known name, otherwise Normal
/// (§11.3.5).
pub(crate) fn mode_of(blend: &Object) -> Mode {
    match blend {
        Object::Name(name) => Mode::from_name(name.as_bytes()).unwrap_or(Mode::Normal),
        Object::Array(items) => items
            .iter()
            .filter_map(Object::as_name)
            .find_map(|name| {
                Mode::from_name(name).filter(|mode| *mode != Mode::CompatibleOverprint)
            })
            .unwrap_or(Mode::Normal),
        _ => Mode::Normal,
    }
}

/// The operation for which the flag 'transparent painting' is decided ([`variant`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Op {
    Fill,
    Stroke,
    /// The fill in `B`, `b`.
    FillOfB,
    /// The stroke in `B`, `b`.
    StrokeOfB,
}

/// The fill variant of an object in the compositor — the gs flag 'transparent painting'
/// (measurement of step 5v): row by row — if `ca` or `CA` ≠ 1 (in `f32`, both at any operation),
/// the mode is not Normal, Compatible, Darken, Lighten or the overprint flag of its own operation
/// at DeviceGray, DeviceCMYK, Separation, DeviceN. A soft mask does not give the flag: the object
/// is in a temporary group with alphas 1, the mode remains. `B`, `b` — by parts: without a group
/// (alphas 1, Normal) both without the flag; in an overprint group (`op` and `OP`, `ca` = `CA`)
/// both with the flag; in a knockout one the fill — by `ca`, `CA`, the mode and `op`, the stroke —
/// by `CA`, the mode and `OP`, the flags — without a check of the space. The reference is drawn in
/// one pass (`-dMaxBitmap`): the band rule (§17.1, the fill's flag for the whole `B`) is not
/// repeated.
///
pub(crate) fn variant(state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
    variant_of(state, op, false, true)
}

/// The fill variant of a glyph path on the compositor device: a FreeType outline (`Tr` 0, 4) — as a
/// fill, a stroke (1, 5) — as a stroke, modes 2 and 6 — the parts of `B`, but the overprint flag of
/// its own operation gives the flag to the fill and stroke of a glyph only in mode Darken or
/// Lighten: with Normal — no (`op`, `OP` at OPM 0 and 1 — as without them, with Darken — as `ca` ≠
/// 1). The parts of `B` — by the rule of [`variant`] (also there: `/ca 0.9999999 /OP true` gives
/// the stroke the flag).
///
pub(crate) fn text_variant(state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
    variant_of(state, op, true, true)
}

/// `overprint` — the flags `op`, `OP` give the flag; false — as without them.
fn variant_of(state: &GState<'_>, op: Op, text: bool, overprint: bool) -> ifpdf_raster::Variant {
    let mode = mode_of(&state.blend);
    let (ca, sa) = if state.soft_mask.is_some() {
        (1.0, 1.0)
    } else {
        (unit(state.alpha.fill), unit(state.alpha.stroke))
    };
    let blends = !matches!(mode, Mode::Normal | Mode::Darken | Mode::Lighten);
    let (fill_op, stroke_op) = if overprint {
        (state.overprint.fill, state.overprint.stroke)
    } else {
        (false, false)
    };
    let alpha = ca != 1.0 || sa != 1.0;
    // Glyph: the overprint flag only in a mode other than Normal (Darken, Lighten).
    let own_op = !text || mode != Mode::Normal;
    let transparent = match op {
        Op::Fill => alpha || blends || (own_op && fill_op && overprint_space(&state.fill.space)),
        Op::Stroke => {
            alpha || blends || (own_op && stroke_op && overprint_space(&state.stroke.space))
        }
        Op::FillOfB | Op::StrokeOfB => {
            if !alpha && mode == Mode::Normal {
                false
            } else if fill_op && stroke_op && ca == sa {
                true
            } else if op == Op::FillOfB {
                alpha || blends || fill_op
            } else {
                sa != 1.0 || blends || stroke_op
            }
        }
    };
    if transparent {
        ifpdf_raster::Variant::Transparent
    } else {
        ifpdf_raster::Variant::Opaque
    }
}

/// Painting a pixel again changes the result: the alpha or shape of the object is not 1, or the
/// mode is not Normal, Darken, Lighten, `CompatibleOverprint` (a copy of the drawn channels).
fn repeat_changes(alpha: Alpha, shape: Alpha, mode: Mode, sixteen: bool) -> bool {
    !alpha.full_at(sixteen)
        || !shape.full_at(sixteen)
        || !matches!(
            mode,
            Mode::Normal | Mode::Darken | Mode::Lighten | Mode::CompatibleOverprint
        )
}

/// `ca` in `f32`, clamped to [0, 1] (§3.2; out of range — G of the interpreter).
fn unit(value: f64) -> f32 {
    if value.is_nan() {
        return 1.0;
    }
    (value.clamp(0.0, 1.0)) as f32
}

/// The thresholds of a non-decreasing `eight`: `th[0]` = 0, `th[256]` = 65 536, and `th[v]` for v
/// 1 to 255 the smallest c16 with `eight(c16) ≥ v` (65 536 where none), by binary search. So
/// `eight(c16) ≥ v` iff `c16 ≥ th[v]`. The compositor's `eight` is [`ifpdf_color::quant::eight`]
/// or [`ifpdf_color::quant::device_eight`], both non-decreasing.
pub(crate) fn eight_thresholds(eight: fn(u16) -> u8) -> Box<[u32; 257]> {
    let mut th = Box::new([0u32; 257]);
    for (v, slot) in th.iter_mut().enumerate() {
        let v = v as u32;
        let (mut lo, mut hi) = (0u32, 65_536u32);
        if v == 0 {
            hi = 0;
        }
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if u32::from(eight(mid as u16)) >= v {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        *slot = lo;
    }
    th
}

/// The `/BBox` frame × the matrix in pixels, moved by the whole pixels `shift`: ⌊⌋/⌈⌉ and the
/// intersection with the page (§2.3).
fn device_rect(
    bbox: &ifpdf_model::Rect,
    m: &[f64; 6],
    shift: (i32, i32),
    width: u32,
    height: u32,
) -> Rect {
    device_rect_by(bbox, m, shift, width, height, |v| v)
}

/// [`device_rect`] with the edges of the frame passed through `edge` before ⌊⌋/⌈⌉.
fn device_rect_by(
    bbox: &ifpdf_model::Rect,
    m: &[f64; 6],
    shift: (i32, i32),
    width: u32,
    height: u32,
    edge: impl Fn(f64) -> f64,
) -> Rect {
    let corners = [
        (bbox.left, bbox.bottom),
        (bbox.right, bbox.bottom),
        (bbox.left, bbox.top),
        (bbox.right, bbox.top),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in corners {
        let (dx, dy) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        if !dx.is_finite() || !dy.is_finite() {
            return Rect::default();
        }
        x0 = x0.min(dx);
        y0 = y0.min(dy);
        x1 = x1.max(dx);
        y1 = y1.max(dy);
    }
    let clamp = |v: f64, by: i32, hi: u32| (v + f64::from(by)).clamp(0.0, f64::from(hi)) as u32;
    Rect::new(
        clamp(edge(x0).floor(), shift.0, width),
        clamp(edge(y0).floor(), shift.1, height),
        clamp(edge(x1).ceil(), shift.0, width),
        clamp(edge(y1).ceil(), shift.1, height),
    )
}

//
fn overprint_space(space: &ColorSpace) -> bool {
    matches!(
        space,
        ColorSpace::DeviceGray
            | ColorSpace::DeviceCMYK
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. }
    )
}

/// An object with `op` outside the overprint spaces in a mode other than Normal: without a
/// temporary group, with its own mode and without overprint. With spot colourants — by the
/// standard (ISO 32000-1 §11.7.4.3, Table 149): a temporary non-isolated group with
/// `CompatibleOverprint` inside; gs keeps the spot colourant (measurement M4: Screen, Luminosity)
/// — `pdf.by_standard`.
const PLAIN_SPOTS: &str = "op at a mode other than Normal outside the overprint spaces with spot colourants: by the standard (ISO 32000-1 §11.7.4.3, Table 149) a temporary non-isolated group with CompatibleOverprint";

/// The record `pdf.by_standard` — an image with `op` and its own `/SMask` outside the gs overprint
/// space with spot colourants (kind `image_smask_op_space`).
pub(crate) const IMAGE_SMASK_OP_SPACE: &str = "image with op and its own /SMask outside the overprint spaces with spot colourants: by the standard (ISO 32000-1 §11.7.4.3 NOTE 2, Table 149) the spot colourants are kept";

/// A record — an image with `op` and its own `/SMask` in the gs overprint space in a mode other
/// than Normal (kind `image_smask_op_mode`).
pub(crate) const IMAGE_SMASK_OP_MODE: &str = "image with op and its own /SMask at a mode other than Normal: by the standard (ISO 32000-1 §11.7.4.3) an implicit non-isolated group with CompatibleOverprint, composed by the mode of the state";

/// A record — an image or stencil mask with `op` under a state mask, the set of drawn channels
/// is not all channels (kind `image_state_mask_op`).
pub(crate) const IMAGE_STATE_MASK_OP: &str = "image or stencil mask with op under a soft mask of the state: by the standard (ISO 32000-1 §11.6.4.3, §11.7.4.3) overprint works";

/// The process colour space of the object (ISO 32000-1 Table 149, 'any process colour space';
/// Indexed — by its base, §11.7.4.3 NOTE 2): with `op` all process colourants are drawn.
fn process_space(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } | ColorSpace::Pattern { .. } => {
            false
        }
        ColorSpace::Indexed { base, .. } => process_space(base),
        _ => true,
    }
}

fn plain_mode(space: &ColorSpace, mode: Mode) -> bool {
    !matches!(mode, Mode::Normal | Mode::CompatibleOverprint) && !overprint_space(space)
}

/// `B`, `b` in the implicit group of ISO 32000-1 §11.7.4.4 or in the temporary group of a mask by
/// the state alone: without them — `ca` = `CA` = 1, Normal, no mask (as
/// [`Device::compose_fill_stroke`]). The whole answer is [`Device::fill_stroke_grouped`].
fn state_grouped(state: &GState<'_>) -> bool {
    state.soft_mask.is_some()
        || unit(state.alpha.fill) != 1.0
        || unit(state.alpha.stroke) != 1.0
        || mode_of(&state.blend) != Mode::Normal
}

/// The mode in which a shading is drawn directly, without a temporary group: painting the same
/// colour again does not change the result.
fn shading_idempotent(mode: Mode) -> bool {
    matches!(
        mode,
        Mode::Normal
            | Mode::Darken
            | Mode::Lighten
            | Mode::Luminosity
            | Mode::Hue
            | Mode::Saturation
            | Mode::Color
    )
}

/// The colour of an object's segment: the 16-bit values of the device planes (one per segment,
/// process colourants from 0, spot colourants from 4) or the 8-bit values of the top buffer per
/// pixel (its channels in a row, [`Compose::span_channels`]).
pub(crate) enum SpanInk<'a> {
    Planes(&'a [u16]),
    Row(&'a [u8]),
    /// The same, the 16-bit values of the buffer (stack `D16`).
    Row16(&'a [u16]),
}

/// The colour of an object in the samples of the stack by c16: 8 bit — `eight` of the top buffer
/// ([`Compose::eight`]: cv ≫ 8, for the buffer of an RGB or gray device — rounding), 16 bit — cv as
/// is.
fn fill_ink(
    (sixteen, eight): (bool, fn(u16) -> u8),
    ink: &mut Vec<u8>,
    ink16: &mut Vec<u16>,
    cv: impl Iterator<Item = u16>,
) {
    if sixteen {
        ink16.clear();
        ink16.extend(cv);
    } else {
        ink.clear();
        ink.extend(cv.map(eight));
    }
}

/// The constant colour of an object ([`fill_ink`]) of the bit depth of the stack.
fn const_paint<'a>(sixteen: bool, ink: &'a [u8], ink16: &'a [u16]) -> Paint<'a> {
    if sixteen {
        Paint::Const16(ink16)
    } else {
        Paint::Const8(ink)
    }
}

/// The ink of an object's planes `values` ([`SpanInk::Planes`]) in the top buffer's `process` and
/// `spots` channels into the scratch `ink`, `ink16` ([`fill_ink`]); on the screen input the value
/// the producer chose. Shared by [`Compose::object_span`] and the entries of an image row command.
///
fn plane_ink(
    depth: (bool, fn(u16) -> u8),
    screen: Option<ScreenValue>,
    (ink, ink16): (&mut Vec<u8>, &mut Vec<u16>),
    values: &[u16],
    (process, spots): (usize, usize),
) {
    let cv = values
        .iter()
        .take(process)
        .copied()
        .chain((0..spots).map(|i| values.get(4 + i).copied().unwrap_or(0)));
    fill_ink(depth, ink, ink16, cv);
    if let Some(screen) = screen {
        let eight = depth.1;
        for v in ink16.iter_mut() {
            *v = screen.of(*v, eight);
        }
    }
}

/// The overprint drawn set (§9.2) of the object's drawn planes `drawn` in the top buffer's
/// `process` and `spots` channels, into `out`: `false` — no channel is drawn (the object marks
/// nothing). Shared by [`Compose::object_span`] and the image row command.
fn drawn_set(out: &mut Vec<bool>, process: usize, spots: usize, drawn: &[bool]) -> bool {
    let is_drawn = |plane: usize| drawn.get(plane).copied().unwrap_or(false);
    out.clear();
    if process == 4 {
        out.extend((0..4).map(is_drawn));
    } else {
        let any = (0..4).any(is_drawn);
        out.extend((0..process).map(|_| any));
    }
    out.extend((0..spots).map(|i| is_drawn(4 + i)));
    out.iter().any(|&d| d)
}

/// [`ImageOp::seen`] joined with the drawn planes `drawn` of a segment in the top buffer's
/// `process` and `spots` channels. Shared by [`Compose::object_span`] and the image row
/// command.
fn image_seen(seen: &mut Vec<bool>, process: usize, spots: usize, drawn: &[bool]) {
    let is_drawn = |plane: usize| drawn.get(plane).copied().unwrap_or(false);
    let n = process + spots;
    if seen.len() != n {
        seen.clear();
        seen.resize(n, false);
    }
    let any = (0..4).any(is_drawn);
    for (p, seen) in seen.iter_mut().enumerate() {
        *seen |= if p >= process {
            is_drawn(4 + p - process)
        } else if process == 4 {
            is_drawn(p)
        } else {
            any
        };
    }
}

/// The columns a segment of a started object keeps on its device row ([`Compose::object_span`]):
/// the rows and columns of the compositor, in the gs mode the frame of the shading group (rows
/// outside it are skipped, a segment is cut to it).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ObjectWindow {
    width: i32,
    height: i32,
    cut: Option<PixelRect>,
}

impl ObjectWindow {
    /// The columns `[lo, hi)` of device row `y`; `None` — the row is skipped.
    pub(crate) fn of(&self, y: i32) -> Option<(i32, i32)> {
        if y < 0 || y >= self.height {
            return None;
        }
        match self.cut {
            Some(f) if y < f.y0 || y >= f.y1 => None,
            Some(f) => Some((f.x0.max(0), f.x1.min(self.width))),
            None => Some((0, self.width)),
        }
    }
}

/// What an image row command needs of the compositor for a draw: the started object's
/// [`ObjectWindow`], the top level's frame of the recorder and whether the object collects
/// [`ImageOp::seen`]. Constant during the draw: no group is pushed or popped between its
/// segments.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowFrame {
    pub(crate) window: ObjectWindow,
    pub(crate) top: PixelRect,
    pub(crate) image_op: bool,
}

/// The smallest rectangle covering both (an empty one does not count).
fn cover(a: &Rect, b: &Rect) -> Rect {
    if a.is_empty() {
        return *b;
    }
    if b.is_empty() {
        return *a;
    }
    Rect::new(
        a.x0.min(b.x0),
        a.y0.min(b.y0),
        a.x1.max(b.x1),
        a.y1.max(b.y1),
    )
}

/// The frame of the segments: the smallest rectangle.
/// The frame of what two sets drew (the implicit group of the fill and stroke of a glyph).
pub(crate) fn drawn_frame(a: &Runs, b: &Runs) -> Rect {
    cover(&runs_rect(a), &runs_rect(b))
}

/// Painting an object again (the fill `fill`, the stroke `stroke`) changes the result: the alpha of
/// its part ≠ 1 or the mode is not Normal, Darken, Lighten (overprint — `CompatibleOverprint`, a
/// copy of the drawn channels).
pub(crate) fn text_repeat_changes(state: &GState<'_>, fill: bool, stroke: bool) -> bool {
    (fill && unit(state.alpha.fill) != 1.0)
        || (stroke && unit(state.alpha.stroke) != 1.0)
        || !matches!(
            mode_of(&state.blend),
            Mode::Normal | Mode::Darken | Mode::Lighten
        )
}

/// Pixels in the segments.
fn runs_area(runs: &Runs) -> u64 {
    runs.rows()
        .flat_map(|(_, spans)| spans.iter())
        .map(|&[a, b]| u64::from(b.saturating_sub(a).max(0) as u32))
        .sum()
}

fn runs_rect(runs: &Runs) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (row, spans) in runs.rows() {
        for &[a, b] in spans {
            if a < b {
                x0 = x0.min(a);
                x1 = x1.max(b);
                y0 = y0.min(row);
                y1 = y1.max(row + 1);
            }
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return Rect::default();
    }
    let u = |v: i32| v.max(0) as u32;
    Rect::new(u(x0), u(y0), u(x1), u(y1))
}

impl Compose {
    /// Page compositor: `sixteen` gives 16-bit plates (the `D16` stack), `gs` the gs mode
    /// (`Options::gs_mode`: `Rules::GS`, the 16-bit gs errors repeated); `softlight16_gs` is the
    /// rollback `Rollback::softlight16_iso` (16-bit SoftLight by §16.4 in the work too);
    /// `luminosity_gs` is kind `luminosity` in `Options::color_gs`: the gs integer rule of the
    /// non-separable modes (`Rules::luminosity_int`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        width: u32,
        height: u32,
        spots: usize,
        memory: u64,
        pixels: u64,
        sixteen: bool,
        gs: bool,
        (softlight16_gs, luminosity_gs): (bool, bool),
        sink: Option<crate::list::Sink>,
    ) -> Compose {
        let mut rules = if gs { Rules::GS } else { Rules::ENGINE };
        rules.gs_softlight16 |= softlight16_gs;
        rules.luminosity_int |= luminosity_gs;
        Compose {
            stack: None,
            sink,
            sum_lost: false,
            sixteen,
            rules,
            gs_mode: gs,
            image_drawn_close: 0,
            work: Work::new(memory, pixels),
            spots,
            width,
            height,
            output: GroupSpace::output(),
            device: None,
            plain: false,
            glyph_bitmap: false,
            screen: false,
            eight: ifpdf_color::quant::eight,
            thresholds: None,
            sealed: false,
            spaces: Vec::new(),
            opens: Vec::new(),
            level: 0,
            depth: 0,
            masks: Live::new(),
            deeper: BTreeSet::new(),
            #[cfg(test)]
            lowered: 0,
            op_seen: false,
            pattern_group: false,
            pattern_mask_cut: false,
            page_convert: None,
            repairs: Vec::new(),
            unmodeled: Vec::new(),
            page_cs_dropped: false,
            glyph_groups: Vec::new(),
            standard: Vec::new(),
            content: Vec::new(),
            repaired: Vec::new(),
            convert_failed: false,
            object: None,
            after_own: Live::new(),
            texts: Vec::new(),
            searches: Cell::new(0),
            own_light: None,
            glyph: 0,
            ink: Vec::new(),
            ink16: Vec::new(),
            drawn: Vec::new(),
            last_drawn: Vec::new(),
            last_unsure: std::cell::Cell::new(false),
            last_opm1: false,
            wide: Vec::new(),
            out: Vec::new(),
        }
    }

    fn page(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// An RGB or gray device: the page buffer without a group — in `output`
    /// ([`ifpdf_color::Converter::output_space`]), the output — the device channels and, with
    /// `alpha`, the alpha ([`Stack::finish_device`]).
    pub(crate) fn set_device(&mut self, output: GroupSpace, alpha: bool, plain: bool) {
        self.device = Some((output.channels() as u8, alpha));
        self.output = output;
        self.plain = plain;
    }

    /// A page of a CMYK device composed under a proof profile: the page buffer without a group
    /// space of its own is in `space`, and `back` takes it to the plates. A page group with a
    /// space of its own replaces both.
    pub(crate) fn set_proof(&mut self, space: GroupSpace, back: BufferConvert) {
        self.output = space;
        self.page_convert = Some(back);
    }

    /// The CMYK page buffer of a page where gs does not turn its compositor on; on an RGB or gray
    /// device — [`Compose::set_device`].
    pub(crate) fn set_plain(&mut self, on: bool) {
        self.plain = on;
    }

    /// The gs compositor is not enabled on the page (`Head::gs_raster` is false): the engine
    /// alone composes, or the buffer is only the buffer of an RGB or gray device; the raster — as
    /// without a compositor.
    pub(crate) fn plain(&self) -> bool {
        self.plain
    }

    /// The CMYK page buffer keeps the glyph bitmap of a page without the compositor
    /// (`Options::glyph_bitmap_in_compositor`); not read on the buffer of an RGB or gray device
    /// ([`Compose::set_device`]), which keeps its bitmap anyway.
    ///
    pub(crate) fn set_glyph_bitmap(&mut self, on: bool) {
        self.glyph_bitmap = on;
    }

    /// A glyph — an outline with the 'centre' fill (compositor rule T1): only on the CMYK page
    /// buffer of the separation class. ISO 32000-2 §10.7.4 does not specify the glyph raster
    /// algorithm, and gs 10.08 splits by device: the separation devices (`tiffsep`, `tiffsep1`,
    /// `psdcmyk`, `psdcmyk16`) fill the glyph path; the CMYK composite devices (`tiff32nc`,
    /// `pamcmyk32`, `tiffscaled32`, …) keep the bitmap of a page without the compositor
    /// ([`Compose::set_glyph_bitmap`]); on an RGB or gray device a glyph is always a bitmap (gs on
    /// `png16m` and `pnggray`). On a page where gs does not turn its compositor on
    /// (`Head::gs_raster` is false) every class keeps the bitmap: the engine alone composes there,
    /// and gs fills no outline. The flag [`Compose::plain`] (the stroke fill variant) is not
    /// changed by this: a stroke with `/CA` on a page with transparency and on `png16m` —
    /// 'transparent painting'.
    ///
    pub(crate) fn glyph_outline(&self) -> bool {
        self.device.is_none() && !self.glyph_bitmap
    }

    /// cv → 8 bit of the top buffer ([`ifpdf_color::Converter::eight`] at its target).
    pub(crate) fn eight(&self) -> fn(u16) -> u8 {
        self.eight
    }

    /// cv → 8 bits of a shading's sample in the top buffer: [`Compose::eight`], except in the
    /// buffer of an isolated group nested in a soft mask, where a shading keeps `cv >> 8`
    /// ([`ifpdf_color::quant::eight`]) while flat fills round. `Some` only there: the runs'
    /// thresholds of [`Compose::thresholds`] belong to [`Compose::eight`].
    ///
    ///
    ///
    pub(crate) fn shading_eight(&self) -> Option<fn(u16) -> u8> {
        matches!(self.spaces.last(), Some(Some(space)) if space.is_mask())
            .then_some(ifpdf_color::quant::eight as fn(u16) -> u8)
    }

    /// The conversion target changed: `eight` — [`ifpdf_color::Converter::eight`] of the new
    /// target.
    pub(crate) fn set_eight(&mut self, eight: fn(u16) -> u8) {
        self.eight = eight;
        self.thresholds = None;
    }

    /// The thresholds of [`Compose::eight`] ([`eight_thresholds`]), built on the first call after
    /// the compositor's construction or [`Compose::set_eight`].
    pub(crate) fn thresholds(&mut self) -> &[u32; 257] {
        let eight = self.eight;
        self.thresholds
            .get_or_insert_with(|| eight_thresholds(eight))
    }

    /// The fill list: the unfinished window — to the bands.
    pub(crate) fn flush(&mut self) {
        if let Some(Blend::List(recorder)) = self.stack.as_mut() {
            recorder.flush();
        }
        if let Some(sink) = self.sink.as_mut() {
            sink.flush();
        }
    }

    /// The fill list: the stack — as a command record — to the bands.
    pub(crate) fn set_sink(&mut self, sink: crate::list::Sink) {
        self.sink = Some(sink);
    }

    /// The sink before the page starts: a page record captures through it and a served render
    /// replays through it.
    pub(crate) fn sink_mut(&mut self) -> Option<&mut crate::list::Sink> {
        self.sink.as_mut()
    }

    /// Phase A's state out of the compositor: its work, the seal, the image count; the
    /// budgets stay.
    pub(crate) fn take_a(&mut self) -> StateA {
        let empty = Work {
            shared: self.work.shared.clone(),
            ..Work::new(self.work.memory_limit, self.work.pixels_limit)
        };
        StateA {
            work: std::mem::replace(&mut self.work, empty),
            sealed: std::mem::take(&mut self.sealed),
            image_drawn_close: std::mem::take(&mut self.image_drawn_close),
        }
    }

    /// Phase A's state of a page record into the compositor, its own budgets kept.
    pub(crate) fn put_a(&mut self, state: &StateA) {
        self.work = Work {
            memory_limit: self.work.memory_limit,
            pixels_limit: self.work.pixels_limit,
            shared: self.work.shared.clone(),
            ..state.work.clone()
        };
        self.sealed = state.sealed;
        self.image_drawn_close = state.image_drawn_close;
    }

    /// The page buffer (§2.2): with a page group or without.
    fn start(&mut self, group: Option<(bool, &GroupSpace)>) -> Result<(), Error> {
        let process = group.map_or(self.output.channels() as u8, |(_, space)| {
            space.channels() as u8
        });
        let layout = Layout {
            process,
            spots: self.spots,
        };
        let page_group = group.map(|(knockout, space)| PageGroup {
            knockout,
            process: space.channels() as u8,
        });
        let page = self.page();
        let stack = match self.sink.take() {
            Some(sink) => {
                Recorder::new(sink, self.sixteen, page, layout, page_group).map(Blend::List)
            }
            None => Blend::new(
                self.sixteen,
                page,
                layout,
                page_group,
                self.rules,
                &mut self.work,
            ),
        }
        .map_err(blend_error)?;
        self.stack = Some(stack);
        self.spaces = vec![Some(
            group.map_or_else(|| self.output.clone(), |(_, space)| space.clone()),
        )];
        Ok(())
    }

    /// The layout of the top buffer, or the one the start would make where it has not started.
    fn layout(&self) -> Layout {
        self.stack.as_ref().map_or(
            Layout {
                process: self.output.channels() as u8,
                spots: self.spots,
            },
            Blend::top_layout,
        )
    }

    /// The page has painted nothing yet, and what its first paint is, a mark or a group, will
    /// decide how the isolated groups are composed with it (not with spot colourants).
    ///
    fn first_open(&self) -> bool {
        self.spots == 0
            && (self.stack.as_ref())
                .is_none_or(|stack| stack.depth() == 0 && stack.base_by_mark().is_none())
    }

    /// The first event of the page, where there was none, of an object that painted beside the
    /// window: a mark or the push of a group.
    fn first_event(&mut self, by_mark: bool) -> Result<(), Error> {
        if !self.first_open() {
            return Ok(());
        }
        self.with_stack(|stack, _| {
            stack.first_event(by_mark);
            Ok(())
        })
    }

    /// An action on the stack (the page buffer is built if it does not exist yet).
    fn with_stack<T>(
        &mut self,
        f: impl FnOnce(&mut Blend, &mut Work) -> Result<T, ifpdf_blend::Error>,
    ) -> Result<T, Error> {
        if self.stack.is_none() {
            self.start(None)?;
        }
        match self.stack.as_mut() {
            Some(stack) => f(stack, &mut self.work).map_err(blend_error),
            None => Err(blend_error(ifpdf_blend::Error::Order("no page buffer"))),
        }
    }

    /// The record of the region of the current level.
    fn open(&mut self, open: Open) {
        self.opens.push((self.level, open));
    }

    /// The top buffer is the mask's gray or the buffer of an isolated group nested in it with an
    /// auxiliary space: no spot colourants.
    fn in_mask(&self) -> bool {
        match self.spaces.last() {
            Some(None) => true,
            Some(Some(space)) => space.is_mask(),
            None => false,
        }
    }

    /// The form of the started object's palette entries; `None` without an object or a stack.
    fn entry_form(&self) -> Option<EntryForm> {
        let marking = self.object.as_ref()?;
        let layout = self.stack.as_ref()?.top_layout();
        Some(EntryForm {
            alpha: marking.alpha,
            shape: marking.shape,
            mode: marking.mode,
            overprint: marking.overprint,
            screen: self.screen.then_some(marking.screen),
            depth: (self.sixteen, self.eight),
            layout,
            in_mask: self.in_mask(),
        })
    }

    /// A soft mask or an open text object reads the runs of a path in `state` whole: the drawn frame
    /// of the temporary group, `text_overlap`, the last drawn set of a `TK` group
    /// ([`Device::whole_path_readers`], [`Device::shade_state_quiet`]).
    fn reads_whole(&self, state: &GState<'_>) -> bool {
        state.soft_mask.is_some() || !self.texts.is_empty()
    }

    /// The top buffer of the mask is additive — the mask's gray, an auxiliary gray or RGB of a
    /// nested group: overprint is dropped. For the auxiliary CMYK of a nested mask group overprint
    /// applies, as in gs (A3 `ShM-5-cmyk-op`).
    ///
    fn overprint_off(&self) -> bool {
        match self.spaces.last() {
            Some(None) => true,
            Some(Some(space)) => space.is_mask() && space.model() != ifpdf_color::link::Model::Cmyk,
            None => false,
        }
    }

    fn top_space(&self) -> Option<&GroupSpace> {
        self.spaces.last().and_then(Option::as_ref)
    }

    /// The number of the state mask for an object painted under it by the `q`/`Q` rule: `None` — no
    /// mask (dropped, lost, not built). Notes the mask gs has dropped by now ([`MASK_AFTER_Q`]).
    fn take_mask(&mut self, holder: &Arc<SoftMask>) -> Option<usize> {
        let index = self.use_mask(holder)?;
        if self.gs_lost(index) && !self.unsure(index) {
            self.standard_note(MASK_AFTER_Q);
        }
        Some(index)
    }

    /// [`Built::unsure`] of the state mask `index`.
    fn unsure(&self, index: usize) -> bool {
        (self.masks.get(index)).is_some_and(|built| built.unsure.get())
    }

    /// Whether gs has dropped the state mask `index` by now.
    fn gs_lost(&self, index: usize) -> bool {
        self.masks.get(index).is_some_and(|built| built.gs_lost)
    }

    /// [`Self::take_mask`] without its note: for an object that does not paint under the mask.
    fn use_mask(&mut self, holder: &Arc<SoftMask>) -> Option<usize> {
        if self.after_own.number(holder).is_some() {
            self.standard_note(SMASK_OVER_STATE);
            self.after_own.clear();
        }
        let depth = self.depth;
        let index = self.masks.number(holder)?;
        let built = self.masks.get_mut(index)?;
        if built.lost || built.mask.is_none() {
            return None;
        }
        if built.used.is_none() {
            built.used = Some(depth);
            if depth > built.set {
                self.deeper.insert((depth, index));
            }
        }
        Some(index)
    }

    /// The state mask `holder` that [`Self::take_mask`] would give to an object, without taking it.
    fn held_mask(&self, holder: &Arc<SoftMask>) -> Option<&Built> {
        (self.masks.of(holder)).filter(|built| !built.lost && built.mask.is_some())
    }

    /// Whether [`Self::take_mask`] would give the state mask `holder` to an object.
    fn holds_mask(&self, holder: &Arc<SoftMask>) -> bool {
        self.held_mask(holder).is_some()
    }

    /// Whether the state mask `holder` has already been used by an earlier object.
    fn mask_used_before(&self, holder: &Arc<SoftMask>) -> bool {
        (self.held_mask(holder)).is_some_and(|built| built.used.is_some())
    }

    /// The state mask of `look` that an object would be the first to use.
    fn first_use(&self, look: &Look) -> Option<&Built> {
        (look.soft_mask.as_ref())
            .and_then(|holder| self.held_mask(holder))
            .filter(|built| built.used.is_none())
    }

    /// Outside `Rules::gs_mask_lost` the first use of the mask `built` decides notes alone. A render
    /// makes [`SEARCHES`] searches for them, all masks together, and none once [`MASK_AFTER_Q`] stands;
    /// a mask not searched for is [`Built::unsure`]. Whether to make this one.
    fn may_search(&self, built: &Built) -> bool {
        let stands = self.standard.iter().any(|t| t == MASK_AFTER_Q);
        let search = !built.unsure.get() && !stands && self.search();
        if !search {
            built.unsure.set(true);
        }
        search
    }

    /// One more of the [`SEARCHES`], where one is left.
    fn search(&self) -> bool {
        let made = self.searches.get();
        self.searches.set(made.saturating_add(1).min(SEARCHES));
        made < SEARCHES
    }

    /// The `q` level dropped to `depth`: the masks taken deeper than the level of their `gs` are
    /// lost in gs if their level has closed.
    fn lower(&mut self, depth: usize) {
        self.depth = depth;
        let lost = self.rules.gs_mask_lost;
        while let Some(&(used, index)) = self.deeper.last() {
            #[cfg(test)]
            {
                self.lowered += 1;
            }
            if used <= depth {
                break;
            }
            self.deeper.pop_last();
            if let Some(built) = self.masks.get_mut(index) {
                built.gs_lost = true;
                built.lost = lost;
            }
        }
    }

    /// Drop the records whose `Arc<SoftMask>` nobody holds (R12), and the dead holders of the mask
    /// accounting after their `/SMask`: those that a sweep meets ([`Live::sweep`]).
    ///
    fn purge(&mut self) {
        self.after_own.sweep(|_, ()| {});
        let (work, deeper) = (&mut self.work, &mut self.deeper);
        self.masks.sweep(|index, built| {
            if let Some(used) = built.used {
                deeper.remove(&(used, index));
            }
            if let Some(mask) = built.mask {
                mask.release(work);
            }
        });
    }

    /// An object under `/BM /CompatibleOverprint` was left out, for the page has no overprint yet.
    /// In a cell a later object may turn it on, and the next tile then draws this one: such a cell
    /// is not repeated. Nor is one with an image that only some tiles may show
    /// ([`Device::tile_sampled`]).
    pub(super) fn left_out(&mut self) {
        if let Some(Blend::List(recorder)) = self.stack.as_mut()
            && let Some(cell) = recorder.cell.as_mut()
        {
            cell.other = true;
        }
    }

    /// What it remembers of its last painting, as before a cell.
    fn cell_undo(&mut self, before: CellBefore) {
        self.op_seen = before.op_seen;
        self.work.gs_differs = before.gs_differs;
        self.last_drawn = before.drawn;
        self.last_unsure.set(before.unsure);
        self.last_opm1 = before.opm1;
    }

    /// The 'after the mask' state of the top level before an object: `on` — in the graphics state
    /// of the object `/SMask` is a dictionary (the mask buffer may be lost).
    fn mask_state(&mut self, on: bool) {
        if let Some(stack) = self.stack.as_mut() {
            stack.mask_state(on);
        }
    }

    /// Paint the segments `runs` of the top buffer.
    fn mark_runs(&mut self, runs: &Runs, src: &Source<'_>) -> Result<(), Error> {
        let (width, height) = (self.width, self.height);
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        if let Blend::List(recorder) = stack {
            recorder.mark_runs(runs, src, width, height);
            return Ok(());
        }
        for (row, spans) in runs.rows() {
            let Ok(y) = u32::try_from(row) else {
                continue;
            };
            if y >= height {
                continue;
            }
            for &[a, b] in spans {
                let a = a.clamp(0, width as i32) as u32;
                let b = b.clamp(0, width as i32) as u32;
                if a < b {
                    stack
                        .mark(y, a, b, src, &mut self.work)
                        .map_err(blend_error)?;
                }
            }
        }
        Ok(())
    }

    /// The gs mode: one more painting of `src` on each pixel of the list `pixels` (row, column) —
    /// once per extra segment of the row that touches it.
    ///
    fn mark_again(&mut self, pixels: &[(i32, i32)], src: &Source<'_>) -> Result<(), Error> {
        let (width, height) = (self.width, self.height);
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        for &(row, col) in pixels {
            let (Ok(y), Ok(x)) = (u32::try_from(row), u32::try_from(col)) else {
                continue;
            };
            if y < height && x < width {
                stack
                    .mark(y, x, x + 1, src, &mut self.work)
                    .map_err(blend_error)?;
            }
        }
        Ok(())
    }

    /// Close the top group with the mask `mask` and the conversion `convert`.
    fn pop(&mut self, mask: Option<usize>, convert: Option<&BufferConvert>) -> Result<(), Error> {
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        let mask = mask
            .and_then(|i| self.masks.get(i))
            .and_then(|built| built.mask.as_ref());
        let mut through = convert.map(|link| Through {
            link,
            wide: &mut self.wide,
            out: &mut self.out,
            failed: &mut self.convert_failed,
        });
        let result = stack.pop_group(
            mask,
            false,
            None,
            through.as_mut(),
            (&mut Vec::new(), self.eight),
            &mut self.work,
        );
        self.spaces.pop();
        result.map_err(blend_error)
    }

    /// An image with its own `/SMask` under the state mask `holder`: remember the mask while there
    /// is no record of it.
    fn after_own_push(&mut self, holder: &Arc<SoftMask>) {
        let known = self.after_own.number(holder).is_some();
        if !known && !self.standard.iter().any(|t| t == SMASK_OVER_STATE) {
            self.after_own.push(Arc::downgrade(holder), ());
        }
    }

    /// A 'by the standard, gs differently' record (`pdf.by_standard`) without repeats.
    fn standard_note(&mut self, text: &str) {
        if !self.standard.iter().any(|t| t == text) {
            self.standard.push(text.into());
        }
    }

    /// The warning `pdf.content` — once per page for each text.
    fn content_note(&mut self, text: String) {
        if !self.content.contains(&text) {
            self.content.push(text);
        }
    }

    /// The warning `pdf.gs_repair` of a drawn group — once per page for each text.
    ///
    fn repaired_note(&mut self, text: String) {
        if !self.repaired.contains(&text) {
            self.repaired.push(text);
        }
    }

    /// Drop the top `BT…ET` record and close its `TK` group (§10) if it is open.
    fn close_text(&mut self) -> Result<(), Error> {
        let Some(text) = self.texts.pop() else {
            return Ok(());
        };
        self.work.free(text.bytes);
        let Some(depth) = text.group else {
            return Ok(());
        };
        if self.stack.as_ref().map_or(0, Blend::depth) != depth {
            return Err(blend_error(ifpdf_blend::Error::Order(
                "text group: the stack is not at its level",
            )));
        }
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        // Outside [`Rules::gs_text_co`] the set makes a note alone, given where the set is known.
        let known = self.rules.gs_text_co || !self.last_unsure.get();
        let co = (text.co && known).then_some(Drawn {
            channels: &self.last_drawn,
            opm1: self.last_opm1,
            flat: true,
        });
        let result = stack.pop_text_group(co, &mut self.work);
        self.spaces.pop();
        result.map_err(blend_error)
    }

    /// The top buffer is the `TK` group of the current `BT…ET`.
    fn in_text_group(&self) -> bool {
        self.texts
            .last()
            .and_then(|t| t.group)
            .is_some_and(|depth| self.stack.as_ref().map_or(0, Blend::depth) == depth)
    }

    /// The count of a gs error of the kind O(`kind` + 1) — the pixels of the object `runs` (an
    /// upper estimate).
    fn count_gs(&mut self, kind: usize, runs: &Runs) {
        let area = runs_area(runs);
        if let Some(c) = self.work.gs_differs.get_mut(kind) {
            *c = c.saturating_add(area);
        }
    }

    /// The `BT…ET` record of the level `level`, if it is the top one.
    fn text_at(&mut self, level: usize) -> Option<&mut TextLevel> {
        self.texts.last_mut().filter(|t| t.level == level)
    }

    /// The work of [`Compose::text_overlap`] over the parts `parts`: the segments and rows of both
    /// sides of each intersection — into the work of the page before it.
    ///
    fn overlap_work(&self, parts: &[&Runs]) -> u64 {
        let Some(text) = self.texts.last().filter(|t| t.showing) else {
            return 0;
        };
        let mut work = 0u64;
        for runs in parts {
            let Some(bounds) = runs.bounds() else {
                continue;
            };
            let own = runs.spans() as u64 + rows_of(&bounds);
            for (_, _, rect, seen, _) in &text.seen {
                if !rect.intersect(&bounds).is_empty() {
                    work = work.saturating_add(own + seen.spans() as u64 + rows_of(rect));
                }
            }
        }
        work
    }

    /// An object (its parts `parts` — a fill with a stroke has two, they are not checked against
    /// each other) under a state mask during text showing: a 'by the standard' record if it
    /// overlaps a glyph on which gs and the standard disagree (`TextLevel::seen`). Copies of the
    /// parts — in the memory of the compositor before the allocation. The parts of a `d0` or `d1`
    /// glyph compose in its knockout group ([`Device::compose_glyph_group`]): no overlap. A Type 3
    /// glyph with neither opens none: an overlap of its parts has its own record
    /// ([`GLYPH_BARE_MASK`]).
    fn text_overlap(&mut self, parts: &[&Runs]) -> Result<(), Error> {
        let glyph = self.glyph;
        // A Type 3 glyph's knockout group composes its overlapping parts once.
        let grouped = !self.glyph_groups.is_empty();
        let Some(text) = self.texts.last_mut().filter(|t| t.showing) else {
            return Ok(());
        };
        let (show, tk) = (text.show, text.tk);
        // An overlap with another glyph, and of the parts of this one.
        let (mut glyphs_hit, mut parts_hit) = (false, false);
        let mut fresh = Vec::new();
        for runs in parts {
            let Some(bounds) = runs.bounds() else {
                continue;
            };
            for (at, of, rect, seen, _) in &text.seen {
                let same_glyph = *of == glyph;
                // The parts of a glyph in its knockout group are one object: no overlap.
                let differs = if tk {
                    *at != show
                } else {
                    *at == show && !(grouped && same_glyph)
                };
                let hit = if same_glyph && !tk {
                    &mut parts_hit
                } else {
                    &mut glyphs_hit
                };
                if differs
                    && !*hit
                    && !rect.intersect(&bounds).is_empty()
                    && !seen.intersect(runs).is_empty()
                {
                    *hit = true;
                }
            }
            fresh.push((show, glyph, bounds, *runs));
        }
        for (show, glyph, bounds, runs) in fresh {
            if text.seen.len() == OVERLAP_KEEP
                && let Some((.., freed)) = text.seen.pop_front()
            {
                text.bytes = text.bytes.saturating_sub(freed);
                self.work.free(freed);
            }
            // A copy is no larger than the original: its bytes are an estimate before the
            // allocation.
            let bytes = runs.memory();
            self.work.alloc(bytes).map_err(blend_error)?;
            text.bytes = text.bytes.saturating_add(bytes);
            text.seen
                .push_back((show, glyph, bounds, runs.clone(), bytes));
        }
        if glyphs_hit {
            self.standard_note(if tk { TK_MASK } else { TK_FALSE_MASK });
        }
        if parts_hit {
            self.standard_note(GLYPH_BARE_MASK);
        }
        Ok(())
    }

    /// The depth of the compositor stack (groups and masks).
    pub(crate) fn stack_depth(&self) -> usize {
        self.stack.as_ref().map_or(0, Blend::depth)
    }

    /// The 16-bit stack: [`SpanInk::Row16`] instead of [`SpanInk::Row`].
    pub(crate) fn sixteen(&self) -> bool {
        self.sixteen
    }

    /// The 16-bit buffer of a gray device is the screen input of `pbmraw` and `pngmono`, not a
    /// 16-bit gray image (`Options::screen`); every paint gives it its [`ScreenValue`]. Only on
    /// a page the render does not compose for gs (that one renders at 8 bits).
    ///
    pub(crate) fn screen_input(&self) -> bool {
        self.screen
    }

    /// The buffer is the screen input (`Options::screen`): only a 16-bit buffer of a gray device.
    pub(crate) fn set_screen(&mut self, on: bool) {
        self.screen = on && self.sixteen && self.device.is_some();
    }

    /// The channels of the top buffer for [`SpanInk::Row`]: process colourants and spot colourants
    /// (in a mask — without spot colourants).
    pub(crate) fn span_channels(&self) -> (usize, usize) {
        let layout = match self.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: self.spots,
            },
        };
        let spots = if self.in_mask() { 0 } else { layout.spots };
        (usize::from(layout.process), spots)
    }

    /// A segment [x0, x1) of row y of a started object ([`Device::compose_image_begin`],
    /// [`Device::compose_shading_begin`]): the colour `ink`, the drawn planes `drawn` (for
    /// overprint — the set of §9.2).
    pub(crate) fn object_span(
        &mut self,
        y: i32,
        x0: i32,
        x1: i32,
        ink: SpanInk<'_>,
        drawn: &[bool],
    ) -> Result<(), Error> {
        self.object_part(y, (x0, x1), ink, drawn, (None, false))
    }

    /// [`Compose::object_span`]; `part`: its pixels are painted in part ([`Source::part`]); `image`:
    /// it is an image's ([`Source::image`]).
    fn object_part(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        ink: SpanInk<'_>,
        drawn: &[bool],
        (part, image): (Option<InPart>, bool),
    ) -> Result<(), Error> {
        let Some(marking) = self.object.as_ref() else {
            return Ok(());
        };
        let (alpha, shape, mode, overprint, cut) = (
            marking.alpha,
            marking.shape,
            marking.mode,
            marking.overprint,
            marking.cut,
        );
        let window = ObjectWindow {
            width: self.width as i32,
            height: self.height as i32,
            cut,
        };
        let Some((lo, hi)) = window.of(y) else {
            return Ok(());
        };
        let (a, b) = (x0.max(lo), x1.min(hi));
        if a >= b {
            return Ok(());
        }
        let in_mask = self.in_mask();
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        let layout = stack.top_layout();
        let process = usize::from(layout.process);
        // The set of drawn channels of an image with `op` under a mask: the union over the segments
        // in the buffer channels (like the overprint set below), also when `op` is dropped.
        //
        if let Some(image) = self.object.as_mut().and_then(|m| m.image.as_mut()) {
            image_seen(&mut image.seen, process, layout.spots, drawn);
        }
        // A per-pixel segment starts at the x0 of the call: clipping on the left shifts the start.
        let n = process + if in_mask { 0 } else { layout.spots };
        let skip = (a - x0) as usize * n;
        let screen = self
            .screen
            .then(|| self.object.as_ref().map(|m| m.screen))
            .flatten();
        let paint = match ink {
            SpanInk::Planes(values) => {
                let spots = if in_mask { 0 } else { layout.spots };
                plane_ink(
                    (self.sixteen, self.eight),
                    screen,
                    (&mut self.ink, &mut self.ink16),
                    values,
                    (process, spots),
                );
                const_paint(self.sixteen, &self.ink, &self.ink16)
            }
            SpanInk::Row(row) => Paint::Row8(row.get(skip..).unwrap_or_default()),
            SpanInk::Row16(row) => Paint::Row16(row.get(skip..).unwrap_or_default()),
        };
        let overprint = match overprint {
            Some(opm1) => {
                if !drawn_set(&mut self.drawn, process, layout.spots, drawn) {
                    return Ok(());
                }
                // The object [`Marking`] — a shading or an image (`flat` = false).
                Some(Drawn {
                    channels: &self.drawn,
                    opm1,
                    flat: false,
                })
            }
            None => None,
        };
        let src = Source {
            ink: paint,
            alpha,
            shape,
            mode,
            overprint,
            part,
            image,
        };
        stack
            .mark(y as u32, a as u32, b as u32, &src, &mut self.work)
            .map_err(blend_error)
    }

    /// The top buffer is a knockout group (for text — the `TK` group, §10).
    pub(crate) fn top_knockout(&self) -> bool {
        self.stack.as_ref().is_some_and(Blend::top_knockout)
    }

    /// The start of a new glyph (Type 3 or FreeType): the fills until the next call are one glyph
    /// (accounting for overlaps under a mask).
    pub(crate) fn next_glyph(&mut self) {
        self.next_glyphs(1);
    }

    /// The start of the last of `n` new glyphs (a text paint left out).
    pub(crate) fn next_glyphs(&mut self, n: u64) {
        self.glyph = self.glyph.wrapping_add(n);
    }

    //
    //
    //
    //
    fn pop_image(
        &mut self,
        state: Option<usize>,
        own: Option<&Own>,
        (drawn, gs_co): (Vec<bool>, bool),
    ) -> Result<(), Error> {
        self.image_drawn_close = self.image_drawn_close.saturating_add(1);
        let result = match self.stack.as_mut() {
            Some(stack) => {
                let mask = match own {
                    Some(own) => Some(&own.mask),
                    None => state
                        .and_then(|i| self.masks.get(i))
                        .and_then(|built| built.mask.as_ref()),
                };
                let mut through = own.and_then(|o| o.convert.as_ref()).map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.convert_failed,
                });
                stack
                    .pop_image_group(
                        mask,
                        own.is_none(),
                        own.and_then(|o| o.matte.as_deref()),
                        through.as_mut(),
                        (&mut Vec::new(), self.eight),
                        (&drawn, gs_co),
                        &mut self.work,
                    )
                    .map_err(blend_error)
            }
            None => Ok(()),
        };
        self.spaces.pop();
        result
    }

    /// Close the group of an image with its own mask and `/Matte` (§8.6); the mask is handed over.
    fn pop_own(
        &mut self,
        mask: Mask,
        matte: Option<&[u16]>,
        convert: Option<&BufferConvert>,
    ) -> Result<(), Error> {
        let result = match self.stack.as_mut() {
            Some(stack) => {
                let mut through = convert.map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.convert_failed,
                });
                stack
                    .pop_group(
                        Some(&mask),
                        true,
                        matte,
                        through.as_mut(),
                        (&mut Vec::new(), self.eight),
                        &mut self.work,
                    )
                    .map_err(blend_error)
            }
            None => Ok(()),
        };
        mask.release(&mut self.work);
        self.spaces.pop();
        result
    }

    /// The fill list: the end of phase A — the text groups are closed, the composition of the
    /// page — as the last command to the bands. After that [`Compose::finish`] gives empty plates
    /// and the work of A.
    pub(crate) fn seal(&mut self) -> Result<(), Error> {
        // An RGB or gray device: an empty page — the white of the page buffer (M17).
        if self.stack.is_none() && self.device.is_some() && self.sink.is_some() {
            self.start(None)?;
        }
        if !matches!(self.stack, Some(Blend::List(_))) {
            return Ok(());
        }
        while !self.texts.is_empty() {
            self.close_text()?;
        }
        let Some(stack) = self.stack.take() else {
            return Ok(());
        };
        self.sealed = true;
        let mut through = self.page_convert.as_ref().map(|link| Through {
            link,
            wide: &mut self.wide,
            out: &mut self.out,
            failed: &mut self.convert_failed,
        });
        stack
            .finish(through.as_mut(), self.device, &mut self.work)
            .map(|_| ())
            .map_err(blend_error)
    }

    /// The plates of the bit depth of the stack: C, M, Y, K, spot colourants (§11, §19.14).
    pub(crate) fn finish(mut self) -> Result<(Planes, Work), Error> {
        // `BT` without `ET` to the end of the page: the text groups are closed here.
        while !self.texts.is_empty() {
            self.close_text()?;
        }
        // An RGB or gray device: an empty page — the white of the page buffer (M17); after `seal`
        // the page is composed by the bands.
        if self.stack.is_none() && self.device.is_some() && !self.sealed {
            self.start(None)?;
        }
        let Some(stack) = self.stack.take() else {
            let empty = if self.sixteen {
                Planes::U16(Vec::new())
            } else {
                Planes::U8(Vec::new())
            };
            return Ok((empty, self.work));
        };
        let mut through = self.page_convert.as_ref().map(|link| Through {
            link,
            wide: &mut self.wide,
            out: &mut self.out,
            failed: &mut self.convert_failed,
        });
        let planes = stack
            .finish(through.as_mut(), self.device, &mut self.work)
            .map_err(blend_error)?;
        if self.convert_failed {
            return Err(Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                "compositor: the colour transform of the group buffer failed".to_string(),
            )));
        }
        Ok((planes, self.work))
    }
}

impl Device<'_> {
    /// The compositor is on.
    pub(crate) fn composing(&self) -> bool {
        self.compose.is_some()
    }

    /// The samples of an unpainted pixel per plate (the padding of a window past the page
    /// raster), `planes` plates. Plates and spot colourants: 0. An RGB or gray device: as the
    /// page end gives a pixel nothing painted (alpha 0): with `alpha` the device white and alpha
    /// 0; without it the white of the page buffer (0 in a CMYK group buffer, the largest value
    /// in an additive one), converted by the page group link where the page has one.
    ///
    pub(crate) fn unpainted(&self, planes: usize) -> Vec<u16> {
        let mut values = vec![0u16; planes];
        let Some(compose) = self.compose.as_ref() else {
            return values;
        };
        let Some((channels, alpha)) = compose.device else {
            return values;
        };
        let channels = usize::from(channels).min(planes);
        let max = if compose.sixteen { u16::MAX } else { 255 };
        let white: Vec<u16> = match (&compose.page_convert, alpha) {
            (Some(link), false) => {
                let (from, to) = link.channels();
                let paper = if from == 4 { 0 } else { max };
                let src = vec![paper; from];
                let mut dst = vec![0u16; to];
                let converted = if compose.sixteen {
                    link.convert16(&src, &mut dst).is_ok()
                } else {
                    let src: Vec<u8> = src.iter().map(|&v| v as u8).collect();
                    let mut out = vec![0u8; to];
                    let done = link
                        .convert(&src, &mut out, &mut Vec::new(), &mut Vec::new())
                        .is_ok();
                    for (d, o) in dst.iter_mut().zip(&out) {
                        *d = u16::from(*o);
                    }
                    done
                };
                if !converted {
                    dst.fill(0);
                }
                dst
            }
            _ => vec![max; channels],
        };
        for (value, white) in values.iter_mut().zip(white).take(channels) {
            *value = white;
        }
        values
    }

    /// The fill variant in the compositor ([`variant`]); on a page where gs does not enable the
    /// compositor ([`Compose::plain`], the flag `Head::gs_raster`; on the CMYK buffer too), —
    /// without the 'transparent painting' flag: the flag is a rule of the gs compositor, and
    /// without it `op`, `OP` in DeviceCMYK do not change the raster. On an RGB or gray device,
    /// where gs enables the compositor, the flags `op`, `OP` give no flag, `ca`, `CA` and the mode
    /// do (`png16m` and `pnggray` rasterize a stroke and a fill with `/OP`, `/op` as without them,
    /// a stroke with `/CA 0.5` — as `tiffsep`). The rule — for the fill and stroke of a path; a
    /// glyph path — [`Device::glyph_variant`].
    pub(crate) fn paint_variant(&self, state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
        match self.compose.as_ref() {
            Some(compose) if compose.plain() => ifpdf_raster::Variant::Opaque,
            Some(compose) if compose.device.is_some() => variant_of(state, op, false, false),
            _ => variant(state, op),
        }
    }

    /// A consumer of the compositor reads more of the runs of a path (`stroke`: its stroke) in
    /// `state` than the painting inside them: the repeat of a double pixel ([`repeat_changes`]
    /// over the alphas and modes the path's looks can take; the [`DOUBLE_PAINT`] note, the gs
    /// mode's list), a soft mask or an open text object (the temporary group's drawn frame,
    /// `text_overlap`, the `TK` group's last drawn set and gs counts O10, O11), overprint
    /// (`op_seen`, the plain-spots note, the last drawn set), all read on runs of every row or
    /// on their emptiness. Such a path is not culled, but where overprint alone reads it: the
    /// answer is per predicate, every other one and overprint.
    ///
    pub(crate) fn whole_path_readers(&self, state: &GState<'_>, stroke: bool) -> (bool, bool) {
        let Some(compose) = self.compose.as_ref() else {
            return (false, false);
        };
        let overprint = state.overprint.fill || (stroke && state.overprint.stroke);
        if compose.reads_whole(state) {
            return (true, overprint);
        }
        (self.reads_repeat(state), overprint)
    }

    /// The state `state` of a fill by a shading pattern that misses the window leaves nothing: no
    /// reader of the whole path but overprint ([`Compose::reads_whole`]; a shading paints no pixel
    /// twice), and no shading group that would note its overprint ([`SHADING_PATTERN_GROUP`]) or
    /// the edge of its frame. The probe of that edge needs the fill's area, which a missed fill
    /// builds only where the window does not cut paths to its rows
    /// ([`ImageCut::rows_cut`](super::ImageCut::rows_cut)).
    pub(crate) fn shade_state_quiet(&self, state: &GState<'_>) -> bool {
        let Some(compose) = self.compose.as_ref() else {
            return true;
        };
        if compose.reads_whole(state) {
            return false;
        }
        let grouped = unit(state.alpha.fill) != 1.0 || !shading_idempotent(mode_of(&state.blend));
        let overprint = state.overprint.fill && !compose.overprint_off();
        !grouped || self.image_cut.rows_cut() && !overprint
    }

    /// The overprint state a culled object in `state` (`stroke`: with a stroke part) keeps as its
    /// draw would. An object with `op` sets `op_seen` by its colour and its runs: `None`, not
    /// culled, until it is set. So does an image (`image`: its space, the fill's for a stencil
    /// mask): an empty clip or a refused `/SMask` ends its draw before
    /// [`Device::compose_image_begin`]. A rough render takes the image's state for its draw. The
    /// last drawn set is read only at the `ET` of a `TK` group that painted, and no object is
    /// culled inside a text object ([`Device::whole_path_readers`]).
    pub(crate) fn cull_overprint(
        &self,
        state: &GState<'_>,
        stroke: bool,
        image: Option<Option<&ColorSpace>>,
    ) -> Option<CullOp> {
        let Some(compose) = self.compose.as_ref() else {
            return Some(CullOp::Free);
        };
        let flag = state.overprint.fill || (stroke && state.overprint.stroke);
        if !flag || compose.overprint_off() {
            return Some(CullOp::Free);
        }
        match image.flatten() {
            Some(space) if self.rollback.process_no_overprint && !overprint_space(space) => {
                Some(CullOp::Free)
            }
            Some(_) if self.image_cut.rough() => Some(CullOp::Sets),
            _ => compose.op_seen.then_some(CullOp::Needs),
        }
    }

    /// Whether the cull would answer `op` here as it did where it was recorded.
    pub(crate) fn cull_op_holds(&self, op: CullOp) -> bool {
        op != CullOp::Needs || self.compose.as_ref().is_some_and(|compose| compose.op_seen)
    }

    /// Whether the page's first paint is still to come and an exact window has to know of it,
    /// though it lies outside ([`Compose::first_open`]). Till then no path and no glyph is culled:
    /// its search tells whether it paints. An image, a shading and a tiling tell it by their boxes
    /// ([`Device::first_left`]), and after [`SEARCHES`] a culled path does too: it may hide in its
    /// clip, and the first paint be of the other kind.
    pub(crate) fn first_open(&self) -> bool {
        self.first_unknown()
            && (self.compose.as_ref()).is_some_and(|compose| compose.searches.get() < SEARCHES)
    }

    /// [`Device::first_open`] with no search left too. A window off the page has no pixel that the
    /// first paint could change: nothing is asked there.
    pub(crate) fn first_unknown(&self) -> bool {
        self.image_cut.window
            && !self.image_cut.rough()
            && !self.image_cut.off_page
            && self.compose.as_ref().is_some_and(Compose::first_open)
    }

    /// Whether a fill, a stroke or a glyph, with overprint (`op`) or without, may move the drawn
    /// set of the last marking, which a `TK` group painted by a pattern alone takes from an object
    /// before it ([`Compose::close_text`]). In an exact window such an object is not culled and its
    /// search tells whether it paints. One without overprint leaves the set of all channels as it
    /// is. Outside that rule the group reads the set for a note, for which nothing is searched: the
    /// set is unsure until the next marking, and the note not given.
    pub(crate) fn last_open(&self, op: bool) -> bool {
        let Some(compose) = self.compose.as_ref() else {
            return false;
        };
        if !self.image_cut.window || self.image_cut.rough() || compose.last_unsure.get() {
            return false;
        }
        let layout = compose.layout();
        let moves = op
            || compose.last_opm1
            || compose.last_drawn.len() != usize::from(layout.process) + layout.spots
            || compose.last_drawn.contains(&false);
        if !compose.rules.gs_text_co {
            compose.last_unsure.set(moves);
            return false;
        }
        moves
    }

    /// A tile that the window leaves out may have moved the set of [`Device::last_open`]: outside
    /// `Rules::gs_text_co` it is unsure until the next marking.
    pub(super) fn last_left(&self) {
        if let Some(compose) = self.compose.as_ref()
            && self.image_cut.window
            && !self.image_cut.rough()
            && !compose.rules.gs_text_co
        {
            compose.last_unsure.set(true);
        }
    }

    /// The page's first event, where the window saw none yet: a mark (`by_mark`) or a group of an
    /// object that paints beside it.
    pub(crate) fn first_event(&mut self, by_mark: bool) -> Result<(), Error> {
        match self.compose.as_mut() {
            Some(compose) if self.image_cut.window && !self.image_cut.rough() => {
                compose.first_event(by_mark)
            }
            _ => Ok(()),
        }
    }

    /// [`Device::first_event`] of an object in `state` that the window leaves out; `masked`: whether
    /// an image has a mask of its own, a path one of the state, `None`: a shading. It counts as painted where its box is not empty.
    pub(super) fn first_left(
        &mut self,
        state: &GState<'_>,
        masked: Option<bool>,
    ) -> Result<(), Error> {
        let mode = mode_of(&state.blend);
        let group = state.overprint.fill && mode != Mode::Normal
            || masked.unwrap_or(unit(state.alpha.fill) != 1.0 || !shading_idempotent(mode));
        self.first_event(!group)
    }

    /// An image a rough render culls sets `op_seen` ([`Device::cull_overprint`]).
    pub(crate) fn cull_op_seen(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            compose.op_seen = true;
        }
    }

    /// The `q` and `Q` of a run passed at once: from the depth now, the least depth inside it,
    /// where the masks taken deeper are lost ([`Compose::lower`]), and the one after it.
    pub(crate) fn pass_saves(&mut self, low: i64, net: i64) {
        if let Some(compose) = self.compose.as_mut() {
            let now = compose.depth;
            let to = |by: i64| usize::try_from(now as i64 + by).unwrap_or(0);
            compose.lower(to(low));
            compose.depth = to(net);
        }
    }

    /// The `q` open for the compositor, 0 without one.
    pub(crate) fn saves_open(&self) -> usize {
        self.compose.as_ref().map_or(0, |compose| compose.depth)
    }

    /// A consumer of the compositor reads more of the glyphs of a fill than the painting inside the
    /// window, so its show is not culled: a soft mask (the temporary group's drawn frame,
    /// `text_overlap`), the repeat of a double pixel (the centre rule counts none, so no glyph fill
    /// has one), an open `TK` group with `co` ([`Compose::close_text`] gives it the drawn set of its
    /// last painted show), overprint in a mode other than Normal (a temporary group). Overprint in
    /// mode Normal alone is answered by the uncut search ([`Device::uncut_reads`]).
    ///
    ///
    pub(crate) fn whole_glyph_readers(&self, state: &GState<'_>) -> bool {
        let Some(compose) = self.compose.as_ref() else {
            return false;
        };
        state.soft_mask.is_some()
            || self.reads_repeat(state)
            || compose.texts.iter().any(|text| text.co)
            || (state.overprint.fill && mode_of(&state.blend) != Mode::Normal)
    }

    /// The repeat predicate of [`Device::whole_path_readers`].
    fn reads_repeat(&self, state: &GState<'_>) -> bool {
        let Some(compose) = self.compose.as_ref() else {
            return false;
        };
        let mode = mode_of(&state.blend);
        [state.alpha.fill, state.alpha.stroke, 1.0]
            .into_iter()
            .any(|alpha| {
                let ca = unit(alpha);
                let (opacity, shape) = if state.alpha.is_shape {
                    (1.0, ca)
                } else {
                    (ca, 1.0)
                };
                [mode, Mode::Normal].into_iter().any(|mode| {
                    repeat_changes(
                        object_alpha(opacity, shape),
                        object_alpha(1.0, shape),
                        mode,
                        compose.sixteen,
                    )
                })
            })
    }

    /// The fill variant of a glyph path in the compositor ([`text_variant`]); on an RGB or gray
    /// device the flags `op`, `OP` give no flag, as in [`Device::paint_variant`]: gs on `png16m`
    /// and `pnggray` rasterizes a glyph with `/OP true /op true /OPM 1` in mode Darken or Lighten
    /// (`Tr` 0, 2, 6) the same as without them, and `tiffsep` — differently. On a page where gs
    /// does not enable the compositor ([`Compose::plain`], the flag `Head::gs_raster`) — no flag,
    /// as for a path.
    pub(crate) fn glyph_variant(&self, state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
        match self.compose.as_ref() {
            Some(compose) if compose.plain() => ifpdf_raster::Variant::Opaque,
            Some(compose) if compose.device.is_some() => variant_of(state, op, true, false),
            _ => text_variant(state, op),
        }
    }

    /// The colourant planes of the conversion target (the values and the drawn mask of a shading
    /// and an image): the plates or the device planes, and on an RGB or gray device under a group
    /// with its own space — at least the channels of its buffer (an RGB group on gray, CMYK on
    /// RGB).
    pub(crate) fn ink_planes(&self) -> usize {
        let planes = self.target.planes();
        match self.top_target() {
            Target::Process(space) if self.compose.as_ref().is_some_and(|c| c.device.is_some()) => {
                planes.max(space.channels())
            }
            _ => planes,
        }
    }

    /// The conversion target of the top buffer.
    fn top_target(&self) -> Target {
        match &self.compose {
            Some(compose) => match compose.spaces.last() {
                Some(None) => Target::MaskGray,
                Some(Some(space)) if !space.is_output() => Target::Process(space.clone()),
                _ => Target::Planes,
            },
            None => Target::Planes,
        }
    }

    fn set_target(&mut self, target: Target) {
        let top = self.compose.as_ref().and_then(|c| c.top_space().cloned());
        if let Some(converter) = self.converter.as_mut() {
            converter.set_near(top.as_ref());
            converter.set_target(target);
            if let Some(compose) = self.compose.as_mut() {
                compose.set_eight(super::compose_eight(self.eight, converter));
            }
        }
    }

    /// The output space: CMYK plates or an RGB or gray device.
    fn output_space(&self) -> GroupSpace {
        self.converter
            .as_ref()
            .map_or_else(GroupSpace::output, |c| c.output_space())
    }

    /// The frame of a transparency group or a soft mask group with the box `bbox` under `matrix`:
    /// in a pattern cell in its tile ([`Device::offset`]) and no larger than the tile.
    fn placed_frame(&self, bbox: &ifpdf_model::Rect, matrix: &[f64; 6]) -> Rect {
        self.tile_cut(device_rect(
            bbox,
            matrix,
            self.offset(),
            self.width,
            self.height,
        ))
    }

    /// The frame `frame` of a group, a soft mask or a temporary group in a rough render, cut to
    /// the held area; otherwise, or outside page device coordinates, `frame` itself.
    pub(crate) fn rough_frame(&mut self, frame: Rect) -> Rect {
        if !self.image_cut.rough() || !self.cuttable() {
            return frame;
        }
        self.image_cut.mark_cut();
        let held = self.image_cut.held();
        let side = |v: i32, max: u32| u32::try_from(v.max(0)).unwrap_or(0).min(max);
        frame.intersect(&Rect::new(
            side(held.x0, self.width),
            side(held.y0, self.height),
            side(held.x1, self.width),
            side(held.y1, self.height),
        ))
    }

    /// The state mask of an object a rough render left out is taken as its draw takes it
    /// ([`Compose::use_mask`]), so that gs loses the mask at the same `q` level.
    pub(crate) fn touch_mask(&mut self, mask: Option<&Arc<SoftMask>>) {
        if let (Some(holder), Some(compose)) = (mask, self.compose.as_mut()) {
            let _ = compose.use_mask(holder);
        }
    }

    /// The group frame `frame` cut to the current tile of a pattern cell: nothing of the cell
    /// paints outside it, and a group of the page's size per tile would cost the page per tile.
    /// Outside a cell — `frame` itself.
    pub(crate) fn tile_cut(&self, frame: Rect) -> Rect {
        let Some(tile) = self.tile_bound() else {
            return frame;
        };
        let u = |v: i32| v.max(0) as u32;
        frame.intersect(&Rect::new(u(tile.x0), u(tile.y0), u(tile.x1), u(tile.y1)))
    }

    /// Entry into a region (the compositor is on).
    pub(crate) fn compose_enter(&mut self, scope: &Scope<'_>) -> Result<bool, Error> {
        // Ts4: the rendering intent on `Do` — only for the form called by this `Do`.
        let do_intent = self.do_intent.take();
        let do_black_point = self.do_black_point.take();
        if self.compose.is_none() {
            return Ok(true);
        }
        if let Scope::Page { group } = scope {
            self.page_group(*group)?;
            return Ok(true);
        }
        if matches!(scope, Scope::SoftMask { .. })
            && self.in_glyph()
            && !self.glyph_collecting()
            && let Some(compose) = self.compose.as_mut()
        {
            compose.standard_note(GLYPH_MASK_STANDARD);
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(true);
        };
        compose.level += 1;
        let depth = compose.depth;
        // A form or group whose box misses the window of a rough render is left out whole; a stub
        // record waits for its exit.
        if let Scope::Form {
            matrix,
            bbox,
            caller,
            ..
        } = scope
            && self.rough_misses(bbox, &matrix.gs.map(f64::from))
        {
            self.touch_mask(caller.soft_mask.as_ref());
            self.image_cut.mark_cut();
            if let Some(compose) = self.compose.as_mut() {
                compose.open(Open::Nothing { depth });
                compose.depth = depth + 1;
            }
            return Ok(false);
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(true);
        };
        match scope {
            Scope::Form {
                matrix,
                bbox,
                group: Some(group),
                caller,
                ..
            } => {
                // A broken CalGray or CalRGB `/CS`: the form left out, record `colour`.
                if group.isolated
                    && let Some((family, table)) = self.group_cal_broken(group)?
                {
                    let text = format!(
                        "form group: the /CS {family} dictionary is broken (ISO 32000-2 Table \
                         {table}, 8.6.5): the form is not drawn"
                    );
                    if let Some(compose) = self.compose.as_mut() {
                        compose.content_note(text.clone());
                    }
                    if let Scope::Form {
                        form, bbox, matrix, ..
                    } = scope
                    {
                        let record = self.scope_record(
                            "colour",
                            "pdf.content",
                            text,
                            form,
                            bbox,
                            &matrix.exact,
                        );
                        self.omit(record);
                    }
                    if let Some(compose) = self.compose.as_mut() {
                        compose.open(Open::Nothing { depth });
                        compose.depth = depth + 1;
                    }
                    return Ok(false);
                }
                let ignored = match self.group_forbidden(group)? {
                    Some(Forbidden::Skip) => {
                        // The form left out: its record, the note's text.
                        if let Some(text) = self.group_text.take()
                            && let Scope::Form {
                                form, bbox, matrix, ..
                            } = scope
                        {
                            let record = self.scope_record(
                                "group",
                                "pdf.content",
                                text,
                                form,
                                bbox,
                                &matrix.exact,
                            );
                            self.omit(record);
                        }
                        if let Some(compose) = self.compose.as_mut() {
                            compose.open(Open::Nothing { depth });
                            compose.depth = depth + 1;
                        }
                        return Ok(false);
                    }
                    Some(Forbidden::Ignore) => true,
                    None => false,
                };
                let Some(compose) = self.compose.as_mut() else {
                    return Ok(true);
                };
                let mask = match &caller.soft_mask {
                    Some(holder) => compose.take_mask(holder),
                    None => None,
                };
                let ca = unit(caller.alpha.fill);
                let (opacity, shape) = if caller.alpha.is_shape {
                    (1.0, ca)
                } else {
                    (ca, 1.0)
                };
                let params = Params {
                    // Rollback A3 (G2): the `/CS` of a non-isolated group takes effect.
                    isolated: group.isolated
                        || (self.rollback.nonisolated_space
                            && (group.space.is_some() || group.color_space.is_some())),
                    knockout: group.knockout,
                    alpha: Alpha {
                        shape: caller.alpha.is_shape,
                        ..group_alpha(opacity, shape)
                    },
                    mode: mode_of(&caller.blend),
                };
                let frame = self.placed_frame(bbox, &matrix.gs.map(f64::from));
                let frame = self.rough_frame(frame);
                // Ts4 (ISO 32000-2 §11.6.6): the group buffer — into the parent with the intent of
                // the state on `Do`; without `Do` (an annotation appearance) — of the initial
                // state, Relative.
                let intent = do_intent.unwrap_or(ifpdf_color::Intent::RelativeColorimetric);
                // Landing 8: the buffer takes `/UseBlackPtComp` of the state at `Do`.
                if let Some(converter) = self.converter.as_mut() {
                    converter.set_black_point(do_black_point.unwrap_or_default());
                }
                // An ignored `/CS` (D6): the group in the space of its parent.
                let own = group
                    .space
                    .as_deref()
                    .or(group.color_space.as_deref())
                    .filter(|_| !ignored);
                // A group space without a model: the form left out, its record and the
                // `render.unmodelled` note.
                if let Some(kind) = self.open_group(own, frame, params, mask, depth, intent)? {
                    if let Scope::Form {
                        form, bbox, matrix, ..
                    } = scope
                    {
                        let text = crate::device::unmodelled_text(&kind);
                        let record = self.scope_record(
                            "unmodelled",
                            crate::device::UNMODELLED,
                            text,
                            form,
                            bbox,
                            &matrix.exact,
                        );
                        self.omit(record);
                    }
                    self.unmodeled_kind(kind);
                    if let Some(compose) = self.compose.as_mut() {
                        compose.open(Open::Nothing { depth });
                        compose.depth = depth + 1;
                    }
                    return Ok(false);
                }
                if let Some(compose) = self.compose.as_mut() {
                    compose.depth = depth + 1;
                }
                Ok(true)
            }
            Scope::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => {
                let (built, run) =
                    self.open_mask(mask, matrix.gs.map(f64::from), bbox, clip, *group, depth)?;
                // A mask left out, or one that leaves out what it is over: the paints
                // under it birth the record.
                if let Some((reason, code, text, per_paint)) = self.mask_left.take() {
                    let mut record =
                        self.scope_record(reason, code, text, &mask.group, bbox, &matrix.exact);
                    record.whole = per_paint;
                    self.mask_drop(mask, record, per_paint);
                }
                // The mask is not built — the region is skipped, but its exit will come: a stub
                // record, otherwise the exit would drop the record of the outer region.
                if !built && let Some(compose) = self.compose.as_mut() {
                    compose.open(Open::Nothing { depth });
                    compose.depth = depth + 1;
                }
                Ok(built && run)
            }
            _ => {
                compose.open(Open::Nothing { depth });
                compose.depth = depth + 1;
                Ok(true)
            }
        }
    }

    /// Exit from a region.
    pub(crate) fn compose_leave(&mut self, scope: &Scope<'_>) -> Result<(), Error> {
        if matches!(scope, Scope::Page { .. }) {
            return Ok(());
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        // `BT` without `ET` to the end of the region: the text group is closed at its exit.
        while compose.texts.last().is_some_and(|t| t.level >= level) {
            compose.close_text()?;
        }
        compose.level = level.saturating_sub(1);
        let open = match compose.opens.pop() {
            Some((at, open)) if at == level => open,
            other => {
                let at = other.map(|(at, _)| at);
                debug_assert!(false, "compositor: exit of level {level}, entry {at:?}");
                return Err(Error::Pdf(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    format!(
                        "compositor: exit from the area of level {level}, entry of level {at:?}"
                    ),
                )));
            }
        };
        match open {
            Open::Nothing { depth } => compose.lower(depth),
            Open::Group {
                depth,
                mask,
                convert,
                target,
            } => {
                // A `d0` glyph's group with no show's mask (key 0): gs composes the parts one by
                // one.
                if compose
                    .glyph_groups
                    .iter()
                    .any(|&(at, key)| at == level && key == 0)
                {
                    compose.standard_note(GLYPH_D0_GROUP);
                }
                compose.glyph_groups.retain(|&(at, ..)| at < level);
                compose.pop(mask, convert.as_ref())?;
                compose.lower(depth);
                self.set_target(target);
            }
            Open::Mask {
                depth,
                holder,
                alpha,
                transfer,
                target,
            } => {
                let built =
                    compose.with_stack(|stack, work| stack.pop_mask(alpha, &transfer, work))?;
                compose.spaces.pop();
                compose.purge();
                let built = Built {
                    mask: Some(built),
                    set: depth,
                    used: None,
                    unsure: Cell::new(false),
                    gs_lost: false,
                    lost: false,
                };
                compose.masks.push(holder, built);
                compose.depth = depth;
                self.set_target(target);
            }
        }
        Ok(())
    }

    /// The operators `q`, `Q` — the level for the mask rule; `BT`, `ET` and the showing operators —
    /// the text records of their level.
    pub(crate) fn compose_operator(&mut self, name: OpName) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        match name {
            OpName::Save => compose.depth += 1,
            OpName::Restore => {
                let depth = compose.depth.saturating_sub(1);
                compose.lower(depth);
            }
            OpName::BeginText => {
                if compose.text_at(level).is_none() {
                    compose.texts.push(TextLevel {
                        level,
                        group: None,
                        showing: false,
                        show: 0,
                        fresh: true,
                        tk: true,
                        co: false,
                        seen: std::collections::VecDeque::new(),
                        bytes: 0,
                    });
                }
            }
            OpName::EndText => {
                if compose.text_at(level).is_some() {
                    compose.close_text()?;
                    // A nested `ET` (a Type 3 glyph, a form) does not drop the `TK` group of the
                    // outer text (§9.3.8: the group is the whole outer text object); gs drops it
                    // and complains (measurement of step 5b, `T-vlozhennyy-bt`).
                    if compose.texts.iter().any(|t| t.group.is_some()) {
                        compose.standard_note(NESTED_ET);
                    }
                }
            }
            OpName::Show => {
                if let Some(text) = compose.text_at(level) {
                    text.showing = false;
                    text.show = text.show.wrapping_add(1);
                    text.fresh = true;
                }
            }
        }
        Ok(())
    }

    /// A drawing text showing inside `BT…ET` of its level (§10; ISO 32000-1 §9.3.8). The first such
    /// showing with `TK` true and a mode other than Normal (Compatible, CompatibleOverprint), `ca`
    /// ≠ 1 (`CA` for a stroke) or a taken state mask opens a non-isolated knockout group on the
    /// frame of the parent (in a pattern cell, of the tile) with alpha 1 and Normal; it is closed at
    /// `ET`. The glyphs are objects in it with their own `ca`, mode and mask (§9.3.8: 'Transparency
    /// parameters shall be applied to the glyphs individually'); with `TK` false there is no group.
    /// Under a mask gs puts the showing into its own group — where the output differs, a
    /// `pdf.by_standard` record (`text_overlap`). `render` — `Tr`.
    pub(crate) fn compose_text_show(
        &mut self,
        state: &GState<'_>,
        render: u8,
    ) -> Result<(), Error> {
        let rollback = self.rollback;
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        if compose.text_at(level).is_none() {
            return Ok(());
        }
        // 3 — invisible, 7 — clip only: the showing does not draw.
        let (fill, stroke) = match render {
            0 | 4 => (true, false),
            1 | 5 => (false, true),
            2 | 6 => (true, true),
            _ => return Ok(()),
        };
        let masked = match &state.soft_mask {
            Some(holder) => compose.take_mask(holder).is_some(),
            None => false,
        };
        let tk = state.text_knockout;
        let Some(text) = compose.texts.last_mut().filter(|t| t.level == level) else {
            return Ok(());
        };
        // A showing is drawn in parts (a Type 3 glyph — by its own region): the start of a showing
        // is the first part after the operator event of the previous showing.
        if text.fresh {
            text.fresh = false;
            text.showing = masked;
            text.tk = tk;
            if masked && !tk {
                let freed = text.forget();
                compose.work.free(freed);
            }
        }
        if text.group.is_some() || !tk || rollback.no_text_group {
            return Ok(());
        }
        let mode = mode_of(&state.blend);
        let alpha =
            (fill && unit(state.alpha.fill) != 1.0) || (stroke && unit(state.alpha.stroke) != 1.0);
        if !alpha && !masked && matches!(mode, Mode::Normal | Mode::CompatibleOverprint) {
            return Ok(());
        }
        self.text_group_open(state.overprint.fill)
    }

    /// The late stroke of `spec`, text of `Tr` 2, 6 with a tiling fill: the interpreter sends the
    /// show as a fill (`Tr` 0), its cell, then the stroke (`Tr` 1). A `TK` group that the stroke
    /// alone asks for (`ca` = 1, `CA` ≠ 1) opens before the implicit group of both, which lies in
    /// it (ISO 32000-2 §9.3.8, §11.7.4.4), as for a solid fill.
    pub(crate) fn compose_text_late(&mut self, spec: &FsSpec) -> Result<(), Error> {
        let Some(op) = spec.show else {
            return Ok(());
        };
        let rollback = self.rollback;
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        if rollback.no_text_group || compose.text_at(level).is_none_or(|t| t.group.is_some()) {
            return Ok(());
        }
        self.text_group_open(op)
    }

    /// Open the `TK` group of the current `BT…ET` ([`Device::compose_text_show`]); `op` — the fill
    /// overprint flag of the show.
    fn text_group_open(&mut self, op: bool) -> Result<(), Error> {
        // A show inside a `d1` glyph the cache collects opens no group: its glyphs join the
        // glyph's union, its transparency ignored (ISO 32000-2 9.6.4).
        if self.glyph_collecting() {
            return Ok(());
        }
        let page = self.tile_cut(Rect::new(0, 0, self.width, self.height));
        let page = self.rough_frame(page);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        let space = compose.top_space().cloned();
        let params = Params {
            isolated: false,
            knockout: true,
            alpha: FULL,
            mode: Mode::Normal,
        };
        let depth = compose.with_stack(|stack, work| {
            let frame = stack.top_frame().intersect(&page);
            stack.push_group(frame, params, None, work)?;
            Ok(stack.depth())
        })?;
        compose.spaces.push(space);
        // gs: with `op` on this showing the `TK` group is in `CompatibleOverprint` (the
        // flag is the `op` of the fill at any `Tr`).
        let co = op && !compose.overprint_off();
        if let Some(text) = compose.text_at(level) {
            text.group = Some(depth);
            text.co = co;
            let freed = text.forget();
            compose.work.free(freed);
        }
        Ok(())
    }

    /// The page group (§2.2, §6.6, §11; the gs rule: any `/Group` dictionary).
    fn page_group(&mut self, group: Option<&Group>) -> Result<(), Error> {
        let Some(group) = group else {
            if let Some(compose) = self.compose.as_mut() {
                compose.start(None)?;
            }
            return Ok(());
        };
        let mut own = group.space.as_deref().or(group.color_space.as_deref());
        if let (Some(own), Some(converter), Some(resources)) =
            (own, self.converter.as_mut(), &self.resources)
        {
            converter.mark_page_space(resources, own)?;
        }
        // A broken CalGray or CalRGB `/CS`: gs 10.08 composes the page as without `/CS`
        // (measure `p5_gspace`: `pg_calgray_broken`, `pg_calrgb_broken` = `pg_nocs` on
        // tiffsep and png16m), so does the engine, with a `pdf.gs_repair` note.
        if let Some((family, table)) = self.group_cal_broken(group)? {
            let text = format!(
                "page group: the /CS {family} dictionary is broken (ISO 32000-2 Table {table}, \
                 8.6.5): ignored, the page is composed as without /CS"
            );
            if let Some(compose) = self.compose.as_mut() {
                compose.repaired_note(text);
                compose.page_cs_dropped = true;
            }
            own = None;
        }
        let mut first = None;
        let found = match own {
            None => Some((None, (self.output_space(), None))),
            Some(own) => {
                let mut from = 0;
                loop {
                    let Some(taken) = self.group_walk(own, from, &mut first)? else {
                        break None;
                    };
                    from = taken.at + 1;
                    match self.page_group_space(taken.group.clone())? {
                        Ok(space) => break Some((Some(taken), space)),
                        Err(kind) => {
                            first.get_or_insert(kind);
                        }
                    }
                }
            }
        };
        let Some((taken, (space, convert))) = found else {
            if let Some(compose) = self.compose.as_mut() {
                let kind = first.unwrap_or_default();
                compose.unmodeled.push(format!("page group space: {kind}"));
                compose.page_cs_dropped = true;
                compose.start(None)?;
            }
            return Ok(());
        };
        if let (Some(kind), Some(taken)) = (first, taken.filter(|taken| taken.at > 0)) {
            self.group_fallback_note("page", &kind, &taken);
            if let Some(compose) = self.compose.as_mut() {
                compose.page_cs_dropped = true;
            }
        }
        if let Some(compose) = self.compose.as_mut() {
            compose.start(Some((group.knockout, &space)))?;
            // Without a conversion of its own the page keeps the one it began with: the return leg
            // of a proof profile, else none.
            if convert.is_some() {
                compose.page_convert = convert;
            }
        }
        let target = self.top_target();
        self.set_target(target);
        Ok(())
    }

    /// The family and the table of the `/CS` of `group` when it is a broken CalGray or CalRGB
    /// dictionary (ISO 32000-2 8.6.5, Tables 62, 63; [`ifpdf_color::Converter::cal_broken`]):
    /// the standard gives such a group space no fallback.
    ///
    fn group_cal_broken(&mut self, group: &Group) -> Result<Option<(&'static str, u8)>, Error> {
        let Some(own) = group.space.as_deref().or(group.color_space.as_deref()) else {
            return Ok(None);
        };
        let broken = match self.converter.as_mut() {
            Some(converter) => converter.cal_broken(own)?,
            None => false,
        };
        Ok(match (broken, own) {
            (false, _) => None,
            (true, ColorSpace::CalGray(_)) => Some(("CalGray", 62)),
            (true, _) => Some(("CalRGB", 63)),
        })
    }

    /// The space of the page group of the `/CS` with the group space `own` and the conversion of its
    /// buffer into the output (`None`: the output itself), or the kind without a model. Under a
    /// proof profile the output is the simulated device
    /// ([`ifpdf_color::Converter::compose_under_proof`]).
    #[allow(clippy::type_complexity)]
    fn page_group_space(
        &mut self,
        own: GroupSpace,
    ) -> Result<Result<(GroupSpace, Option<BufferConvert>), String>, Error> {
        let space = self.group_within(own, None);
        if (self.converter.as_ref()).map_or(space.is_output(), |c| c.is_page_space(&space)) {
            return Ok(Ok((self.output_space(), None)));
        }
        // Black point compensation by the option (§11.4.7; landing 8).
        //
        //
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        converter.set_black_point(ifpdf_content::BlackPoint::Default);
        Ok(converter
            .page_convert(&space)?
            .map(|link| (space, Some(link)))
            .map_err(str::to_string))
    }

    /// The space the group `/CS` `own` takes from the place `from` of the walk
    /// ([`ifpdf_color::Converter::group_walk`]); `first` keeps the first refusal.
    fn group_walk(
        &mut self,
        own: &ColorSpace,
        from: usize,
        first: &mut Option<String>,
    ) -> Result<Option<ifpdf_color::GroupTaken>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            first.get_or_insert_with(|| "colour conversion is removed".into());
            return Ok(None);
        };
        let walk = converter.group_walk(own, from)?;
        if let Some(kind) = walk.refused {
            first.get_or_insert_with(|| kind.to_string());
        }
        Ok(walk.taken)
    }

    /// The `pdf.by_standard` note of a `which` (page or form) group whose ICCBased `/CS` the engine
    /// cannot use (`kind`) and that took `taken`: its `/Alternate` or the Device space by `/N`.
    fn group_fallback_note(&mut self, which: &str, kind: &str, taken: &ifpdf_color::GroupTaken) {
        let family = taken.space.family();
        let taken = match taken.alternate {
            true => format!("its /Alternate {family}"),
            false => format!("{family} by /N"),
        };
        let text = format!(
            "{which} group: the profile of the ICCBased /CS is not usable ({kind}), the group takes \
             {taken} (ISO 32000-2 8.6.5.5, Table 65, Alternate)"
        );
        if let Some(compose) = self.compose.as_mut() {
            compose.standard_note(&text);
        }
    }

    /// The gs overprint space of an image under its own `/SMask`: DeviceGray, DeviceCMYK,
    /// Separation, DeviceN, ICCBased Gray and CMYK with the recipe profile of the same number of
    /// components (byte for byte, as for groups), Indexed over Separation and DeviceN. The
    /// others — R1a.
    fn gs_image_op_space(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        Ok(match space {
            ColorSpace::DeviceGray
            | ColorSpace::DeviceCMYK
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. } => true,
            // `gray: KOnly`: CalGray is read as DeviceGray.
            ColorSpace::CalGray(_) => self.gray_replaced(space)?,
            ColorSpace::Indexed { base, .. } => matches!(
                **base,
                ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
            ),
            ColorSpace::IccBased { n: n @ (1 | 4), .. } => {
                let device = if *n == 1 {
                    ColorSpace::DeviceGray
                } else {
                    ColorSpace::DeviceCMYK
                };
                // The gs rule: ICCBased Gray with gray profile bytes — DeviceGray also in the
                // standard mode.
                //
                match (self.gs_group_space(space)?, self.gs_group_space(&device)?) {
                    (Ok(file), Ok(recipe)) => file.same(&recipe),
                    _ => false,
                }
            }
            _ => false,
        })
    }

    /// `gray: KOnly`: the space is read as DeviceGray
    /// ([`ifpdf_color::Converter::gray_replaced`]); no converter — `false`.
    pub(crate) fn gray_replaced(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        match self.converter.as_mut() {
            Some(converter) => Ok(converter.gray_replaced(space)?),
            None => Ok(false),
        }
    }

    /// The space is read as DeviceCMYK ([`ifpdf_color::Converter::cmyk_replaced`]); no
    /// converter: `false`.
    pub(crate) fn cmyk_replaced(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        match self.converter.as_mut() {
            Some(converter) => Ok(converter.cmyk_replaced(space)?),
            None => Ok(false),
        }
    }

    /// The `/CS` of a group is looked up ([`ifpdf_color::Converter::mark_group_space`]).
    fn mark_group_space(&mut self, space: &ColorSpace) -> Result<(), Error> {
        match self.converter.as_mut() {
            Some(converter) => Ok(converter.mark_group_space(space)?),
            None => Ok(()),
        }
    }

    fn gs_group_space(&mut self, space: &ColorSpace) -> Result<Result<GroupSpace, String>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        Ok(converter.gs_group_space(space)?.map_err(str::to_string))
    }

    /// The group space `space` under `parent` by ISO 32000-2 §11.7.2 (c).
    ///
    fn group_within(&mut self, space: GroupSpace, parent: Option<&GroupSpace>) -> GroupSpace {
        match self.converter.as_mut() {
            Some(converter) => converter.group_within(space, parent),
            None => space,
        }
    }

    fn group_space(&mut self, space: &ColorSpace) -> Result<Result<GroupSpace, String>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        Ok(converter.group_space(space)?.map_err(str::to_string))
    }

    fn buffer_convert(
        &mut self,
        from: &GroupSpace,
        to: &GroupSpace,
        intent: ifpdf_color::Intent,
    ) -> Result<Result<BufferConvert, String>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        Ok(converter
            .buffer_convert(from, to, intent)?
            .map_err(str::to_string))
    }

    /// A form group whose `/CS` ISO 32000-2 §11.6.6, Table 145 excludes: Lab, an ICCBased Lab
    /// profile, Pattern, Indexed, Separation, DeviceN. The `/CS` takes effect only in an isolated
    /// group (Table 145). By D2, as the gs measurement of the table shows, the group draws as its
    /// twin without `/CS` ([`Forbidden::Ignore`]): outside a soft mask a Lab one; inside a mask a
    /// Lab, an Indexed and a Separation whose alternate is sound. With any other the form is not
    /// drawn ([`Forbidden::Skip`]). The `pdf.content` note names the clause.
    ///
    ///
    /// "Sound" is checked for a Cal alternate (`cal_broken` of the converter, `sep_all_bad`: a
    /// broken CalRGB).
    ///
    ///
    ///
    ///
    fn group_forbidden(&mut self, group: &Group) -> Result<Option<Forbidden>, Error> {
        let Some(in_mask) = self.compose.as_ref().map(Compose::in_mask) else {
            return Ok(None);
        };
        if !group.isolated {
            return Ok(None);
        }
        let (key, own) = match (&group.space, &group.color_space) {
            (Some(own), _) => ("CS", own),
            (None, Some(own)) => ("ColorSpace", own),
            (None, None) => return Ok(None),
        };
        let family = match &**own {
            ColorSpace::Lab(_) => "Lab",
            ColorSpace::IccBased { .. } => {
                let lab = match self.converter.as_mut() {
                    Some(converter) => converter.lab_based(own)?,
                    None => false,
                };
                if !lab {
                    return Ok(None);
                }
                "ICCBased Lab"
            }
            ColorSpace::Indexed { .. }
            | ColorSpace::Pattern { .. }
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. } => own.family(),
            _ => return Ok(None),
        };
        let ignored = match &**own {
            ColorSpace::Lab(_) => true,
            ColorSpace::Indexed { .. } => in_mask,
            ColorSpace::Separation { alternate, .. } if in_mask => match self.converter.as_mut() {
                Some(converter) => !converter.cal_broken(alternate)?,
                None => true,
            },
            _ => false,
        };
        let (forbidden, outcome) = if ignored {
            (
                Forbidden::Ignore,
                "ignored, the group is composed in the space of its parent",
            )
        } else {
            (Forbidden::Skip, "the form is not drawn")
        };
        let text = format!(
            "form group: /{key} {family} is not a group colour space (ISO 32000-2 §11.6.6, \
             Table 145: a device or CIE-based space): {outcome}"
        );
        if let Some(compose) = self.compose.as_mut() {
            compose.content_note(text.clone());
            self.group_text = Some(text);
        }
        Ok(Some(forbidden))
    }

    /// A mask group whose `/CS` ISO 32000-2 §11.6.6, Table 145 excludes: Lab, an ICCBased Lab profile,
    /// Pattern, Indexed, Separation, DeviceN. By D2, as the gs measurements show (`table_summary.tsv`
    /// `col.maskcs.*`), both Luminosity and Alpha masks ignore Lab, ICCBased Lab, Indexed, non-NChannel
    /// DeviceN, and Pattern ([`Forbidden::Ignore`], built in gray/alpha; Luminosity Pattern repairs
    /// with `pdf.gs_repair` per gs error, Alpha Pattern emits `pdf.content`), while Separation and
    /// NChannel skip drawing the object under the mask ([`Forbidden::Skip`]).
    ///
    fn mask_forbidden(&mut self, group: &Group, alpha: bool) -> Result<Option<Forbidden>, Error> {
        let (key, own) = match (&group.space, &group.color_space) {
            (Some(own), _) => ("CS", own),
            (None, Some(own)) => ("ColorSpace", own),
            (None, None) => return Ok(None),
        };
        let (family, forbidden) = match &**own {
            ColorSpace::Lab(_) => ("Lab", Forbidden::Ignore),
            ColorSpace::IccBased { .. } => {
                let lab = match self.converter.as_mut() {
                    Some(converter) => converter.lab_based(own)?,
                    None => false,
                };
                if !lab {
                    return Ok(None);
                }
                ("ICCBased Lab", Forbidden::Ignore)
            }
            ColorSpace::Indexed { .. }
            | ColorSpace::Pattern { .. }
            | ColorSpace::DeviceN {
                nchannel: false, ..
            } => (own.family(), Forbidden::Ignore),
            ColorSpace::Separation { .. } => (own.family(), Forbidden::Skip),
            ColorSpace::DeviceN { .. } => ("NChannel", Forbidden::Skip),
            _ => return Ok(None),
        };
        let outcome = match forbidden {
            Forbidden::Ignore => "ignored, the mask is built in gray",
            Forbidden::Skip => "the object under the mask is not drawn",
        };
        let text = format!(
            "soft mask group: /{key} {family} is not a group colour space (ISO 32000-2 §11.6.6, \
             Table 145: a device or CIE-based space): {outcome}"
        );
        if let Some(compose) = self.compose.as_mut() {
            if !alpha && matches!(&**own, ColorSpace::Pattern { .. }) {
                compose.repaired_note(text);
            } else {
                compose.content_note(text.clone());
                self.group_text = Some(text);
            }
        }
        Ok(Some(forbidden))
    }

    /// Open a form group (§6.1): the space `own` — the `/CS` of an isolated group, none when it is
    /// ignored ([`Forbidden::Ignore`]). In a soft mask — the
    /// auxiliary mask profile by the number of components of `/CS`, the buffer is converted at
    /// closing into the space of the parent (the mask's gray or the auxiliary space of the outer
    /// group). `intent` — the intent of converting the buffer into the parent (Ts4, ISO 32000-2
    /// §11.6.6): that of the state on the `Do` of the group, and in the content of a soft mask
    /// too. The buffer of the mask itself is not opened by this function, and it is not converted:
    /// it is the mask's gray (decision of 2026-12-01, a luminosity mask without colour
    /// management).
    fn open_group(
        &mut self,
        own: Option<&ColorSpace>,
        frame: Rect,
        params: Params,
        mask: Option<usize>,
        depth: usize,
        intent: ifpdf_color::Intent,
    ) -> Result<Option<String>, Error> {
        let in_mask = self.compose.as_ref().is_some_and(Compose::in_mask);
        let parent = self.compose.as_ref().and_then(|c| c.top_space().cloned());
        let mut space = parent.clone();
        let mut convert = None;
        // The buffer of the mask itself is the mask's gray.
        let parent_space = parent
            .clone()
            .or_else(|| in_mask.then(|| GroupSpace::mask(ifpdf_color::link::Model::Gray)));
        if params.isolated
            && let (Some(own), Some(parent)) = (own, parent_space.as_ref())
        {
            // The space of the group only when the link of the buffer is built: else an ICCBased
            // `/CS` takes its fallback ([`Device::group_walk`]); a space none of which
            // builds is a kind without a model, the form left out.
            self.mark_group_space(own)?;
            let mut first = None;
            let mut from = 0;
            let found = loop {
                let Some(taken) = self.group_walk(own, from, &mut first)? else {
                    break None;
                };
                from = taken.at + 1;
                let found = self.group_within(taken.group.clone(), Some(parent));
                if found.same(parent) {
                    break Some((taken, found, None));
                }
                match self.buffer_convert(&found, parent, intent)? {
                    Ok(link) => break Some((taken, found, Some(link))),
                    Err(kind) => {
                        first.get_or_insert(kind);
                    }
                }
            };
            let Some((taken, found, link)) = found else {
                let kind = first.unwrap_or_default();
                return Ok(Some(format!("group space: {kind}")));
            };
            if let (Some(kind), true) = (first, taken.at > 0) {
                self.group_fallback_note("form", &kind, &taken);
            }
            match link {
                Some(link) => {
                    convert = Some(link);
                    space = Some(found);
                }
                None if space.is_some() => space = Some(found),
                None => {}
            }
        }
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        let layout = space
            .as_ref()
            .filter(|_| convert.is_some() || params.isolated)
            .map(|s| Layout {
                process: s.channels() as u8,
                spots: if in_mask { 0 } else { compose.spots },
            });
        compose.with_stack(|stack, work| stack.push_group(frame, params, layout, work))?;
        compose.spaces.push(space);
        compose.open(Open::Group {
            depth,
            mask,
            convert,
            target,
        });
        let target = self.top_target();
        self.set_target(target);
        Ok(None)
    }

    /// `d0` in a Type 3 glyph shown at `/TK false`: by ISO 32000-2 9.3.8 the glyph is one
    /// elementary object, so its paints compose as a non-isolated knockout group (11.4.6: each
    /// paint with the group's initial backdrop), each paint with the graphics state of its own
    /// paint (`ca`, `/BM`, and the soft mask in force at it: the show's, one the glyph sets
    /// itself, or none after `/SMask /None`, 11.6.5.1); the group composites at Normal, alpha 1
    /// and no mask, as 9.3.8 gives the text group at `/TK true`, applied to one glyph. The group
    /// closes with the glyph's region ([`Device::compose_leave`]). A glyph whose cache collects
    /// its fills opens none (they paint once as its shape). A `d1` glyph (`d1`) the cache refuses
    /// opens one under the show's soft mask (D4): its fills, each painted with the show's colour,
    /// `ca` and mask (9.6.4), compose once.
    pub(crate) fn compose_glyph_group(
        &mut self,
        state: &GState<'_>,
        d1: bool,
    ) -> Result<(), Error> {
        if self.glyph_collecting() || (d1 && state.soft_mask.is_none()) {
            return Ok(());
        }
        let holder = state.soft_mask.as_ref();
        let page = self.tile_cut(Rect::new(0, 0, self.width, self.height));
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        let depth = match compose.opens.last() {
            Some(&(at, Open::Nothing { depth })) if at == level => depth,
            _ => return Ok(()),
        };
        // A show at `/TK false`: under a mask (`showing`) or with none in force.
        if !compose
            .texts
            .last()
            .is_some_and(|t| !t.tk && (t.showing || holder.is_none()))
        {
            return Ok(());
        }
        // The gs mode: with no show's mask gs composes the glyph's parts one by one, so no
        // group.
        if holder.is_none() && compose.rules.gs_glyph_group {
            return Ok(());
        }
        // The show's mask not drawable (lost, not built): no group, as without one.
        if holder.is_some_and(|holder| !compose.holds_mask(holder)) {
            return Ok(());
        }
        let space = compose.top_space().cloned();
        let params = Params {
            isolated: false,
            knockout: true,
            alpha: FULL,
            mode: Mode::Normal,
        };
        compose.with_stack(|stack, work| {
            let frame = stack.top_frame().intersect(&page);
            stack.push_group(frame, params, None, work)
        })?;
        compose.spaces.push(space);
        compose.opens.pop();
        compose.open(Open::Group {
            depth,
            mask: None,
            convert: None,
            target,
        });
        // The key 0: no show's mask (gs composes the parts one by one: the group's note).
        let key = holder.map_or(0, |holder| Arc::as_ptr(holder) as usize);
        compose.glyph_groups.push((level, key));
        let target = self.top_target();
        self.set_target(target);
        Ok(())
    }

    /// A paint in a `d0` glyph's knockout group under a soft mask the glyph set itself while the
    /// show has one, no group opened inside the glyph between: drawn under its own mask only
    /// (ISO 32000-2 11.6.5.1, the group at mask 1, 9.3.8), where gs composites the show's mask
    /// over it (measure `m2_glyph`): the [`GLYPH_OWN_MASK`] note.
    pub(crate) fn glyph_own_mask_note(&mut self, state: &GState<'_>) {
        let Some(compose) = self.compose.as_mut() else {
            return;
        };
        let (Some(holder), Some(&(level, key))) =
            (state.soft_mask.as_ref(), compose.glyph_groups.last())
        else {
            return;
        };
        if key == 0 || Arc::as_ptr(holder) as usize == key {
            return;
        }
        // A group or mask opened inside the glyph (a form) composes its own content's masks.
        let inner = (compose.opens.iter().rev())
            .take_while(|(at, _)| *at > level)
            .any(|(_, open)| !matches!(open, Open::Nothing { .. }));
        if !inner {
            compose.standard_note(GLYPH_OWN_MASK);
        }
    }

    /// A kind without a model on this page: the `render.unmodelled` note naming it, once per page
    /// (`render_pass`); the site births the object's record.
    pub(crate) fn unmodeled_kind(&mut self, kind: String) {
        if let Some(compose) = self.compose.as_mut()
            && !compose.unmodeled.contains(&kind)
        {
            compose.unmodeled.push(kind);
        }
    }

    /// Building a soft mask at `gs` (§8.1, §8.2): `Ok(false)` — the content is not executed (the
    /// mask is not built).
    fn open_mask(
        &mut self,
        holder: &Arc<SoftMask>,
        matrix: [f64; 6],
        bbox: &ifpdf_model::Rect,
        clip: &Arc<Clip>,
        group: Option<&Group>,
        depth: usize,
    ) -> Result<(bool, bool), Error> {
        let Some(group) = group else {
            // A mask group without `/Group`: gs ignores the mask with an error (§8.1) — G.
            let text = "soft mask group without /Group: the mask is ignored";
            if let Some(compose) = self.compose.as_mut() {
                // Once for the page, as it is said.
                if !compose.repairs.iter().any(|said| said == text) {
                    compose.repairs.push(text.into());
                }
                // The page's note is this text after `compositor: ` (`run_attempt`).
                self.mask_left = Some((
                    "mask_dropped",
                    "pdf.gs_repair",
                    format!("compositor: {text}"),
                    false,
                ));
            }
            return Ok((false, false));
        };
        let space = group.space.as_ref().or(group.color_space.as_ref());
        // The `/CS` profile of the mask group (ICCBased, CalGray, CalRGB, Lab) is not applied, as
        // in gs — the mask is built by the path 'without `/CS`': a gray buffer, the colours of the
        // content — by the auxiliary mask profiles by their own model, `/BC` — by the PLRM formula
        // by the number of components of `/CS`. A departure from §11.5.3 by the word of the
        // maintainer: no `pdf.by_standard` record and no gs mode rule. A `/CS` that §11.6.6
        // excludes (Lab and ICCBased with Lab data among them) has its own note
        // ([`Self::mask_forbidden`]).
        //
        let alpha = holder.subtype.as_bytes() == b"Alpha";
        let forbidden = self.mask_forbidden(group, alpha)?;
        let skip = forbidden == Some(Forbidden::Skip);
        // The objects under the mask are not drawn: each paint's record, the note's text.
        if let Some(text) = self.group_text.take().filter(|_| skip) {
            self.mask_left = Some(("group", "pdf.content", text, true));
        }
        // `/TR`: 256 nodes for an 8-bit stack, 257 for a 16-bit one (§19.9).
        let sixteen = self.compose.as_ref().is_some_and(|c| c.sixteen);
        let transfer = match self.converter.as_mut() {
            Some(converter) if sixteen => converter
                .transfer16(holder.transfer.as_ref())?
                .map(|t| Transfer::D16(Box::new(t))),
            Some(converter) => converter
                .transfer(holder.transfer.as_ref())?
                .map(|t| Transfer::D8(Box::new(t))),
            None => None,
        };
        let Some(transfer) = transfer else {
            return Ok((false, false));
        };
        // The object under the mask is not drawn (D2): a mask of zero everywhere.
        let transfer = match transfer {
            _ if !skip => transfer,
            Transfer::D8(_) => Transfer::D8(Box::new([0; 256])),
            Transfer::D16(_) => Transfer::D16(Box::new([0; 257])),
        };
        let backdrop = if alpha {
            None
        } else {
            self.backdrop(holder, space.map(|s| s.components()))
        };
        // A fact reader of the clip (the outer box gives the mask's frame).
        let area = self.clip_of(clip)?;
        let outer = area.outer();
        let (width, height) = (self.width, self.height);
        let frame = self.placed_frame(bbox, &matrix);
        let clip_rect = Rect::new(
            outer.x0.clamp(0, width as i32) as u32,
            outer.y0.clamp(0, height as i32) as u32,
            outer.x1.clamp(0, width as i32) as u32,
            outer.y1.clamp(0, height as i32) as u32,
        );
        let unclipped = frame.intersect(&clip_rect);
        let non_empty_bbox = !unclipped.is_empty();
        let frame = self.rough_frame(unclipped);
        // A mask with no pixel in the window of a rough render runs no content.
        let run = !frame.is_empty() || !self.image_cut.rough() || !self.cuttable();
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok((false, false));
        };
        if !skip && non_empty_bbox && matrix_turned_or_skewed(&matrix) {
            compose.standard_note(MASK_EDGE_ROTATED);
        }
        compose.with_stack(|stack, work| stack.push_mask(frame, backdrop, work))?;
        compose.spaces.push(None);
        compose.open(Open::Mask {
            depth,
            holder: Arc::downgrade(holder),
            alpha,
            transfer,
            target,
        });
        compose.depth = depth + 1;
        self.set_target(Target::MaskGray);
        Ok((true, run))
    }

    /// The gray background GB from `/BC` (§8.2): only with `/CS` of the mask group; the components
    /// — the lesser of the counts of `/BC` and `/CS`.
    fn backdrop(&self, holder: &SoftMask, components: Option<usize>) -> Option<f32> {
        let components = components?;
        let value = holder.backdrop.as_ref()?;
        let resolved = match value.object() {
            Some(Object::Ref(id)) => self.doc.value(*id).ok().flatten()?,
            _ => value.clone(),
        };
        let Some(Object::Array(items)) = resolved.object() else {
            return None;
        };
        let numbers: Vec<f32> = items
            .iter()
            .take(components)
            .map(|item| match item {
                Object::Int(n) => *n as f32,
                Object::Real(r) => r.gs().0,
                _ => 0.0,
            })
            .collect();
        ifpdf_blend::scene::gray_backdrop(&numbers)
    }

    /// Fill the segments `runs` with the current colour `ink`/`mask` of the device in the state
    /// `state` (§4, §7.2, §9).
    pub(crate) fn compose_fill(&mut self, runs: &Runs, state: &GState<'_>) -> Result<(), Error> {
        self.compose_look(runs, &Look::of(state))
    }

    /// Fill `runs` with the kind `look` (for a Type 3 glyph with a cache — the kind of its first
    /// fill).
    pub(crate) fn compose_look(&mut self, runs: &Runs, look: &Look) -> Result<(), Error> {
        let opm1 = self.converter.as_ref().is_some_and(|c| c.opm1());
        self.compose_look_opm(runs, look, opm1)
    }

    /// Whether the painting of `look` would change state that a later drawing or the page's notes
    /// read, were its runs nonempty, read without changing state in the order of
    /// [`Device::compose_look_opm`]: `op_seen` and the plain-spots note; the last drawn set, in a
    /// `TK` group that reads it at its `ET` ([`Compose::close_text`]); the first use of a state
    /// mask, by which gs loses the mask at a `Q` (`Rules::gs_mask_lost`, [`Compose::lower`]) and
    /// which outside that rule two notes read, within a bound ([`Compose::may_search`]). The
    /// compositor's start and `mask_state` are not among them: such a painting's empty cut runs
    /// end it as P2's do. A rough render makes no uncut search.
    ///
    pub(crate) fn uncut_reads(&self, look: &Look) -> bool {
        self.first_open() && self.compose.as_ref().is_some_and(Compose::search)
            || self.last_open(look.overprint || look.fill_op)
            || self.reads(look, true)
    }

    /// [`Device::uncut_reads`] of a draw by a shading, whose record may stand for it: outside
    /// `Rules::gs_mask_lost` the first use of a mask does not count, as the draw's group takes the
    /// mask before the record is asked ([`Device::compose_shading_begin`]).
    pub(crate) fn draw_reads(&self, look: &Look) -> bool {
        self.frame_reads_look(look, false)
    }

    /// [`Device::uncut_reads`] of a paint in a `d1` glyph, which is answered by a clip built whole:
    /// not for a note, so there the mask of a glyph whose frame misses H's rows (`misses`) is
    /// [`Built::unsure`].
    pub(crate) fn frame_reads_look(&self, look: &Look, misses: bool) -> bool {
        let Some(compose) = self.compose.as_ref() else {
            return false;
        };
        let lost = compose.rules.gs_mask_lost;
        if misses
            && !lost
            && let Some(built) = compose.first_use(look)
        {
            built.unsure.set(true);
        }
        self.reads(look, lost)
    }

    /// [`Device::uncut_reads`]; `mask`: the first use of a mask counts.
    fn reads(&self, look: &Look, mask: bool) -> bool {
        if self.image_cut.rough() {
            return false;
        }
        let Some(compose) = self.compose.as_ref() else {
            return false;
        };
        if compose.texts.iter().any(|text| text.co) {
            return true;
        }
        if mask
            && let Some(built) = compose.first_use(look)
            && (compose.rules.gs_mask_lost || compose.may_search(built))
        {
            return true;
        }
        let layout = compose.layout();
        let mut overprint_flag = look.overprint;
        if look.stroke_ca.is_some()
            && look.fill_op != look.overprint
            && compose.in_text_group()
            && compose.rules.gs_text_stroke_op
        {
            overprint_flag = look.fill_op;
        }
        let op = overprint_flag && !compose.overprint_off();
        let op = op && !(self.rollback.process_no_overprint && !overprint_space(&look.space));
        if !op {
            return false;
        }
        if !compose.op_seen {
            return true;
        }
        plain_mode(&look.space, look.mode)
            && layout.spots > 0
            && !compose.standard.iter().any(|t| t == PLAIN_SPOTS)
    }

    /// Whether what the tiles of a pattern paint past the window decides a pixel in it, as
    /// [`Device::uncut_reads`] says of a path; `None`: it does where the cell may turn overprint on.
    /// `masked`: the paint has a soft mask, the one that its tiles share
    /// ([`Device::tiles_group_open`]); one set in the cell lives and is lost within a tile (ISO 32000-2 11.6.7).
    pub(super) fn cell_reads(&self, masked: bool) -> Option<bool> {
        self.compose.as_ref().map_or(Some(false), |compose| {
            // A rough render makes no search, and cuts the group that would take the mask to H.
            if self.image_cut.rough() {
                return Some(false);
            }
            let mask = compose.rules.gs_mask_lost && masked;
            // The last drawn set, which every solid paint of the cell moves, or one with overprint.
            // Asked only once overprint is on, for a region held whole follows the zoom: a tiling
            // before it, past the window, still does not tell the set to a text after it.
            let last = compose.rules.gs_text_co && compose.op_seen && self.image_cut.window;
            let reads =
                mask || compose.texts.iter().any(|text| text.co) || last && self.last_open(false);
            (reads || compose.op_seen && !last).then_some(reads)
        })
    }

    /// The object `runs` with the kind `look` in the colour `ink` of the device; `opm1` — the OPM 1
    /// in effect for its conversion. The temporary group of the object (a mask; overprint in a mode
    /// other than Normal, §9.3) for a stroke with `ca` ≠ `CA` — the record [`STROKE_TEMP_CA`].
    fn compose_look_opm(&mut self, runs: &Runs, look: &Look, opm1: bool) -> Result<(), Error> {
        let state = look;
        let rollback = self.rollback;
        let double = std::mem::take(&mut self.double);
        // The gs mode: the fill pixels touched by more than one segment of a row, once per extra
        // segment; outside the gs mode and for the parts of `B`, the stroke, text — empty (there
        // the record [`DOUBLE_PAINT`]).
        let twice = std::mem::take(&mut self.twice);
        // A drawing operation of a Type 3 glyph procedure without a cache (`d0`; gs error O9).
        let glyph_d0 = self.in_glyph() && !self.glyph_collecting();
        // Empty cut runs whose uncut runs a search found nonempty paint nothing but change the
        // state the search was run for ([`Device::uncut_reads`]).
        let uncut = std::mem::take(&mut self.uncut);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        if runs.is_empty() && !uncut {
            return Ok(());
        }
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        compose.mask_state(state.masked_state);
        let in_mask = compose.in_mask();
        let layout = match compose.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: compose.spots,
            },
        };
        let process = usize::from(layout.process);
        // The colour is the samples of the buffer (8 bit — cv ≫ 8, 16 bit — cv): the process
        // channels of the target, then the spot colourants.
        let spots = if in_mask { 0 } else { layout.spots };
        let values = &self.ink.values;
        let cv = values
            .iter()
            .take(process)
            .copied()
            .chain((0..spots).map(|i| values.get(4 + i).copied().unwrap_or(0)));
        fill_ink(
            (compose.sixteen, compose.eight),
            &mut compose.ink,
            &mut compose.ink16,
            cv,
        );
        // Fills, strokes and glyphs on the screen input — the level of the 16-bit colour,
        // inside a coloured tiling cell too.
        if compose.screen_input() {
            let eight = compose.eight;
            for v in &mut compose.ink16 {
                *v = ScreenValue::Solid.of(*v, eight);
            }
        }
        let mut ca = unit(state.alpha);
        let (mut opacity, mut shape) = if state.is_shape { (1.0, ca) } else { (ca, 1.0) };
        let mut mode = state.mode;
        // A text stroke in the `TK` group: gs takes overprint from `op`, not `OP` (error O10;
        // ISO 32000-1 Table 58).
        let mut overprint_flag = state.overprint;
        if state.stroke_ca.is_some() && state.fill_op != state.overprint && compose.in_text_group()
        {
            if compose.rules.gs_text_stroke_op {
                overprint_flag = state.fill_op;
            } else {
                compose.count_gs(9, runs);
            }
        }
        let op = overprint_flag && !compose.overprint_off();
        // Rollback A3 (OP): an 'any process' space with `op` — without overprint.
        let op = op && !(rollback.process_no_overprint && !overprint_space(&state.space));
        // `/BM /CompatibleOverprint` without `op`.
        if mode == Mode::CompatibleOverprint && !op {
            if !compose.op_seen {
                compose.left_out();
                return Ok(());
            }
            mode = Mode::Normal;
        }
        if op {
            compose.op_seen = true;
        }
        let plain = op && plain_mode(&state.space, mode);
        let plain = if plain && layout.spots > 0 {
            compose.standard_note(PLAIN_SPOTS);
            false
        } else {
            plain
        };
        let op = op && !plain;
        //
        //
        let overprint = if op {
            compose.drawn.clear();
            if process == 4 {
                compose
                    .drawn
                    .extend((0..4).map(|plane| self.ink.is_drawn(plane)));
            } else {
                let any = (0..4).any(|plane| self.ink.is_drawn(plane));
                compose.drawn.extend((0..process).map(|_| any));
            }
            compose
                .drawn
                .extend((0..layout.spots).map(|i| self.ink.is_drawn(4 + i)));
            if !compose.drawn.iter().any(|&d| d) {
                return Ok(());
            }
            Some(process == 4 && opm1)
        } else {
            None
        };
        // The drawn set of the last painting (the `TK` group of gs at `ET`, O8).
        compose.last_opm1 = overprint == Some(true);
        compose.last_unsure.set(false);
        if overprint.is_some() {
            compose.last_drawn.clone_from(&compose.drawn);
        } else {
            compose.last_drawn.clear();
            compose.last_drawn.resize(process + layout.spots, true);
        }
        let mask = match &state.soft_mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        // The state is changed as by the uncut runs; nothing is painted.
        if runs.is_empty() {
            let group = mask.is_some()
                || overprint.is_some()
                    && (mode != Mode::Normal || glyph_d0 && compose.rules.gs_glyph_group);
            return self.first_event(!group);
        }
        if mask.is_some() {
            let work = compose.overlap_work(&[runs]);
            charge_work(&mut self.spent, &self.limits, work)?;
            compose.text_overlap(&[runs])?;
        }
        let inner = if overprint.is_some() {
            Mode::CompatibleOverprint
        } else {
            mode
        };
        let ink = std::mem::take(&mut compose.ink);
        let ink16 = std::mem::take(&mut compose.ink16);
        let drawn = std::mem::take(&mut compose.drawn);
        let ov = overprint.map(|opm1| Drawn {
            channels: &drawn,
            opm1,
            flat: true,
        });
        let sixteen = compose.sixteen;
        let temp_group = mask.is_some() || (ov.is_some() && mode != Mode::Normal);
        if !temp_group
            && state.mask_no_g
            && let Some(fill_alpha) = state.stroke_ca
            && unit(fill_alpha) != ca
        {
            compose.standard_note(MASK_NO_G_STROKE_CA);
            if compose.rules.gs_stroke_ca {
                ca = unit(fill_alpha);
                (opacity, shape) = if state.is_shape { (1.0, ca) } else { (ca, 1.0) };
            }
        }
        let result = if temp_group {
            let mut group = if rollback.mask_object_alpha {
                object_alpha(opacity, shape)
            } else {
                group_alpha(opacity, shape)
            };
            // A stroke in a temporary group: by the standard the alpha is `CA`, gs takes `ca`
            // (error O11).
            if let Some(fill_alpha) = state.stroke_ca
                && unit(fill_alpha) != ca
            {
                let fill_ca = unit(fill_alpha);
                let gs_group = if state.is_shape {
                    group_alpha(1.0, fill_ca)
                } else {
                    group_alpha(fill_ca, 1.0)
                };
                if !sixteen {
                    compose.standard_note(STROKE_TEMP_CA);
                }
                if compose.rules.gs_stroke_ca {
                    group = gs_group;
                } else if sixteen && gs_group.d16 != group.d16 {
                    compose.count_gs(10, runs);
                }
            }
            let params = Params {
                isolated: mask.is_some() && mode != Mode::Normal,
                knockout: false,
                alpha: group,
                mode,
            };
            let frame = runs_rect(runs);
            let src = Source {
                ink: const_paint(sixteen, &ink, &ink16),
                alpha: FULL,
                shape: FULL,
                mode: inner,
                overprint: ov,
                part: None,
                image: false,
            };
            // Inside a temporary group gs paints a pixel touched twice by the raster also twice:
            // visible if the repeat changes the result in the group — the mode is not Normal (the
            // group is non-knockout). The gs mode paints it once more before the group closes,
            // otherwise — a record.
            //
            let repeat = double > 0 && repeat_changes(src.alpha, src.shape, src.mode, sixteen);
            let again: &[(i32, i32)] = if repeat { &twice } else { &[] };
            if repeat && twice.is_empty() {
                compose.standard_note(DOUBLE_PAINT);
            }
            let space = compose.top_space().cloned();
            let pushed =
                compose.with_stack(|stack, work| stack.push_group(frame, params, None, work));
            match pushed {
                Ok(()) => {
                    compose.spaces.push(space);
                    compose
                        .mark_runs(runs, &src)
                        .and_then(|()| compose.mark_again(again, &src))
                        .and_then(|()| compose.pop(mask, None))
                }
                Err(error) => Err(error),
            }
        } else if glyph_d0 && ov.is_some() && compose.rules.gs_glyph_group {
            // O9 in the gs mode: the nested group is non-isolated, non-knockout, alpha `ca`, mode
            // `CompatibleOverprint`, the frame of the path; inside, alpha 1.
            //
            let alpha = group_alpha(opacity, shape);
            let src = Source {
                ink: const_paint(sixteen, &ink, &ink16),
                alpha: FULL,
                shape: FULL,
                mode: inner,
                overprint: ov,
                part: None,
                image: false,
            };
            let frame = runs_rect(runs);
            let space = compose.top_space().cloned();
            compose
                .with_stack(|stack, work| stack.push_glyph_group(frame, alpha, work))
                .and_then(|()| {
                    compose.spaces.push(space);
                    compose.mark_runs(runs, &src)
                })
                .and_then(|()| {
                    let drawn = Drawn {
                        channels: &drawn,
                        opm1: overprint == Some(true),
                        flat: true,
                    };
                    let popped = match compose.stack.as_mut() {
                        Some(stack) => stack
                            .pop_glyph_group(drawn, &mut compose.work)
                            .map_err(blend_error),
                        None => Ok(()),
                    };
                    compose.spaces.pop();
                    popped
                })
        } else {
            if glyph_d0 && ov.is_some() {
                compose.count_gs(8, runs);
            }
            let src = Source {
                ink: const_paint(sixteen, &ink, &ink16),
                alpha: object_alpha(opacity, shape),
                shape: object_alpha(1.0, shape),
                mode: inner,
                overprint: ov,
                part: None,
                image: false,
            };
            // A pixel the raster covered twice gs composes twice — where this changes the result
            // (not in a knockout group: there the second painting is onto the same backdrop). The
            // gs mode paints it once more, otherwise — a record.
            let repeat = double > 0
                && repeat_changes(src.alpha, src.shape, src.mode, sixteen)
                && !compose.stack.as_ref().is_some_and(Blend::top_knockout);
            if repeat && twice.is_empty() {
                compose.standard_note(DOUBLE_PAINT);
            }
            let again: &[(i32, i32)] = if repeat { &twice } else { &[] };
            compose
                .mark_runs(runs, &src)
                .and_then(|()| compose.mark_again(again, &src))
        };
        compose.ink = ink;
        compose.ink16 = ink16;
        compose.drawn = drawn;
        result
    }

    /// The object `part` with the kind `look` in its own colour (`part.ink` for the time of
    /// painting).
    pub(crate) fn compose_part(&mut self, part: &mut Part, look: &Look) -> Result<(), Error> {
        self.double = part.double;
        self.uncut = part.uncut;
        std::mem::swap(&mut self.ink, &mut part.ink);
        let result = self.compose_look_opm(&part.runs, look, part.opm1);
        std::mem::swap(&mut self.ink, &mut part.ink);
        result
    }

    /// Modes 2 and 6: the overprint group of §11.7.4.4 (`op`, `OP`, `ca` = `CA` ≠ 1, no mask) — the
    /// record [`TEXT_OP_GROUP`].
    pub(crate) fn text_overprint_group(&mut self, state: &GState<'_>) {
        let (ca, sa) = (unit(state.alpha.fill), unit(state.alpha.stroke));
        if state.overprint.fill
            && state.overprint.stroke
            && ca == sa
            && ca != 1.0
            && state.soft_mask.is_none()
            && let Some(compose) = self.compose.as_mut()
            && !compose.overprint_off()
        {
            compose.standard_note(TEXT_OP_GROUP);
        }
    }

    /// The glyphs of a showing in modes 1, 2, 5, 6 overlapped, and the result by the standard
    /// differs from gs: the record [`TEXT_GLYPHS`]. A shading pattern drew outside the frame of the
    /// gs shading group: in a shading group gs does not draw there — the record
    /// [`SHADING_PATTERN_GROUP`], under a mask — [`PATTERN_MASK_CUT`]. In the gs mode the segments
    /// are already clipped by the frame — no record.
    pub(crate) fn compose_shading_cut(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            if compose.pattern_group {
                compose.standard_note(SHADING_PATTERN_GROUP);
            } else if compose.pattern_mask_cut {
                compose.standard_note(PATTERN_MASK_CUT);
            }
        }
    }

    /// After [`Device::compose_shading_begin`], the running shading's group would note
    /// [`SHADING_PATTERN_GROUP`] or [`PATTERN_MASK_CUT`] on a span leaving its frame
    /// ([`Device::compose_shading_cut`]): a note read from spans outside the window.
    pub(crate) fn compose_shading_edge(&self) -> bool {
        self.compose
            .as_ref()
            .is_some_and(|compose| compose.pattern_group || compose.pattern_mask_cut)
    }

    pub(crate) fn text_glyphs_differ(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            compose.standard_note(TEXT_GLYPHS);
        }
    }

    /// The glyphs of a show by a tiling pattern build up, and gs paints them once: the record under
    /// a soft mask (`masked`), or the one of a stroke whose second painting `changes` a pixel.
    ///
    pub(crate) fn text_builds_up(&mut self, masked: bool, changes: bool) {
        if let Some(compose) = self.compose.as_mut()
            && (masked || changes)
        {
            compose.standard_note(if masked { TK_FALSE_MASK } else { TEXT_GLYPHS });
        }
    }

    /// The record [`TEXT_GLYPHS`] is already on the page: there is no need to check glyph overlaps
    /// further.
    pub(crate) fn text_glyphs_noted(&self) -> bool {
        self.compose
            .as_ref()
            .is_some_and(|c| c.standard.iter().any(|t| t == TEXT_GLYPHS))
    }

    /// A stroke `runs` in the colour `ink` of the device (step 5v): one object — the union of the
    /// pieces (ISO 32000-1 §11.6.2; measurement A1–A10: gs composes overlaps once), `CA`, the flag
    /// `OP`, the mode and the state mask; `/BM /CompatibleOverprint` — rule 4, as for a fill
    /// (measurement K1–K12).
    pub(crate) fn compose_stroke(&mut self, runs: &Runs, state: &GState<'_>) -> Result<(), Error> {
        self.compose_look(runs, &Look::stroke(state))
    }

    /// A fill and a stroke by one operator (`B`, `B*`, `b`, `b*`; step 5v), ISO 32000-1 §11.7.4.4 —
    /// as gs does: with `ca` = `CA` = 1 and Normal — the fill, then the stroke; with `op` and `OP`
    /// and `ca` = `CA` — a non-isolated non-knockout group with the alpha ⌊65535·ca + ½⌋ ≫ 8 and
    /// the mode of the state, inside alpha 1 (overprint — `CompatibleOverprint` §9); otherwise a
    /// non-isolated knockout group with alpha 1 and Normal, inside their own alphas and mode. The
    /// group frame `frame` clips (measurement D1 against D15) — the caller computes it
    /// ([`super::stroke::fill_stroke_frame`]).
    ///
    /// Under a soft mask gs puts both parts into the temporary group of the mask (§7.2) with the
    /// alpha `ca`, inside alpha 1 and the same mode — the rule above with `ca` = `CA` = 1; the
    /// frame — what was drawn, without clipping (D16–D18, Zh14, Zh28). With `ca` ≠ `CA` — by the
    /// standard: a knockout group with a mask, the stroke with `CA` (gs takes `ca`),
    /// `pdf.by_standard`.
    pub(crate) fn compose_fill_stroke(
        &mut self,
        fill: Part,
        stroke: Part,
        state: &GState<'_>,
        frame: Rect,
    ) -> Result<(), Error> {
        self.compose_fill_stroke_by(fill, stroke, state, frame, &mut |dev, part, look, _| {
            dev.compose_part(part, look)
        })
    }

    /// [`Device::compose_fill_stroke`] with the painter `paint` of a part (`true` — the
    /// stroke) and its inner look: a pattern part paints its pattern.
    pub(crate) fn compose_fill_stroke_by<F>(
        &mut self,
        mut fill: Part,
        mut stroke: Part,
        state: &GState<'_>,
        frame: Rect,
        paint: &mut F,
    ) -> Result<(), Error>
    where
        F: FnMut(&mut Self, &mut Part, &Look, bool) -> Result<(), Error>,
    {
        // The paint that opened a group for its tiling stroke paints inside it: a second
        // object of that paint takes the open group's inner looks.
        if let Some(open) = self.fs_painting() {
            let (fill_look, stroke_look) = (open.fill.clone(), open.stroke.clone());
            paint(self, &mut fill, &fill_look, false)?;
            return paint(self, &mut stroke, &stroke_look, true);
        }
        // The frame of the temporary mask group in gs — what was drawn, without clipping (D16–D18).
        let drawn = match &state.soft_mask {
            Some(_) => cover(&runs_rect(&fill.runs), &runs_rect(&stroke.runs)),
            None => frame,
        };
        let mut spec = FsSpec::of(state, frame, drawn);
        spec.fill = fill.look.clone();
        spec.stroke = stroke.look.clone();
        // Text `Tr` 2, 6 whose tiling stroke paints at its cell: the group also holds the
        // stroke's area; it opens before the fill and stays open for the cell.
        if let Some(want) = self.fs_want.take() {
            let rect = runs_rect(&want);
            spec.frame = cover(&spec.frame, &rect);
            spec.drawn = cover(&spec.drawn, &rect);
            let Some(group) = self.fill_stroke_open(&spec, Some(&[&fill.runs, &want]))? else {
                return Ok(());
            };
            let (fill_look, stroke_look) = (group.fill.clone(), group.stroke.clone());
            self.fs_push(group, false, true);
            paint(self, &mut fill, &fill_look, false)?;
            return paint(self, &mut stroke, &stroke_look, true);
        }
        let Some(group) = self.fill_stroke_open(&spec, Some(&[&fill.runs, &stroke.runs]))? else {
            return Ok(());
        };
        paint(self, &mut fill, &group.fill, false)?;
        paint(self, &mut stroke, &group.stroke, true)?;
        self.fill_stroke_close(group)
    }

    /// Whether the fill and the stroke of `B`, `b`, `Tr` 2, 6 in `state` go through the implicit
    /// group or the group of a mask: by the state, and at alpha 1 in Normal as one object of a
    /// knockout group ([`Device::fill_stroke_one_object`]).
    pub(crate) fn fill_stroke_grouped(&mut self, state: &GState<'_>) -> Result<bool, Error> {
        if state_grouped(state) {
            return Ok(true);
        }
        self.fill_stroke_one_object(state.overprint.fill && state.overprint.stroke)
    }

    /// Whether a fill and a stroke with both overprint flags (`op`) paint into a knockout group:
    /// the file's own, the page group, the `TK` group of a text or that of a Type 3 glyph. They
    /// are one object there, in a non-isolated, non-knockout group (ISO 32000-2 §11.7.4.4, NOTE 1
    /// for text); painted one by one, the stroke would remove the fill beneath it. In another
    /// group the two ways give one picture.
    fn fill_stroke_one_object(&mut self, op: bool) -> Result<bool, Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        if !op || compose.overprint_off() {
            return Ok(false);
        }
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        Ok(compose.top_knockout())
    }

    /// Open the implicit group of `B`, `b`, `Tr` 2, 6 by `spec` (the rule of
    /// [`Device::compose_fill_stroke`]); its parts paint with the inner looks of the result,
    /// [`Device::fill_stroke_close`] closes it. `overlap` — the parts to check against the
    /// glyphs of the show under a mask, `None` — checked later
    /// ([`Device::fill_stroke_overlap`]). `None` — no group and nothing to paint.
    pub(crate) fn fill_stroke_open(
        &mut self,
        spec: &FsSpec,
        overlap: Option<&[&Runs]>,
    ) -> Result<Option<FsGroup>, Error> {
        let rollback = self.rollback;
        let mode = spec.mode;
        if mode == Mode::CompatibleOverprint {
            // No implicit group: the fill, then the stroke, each with the object's own look (its
            // alpha, flag, mode and mask), as a lone `f` and `S` paint; the page's `pdf.content`
            // note.
            if let Some(compose) = self.compose.as_mut() {
                compose.content_note(FILL_STROKE_COMPATIBLE.into());
            }
            // In a knockout group the clause's group around the two.
            let inner = spec.ca == spec.sa && self.fill_stroke_one_object(spec.op)?;
            if inner {
                self.object_group(
                    spec.frame,
                    Params {
                        isolated: false,
                        knockout: false,
                        alpha: FULL,
                        mode: Mode::Normal,
                    },
                )?;
            }
            return Ok(Some(FsGroup {
                fill: spec.fill.clone(),
                stroke: spec.stroke.clone(),
                inner,
                outer: None,
            }));
        }
        let (ca, sa) = (spec.ca, spec.sa);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        let op = spec.op && !compose.overprint_off();
        let mask = match &spec.mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        let Some(index) = mask else {
            return self.fill_stroke_group(spec, ca, sa, op, None);
        };
        // Both parts are one object under a mask: each is checked against the glyphs of the
        // showing.
        if let Some(parts) = overlap {
            self.fill_stroke_overlap(parts)?;
        }
        if ca != sa {
            // By the standard: the standard does not specify the frame of a knockout group — what
            // was drawn, as for the gs mask group and the twin (a form with `/K true` on the tile
            // frame).
            if let Some(compose) = self.compose.as_mut() {
                compose.standard_note(FILL_STROKE_MASK_CA);
            }
            let params = Params {
                isolated: false,
                knockout: true,
                alpha: FULL,
                mode: Mode::Normal,
            };
            self.object_group(spec.drawn, params)?;
            return Ok(Some(FsGroup {
                fill: spec.fill.inner(f64::from(ca), mode),
                stroke: spec.stroke.inner(f64::from(sa), mode),
                inner: false,
                outer: Some(index),
            }));
        }
        let (opacity, shape) = if spec.is_shape { (1.0, ca) } else { (ca, 1.0) };
        let params = Params {
            isolated: mode != Mode::Normal,
            knockout: false,
            alpha: if rollback.mask_object_alpha {
                object_alpha(opacity, shape)
            } else {
                group_alpha(opacity, shape)
            },
            mode,
        };
        self.object_group(spec.drawn, params)?;
        self.fill_stroke_group(spec, 1.0, 1.0, op, Some(index))
    }

    /// The parts `parts` of one object under a mask against the glyphs of the show
    /// ([`Device::fill_stroke_open`]).
    pub(crate) fn fill_stroke_overlap(&mut self, parts: &[&Runs]) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let work = compose.overlap_work(parts);
        charge_work(&mut self.spent, &self.limits, work)?;
        compose.text_overlap(parts)
    }

    /// Close the group of [`Device::fill_stroke_open`].
    pub(crate) fn fill_stroke_close(&mut self, group: FsGroup) -> Result<(), Error> {
        if group.inner {
            self.object_group_end(None)?;
        }
        match group.outer {
            Some(index) => self.object_group_end(Some(index)),
            None => Ok(()),
        }
    }

    /// Rule §11.7.4.4 without a mask (`compose_fill_stroke`): the alphas `ca`, `sa`, the blend
    /// mode, both overprint flags `op`, the implicit group frame `spec.frame`; `outer` — the
    /// mask of the open temporary group.
    fn fill_stroke_group(
        &mut self,
        spec: &FsSpec,
        ca: f32,
        sa: f32,
        op: bool,
        outer: Option<usize>,
    ) -> Result<Option<FsGroup>, Error> {
        let mode = spec.mode;
        if ca == 1.0 && sa == 1.0 && mode == Mode::Normal && !self.fill_stroke_one_object(op)? {
            // Without a group: the 'after the mask' state — as for the object.
            let direct = |look: &Look| Look {
                masked_state: look.masked_state,
                ..look.inner(1.0, mode)
            };
            return Ok(Some(FsGroup {
                fill: direct(&spec.fill),
                stroke: direct(&spec.stroke),
                inner: false,
                outer,
            }));
        }
        let shape = spec.fill.is_shape;
        let (fill_look, stroke_look, params) = if op && ca == sa {
            let (opacity, shape) = if shape { (1.0, ca) } else { (ca, 1.0) };
            (
                spec.fill.inner(1.0, Mode::Normal),
                spec.stroke.inner(1.0, Mode::Normal),
                Params {
                    isolated: false,
                    knockout: false,
                    alpha: group_alpha(opacity, shape),
                    mode,
                },
            )
        } else {
            (
                spec.fill.inner(f64::from(ca), mode),
                spec.stroke.inner(f64::from(sa), mode),
                Params {
                    isolated: false,
                    knockout: true,
                    alpha: FULL,
                    mode: Mode::Normal,
                },
            )
        };
        self.object_group(spec.frame, params)?;
        Ok(Some(FsGroup {
            fill: fill_look,
            stroke: stroke_look,
            inner: true,
            outer,
        }))
    }

    /// Open the implicit group of an object on the frame `frame` (in the space of the top buffer).
    fn object_group(&mut self, frame: Rect, params: Params) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let space = compose.top_space().cloned();
        compose.with_stack(|stack, work| stack.push_group(frame, params, None, work))?;
        compose.spaces.push(space);
        Ok(())
    }

    /// Close the implicit group of an object with the mask `mask` (the index of the built one).
    fn object_group_end(&mut self, mask: Option<usize>) -> Result<(), Error> {
        match self.compose.as_mut() {
            Some(compose) => compose.pop(mask, None),
            None => Ok(()),
        }
    }

    /// The image group of a `/Matte` image over `space`: the image space as a group under the top
    /// buffer and the link of its buffer into it, by the image's `intent` (ISO 32000-2 §11.6.6).
    /// `None`: no group builds (the space or the link), or the image lies in the content of a soft
    /// mask, whose buffer is the mask gray: the caller de-mattes the image by 11.6.5.2 before any
    /// conversion (`image::dematted`), and the image takes its own colour path.
    ///
    pub(crate) fn matte_group(
        &mut self,
        space: &ColorSpace,
        intent: ifpdf_color::Intent,
    ) -> Result<Option<MatteGroup>, Error> {
        if self.compose_in_mask() {
            return Ok(None);
        }
        let Some(parent) = self.compose.as_ref().and_then(|c| c.top_space().cloned()) else {
            return Ok(Some(MatteGroup::Unneeded));
        };
        self.mark_group_space(space)?;
        let found = match self.group_space(space)? {
            Ok(found) => self.group_within(found, Some(&parent)),
            Err(_) => return Ok(None),
        };
        if found.same(&parent) {
            return Ok(Some(MatteGroup::Built(found, None)));
        }
        Ok(match self.buffer_convert(&found, &parent, intent)? {
            Ok(link) => Some(MatteGroup::Built(found, Some(link))),
            Err(_) => None,
        })
    }

    /// The top buffer is the mask's gray.
    pub(crate) fn compose_in_mask(&self) -> bool {
        self.compose.as_ref().is_some_and(Compose::in_mask)
    }

    /// An image is drawn into a soft mask or under one: its own, the state's, or of the group it
    /// lies in, where gs fits images to the grid and the engine only some (`image::context`). In a
    /// tiling pattern cell the masks and the groups the cell opened count, and `around` it those
    /// outside too.
    pub(crate) fn compose_fits_images(&self, around: bool) -> bool {
        let (spaces, opens) = if around { (0, 0) } else { self.tile_around() };
        self.compose.as_ref().is_some_and(|c| {
            matches!(
                c.object.as_ref().map(|o| &o.close),
                Some(Close::Own(_) | Close::Group(Some(_)))
            ) || c.spaces.iter().skip(spaces).any(Option::is_none)
                || c.opens
                    .iter()
                    .skip(opens)
                    .any(|(_, o)| matches!(o, Open::Group { mask: Some(_), .. }))
        })
    }

    /// Whether the next object painted with the state mask `holder` lies under it.
    pub(crate) fn compose_holds_mask(&self, holder: &Arc<SoftMask>) -> bool {
        self.compose.as_ref().is_some_and(|c| c.holds_mask(holder))
    }

    /// Whether the state mask `holder` was already taken by an earlier object.
    pub(crate) fn compose_mask_used_before(&self, holder: &Arc<SoftMask>) -> bool {
        self.compose
            .as_ref()
            .is_some_and(|c| c.mask_used_before(holder))
    }

    /// The record [`IMAGE_MASK_FIT`], where `differs`: it is asked once, while the page has none.
    pub(crate) fn compose_mask_fit_note(&mut self, differs: impl FnOnce() -> bool) {
        if let Some(compose) = self.compose.as_mut()
            && !compose.standard.iter().any(|t| t == IMAGE_MASK_FIT)
            && differs()
        {
            compose.standard_note(IMAGE_MASK_FIT);
        }
    }

    /// The levels of the stack and the groups open now.
    pub(super) fn compose_open(&self) -> (usize, usize) {
        self.compose
            .as_ref()
            .map_or((0, 0), |c| (c.spaces.len(), c.opens.len()))
    }

    /// The frame of an image: the unit square × CTM (⌊⌋/⌈⌉, with a margin of a pixel) ∩ the
    /// visible. On a CMYK device gs bounds the group of an image under a soft mask of the state by
    /// the corners rounded to 1/256 px. There is no such cut here: the pixel centres, by which an
    /// image lies there, never paint past those corners, and one with its own `/SMask` is not under
    /// that mask (ISO 32000-1, Table 89). Only the gs mode, which fits the image, cuts one `masked`
    /// by the state in a cell, where a whole point of the content lies less than that before a whole
    /// pixel; on the page the cut needs an edge this close to a pixel by itself, and there the frame
    /// stays wide.
    pub(crate) fn image_frame(&self, ctm: &[f64; 6], visible: PixelRect, masked: bool) -> Rect {
        let unit = ifpdf_model::Rect {
            left: 0.0,
            bottom: 0.0,
            right: 1.0,
            top: 1.0,
        };
        let cut = masked
            && self.gs_mode()
            && self.in_tile()
            && self
                .converter
                .as_ref()
                .is_some_and(|converter| !converter.device_additive());
        let (shift, width, height) = (self.offset(), self.width, self.height);
        let grow = if cut {
            let round = |v: f64| (v * 256.0).round() / 256.0;
            device_rect_by(&unit, ctm, shift, width, height, round)
        } else {
            let r = device_rect(&unit, ctm, shift, width, height);
            Rect::new(
                r.x0.saturating_sub(1),
                r.y0.saturating_sub(1),
                (r.x1 + 1).min(width),
                (r.y1 + 1).min(height),
            )
        };
        let u = |v: i32, hi: u32| v.clamp(0, hi as i32) as u32;
        grow.intersect(&Rect::new(
            u(visible.x0, self.width),
            u(visible.y0, self.height),
            u(visible.x1, self.width),
            u(visible.y1, self.height),
        ))
    }

    /// Begin an image in the compositor (§7.2, §7.3, §8.6, §9): alpha, mode and overprint — as for
    /// a fill (`ca`, `/BM`, `op`); `space` — the space of the image (of the fill for a stencil
    /// mask), `opm1` — the OPM 1 in effect (for an image — no). Under a state mask — an isolated
    /// group on the frame `frame` (§7.2); with its own mask `own` — an isolated group with it, the
    /// state mask does not apply (§8.6). `false` — nothing to draw. The image group of a `/Matte`
    /// comes built in `own` ([`Device::matte_group`], by the `/Intent` of the image: Ts4).
    ///
    pub(crate) fn compose_image_begin(
        &mut self,
        state: &GState<'_>,
        space: &ColorSpace,
        opm1: bool,
        frame: Rect,
        mut own: Option<OwnMask>,
        image_mask: bool,
    ) -> Result<bool, Error> {
        let rollback = self.rollback;
        // The gs overprint space for an image under its own mask.
        let gs_space = own.is_some()
            && state.overprint.fill
            && self.compose.is_some()
            && self.gs_image_op_space(space)?;
        // A stencil mask with OPM 1 (`opm1` — only for a stencil mask): the non-drawn process
        // channels of the fill colour.
        //
        let fill_all = !opm1 || (0..4).all(|plane| self.ink.is_drawn(plane));
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        // An implicit group for an image under a state mask — by the gs code only on a page with
        // overprint (not measured): the flag — `op` was drawn.
        compose.mask_state(state.soft_mask.is_some() && compose.op_seen);
        let layout = match compose.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: compose.spots,
            },
        };
        let ca = unit(state.alpha.fill);
        let (opacity, shape) = if state.alpha.is_shape {
            (1.0, ca)
        } else {
            (ca, 1.0)
        };
        let mut mode = mode_of(&state.blend);
        let op = state.overprint.fill && !compose.overprint_off();
        let op = op && !(rollback.process_no_overprint && !overprint_space(space));
        let release = |compose: &mut Compose, own: Option<OwnMask>| {
            if let Some(own) = own {
                for mask in (own.least.into_iter().map(|m| *m)).chain([own.mask]) {
                    mask.release(&mut compose.work);
                }
            }
        };
        if mode == Mode::CompatibleOverprint && !op {
            if !compose.op_seen {
                compose.left_out();
                release(compose, own);
                return Ok(false);
            }
            mode = Mode::Normal;
        }
        if op {
            compose.op_seen = true;
        }
        // Its own mask replaces the state mask, which stays for the following objects (ISO 32000-1,
        // Table 89, `SMask`). gs masks the following objects of the same state with the mask of the
        // image: a `pdf.by_standard` record — when such an object takes the mask. The `/Mask` of an
        // image (a stream or a key) also cancels the state mask (ISO 32000-1 §11.6.4.3: 'Either
        // form of mask in the image dictionary shall override the current soft mask in the graphics
        // state'); gs applies it. The mask counts as taken here, as in gs (the `q`/`Q` rule of the
        // following objects).
        let mask = match (&own, &state.soft_mask) {
            (None, Some(holder)) => {
                if image_mask {
                    // gs without the state mask any more paints as the standard.
                    if let Some(index) = compose.use_mask(holder)
                        && !compose.gs_lost(index)
                        && !compose.unsure(index)
                    {
                        compose.standard_note(MASK_OVER_STATE);
                    }
                    None
                } else {
                    compose.take_mask(holder)
                }
            }
            (Some(_), Some(holder)) => {
                compose.after_own_push(holder);
                None
            }
            _ => None,
        };
        let mut op = op;
        let mut image = None;
        if op && (own.is_some() || mask.is_some()) {
            // An image or stencil mask with `op` under a mask — before `plain_mode` (Zh6):
            // `PLAIN_SPOTS` is not written for such objects. By the standard — an elementary object
            // with overprint (ISO 32000-1 §11.6.4.3, §11.7.4.3): the drawn set by Table 149, the
            // group is closed by it (R1); a mode other than Normal — an implicit non-isolated group
            // (R2).
            let gs = compose.gs_mode;
            let (mut gs_co, mut state_note) = (false, false);
            if own.is_some() && gs_space {
                // R1, R2: the gs overprint space; gs does not apply a mode other than Normal.
                gs_co = true;
                if !matches!(mode, Mode::Normal | Mode::CompatibleOverprint) {
                    compose.standard_note(IMAGE_SMASK_OP_MODE);
                    if gs && !rollback.image_smask_op_mode_kept {
                        mode = Mode::Normal;
                    }
                }
            } else if own.is_some() {
                // R1a: outside the gs overprint space `op` is lost in gs.
                if layout.spots > 0 {
                    compose.standard_note(IMAGE_SMASK_OP_SPACE);
                }
                if gs && !rollback.image_smask_op_space_kept {
                    op = false;
                }
            } else {
                // R3: under a state mask `op` is lost in gs (the record — by the drawn set).
                state_note = true;
                if gs && !rollback.image_state_mask_op_kept {
                    op = false;
                }
            }
            let normal = matches!(mode, Mode::Normal | Mode::CompatibleOverprint);
            // R2 by the standard without rebuilding, when all channels of the layer are drawn (a
            // process object on a page without spot colourants): an isolated group with a mode
            // gives the same.
            let all = layout.spots == 0 && process_space(space) && fill_all;
            let outer = op && !normal && !all;
            image = Some(ImageOp {
                seen: Vec::new(),
                parent: layout,
                opm1: opm1 && layout.process == 4,
                close: op && (normal || outer),
                gs_co,
                outer,
                state_note,
            });
        } else {
            let plain = op && plain_mode(space, mode);
            let plain = if plain && layout.spots > 0 {
                compose.standard_note(PLAIN_SPOTS);
                false
            } else {
                plain
            };
            op = op && !plain;
        }
        let overprint = op.then_some(opm1 && layout.process == 4);
        let inner = if overprint.is_some() {
            Mode::CompatibleOverprint
        } else {
            mode
        };
        let group_alpha = if rollback.mask_object_alpha {
            object_alpha(opacity, shape)
        } else {
            group_alpha(opacity, shape)
        };
        let outer = image.as_ref().is_some_and(|i| i.outer);
        // `/Matte` is in the image space (measurement of step 5): the image group in its space,
        // conversion into the parent at composition, built by [`Device::matte_group`]. An image
        // whose space has no group here (Lab, Cal*, Separation, DeviceN, Indexed), whose group
        // does not build, or that lies in the content of a soft mask comes de-matted and without
        // `/Matte` (`image::dematted`).
        //
        let (own_space, convert) = match own
            .as_mut()
            .map(|o| std::mem::replace(&mut o.group, MatteGroup::Unneeded))
        {
            Some(MatteGroup::Built(found, link)) => (Some(found), link),
            _ => (None, None),
        };
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        let group = |isolated: bool| Params {
            isolated,
            knockout: false,
            alpha: group_alpha,
            mode,
        };
        // R2 by the standard: an outer non-isolated non-knockout group with the mode and `ca`;
        // inside — the image group with a mask, Normal, alpha 1.
        let image_group = Params {
            isolated: true,
            knockout: false,
            alpha: FULL,
            mode: Mode::Normal,
        };
        if outer {
            let space = compose.top_space().cloned();
            let pushed =
                compose.with_stack(|stack, work| stack.push_group(frame, group(false), None, work));
            if let Err(error) = pushed {
                if let Some(own) = own {
                    own.mask.release(&mut compose.work);
                }
                return Err(error);
            }
            compose.spaces.push(space);
        }
        let group = |isolated: bool| if outer { image_group } else { group(isolated) };
        let layout = own_space.as_ref().map(|s| Layout {
            process: s.channels() as u8,
            spots: compose.spots,
        });
        let (params, close) = match (own, mask) {
            (Some(own), _) => (
                Some(group(true)),
                Close::Own(Own {
                    mask: own.mask,
                    least: own.least,
                    matte: own.matte,
                    convert,
                    target: target.clone(),
                }),
            ),
            (None, Some(index)) => (Some(group(true)), Close::Group(Some(index))),
            (None, None) if overprint.is_some() && mode != Mode::Normal => {
                (Some(group(false)), Close::Group(None))
            }
            (None, None) => (None, Close::Nothing),
        };
        let marking = match params {
            Some(params) => {
                let space = own_space.clone().or_else(|| compose.top_space().cloned());
                let pushed =
                    compose.with_stack(|stack, work| stack.push_group(frame, params, layout, work));
                if let Err(error) = pushed {
                    if let Close::Own(own) = close {
                        for mask in (own.least.into_iter().map(|m| *m)).chain([own.mask]) {
                            mask.release(&mut compose.work);
                        }
                    }
                    return Err(error);
                }
                compose.spaces.push(space);
                Marking {
                    alpha: FULL,
                    shape: FULL,
                    mode: inner,
                    overprint,
                    close,
                    image,
                    cut: None,
                    screen: ScreenValue::Eight,
                }
            }
            None => Marking {
                alpha: object_alpha(opacity, shape),
                shape: object_alpha(1.0, shape),
                mode: inner,
                overprint,
                close,
                image,
                cut: None,
                screen: ScreenValue::Eight,
            },
        };
        compose.object = Some(marking);
        if own_space.is_some() {
            let target = self.top_target();
            self.set_target(target);
        }
        Ok(true)
    }

    /// The value the segments of the started image give the screen input: a stencil mask paints
    /// the fill colour, [`ScreenValue::Solid`]; an image goes by the depth of its samples
    /// (`image::screen_value`).
    pub(crate) fn compose_screen(&mut self, screen: ScreenValue) {
        if let Some(marking) = self.compose.as_mut().and_then(|c| c.object.as_mut()) {
            marking.screen = screen;
        }
    }

    /// A segment [x0, x1) of row y of an image: the plane values `values` (16 bit) and the drawn
    /// planes `drawn` (for overprint — the set of §9.2).
    pub(crate) fn compose_image_span(
        &mut self,
        y: i32,
        x0: i32,
        x1: i32,
        values: &[u16],
        drawn: &[bool],
    ) -> Result<(), Error> {
        match self.compose.as_mut() {
            Some(compose) => {
                compose.object_part(y, (x0, x1), SpanInk::Planes(values), drawn, (None, true))
            }
            None => Ok(()),
        }
    }

    /// [`Device::compose_image_span`] of pixels painted in part: each channel keeps the further of
    /// the two values.
    pub(crate) fn compose_part_span(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        values: &[u16],
        drawn: &[bool],
        light: bool,
    ) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let grouped = (compose.object.as_ref()).is_some_and(|o| !matches!(o.close, Close::Nothing));
        let part = match grouped {
            true => InPart::Group,
            false => InPart::Mark { light },
        };
        let of = (Some(part), true);
        compose.object_part(y, (x0, x1), SpanInk::Planes(values), drawn, of)
    }

    /// Where an image of `planes` planes goes by the greatest tint in the top buffer.
    pub(crate) fn compose_towards(&self, planes: usize) -> Towards {
        let compose = self.compose.as_ref();
        let (mut light, mut whole) = (false, false);
        let innermost = compose.and_then(|c| {
            (c.opens.iter().rev()).find_map(|(_, open)| match open {
                Open::Mask {
                    alpha, transfer, ..
                } => Some((*alpha, transfer.falls())),
                _ => None,
            })
        });
        match (compose.and_then(|c| c.own_light), innermost) {
            (Some(towards), _) => light = towards,
            (None, Some((true, falls))) => whole = falls,
            (None, Some((false, falls))) => light = !falls,
            (None, None) => {}
        }
        let layout = compose
            .and_then(|c| c.stack.as_ref())
            .map(Blend::top_layout);
        let additive =
            |p: usize| layout.is_some_and(|l| l.additive() && p < usize::from(l.process));
        Towards {
            least: (0..planes).map(|p| additive(p) != light).collect(),
            light,
            whole,
        }
    }

    /// The values of the own mask of an image being built go to the light or away from it; `None`:
    /// no such mask is built.
    pub(crate) fn compose_own_light(&mut self, light: Option<bool>) {
        if let Some(compose) = self.compose.as_mut() {
            compose.own_light = light;
        }
    }

    /// The image row commands of a draw: `Some` when the fill list records the compositor's
    /// stack and an object is started.
    pub(crate) fn compose_row_frame(&self) -> Option<RowFrame> {
        let compose = self.compose.as_ref()?;
        let marking = compose.object.as_ref()?;
        let Some(Blend::List(recorder)) = compose.stack.as_ref() else {
            return None;
        };
        let frame = recorder.levels.last()?.frame;
        let at = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        Some(RowFrame {
            window: ObjectWindow {
                width: compose.width as i32,
                height: compose.height as i32,
                cut: marking.cut,
            },
            top: PixelRect {
                x0: at(frame.x0),
                y0: at(frame.y0),
                x1: at(frame.x1),
                y1: at(frame.y1),
            },
            image_op: marking.image.is_some(),
        })
    }

    /// The object a segment of the planes `values` with the drawn planes `drawn` marks, as
    /// [`Compose::object_span`] builds it (an entry of an image row's palette), into the row `inks`
    /// builds: `Some(Some(k))` — its entry `k`; `Some(None)` where it returns before marking (no
    /// object or stack, overprint with no channel drawn); `None` — `inks` cannot keep it
    /// ([`EntryBuilder`]).
    pub(crate) fn compose_entry(
        &mut self,
        values: &[u16],
        drawn: &[bool],
        inks: &mut EntryBuilder,
    ) -> Option<Option<u32>> {
        let Some(compose) = self.compose.as_mut() else {
            return Some(None);
        };
        let Some(form) = compose.entry_form() else {
            return Some(None);
        };
        let scratch = (&mut compose.drawn, &mut compose.ink, &mut compose.ink16);
        form.entry(values, drawn, scratch, inks)
    }

    /// The form of the entries of the started image's rows ([`EntryForm`]).
    pub(crate) fn compose_entry_form(&self) -> Option<EntryForm> {
        self.compose.as_ref()?.entry_form()
    }

    /// An image row command into the fill list, with the recorder's state its marks would leave:
    /// `drawn` joins [`ImageOp::seen`] (the drawn planes its entries share), `inside` — the frame of
    /// its pieces inside the top level's frame — joins the 16-bit `bbox` and decides the base level's
    /// first event; `bytes` — its data. Called only for a row with a piece that marks. `first`: the
    /// draw's first command, which brings its clip area.
    pub(crate) fn compose_image_row(
        &mut self,
        row: crate::image::ImageRow,
        inside: Option<PixelRect>,
        drawn: Option<&[bool]>,
        bytes: usize,
        blocks: u64,
        first: bool,
    ) {
        let Some(compose) = self.compose.as_mut() else {
            return;
        };
        let Some(Blend::List(recorder)) = compose.stack.as_mut() else {
            return;
        };
        let layout = recorder.levels.last().map(|l| l.layout);
        if let (Some(drawn), Some(layout)) = (drawn, layout)
            && let Some(image) = compose.object.as_mut().and_then(|m| m.image.as_mut())
        {
            image_seen(
                &mut image.seen,
                usize::from(layout.process),
                layout.spots,
                drawn,
            );
        }
        if let Some(h) = inside {
            let u = |v: i32| u32::try_from(v).unwrap_or(0);
            let span = Rect::new(u(h.x0), u(h.y0), u(h.x1), u(h.y1));
            if recorder.sixteen
                && let Some(top) = recorder.levels.last_mut()
            {
                top.bbox = hull(top.bbox, span);
            }
            if recorder.levels.len() == 1 {
                recorder.first_event(true);
            }
        }
        // The draw's own data and the templates the row made.
        if recorder.cell.is_none()
            && let Some(sink) = recorder.sink.as_mut()
        {
            sink.charge(0, blocks);
            if first {
                sink.charge_area(row.area());
            }
        }
        recorder.record(BlendCmd::ImageRow(Box::new(row)), bytes);
    }

    /// Finish the image: close the temporary group or the group of its own mask. `beside`: without a
    /// group it is a mark on the page, also where the window has none of its pixels.
    pub(crate) fn compose_image_end(&mut self, beside: bool) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let Some(marking) = compose.object.take() else {
            return Ok(());
        };
        // The drawn set is not all channels — the record R3 and closing by R1.
        let drawn = marking.image.as_ref().and_then(ImageOp::drawn);
        if drawn.is_some() && marking.image.as_ref().is_some_and(|i| i.state_note) {
            compose.standard_note(IMAGE_STATE_MASK_OP);
        }
        let co = match (&marking.image, drawn) {
            (Some(image), Some(drawn)) if image.close => Some((drawn, image.gs_co)),
            _ => None,
        };
        let outer = marking.image.as_ref().is_some_and(|i| i.outer);
        let state_mask = matches!(marking.close, Close::Group(Some(_)));
        if beside && matches!(marking.close, Close::Nothing) {
            self.first_event(true)?;
        }
        if self.image_filter == crate::ImageFilter::Greatest {
            return self.image_end_between(marking.close, co, outer);
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let result = match (marking.close, co) {
            (Close::Nothing, _) => Ok(()),
            (Close::Group(mask), Some(co)) => compose.pop_image(mask, None, co),
            (Close::Group(mask), None) => compose.pop(mask, None),
            (Close::Own(own), co) => {
                let result = match co {
                    Some(co) => {
                        let result = compose.pop_image(None, Some(&own), co);
                        own.mask.release(&mut compose.work);
                        result
                    }
                    None => compose.pop_own(own.mask, own.matte.as_deref(), own.convert.as_ref()),
                };
                self.set_target(own.target);
                result
            }
        };
        // R2 by the standard: an outer group with a mode; after a state mask its parent is 'after
        // the mask', as after [`Compose::pop`] of a group with a mask.
        match self.compose.as_mut() {
            Some(compose) if outer => result.and_then(|()| {
                compose.pop(None, None)?;
                if state_mask {
                    compose.mask_state(true);
                }
                Ok(())
            }),
            _ => result,
        }
    }

    /// [`Device::compose_image_end`] by the greatest tint.
    fn image_end_between(
        &mut self,
        close: Close,
        co: Option<(Vec<bool>, bool)>,
        outer: bool,
    ) -> Result<(), Error> {
        let Towards { light, whole, .. } = self.compose_towards(0);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let state = matches!(close, Close::Group(Some(_)));
        match close {
            Close::Nothing => return Ok(()),
            Close::Group(mask) => {
                let mask = mask
                    .and_then(|i| compose.masks.get(i))
                    .and_then(|built| built.mask.as_ref());
                let stack = compose.stack.as_mut();
                let ends = ((mask, None), state, co, (light, outer));
                pop_between(stack, ends, &mut compose.work)?;
                compose.spaces.pop();
            }
            Close::Own(own) => {
                let least = own.least.as_deref();
                let masks = match whole {
                    true => (least.or(Some(&own.mask)), None),
                    false => (Some(&own.mask), least),
                };
                let ends = (masks, false, co, (light, outer));
                let result = pop_between(compose.stack.as_mut(), ends, &mut compose.work);
                for mask in (own.least.into_iter().map(|m| *m)).chain([own.mask]) {
                    mask.release(&mut compose.work);
                }
                compose.spaces.pop();
                self.set_target(own.target);
                result?;
            }
        }
        match self.compose.as_mut() {
            Some(compose) if outer => {
                let ends = ((None, None), false, None, (light, false));
                pop_between(compose.stack.as_mut(), ends, &mut compose.work)?;
                compose.spaces.pop();
                if state {
                    compose.mask_state(true);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Begin a shading in the compositor: alpha `ca`, mode, overprint `op` with OPM 0 (ISO
    /// 32000-1 §8.6.7) by the shading space `space`; `any_drawn` — the drawn set is not empty. A
    /// temporary group on the fill rectangle `r`:
    ///
    /// - under a state mask — a mask group (isolated in a mode other than Normal, alpha `ca` as for
    ///   the group); inside — alpha 1, the mode if it is idempotent for a shading, otherwise Normal
    ///   in a knockout group;
    /// - `op` in a mode other than Normal — a non-knockout group with the mode (§9.1);
    /// - `ca` ≠ 1 or a non-idempotent mode — a non-isolated knockout group with `ca` and the mode
    ///   (§7.4): an overlap of bands does not accumulate alpha;
    /// - otherwise — directly, with the mode of the state.
    ///
    /// Inside the group — alpha 1, Normal or CompatibleOverprint (`op`). `pattern` — a fill with a
    /// shading pattern: in a shading group gs loses overprint — the record
    /// [`SHADING_PATTERN_GROUP`] at once; the group frame `frame_gs` (§18.5) is decided by
    /// [`Device::compose_shading_cut`]. In the gs mode overprint is lost and the frame clips the
    /// segments. `false` — nothing to draw.
    ///
    /// `stroke` — the pattern paints the stroke area (of a path or text): the same object with
    /// the alpha `CA` and the flag `OP` instead of `ca` and `op`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compose_shading_begin(
        &mut self,
        state: &GState<'_>,
        space: &ColorSpace,
        r: PixelRect,
        pattern: bool,
        frame_gs: Option<PixelRect>,
        any_drawn: bool,
        stroke: bool,
    ) -> Result<bool, Error> {
        let rollback = self.rollback;
        let gs = self.gs_mode();
        let u = |v: i32| v.max(0) as u32;
        let frame = Rect::new(u(r.x0), u(r.y0), u(r.x1), u(r.y1));
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        // `sh` under a state mask — an implicit group, as for a fill (not measured).
        //
        compose.mask_state(state.soft_mask.is_some());
        let layout = match compose.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: compose.spots,
            },
        };
        let (ca, op) = if stroke {
            (unit(state.alpha.stroke), state.overprint.stroke)
        } else {
            (unit(state.alpha.fill), state.overprint.fill)
        };
        let (opacity, shape) = if state.alpha.is_shape {
            (1.0, ca)
        } else {
            (ca, 1.0)
        };
        let blend = mode_of(&state.blend);
        let mut mode = blend;
        let op = op && !compose.overprint_off();
        let op = op && !(rollback.process_no_overprint && !overprint_space(space));
        if mode == Mode::CompatibleOverprint && !op {
            if !compose.op_seen {
                compose.left_out();
                return Ok(false);
            }
            mode = Mode::Normal;
        }
        if op {
            compose.op_seen = true;
        }
        // The gs mode: a fill with a shading pattern in a shading group without a mask (`ca` ≠ 1 or
        // a mode not idempotent for a shading) loses `op` — inside the group Normal, the group is
        // composed with the mode of the state over all channels. `/BM /CompatibleOverprint` —
        // outside the rule (§7.4 against §18.5 — a question to the describer). Under a mask `op` is
        // not lost.
        //
        let op = op
            && !(gs
                && !rollback.gs_pattern_keeps_op
                && pattern
                && state.soft_mask.is_none()
                && blend != Mode::CompatibleOverprint
                && (ca != 1.0 || !shading_idempotent(mode)));
        let plain = op && plain_mode(space, mode);
        let plain = if plain && layout.spots > 0 {
            compose.standard_note(PLAIN_SPOTS);
            false
        } else {
            plain
        };
        let op = op && !plain;
        if op && !any_drawn {
            return Ok(false);
        }
        let overprint = op.then_some(false);
        let mask = match &state.soft_mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        let alpha = if rollback.mask_object_alpha {
            object_alpha(opacity, shape)
        } else {
            group_alpha(opacity, shape)
        };
        let idempotent = shading_idempotent(mode);
        // The shading group of §7.4 (outside a mask): for a pattern — a 'by the standard' record.
        let shading_group = mask.is_none() && (ca != 1.0 || !idempotent);
        if pattern && shading_group && overprint.is_some() {
            compose.standard_note(SHADING_PATTERN_GROUP);
        }
        // The frame of the gs shading group for a fill with a pattern: the shading group is opened
        // — without a mask it is the same, under a mask (there `ca` = 1, §17.1) — in a mode not
        // idempotent for a shading; `/BM /CompatibleOverprint` — outside the rule, as in R2. The gs
        // mode clips the segments by the frame; the standard mode — a record, if the shading drew
        // outside it ([`Device::compose_shading_cut`]).
        //
        let pattern_frame = pattern
            && blend != Mode::CompatibleOverprint
            && if mask.is_some() {
                !idempotent
            } else {
                shading_group
            };
        let cut = (gs && !rollback.gs_pattern_uncut && pattern_frame)
            .then_some(frame_gs)
            .flatten();
        compose.pattern_group = pattern && shading_group && cut.is_none();
        compose.pattern_mask_cut = pattern_frame && mask.is_some() && cut.is_none();
        let inner = if overprint.is_some() {
            Mode::CompatibleOverprint
        } else {
            Mode::Normal
        };
        let params = if mask.is_some() {
            Some((
                Params {
                    isolated: mode != Mode::Normal,
                    knockout: !idempotent,
                    alpha,
                    mode,
                },
                if overprint.is_none() && idempotent {
                    mode
                } else {
                    inner
                },
            ))
        } else if overprint.is_some() && mode != Mode::Normal {
            Some((
                Params {
                    isolated: false,
                    knockout: false,
                    alpha,
                    mode,
                },
                inner,
            ))
        } else if shading_group {
            Some((
                Params {
                    isolated: false,
                    knockout: true,
                    alpha,
                    mode,
                },
                inner,
            ))
        } else {
            None
        };
        // A shading gives the screen input the level of its 16-bit colour.
        let marking = match params {
            Some((params, inner)) => {
                let space = compose.top_space().cloned();
                compose.with_stack(|stack, work| stack.push_group(frame, params, None, work))?;
                compose.spaces.push(space);
                Marking {
                    alpha: FULL,
                    shape: FULL,
                    mode: inner,
                    overprint,
                    close: Close::Group(mask),
                    image: None,
                    cut,
                    screen: ScreenValue::Solid,
                }
            }
            None => Marking {
                alpha: object_alpha(opacity, shape),
                shape: object_alpha(1.0, shape),
                mode: if overprint.is_some() {
                    Mode::CompatibleOverprint
                } else {
                    mode
                },
                overprint,
                close: Close::Nothing,
                image: None,
                cut,
                screen: ScreenValue::Solid,
            },
        };
        compose.object = Some(marking);
        Ok(true)
    }

    /// Begin building the own mask of an image (§8.6): Luminosity with a black background in the
    /// frame `frame`, the content — in the mask's gray (`MaskGray`), alpha 1, Normal, without
    /// overprint. The result — the target before the mask (for [`Device::compose_smask_end`]).
    pub(crate) fn compose_smask_begin(&mut self, frame: Rect) -> Result<Target, Error> {
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(target);
        };
        compose.with_stack(|stack, work| stack.push_mask(frame, None, work))?;
        compose.spaces.push(None);
        compose.object = Some(Marking {
            alpha: FULL,
            shape: FULL,
            mode: Mode::Normal,
            overprint: None,
            close: Close::Nothing,
            image: None,
            cut: None,
            screen: ScreenValue::Eight,
        });
        self.set_target(Target::MaskGray);
        Ok(target)
    }

    /// Finish building the own mask: the ready mask (identity `/TR`).
    pub(crate) fn compose_smask_end(&mut self, target: Target) -> Result<Option<Mask>, Error> {
        self.set_target(target);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        compose.object = None;
        let mask = compose.with_stack(|stack, work| {
            let identity = stack.identity();
            stack.pop_mask(false, &identity, work)
        })?;
        compose.spaces.pop();
        Ok(Some(mask))
    }

    /// Whether the page group's `/CS` is not the space the page is composed in: the page drops
    /// the `pdf.by_standard` note of kind C9.
    pub(crate) fn page_cs_dropped(&self) -> bool {
        self.compose.as_ref().is_some_and(|c| c.page_cs_dropped)
    }

    /// A kind without a model (`R10+`) from the painter, which then leaves the object out.
    pub(crate) fn compose_unmodeled(&mut self, kind: &str) {
        self.unmodeled_out(kind.to_string());
    }

    /// A kind without a model that leaves the image or the shading in hand out: in every mode its
    /// record of reason `unmodelled`, the page's `render.unmodelled` note naming the kind
    /// ([`Device::unmodeled_kind`]).
    fn unmodeled_out(&mut self, kind: String) {
        if self.compose.is_some() {
            let text = crate::device::unmodelled_text(&kind);
            if self.images.at.is_some() {
                self.images.unmodelled_out(&text);
            } else {
                self.shading
                    .omit_as("unmodelled", crate::device::UNMODELLED, text);
            }
        }
        self.unmodeled_kind(kind);
    }

    /// The cell of a tiling pattern recorded alone, in at most `most` bytes, till
    /// [`Device::cell_end`].
    pub(super) fn cell_begin(&mut self, most: u64) -> Option<CellBefore> {
        let strokes = self.stroke_differs();
        let compose = self.compose.as_mut()?;
        let page = compose.page();
        // Its own recorder where the page has its buffers and no list: the cell is found to fit,
        // and charged, by the same rule whatever the bands.
        let held = match compose.stack.as_mut()? {
            Blend::List(recorder) => {
                recorder.cell_begin(most);
                None
            }
            direct => {
                let mut recorder = Recorder::beside(direct, compose.sixteen, page);
                recorder.cell_begin(most);
                Some(std::mem::replace(direct, Blend::List(recorder)))
            }
        };
        Some(CellBefore {
            held,
            op_seen: compose.op_seen,
            drawn: compose.last_drawn.clone(),
            unsure: compose.last_unsure.get(),
            opm1: compose.last_opm1,
            gs_differs: compose.work.gs_differs,
            strokes,
        })
    }

    /// The marks of the cell; `None`: it did more than mark. If it is not repeated,
    /// [`Device::cell_undo`] is due.
    pub(super) fn cell_end(&mut self, before: &mut CellBefore) -> Option<CellMarks> {
        let compose = self.compose.as_mut()?;
        let Some(Blend::List(recorder)) = compose.stack.as_mut() else {
            return None;
        };
        let marks = recorder.cell_end();
        if let Some(held) = before.held.take() {
            compose.stack = Some(held);
        }
        marks
    }

    /// Nothing is left of a cell whose tiles go one by one, but its work.
    pub(super) fn cell_undo(&mut self, before: CellBefore) {
        self.set_stroke_differs(before.strokes);
        if let Some(compose) = self.compose.as_mut() {
            compose.cell_undo(before);
        }
    }

    /// A fill of a cell went past what was left of the work after something was walked for it, here
    /// for the part of a small window ([`Device::sum_lost`]) or past that ([`Recorder::tiles`]).
    pub(super) fn walk_lost(&self) -> bool {
        self.compose.as_ref().is_some_and(|compose| {
            compose.sum_lost
                || matches!(&compose.stack, Some(Blend::List(recorder)) if recorder.walk_lost)
        })
    }

    /// The charge of a small window was summed, and is more than what is left of the work.
    pub(super) fn sum_lost(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            compose.sum_lost = true;
        }
    }

    /// The fill of the marks of a cell on every tile of `lattice`, into the list; of an empty cell
    /// the state its objects leave alone. What it walks beside the marks it paints is counted in
    /// `walked`; `false`: that came past its most, and nothing is painted ([`Recorder::tiles`]).
    pub(super) fn cell_tiles(
        &mut self,
        cell: CellMarks,
        lattice: crate::tiling::Lattice,
        frame: (i64, i64),
        region: Arc<ifpdf_raster::Area>,
        walked: &mut Walked,
    ) -> Result<bool, Error> {
        let cancel = self.cancel.clone();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(true);
        };
        let page = compose.page();
        let Some(stack) = compose.stack.as_mut() else {
            return Ok(true);
        };
        let masked = cell.masked;
        if cell.is_empty() {
            if let Some(on) = masked {
                stack.mask_state(on);
            }
            return Ok(true);
        }
        let tiles = Tiles {
            marks: cell.marks,
            lattice,
            frame,
            region,
        };
        match stack {
            Blend::List(recorder) => recorder.tiles(tiles, masked, &cancel, walked),
            direct => {
                if let Some(on) = masked {
                    direct.mask_state(on);
                }
                tiles.paint(direct, page, &cancel, &mut compose.work)?;
                Ok(true)
            }
        }
    }

    /// Open a tile group: a non-isolated non-knockout group with the parameters `paint` in the
    /// frame `frame` (pixels); the mask — the state mask by the `q`/`Q` rule. Without a compositor
    /// — `None`.
    pub(crate) fn tiles_group_open(
        &mut self,
        frame: &PixelRect,
        paint: &TilesPaint,
    ) -> Result<Option<TilesGroup>, Error> {
        let target = self.top_target();
        let (width, height) = (self.width, self.height);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        let mask = match &paint.mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        let rect = Rect::new(
            frame.x0.clamp(0, width as i32) as u32,
            frame.y0.clamp(0, height as i32) as u32,
            frame.x1.clamp(0, width as i32) as u32,
            frame.y1.clamp(0, height as i32) as u32,
        );
        let params = paint.params;
        let space = compose.top_space().cloned();
        compose.with_stack(|stack, work| stack.push_group(rect, params, None, work))?;
        compose.spaces.push(space);
        let inner = self.top_target();
        self.set_target(inner);
        Ok(Some(TilesGroup { mask, target }))
    }

    /// Close the tile group [`Device::tiles_group_open`].
    pub(crate) fn tiles_group_close(&mut self, group: TilesGroup) -> Result<(), Error> {
        if let Some(compose) = self.compose.as_mut() {
            compose.pop(group.mask, None)?;
        }
        self.set_target(group.target);
        Ok(())
    }
}

/// How to compose the tiles of one painting area by a tiling pattern under a compositor: the
/// state parameters at the time of painting.
#[derive(Clone)]
pub(crate) struct TilesPaint {
    /// The group: non-isolated, non-knockout; the alpha — `ca` (fill) or `CA` (stroke), the mode
    /// `/BM`.
    params: Params,
    /// The `ca` or `CA` of the painting.
    pub(crate) alpha: f32,
    /// The `ca`, `CA` of the state (the gs mode rule: the initial ones of the cell).
    pub(crate) state_alpha: (f64, f64),
    pub(crate) mask: Option<Arc<SoftMask>>,
    pub(crate) normal: bool,
    /// A fill and a stroke by one operator under transparency — the implicit group of §11.7.4.4.
    pub(crate) grouped: bool,
}

impl TilesPaint {
    /// The parameters of painting with a pattern in the state `state`: fill or stroke (`stroke`);
    /// `grouped` — [`Device::fill_stroke_grouped`] of the state.
    pub(crate) fn of(state: &GState<'_>, stroke: bool, grouped: bool) -> TilesPaint {
        let alpha = unit(if stroke {
            state.alpha.stroke
        } else {
            state.alpha.fill
        });
        let (opacity, shape) = if state.alpha.is_shape {
            (1.0, alpha)
        } else {
            (alpha, 1.0)
        };
        let mode = mode_of(&state.blend);
        TilesPaint {
            params: Params {
                isolated: false,
                knockout: false,
                alpha: group_alpha(opacity, shape),
                mode,
            },
            alpha,
            state_alpha: (state.alpha.fill, state.alpha.stroke),
            mask: state.soft_mask.clone(),
            normal: mode == Mode::Normal,
            grouped,
        }
    }
}

impl TilesPaint {
    /// The same parameters in the blend mode Normal (the gs mode rule `tiling_inherit_alpha` for a
    /// painting mode other than Normal).
    pub(crate) fn normal_mode(&self) -> TilesPaint {
        let mut paint = self.clone();
        paint.params.mode = Mode::Normal;
        paint.normal = true;
        paint
    }

    /// The tiles of a part (`stroke` — the stroke) inside the implicit group of `B`, `b`,
    /// `Tr` 2, 6: the part's inner look `look` — its alpha and blend mode, no mask, as
    /// [`Look::part_state`] gives the state.
    pub(crate) fn inner(&self, look: &Look, stroke: bool) -> TilesPaint {
        let alpha = unit(look.alpha);
        let (opacity, shape) = if look.is_shape {
            (1.0, alpha)
        } else {
            (alpha, 1.0)
        };
        let state_alpha = if stroke {
            (self.state_alpha.0, look.alpha)
        } else {
            (look.alpha, self.state_alpha.1)
        };
        TilesPaint {
            params: Params {
                isolated: false,
                knockout: false,
                alpha: group_alpha(opacity, shape),
                mode: look.mode,
            },
            alpha,
            state_alpha,
            mask: None,
            normal: look.mode == Mode::Normal,
            grouped: false,
        }
    }
}

/// What the implicit group of `B`, `b`, `Tr` 2, 6 takes from the graphics state: the looks
/// of the parts, the alphas, the blend mode, both overprint flags, the soft mask, the group
/// frame `frame` and the frame of the mask's group `drawn`.
#[derive(Clone)]
pub(crate) struct FsSpec {
    fill: Look,
    stroke: Look,
    ca: f32,
    sa: f32,
    mode: Mode,
    op: bool,
    mask: Option<Arc<SoftMask>>,
    is_shape: bool,
    frame: Rect,
    drawn: Rect,
    /// Text whose stroke asks for the `TK` group ([`Device::compose_text_late`]): its `op`.
    show: Option<bool>,
}

impl FsSpec {
    pub(crate) fn of(state: &GState<'_>, frame: Rect, drawn: Rect) -> FsSpec {
        FsSpec {
            fill: Look::of(state),
            stroke: Look::stroke(state),
            ca: unit(state.alpha.fill),
            sa: unit(state.alpha.stroke),
            mode: mode_of(&state.blend),
            op: state.overprint.fill && state.overprint.stroke,
            mask: state.soft_mask.clone(),
            is_shape: state.alpha.is_shape,
            frame,
            drawn,
            show: None,
        }
    }

    /// The same for a text show in the state `state`.
    pub(crate) fn of_show(state: &GState<'_>, frame: Rect) -> FsSpec {
        let mut spec = FsSpec::of(state, frame, frame);
        spec.show = (state.text_knockout && spec.sa != 1.0).then_some(state.overprint.fill);
        spec
    }

    /// The frame of the mask's group also holds `rect`.
    pub(crate) fn with_drawn(mut self, rect: &Rect) -> FsSpec {
        self.drawn = cover(&self.drawn, rect);
        self
    }
}

/// An open implicit group ([`Device::fill_stroke_open`]): the inner looks of the parts, the
/// inner group, the mask of the outer one.
pub(crate) struct FsGroup {
    pub(crate) fill: Look,
    pub(crate) stroke: Look,
    inner: bool,
    outer: Option<usize>,
}

impl FsGroup {
    /// The group lies under a soft mask (its parts are checked against the glyphs of the
    /// show).
    pub(crate) fn masked(&self) -> bool {
        self.outer.is_some()
    }
}

/// A frame `rect` grown by `by` pixels on every side, within the page `width` × `height`.
pub(crate) fn grown(rect: &Rect, by: u32, width: u32, height: u32) -> Rect {
    if rect.is_empty() {
        return *rect;
    }
    Rect::new(
        rect.x0.saturating_sub(by),
        rect.y0.saturating_sub(by),
        rect.x1.saturating_add(by).min(width),
        rect.y1.saturating_add(by).min(height),
    )
}

/// [`runs_rect`] for the callers of the implicit group.
pub(crate) fn rect_of(runs: &Runs) -> Rect {
    runs_rect(runs)
}

/// The box `rect` as a frame.
pub(crate) fn box_of(rect: &ifpdf_raster::PixelRect) -> Rect {
    if rect.is_empty() {
        return Rect::default();
    }
    let u = |v: i32| v.max(0) as u32;
    Rect::new(u(rect.x0), u(rect.y0), u(rect.x1), u(rect.y1))
}

/// [`cover`] for the callers of the implicit group.
pub(crate) fn cover_of(a: &Rect, b: &Rect) -> Rect {
    cover(a, b)
}

/// An open tile group: the mask and the conversion target before it.
pub(crate) struct TilesGroup {
    mask: Option<usize>,
    target: Target,
}

/// What the tests of the charge in `tiles.rs` build and read.
#[cfg(test)]
impl CellMarks {
    /// A mark a rectangle.
    pub(super) fn of_rects(rects: &[PixelRect]) -> CellMarks {
        let src = Arc::new(OwnSource::of(&Source {
            ink: Paint::Const8(&[0; 4]),
            alpha: FULL,
            shape: FULL,
            mode: Mode::Normal,
            overprint: None,
            part: None,
            image: false,
        }));
        let mark = |rect: &PixelRect| (Runs::from_rect(rect), Arc::clone(&src));
        CellMarks {
            marks: rects.iter().map(mark).collect(),
            masked: None,
        }
    }

    /// Filling `area` of a page of `side` pixels that has no event yet, a cell of `tile` units, once
    /// for each of `mosts`: whether it is recorded, the first event of the page by then, and what the
    /// walk for it of that most units came to.
    pub(super) fn first_event<const N: usize>(
        self,
        lattice: crate::tiling::Lattice,
        area: PixelRect,
        side: u32,
        (tile, mosts): (u64, [u64; N]),
    ) -> [(bool, Option<bool>, u64); N] {
        let page = Rect::new(0, 0, side, side);
        let layout = Layout {
            process: 4,
            spots: 0,
        };
        let mut recorder = Recorder {
            sink: None,
            sixteen: false,
            page,
            levels: vec![Shadow {
                frame: page,
                layout,
                knockout: false,
                mask: false,
                bbox: None,
            }],
            base_by_mark: None,
            masks: 0,
            released: Arc::default(),
            last: None,
            cell: None,
            walk_lost: false,
        };
        let region = Arc::new(ifpdf_raster::Area::Rect(area));
        mosts.map(|most| {
            let tiles = Tiles {
                marks: self.marks.clone(),
                lattice,
                frame: (0, 0),
                region: Arc::clone(&region),
            };
            let mut walked = Walked::new(tile, most);
            let recorded = recorder
                .tiles(tiles, None, &ifpdf_host::Cancel::default(), &mut walked)
                .expect("no cancel");
            (recorded, recorder.base_by_mark, walked.units)
        })
    }
}

/// What the test of [`Joined`] in `image.rs` builds and reads.
#[cfg(test)]
mod joined_tests {
    use super::{Alpha, EntryBuilder, EntryInks, FULL, Mode, ObjectWindow, Source, const_paint};

    impl ObjectWindow {
        /// The whole raster.
        pub(crate) fn whole(width: i32, height: i32) -> ObjectWindow {
            ObjectWindow {
                width,
                height,
                cut: None,
            }
        }
    }

    impl EntryInks {
        /// Entries of an alpha, which tells the templates apart, and an ink.
        pub(crate) fn of_entries(sixteen: bool, entries: &[(u8, Vec<u16>)]) -> EntryInks {
            let mut inks = EntryBuilder::default();
            for (d8, ink16) in entries {
                let ink: Vec<u8> = ink16.iter().map(|&v| v as u8).collect();
                let src = Source {
                    ink: const_paint(sixteen, &ink, ink16),
                    alpha: Alpha { d8: *d8, ..FULL },
                    shape: FULL,
                    mode: Mode::Normal,
                    overprint: None,
                    part: None,
                    image: false,
                };
                inks.push(&src).expect("an entry");
            }
            inks.take().0
        }
    }

    impl Source<'_> {
        /// The alpha and the ink of each of a mark's `pixels`, as a buffer of `channels` channels
        /// reads them ([`ifpdf_blend::Ink`]).
        pub(crate) fn pixels(&self, pixels: usize, channels: usize) -> Vec<(u8, Vec<u16>)> {
            use super::Paint;
            let (row, values): (bool, Vec<u16>) = match self.ink {
                Paint::Const8(v) => (false, v.iter().map(|&v| u16::from(v)).collect()),
                Paint::Const16(v) => (false, v.to_vec()),
                Paint::Row8(v) => (true, v.iter().map(|&v| u16::from(v)).collect()),
                Paint::Row16(v) => (true, v.to_vec()),
            };
            (0..pixels)
                .map(|i| {
                    let at = if row { i * channels } else { 0 };
                    let ink = (at..at + channels).map(|p| values.get(p).copied().unwrap_or(0));
                    (self.alpha.d8, ink.collect())
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod mark_rows_tests {
    use super::{Arc, BlendCmd, FULL, Mode, OwnSource, Paint, Source};

    /// A row's x range and its samples.
    type Row = ((u32, u32), Vec<u16>);

    /// Row `i`, 4 channels per pixel: flat (one pixel), stepped (runs of 3 equal pixels, a
    /// shorter last run) or graded (every pixel its own).
    fn row(i: usize) -> Row {
        let x0 = (i % 7) as u32;
        let width = 20 + (i % 5) as u32;
        let samples = (0..width as usize * 4)
            .map(|k| {
                let px = k / 4;
                let v = match i % 3 {
                    0 => 0,
                    1 => px / 3,
                    _ => px,
                };
                (17 * v + 5 * (k % 4) + i) as u16
            })
            .collect();
        ((x0, x0 + width), samples)
    }

    /// The samples of a `Row` ink.
    fn samples(ink: Paint<'_>) -> Vec<u16> {
        match ink {
            Paint::Row8(v) => v.iter().map(|&s| u16::from(s)).collect(),
            Paint::Row16(v) => v.to_vec(),
            _ => Vec::new(),
        }
    }

    /// 100 rows from row 10 on as one [`BlendCmd::Rows`], 8- or 16-bit.
    fn rows(sixteen: bool) -> (BlendCmd, Vec<Row>) {
        let rows: Vec<_> = (0..100).map(row).collect();
        let eight: Vec<Vec<u8>> = rows
            .iter()
            .map(|(_, v)| v.iter().map(|&s| s as u8).collect())
            .collect();
        let src = |i: usize| Source {
            ink: match sixteen {
                true => Paint::Row16(&rows[i].1),
                false => Paint::Row8(&eight[i]),
            },
            alpha: FULL,
            shape: FULL,
            mode: Mode::Normal,
            overprint: None,
            part: None,
            image: false,
        };
        let shared = Arc::new(OwnSource::of(&src(0)));
        let mut cmd = BlendCmd::run(10, rows[0].0, &src(0), shared).expect("a run");
        for (i, (x, _)) in rows.iter().enumerate().skip(1) {
            assert!(
                cmd.feed(10 + i as u32, *x, &src(i)),
                "row {i} joins the run"
            );
        }
        let rows = match sixteen {
            true => rows,
            false => rows
                .into_iter()
                .zip(eight)
                .map(|((x, _), v)| (x, v.into_iter().map(u16::from).collect()))
                .collect(),
        };
        (cmd, rows)
    }

    /// Mark rows give back their parts, every part and a window's range of parts cut by the band
    /// rows (D4), with the rows' x ranges and samples as fed (D6).
    #[test]
    fn mark_rows_give_back_their_parts() {
        for sixteen in [false, true] {
            let (cmd, rows) = rows(sixteen);
            let read = |parts: std::ops::Range<usize>, band: (i64, i64)| {
                let mut out = Vec::new();
                cmd.each_part(parts, band, &mut |i, y, x, src| {
                    out.push((i, y, x, samples(src.ink)));
                    true
                });
                out
            };
            let want = |parts: std::ops::Range<usize>| {
                parts
                    .map(|i| (i, 10 + i as u32, rows[i].0, rows[i].1.clone()))
                    .collect::<Vec<_>>()
            };
            assert!(
                read(0..100, (i64::MIN, i64::MAX)) == want(0..100),
                "{sixteen}: all"
            );
            // A window from part 30 on, in a band of rows 20–70: parts 30..60.
            assert!(
                read(30..90, (20, 70)) == want(30..60),
                "{sixteen}: a window"
            );
        }
    }
}

#[cfg(test)]
mod mask_tests {
    use super::*;
    use crate::prepared::tests::staged;

    fn holder(group: &ifpdf_model::Value) -> Arc<SoftMask> {
        Arc::new(SoftMask {
            subtype: ifpdf_model::Name::new(b"Alpha"),
            group: group.clone(),
            backdrop: None,
            transfer: None,
            ctm: ifpdf_content::Matrix::IDENTITY,
        })
    }

    const LAYOUT: Layout = Layout {
        process: 4,
        spots: 0,
    };

    /// The number of a mask that `recorder` builds.
    fn built(recorder: &mut Recorder) -> usize {
        let mut work = Work::new(u64::MAX, u64::MAX);
        recorder.push_mask(recorder.page, None);
        let mask = recorder.pop_mask(true, &Transfer::D8(Box::new([0; 256])), &mut work);
        list_mask(Some(&mask.expect("a mask is open")))
            .expect("a mask of a list")
            .expect("with a number")
    }

    /// A mask made while a cell is recorded keeps its number: its release comes after the cell, and
    /// would drop the next mask of the page under the same one.
    #[test]
    fn mask_of_a_cell_keeps_its_number() {
        let page = Rect::new(0, 0, 4, 4);
        let mut work = Work::new(u64::MAX, u64::MAX);
        let stack = Blend::new(false, page, LAYOUT, None, Rules::ENGINE, &mut work);
        let mut recorder = Recorder::beside(&stack.expect("room"), false, page);
        recorder.cell_begin(u64::MAX);
        let inside = built(&mut recorder);
        assert!(recorder.cell_end().is_none(), "more than marks");
        assert_ne!(built(&mut recorder), inside);
    }

    /// A band holds the masks that live, not a place for every mask of the page.
    #[test]
    fn band_keeps_the_live_masks() {
        let mut replay = Replay::new(0..4, 4, 0..4, (false, false, false, false), u64::MAX);
        let mut band = crate::band::Band::new(
            4,
            4,
            0..4,
            crate::Bits::Eight,
            1 << 30,
            [ifpdf_model::Name::new(b"Cyan")],
            false,
            ifpdf_color::quant::eight,
        );
        let start = BlendCmd::Start {
            layout: LAYOUT,
            page_group: None,
        };
        replay.apply(&start, &mut band).expect("a stack");
        for id in 0..1000 {
            let frame = Rect::new(0, 0, 4, 4);
            let pop = BlendCmd::PopMask {
                alpha: true,
                transfer: Transfer::D8(Box::new([0; 256])),
                id,
            };
            for cmd in [
                BlendCmd::PushMask {
                    frame,
                    backdrop: None,
                },
                pop,
            ] {
                replay.apply(&cmd, &mut band).expect("a mask");
            }
            assert_eq!(replay.masks.len(), 1);
            replay
                .apply(&BlendCmd::Release(id), &mut band)
                .expect("released");
            assert_eq!(replay.masks.len(), 0);
        }
        assert!(replay.masks.capacity() < 16);
    }

    /// 1,000 masks used deeper than their `gs` and 10,000 `q Q` beside them: a `Q` looks at the
    /// deepest alone.
    #[test]
    fn a_restore_does_not_walk_the_masks() {
        with_compose(|compose, group| {
            let holders: Vec<_> = (0..1000)
                .map(|set| used((compose, group), set, set + 1))
                .collect();
            compose.depth = 1000;
            for _ in 0..10_000 {
                compose.depth += 1;
                compose.lower(1000);
            }
            assert!(compose.lowered <= 11_000, "{}", compose.lowered);
            compose.lower(500);
            let lost = |k: usize| {
                let number = compose.masks.number(&holders[k]);
                number.is_some_and(|number| compose.gs_lost(number))
            };
            assert!((0..1000).all(|k| lost(k) == (k >= 500)));
            assert!(compose.lowered <= 12_000, "{}", compose.lowered);
        });
    }

    /// A mask group sets the depth back without a `Q`, so a mask used in it at level 10 comes
    /// before one used at level 4: the `Q` to level 4 drops the first one in gs all the same.
    #[test]
    fn the_order_of_use_is_not_that_of_the_levels() {
        with_compose(|compose, group| {
            let first = used((compose, group), 2, 10);
            let second = used((compose, group), 3, 4);
            compose.lower(4);
            for (holder, lost) in [(&first, true), (&second, false)] {
                let number = compose.masks.number(holder).expect("held");
                assert_eq!(compose.gs_lost(number), lost);
            }
            // A mask that nobody holds leaves the levels too.
            drop((first, second));
            compose.purge();
            assert!(compose.masks.is_empty() && compose.deeper.is_empty());
        });
    }

    /// A mask set at the level `set` and used at the level `at`.
    fn used(
        (compose, group): (&mut Compose, &ifpdf_model::Value),
        set: usize,
        at: usize,
    ) -> Arc<SoftMask> {
        let holder = holder(group);
        let built = Built {
            mask: Some(Mask::List(ListMask {
                id: 0,
                released: Arc::default(),
            })),
            set,
            used: None,
            gs_lost: false,
            lost: false,
            unsure: Cell::new(false),
        };
        compose.masks.push(Arc::downgrade(&holder), built);
        compose.depth = at;
        assert!(compose.use_mask(&holder).is_some());
        holder
    }

    fn with_compose(run: impl FnOnce(&mut Compose, &ifpdf_model::Value)) {
        let page =
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 4 4] /Group << /S /Transparency >> >>";
        let page = [page.to_owned()];
        staged(u64::MAX, &page, true, |(page, _, _, device)| {
            let group = page.group().expect("read").value.expect("a dictionary");
            run(device().compose.as_mut().expect("a compositor"), &group);
        });
    }
}
