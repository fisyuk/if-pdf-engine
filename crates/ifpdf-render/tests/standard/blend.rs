//! Pages of the `blend.` rows (brief S1-263 P4-5): a fill and stroke by one operator under `/BM
//! /CompatibleOverprint`, a name none of ISO 32000-2 Tables 134 and 135 holds (11.6.3), drawn as
//! its fill, then its stroke, with the 11.6.3 note (`co_b` of
//! `docs/tasks/S1-263/method/p3_pages.py`, on the table's square).

use crate::{Objs, Page, page};

/// `blend.compat.b`: `B` with a cyan fill and a magenta `4 w` stroke under `/BM
/// /CompatibleOverprint`; the stroke's outer edge is the square 2…14 pt.
pub fn pages() -> Vec<Page> {
    vec![page(
        "blend.compat.b".into(),
        "/ExtGState << /X << /BM /CompatibleOverprint >> >>",
        b"/X gs 1 0 0 0 k 0 1 0 0 K 4 w 4 4 8 8 re B",
        Objs::default(),
        "",
    )]
}
