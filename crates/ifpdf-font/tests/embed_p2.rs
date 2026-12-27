//! Font embedding, part 2 — CID fonts: a Type0 with a non-embedded descendant → CIDFontType2 +
//! a subset of PDFE CJK Sans (T13).

mod embed;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use embed::*;
use ifpdf_content::{Flow, Font, Glyph, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_font::cidtable::Lists;
use ifpdf_font::embed::{Class, Limits, Reason, Report, Unavailable, run};
use ifpdf_font::{Fonts, Outline};

/// The file: 1 — catalog, 2 — pages, 3 — Type0 `/F1`, 4 — CIDFont, 5 — descriptor, then `extra`
/// from number 6, then per page — a dictionary and a content stream.
fn cid_pdf(type0: &str, child: &str, desc: &str, extra: &[String], pages: &[String]) -> Vec<u8> {
    cid_pdf_with(type0, child, desc, extra, pages, "/F1 3 0 R")
}

/// The same, the page's font resources — `fonts`.
fn cid_pdf_with(
    type0: &str,
    child: &str,
    desc: &str,
    extra: &[String],
    pages: &[String],
    fonts: &str,
) -> Vec<u8> {
    let first = 6 + extra.len();
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", first + 2 * i))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        type0.to_string(),
        child.to_string(),
        desc.to_string(),
    ];
    objects.extend(extra.iter().cloned());
    for (i, content) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 720 280] /Contents {} 0 R \
             /Resources << /Font << {fonts} >> >> >>",
            first + 2 * i + 1
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ));
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

const DESC: &str = "<< /Type /FontDescriptor /FontName /TestMincho /Flags 4 \
                    /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 \
                    /CapHeight 700 /StemV 80 >>";

fn type0(encoding: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding {encoding} \
         /DescendantFonts [4 0 R] >>"
    )
}

fn child(subtype: &str, w: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /{subtype} /BaseFont /TestMincho /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 5 0 R {w} >>"
    )
}

/// Showing codes two bytes each at sizes 6, 9, 24, 100.
fn show(codes: &[u32]) -> String {
    let hex: String = codes.iter().map(|c| format!("{c:04X}")).collect();
    lines(&format!("<{hex}> Tj"))
}

fn japan1() -> Arc<Lists> {
    ifpdf_font::cidtable::lists(b"Japan1").expect("Japan1")
}

/// The smallest Japan1 CID whose list contains `u`.
fn cid_of(u: u32) -> u32 {
    let l = japan1();
    (0..0x1_0000u32)
        .find(|&c| l.get(c).is_some_and(|x| x.contains(&u)))
        .expect("CID")
}

/// Two Japan1 CIDs with one Unicode: first those with identical lists, otherwise the second
/// contains the first one's Unicode (a `contains` search, as `cid_of`). That the substitution glyph
/// is the same for them, the test checks with the 'whole file' lever (`whole_gids`).
fn twins() -> (u32, u32) {
    let l = japan1();
    let mut same: BTreeMap<Vec<u32>, u32> = BTreeMap::new();
    for c in 1..0x1_0000u32 {
        if let Some(x) = l.get(c).filter(|x| !x.is_empty()) {
            if let Some(&a) = same.get(x) {
                return (a, c);
            }
            same.insert(x.to_vec(), c);
        }
    }
    let mut first: BTreeMap<u32, u32> = BTreeMap::new();
    for c in 1..0x1_0000u32 {
        if let Some(&u) = l.get(c).and_then(|x| x.first()) {
            first.entry(u).or_insert(c);
        }
    }
    for c in 1..0x1_0000u32 {
        let Some(x) = l.get(c) else { continue };
        if let Some(&a) = x
            .iter()
            .skip(1)
            .find_map(|u| first.get(u))
            .filter(|&&a| a != c)
        {
            return (a.min(c), a.max(c));
        }
    }
    panic!("no twins")
}

