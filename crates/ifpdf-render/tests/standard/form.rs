//! Pages of the `form.` rows (brief S1-263 P3-5): a form whose `/Group` has `/S` other than
//! `/Transparency` defines no transparency group (ISO 32000-2 Table 94), so it is drawn as the form
//! without `/Group`, in the state of its `Do` (`pd_gr_ca` of
//! `docs/tasks/S1-263/method/p3_pages.py`).

use crate::common::stream;
use crate::{Objs, Page, page};

/// `form.group.foo_ca`: `/ca 0.5` set before `Do` of a form with `/Group << /S /Foo >>` holding
/// two overlapping magenta squares; `form.twin.foo_ca`: the same form without `/Group`. The
/// overlap tells the state kept (0.75 there) from a group opened (0.5) or `/ca` dropped (1).
pub fn pages() -> Vec<Page> {
    [
        ("form.group.foo_ca", " /Group << /S /Foo >>"),
        ("form.twin.foo_ca", ""),
    ]
    .into_iter()
    .map(|(cell, group)| {
        let mut objs = Objs::default();
        let form = objs.add(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 16 16]{group}"),
            b"0 1 0 0 k 2 2 8 8 re f 6 6 8 8 re f",
        ));
        page(
            cell.into(),
            &format!("/XObject << /Fm {form} >> /ExtGState << /A << /ca 0.5 >> >>"),
            b"/A gs /Fm Do",
            objs,
            "",
        )
    })
    .collect()
}
