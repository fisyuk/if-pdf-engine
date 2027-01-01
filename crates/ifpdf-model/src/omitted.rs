//! A record per object a drawn page leaves out.
//!
//! An omission is an object the file asks to paint (ISO 32000-2 8.2, Figure 9: a path painting
//! operator, a text show, `Do`, an inline image, `sh`, an annotation, a whole content stream) that
//! the engine does not paint, wholly or in part, on a page it does draw. A page the engine refuses
//! has no set. What the standard itself makes empty, what the engine draws otherwise and what the
//! options leave out are not omissions; the draft option is the exception (reason `draft`). A path
//! that no operator paints is none either, but for a path with segments that is open where its
//! content stream ends and no `W` or `W*` waits (`truncated`). [`is_loss`] tells the records that
//! mean lost content of the file from those of the environment, an option or the engine. A soft
//! mask or an image's own mask left out while its object is drawn is a record of its own
//! (`mask_dropped`). The public guide is `docs/guide/omitted.md`.

use std::collections::BTreeMap;

use crate::{ObjId, Rect, Warning};

/// The kind of the object left out.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Painted {
    /// A path filled: `f`, `F`, `f*`.
    Fill,
    /// A path stroked: `S`, `s`.
    Stroke,
    /// A path filled and stroked: `B`, `B*`, `b`, `b*`.
    FillStroke,
    /// A text show: `Tj`, `TJ`, `'`, `"`.
    Text,
    /// An image XObject drawn by `Do`.
    Image,
    /// An inline image, `BI` … `EI`.
    InlineImage,
    /// A form XObject drawn by `Do`, or a soft mask group.
    Form,
    /// A shading painted by `sh`.
    Shading,
    /// An annotation of the page.
    Annotation,
    /// A content stream of the page, of a form or of an appearance.
    Stream,
    /// A `Do` whose XObject is missing or of an unknown `/Subtype`.
    XObject,
}

impl Painted {
    /// Every kind, in the order above.
    pub const ALL: [Painted; 11] = [
        Painted::Fill,
        Painted::Stroke,
        Painted::FillStroke,
        Painted::Text,
        Painted::Image,
        Painted::InlineImage,
        Painted::Form,
        Painted::Shading,
        Painted::Annotation,
        Painted::Stream,
        Painted::XObject,
    ];
}

/// One occurrence of an object left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Omitted {
    /// The kind of the object.
    pub kind: Painted,
    /// A stable id of [`REASONS`]; a viewer keys its texts on it.
    pub reason: &'static str,
    /// The clause that names the defect, such as `"ISO 32000-2 8.6.6.4"`, where one does.
    pub clause: Option<&'static str>,
    /// The code of the warning born with the record (`pdf.content`, `pdf.gs_repair`, …).
    pub code: &'static str,
    /// The text of that warning, byte for byte.
    pub text: String,
    /// The object's bounds in the page's default user space (ISO 32000-2 8.3.2.3: unrotated,
    /// before clipping); `None` where unknown. Inside a tiling pattern cell, the bounds of the
    /// outer paint; for a Type 3 show and what its glyph procedures hold, the box of one glyph,
    /// the first that gave the record.
    pub bounds: Option<Rect>,
    /// The XObject, annotation, shading, pattern or font, where the object has a number.
    pub object: Option<ObjId>,
    /// The content stream holding the operator, as in a warning.
    pub stream: Option<ObjId>,
    /// The operator's offset in the decoded data of [`Omitted::stream`], as in a warning.
    pub offset: Option<usize>,
    /// Left out wholly (`true`) or in part (`false`).
    pub whole: bool,
}

impl Omitted {
    /// The record of what the page reader leaves out wholly, with the warning `warning` it gives:
    /// a content stream or an annotation, `object` its number where it has one.
    pub(crate) fn read(
        kind: Painted,
        reason: &'static str,
        clause: Option<&'static str>,
        warning: &Warning,
        object: Option<ObjId>,
    ) -> Omitted {
        Omitted {
            kind,
            reason,
            clause,
            code: warning.code,
            text: warning.text.clone(),
            bounds: None,
            object,
            stream: None,
            offset: None,
            whole: true,
        }
    }
}

