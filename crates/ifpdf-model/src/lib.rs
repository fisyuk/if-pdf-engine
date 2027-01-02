//! A PDF document model for reading on top of `ifpdf-cos`: the catalog, the page tree with
//! inheritance, boxes, resources, `/Contents`, annotations, layers and output intents.
//!
//! The defect rule is the 'four cases': what the standard allows
//! and Ghostscript 10.08.0 reads silently is opened; what the standard violates while Ghostscript
//! reads silently is opened with a `pdf.*` warning and read the same way; what Ghostscript
//! complains about and what is not measured is refused at the step where the model reads it. Where
//! the Ghostscript result is not equal to the result of the standard — `pdf.gs_reading`; where
//! Ghostscript refuses only because of its own limit — reading by the standard and `pdf.gs_limit`.
//!
//! Steps: [`Document::open`] checks the catalog, `/Version`, the trailer `/Info`, the type of
//! `/OutputIntents` and the whole page tree, parsing each object, except the objects of leaf pages,
//! at most once, within the limit `Limits::open_items`; [`Document::page`] — MediaBox, CropBox,
//! `/Rotate`, `/UserUnit`, `/Resources`; the rest is read by its own call. Every lazy call returns
//! its own warnings and the `Parsed::warnings` of the objects it read, except those read on
//! opening.
//!
//! Editing: the document reads objects through the change layer [`Store`]; `add`, `put`, `edit`,
//! `free`, `set_trailer` and [`Document::batch`] edit it, the opening view is rebuilt when an edit
//! touches it; [`Document::save`] is the write with signature warnings.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! println!("{} pages", doc.page_count());
//! let saved = doc.save(&SaveOptions::default())?;
//! std::fs::write("output.pdf", &*saved.bytes)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod annots;
mod document;
mod edit;
pub mod icc;
mod intents;
mod layers;
mod linear;
mod new;
mod omitted;
mod page;
pub mod page_tree;
mod read;
mod repaired;
mod resources;
pub mod sign;
#[cfg(test)]
mod steps;
mod textstring;
mod transfer;
mod tree;
mod value;

