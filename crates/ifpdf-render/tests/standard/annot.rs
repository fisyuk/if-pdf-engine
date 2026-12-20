//! The annotation cells (brief S1-252 P3a, "Annotations"; D9): each subtype the engine draws with
//! its own appearance, without `/AP`, in a PDF 1.7 file and one in a PDF 2.0 file; `/AP` without
//! `/N`; `/N` a state dictionary with, without and with a wrong `/AS`; `/N` a stream; an entry
//! without a usable `/Subtype` (brief S1-263 P2-1); in a PDF 2.0 file, `/CA` and `/BM` of an
//! annotation with an appearance stream beside their twins (brief S1-263 P5-7, Table 166).
//!
//! The engine has no enum of annotation subtypes: `Annotation::own_appearance`
//! (`ifpdf-model/src/annots/own.rs`) matches the `/Subtype` bytes, and `Link` goes through
//! `Annotation::link_view`. [`SUBTYPES`] is that list.
use crate::common::stream;
use crate::{MEDIA, Objs, Page};

/// The subtypes with an own appearance.
pub const SUBTYPES: [&str; 16] = [
    "Square",
    "Circle",
    "Polygon",
    "PolyLine",
    "Line",
    "Ink",
    "Underline",
    "StrikeOut",
    "Squiggly",
    "Text",
    "Widget",
    "FreeText",
    "Highlight",
    "Popup",
    "Stamp",
    "Link",
];

/// The keys of a subtype's annotation without `/AP`.
fn keys(subtype: &str) -> &'static str {
    match subtype {
        "Square" | "Circle" => "/Rect [2 2 14 14] /C [0 0 1] /Border [0 0 2]",
        "Polygon" | "PolyLine" => "/Rect [2 2 14 14] /C [0 0 1] /Vertices [3 3 13 3 8 13]",
        "Line" => "/Rect [2 2 14 14] /C [0 0 1] /L [3 3 13 13]",
        "Ink" => "/Rect [2 2 14 14] /C [0 0 1] /InkList [[3 3 8 13 13 3]]",
        "Underline" | "StrikeOut" | "Squiggly" => {
            "/Rect [2 2 14 14] /C [0 0 1] /QuadPoints [2 14 14 14 2 2 14 2]"
        }
        "Highlight" => "/Rect [2 2 14 14] /C [1 1 0] /QuadPoints [2 14 14 14 2 2 14 2]",
        "Text" => "/Rect [2 2 14 14] /C [1 1 0] /Name /Note",
        "Widget" => {
            "/Rect [2 2 14 14] /FT /Tx /T (f) /V (A) /DA (/Helv 10 Tf 0 g) /MK << /BG [0 0 1] >>"
        }
        "FreeText" => "/Rect [2 2 14 14] /DA (0 0 1 rg /Helv 8 Tf) /Contents (AB) /C [1 1 0]",
        "Popup" => "/Rect [2 2 14 14] /Open true",
        "Stamp" => "/Rect [2 2 14 14] /Name /Draft",
        "Link" => "/Rect [2 2 14 14] /Border [0 0 2] /C [0 0 1]",
        other => panic!("no keys for {other}"),
    }
}

/// A page with one annotation `body` (without `<< >>`), from its parts; the annotation is object 5,
/// and the `/AcroForm` names it only when it is a Widget.
fn annot_page(cell: String, body: &str, extra: Vec<Vec<u8>>, catalog: &str) -> Page {
    annot_page_on(cell, body, extra, catalog, "")
}

/// [`annot_page`] over the page content `content`.
fn annot_page_on(
    cell: String,
    body: &str,
    extra: Vec<Vec<u8>>,
    catalog: &str,
    content: &str,
) -> Page {
    let mut pdf = crate::common::Pdf::new(MEDIA, content);
    let mut objs = Objs::default();
    let annot = objs.add(format!("<< /Type /Annot /F 4 {body} >>").into_bytes());
    objs.0.extend(extra);
    pdf.objects = objs.0;
    pdf.page = format!("{} /Annots [{annot}]", pdf.page);
    // Only a Widget is a field (diff review of P3a, item 9); every page keeps the `/DR` fonts.
    let fields = if body.contains("/Subtype /Widget") {
        annot.clone()
    } else {
        String::new()
    };
    pdf.catalog = format!(
        " /AcroForm << /Fields [{fields}] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv << /Type \
         /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>{catalog}"
    );
    Page {
        cell,
        pdf: pdf.bytes(),
    }
}