/// The unpacked stream `key` of the output's dictionary `num`; `desc` — first go into
/// `/FontDescriptor`.
fn stream_of(bytes: &[u8], num: u32, desc: bool, key: &[u8]) -> Vec<u8> {
    use std::io::Read as _;
    let doc = open(bytes);
    let value = |id: ifpdf_model::ObjId| doc.value(id).expect("object").expect("present");
    let mut d = value(ifpdf_model::ObjId::new(num, 0));
    if desc {
        let at = d
            .dict()
            .and_then(|d| d.get(b"FontDescriptor"))
            .and_then(|o| o.as_ref_id())
            .expect("FontDescriptor");
        d = value(at);
    }
    let at = d
        .dict()
        .and_then(|d| d.get(key))
        .and_then(|o| o.as_ref_id())
        .expect("reference to a stream");
    let ifpdf_model::Body::Stream(s) = &doc.get(at).expect("stream").expect("present").body else {
        panic!("not a stream");
    };
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&*s.data)
        .read_to_end(&mut out)
        .expect("FlateDecode");
    out
}

/// The glyph of CID `cid` by the `CIDToGIDMap` of the output's descendant `num`.
fn gid_in(map: &[u8], cid: u32) -> u16 {
    let at = 2 * cid as usize;
    u16::from_be_bytes([map[at], map[at + 1]])
}

/// The source glyphs of the CIDs `cids` — by the output's `CIDToGIDMap` with the 'whole file'
/// lever.
fn whole_gids(input: &[u8], cids: &[u32]) -> Vec<u16> {
    let limits = ifpdf_font::embed::Limits {
        whole_cid: true,
        ..ifpdf_font::embed::Limits::default()
    };
    let output = embed_with(input, &all(Unavailable::Fail), &limits).0;
    let map = stream_of(&output, 4, false, b"CIDToGIDMap");
    cids.iter().map(|&c| gid_in(&map, c)).collect()
}

/// The shows of page `page` (from 1): the font dictionary number, the font and the glyphs — in show
/// order.
fn shows(doc: &ifpdf_model::Document, page: usize) -> Vec<(u32, Arc<Font>, Vec<Glyph>)> {
    struct Shows(Vec<(u32, Arc<Font>, Vec<Glyph>)>);
    impl Sink for Shows {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, glyphs } = &paint.kind {
                let num = font.value.id().map_or(0, |id| id.num);
                self.0.push((num, Arc::clone(font), glyphs.to_vec()));
            }
            Flow::Continue
        }
    }
    let interpreter = Interpreter::new(doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(page).expect("page").expect("present");
    let mut sink = Shows(Vec::new());
    interpreter.run(&page, &mut sink).expect("pass");
    sink.0
}