/// The records of a page: every occurrence up to [`Omissions::MAX`] in birth order, then a count
/// by reason. An empty set holds no heap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Omissions {
    /// The first [`Omissions::MAX`] records, in birth order.
    pub list: Vec<Omitted>,
    /// The records past [`Omissions::MAX`], counted by reason.
    pub more: BTreeMap<&'static str, u64>,
}

impl Omissions {
    /// The records a page keeps; the rest are counted by reason in [`Omissions::more`].
    pub const MAX: usize = 1024;

    /// Keeps the record while the list holds fewer than [`Omissions::MAX`], else counts it.
    pub fn push(&mut self, record: Omitted) {
        if self.list.len() < Self::MAX {
            self.list.push(record);
        } else {
            *self.more.entry(record.reason).or_insert(0) += 1;
        }
    }

    /// Every record, those counted in [`Omissions::more`] included.
    pub fn total(&self) -> u64 {
        self.list.len() as u64 + self.more.values().sum::<u64>()
    }

    /// No record.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.more.is_empty()
    }

    /// The heap bytes the set holds: the list's capacity, the texts and the counters. 0 for an
    /// empty set.
    pub fn bytes(&self) -> usize {
        let list = self.list.capacity() * std::mem::size_of::<Omitted>();
        let texts: usize = self.list.iter().map(|r| r.text.capacity()).sum();
        let more = self.more.len() * (std::mem::size_of::<&str>() + std::mem::size_of::<u64>());
        list + texts + more
    }
}

/// The closed list of reason ids, each with one English sentence. An id names the defect in the
/// file or the engine's cause, never a program; it keeps its meaning whatever the warning texts
/// say.
pub const REASONS: &[(&str, &str)] = &[
    (
        "operands",
        "The operator's operands are missing or of the wrong type.",
    ),
    ("unparsed", "An operand of the operator does not parse."),
    (
        "misplaced",
        "The operator stands where the content syntax does not allow it: a show outside a text \
         object, a path segment without a current point.",
    ),
    ("font", "The text has no usable font."),
    (
        "font_missing",
        "The non-embedded font is missing from the environment.",
    ),
    (
        "resource_missing",
        "A named resource is not in the resources in scope.",
    ),
    (
        "resource_kind",
        "An object is not of the type its place requires.",
    ),
    (
        "external_file",
        "The stream's data is in an external file that is not available, or its `/F` names no \
         file; for an image, also the stream of its `/Mask` or `/SMask`.",
    ),
    (
        "form",
        "The form XObject cannot be drawn: no object number, no usable bounding box, or a \
         dictionary that does not define a form.",
    ),
    (
        "form_loop",
        "A form, a pattern cell or a glyph procedure runs inside itself.",
    ),
    (
        "group",
        "A transparency group's colour space is not one a group may have (ISO 32000-2 11.6.6).",
    ),
    (
        "image_dict",
        "The image dictionary holds a key or value the standard forbids or that does not define \
         an image.",
    ),
    (
        "image_data",
        "The image data does not decode, wholly or in part.",
    ),
    (
        "mask_dropped",
        "A soft mask or an image's own mask is not applied while its object is drawn.",
    ),
    (
        "colour",
        "The colour or colour space is one the standard forbids or leaves undefined.",
    ),
    (
        "shading",
        "The shading is one the standard forbids or leaves undefined.",
    ),
    (
        "place",
        "The object stands where the standard does not allow it, such as a sampled image or \
         a shading in a d1 glyph or in a cell of an uncoloured tiling pattern.",
    ),
    (
        "annotation_rect",
        "The annotation's /Rect is not four numbers.",
    ),
    (
        "annotation_appearance",
        "The annotation's appearance cannot be drawn.",
    ),
    (
        "matrix",
        "The transformation matrix leaves the stroke outside the range the device can compute.",
    ),
    (
        "cut",
        "The content ends at a fault under the stop-on-error reading; what follows is not drawn.",
    ),
    (
        "draft",
        "The draft option leaves out a kind the engine does not draw exactly.",
    ),
    (
        "unmodelled",
        "The standard allows the object; the engine does not draw its kind yet.",
    ),
    ("limit", "A limit of the engine leaves the object out."),
    (
        "stream_data",
        "A content stream's data does not decode in full; the rest of its content is not drawn.",
    ),
    (
        "truncated",
        "The content stream ends early: inside an operand, an operator, a path or an inline \
         image, or its compressed data ends before its last block; what followed is lost.",
    ),
    (
        "pattern",
        "The tiling pattern cannot run its cell: no object number, a zero step, or a bounding box \
         or matrix that is not numbers.",
    ),
];

