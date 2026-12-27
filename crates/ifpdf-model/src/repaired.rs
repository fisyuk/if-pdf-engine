//! A record per object a drawn page paints with a repair.
//!
//! A repair is what the engine does with an operator, an operand, an entry or data that violates
//! the standard: it skips it or replaces it, and the object is painted otherwise than the file
//! asks. The object is one of the omissions' ([`crate::Omitted`]); one left out whole is there and
//! not here. A value read by another rule with nothing skipped (a shading's `/SM` outside 0 to 1
//! too), a valid file drawn with a substitute, and a repair of the file, of the page or of an ink
//! are not records. The public guide is `docs/guide/repaired.md`.
//!
//! A second set of the same types holds the notes ([`NOTE_REASONS`], [`Repaired::is_note`]): the
//! objects a warning concerns that itself skipped, replaced or reread nothing, so that what it
//! names takes effect as written. The set speaks of the warning, not of the whole object: one
//! object may stand in both. The public guide is `docs/guide/noted.md`.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{ObjId, Painted, Rect};

/// One occurrence of an object painted while something the file gives for it was skipped or
/// replaced against the standard, or one a warning concerns that changed nothing
/// ([`Repaired::is_note`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Repaired {
    /// The kind of the object.
    pub kind: Painted,
    /// A stable id of [`REPAIR_REASONS`] or [`NOTE_REASONS`]; a viewer keys its texts on it.
    pub reason: &'static str,
    /// The clause that names the defect, such as `"ISO 32000-2 8.6.6.4"`, where one does.
    pub clause: Option<&'static str>,
    /// The code of the warning of the repair or of the note (`pdf.gs_repair`, `pdf.content`, …).
    pub code: &'static str,
    /// The text of that warning, byte for byte: one text for all the objects of one cause.
    pub text: Arc<str>,
    /// The object's bounds in the page's default user space (ISO 32000-2 8.3.2.3: unrotated,
    /// before clipping); `None` where unknown. Inside a tiling pattern cell, the bounds of the
    /// outer paint; for a Type 3 show and what its glyph procedures hold, the box of one glyph,
    /// the first that gave the record.
    pub bounds: Option<Rect>,
    /// The XObject, annotation, shading, pattern or font, where the object has a number.
    pub object: Option<ObjId>,
    /// The content stream holding the painting operator, as in a warning.
    pub stream: Option<ObjId>,
    /// The painting operator's offset in the decoded data of [`Repaired::stream`], as in a
    /// warning.
    pub offset: Option<usize>,
    /// The content stream holding what was repaired: the skipped operator or the token read
    /// another way; the painting operator's own stream where the repair is of the object itself.
    /// For a note, the stream holding the operator its warning is about.
    pub cause_stream: Option<ObjId>,
    /// The offset of what was repaired in the decoded data of [`Repaired::cause_stream`]; for a
    /// note, the offset of the operator its warning is about.
    pub cause_offset: Option<usize>,
}

impl Repaired {
    /// The record of an object of the kind `kind` under the warning (`code`, `text`), its clause,
    /// bounds, object and places unknown.
    pub fn new(
        kind: Painted,
        reason: &'static str,
        code: &'static str,
        text: Arc<str>,
    ) -> Repaired {
        Repaired {
            kind,
            reason,
            clause: None,
            code,
            text,
            bounds: None,
            object: None,
            stream: None,
            offset: None,
            cause_stream: None,
            cause_offset: None,
        }
    }

    /// Whether the record is a note: its reason is one of [`NOTE_REASONS`], and its warning
    /// skipped, replaced or reread nothing.
    pub fn is_note(&self) -> bool {
        NOTE_REASONS.iter().any(|(id, _)| *id == self.reason)
    }
}

/// The records of a page: in birth order the first [`RepairedSet::MAX`], of one defect the first
/// [`RepairedSet::PER_DEFECT`], then a count by reason. A defect is the triple (reason, code,
/// text). An empty set holds no heap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepairedSet {
    /// The records kept, in birth order.
    pub list: Vec<Repaired>,
    /// The records past either limit, counted by reason.
    pub more: BTreeMap<&'static str, u64>,
    /// The records of [`RepairedSet::list`] by defect.
    seen: BTreeMap<(&'static str, &'static str, Arc<str>), u32>,
}

impl RepairedSet {
    /// The records a page keeps.
    pub const MAX: usize = 1024;

    /// The records a page keeps of one defect: without the limit the first skipped `cs` of a page
    /// would push every other repair out of the list.
    pub const PER_DEFECT: u32 = 128;