/// (a), conditions (ii) and (iii) of the class 'subset autohinter without bytecode', on every shown
/// CID: (ii) the outline of the output glyph (embedded subset) is exactly equal to the outline of
/// the input glyph (substitution) — `Fonts::outline`, the `ifpdf-text-paths` path, without hinting,
/// the CID's glyph by the first code of the page (`Fonts::cid_code`, as in the render); (iii) the
/// width with which the output's render places the next character equals `/W` (`/DW`) of the input,
/// and the output glyph's `hmtx` is the same width in program units, rounded.
///
fn glyphs_same(name: &str, input: &[u8], output: &[u8], pages: usize) {
    let (din, dout) = (open(input), open(output));
    let limits = ifpdf_font::Limits::default();
    let lib = ifpdf_font::Library::new(&limits.freetype).expect("FreeType");
    let shape = |o: Option<Outline>| o.map(|o| (o.segments, o.points, o.bbox, o.matrix));
    let mut checked = 0usize;
    for page in 1..=pages {
        let (a, b) = (shows(&din, page), shows(&dout, page));
        assert_eq!(a.len(), b.len(), "{name}: shows on p. {page}");
        let mut fin = Fonts::new(&din, &lib, &limits).expect("Fonts of the input");
        let mut fout = Fonts::new(&dout, &lib, &limits).expect("Fonts of the output");
        for ((num, fi, gi), (num_out, fo, go)) in a.iter().zip(&b) {
            assert_eq!(num, num_out, "{name}: show font, p. {page}");
            let type0 = fi.value.dict().and_then(|d| d.get(b"Subtype")).is_some_and(
                |s| matches!(s, ifpdf_model::Object::Name(n) if n.as_bytes() == b"Type0"),
            );
            if !type0 {
                continue;
            }
            let child = child_of(output, *num);
            let prog = program(output, child);
            let upem = upem_of(&prog) as f64;
            let map = stream_of(output, child, false, b"CIDToGIDMap");
            assert_eq!(gi.len(), go.len(), "{name}: show glyphs, p. {page}");
            for (x, y) in gi.iter().zip(go) {
                let cid = x.code;
                assert_eq!(
                    (cid, x.raw, x.len),
                    (y.code, y.raw, y.len),
                    "{name}: show codes"
                );
                fin.cid_code(fi, cid, x.raw, x.len)
                    .expect("cid_code of the input");
                fout.cid_code(fo, cid, y.raw, y.len)
                    .expect("cid_code of the output");
                let oi = shape(fin.outline(fi, cid).expect("outline of the input"));
                let oo = shape(fout.outline(fo, cid).expect("outline of the output"));
                assert!(oi == oo, "{name}: (a)(ii) outline of CID {cid}, p. {page}");
                let w = fi.width(cid);
                assert_eq!(
                    fo.width(cid),
                    w,
                    "{name}: (a)(iii) render width of CID {cid}"
                );
                let gid = gid_in(&map, cid);
                if gid != 0 {
                    let w = w.expect("CID width by /W or /DW");
                    assert_eq!(
                        advance_of(&prog, usize::from(gid)) as f64,
                        (w * upem).round(),
                        "{name}: (a)(iii) hmtx of CID {cid} (GID {gid}), U = {upem}, /W {}",
                        w * 1000.0
                    );
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "{name}: (a)(ii) no shown CIDs");
}

/// (a) by pages (last — so that the rollbacks of (d) and (e) see their own check). `children` — the
/// numbers of the input dictionaries whose descendant carries the program in the output (CIDFont or
/// Type0).
fn engine_a(name: &str, input: &[u8], output: &[u8], pages: usize, children: &[u32]) {
    // (a) by pages: 0 differing, except the temporary class 'subset autohinter without bytecode':
    // the output program is a TrueType without bytecode, which `ifpdf-font` loads by the CID
    // TrueType path (CIDFontType2 + `FontFile2`) without `NO_AUTOHINT`. There is no pixel
    // threshold; the class conditions: (i) a check of the cause — the same input with the whole
    // substitution file in the output (`Limits::whole_cid`) gives 0 differing (without the check
    // there is no class); (ii) outlines and (iii) widths — `glyphs_same`, on every input. Differing
    // and far ones — as numbers on stderr. Temporary: removed when `ifpdf-font` loads CID TrueType
    // the same way as simple TrueType.
    //
    glyphs_same(name, input, output, pages);
    let free = children
        .iter()
        .all(|&c| bytecode_free(&program(output, child_of(output, c))));
    let mut whole: Option<Vec<u8>> = None;
    for page in 1..=pages {
        let mut control = false;
        for (ppi, n, far, ink) in engine_diff_page(input, output, page) {
            if n == 0 {
                continue;
            }
            eprintln!(
                "{name}: (a) class 'subset autohinter without bytecode', p. {page}, {ppi} ppi: differing {n}, distant {far}, colourant {ink}"
            );
            assert!(
                free,
                "{name}: (a) p. {page}, {ppi} ppi: {n} differing; a program with bytecode — the class does not apply"
            );
            control = true;
        }
        if control {
            let limits = ifpdf_font::embed::Limits {
                whole_cid: true,
                ..ifpdf_font::embed::Limits::default()
            };
            let whole =
                whole.get_or_insert_with(|| embed_with(input, &all(Unavailable::Fail), &limits).0);
            for (ppi, n, _, _) in engine_diff_page(input, whole, page) {
                assert_eq!(
                    n, 0,
                    "{name}: (a)(i) control 'whole file', page {page}, {ppi} ppi"
                );
            }
        }
    }
}

/// The number of the output's CIDFont: `num` itself, if it is a descendant, otherwise the first
/// `/DescendantFonts` of the Type0.
fn child_of(bytes: &[u8], num: u32) -> u32 {
    let doc = open(bytes);
    let v = doc
        .value(ifpdf_model::ObjId::new(num, 0))
        .expect("object")
        .expect("present");
    let d = v.dict().expect("dictionary");
    match d.get(b"DescendantFonts") {
        Some(ifpdf_model::Object::Array(kids)) => {
            kids[0]
                .as_ref_id()
                .expect("reference to the descendant")
                .num
        }
        _ => num,
    }
}

/// Checks (a)–(e) of the CID case (T13): the output and the report.
fn check(name: &str, input: &[u8], pages: usize, used: &[u32], empty: &[u32]) -> (Vec<u8>, Report) {
    let (output, report) = embed(input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{name}: {report:?}");
    assert_eq!(report.embedded[0].class, Class::Cjk, "{name}");
    let mut got: Vec<u32> = report
        .empty_cids
        .iter()
        .flat_map(|(_, c)| c.clone())
        .collect();
    got.sort_unstable();
    assert_eq!(got, empty, "{name}: Report.empty_cids");
    // (g) through the engine's info.
    let info = ifpdf_info::info(&open(&output), &ifpdf_info::Limits::default()).expect("info");
    let font = info
        .data
        .fonts
        .iter()
        .find(|f| f.object.as_deref() == Some("3 0"))
        .expect("Type0 in info");
    assert!(font.embedded && font.subset, "{name}: (g) info {font:?}");
    if !external_ready(name) {
        engine_a(name, input, &output, pages, &[4]);
        return (output, report);
    }
    // (b) for CID — by the report: gs 10.08.0 draws the input with its own CIDFont substitution,
    // `-sCIDFSUBSTPATH`/`-sCIDFSUBSTFONT` have no effect on a PDF input; gs opens and draws the
    // output.
    for page in 1..=pages {
        for (ppi, n, far, ink) in gs_diff_cid(name, input, &output, page) {
            eprintln!(
                "{name}: (b) by the report, p. {page}, {ppi} ppi: differing {n}, distant {far}, colourant {ink}"
            );
        }
    }
    // (v)
    assert_eq!(
        pdftotext(name, "out", &output),
        pdftotext(name, "in", input),
        "{name}: (v)"
    );
    // (g) through pdffonts.
    let base = base_font(&output, 3);
    let rows = pdffonts(name, &output);
    let row = rows.iter().find(|r| r.0 == base).expect("(g) pdffonts");
    assert_eq!(
        (row.1.as_str(), row.2.as_str(), row.3.as_str()),
        ("CID TrueType", "yes", "yes"),
        "{name}: (g) {row:?}"
    );
    // (d)
    let dir = temp_dir(&format!("{name}-src"));
    let ttf = dir.join(ifpdf_font::cjk::FILE);
    std::fs::write(&ttf, &*ifpdf_font::cjk::bytes().expect("CJK")).expect("ttf");
    let list = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut args = vec![format!("--cid=3:{}", ttf.display())];
    if !used.is_empty() {
        args.push(format!("--cids=3:{}", list(used)));
    }
    args.push(format!("--cidempty=3:{}", list(empty)));
    let (ok, text) = check_py(name, &output, &args);
    assert!(ok, "{name}: (d)\n{text}");
    // (e)
    if let Some(xml) = verapdf(name, &output) {
        let failed = vera_font_failures(&xml, &base);
        assert!(failed.is_empty(), "{name}: (e) {failed:?}");
    }
    engine_a(name, input, &output, pages, &[4]);
    (output, report)
}

#[test]
fn identity_h_two_pages() {
    let one = [cid_of(0x4E00), cid_of(0x4E8C), cid_of(0x65E5)];
    let two = [cid_of(0x672C), cid_of(0x8A9E), cid_of(0x5C71)];
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[],
        &[show(&one), show(&two)],
    );
    let mut used: Vec<u32> = one.iter().chain(&two).copied().collect();
    used.sort_unstable();
    let (output, _) = check("cid_identity_h", &input, 2, &used, &[]);
    // Non-interference: only the Type0, the descendant and the descriptor are edited (in place, T7,
    // T13).
    untouched(&input, &output, &[3, 4, 5]);
    // A repeated `run` on the output changes nothing.
    let (again, report) = embed(&output, &all(Unavailable::Fail));
    assert!(report.embedded.is_empty(), "{report:?}");
    assert_eq!(again, save(&open(&output)));
}

#[test]
fn predefined_cmap_unijis() {
    let input = cid_pdf(
        &type0("/UniJIS-UCS2-H"),
        // The descendant's `Supplement` ≤ the CMap's `Supplement` (4) — otherwise the input
        // violates 19005-2 §6.2.11.3.1.
        &child("CIDFontType0", "/DW 1000").replace("/Supplement 6", "/Supplement 4"),
        DESC,
        &[],
        &[show(&[0x4E00, 0x4E8C, 0x65E5, 0x672C])],
    );
    check("cid_unijis", &input, 1, &[], &[]);
}

#[test]
fn widths_conflict_dw_and_empty() {
    let (a, b) = twins();
    let plain = cid_of(0x5C71);
    // A CID without a list (GID = CID — an empty glyph 1…PAD of the substitution).
    let none = (23_100..30_000u32)
        .find(|c| japan1().get(*c).is_none())
        .expect("CID without a list");
    let w = format!("/DW 800 /W [{a} [1000] {b} [500]]");
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType2", &w),
        DESC,
        &[],
        &[show(&[a, b, plain, none])],
    );
    // The case condition: twins have one substitution glyph — the `/W` widths 1000 and 500 are in
    // conflict.
    let gids = whole_gids(&input, &[a, b]);
    assert!(
        gids[0] == gids[1] && gids[0] != 0,
        "twins {a}, {b}: {gids:?}"
    );
    let mut used = vec![a, b, plain, none];
    used.sort_unstable();
    check("cid_widths", &input, 1, &used, &[none]);
}

#[test]
fn vertical_identity_v() {
    let cids = [cid_of(0x4E00), cid_of(0x65E5)];
    let input = cid_pdf(
        &type0("/Identity-V"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[],
        &[show(&cids)],
    );
    check("cid_vertical", &input, 1, &cids, &[]);
}

#[test]
fn cidset_rewritten() {
    let cids = [cid_of(0x4E00), cid_of(0x4E8C)];
    let desc = DESC.replace(">>", "/CIDSet 6 0 R >>");
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        &desc,
        &["<< /Length 2 >>\nstream\n\u{0}\nendstream".to_string()],
        &[show(&cids)],
    );
    let mut used = cids.to_vec();
    used.sort_unstable();
    let (output, _) = check("cid_cidset", &input, 1, &used, &[]);
    // `CIDSet` — all CIDs that the `CIDToGIDMap` covers (ISO 19005-2 §6.2.11.4.2): bits 0…N,
    // the rest of the last byte — 0.
    let n = stream_of(&output, 4, false, b"CIDToGIDMap").len() / 2;
    let set = stream_of(&output, 4, true, b"CIDSet");
    assert_eq!(set.len(), n.div_ceil(8), "CIDSet length");
    for cid in 0..8 * set.len() {
        let bit = set[cid / 8] & (0x80 >> (cid % 8)) != 0;
        assert_eq!(bit, cid < n, "bit of CID {cid} of {n}");
    }
}

/// An embedded CMap: code 0x0001 → CID `big`, 0x0002 → CID `cid`.
fn big_cid(big: u32, cid: u32) -> Vec<u8> {
    let body = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Big def \
         1 begincodespacerange <0000> <FFFF> endcodespacerange \
         2 begincidchar <0001> {big} <0002> {cid} endcidchar \
         endcmap CMapName currentdict /CMap defineresource pop end end"
    );
    let cmap = format!(
        "<< /Type /CMap /CMapName /Big /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) \
         /Supplement 6 >> /Length {} >>\nstream\n{body}\nendstream",
        body.len() + 1
    );
    cid_pdf(
        &type0("6 0 R"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[cmap],
        &[lines("<00010002> Tj")],
    )
}

/// The CID limit: a CID above 65 535 — the font is not embedded, the reason is in the report, no
/// panic and no allocation of a `CIDToGIDMap` by the CID; the sizes of `CIDToGIDMap` and `CIDSet`
/// count into `Limits::bytes`.
#[test]
fn cid_limit() {
    let cid = cid_of(0x4E00);
    for big in [u32::MAX, 0x1_0000] {
        let input = big_cid(big, cid);
        let (output, report) = embed(&input, &all(Unavailable::Keep));
        assert!(report.embedded.is_empty(), "CID {big}: {report:?}");
        assert!(
            matches!(&report.kept[..], [k] if matches!(&k.reason, Reason::Subset(w) if w.contains(&big.to_string()))),
            "CID {big}: {report:?}"
        );
        assert_eq!(
            output,
            save(&open(&input)),
            "CID {big}: the document unchanged"
        );
        let mut doc = open(&input);
        assert!(run(&mut doc, &all(Unavailable::Fail), &Limits::default()).is_err());
        assert_eq!(
            save(&doc),
            save(&open(&input)),
            "CID {big}: the document unchanged"
        );
    }
    // At the limit — it is embedded; the byte limit: program + `CIDToGIDMap` (2 bytes per CID 0…N)
    // + `CIDSet` (a bit per CID 0…N).
    let input = big_cid(0xFFFF, cid);
    let (_, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
    let need = report.embedded[0].bytes as u64 + 2 * 0x1_0000 + 0x1_0000 / 8;
    for (bytes, ok) in [(need - 1, false), (need, true)] {
        let limits = Limits {
            bytes,
            ..Limits::default()
        };
        let mut doc = open(&input);
        let got = run(&mut doc, &all(Unavailable::Fail), &limits);
        assert_eq!(got.is_ok(), ok, "limit {bytes}: {got:?}");
        if !ok {
            assert_eq!(got.unwrap_err().code, ifpdf_font::embed::LIMIT);
        }
    }
}

/// An embedded CMap: codes 0x0041 and 0x0042 — one CID 100; `ToUnicode` — different characters.
fn hinted(pages: &[String]) -> Vec<u8> {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
                /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 0 >> def\n\
                /CMapName /Test-H def /CMapType 1 def\n\
                1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
                2 begincidchar <0041> 100 <0042> 100 endcidchar\n\
                endcmap CMapName currentdict /CMap defineresource pop end end";
    let tu = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
              /CMapName /T def /CMapType 2 def\n\
              1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              2 beginbfchar <0041> <4E00> <0042> <4E8C> endbfchar\n\
              endcmap CMapName currentdict /CMap defineresource pop end end";
    let type0 = "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding 6 0 R \
                 /ToUnicode 7 0 R /DescendantFonts [4 0 R] >>";
    let stream = |s: &str| format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len() + 1);
    cid_pdf(
        type0,
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[stream(cmap), stream(tu)],
        pages,
    )
}

#[test]
fn glyph_by_first_code_per_page() {
    // One page: the render holds the glyph of CID 100 by the first code — it is embedded.
    let input = hinted(&[show(&[0x41, 0x42])]);
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
    for (ppi, n, _, _) in engine_diff_page(&input, &output, 1) {
        assert_eq!(n, 0, "(a) {ppi} ppi");
    }
    // Two pages with different first codes: the glyph of CID 100 is not a function of CID → `cmap`.
    let input = hinted(&[show(&[0x41]), show(&[0x42])]);
    let (_, report) = embed(&input, &all(Unavailable::Keep));
    assert!(report.embedded.is_empty(), "{report:?}");
    assert_eq!(report.kept.len(), 1, "{report:?}");
    assert_eq!(report.kept[0].reason, Reason::Cmap);
}

/// A shared descendant of two Type0 with different sets of glyphs — each gets a copy (T7, T13): the
/// input's descendant and descriptor are untouched, two programs.
#[test]
fn shared_child_copies() {
    let (a, b) = (cid_of(0x4E00), cid_of(0x65E5));
    let second = "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding /Identity-H \
                  /DescendantFonts [4 0 R] >>"
        .to_string();
    let content =
        format!("BT /F1 24 Tf 20 200 Td <{a:04X}> Tj ET BT /F2 24 Tf 20 100 Td <{b:04X}> Tj ET");
    let input = cid_pdf_with(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[second],
        &[content],
        "/F1 3 0 R /F2 6 0 R",
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 2, "{report:?}");
    assert_eq!(report.programs, 2, "{report:?}");
    untouched(&input, &output, &[3, 6]);
    let (c3, c6) = (child_of(&output, 3), child_of(&output, 6));
    assert!(
        c3 != 4 && c6 != 4 && c3 != c6,
        "copies of the descendant: {c3}, {c6}"
    );
    engine_a("cid_shared", &input, &output, 1, &[3, 6]);
}

#[test]
fn determinism_two_processes_cid() {
    let input = || {
        let (a, b) = twins();
        cid_pdf(
            &type0("/Identity-H"),
            &child(
                "CIDFontType2",
                &format!("/DW 800 /W [{a} [1000] {b} [500]]"),
            ),
            DESC,
            &[],
            &[show(&[a, b, cid_of(0x4E00)]), show(&[cid_of(0x672C)])],
        )
    };
    if let Some(path) = std::env::var_os("S158_DETERMINISM_CID_OUT") {
        let (output, _) = embed(&input(), &all(Unavailable::Fail));
        std::fs::write(path, output).expect("write");
        return;
    }
    let dir = temp_dir("determinism-cid");
    let mut outs = Vec::new();
    for k in 0..2 {
        let path = dir.join(format!("out{k}.pdf"));
        let status = std::process::Command::new(std::env::current_exe().expect("test"))
            .args(["--exact", "determinism_two_processes_cid", "--nocapture"])
            .env("S158_DETERMINISM_CID_OUT", &path)
            .status()
            .expect("process");
        assert!(status.success());
        outs.push(std::fs::read(&path).expect("output"));
    }
    assert_eq!(outs[0], outs[1]);
    let (_, report) = embed(&input(), &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
}

/// A broken CID input: an error or 'leave', no panic; on an error the document is as before.
#[test]
fn bombs_cid() {
    let cid = cid_of(0x4E00);
    let ok_child = child("CIDFontType2", "/DW 1000");
    let cases: Vec<(String, String, String)> = vec![
        // A Type0 without descendants and with a descendant of the wrong type.
        (
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H >>".into(),
            ok_child.clone(),
            show(&[cid]),
        ),
        (
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
             /DescendantFonts [5 0 R] >>"
                .into(),
            ok_child.clone(),
            show(&[cid]),
        ),
        (
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
             /DescendantFonts 4 0 R >>"
                .into(),
            ok_child.clone(),
            show(&[cid]),
        ),
        // `/W` with a range up to 2^32 − 1 and nested garbage.
        (
            type0("/Identity-H"),
            child("CIDFontType2", "/W [0 4294967295 500 1 [/A (b) -7]]"),
            show(&[cid]),
        ),
        // An unknown CMap, an unknown `Ordering`, an odd string length.
        (type0("/NoSuch-H"), ok_child.clone(), show(&[cid])),
        (
            type0("/Identity-H"),
            ok_child.replace("(Japan1)", "(Nope)"),
            show(&[cid]),
        ),
        (type0("/Identity-H"), ok_child.clone(), lines("<4E0000> Tj")),
        // The input's `CIDToGIDMap` — a name other than `Identity` and a broken stream instead of a
        // descriptor.
        (
            type0("/Identity-H"),
            child("CIDFontType2", "/CIDToGIDMap /Foo"),
            show(&[cid]),
        ),
    ];
    for (i, (t0, ch, content)) in cases.iter().enumerate() {
        let input = cid_pdf(t0, ch, DESC, &[], std::slice::from_ref(content));
        for order in [all(Unavailable::Keep), all(Unavailable::Fail)] {
            let mut doc = open(&input);
            if run(&mut doc, &order, &Limits::default()).is_err() {
                assert_eq!(
                    save(&doc),
                    save(&open(&input)),
                    "case {i}: the document unchanged"
                );
            }
        }
    }
}

/// The file's object numbers unreachable from the trailer.
fn unreachable(bytes: &[u8]) -> Vec<u32> {
    use ifpdf_model::Object;
    fn refs(o: &Object, out: &mut Vec<ifpdf_model::ObjId>) {
        match o {
            Object::Ref(id) => out.push(*id),
            Object::Array(a) => a.iter().for_each(|o| refs(o, out)),
            Object::Dict(d) => d.iter().for_each(|(_, v)| refs(v, out)),
            _ => {}
        }
    }
    let doc = open(bytes);
    let mut stack = Vec::new();
    refs(&Object::Dict(doc.store().trailer().clone()), &mut stack);
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id.num) {
            continue;
        }
        let Some(p) = doc.get(id).expect("object") else {
            continue;
        };
        match &p.body {
            ifpdf_model::Body::Object(o) => refs(o, &mut stack),
            ifpdf_model::Body::Stream(s) => refs(&Object::Dict(s.dict.clone()), &mut stack),
        }
    }
    objects(bytes)
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| !seen.contains(n))
        .collect()
}