/// An appearance stream filling its box.
fn appearance(colour: &str) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 12 12] /Resources << >>",
        format!("{colour} 0 0 12 12 re f").as_bytes(),
    )
}

pub fn pages() -> Vec<Page> {
    let mut out = Vec::new();
    for subtype in SUBTYPES {
        out.push(annot_page(
            format!("ann.noap17.{subtype}"),
            &format!("/Subtype /{subtype} {}", keys(subtype)),
            Vec::new(),
            "",
        ));
    }
    out.push(annot_page(
        "ann.noap20.Square".into(),
        &format!("/Subtype /Square {}", keys("Square")),
        Vec::new(),
        " /Version /2.0",
    ));
    // Objects 6 and 7: two appearances (blue and red).
    let aps = || vec![appearance("0 0 1 rg"), appearance("1 0 0 rg")];
    // P3h H11: the keys of `noap17.Square`, so an own appearance is visible (`non.none`,
    // `nstate.noas` against `noap17.Square`).
    let square = "/Subtype /Square /Rect [2 2 14 14] /C [0 0 1] /Border [0 0 2]";
    let rows = [
        ("non.r", "/AP << /R 6 0 R >>"),
        ("non.d", "/AP << /D 6 0 R >>"),
        ("non.none", "/AP << >>"),
        (
            "nstate.as",
            "/AP << /N << /On 6 0 R /Off 7 0 R >> >> /AS /On",
        ),
        ("nstate.noas", "/AP << /N << /On 6 0 R /Off 7 0 R >> >>"),
        (
            "nstate.as_missing",
            "/AP << /N << /On 6 0 R /Off 7 0 R >> >> /AS /Other",
        ),
        ("nstream.square", "/AP << /N 6 0 R >>"),
        // The twin of `nstate.noas` drawn in its other state.
        (
            "twin.off",
            "/AP << /N << /On 6 0 R /Off 7 0 R >> >> /AS /Off",
        ),
    ];
    for (id, ap) in rows {
        out.push(annot_page(
            format!("ann.{id}"),
            &format!("{square} {ap}"),
            aps(),
            "",
        ));
    }
    // S1-263 P2-1: an entry whose `/Subtype` is absent, undefined (object 9 is not defined) or a
    // number (Table 166: required, a name), one per return of the read, each with an appearance
    // stream; and the bare shape without `/AP`, `/C` or `/Border`, with nothing to draw (S1-171
    // `p0_ns_none_noap`).
    let nosub = [
        ("absent", "/Rect [2 2 14 14] /AP << /N 6 0 R >>"),
        (
            "undef",
            "/Subtype 9 0 R /Rect [2 2 14 14] /AP << /N 6 0 R >>",
        ),
        ("num", "/Subtype 5 /Rect [2 2 14 14] /AP << /N 6 0 R >>"),
        ("noap", "/Rect [2 2 14 14]"),
    ];
    for (id, body) in nosub {
        out.push(annot_page(format!("ann.nosub.{id}"), body, aps(), ""));
    }
    // S1-263 P5-7 (Table 166, PDF 2.0): `/CA` is not used with an appearance stream (`v2.ca`
    // beside the same annotation without it); `/BM` is the mode the appearance is painted onto
    // the page with (`v2.bm`, a magenta appearance over a cyan page fill, beside the appearance
    // setting `/Multiply` itself).
    let v2 = " /Version /2.0";
    let stream_ap = format!("{square} /AP << /N 6 0 R >>");
    out.push(annot_page(
        "ann.v2.ca".into(),
        &format!("{stream_ap} /CA 0.5"),
        aps(),
        v2,
    ));
    out.push(annot_page("ann.twin.opaque".into(), &stream_ap, aps(), v2));
    let cyan = "1 0 0 0 k 0 0 16 16 re f";
    out.push(annot_page_on(
        "ann.v2.bm".into(),
        &format!("{stream_ap} /BM /Multiply"),
        vec![appearance("0 1 0 0 k")],
        v2,
        cyan,
    ));
    let multiplied = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 12 12] /Resources << /ExtGState << /M << \
         /BM /Multiply >> >> >>",
        b"/M gs 0 1 0 0 k 0 0 12 12 re f",
    );
    out.push(annot_page_on(
        "ann.twin.bm".into(),
        &stream_ap,
        vec![multiplied],
        v2,
        cyan,
    ));
    out
}
