//! The builders are `ifpdf_cos::testing::broken::cases`; the gs column is the gs 10.08.0
//! measurement, the differences from it are listed in `DIFFERS` with a reason. The volume cases of
//! §1 are `volume_cases_read_like_gs`; determinism in different processes (R7, check (e)) is
//! `cases_are_deterministic_across_processes`.
//!
//!
//!
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::filter::Work;
use ifpdf_cos::testing::broken::{cases, dup_with_zero, inks};
use ifpdf_cos::testing::{steps, zlib, zlib_unfinished};
use ifpdf_cos::{
    Body, Bytes, Error, ErrorKind, ExternalFiles, File, Limits, ObjId, Object, Permit, Repair,
    RepairKind, SaveOptions, Store,
};

const X: &str = "pdf.repair_xref";
const D: &str = "pdf.repair_duplicate";
const T: &str = "pdf.repair_trailer";
const CAT: &str = "pdf.repair_catalog";
const CH: &str = "pdf.repair_catalog_choice";
const E19: &str = "pdf.repair_xref_entry";
const SZ: &str = "pdf.repair_size";
const SK: &str = "pdf.repair_stream_keyword";
const G: &str = "pdf.repair_generation";
const L: &str = "pdf.repair_length";
const TR: &str = "pdf.repair_truncated";
const EO: &str = "pdf.repair_endobj";
const BO: &str = "pdf.repair_body";
const A32: &str = "pdf.repair_adler32";
/// The end of a text that names a missing kind outside the `-dPDFSTOPONERROR` set.
///
const HINT: &str = "; the command line reads it with --repair and without -dPDFSTOPONERROR, and \
                    -sDEVICE=pdfwrite can then write a repaired copy: ifpdf --repair \
                    -sDEVICE=pdfwrite -o <copy.pdf> <file>";
/// The same for a kind of the `-dPDFSTOPONERROR` set (`objstm`).
const HINT_STOP: &str = "; the command line reads it with --repair, and -sDEVICE=pdfwrite can \
                         then write a repaired copy: ifpdf --repair -sDEVICE=pdfwrite -o \
                         <copy.pdf> <file>";

/// Two pages of the reference file.
const P: &[&str] = &["C+Y", "M"];
const PK: &[&str] = &["C+Y", "K"];
const K1: &[&str] = &["K"];
const NONE: &[&str] = &[];
/// Invalid adler32 under `off()`: the data is decompressed in full, decompression is an error; with
/// the kind `adler32` it is read.
const BADSUM: &[&str] = &["C+Y (ошибка распаковки)", "M"];

fn open(bytes: &[u8], repair: Repair) -> Result<File, Error> {
    File::open_with(Bytes::from(bytes.to_vec()), &Limits::default(), repair)
}

fn repair_codes(file: &File) -> BTreeSet<&'static str> {
    file.warnings()
        .iter()
        .map(|warning| warning.code)
        .filter(|code| code.starts_with("pdf.repair_"))
        .collect()
}

/// The `gs()` expectation: the root, the `pdf.repair_*` codes of opening, the page colourants;
/// `None` — a refusal.
type Gs = Option<(u32, &'static [&'static str], &'static [&'static str])>;
/// A case: the name; the `off()` colourants (`None` — a refusal); the `gs()` expectation; the gs
/// 10.08.0 pages.
type Row = (
    &'static str,
    Option<&'static [&'static str]>,
    Gs,
    &'static [&'static str],
);

fn read(root: u32, codes: &'static [&'static str], pages: &'static [&'static str]) -> Gs {
    Some((root, codes, pages))
}

