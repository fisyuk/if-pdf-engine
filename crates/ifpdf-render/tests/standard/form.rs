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
    let mut out: Vec<Page> = [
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
    .collect();
    out.push(mask_edge_page(
        "mask.edge.rot",
        "[0 0 6 6]",
        "[0.8660254 0.5 -0.5 0.8660254 8 3]",
    ));
    out.push(mask_edge_twin(
        "mask.edge.twin_rot",
        b"0 1 0 0 k 8 3 m 13.196152 6 l 10.196152 11.196152 l 5 8.196152 l h f",
    ));
    out.push(mask_edge_page(
        "mask.edge.skew",
        "[0 0 6 6]",
        "[1 0 0.4 1 4 4]",
    ));
    out.push(mask_edge_twin(
        "mask.edge.twin_skew",
        b"0 1 0 0 k 4 4 m 10 4 l 12.4 10 l 6.4 10 l h f",
    ));
    out
}

fn mask_edge_page(cell: &str, bbox: &str, matrix: &str) -> Page {
    let mut objs = Objs::default();
    let form = objs.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox {bbox} /Matrix {matrix} \
             /Group << /Type /Group /S /Transparency /CS /DeviceGray >>"
        ),
        b"1 g -20 -20 60 60 re f",
    ));
    page(
        cell.into(),
        &format!(
            "/ExtGState << /M << /Type /ExtGState /SMask << /S /Luminosity /G {form} >> >> >>"
        ),
        b"/M gs 0 1 0 0 k 0 0 16 16 re f",
        objs,
        "",
    )
}

fn mask_edge_twin(cell: &str, content: &[u8]) -> Page {
    page(cell.into(), "", content, Objs::default(), "")
}

#[test]
fn mask_edge_upright_and_right_angle_emit_no_by_standard() {
    for (name, matrix) in [
        ("mask.edge.upright", "[1 0 0 1 4 4]"),
        ("mask.edge.rot90_noise", "[0.00000001 1 -1 0.00000001 12 4]"),
    ] {
        let p = mask_edge_page(name, "[0 0 6 6]", matrix);
        let out = crate::run(&p.pdf, &crate::options(crate::Target::Plates))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let by_std: Vec<&str> = out
            .warnings
            .iter()
            .filter(|(c, _)| *c == "pdf.by_standard")
            .map(|(_, t)| t.as_str())
            .collect();
        assert!(
            by_std.is_empty(),
            "{name} should not emit pdf.by_standard, got: {by_std:?}"
        );
    }
    for name in ["mask.edge.rot", "mask.edge.skew"] {
        let p = pages().into_iter().find(|p| p.cell == name).unwrap();
        let out = crate::run(&p.pdf, &crate::options(crate::Target::Plates))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            out.warnings.iter().any(|(c, t)| *c == "pdf.by_standard"
                && t.contains("10.7.4")
                && t.contains("11.6.5.1")),
            "{name} should emit pdf.by_standard naming 10.7.4 and 11.6.5.1: {:?}",
            out.warnings
        );
    }
}
