//! T1 of S1-130: `pdfwrite` with `-dPDFSTOPONERROR` before the input stops where gs `pdfwrite`
//! stops (measures `s1130_pw`, `s1130_pw2`), with no output file; elsewhere it writes the file.
//! T3 of S1-139: `nullpage` and `txtwrite` so (measure `s1139_dev`). Each row half is one input
//! and one command line; `9 0 R` refers to an object the file does not define.

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{dir, raw_pdf, stream};
use ifpdf::GsEnv;
use ifpdf_model::GS_STOP;

const STOP: &str = "-dPDFSTOPONERROR";
const FLAT: &str = "-dPreserveAnnots=false";
const HIDE: &str = "-dShowAnnots=false";

/// The outcome of a run: the exit code, stderr and whether the output file exists.
struct Ran {
    code: i32,
    err: String,
    file: bool,
}

/// `gs -q -sDEVICE=<device> -o <out> <keys> <input>` in process.
fn run_device(device: &str, d: &Path, name: &str, bytes: &[u8], keys: &[&str]) -> Ran {
    let input = d.join(format!("{name}.pdf"));
    std::fs::write(&input, bytes).expect("input");
    let out = d.join(format!("{name}-{device}-{}.out", keys.join("_")));
    let _ = std::fs::remove_file(&out);
    let mut args: Vec<OsString> = vec![
        "-q".into(),
        format!("-sDEVICE={device}").into(),
        "-o".into(),
    ];
    args.push(out.clone().into());
    args.extend(keys.iter().map(OsString::from));
    args.push(input.into());
    let (mut stdout, mut err) = (Vec::new(), Vec::new());
    let code = ifpdf::run(
        &args,
        &GsEnv::default(),
        &mut &b""[..],
        &mut stdout,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
        file: out.exists(),
    }
}

/// The exit code of `device` with `keys`; a file exactly at code 0, but `nullpage` writes none.
fn code(device: &str, d: &Path, name: &str, bytes: &[u8], keys: &[&str]) -> i32 {
    let ran = run_device(device, d, name, bytes, keys);
    let file = ran.code == 0 && device != "nullpage";
    assert_eq!(ran.file, file, "{name} {device} {keys:?}: {}", ran.err);
    ran.code
}

/// One page 200 × 200 pt: the rest of the page dictionary, its content and objects from 5 on.
fn one(page: &str, content: &str, objects: &[&str]) -> Vec<u8> {
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R {page} >>"),
        stream("", content),
    ];
    objs.extend(objects.iter().map(|o| (*o).to_owned()));
    raw_pdf(&objs)
}

/// A form XObject 100 × 100 with the rest of its dictionary and its content.
fn form(extra: &str, content: &str) -> String {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {extra}"),
        content,
    )
}

/// An annotation dictionary of `subtype` with the other keys.
fn annot(subtype: &str, keys: &str) -> String {
    format!("<< /Type /Annot /Subtype /{subtype} /Rect [20 20 120 120] {keys} >>")
}

/// A page with the annotation object 5 and its appearance object 6, `form` (S1-121 D5 kinds in
/// it stop on a raster device).
fn annotated(annotation: &str, appearance: &str) -> Vec<u8> {
    one(
        "/Resources << >> /Annots [5 0 R]",
        "0 g",
        &[annotation, appearance],
    )
}

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const BLUE: &str = "1 1 0 0 k 110 110 50 50 re f";

/// `s1139_cut` `c_rg_text`: `0.5 0.5 rg` inside a text object of the page, with a print `Stamp`
/// (page 1) or without (page 6).
fn cut_page(annotated: bool) -> Vec<u8> {
    if annotated {
        cut_with(&annot("Stamp", "/F 4 /AP << /N 7 0 R >>"))
    } else {
        one(
            "/Resources << /Font << /H 5 0 R >> >>",
            &cut_content(),
            &[HELVETICA],
        )
    }
}