#[allow(clippy::too_many_lines)]
fn table() -> Vec<Row> {
    let tree: &[&str] = &["нет /Pages"];
    vec![
        // §1
        ("ok", Some(P), read(1, &[], P), P),
        ("head_junk_rel", Some(P), read(1, &[], P), P),
        ("head_junk_rel_20", Some(P), read(1, &[], P), P),
        ("head_junk_abs", Some(P), read(1, &[], P), P),
        ("head_junk_2k_abs", None, None, NONE),
        ("head_missing", None, None, NONE),
        ("no_startxref", None, read(1, &[X], P), P),
        ("startxref_mid", None, read(1, &[X], P), P),
        ("startxref_beyond", None, read(1, &[X], P), P),
        ("cut_after_objs", None, read(1, &[X, CAT], P), P),
        (
            "cut_mid_obj6",
            None,
            read(1, &[X, CAT, TR], &["C+Y", "пусто"]),
            &["C+Y", "пусто"],
        ),
        (
            "cut_mid_obj4",
            None,
            read(1, &[X, CAT], &["no object", "нечитаемо"]),
            &["пусто"],
        ),
        (
            "cut_mid_obj3",
            None,
            read(1, &[X, CAT], &["нечитаемо", "no object"]),
            NONE,
        ),
        ("concat_two", None, read(1, &[X, D], K1), K1),
        ("eof_twice_junk", Some(P), read(1, &[], P), P),
        ("xref_shift_all", None, read(1, &[X], P), P),
        ("xref_one_bad", None, read(1, &[X], P), P),
        ("xref_swap", None, read(1, &[X], P), P),
        ("xref_entry19", None, read(1, &[E19], P), P),
        ("xref_count_more", None, read(1, &[X], P), P),
        ("xref_obj0_n", None, read(1, &[E19], P), P),
        (
            "xref_zero_off",
            Some(&["C+Y", "ошибка"]),
            read(1, &[], P),
            P,
        ),
        ("size_small", None, read(1, &[SZ], &["C+Y", "no object"]), P),
        ("size_large", Some(P), read(1, &[], P), P),
        ("no_trailer_dict", None, read(1, &[X, CAT], P), P),
        ("trailer_no_root", None, None, NONE),
        ("trailer_no_root_shift", None, None, NONE),
        ("root_not_catalog", Some(tree), read(1, &[X, CAT], P), P),
        ("root_missing_obj", None, None, NONE),
        ("inc_ok", Some(PK), read(1, &[], PK), PK),
        // The newest section is kept, only the numbers it does not list are scanned.
        ("inc_prev_bad", None, read(1, &[X], PK), PK),
        ("inc_prev_missing", None, read(1, &[X, D], PK), PK),
        ("inc_upd_bad", None, read(1, &[X, D], PK), PK),
        ("inc_base_shift", None, read(1, &[X, D], PK), PK),
        ("dup_broken", None, read(1, &[X, D], PK), PK),
        ("dup_ok_xref", Some(P), read(1, &[], P), P),
        ("len_short", None, read(1, &[L], P), P),
        ("len_long", None, read(1, &[L], P), P),
        ("len_beyond_eof", None, read(1, &[L], P), P),
        ("len_missing", None, read(1, &[L], P), P),
        ("len_ref_missing", None, read(1, &[L], P), &["пусто", "M"]),
        ("len_ref_ok", Some(P), read(1, &[], P), P),
        ("no_endstream", None, read(1, &[L], P), P),
        (
            "no_endstream_endobj",
            None,
            read(1, &[X, L], &["C+Y+M", "no object"]),
            &["M", "пусто"],
        ),
        ("no_endobj_dict", None, read(1, &[X, EO], P), P),
        ("stream_cr", None, read(1, &[SK], P), P),
        ("flate_badsum", Some(BADSUM), read(1, &[], P), P),
        (
            "flate_trunc",
            Some(&["C", "M"]),
            read(1, &[], &["C", "M"]),
            &["C", "M"],
        ),
        (
            "obj_glued",
            None,
            read(1, &[X], &["no object", "M"]),
            &["пусто", "M"],
        ),
        ("gen_mismatch", None, read(1, &[G], P), P),
        (
            "ref_missing_contents",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            &["C+Y", "пусто"],
        ),
        (
            "ref_body_noentry",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            PK,
        ),
        (
            "unterm_string",
            None,
            read(1, &[BO], &["C+Y", "нечитаемо"]),
            &["C+Y"],
        ),
        ("xs_ok", Some(P), read(1, &[], P), P),
        ("xs_bad_flate", None, read(1, &[X], P), P),
        ("xs_startxref_bad", None, None, NONE),
        ("objstm_bad_n", None, None, NONE),
        ("objstm_bad_first", None, None, NONE),
        ("objstm_bad_flate", None, None, NONE),
        ("objstm_bad_offset", None, None, NONE),
        (
            "kids_cycle",
            Some(&["C+Y", "нет /Contents", "M"]),
            read(1, &[], &["C+Y", "нет /Contents", "M"]),
            NONE,
        ),
        ("count_more", Some(P), read(1, &[], P), P),
        ("count_less", Some(P), read(1, &[], P), P),
        ("page_no_type", Some(P), read(1, &[], P), &["C+Y"]),
        (
            "kids_missing_ref",
            Some(&["C+Y", "no object", "M"]),
            read(1, &[], &["C+Y", "no object", "M"]),
            &["C+Y"],
        ),
        ("parent_wrong", Some(P), read(1, &[], P), P),
        ("catalog_no_pages", Some(tree), read(1, &[], tree), NONE),
        ("catalog_no_pages_shift", None, read(1, &[X], tree), NONE),
        ("cut_cat_notype", None, None, NONE),
        ("root_page_cat_notype", Some(tree), None, NONE),
        ("two_trailers_shift", None, read(7, &[X, T], K1), K1),
        ("two_catalogs_cut", None, read(7, &[X, CH], K1), K1),
        ("xs_cut_after_objs", None, None, NONE),
        (
            "no_endstream_endobj_last",
            None,
            read(1, &[X, CAT, TR], &["пусто", "M"]),
            &["пусто", "M"],
        ),
        ("len_short_noeol", None, read(1, &[L], P), P),
        ("endstream_in_data", Some(P), read(1, &[], P), P),
        (
            "endstream_in_data_badlen",
            None,
            read(1, &[L, EO], &["C", "M"]),
            &["C", "M"],
        ),
        // §5
        ("emb_ok", Some(P), read(1, &[], P), P),
        ("emb_shift", None, read(1, &[X], P), P),
        ("emb2_shift", None, read(1, &[X], P), P),
        ("emb_hdr_cut", None, read(1, &[X, CAT], P), P),
        ("emb_hdr_shift", None, read(1, &[X], P), P),
        ("emb_trailer_cut", None, read(8, &[X, CH], K1), K1),
        ("len_ok_noshift", Some(P), read(1, &[], P), P),
        ("len5_shift", None, read(1, &[X, L], P), P),
        ("nolen_shift", None, read(1, &[X, L], P), P),
        ("instr_shift", None, read(1, &[X], P), P),
        ("str4_shift", None, read(1, &[X], P), P),
        ("cmt4_shift", None, read(1, &[X], P), P),
        (
            "dup4_shift",
            None,
            read(1, &[X, D], &["C+Y", "C+Y"]),
            &["C+Y", "C+Y"],
        ),
        ("inline_shift", None, read(1, &[X], P), P),
        ("unterm_then_dup6_shift", None, read(1, &[X, CAT], P), P),
        ("closed_then_dup6_shift", None, read(1, &[X, D], PK), PK),
        ("Tc_trailer_in_stream_cut", None, read(8, &[X, CH], K1), K1),
        ("Td_catalog_in_stream_cut", None, read(1, &[X, CAT], P), P),
        (
            "Td_ctrl_catalog_direct_cut",
            None,
            read(8, &[X, CH], K1),
            K1,
        ),
        (
            "Te_cat_after_inner_endstream_goodlen",
            None,
            read(1, &[X, CAT], P),
            P,
        ),
        (
            "Tf_cat_after_inner_endstream_badlen",
            None,
            read(1, &[X, CAT, EO], P),
            P,
        ),
        (
            "Tg_obj6_after_inner_endstream_goodlen_shift",
            None,
            read(1, &[X], P),
            P,
        ),
        ("V1_endobj_in_data_goodlen", None, read(1, &[X, CAT], P), P),
        ("V2_es_eo_in_data_goodlen", None, read(8, &[X, CH], K1), K1),
        ("V3_es_eo_in_data_len2", None, read(8, &[X, CH], K1), K1),
        (
            "V4_ctrl_direct_after_stream",
            None,
            read(8, &[X, CH], K1),
            K1,
        ),
        ("lin_ok", Some(P), read(1, &[], P), P),
        ("lin_shift", None, read(1, &[X], P), P),
        ("lin_badstartxref", None, read(1, &[X], P), P),
        ("lin_last_noroot_shift", None, read(1, &[X], P), P),
        ("lin_last_root_shift", None, read(1, &[X], P), P),
        ("Ta_lin_shift_extra_cat", None, read(1, &[X], P), P),
        ("Tb_plain_shift_lastnoroot", None, read(1, &[X], P), P),
        (
            "Tb2_plain_shift_lastnoroot_extra_cat",
            None,
            read(1, &[X], P),
            P,
        ),
        ("Tb_ctrl_noshift", Some(P), read(1, &[], P), P),
        (
            "Ti_three_trailers_last_noroot",
            None,
            read(8, &[X, T], K1),
            K1,
        ),
        ("three_last_noroot", None, read(7, &[X, T], K1), K1),
        ("inc_cut_size", None, read(1, &[X, D], PK), PK),
        ("Th_cat8_first_in_file_cut", None, read(8, &[X, CH], K1), K1),
        (
            "three_catalogs_cut",
            None,
            read(12, &[X, CH], &["C"]),
            &["C"],
        ),
        (
            "cut_eof_after_first_piece",
            None,
            read(1, &[X, CAT, TR], &["C+Y", "пусто"]),
            &["C+Y", "пусто"],
        ),
        (
            "cut_eof_flate_mid",
            None,
            read(1, &[X, CAT, TR], &["C+Y", "пусто"]),
            &["C+Y", "пусто"],
        ),
        ("noend_then_catalog_cut", None, None, NONE),
        ("len_ref_wrong", None, read(1, &[L], P), P),
        ("dup_ok_xref_lenbad", None, read(1, &[L], P), P),
        ("no_endobj_stream", None, read(1, &[EO], P), P),
        ("no_endobj_dict_ok", None, read(1, &[EO], P), P),
        ("gen_entry1_body0", None, read(1, &[G], P), P),
        (
            "gen_entry1_body1",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            P,
        ),
        ("dupok_zero5", Some(&["ошибка", "M"]), read(1, &[], P), PK),
        (
            "dupok_zero3",
            Some(&["нечитаемо", "M"]),
            read(1, &[], P),
            PK,
        ),
        (
            "xref_zero_nobody",
            Some(&["C+Y", "ошибка"]),
            read(1, &[], &["C+Y", "ошибка"]),
            &["C+Y", "пусто"],
        ),
        ("xref_zero_unref", Some(P), read(1, &[], P), P),
        ("head_win_1018", Some(P), read(1, &[], P), P),
        ("head_win_1019", Some(P), read(1, &[], P), NONE),
        ("head_win_1024", None, None, NONE),
        ("head_win_1025", None, None, NONE),
        ("head_tok_1025", None, None, NONE),
        // A stream without `endstream` with a readable table (T9)
        ("tt_mid_endobj_nolen", None, read(1, &[TR], P), P),
        (
            "tt_mid_noendobj_nolen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["M+K", "M"],
        ),
        ("tt_mid_endobj_badlen", None, read(1, &[TR], P), P),
        (
            "tt_mid_noendobj_badlen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["M+K", "M"],
        ),
        ("tt_mid_endobj_lenok", None, read(1, &[L], P), P),
        (
            "tt_mid_noendobj_lenok",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["M+K", "M"],
        ),
        ("tt_last_endobj_nolen", None, read(1, &[TR], P), P),
        (
            "tt_last_noendobj_nolen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        ("tt_last_endobj_badlen", None, read(1, &[TR], P), P),
        (
            "tt_last_noendobj_badlen",
            None,
            read(1, &[TR], &["пусто", "M"]),
            &["пусто", "M"],
        ),
        ("tt_last_endobj_lenok", None, read(1, &[L], P), P),
        (
            "tt_last_noendobj_lenok",
            None,
            read(1, &[TR], &["пусто", "M"]),
            &["пусто", "M"],
        ),
        ("tt_midns_endobj_nolen", None, read(1, &[TR], P), P),
        (
            "tt_midns_noendobj_nolen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        ("tt_midns_endobj_badlen", None, read(1, &[TR], P), P),
        (
            "tt_midns_noendobj_badlen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        ("tt_midns_endobj_lenok", None, read(1, &[L], P), P),
        (
            "tt_midns_noendobj_lenok",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        //
        (
            "xs_size_beyond",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            P,
        ),
        // Measured as `fl_xref` and `fl_objstm`.
        ("xs_flate_badsum", None, read(1, &[A32], P), P),
        ("objstm_flate_badsum", None, read(1, &[A32], P), P),
    ]
}

/// The cases where the `gs()` expectation is not the gs pages, and the reason.
///
const DIFFERS: &[(&str, &str)] = &[
    (
        "cut_mid_obj4",
        "page 1 is the same (empty); body 4 is unreadable (R3, 'Index', item 2), the tree is P2 (refusal)",
    ),
    (
        "cut_mid_obj3",
        "(b): opens at file level, body 3 is unreadable; refusal — P2",
    ),
    ("size_small", "Т3: номер больше /Size отсутствует"),
    (
        "len_ref_missing",
        "В-0.1: /Length на отсутствующий — граница по endstream",
    ),
    (
        "no_endstream_endobj",
        "own category 'C+Y…M': the same data, in gs M paints over C and Y",
    ),
    (
        "ref_body_noentry",
        "a body of a number at /Size with no entry is not an object, the reference reads null (ISO 32000-2, 7.3.10; `pdf.by_standard` at open); gs rebuilds the table and reads the body",
    ),
    (
        "unterm_string",
        "page 2 is an unreadable body at a correct entry (`body`), a page error; gs measured one page",
    ),
    ("kids_cycle", "(b): the tree validates the model (R9, P2)"),
    ("page_no_type", "R9: the tree validates the model (P2)"),
    ("kids_missing_ref", "R9: the tree validates the model (P2)"),
    (
        "catalog_no_pages",
        "(b): the tree validates the model (R9, P2)",
    ),
    (
        "catalog_no_pages_shift",
        "(b): the tree validates the model (R9, P2)",
    ),
    (
        "gen_entry1_body1",
        "standard: a reference with a foreign generation — null (§7.3.10)",
    ),
    (
        "dupok_zero5",
        "T8: offset 0 — pointwise, page 2 by the table",
    ),
    (
        "dupok_zero3",
        "T8: offset 0 — pointwise, page 2 by the table",
    ),
    ("xref_zero_nobody", "T8: no body — a read error"),
    (
        "xs_size_beyond",
        "Table 15, Table 17: above /Size is missing; gs reads it",
    ),
    ("head_win_1019", "T4: own header window of 1 024"),
    (
        "tt_mid_noendobj_nolen",
        "T9: the body does not extend past the next table offset",
    ),
    (
        "tt_mid_noendobj_badlen",
        "T9: the body does not extend past the next table offset",
    ),
    (
        "tt_mid_noendobj_lenok",
        "T9: the body does not extend past the next table offset",
    ),
];

/// Pages for comparison with gs: `/Contents` to a missing object — an empty page.
fn like_gs(pages: &[&str]) -> Vec<String> {
    pages
        .iter()
        .map(|page| {
            String::from(if *page == "no object" {
                "пусто"
            } else {
                page
            })
        })
        .collect()
}

fn strings(pages: &[&str]) -> Vec<String> {
    pages.iter().map(|page| String::from(*page)).collect()
}

/// Step 8, checks (a), (a′), (b), (v): each case under `off()`, `gs()` and `gs()` without the
/// 'Choice' kinds gives the table's expectation; the `gs()` expectation is the gs pages, except
/// `DIFFERS`.
#[test]
fn cases_read_like_gs() {
    let built = cases::all()
        .into_iter()
        .chain(cases::size_adler32())
        .collect::<BTreeMap<_, _>>();
    let rows = table();
    assert_eq!(built.len(), rows.len(), "cases and table rows");
    assert_eq!(rows.len(), 80 - 3 + 58 + 18 + 3);
    let differs = DIFFERS.iter().copied().collect::<BTreeMap<_, _>>();
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()));
    let mut wrong = Vec::new();
    for (name, off, gs, measured) in rows {
        let Some(bytes) = built.get(name) else {
            wrong.push(format!("{name}: no builder"));
            continue;
        };
        // off()
        let got = open(bytes, Repair::off()).map(|file| {
            assert!(!file.repaired(), "{name}: off() fixed");
            inks(&file)
        });
        match (&got, off) {
            (Err(error), None) if error.kind == ErrorKind::Malformed => {}
            (Ok(pages), Some(want)) if *pages == strings(want) => {}
            _ => wrong.push(format!("{name}: off() — {got:?}, ждали {off:?}")),
        }
        // gs()
        let opened = open(bytes, Repair::gs());
        let got = opened
            .as_ref()
            .map(|file| (file.root().num, repair_codes(file), inks(file)))
            .map_err(|error| error.kind);
        let want = gs.map(|(root, codes, pages)| {
            (
                root,
                codes.iter().copied().collect::<BTreeSet<_>>(),
                strings(pages),
            )
        });
        match (&got, &want) {
            (Err(ErrorKind::Malformed), None) => {}
            (Ok(got), Some(want)) if got == want => {}
            _ => wrong.push(format!("{name}: gs() — {got:?}, ждали {want:?}")),
        }
        if let (Ok(file), Some((_, codes, _))) = (&opened, gs) {
            assert_eq!(file.repaired(), !codes.is_empty(), "{name}: repaired()");
        }
        // The default set: a 'Choice' kind is needed — a refusal with its name; `body` or `objstm`
        // — the refusal of off(); otherwise the same.
        let needs = gs
            .into_iter()
            .flat_map(|(_, codes, _)| codes.iter())
            .find_map(|code| {
                Repair::gs()
                    .kinds()
                    .find(|kind| !kind.by_default() && kind.code() == *code)
            });
        let safe = open(bytes, no_choice);
        let refusal = |error: &Error, kind: RepairKind| {
            if kind.choice() {
                error.message.contains(kind.name())
            } else {
                open(bytes, Repair::off()).err().as_ref() == Some(error)
            }
        };
        match (needs, &safe) {
            (Some(kind), Err(error)) if refusal(error, kind) => {}
            (None, Ok(file)) => {
                let same = Some((file.root().num, repair_codes(file), inks(file))) == want;
                if !same {
                    wrong.push(format!("{name}: without 'Choice' — not the same as gs()"));
                }
            }
            (None, Err(_)) if want.is_none() => {}
            _ => wrong.push(format!(
                "{name}: without 'Choice' — {:?}, needs kind {needs:?}",
                safe.as_ref().map(|_| ()).map_err(|error| &error.message)
            )),
        }
        // The gs measurement: the same, except the listed differences.
        let ours = gs.map_or_else(Vec::new, |(_, _, pages)| like_gs(pages));
        let same = ours == strings(measured);
        if same == differs.contains_key(name) {
            wrong.push(format!(
                "{name}: expected {ours:?}, gs {measured:?}, in DIFFERS: {}",
                differs.contains_key(name)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} divergences:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // Above `/Size` of an xref stream: missing with the note of Table 15, not a repair.
    let file = open(&built["xs_size_beyond"], Repair::gs()).unwrap();
    assert!(
        file.warnings()
            .iter()
            .any(|warning| warning.code == "pdf.size"),
        "xs_size_beyond: {:?}",
        file.warnings()
    );
    // A wrong adler32 of page content is read lazily: no open code, a repair warning once read.
    let file = open(&built["flate_badsum"], Repair::gs()).unwrap();
    inks(&file);
    assert!(
        file.repair_warnings()
            .iter()
            .any(|warning| warning.code == A32),
        "flate_badsum: {:?}",
        file.repair_warnings()
    );
}

/// A hang guard for the volume cases: not a measurement but a 'not quadratic' bound — a linear open
/// in debug takes seconds, quadratic work on 100,000 bodies takes many minutes. The ratio of time
/// to size is checked by `rebuild_bombs_are_linear` (`tests/repair.rs`).
const VOLUME_GUARD: std::time::Duration = std::time::Duration::from_secs(120);

/// Step 8, volume cases of §1: `big_noxref_200k` and `many_dup_100k` are read by rebuild, as gs
/// does (C+Y · M), equal bodies of one number — without `pdf.repair_duplicate` (R3), not a hang and
/// not a panic. `off()` — the refusal 'no startxref' in both.
#[test]
fn volume_cases_read_like_gs() {
    type Volume = (&'static str, Vec<u8>, Result<Gs, ErrorKind>);
    let rows: Vec<Volume> = vec![
        (
            "big_noxref_200k",
            cases::big_noxref(200_000),
            Ok(read(1, &[X, CAT], P)),
        ),
        (
            "many_dup_100k",
            cases::many_dup(100_000),
            Ok(read(1, &[X, CAT], P)),
        ),
    ];
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()));
    for (name, bytes, want) in rows {
        let off = open(&bytes, Repair::off()).map(|_| ());
        assert_eq!(
            off.map_err(|error| error.kind),
            Err(ErrorKind::Malformed),
            "{name}: off()"
        );
        let want = want.map(|gs| {
            gs.map(|(root, codes, pages)| {
                (
                    root,
                    codes.iter().copied().collect::<BTreeSet<_>>(),
                    strings(pages),
                )
            })
        });
        for (set, repair) in [("gs()", Repair::gs()), ("without 'Choice'", no_choice)] {
            let start = std::time::Instant::now();
            let got = open(&bytes, repair)
                .map(|file| Some((file.root().num, repair_codes(&file), inks(&file))))
                .map_err(|error| error.kind);
            let spent = start.elapsed();
            assert_eq!(got, want, "{name}: {set}");
            assert!(spent < VOLUME_GUARD, "{name}: {set} — {spent:?}");
        }
    }
}

/// The name of the environment variable of the 'child' mode and the label of its lines in the
/// output.
const CHILD: &str = "S161_DETERMINISM_CHILD";
const MARK: &str = "S161DET";

/// The result of reading a case in one line: the index, the page colourants, the unreadable bodies,
/// the warnings (after reading the pages) — or an open error.
fn digest(bytes: &[u8], repair: Repair) -> String {
    use sha2::{Digest, Sha256};
    let text = match open(bytes, repair) {
        Err(error) => format!("{error:?}"),
        Ok(file) => {
            let pages = inks(&file);
            format!(
                "{:?} {:?} {pages:?} {:?} {:?} {:?}",
                file.index(),
                file.root(),
                file.unreadable().collect::<Vec<_>>(),
                file.repaired(),
                file.warnings(),
            )
        }
    };
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The SHA-256 of the bytes of the full write of a file opened with `gs()`, or the kind and text of
/// the refusal (P2, check (g)).
fn saved(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let file = match open(bytes, Repair::gs()) {
        Ok(file) => file,
        Err(error) => return format!("open {:?} {}", error.kind, error.message),
    };
    match Store::from_file(file).save(&SaveOptions::default()) {
        Ok(saved) => Sha256::digest(&saved.bytes[..])
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        Err(error) => format!("save {:?} {}", error.kind, error.message),
    }
}

/// Check (e), R7: the test runs itself twice in the 'child' mode; the child prints a line per case
/// and set (`off()`, `gs()`) — the SHA-256 of the index, colourants, unreadable bodies and
/// warnings; the parent compares the lines of the children. `HashMap` has a different seed in
/// different processes: a dependence of the order on the hash gives different lines. The cases are
/// all from (a), (a′), `tt_*` and the volume ones. The SHA of the saved bytes is P2 (the write of
/// the repaired file is there).
///
const EXTRA: usize = 9;

#[test]
fn cases_are_deterministic_across_processes() {
    if std::env::var_os(CHILD).is_some() {
        let mut built = cases::all();
        built.push(("big_noxref_50k", cases::big_noxref(50_000)));
        built.push(("big_noxref_200k", cases::big_noxref(200_000)));
        built.push(("many_dup_100k", cases::many_dup(100_000)));
        // The builders of the new kinds (U2, U5, U6); `EXTRA` counts them.
        built.push(("exp_bbox", cases::exp_bbox()));
        built.push(("body_gt", cases::body_gt()));
        built.push(("body_unterm", cases::body_unterm()));
        for (name, objstm, xref) in [
            ("objstm_xxx", "XXXDecode", "FlateDecode"),
            ("objstm_lzw", "LZWDecode", "FlateDecode"),
            ("xrefstm_xxx", "FlateDecode", "XXXDecode"),
            ("xrefstm_lzw", "FlateDecode", "LZWDecode"),
            ("both_xxx", "XXXDecode", "XXXDecode"),
        ] {
            built.push((name, cases::objstm_filter(objstm, xref)));
        }
        // The lost set of a broken `/ObjStm` must not depend on the hash order.
        built.push(("os_brk_mid", cases::os_brk_mid()));
        for (name, bytes) in built {
            for (set, repair) in [("off", Repair::off()), ("gs", Repair::gs())] {
                println!("{MARK}\t{name}\t{set}\t{}", digest(&bytes, repair));
            }
        }
        // P2: the saved bytes of the repaired file — the cases (a) under `gs()`.
        for (name, bytes) in cases::all() {
            println!("{MARK}\t{name}\tsave\t{}", saved(&bytes));
        }
        return;
    }
    let exe = std::env::current_exe().expect("test path");
    let child = || {
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "cases_are_deterministic_across_processes",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .expect("launching the child process");
        assert!(output.status.success(), "child: {:?}", output.status);
        String::from_utf8_lossy(&output.stdout)
            .lines()
            // the first line follows the harness's 'test name ... ' without a line break
            .filter_map(|line| line.find(MARK).map(|at| String::from(&line[at..])))
            .collect::<Vec<_>>()
    };
    let (first, second) = (child(), child());
    assert_eq!(
        first.len(),
        (cases::all().len() + 3 + EXTRA) * 2 + cases::all().len(),
        "child lines"
    );
    let differ = first
        .iter()
        .zip(&second)
        .filter(|(a, b)| a != b)
        .map(|(a, b)| format!("{a}\n{b}"))
        .collect::<Vec<_>>();
    assert_eq!(first.len(), second.len());
    assert!(
        differ.is_empty(),
        "{} lines differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

// The reading shapes of `s1159_gen.py`.

const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &[u8] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
const PAGE: &[u8] =
    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> /Contents 4 0 R >>";
const SQUARE: &[u8] = b"0 0 0 1 k 10 10 20 20 re f";

/// A classic file of the bodies `objs` (in this order) with a table of the right offsets.
fn classic_file(objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (num, body) in objs {
        offsets.insert(*num, out.len());
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let size = offsets.keys().max().map_or(1, |max| max + 1);
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for num in 1..size {
        let row = offsets.get(&num).map_or_else(
            || "0000000000 00001 f \n".to_string(),
            |offset| format!("{offset:010} 00000 n \n"),
        );
        out.extend_from_slice(row.as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// A stream body with the dictionary entries `entries`.
fn stream_body(entries: &[u8], data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} ", data.len()).as_bytes(),
        entries,
        b" >>\nstream\n",
        data,
        b"\nendstream",
    ]
    .concat()
}

/// `objstm_file` of `s1159_gen.py`: `direct` bodies, `members` in the `/ObjStm` `osnum` encoded by
/// `encode` (entries, data), an xref stream with `/W [1 4 2]`.
fn objstm_file(
    direct: &[(u32, Vec<u8>)],
    members: &[(u32, Vec<u8>)],
    osnum: u32,
    encode: impl Fn(&[u8]) -> (Vec<u8>, Vec<u8>),
) -> Vec<u8> {
    let (mut pairs, mut data) = (Vec::new(), Vec::new());
    for (num, body) in members {
        pairs.extend_from_slice(format!("{num} {} ", data.len()).as_bytes());
        data.extend_from_slice(body);
        data.push(b' ');
    }
    let first = pairs.len();
    let (entries, encoded) = encode(&[pairs, data].concat());
    let mut objs: BTreeMap<u32, Vec<u8>> = direct.iter().cloned().collect();
    let head = format!("/Type /ObjStm /N {} /First {first} ", members.len());
    objs.insert(
        osnum,
        stream_body(&[head.as_bytes(), &entries].concat(), &encoded),
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (num, body) in &objs {
        offsets.insert(*num, out.len());
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xnum = objs
        .keys()
        .chain(members.iter().map(|(num, _)| num))
        .max()
        .map_or(1, |max| max + 1);
    let mut rows = Vec::new();
    for num in 0..=xnum {
        let index = members.iter().position(|(member, _)| *member == num);
        let (kind, field, slot): (u8, usize, u16) = match (offsets.get(&num), index) {
            (Some(offset), _) => (1, *offset, 0),
            (None, Some(index)) => (2, osnum as usize, index as u16),
            _ if num == xnum => (1, out.len(), 0),
            _ => (0, 0, if num == 0 { 0xffff } else { 1 }),
        };
        rows.push(kind);
        rows.extend_from_slice(&(field as u32).to_be_bytes());
        rows.extend_from_slice(&slot.to_be_bytes());
    }
    let xref = out.len();
    let dict = format!("/Type /XRef /Size {} /W [1 4 2] /Root 1 0 R", xnum + 1);
    out.extend_from_slice(format!("{xnum} 0 obj\n").as_bytes());
    out.extend_from_slice(&stream_body(dict.as_bytes(), &rows));
    out.extend_from_slice(format!("\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// `png_up` of `s1159_gen.py`: PNG Up rows of `columns` bytes, the data padded with spaces.
fn png_up(data: &[u8], columns: usize) -> Vec<u8> {
    let mut data = data.to_vec();
    data.resize(data.len().div_ceil(columns) * columns, b' ');
    let mut previous = vec![0u8; columns];
    let mut out = Vec::new();
    for row in data.chunks(columns) {
        out.push(2);
        out.extend(row.iter().zip(&previous).map(|(a, b)| a.wrapping_sub(*b)));
        previous = row.to_vec();
    }
    out
}

/// The data of stream `num` decoded, with the decoding warnings.
fn decoded(file: &File, num: u32) -> Result<(Vec<u8>, Vec<ifpdf_cos::Warning>), Error> {
    let parsed = file
        .get(ObjId::new(num, 0))?
        .expect("the object is present");
    let Body::Stream(stream) = &parsed.body else {
        panic!("object {num} is not a stream");
    };
    let mut out = Vec::new();
    let decoded = file.decode(stream, 1 << 20, &mut Work::new(usize::MAX), |block| {
        out.extend_from_slice(block);
    })?;
    Ok((out, decoded.warnings))
}

fn codes(warnings: &[ifpdf_cos::Warning], code: &str) -> usize {
    warnings
        .iter()
        .filter(|warning| warning.code == code)
        .count()
}

/// A page whose content stream has the dictionary entries `entries` over `data`.
fn content_file(entries: &[u8], data: &[u8]) -> Vec<u8> {
    classic_file(&[
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (3, PAGE.to_vec()),
        (4, stream_body(entries, data)),
    ])
}

/// `/Crypt` first, naming `/Identity` or no `/Name`, is dropped with its
/// `/DecodeParms` item (ISO 32000-2, 7.4.10, Table 26); a late or a named one refuses.
#[test]
fn crypt_identity_reads_by_the_standard() {
    let rows = png_up(SQUARE, 4);
    let identity: [(&[u8], Vec<u8>); 3] = [
        (
            b"/Filter /Crypt /DecodeParms << /Name /Identity >>",
            SQUARE.to_vec(),
        ),
        (b"/Filter /Crypt", SQUARE.to_vec()),
        (
            b"/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /Identity >> \
              << /Predictor 12 /Columns 4 >>]",
            zlib(&rows),
        ),
    ];
    for (entries, data) in identity {
        let file = open(&content_file(entries, &data), Repair::off()).unwrap();
        let (out, warnings) = decoded(&file, 4).unwrap();
        let shown = String::from_utf8_lossy(entries);
        // The square, padded by the predictor rows to whole rows of 4.
        assert_eq!(&out[..SQUARE.len()], SQUARE, "{shown}");
        assert_eq!(codes(&warnings, "pdf.by_standard"), 1, "{shown}");
    }
    let refused: [(&[u8], &str); 2] = [
        (
            b"/Filter [/FlateDecode /Crypt] /DecodeParms [null << /Name /Identity >>]",
            "filter /Crypt is not the first filter",
        ),
        (
            b"/Filter /Crypt /DecodeParms << /Name /StdCF >>",
            "crypt filter /StdCF is not defined (no /Encrypt)",
        ),
    ];
    for (entries, text) in refused {
        let file = open(&content_file(entries, &zlib(SQUARE)), Repair::off()).unwrap();
        let error = decoded(&file, 4).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
        assert!(error.message.contains(text), "{error}");
    }
}

/// With no `/Filter`, `/DecodeParms` is not read (Table 5), on a content stream, an `/ObjStm` and
/// an xref stream; extra null items are read with `pdf.gs_reading`.
#[test]
fn decode_parms_without_filter_read_as_gs() {
    let parms = b"/DecodeParms << /Predictor 12 /Columns 4 >>";
    let file = open(&content_file(parms, SQUARE), Repair::off()).unwrap();
    let (out, warnings) = decoded(&file, 4).unwrap();
    assert_eq!((out.as_slice(), warnings.len()), (SQUARE, 0));
    let direct = [
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (4, stream_body(b"", SQUARE)),
    ];
    let objstm = objstm_file(&direct, &[(3, PAGE.to_vec())], 5, |plain| {
        (parms.to_vec(), plain.to_vec())
    });
    let file = open(&objstm, Repair::off()).unwrap();
    let page = file.get(ObjId::new(3, 0)).unwrap().unwrap();
    assert!(
        matches!(&page.body, Body::Object(Object::Dict(dict)) if dict.contains_key(b"Contents"))
    );
    // An xref stream (`dp_xref`): rows not predicted, `/Predictor 12 /Columns 7`.
    let mut xref_file = b"%PDF-1.7\n".to_vec();
    let mut rows = vec![0, 0, 0, 0, 0, 0xff, 0xff];
    for (num, body) in [
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (3, PAGE.to_vec()),
        (4, stream_body(b"", SQUARE)),
    ] {
        rows.push(1);
        rows.extend_from_slice(&(xref_file.len() as u32).to_be_bytes());
        rows.extend_from_slice(&[0, 0]);
        xref_file.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        xref_file.extend_from_slice(&body);
        xref_file.extend_from_slice(b"\nendobj\n");
    }
    let at = xref_file.len();
    rows.push(1);
    rows.extend_from_slice(&(at as u32).to_be_bytes());
    rows.extend_from_slice(&[0, 0]);
    xref_file.extend_from_slice(b"5 0 obj\n");
    xref_file.extend_from_slice(&stream_body(
        b"/Type /XRef /Size 6 /W [1 4 2] /Root 1 0 R /DecodeParms << /Predictor 12 /Columns 7 >>",
        &rows,
    ));
    xref_file.extend_from_slice(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    let file = open(&xref_file, Repair::gs()).unwrap();
    assert!(!repair_codes(&file).contains(X), "{:?}", file.warnings());
    assert!(open(&xref_file, Repair::off()).is_ok());
    // Extra items: null ones are read, a dictionary or too few refuse.
    let file = open(
        &content_file(
            b"/Filter [/FlateDecode] /DecodeParms [null null]",
            &zlib(SQUARE),
        ),
        Repair::off(),
    )
    .unwrap();
    let (out, warnings) = decoded(&file, 4).unwrap();
    assert_eq!(out, SQUARE);
    assert_eq!(codes(&warnings, "pdf.gs_reading"), 1, "{warnings:?}");
    for entries in [
        &b"/Filter [/FlateDecode] /DecodeParms [null << >>]"[..],
        b"/Filter [/ASCII85Decode /FlateDecode] /DecodeParms [null]",
    ] {
        let file = open(&content_file(entries, &zlib(SQUARE)), Repair::off()).unwrap();
        assert!(
            decoded(&file, 4).is_err(),
            "{}",
            String::from_utf8_lossy(entries)
        );
    }
}

/// An `/ObjStm` under a PNG predictor or `[/ASCIIHexDecode /FlateDecode]` whose deflate data
/// fail after the last member reads with every set (`osb_png_bad`, `osb_chain_bad`); a break
/// inside a row and the TIFF predictor refuse.
#[test]
fn broken_object_stream_under_a_predictor_or_chain() {
    let bad: Vec<u8> = [&[7u8][..], &[0xff; 16]].concat();
    let fill: Vec<(u32, Vec<u8>)> = (6..16)
        .map(|num| {
            (
                num,
                format!("({})", format!("{num:02}").repeat(30)).into_bytes(),
            )
        })
        .collect();
    let members: Vec<(u32, Vec<u8>)> = [(3, PAGE.to_vec())].into_iter().chain(fill).collect();
    let direct = [
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (4, stream_body(b"", SQUARE)),
    ];
    let png = b"/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 8 >>".to_vec();
    let png_bad = objstm_file(&direct, &members, 20, |plain| {
        (
            png.clone(),
            [zlib_unfinished(&png_up(plain, 8)), bad.clone()].concat(),
        )
    });
    let ahx = b"/Filter [/ASCIIHexDecode /FlateDecode]".to_vec();
    let chain_bad = objstm_file(&direct, &members, 20, |plain| {
        let flate = [zlib_unfinished(plain), bad.clone()].concat();
        let hex: String = flate.iter().map(|byte| format!("{byte:02x}")).collect();
        (ahx.clone(), format!("{hex}>").into_bytes())
    });
    for (name, bytes) in [("osb_png_bad", &png_bad), ("osb_chain_bad", &chain_bad)] {
        let file = open(bytes, Repair::off()).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            file.warnings().iter().any(|w| w.code == "pdf.flate_broken"),
            "{name}: {:?}",
            file.warnings()
        );
        let last = file.get(ObjId::new(15, 0)).unwrap().unwrap();
        assert!(matches!(&last.body, Body::Object(Object::Str(_))), "{name}");
    }
    // Cut inside a row of trailing white space: every member whole, the inflated bytes end 3
    // bytes into a row of 9.
    let cut = objstm_file(&direct, &members, 20, |plain| {
        let rows = png_up(&[plain, &[b' '; 16]].concat(), 8);
        let short = &rows[..rows.len() - 6];
        (png.clone(), [zlib_unfinished(short), bad.clone()].concat())
    });
    assert!(open(&cut, Repair::off()).is_err());
    // The TIFF predictor is not measured: refused.
    let tiff = objstm_file(&direct, &members, 20, |plain| {
        (
            b"/Filter /FlateDecode /DecodeParms << /Predictor 2 /Columns 8 >>".to_vec(),
            [zlib_unfinished(plain), bad.clone()].concat(),
        )
    });
    assert!(open(&tiff, Repair::off()).is_err());
}

/// The default set: every kind but the 'Choice' ones, `body` and `objstm`.
fn default_set() -> Repair {
    Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.by_default()))
}

/// `update` of `s1159_gen.py`: the bodies `objs` appended to `base`, a classic section for them
/// and the `freed` numbers, `/Prev prev + shift`.
fn classic_update(
    base: &[u8],
    objs: &[(u32, Vec<u8>)],
    prev: usize,
    freed: &[u32],
    size: u32,
    shift: usize,
) -> (Vec<u8>, usize) {
    let mut out = base.to_vec();
    let mut rows = BTreeMap::new();
    rows.insert(0, "0000000000 65535 f \n".to_string());
    for (num, body) in objs {
        rows.insert(*num, format!("{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    for num in freed {
        rows.insert(*num, "0000000000 00001 f \n".to_string());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n");
    for (num, row) in rows {
        out.extend_from_slice(format!("{num} 1\n{row}").as_bytes());
    }
    let prev = prev + shift;
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    (out, xref)
}

/// The `startxref` offset of a file.
fn startxref(bytes: &[u8]) -> usize {
    let text = String::from_utf8_lossy(bytes);
    let at = text.rfind("startxref").unwrap();
    text[at + 9..]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

/// The data of stream `num` as text.
fn data_of(file: &File, num: u32) -> Vec<u8> {
    decoded(file, num).unwrap().0
}

/// With a broken `/Prev` (+ 7) the sections read before it are kept by 7.5.6, only the numbers
/// they do not list are scanned.
#[test]
fn broken_prev_keeps_the_sections_read() {
    const SQUARE2: &[u8] = b"0 0 0 1 k 60 60 20 20 re f";
    const SQUARE3: &[u8] = b"0 0 0 1 k 60 10 20 20 re f";
    let objs = |four: &[u8]| {
        vec![
            (1, CATALOG.to_vec()),
            (2, PAGES.to_vec()),
            (3, PAGE.to_vec()),
            (4, stream_body(b"", four)),
        ]
    };
    let base = classic_file(&objs(SQUARE));
    let first = startxref(&base);
    // A classic chain: object 4 in both revisions, the newest `/Prev` + 7.
    let (classic, _) = classic_update(&base, &[(4, stream_body(b"", SQUARE2))], first, &[], 5, 7);
    // An xref stream chain: the update is an xref stream section, its `/Prev` + 7.
    let mut streamed = base.clone();
    let four = streamed.len();
    streamed.extend_from_slice(b"4 0 obj\n");
    streamed.extend_from_slice(&stream_body(b"", SQUARE2));
    streamed.extend_from_slice(b"\nendobj\n");
    let at = streamed.len();
    let mut rows = Vec::new();
    for (num, offset) in [(4u32, four), (5, at)] {
        let _ = num;
        rows.push(1u8);
        rows.extend_from_slice(&(offset as u32).to_be_bytes());
        rows.extend_from_slice(&[0, 0]);
    }
    let dict = format!(
        "/Type /XRef /Size 6 /W [1 4 2] /Index [4 2] /Root 1 0 R /Prev {}",
        first + 7
    );
    streamed.extend_from_slice(b"5 0 obj\n");
    streamed.extend_from_slice(&stream_body(dict.as_bytes(), &rows));
    streamed.extend_from_slice(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    for (name, bytes) in [("classic", &classic), ("stream", &streamed)] {
        let file = open(bytes, default_set()).unwrap_or_else(|error| panic!("{name}: {error}"));
        let codes = repair_codes(&file);
        assert!(codes.contains(X) && !codes.contains(D), "{name}: {codes:?}");
        assert_eq!(data_of(&file, 4), SQUARE2, "{name}");
        assert!(open(bytes, Repair::off()).is_err(), "{name}");
    }
    // `pv3_mid`: three revisions, 4 in revisions 1 and 2, the newest section lists only 3.
    let (r2, second) = classic_update(&base, &[(4, stream_body(b"", SQUARE2))], first, &[], 5, 0);
    let (mid, _) = classic_update(&r2, &[(3, PAGE.to_vec())], second, &[], 5, 7);
    let error = open(&mid, default_set()).unwrap_err();
    assert!(
        error
            .message
            .starts_with("xref rebuild needs kind duplicate: ")
            && error.message.ends_with(HINT),
        "{error}"
    );
    // An entry at offset 0 of a number with different bodies (`zero_dup6`): its read needs the
    // kind `duplicate`.
    let file = open(&dup_with_zero(6), default_set()).expect("zero_dup6");
    let error = file.get(ObjId::new(6, 0)).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "xref entry with offset 0: the object number has different bodies, kind duplicate \
             is needed{HINT}"
        )
    );
    let file = open(&mid, Repair::gs()).unwrap();
    assert_eq!(data_of(&file, 4), SQUARE2);
    // `pv3_new`'s sibling: 4 also in the newest section — no duplicate asked.
    let (new, _) = classic_update(&r2, &[(4, stream_body(b"", SQUARE3))], second, &[], 5, 7);
    let file = open(&new, default_set()).unwrap();
    assert_eq!(data_of(&file, 4), SQUARE3);
    // `pv_del`: the update frees 6; it reads as null with every set that opens the file.
    let page6 = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Resources << >> \
                  /Contents 4 0 R /Rotate 6 0 R >>"
        .to_vec();
    let del_base = classic_file(&[
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (3, page6),
        (4, stream_body(b"", SQUARE)),
        (6, b"90".to_vec()),
    ]);
    let (del, _) = classic_update(
        &del_base,
        &[(4, stream_body(b"", SQUARE2))],
        startxref(&del_base),
        &[6],
        7,
        7,
    );
    for repair in [default_set(), Repair::gs()] {
        let file = open(&del, repair).unwrap();
        assert!(file.get(ObjId::new(6, 0)).unwrap().is_none(), "6 is free");
        let notes = file
            .warnings()
            .iter()
            .filter(|w| w.code == "pdf.by_standard");
        assert_eq!(notes.count(), 1, "{:?}", file.warnings());
    }
    // A correct `/Prev` to a section with a broken entry: the whole rebuild, as before.
    let mut wrong = base.clone();
    let row = format!("{:010} 00000 n \n", first - 40);
    let entry_at = first + "xref\n0 5\n0000000000 65535 f \n".len() + 3 * 20;
    wrong[entry_at..entry_at + 20].copy_from_slice(row.as_bytes());
    let (whole, _) = classic_update(&wrong, &[(3, PAGE.to_vec())], startxref(&wrong), &[], 5, 0);
    let file = open(&whole, default_set()).unwrap();
    let rebuilt = file.warnings().iter().find(|w| w.code == X).unwrap();
    assert!(rebuilt.text.contains("rebuilt by scanning"), "{rebuilt:?}");
}

/// A kept xref stream entry of type 2 whose object stream field does not fit a `u32`
/// (`Raw::Beyond`, 2^32 + 6) reads as the same entry in a whole chain reads: the object is
/// missing, not the member of the `/ObjStm` 6 of its low 32 bits nor a scanned body, with the same
/// `pdf.size` line and object stream where the kept `/Size` covers every number found. Field 6 on
/// the same broken chain reads the member.
#[test]
fn broken_prev_keeps_a_beyond_entry_as_the_chain_reads_it() {
    let objstm = stream_body(b"/Type /ObjStm /N 1 /First 4", b"7 0 (member) ");
    let base = classic_file(&[
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (3, PAGE.to_vec()),
        (4, stream_body(b"", SQUARE)),
        (6, objstm),
    ]);
    let first = startxref(&base);
    // The update: an xref stream 8, `/W [1 5 2]`, listing 7 (type 2, `field`) and itself.
    let update = |field: u64, shift: usize| {
        let mut out = base.clone();
        let at = out.len();
        let mut rows = Vec::new();
        for (kind, value) in [(2u8, field), (1, at as u64)] {
            rows.push(kind);
            rows.extend_from_slice(&value.to_be_bytes()[3..]);
            rows.extend_from_slice(&[0, 0]);
        }
        let dict = format!(
            "/Type /XRef /Size 9 /W [1 5 2] /Index [7 2] /Root 1 0 R /Prev {}",
            first + shift
        );
        out.extend_from_slice(b"8 0 obj\n");
        out.extend_from_slice(&stream_body(dict.as_bytes(), &rows));
        out.extend_from_slice(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
        out
    };
    let size_lines = |file: &File| {
        file.warnings()
            .iter()
            .filter(|w| w.code == "pdf.size")
            .map(|w| w.text.clone())
            .collect::<Vec<_>>()
    };
    let beyond = (1u64 << 32) + 6;
    let chain = open(&update(beyond, 0), default_set()).unwrap();
    assert!(!repair_codes(&chain).contains(X), "{:?}", chain.warnings());
    assert!(chain.get(ObjId::new(7, 0)).unwrap().is_none());
    assert_eq!(chain.above_size_stream(7), Some(beyond));
    let file = open(&update(beyond, 7), default_set()).unwrap();
    assert!(repair_codes(&file).contains(X), "{:?}", file.warnings());
    assert!(file.get(ObjId::new(7, 0)).unwrap().is_none());
    assert_eq!(file.above_size(7), chain.above_size(7));
    assert_eq!(file.above_size_stream(7), chain.above_size_stream(7));
    assert_eq!(size_lines(&file), size_lines(&chain));
    let file = open(&update(6, 7), default_set()).unwrap();
    let member = file.get(ObjId::new(7, 0)).unwrap().unwrap();
    assert!(
        matches!(&member.body, Body::Object(Object::Str(text)) if text == b"member"),
        "{member:?}"
    );
}

/// The object stream of each entry of a kept section is found by its number: 1,000 entries that
/// name no stream of the file and 1,000 streams are not looked through by pairs. The entry of the
/// last stream still leads to its member.
#[test]
fn kept_entries_find_their_streams_by_number() {
    const MANY: usize = 1_000;
    let (streams, absent) = (10, 5_000);
    let mut objs = vec![
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (3, PAGE.to_vec()),
        (4, stream_body(b"", SQUARE)),
    ];
    // Stream 10 + n has the one member 2,000 + n.
    objs.extend((0..MANY as u32).map(|n| {
        let member = format!("{} 0 (member) ", 2_000 + n);
        let head = format!("/Type /ObjStm /N 1 /First {}", member.len() - 9);
        (streams + n, stream_body(head.as_bytes(), member.as_bytes()))
    }));
    let mut out = classic_file(&objs);
    let first = startxref(&out);
    // The update lists 2,999 (the member of the last stream), 3,000 and on in an absent stream, and
    // itself, the object 4,000.
    let at = out.len();
    let mut rows = Vec::new();
    let last = streams + MANY as u32 - 1;
    let packed = std::iter::once(last).chain(std::iter::repeat_n(absent, MANY));
    for (kind, value) in packed.map(|num| (2u8, num)).chain([(1, at as u32)]) {
        rows.push(kind);
        rows.extend_from_slice(&value.to_be_bytes());
        rows.extend_from_slice(&[0, 0]);
    }
    let dict = format!(
        "/Type /XRef /Size 4001 /W [1 4 2] /Index [2999 {}] /Root 1 0 R /Prev {}",
        MANY + 2,
        first + 7
    );
    out.extend_from_slice(b"4000 0 obj\n");
    out.extend_from_slice(&stream_body(dict.as_bytes(), &rows));
    out.extend_from_slice(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    steps::take();
    let file = open(&out, default_set()).expect("the sections read are kept");
    let looked = steps::take();
    assert!(repair_codes(&file).contains(X), "{:?}", file.warnings());
    let member = file.get(ObjId::new(2_999, 0)).unwrap().unwrap();
    assert!(
        matches!(&member.body, Body::Object(Object::Str(text)) if text == b"member"),
        "{member:?}"
    );
    assert!(looked <= (MANY + 1) + MANY, "{looked}");
}

/// An `/ObjStm` whose deflate data break and lose only members after the break (`os_end_sp`)
/// opens without the kind `objstm`; the first read of a lost member refuses naming the kind.
/// With the kind a lost member is null, as before.
#[test]
fn lost_members_refused_at_first_read() {
    let bad: Vec<u8> = [&[7u8][..], &[0xff; 16]].concat();
    let fill: Vec<(u32, Vec<u8>)> = (6..16)
        .map(|num| {
            (
                num,
                format!("({})", format!("{num:02}").repeat(30)).into_bytes(),
            )
        })
        .collect();
    let members: Vec<(u32, Vec<u8>)> = [(3, PAGE.to_vec())].into_iter().chain(fill).collect();
    let direct = [
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (4, stream_body(b"", SQUARE)),
    ];
    // The data keep the pairs, the page and some strings: the break is in the middle of member 9.
    let cut = |plain: &[u8], tail: &[u8]| {
        let at = plain.len() - 7 * 63 - 30;
        [zlib_unfinished(&plain[..at]), tail.to_vec()].concat()
    };
    let broken = objstm_file(&direct, &members, 20, |plain| {
        (b"/Filter /FlateDecode".to_vec(), cut(plain, &bad))
    });
    let ended = objstm_file(&direct, &members, 20, |plain| {
        (b"/Filter /FlateDecode".to_vec(), cut(plain, b""))
    });
    for (name, bytes) in [("data error", &broken), ("ends early", &ended)] {
        let file = open(bytes, Repair::off()).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            file.warnings().iter().any(|w| w.code == "pdf.flate_broken"
                && w.text
                    .ends_with(&format!("reading another needs kind objstm{HINT_STOP}"))),
            "{name}: {:?}",
            file.warnings()
        );
        assert!(file.get(ObjId::new(3, 0)).unwrap().is_some(), "{name}");
        let error = file.get(ObjId::new(15, 0)).unwrap_err();
        assert!(
            error
                .message
                .ends_with(&format!("needs kind objstm{HINT_STOP}")),
            "{name}: {error}"
        );
        let file = open(bytes, Repair::only([RepairKind::Objstm])).unwrap();
        assert!(file.get(ObjId::new(15, 0)).unwrap().is_none(), "{name}");
        assert!(repair_codes(&file).contains("pdf.repair_objstm"), "{name}");
    }
    // A direct body of the lost member 15 and `startxref 0`. Without `objstm` the rebuild keeps
    // the member against the direct body, and the read refuses naming `objstm`; with every kind
    // the member reads null, as before.
    let with_direct: Vec<(u32, Vec<u8>)> = direct
        .iter()
        .cloned()
        .chain([(15, b"(direct)".to_vec())])
        .collect();
    let mut rebuilt = objstm_file(&with_direct, &members, 20, |plain| {
        (b"/Filter /FlateDecode".to_vec(), cut(plain, &bad))
    });
    let at = rebuilt
        .windows(10)
        .rposition(|w| w == b"startxref\n")
        .unwrap();
    rebuilt.truncate(at);
    rebuilt.extend_from_slice(b"startxref\n0\n%%EOF\n");
    let by_default = Repair::only(RepairKind::ALL.into_iter().filter(|k| k.by_default()));
    let file = open(&rebuilt, by_default).unwrap();
    let error = file.get(ObjId::new(15, 0)).unwrap_err();
    assert!(error.message.contains("needs kind objstm"), "{error}");
    let file = open(&rebuilt, Repair::gs()).unwrap();
    assert!(file.get(ObjId::new(15, 0)).unwrap().is_none());
    // Pairs that do not read: the object list is lost, a refusal at open without the kind.
    let pairs = objstm_file(&direct, &members, 20, |plain| {
        (
            b"/Filter /FlateDecode".to_vec(),
            [zlib_unfinished(&plain[..10]), bad.clone()].concat(),
        )
    });
    assert!(open(&pairs, Repair::off()).is_err());
}

/// A stream with `/F` reads the named file by ISO 32000-2, 7.3.8.2, decoded by `/FFilter`;
/// with external files off, for a URL or a missing file `decode` refuses and the helper
/// names the reason.
#[test]
fn external_stream_reads_the_named_file() {
    let folder = std::env::temp_dir().join(format!(
        "external_stream_reads_the_named_file-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    let _cleanup = Cleanup(folder.clone());
    std::fs::write(folder.join("d.bin"), zlib(SQUARE)).unwrap();
    let junk = b"junk bytes between stream and endstream";
    let opened = |entries: &[u8], data: &[u8], folder: Option<&std::path::Path>| {
        let mut file = open(&content_file(entries, data), Repair::off()).unwrap();
        file.set_external_files(folder.map_or(ExternalFiles::Off, |folder| {
            ExternalFiles::InFolder(folder.to_path_buf())
        }));
        file
    };
    let stream_dict = |file: &File| {
        let parsed = file.get(ObjId::new(4, 0)).unwrap().unwrap();
        match &parsed.body {
            Body::Stream(stream) => stream.dict.clone(),
            Body::Object(_) => panic!("a stream expected"),
        }
    };
    // An absolute specification starts with a solidus (7.11.2.1): a Unix path as it is.
    let absolute = match cfg!(unix) {
        true => format!(
            "/F ({}) /FFilter /FlateDecode",
            folder.join("d.bin").display()
        ),
        false => "/F (d.bin) /FFilter /FlateDecode".to_string(),
    };
    let read: [&[u8]; 3] = [
        b"/F (d.bin) /FFilter /FlateDecode",
        b"/F (sub/../d.bin) /FFilter /FlateDecode",
        b"/F << /Type /Filespec /UF (d.bin) /F (x.bin) >> /FFilter /FlateDecode",
    ];
    for entries in read {
        let shown = String::from_utf8_lossy(entries);
        let file = opened(entries, junk, Some(&folder));
        let (out, warnings) = decoded(&file, 4).unwrap_or_else(|error| panic!("{shown}: {error}"));
        assert_eq!(out, SQUARE, "{shown}");
        assert_eq!(codes(&warnings, "pdf.by_standard"), 1, "{shown}");
        assert!(
            matches!(
                file.external_file(&stream_dict(&file), usize::MAX),
                Some(Ok(_))
            ),
            "{shown}"
        );
    }
    // No `/F`: the stream is internal, `/FFilter` is not read.
    let file = opened(b"/FFilter /FlateDecode", SQUARE, Some(&folder));
    assert_eq!(decoded(&file, 4).unwrap().0, SQUARE);
    // No data: external files off (relative and absolute), a URL, a missing file.
    let url = b"/F << /FS /URL /F (d.bin) >> /FFilter /FlateDecode";
    let off = |spec: &str| format!("{spec}: external files are off");
    let spec = folder.join("d.bin").display().to_string();
    let none: [(&[u8], Option<&std::path::Path>, Option<String>); 4] = [
        (
            b"/F (d.bin) /FFilter /FlateDecode",
            None,
            Some(off("d.bin")),
        ),
        (
            absolute.as_bytes(),
            None,
            Some(off(if cfg!(unix) { &spec } else { "d.bin" })),
        ),
        (url, Some(&folder), None),
        (
            b"/F (missing.bin) /FFilter /FlateDecode",
            Some(&folder),
            None,
        ),
    ];
    for (entries, at, expected) in none {
        let shown = String::from_utf8_lossy(entries);
        let file = opened(entries, junk, at);
        let error = decoded(&file, 4).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{shown}: {error}");
        assert!(
            error.message.contains("external stream file"),
            "{shown}: {error}"
        );
        let reason = file.external_file(&stream_dict(&file), usize::MAX);
        assert!(
            matches!(&reason, Some(Err(text)) if error.message.ends_with(text.as_str())),
            "{shown}: {reason:?}"
        );
        if let Some(expected) = expected {
            assert_eq!(reason, Some(Err(expected)), "{shown}");
        }
    }
    // `/F` that is no file specification: no data, never the bytes of the stream.
    let malformed = "not named: /F is not a file specification";
    for entries in [&b"/F /FlateDecode"[..], b"/F 7 /FFilter /FlateDecode"] {
        let shown = String::from_utf8_lossy(entries);
        let file = opened(entries, SQUARE, Some(&folder));
        let error = decoded(&file, 4).unwrap_err();
        assert!(error.message.ends_with(malformed), "{shown}: {error}");
        let reason = file.external_file(&stream_dict(&file), usize::MAX);
        assert_eq!(reason, Some(Err(malformed.to_string())), "{shown}");
    }
    // A null `/F` and a reference to no object are no `/F` (§7.3.9, §7.3.10).
    for entries in [&b"/F null"[..], b"/F 99 0 R"] {
        let shown = String::from_utf8_lossy(entries);
        let file = opened(entries, SQUARE, Some(&folder));
        assert_eq!(decoded(&file, 4).unwrap().0, SQUARE, "{shown}");
        let reason = file.external_file(&stream_dict(&file), usize::MAX);
        assert_eq!(reason, None, "{shown}");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Every component of an external file specification, after the 7.11.2 unescaping, is one plain
/// name; one holding a separator is not a local file. On Windows a drive, a UNC prefix and an
/// absolute specification are an absolute path (7.11.2 names no volume for it), and a device name
/// gives no data.
#[test]
fn external_path_components_are_plain_names() {
    let folder = std::env::temp_dir().join(format!(
        "external_path_components_are_plain_names-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(folder.join("in")).unwrap();
    let _cleanup = Cleanup(folder.clone());
    std::fs::write(folder.join("in").join("out.bin"), SQUARE).unwrap();
    let opened = |entries: &[u8]| {
        let mut file = open(&content_file(entries, b"junk"), Repair::off()).unwrap();
        file.set_external_files(ExternalFiles::InFolder(folder.clone()));
        file
    };
    // Split at a solidus, the file is read; the same name with the solidus escaped (7.11.2.1,
    // `(in\\/out)`) is one component holding a separator.
    assert_eq!(decoded(&opened(b"/F (in/out.bin)"), 4).unwrap().0, SQUARE);
    let mut refused: Vec<(&[u8], &str)> = vec![(br"/F (in\\/out.bin)", "not a local file")];
    if cfg!(windows) {
        refused.extend([
            (b"/F (C:d.bin)".as_slice(), "absolute path"),
            (br"/F (a\\\\b.bin)", "not a local file"),
            (br"/F (\\\\\\\\server\\\\share)", "absolute path"),
            (b"/F (/C/d.bin)", "absolute path"),
            (b"/F (NUL)", ""),
        ]);
    }
    for (entries, reason) in refused {
        let shown = String::from_utf8_lossy(entries);
        let file = opened(entries);
        let error = decoded(&file, 4).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{shown}: {error}");
        assert!(error.message.ends_with(reason), "{shown}: {error}");
        let parsed = file.get(ObjId::new(4, 0)).unwrap().unwrap();
        let Body::Stream(stream) = &parsed.body else {
            panic!("a stream expected");
        };
        assert!(
            matches!(file.external_file(&stream.dict, usize::MAX), Some(Err(text)) if text.ends_with(reason)),
            "{shown}"
        );
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A name of an external file is one line of a bounded length in every text: the refusals before
/// and after the look at the file system, and the warning of a file that is read (Unix only:
/// Windows has no such names).
#[test]
fn an_external_name_is_one_short_line() {
    let folder = std::env::temp_dir().join(format!(
        "an_external_name_is_one_short_line-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let said = |entries: &str, setting: ExternalFiles| {
        let mut file = open(&content_file(entries.as_bytes(), b"junk"), Repair::off()).unwrap();
        file.set_external_files(setting);
        match decoded(&file, 4) {
            Ok((_, warnings)) => {
                let read = warnings.iter().find(|w| w.code == "pdf.by_standard");
                (true, read.expect("the warning of the read").text.clone())
            }
            Err(error) => (false, error.message),
        }
    };
    let inside = || ExternalFiles::InFolder(folder.clone());
    let one_line = |text: &str| {
        assert!(!text.contains(char::is_control), "{text:?}");
        assert!(text.contains("a#0Ab#1B[31mc"), "{text:?}");
    };
    // `a`, a line end, `b`, ESC, `[31mc`.
    let forged = "<610A621B5B33316D63>";
    for (entries, setting) in [
        (format!("/F {forged}"), ExternalFiles::Off),
        (format!("/F {forged}"), inside()),
        (format!("/F << /FS /URL /F {forged} >>"), inside()),
    ] {
        let (read, text) = said(&entries, setting);
        assert!(!read, "{text:?}");
        one_line(&text);
    }
    if cfg!(unix) {
        std::fs::write(folder.join("a\nb\x1b[31mc"), SQUARE).unwrap();
        let (read, text) = said(&format!("/F {forged}"), inside());
        assert!(read, "{text:?}");
        one_line(&text);
    }
    let long = format!("/F ({})", "n".repeat(2_000));
    for setting in [ExternalFiles::Off, inside()] {
        let (read, text) = said(&long, setting);
        assert!(!read && text.contains("bytes)"), "{text:?}");
        assert!(text.len() < 1_500, "{} bytes", text.len());
    }
}

/// An external file is read through one handle that must be a regular file within
/// `Limits::file_bytes`; a file over the limit and a folder give no data.
///
#[test]
fn external_file_is_a_regular_file_within_the_limit() {
    const LIMIT: usize = 4000;
    let folder = std::env::temp_dir().join(format!(
        "external_file_is_a_regular_file_within_the_limit-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(folder.join("dir")).unwrap();
    let _cleanup = Cleanup(folder.clone());
    std::fs::write(folder.join("over.bin"), vec![b'%'; LIMIT + 1]).unwrap();
    let limits = Limits {
        file_bytes: LIMIT,
        ..Limits::default()
    };
    let opened = |bytes: Vec<u8>| {
        let mut file = File::open_with(Bytes::from(bytes), &limits, Repair::off()).unwrap();
        file.set_external_files(ExternalFiles::InFolder(folder.clone()));
        file
    };
    let refused = |file: &File, reason: &str| {
        let error = decoded(file, 4).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
        assert!(error.message.ends_with(reason), "{error}");
        let parsed = file.get(ObjId::new(4, 0)).unwrap().unwrap();
        let Body::Stream(stream) = &parsed.body else {
            panic!("a stream expected");
        };
        let helper = file.external_file(&stream.dict, usize::MAX);
        assert!(
            matches!(&helper, Some(Err(text)) if text.ends_with(reason)),
            "{helper:?}"
        );
    };
    refused(
        &opened(content_file(b"/F (over.bin)", b"junk")),
        "file size limit exceeded",
    );
    refused(&opened(content_file(b"/F (dir)", b"junk")), "not a file");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A FIFO named as the external file is refused before it is opened, so neither `decode` nor the
/// helper blocks on it (Unix only: made by `mkfifo`), under `InFolder` and under `Anywhere`,
/// each with its own guard: a read still waiting after 5 s fails the test, and a writer's open
/// lets it return.
#[cfg(unix)]
#[test]
fn external_fifo_is_refused_unopened() {
    let folder = std::env::temp_dir().join(format!(
        "external_fifo_is_refused_unopened-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let fifo = folder.join("p.fifo");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    for setting in [
        ExternalFiles::InFolder(folder.clone()),
        ExternalFiles::Anywhere {
            folder: Some(folder.clone()),
        },
    ] {
        let (send, receive) = std::sync::mpsc::channel();
        let bytes = content_file(b"/F (p.fifo)", b"junk");
        let named = format!("{setting:?}");
        std::thread::spawn(move || {
            let mut file = open(&bytes, Repair::off()).unwrap();
            file.set_external_files(setting);
            let refusal = decoded(&file, 4)
                .err()
                .map(|error| (error.kind, error.message));
            let parsed = file.get(ObjId::new(4, 0)).unwrap().unwrap();
            let helper = match &parsed.body {
                Body::Stream(stream) => file.external_file(&stream.dict, usize::MAX),
                Body::Object(_) => None,
            };
            let _ = send.send((refusal, helper));
        });
        let outcome = receive.recv_timeout(std::time::Duration::from_secs(5));
        if outcome.is_err() {
            let writer = fifo.clone();
            std::thread::spawn(move || drop(std::fs::OpenOptions::new().write(true).open(writer)));
            let _ = receive.recv_timeout(std::time::Duration::from_secs(1));
        }
        let (refusal, helper) =
            outcome.unwrap_or_else(|_| panic!("{named}: the read of a FIFO blocked"));
        assert!(
            matches!(&refusal, Some((ErrorKind::Unsupported, text)) if text.ends_with("not a file")),
            "{named}: {refusal:?}"
        );
        assert!(
            matches!(&helper, Some(Err(text)) if text.ends_with("not a file")),
            "{named}: {helper:?}"
        );
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// An external file is read only from inside the folder of the input. An absolute specification, a
/// `..` that would leave the folder and a symbolic link out of it are refused; a link that
/// resolves inside, through any form of target, and a folder named through a link are read.
/// Layout: `R/in` is the folder, `R/in/d.bin` and `R/in/sub/s.bin` hold the data, and `R/out.bin`
/// holds the same bytes outside, so that a wrongful read would succeed.
#[test]
fn external_files_stay_in_the_input_folder() {
    let root = std::env::temp_dir().join(format!(
        "external_files_stay_in_the_input_folder-{}",
        std::process::id()
    ));
    let folder = root.join("in");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    let _cleanup = Cleanup(root.clone());
    for at in [
        folder.join("d.bin"),
        folder.join("sub").join("s.bin"),
        root.join("out.bin"),
    ] {
        std::fs::write(at, zlib(SQUARE)).unwrap();
    }
    let opened = |spec: &str, external_files: ExternalFiles| {
        let entries = format!("/F ({spec}) /FFilter /FlateDecode");
        let mut file = open(&content_file(entries.as_bytes(), b"junk"), Repair::off()).unwrap();
        file.set_external_files(external_files);
        file
    };
    let helper = |file: &File| {
        let parsed = file.get(ObjId::new(4, 0)).unwrap().unwrap();
        let Body::Stream(stream) = &parsed.body else {
            panic!("a stream expected");
        };
        file.external_file(&stream.dict, usize::MAX)
    };
    let refused = |row: &str, file: &File, text: String| {
        let error = decoded(file, 4)
            .err()
            .unwrap_or_else(|| panic!("{row}: data read"));
        assert_eq!(error.kind, ErrorKind::Unsupported, "{row}: {error}");
        assert!(
            error
                .message
                .ends_with(&format!("external stream file {text}")),
            "{row}: {error}"
        );
        assert_eq!(helper(file), Some(Err(text)), "{row}");
    };
    let inside = || ExternalFiles::InFolder(folder.clone());
    let out = "outside the folder of the input";
    // c: an absolute specification (7.11.2.1) of a file inside the folder; on Windows by the
    // 7.11.2 form `/C/…` of the drive.
    let absolute = folder.join("d.bin").display().to_string();
    let absolute = match absolute.split_once(":\\") {
        Some((drive, rest)) if cfg!(windows) => format!("/{drive}/{}", rest.replace('\\', "/")),
        _ => absolute,
    };
    refused(
        "c",
        &opened(&absolute, inside()),
        format!("{absolute}: absolute path"),
    );
    // d, e: a `..` with no component before it leaves the folder, also on the way back in.
    for (row, spec) in [("d", "../out.bin"), ("e", "../in/d.bin")] {
        refused(row, &opened(spec, inside()), format!("{spec}: {out}"));
    }
    // h: `Off` after a folder on the same file.
    let mut file = opened("d.bin", inside());
    file.set_external_files(ExternalFiles::Off);
    refused("h", &file, "d.bin: external files are off".to_string());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let read = |row: &str, file: &File| {
            let (out, _) = decoded(file, 4).unwrap_or_else(|error| panic!("{row}: {error}"));
            assert_eq!(out, SQUARE, "{row}");
            let helper = helper(file);
            assert!(matches!(helper, Some(Ok(_))), "{row}: {helper:?}");
        };
        // a, b: links inside the folder whose targets lie inside, relative and absolute.
        symlink("sub/s.bin", folder.join("lnk.bin")).unwrap();
        symlink(folder.join("sub").join("s.bin"), folder.join("abs.bin")).unwrap();
        read("a", &opened("lnk.bin", inside()));
        read("b", &opened("abs.bin", inside()));
        // f: a link to a file outside; g: a link to a folder outside, as a middle component;
        // k: a link to a sibling folder whose name begins with the folder's (I3: by components).
        symlink("../out.bin", folder.join("out.lnk")).unwrap();
        symlink("..", folder.join("up")).unwrap();
        std::fs::create_dir(root.join("inx")).unwrap();
        std::fs::write(root.join("inx").join("d.bin"), zlib(SQUARE)).unwrap();
        symlink("../inx/d.bin", folder.join("sib.lnk")).unwrap();
        for (row, spec) in [("f", "out.lnk"), ("g", "up/out.bin"), ("k", "sib.lnk")] {
            let built = folder.join(spec).display().to_string();
            refused(row, &opened(spec, inside()), format!("{built}: {out}"));
        }
        // i: the folder named through a link to it.
        symlink("in", root.join("via")).unwrap();
        read(
            "i",
            &opened("d.bin", ExternalFiles::InFolder(root.join("via"))),
        );
        // j: on macOS the folder named through the firmlink `/System/Volumes/Data`, where
        // `realpath(3)` keeps the prefix and `F_GETPATH` drops it.
        #[cfg(target_os = "macos")]
        {
            let real = std::fs::canonicalize(&folder).unwrap();
            let firm = std::path::PathBuf::from(format!("/System/Volumes/Data{}", real.display()));
            if firm.is_dir() {
                read("j", &opened("d.bin", ExternalFiles::InFolder(firm)));
            } else {
                println!("j skipped: {} is not a folder", firm.display());
            }
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// Under the gs file-access keys an external file is read at the permitted paths (`Permitted`), the
/// folder of the input among them where a permit says so, or anywhere (`Anywhere`); a `..` is
/// walked lexically from the folder (7.11.2.2), and the gate is the text of the path, then the real
/// path of the opened handle. Layout under `R`, a real path: `R/in` is the folder; `R/in/d.bin`,
/// `R/out.bin` and `R/px/x.bin` hold the data; `R/p` and `R/in/sub` are empty folders; on Unix
/// `R/in/out.lnk` links to `../out.bin`, `R/in/up` to `..` and `R/in/pxl` to `../px`. Each message
/// names its row.
#[test]
fn external_files_under_the_gs_file_access_keys() {
    let root = std::env::temp_dir().join(format!(
        "external_files_under_the_gs_file_access_keys-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let _cleanup = Cleanup(root.clone());
    // On Windows the plain form: a specification holds no verbatim prefix.
    let root = match cfg!(windows) {
        true => root,
        false => std::fs::canonicalize(&root).unwrap(),
    };
    let folder = root.join("in");
    for at in [folder.join("sub"), root.join("p"), root.join("px")] {
        std::fs::create_dir_all(at).unwrap();
    }
    for at in [
        folder.join("d.bin"),
        root.join("out.bin"),
        root.join("px").join("x.bin"),
    ] {
        std::fs::write(at, zlib(SQUARE)).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("../out.bin", folder.join("out.lnk")).unwrap();
        symlink("..", folder.join("up")).unwrap();
        symlink("../px", folder.join("pxl")).unwrap();
    }
    let opened = |spec: &str, external_files: ExternalFiles| {
        let entries = format!("/F ({spec}) /FFilter /FlateDecode");
        let mut file = open(&content_file(entries.as_bytes(), b"junk"), Repair::off()).unwrap();
        file.set_external_files(external_files);
        file
    };
    let helper = |file: &File| {
        let parsed = file.get(ObjId::new(4, 0)).unwrap().unwrap();
        let Body::Stream(stream) = &parsed.body else {
            panic!("a stream expected");
        };
        file.external_file(&stream.dict, usize::MAX)
    };
    let refused = |row: &str, file: &File, text: String| {
        let error = decoded(file, 4)
            .err()
            .unwrap_or_else(|| panic!("{row}: data read"));
        assert_eq!(error.kind, ErrorKind::Unsupported, "{row}: {error}");
        assert!(
            error
                .message
                .ends_with(&format!("external stream file {text}")),
            "{row}: {error}"
        );
        assert_eq!(helper(file), Some(Err(text)), "{row}");
    };
    let read = |row: &str, file: &File| {
        let (out, _) = decoded(file, 4).unwrap_or_else(|error| panic!("{row}: {error}"));
        assert_eq!(out, SQUARE, "{row}");
        let helper = helper(file);
        assert!(matches!(helper, Some(Ok(_))), "{row}: {helper:?}");
    };
    let permitted = |folder: Option<std::path::PathBuf>, permits: &[(&std::path::Path, bool)]| {
        let own = folder.as_deref().map(Permit::below);
        let permits = permits.iter().map(|&(path, is_folder)| match is_folder {
            true => Permit::folder(path),
            false => Permit::file(path),
        });
        ExternalFiles::Permitted {
            permits: permits.chain(own).collect(),
            folder,
        }
    };
    let f = || Some(folder.clone());
    let anywhere = || ExternalFiles::Anywhere { folder: f() };
    let shown = |path: std::path::PathBuf| path.display().to_string();
    let outside = "outside the permitted paths";
    let up = "../out.bin";
    #[cfg(unix)]
    let absolute = shown(root.join("out.bin"));
    // l: an absolute specification of a file outside the folder, its folder permitted.
    #[cfg(unix)]
    read("l", &opened(&absolute, permitted(f(), &[(&root, true)])));
    // m: a `..` that leaves the folder, into a permitted folder.
    read("m", &opened(up, permitted(f(), &[(&root, true)])));
    // m2: a folder that holds a `..`; m3 (Unix): one whose `..` follows a link.
    let sub_up = folder.join("sub").join("..");
    read("m2", &opened(up, permitted(Some(sub_up), &[(&root, true)])));
    #[cfg(unix)]
    {
        let link_up = folder.join("pxl").join("..");
        let p = root.join("p");
        read(
            "m3",
            &opened("out.bin", permitted(Some(link_up), &[(&p, true)])),
        );
    }
    // n: outside the folder and every permit; o (Unix): a link in the folder to a file outside;
    // p: a permit whose name is a string prefix of the file's folder.
    let p = root.join("p");
    refused(
        "n",
        &opened(up, permitted(f(), &[(&p, true)])),
        format!("{}: {outside}", shown(root.join("out.bin"))),
    );
    #[cfg(unix)]
    refused(
        "o",
        &opened("out.lnk", permitted(f(), &[(&p, true)])),
        format!("{}: {outside}", shown(folder.join("out.lnk"))),
    );
    let x = shown(root.join("px").join("x.bin"));
    refused(
        "p",
        &opened("../px/x.bin", permitted(f(), &[(&p, true)])),
        format!("{x}: {outside}"),
    );
    // p2: a folder permit reads the files directly inside it, not those of its subfolders.
    refused(
        "p2",
        &opened("../px/x.bin", permitted(f(), &[(&root, true)])),
        format!("{x}: {outside}"),
    );
    // q: a file permit; r: a folder given without a trailing solidus is a file permit.
    let out = root.join("out.bin");
    read("q", &opened(up, permitted(f(), &[(&out, false)])));
    refused(
        "r",
        &opened(up, permitted(f(), &[(&root, false)])),
        format!("{}: {outside}", shown(root.join("out.bin"))),
    );
    // r2: a file that does not exist, outside every permit: the answer does not tell it.
    refused(
        "r2",
        &opened("../none.bin", permitted(f(), &[(&p, true)])),
        format!("{}: {outside}", shown(root.join("none.bin"))),
    );
    // r3: the folder of the input is not read where no permit names it.
    let alone = ExternalFiles::Permitted {
        folder: f(),
        permits: vec![Permit::file(&out)],
    };
    refused(
        "r3",
        &opened("d.bin", alone),
        format!("{}: {outside}", shown(folder.join("d.bin"))),
    );
    // s: a relative specification with no folder of the input; t (Unix): an absolute one.
    refused(
        "s",
        &opened("d.bin", permitted(None, &[(&root, true)])),
        "d.bin: relative path with no folder of the input".to_string(),
    );
    #[cfg(unix)]
    {
        read("t", &opened(&absolute, permitted(None, &[(&root, true)])));
        // u: a folder permit named through a link to it.
        let link = folder.join("up");
        read("u", &opened(up, permitted(f(), &[(&link, true)])));
    }
    // v: on macOS a permit named through the firmlink `/System/Volumes/Data`, where
    // `realpath(3)` keeps the prefix and `F_GETPATH` drops it.
    #[cfg(target_os = "macos")]
    {
        let real = std::fs::canonicalize(&root).unwrap();
        let firm = std::path::PathBuf::from(format!("/System/Volumes/Data{}", real.display()));
        if firm.is_dir() {
            read("v", &opened(up, permitted(f(), &[(&firm, true)])));
        } else {
            println!("v skipped: {} is not a folder", firm.display());
        }
    }
    // w (Unix), x: `Anywhere` reads an absolute specification and a `..` out of the folder.
    #[cfg(unix)]
    read("w", &opened(&absolute, anywhere()));
    read("x", &opened(up, anywhere()));
    // z: on Windows the 7.11.2 form `/C/…` of a drive stays an absolute path under both.
    #[cfg(windows)]
    {
        let spec = shown(root.join("out.bin"));
        let spec = match spec.split_once(":\\") {
            Some((drive, rest)) => format!("/{drive}/{}", rest.replace('\\', "/")),
            None => spec,
        };
        for setting in [permitted(f(), &[(&root, true)]), anywhere()] {
            refused(
                "z",
                &opened(&spec, setting),
                format!("{spec}: absolute path"),
            );
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails
/// first.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