/// The same characters through `UniGB-UCS2-H` and `GBK-EUC-H` (1 and 2 bytes) — the first has a
/// `ToUnicode` with two-byte spaces, the second has no `ToUnicode` (§9.10.3).
#[test]
fn tounicode_only_full_two_byte_cmap() {
    let gb1 = |encoding: &str, content: String| {
        cid_pdf(
            &type0(encoding),
            &child("CIDFontType0", "/DW 1000")
                .replace("(Japan1) /Supplement 6", "(GB1) /Supplement 2"),
            DESC,
            &[],
            &[content],
        )
    };
    let ucs2_in = gb1("/UniGB-UCS2-H", show(&[0x4E00, 0x4E8C]));
    let gbk_in = gb1("/GBK-EUC-H", lines("<D2BBB6FE> Tj"));
    let (ucs2, r1) = embed(&ucs2_in, &all(Unavailable::Fail));
    let (gbk, r2) = embed(&gbk_in, &all(Unavailable::Fail));
    assert_eq!(
        (r1.embedded.len(), r2.embedded.len()),
        (1, 1),
        "{r1:?} {r2:?}"
    );
    let cmap = String::from_utf8(stream_of(&ucs2, 3, false, b"ToUnicode")).expect("text");
    let spaces = cmap
        .split("begincodespacerange\n")
        .nth(1)
        .and_then(|r| r.split("endcodespacerange").next())
        .expect("code spaces");
    assert!(
        !spaces.is_empty() && spaces.lines().all(|l| l.len() == "<0000> <FFFF>".len()),
        "{cmap}"
    );
    let doc = open(&gbk);
    let font = doc
        .value(ifpdf_model::ObjId::new(3, 0))
        .expect("object")
        .expect("present");
    assert!(
        !font.dict().expect("dictionary").contains_key(b"ToUnicode"),
        "GBK-EUC-H: ToUnicode with a single <0000> <FFFF> disagrees with the encoding"
    );
    engine_a("cid_gbk", &gbk_in, &gbk, 1, &[3]);
}