pub use annots::geometry;
pub use annots::{
    Annotation, AnnotationChoice, Appearance, BorderNote, EntryStop, LINK_AP as ANNOT_LINK_AP,
    LINK_AP_BORDER_BAD as ANNOT_LINK_AP_BORDER_BAD,
    LINK_AP_BORDER_NULL as ANNOT_LINK_AP_BORDER_NULL,
    LINK_AP_BORDER_SHORT as ANNOT_LINK_AP_BORDER_SHORT, LINK_AP_C_NULL as ANNOT_LINK_AP_C_NULL,
    LINK_BORDER_SHORT as ANNOT_LINK_BORDER_SHORT, LINK_C_COUNT as ANNOT_LINK_C_COUNT,
    LINK_DASH_SCALAR as ANNOT_LINK_DASH_SCALAR, LINK_NO_STYLE as ANNOT_LINK_NO_STYLE,
    LINK_RD as ANNOT_LINK_RD, LINK_RD_FORM as ANNOT_LINK_RD_FORM,
    LINK_ROUNDED as ANNOT_LINK_ROUNDED, LINK_UNDERLINE as ANNOT_LINK_UNDERLINE, LinkApBorder,
    LinkBorder, LinkView, NO_AS as ANNOT_NO_AS, NO_N as ANNOT_NO_N, NO_SUBTYPE as ANNOT_NO_SUBTYPE,
    NO_SUBTYPE_NO_AP as ANNOT_NO_SUBTYPE_NO_AP, NOT_PRINTED_3D as ANNOT_NOT_PRINTED_3D,
    OWN_CIRCLE as ANNOT_OWN_CIRCLE, OWN_DA_LAST_GRAY as ANNOT_OWN_DA_LAST_GRAY,
    OWN_DA_SHORT as ANNOT_OWN_DA_SHORT, OWN_FREETEXT as ANNOT_OWN_FREETEXT,
    OWN_FREETEXT_DA as ANNOT_OWN_FREETEXT_DA, OWN_FREETEXT_FONT as ANNOT_OWN_FREETEXT_FONT,
    OWN_FREETEXT_RD_ORDER as ANNOT_OWN_FREETEXT_RD_ORDER,
    OWN_FREETEXT_ROTATE as ANNOT_OWN_FREETEXT_ROTATE, OWN_INK as ANNOT_OWN_INK,
    OWN_LINE as ANNOT_OWN_LINE, OWN_POLYGON as ANNOT_OWN_POLYGON,
    OWN_POLYGON_PATH as ANNOT_OWN_POLYGON_PATH, OWN_POLYLINE as ANNOT_OWN_POLYLINE,
    OWN_RD_ORDER as ANNOT_OWN_RD_ORDER, OWN_SQUARE as ANNOT_OWN_SQUARE,
    OWN_SQUIGGLY as ANNOT_OWN_SQUIGGLY, OWN_STAMP_UNKNOWN as ANNOT_OWN_STAMP_UNKNOWN,
    OWN_STRIKEOUT as ANNOT_OWN_STRIKEOUT, OWN_TEXT as ANNOT_OWN_TEXT,
    OWN_UNDERLINE as ANNOT_OWN_UNDERLINE, OWN_WIDGET as ANNOT_OWN_WIDGET,
    OWN_WIDGET_FONT as ANNOT_OWN_WIDGET_FONT, OwnAppearance, OwnDrawing, OwnFont, OwnPiece,
    Pending, Place, Purpose, Resolve, WIDGET_NO_FIELD,
};
pub use annots::{
    OWN_FREETEXT_DA_LINE as ANNOT_OWN_FREETEXT_DA_LINE, OWN_FREETEXT_IC as ANNOT_OWN_FREETEXT_IC,
    OWN_FREETEXT_LE as ANNOT_OWN_FREETEXT_LE, OWN_HIGHLIGHT as ANNOT_OWN_HIGHLIGHT,
    OWN_LINE_IC as ANNOT_OWN_LINE_IC, OWN_LINE_NEGATIVE as ANNOT_OWN_LINE_NEGATIVE,
    OWN_LOOP as ANNOT_OWN_LOOP, OWN_LOOP_DRAWN as ANNOT_OWN_LOOP_DRAWN,
    OWN_NULL_ALPHA as ANNOT_OWN_NULL_ALPHA, OWN_NULL_KEY as ANNOT_OWN_NULL_KEY,
    OWN_OPACITY as ANNOT_OWN_OPACITY, OWN_POLYLINE_IC as ANNOT_OWN_POLYLINE_IC,
    OWN_POLYLINE_LE as ANNOT_OWN_POLYLINE_LE, OWN_POPUP_PAGE as ANNOT_OWN_POPUP_PAGE,
    OWN_STAMP as ANNOT_OWN_STAMP, OWN_STOP as ANNOT_OWN_STOP, OWN_WIDGET_Q2 as ANNOT_OWN_WIDGET_Q2,
    OWN_WRONG_COLOR as ANNOT_OWN_WRONG_COLOR, OwnField, OwnKind, OwnLayout, OwnSpace, OwnText,
    OwnTextFont, own_form,
};
pub use document::{Chain, Document};
pub use edit::{Batch, EditOptions, Edited, PageEdit, Removed, free_pdfe, largest_pdfe};
pub use intents::OutputIntent;
pub use layers::{
    AlternateConfiguration, AlternateState, Evaluation, LayerChoice, LayerChoiceError,
    LayerConfiguration, LayerItem, LayerOrder, Layers, OcKind,
};
#[doc(hidden)]
pub use layers::{IntentHandle, IntentMemo};
pub use omitted::{Omissions, Omitted, Painted, REASONS, is_loss};
pub use page::{BoxKind, Corners, GsBox, Page, PageDict, Rect};
/// The tail of the drawn note of a fault where gs ends the page content under the stop
/// variant.
pub use read::CUT as GS_CUT;
/// The tail of a refusal of the stop variant of the gs reading
/// ([`Document::open_gs_reading_stop`]): the model's and the content interpreter's.
///
pub use read::STOP as GS_STOP;
pub use read::loop_refusal;
pub use repaired::{NOTE_REASONS, REPAIR_REASONS, Repaired, RepairedSet};
pub use resources::{Category, ResourceCategory, Resources};
pub use textstring::{marked_text, text};
pub use transfer::steps as transfer_steps;
pub use transfer::{Moved, Report, Transfer};
pub use value::{Key, Step, Value};

pub use ifpdf_cos::{
    Body, Bytes, Decoded, Dict, Error, ErrorKind, ExternalFiles, Layout, Limits, Name, ObjId,
    Object, Parsed, Permit, Put, REPAIRED_COPY, Real, Repair, RepairKind, SaveOptions, Saved,
    Spool, Spools, Store, Stream, StreamData, Version, Warning,
};

/// A re-export of `ifpdf_cos::filter`: the decompression work counter.
pub mod filter {
    pub use ifpdf_cos::filter::Work;
}

/// The result of a lazy call: a value and the warnings of the objects it read.
#[derive(Clone, Debug, PartialEq)]
pub struct Read<T> {
    pub value: T,
    pub warnings: Vec<Warning>,
}

/// `Document` is shared between threads, `Page` moves to another thread: a compile-time check.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    fn movable<T: Send>() {}
    shared::<Document>();
    movable::<Page<'_>>();
    movable::<Resources<'_>>();
    movable::<Annotation>();
    movable::<Layers<'_>>();
    shared::<Layers<'_>>();
    shared::<Value>();
};