    /// Keeps the record while the list and the record's defect have room, else counts it.
    pub fn push(&mut self, record: Repaired) {
        if self.list.len() < Self::MAX {
            let defect = (record.reason, record.code, Arc::clone(&record.text));
            let kept = self.seen.entry(defect).or_insert(0);
            if *kept < Self::PER_DEFECT {
                *kept += 1;
                self.list.push(record);
                return;
            }
        }
        *self.more.entry(record.reason).or_insert(0) += 1;
    }

    /// Every record, those counted in [`RepairedSet::more`] included.
    pub fn total(&self) -> u64 {
        self.list.len() as u64 + self.more.values().sum::<u64>()
    }

    /// No record.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.more.is_empty()
    }

    /// The heap bytes the set holds, 0 for an empty set. A text shared between records counts once
    /// per record and once per defect: an over-estimate, so that a budget never under-counts.
    pub fn bytes(&self) -> usize {
        let list = self.list.capacity() * std::mem::size_of::<Repaired>();
        let records = self.list.iter().map(|record| &record.text);
        let texts: usize = records
            .chain(self.seen.keys().map(|(_, _, text)| text))
            .map(|text| text.len())
            .sum();
        let more = map_bytes::<(&str, u64)>(self.more.len());
        let seen = map_bytes::<((&str, &str, Arc<str>), u32)>(self.seen.len());
        list + texts + more + seen
    }
}

/// The bytes of a `BTreeMap` of `len` entries `T`, from above: a node has room for eleven, and each
/// but the root holds at least five.
fn map_bytes<T>(len: usize) -> usize {
    match len {
        0 => 0,
        _ => (len / 5 + 1) * (11 * std::mem::size_of::<T>() + 128),
    }
}

/// The closed list of reason ids, each with one English sentence. An id names the defect in the
/// file, never a program; it keeps its meaning whatever the warning texts say.
pub const REPAIR_REASONS: &[(&str, &str)] = &[
    (
        "colour_space",
        "The operator that sets the colour space was skipped, or its space was read another way.",
    ),
    (
        "colour",
        "The operator that sets the colour was skipped, or a colour space lacks a value the \
         standard requires.",
    ),
    (
        "graphics_state",
        "An operator or an ExtGState entry that sets the graphics state was skipped or read \
         another way, or a clipping path lost a segment.",
    ),
    (
        "text_state",
        "An operator that sets the text state or the text position was skipped.",
    ),
    (
        "font",
        "The font named is not usable or its CMap is not known, its embedded program was not \
         read or was repaired, or entries of its CMap or its encoding were dropped or replaced.",
    ),
    (
        "operands",
        "An operand was read another way than it is written.",
    ),
    (
        "misplaced",
        "The object stands where the content syntax does not allow it and was drawn.",
    ),
    (
        "resource_kind",
        "An entry of the object is not of the type its place requires and was read another way.",
    ),
    (
        "image_dict",
        "An entry of the image dictionary was read another way.",
    ),
    (
        "image_data",
        "The image data is broken and was completed or read another way.",
    ),
    (
        "shading",
        "The shading's data or function is broken and was drawn as far as it goes, or a value of \
         its dictionary has a wrong length and was read another way.",
    ),
    (
        "annotation",
        "The annotation's appearance lacks an entry the standard requires, or has it broken, and \
         was drawn.",
    ),
];

/// The closed list of the reason ids of the notes, each with one English sentence. No id is in
/// [`REPAIR_REASONS`] too: the id alone tells which set a record belongs to.
pub const NOTE_REASONS: &[(&str, &str)] = &[
    (
        "colour_operator",
        "The colour was set by `SC` or `sc` in a colour space only `SCN` and `scn` take; the \
         operator took effect all the same.",
    ),
    (
        "form_empty",
        "The form's `/BBox` has no width or no height, so nothing of the form can show.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// T0: 200 records of one text, each with an object and a cause of its own: the first
    /// [`RepairedSet::PER_DEFECT`] are kept, the rest counted; a record of another text is kept.
    #[test]
    fn push_caps_a_defect() {
        let mut set = RepairedSet::default();
        assert_eq!(set.bytes(), 0);
        let record = |text: &Arc<str>, n: usize| Repaired {
            offset: Some(2 * n + 1),
            cause_offset: Some(2 * n),
            ..Repaired::new(
                Painted::Fill,
                "colour_space",
                "pdf.gs_repair",
                Arc::clone(text),
            )
        };
        let text: Arc<str> = "the cs is skipped".into();
        for n in 0..200 {
            set.push(record(&text, n));
        }
        assert_eq!(set.list.len(), RepairedSet::PER_DEFECT as usize);
        assert_eq!(
            set.more.get("colour_space"),
            Some(&(200 - u64::from(RepairedSet::PER_DEFECT)))
        );
        let other = record(&"another".into(), 200);
        set.push(other.clone());
        assert_eq!(set.list.last(), Some(&other));
        assert_eq!(set.total(), 201);
    }
}