/// The content of [`cut_page`].
fn cut_content() -> String {
    format!(
        "0 1 1 0 k 120 20 60 60 re f 0 0 0 1 k BT /H 20 Tf 20 100 Td (A) Tj 0.5 0.5 rg (B) Tj ET \
         {BLUE}"
    )
}

/// [`cut_page`] whose only annotation (object 6) is `annotation`; object 7 is a form.
fn cut_with(annotation: &str) -> Vec<u8> {
    let appearance = form("", "0 1 0 0 k 0 0 40 40 re f");
    one(
        "/Resources << /Font << /H 5 0 R >> >> /Annots [6 0 R]",
        &cut_content(),
        &[HELVETICA, annotation, &appearance],
    )
}

/// Rows 1 to 10 of T1, rows 10b and 10c of the diff review P1, row 10d of the catch-up with
/// S1-127, row 11 of S1-139 (D5), row 12 of S1-150 (D3, T3).
#[test]
fn stops_where_gs_pdfwrite_stops() {
    let d = dir("s1130-t1");
    let mut wrong = Vec::new();
    let mut row = |name: &str, bytes: &[u8], keys: &[&str], expected: i32| {
        let got = code("pdfwrite", &d, name, bytes, keys);
        if got != expected {
            wrong.push(format!("{name} {keys:?}: {got}, expected {expected}"));
        }
    };

    // 1. A `Do` without its resource (S1-61 G17): the check runs only with the switch.
    let noxobj = one("/Resources << >>", "/X1 Do", &[]);
    let ran = run_device("pdfwrite", &d, "r1", &noxobj, &[STOP]);
    assert!(
        ran.code == 1
            && !ran.file
            && ran
                .err
                .lines()
                .any(|line| line.contains("Error: pdf.malformed:") && line.ends_with(GS_STOP)),
        "row 1: {}",
        ran.err
    );
    row("r1", &noxobj, &[], 0);

    // 2. A content kind in the appearance: kept, it does not stop; flattened, it does.
    let stamp = annotated(
        &annot("Stamp", "/F 4 /AP << /N 6 0 R >>"),
        &form("/Resources << >>", "0.5 0.5 rg"),
    );
    row("r2", &stamp, &[STOP], 0);
    row("r2", &stamp, &[FLAT, STOP], 1);

    // 3. An undefined `/Annots` item stops, but where the annotations are removed.
    let item = one("/Resources << >> /Annots [9 0 R]", "0 g", &[]);
    row("r3", &item, &[STOP], 1);
    row("r3", &item, &[HIDE, STOP], 0);

    // 4. The kept reads: an undefined `/F` stops only kept; a null `/AS` of a kept one does not.
    let flags = annotated(
        &annot("Stamp", "/F 9 0 R /AP << /N 6 0 R >>"),
        &form("", "0 g"),
    );
    row("r4_f", &flags, &[STOP], 1);
    row("r4_f", &flags, &[FLAT, STOP], 0);
    let state = annotated(
        &annot("Stamp", "/F 4 /AP << /N << /On 6 0 R >> >> /AS null"),
        &form("", "0 g"),
    );
    row("r4_as", &state, &[STOP], 0);

    // 5. A kept appearance stops on a name whose category its resources hold null only.
    let category = |value: &str| {
        annotated(
            &annot("Stamp", "/F 4 /AP << /N 6 0 R >>"),
            &form(&format!("/Resources << /XObject {value} >>"), "/N0 Do"),
        )
    };
    row("r5_n", &category("null"), &[STOP], 1);
    row("r5_m", &category("9 0 R"), &[STOP], 0);

    // 6. A page not written is not read.
    let two = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 4 0 R >>"
            .to_owned(),
        stream("", "0.5 0.5 rg"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 6 0 R >>"
            .to_owned(),
        stream("", "0 g"),
    ]);
    row("r6", &two, &["-dFirstPage=2", STOP], 0);

    // 7. Glued tokens (S1-139 D2, measure `s1139_glued`): the parts of `ETQ` are executed; `reS`
    // is skipped and stops.
    let font = "/Resources << /Font << /H 5 0 R >> >>";
    let etq = format!("q 0 0 0 1 k BT /H 20 Tf 20 100 Td (A) Tj ETQ {BLUE}");
    row("r7_etq", &one(font, &etq, &[HELVETICA]), &[STOP], 0);
    let res = format!("0 1 1 0 K 4 w 20 20 60 60 reS {BLUE}");
    row("r7_res", &one("/Resources << >>", &res, &[]), &[STOP], 1);

    // 8. A `}` in `BX`…`EX` is ignored with its operands kept (S1-139 D3, `bx_close`); other
    // faults of `re` stop.
    let bx = format!("BX 0 1 1 0 k 20 20 }} 60 60 re f {BLUE} EX");
    row("r8_bx", &one("/Resources << >>", &bx, &[]), &[STOP], 0);
    let lc = format!("0 1 1 0 k 20 20 {{ 60 60 re f {BLUE}");
    row("r8_lc", &one("/Resources << >>", &lc, &[]), &[STOP], 1);

    // 9. Table row 9: an absent `/AP /N` never stops, an undefined one does.
    let normal = |ap: &str| {
        annotated(
            &annot("Square", &format!("/F 4 /AP {ap}")),
            &form("", "0 g"),
        )
    };
    row("r9_a", &normal("<< >>"), &[STOP], 0);
    row("r9_m", &normal("<< /N 9 0 R >>"), &[STOP], 1);

    // 10. Every other never-stops kind of the table on one input: a hexadecimal string with an
    // invalid character, an operator inside a text object, a form
    // `/OC` null, a `}` after a `{`, a kept `/N` state dictionary without `/AS`; on page 2 a widget
    // with no field. (`[(A) <4Z> (B)] TJ` in the text object is a cut under S1-139 D1, which the
    // kept `Square` stops: row 10d.)
    let content = format!(
        "0 0 0 1 k BT /H 20 Tf 14 TL 20 100 Td (A) <48G (B) (C)> Tj ET \
         /F0 Do {{ 0 1 1 0 k 20 20 60 60 re f }} {BLUE}"
    );
    let all = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 10 0 R] /Count 2 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
         /Resources << /Font << /H 5 0 R >> /XObject << /F0 7 0 R >> >> /Annots [8 0 R] >>"
            .to_owned(),
        stream("", &content),
        HELVETICA.to_owned(),
        form("", "0 g"),
        form("/OC null", "0 g"),
        annot("Square", "/F 4 /AP << /N << /On 6 0 R >> >>"),
        annot("Widget", "/F 4 /AP << /N 6 0 R >>"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 11 0 R \
         /Resources << >> /Annots [9 0 R] >>"
            .to_owned(),
        stream("", "0 g"),
    ]);
    row("r10", &all, &[STOP], 0);

    // 10b. A widget with no field never stops, and the annotation after it is still checked.
    let beside = one(
        "/Resources << >> /Annots [5 0 R 6 0 R]",
        "0 g",
        &[
            &annot("Widget", "/F 4 /AP << /N 7 0 R >>"),
            &annot("Square", "/F 4 /AP << /N 9 0 R >>"),
            &form("", "0 g"),
        ],
    );
    row("r10b", &beside, &[STOP], 1);

    // 10c. Under `-dPrinted=false` a flattened annotation without `Print` is checked as shown.
    let screen = annotated(
        &annot("Stamp", "/F 0 /AP << /N 6 0 R >>"),
        &form("/Resources << >>", "0.5 0.5 rg"),
    );
    row("r10c", &screen, &["-dPrinted=false", FLAT, STOP], 1);

    // 10d. The catch-up with S1-127 (the coordinator's ruling): a hexadecimal string with an
    // invalid character inside an array operand in a text object is a cut (S1-139 D1), on a page
    // without annotations no stop (`h112-tj_in`, gs `pdfwrite` 0, `s1130_pw`); outside one it
    // stops (`s1127_inner` `d_drop`, gs 1, `s1127_stop`).
    let font = "/Resources << /Font << /H 5 0 R >> >>";
    let tj_in = "0 0 0 1 k BT /H 20 Tf 20 100 Td [(A) <4Z> (B)] TJ ET";
    row("r10d_text", &one(font, tj_in, &[HELVETICA]), &[STOP], 0);
    let dash = "0 0 0 1 K 6 w [<4Z> 12] 0 d 20 60 m 180 60 l S";
    row("r10d_dash", &one("/Resources << >>", dash, &[]), &[STOP], 1);

    // 11. S1-139 D5 (`s1139_cut` `c_rg_text` page 1): a cut in a text object with a print
    // `Stamp` stops kept and flattened, and writes with the annotations removed.
    let cut = cut_page(true);
    row("r11", &cut, &[STOP], 1);
    row("r11", &cut, &[FLAT, STOP], 1);
    row("r11", &cut, &[HIDE, STOP], 0);

    // 12. S1-150 D3 (`s1150_annots`): after the cut the check stops on an annotation gs runs an
    // appearance stream of: kept whatever its `/F` (`hidden` 1), not on a `Link` without `/AP`
    // kept (`link` 0) or flattened (`linkp` 0).
    let uri = "/Border [0 0 0] /A << /S /URI /URI (https://example.org/) >>";
    let hidden = cut_with(&annot("Stamp", "/F 2 /AP << /N 7 0 R >>"));
    row("r12_hidden", &hidden, &[STOP], 1);
    row("r12_link", &cut_with(&annot("Link", uri)), &[STOP], 0);
    let linkp = cut_with(&annot("Link", &format!("/F 4 {uri}")));
    row("r12_linkp", &linkp, &[FLAT, STOP], 0);

    // 13. S1-162 D2 (c) (`s1162_cut`, `re_s1150_after`), one branch of the table of marks each:
    // after a flattened cut nothing later stops (`k_fm`); after a kept cut `/Rect null` stops
    // (`j_rectn`), an undefined kept `/F` and a widget `/Parent` do not (`j_fm`, `j_wm`); with no
    // cut the widget `/Parent` stops (`kc_wm`).
    let corner = "/Rect [160 0 200 40] /AP << /N 9 0 R >>";
    let stamp_fm = format!("/Subtype /Stamp /F 99 0 R {corner}");
    let widget_m = format!("/Subtype /Widget /Parent 99 0 R /F 4 {corner}");
    let stamp_rectn = "/Subtype /Stamp /Rect null /F 4 /AP << /N 9 0 R >>";
    row("k_fm", &after_mark(true, "Polygon", &stamp_fm), &[STOP], 0);
    row(
        "j_rectn",
        &after_mark(true, "Stamp", stamp_rectn),
        &[STOP],
        1,
    );
    row("j_fm", &after_mark(true, "Stamp", &stamp_fm), &[STOP], 0);
    row("j_wm", &after_mark(true, "Stamp", &widget_m), &[STOP], 0);
    row(
        "kc_wm",
        &after_mark(false, "Polygon", &widget_m),
        &[STOP],
        1,
    );

    // 14. S1-308 P2, D8 (`p2_flat`, `p2_cut`): a flattened `Link` with `/AP` whose `/Border` is a
    // number stops (`la_num`), but not after a cut of the page content (`cut_k_num`); `/AP` without
    // `/N` never stops (`ap_no_n`).
    let bad = "/F 4 /C [1 0 0] /Border 4";
    let la_num = annotated(
        &annot("Link", &format!("{bad} /AP << /N 6 0 R >>")),
        &form("", "0 g"),
    );
    row("la_num", &la_num, &[FLAT, STOP], 1);
    let cut_k_num = cut_with(&annot("Link", &format!("{bad} /AP << /N 7 0 R >>")));
    row("cut_k_num", &cut_k_num, &[FLAT, STOP], 0);
    let ap_no_n = annotated(
        &annot("Square", "/F 4 /AP << /D 6 0 R >>"),
        &form("", "0 g"),
    );
    row("ap_no_n", &ap_no_n, &[FLAT, STOP], 0);

    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A row of T3: the input name and bytes, the keys, the codes of `nullpage` and `txtwrite`.