/// The written `/ToUnicode` gives a CID its text, as the source has it by ISO 32000-2 §9.10.2:
/// U+2015 for Japan1 CID 7892, not U+FE31, through which its glyph was found.
#[test]
fn tounicode_is_the_text_of_the_cid() {
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType0", "/DW 1000"),
        DESC,
        &[],
        &[show(&[7892])],
    );
    let (out, _) = embed(&input, &all(Unavailable::Fail));
    let cmap = String::from_utf8(stream_of(&out, 3, false, b"ToUnicode")).expect("text");
    assert!(cmap.contains("<1ED4> <2015>\n"), "{cmap}");
}

/// A shared descendant of two Type0 with identical glyphs — edited in place once; no new
/// objects without references.
#[test]
fn shared_child_same_glyphs() {
    let a = cid_of(0x4E00);
    let content =
        format!("BT /F1 24 Tf 20 200 Td <{a:04X}> Tj ET BT /F2 24 Tf 20 100 Td <{a:04X}> Tj ET");
    let input = cid_pdf_with(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[type0("/Identity-H")],
        &[content],
        "/F1 3 0 R /F2 6 0 R",
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 2, "{report:?}");
    assert_eq!(report.programs, 1, "{report:?}");
    assert_eq!((child_of(&output, 3), child_of(&output, 6)), (4, 4));
    untouched(&input, &output, &[3, 4, 5, 6]);
    assert_eq!(unreachable(&output), Vec::<u32>::new());
    assert_eq!(report.unreachable, 0, "{report:?}");
    engine_a("cid_shared_same", &input, &output, 1, &[3, 6]);
}

/// `DescendantFonts` as an indirect array — as many unreachable ones in the report as the walk
/// from the trailer gives.
#[test]
fn indirect_descendants_unreachable() {
    let input = cid_pdf(
        &type0("/Identity-H").replace("[4 0 R]", "6 0 R"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &["[4 0 R]".to_string()],
        &[show(&[cid_of(0x4E00)])],
    );
    assert_eq!(unreachable(&input), Vec::<u32>::new());
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
    let lost = unreachable(&output);
    assert!(!lost.is_empty());
    assert_eq!(report.unreachable, lost.len(), "{lost:?}");
}