/// The reasons that are the environment's, the device's, an option's or the engine's, not the
/// file's.
const NOT_LOST: [&str; 6] = [
    "font_missing",
    "matrix",
    "cut",
    "draft",
    "unmodelled",
    "limit",
];

/// Whether a record of `Rendered::omitted` with this reason means that content of the file is lost
/// or cannot be read; `false` where the environment, the device, an option or the engine leaves
/// the object out, and for a string that is no id of [`REASONS`]. For [`Omissions::list`] and for
/// the counts of [`Omissions::more`].
pub fn is_loss(reason: &str) -> bool {
    REASONS.iter().any(|(id, _)| *id == reason) && !NOT_LOST.contains(&reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reasons that are no loss are ids of the list: a misspelt one would call a gap of the
    /// engine a loss.
    #[test]
    fn loss_by_reason() {
        for reason in NOT_LOST {
            assert!(REASONS.iter().any(|(id, _)| *id == reason), "{reason}");
            assert!(!is_loss(reason), "{reason}");
        }
        assert!(is_loss("truncated"));
        assert!(!is_loss("no such reason"));
    }

    /// [`Painted::ALL`] holds every kind once: the match has no wildcard, so a new kind does not
    /// build until it has a place here and in the list.
    #[test]
    fn all_holds_every_kind() {
        let place = |kind: Painted| match kind {
            Painted::Fill => 0,
            Painted::Stroke => 1,
            Painted::FillStroke => 2,
            Painted::Text => 3,
            Painted::Image => 4,
            Painted::InlineImage => 5,
            Painted::Form => 6,
            Painted::Shading => 7,
            Painted::Annotation => 8,
            Painted::Stream => 9,
            Painted::XObject => 10,
        };
        for (index, kind) in Painted::ALL.into_iter().enumerate() {
            assert_eq!(place(kind), index, "{kind:?}");
        }
    }

    fn record(reason: &'static str, n: usize) -> Omitted {
        Omitted {
            kind: Painted::Fill,
            reason,
            clause: None,
            code: "pdf.content",
            text: format!("record {n}"),
            bounds: None,
            object: None,
            stream: None,
            offset: Some(n),
            whole: true,
        }
    }

    /// 1 030 records of two reasons: the first [`Omissions::MAX`] are kept in birth order, the
    /// rest counted by reason.
    #[test]
    fn push_keeps_max_then_counts() {
        let mut set = Omissions::default();
        let reasons = ["colour", "image_data"];
        let all: Vec<Omitted> = (0..1030).map(|n| record(reasons[n % 2], n)).collect();
        for r in &all {
            set.push(r.clone());
        }
        assert_eq!(set.list, all[..Omissions::MAX]);
        let mut more = BTreeMap::new();
        for r in &all[Omissions::MAX..] {
            *more.entry(r.reason).or_insert(0u64) += 1;
        }
        assert_eq!(set.more, more);
        assert_eq!(set.total(), all.len() as u64);
    }
}