type Row<'a> = (&'a str, &'a [u8], &'a [&'a str], Option<i32>, Option<i32>);

/// T3 of S1-139 (D4; measures `s1139_dev`, `s1139_cut`, `s1139_cut4`): `nullpage` and `txtwrite`
/// with the switch before the input stop where gs does, `txtwrite` with no file; without it every
/// row is 0. A kind on the page stops both; in a pattern cell only `txtwrite` (gs `nullpage` does
/// not stop there); an undefined `/Annots` item stops `txtwrite`, which reads annotations for the
/// check; a cut page stops with an annotation read, not without one or under
/// `-dShowAnnots=false`. Catches the check not run on a device or run without the switch, a
/// census reading annotations under `-dShowAnnots=false`, the pattern mark on `txtwrite` or
/// missing on `nullpage`, `txtwrite` blind to annotations, the cut decision lost at the device.
#[test]
fn nullpage_and_txtwrite_stop_where_gs_stops() {
    let d = dir("s1139-t3");
    let mut wrong = Vec::new();
    let page = one("/Resources << >>", "0.5 0.5 rg 0 g 10 10 20 20 re f", &[]);
    let pattern = one(
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 0 0 100 100 re f",
        &[&stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20",
            "0.5 0.5 rg 0 g 0 0 10 10 re f",
        )],
    );
    let item = one("/Resources << >> /Annots [9 0 R]", "0 g", &[]);
    let (p1, p6) = (cut_page(true), cut_page(false));
    // The input, the keys before the switch, the code of `nullpage` and `txtwrite` under it
    // (`None`: not a row of that device).
    let rows: [Row<'_>; 6] = [
        ("t3_page", &page, &[], Some(1), Some(1)),
        ("t3_pattern", &pattern, &[], Some(0), Some(1)),
        ("t3_item", &item, &[], None, Some(1)),
        ("t3_p6", &p6, &[], Some(0), Some(0)),
        ("t3_p1", &p1, &[], Some(1), Some(1)),
        ("t3_p1", &p1, &[HIDE], Some(0), Some(0)),
    ];
    for (name, bytes, keys, null, text) in rows {
        for (device, expected) in [("nullpage", null), ("txtwrite", text)] {
            let Some(expected) = expected else { continue };
            let with: Vec<&str> = keys.iter().copied().chain([STOP]).collect();
            let got = code(device, &d, name, bytes, &with);
            let without = code(device, &d, name, bytes, keys);
            if got != expected || without != 0 {
                wrong.push(format!(
                    "{name} {device} {keys:?}: {got} (expected {expected}), without {without}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A row of T4 of S1-145: the input name and bytes, the device, the keys, the exit code.
type DeviceRow<'a> = (&'a str, &'a [u8], &'a str, &'a [&'a str], i32);

/// T4 of S1-145 (D2, D4; measures `s1145_polyline`, `s1145_sites`). A print `PolyLine` without
/// `/AP` and `/Vertices` (`pl_nov_b0`) under the switch stops `nullpage`, `txtwrite` and the
/// flattening `pdfwrite`, not `pdfwrite` keeping it; flattened without the switch it writes. A
/// kind gs stops on in a text object of a print `Stamp` appearance, with a second `Stamp` after it
/// (`x_rg` page 5), stops no device: the appearance is cut, and `pdfwrite` writes the page whole.
/// Catches the flattening exemption of D4 lost, a census not stopping on the `PolyLine`, its stop
/// raised in a kept run or without the switch, and a device stopping on an appearance cut. T6 of
/// S1-179 (D2; measure `s1179_p1`, `v_pg_vodd`: `pw` 0, `pw_stop` 1): a print `Polygon` without
/// `/AP` and with an odd `/Vertices` flattened writes without the switch and stops with it.
/// Catches the `Polygon` note missing from the flattening exemption (flattening would refuse it
/// as a repair).
#[test]
fn polyline_and_appearance_cut_stop_where_gs_stops() {
    let d = dir("s1145-t4");
    let mut wrong = Vec::new();
    let polyline = one(
        "/Resources << >> /Annots [5 0 R]",
        "0.2 0 0 0 k 0 0 200 200 re f",
        &[&annot("PolyLine", "/F 4 /Border [0 0 0]")],
    );
    let stamp = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 200 200] /F 4 /AP << /N 7 0 R >> >>";
    let appearance = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /Font << /H 6 0 R >> >>",
        "0 0 0 1 k BT /H 20 Tf 20 100 Td (A) Tj 0.5 0.5 rg (B) Tj ET 0 1 0 0 k 150 60 30 30 re f",
    );
    let corner = "<< /Type /Annot /Subtype /Stamp /Rect [160 0 200 40] /F 4 /AP << /N 9 0 R >> >>";
    let cut = one(
        "/Resources << >> /Annots [5 0 R 8 0 R]",
        &format!("0 1 1 0 k 120 20 60 60 re f {BLUE}"),
        &[
            stamp,
            HELVETICA,
            &appearance,
            corner,
            &form("", "0 1 0 0 k 0 0 40 40 re f"),
        ],
    );
    let polygon = one(
        "/Resources << >> /Annots [5 0 R]",
        "0.2 0 0 0 k 0 0 200 200 re f",
        &[&annot(
            "Polygon",
            "/F 4 /Vertices [50 50 150 60 100] /C [1 0 0]",
        )],
    );
    // The input, the device, the keys, the code.
    let rows: [DeviceRow<'_>; 11] = [
        ("pl_nov_b0", &polyline, "nullpage", &[STOP], 1),
        ("pl_nov_b0", &polyline, "txtwrite", &[STOP], 1),
        ("pl_nov_b0", &polyline, "pdfwrite", &[STOP], 0),
        ("pl_nov_b0", &polyline, "pdfwrite", &[FLAT, STOP], 1),
        ("pl_nov_b0", &polyline, "pdfwrite", &[FLAT], 0),
        ("x_rg", &cut, "nullpage", &[STOP], 0),
        ("x_rg", &cut, "txtwrite", &[STOP], 0),
        ("x_rg", &cut, "pdfwrite", &[STOP], 0),
        ("x_rg", &cut, "pdfwrite", &[FLAT, STOP], 0),
        ("v_pg_vodd", &polygon, "pdfwrite", &[FLAT], 0),
        ("v_pg_vodd", &polygon, "pdfwrite", &[FLAT, STOP], 1),
    ];
    for (name, bytes, device, keys, expected) in rows {
        let got = code(device, &d, name, bytes, keys);
        if got != expected {
            wrong.push(format!(
                "{name} {device} {keys:?}: {got} (expected {expected})"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T3 of S1-149 (D2 (d); measure `s1149_bdc`, `b_arr`: `gpwstop` 1, `gnullstop` 0, `gpw` 0): a
/// `BDC` whose property list is an array stops `pdfwrite` alone under the switch, naming the
/// note; `nullpage` goes on; without the switch `pdfwrite` writes the content whole (principle 1).
/// Catches the mark read by the shared decision (`nullpage` stops) or not read by `pdfwrite`.
#[test]
fn bdc_with_an_array_property_stops_pdfwrite_alone() {
    let d = dir("s1149-t3");
    let content = format!("/P [/A 1] BDC {BLUE} EMC");
    let bytes = one("/Resources << >>", &content, &[]);
    let ran = run_device("pdfwrite", &d, "bdc", &bytes, &[STOP]);
    assert_eq!(ran.code, 1, "{}", ran.err);
    assert!(!ran.file);
    assert!(
        ran.err.contains("Error:")
            && ran
                .err
                .contains("BDC with a property list that is neither a name nor a dictionary"),
        "{}",
        ran.err
    );
    assert_eq!(code("nullpage", &d, "bdc", &bytes, &[STOP]), 0);
    let ran = run_device("pdfwrite", &d, "bdc", &bytes, &[]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = std::fs::read(d.join("bdc-pdfwrite-.out")).expect("the output");
    assert!(
        out.windows(content.len()).any(|w| w == content.as_bytes()),
        "the content is not written whole"
    );
}

/// A page of `j_` of `docs/tasks/S1-150/method/s1150_gen.py` (`after_case`, `top`): a page-sized
/// print annotation of `subtype` (object 5) whose appearance (object 6, with `/H` object 7) has
/// `0.5 0.5 rg` in a text object if `cut` (page 1; page 2 without it), then a corner one of
/// `subtype` (object 8) whose appearance (object 9) has `0.5 0.5 rg` at its top level; `keys` in
/// both annotations.
fn after_top(cut: bool, subtype: &str, keys: &str) -> Vec<u8> {
    let fault = if cut { "0.5 0.5 rg " } else { "" };
    let appearance = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /Font << /H 7 0 R >> >>",
        &format!(
            "0 0 0 1 k BT /H 20 Tf 20 100 Td (A) Tj {fault}(B) Tj ET 0 1 0 0 k 150 60 30 30 re f"
        ),
    );
    let page = format!(
        "<< /Type /Annot /Subtype /{subtype} /Rect [0 0 200 200] /F 4 {keys} /AP << /N 6 0 R >> >>"
    );
    let corner = format!(
        "<< /Type /Annot /Subtype /{subtype} /Rect [160 0 200 40] /F 4 {keys} /AP << /N 9 0 R >> >>"
    );
    let small = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
        "0 1 0 0 k 0 0 40 40 re f 0.5 0.5 rg",
    );
    one(
        "/Resources << >> /Annots [5 0 R 8 0 R]",
        &format!("0.2 0 0 0 k 0 0 200 200 re f 0 1 1 0 k 120 20 60 60 re f {BLUE}"),
        &[&page, &appearance, HELVETICA, &corner, &small],
    )
}

/// A page of `k_`, `kc_` of `docs/tasks/S1-162/method/s1162_gen.py` and `j_` of
/// `docs/tasks/S1-150/method/s1150_gen.py`: a page-sized print annotation of `first` (object 5)
/// whose appearance (object 6, with `/H` object 7) has `0.5 0.5 rg` in a text object if `cut`,
/// then the annotation with the keys `second` (object 8) and the corner appearance object 9.
fn after_mark(cut: bool, first: &str, second: &str) -> Vec<u8> {
    let fault = if cut { "0.5 0.5 rg " } else { "" };
    let appearance = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /Font << /H 7 0 R >> >>",
        &format!(
            "0 0 0 1 k BT /H 20 Tf 20 100 Td (A) Tj {fault}(B) Tj ET 0 1 0 0 k 150 60 30 30 re f"
        ),
    );
    let page =
        format!("<< /Type /Annot /Subtype /{first} /Rect [0 0 200 200] /F 4 /AP << /N 6 0 R >> >>");
    let small = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
        "0 1 0 0 k 0 0 40 40 re f",
    );
    one(
        "/Resources << >> /Annots [5 0 R 8 0 R]",
        &format!("0.2 0 0 0 k 0 0 200 200 re f {BLUE}"),
        &[
            &page,
            &appearance,
            HELVETICA,
            &format!("<< /Type /Annot {second} >>"),
            &small,
        ],
    )
}

/// T4 of S1-150 (D4; measure `s1150_after`, `top`: gs `pwflat` page 1 0, page 2 1; `pwstop` 0 on
/// both). Under `-dPreserveAnnots=false` a cut in the first flattened appearance ends the page's
/// check: the second appearance's top-level fault does not stop (page 1), and stops with no cut
/// (page 2). T5 of S1-162 (D2 (c); measure `s1162_cut`, `k_flat`: gs `pwstop` 0): so does it in
/// the keeping route, where a `Polygon` is flattened too (outside `GS_KEPT`). Catches the later
/// annotations checked after a cut, skipped without one, and checked after a cut in the keeping
/// route.
#[test]
fn flattened_appearance_cut_ends_the_page_check() {
    let d = dir("s1150-t4");
    let polygon = "/Vertices [0 0 1 1 2 0]";
    let rows: [DeviceRow<'_>; 3] = [
        (
            "j_top_p1",
            &after_top(true, "Stamp", ""),
            "pdfwrite",
            &[FLAT, STOP],
            0,
        ),
        (
            "j_top_p2",
            &after_top(false, "Stamp", ""),
            "pdfwrite",
            &[FLAT, STOP],
            1,
        ),
        (
            "j_top_polygon",
            &after_top(true, "Polygon", polygon),
            "pdfwrite",
            &[STOP],
            0,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, bytes, device, keys, expected) in rows {
        let got = code(device, &d, name, bytes, keys);
        if got != expected {
            wrong.push(format!(
                "{name} {device} {keys:?}: {got} (expected {expected})"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T6 of S1-162 (D3; measure `s1162_cut`, `n_polygon`: gs `pwstop` 0): without an annotation key
/// `pdfwrite` copies a print `Polygon` without `/AP`, and its `-dPDFSTOPONERROR` check does not
/// refuse it for the missing appearance: exit 0, the annotation in the output. With an annotation
/// key, which stamps it, the check answers its own appearance as the write draws it (S1-179 P2
/// D10; measure `s1179_p2_keyed`, `n_polygon`: gs `pdfwrite -dPreserveAnnots=true
/// -dPDFSTOPONERROR` exits 0 and writes the drawing): exit 0; one it does not draw (a text field
/// whose value is on its parent alone, S1-308 P1 D8) the check refuses
/// as before (S1-130 D4), as the write does. Catches the copy
/// refused on the plain route, a drawn own appearance refused on the keyed one, or the keyed
/// refusal dropped.
#[test]
fn plain_pdfwrite_check_keeps_what_it_copies() {
    let d = dir("s1162-t6");
    let polygon = one(
        "/Resources << >> /Annots [5 0 R]",
        "0 g",
        &[&annot(
            "Polygon",
            "/Vertices [50 50 150 60 100 150] /C [1 0 0] /F 4",
        )],
    );
    let plain = run_device("pdfwrite", &d, "n_polygon", &polygon, &[STOP]);
    let out = d.join(format!("n_polygon-pdfwrite-{STOP}.out"));
    let copied = std::fs::read(&out).ok().and_then(|bytes| {
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .ok()?;
        let page = doc.page(1)?.ok()?;
        let list = page.annotations().ok()?.value;
        Some(list.len() == 1 && list[0].subtype.as_bytes() == b"Polygon")
    });
    assert!(
        plain.code == 0 && copied == Some(true),
        "plain: {} {copied:?} {}",
        plain.code,
        plain.err
    );
    let keyed = run_device(
        "pdfwrite",
        &d,
        "n_polygon",
        &polygon,
        &["-dPreserveAnnots=true", STOP],
    );
    assert!(keyed.code == 0, "keyed: {} {}", keyed.code, keyed.err);
    let undrawn = one(
        "/Resources << >> /Annots [5 0 R]",
        "0 g",
        &[
            &annot("Widget", "/FT /Tx /Parent 6 0 R /MK << /BG [0 1 0] >> /F 4"),
            "<< /FT /Tx /T (f) /V (Abc) /Kids [5 0 R] >>",
        ],
    );
    let refused = run_device(
        "pdfwrite",
        &d,
        "n_widget_lost",
        &undrawn,
        &["-dPreserveAnnots=true", STOP],
    );
    assert!(
        refused.code == 1
            && refused.err.contains(
                "annotation /Widget has no appearance stream to flatten (ISO 32000-2 §12.5.2, Table 166)"
            ),
        "undrawn: {} {}",
        refused.code,
        refused.err
    );
}
