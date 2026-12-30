//! The pages come from the builders of `standard/{colour,image,annot,pattern,form,t3,blend}.rs`,
//! one page per cell, 16 × 16 pt, the object on the square 2…14 pt and nothing else. Each page
//! renders at 72 ppi with the `Options` defaults (the plates); a colour row renders again on the
//! process RGB target. The cells that do not yet meet their expectation are the rows of
//! `standard/open-P3{b,…,i}.tsv`, one per piece. Expectations: `marks` and `none`, each optionally
//! `:<code>`; `object:<clause>`, the object not drawn with its `pdf.content` note;
//! `eq:<twin>[:<code>[:!<text>]]`, no note with the text; a second one after ` process=` for the
//! RGB target. A note of a forbidden row names the row's clause.
//!
//!
//!
//! `STANDARD_PIECE=P3x`: a closed row of another piece's open file is a warning, not an error; a
//! name with no open file is an error.
//! `STANDARD_DUMP=<folder>` with the ignored `dump_pages`: every page as `<cell>.pdf` (the
//! generator of the gs measurement).
mod common;

mod standard {
    pub mod annot;
    pub mod blend;
    pub mod colour;
    pub mod form;
    pub mod image;
    pub mod ops;
    pub mod pattern;
    pub mod t3;
}

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, Samples};

/// One page of the table: the cell id and the file.
pub struct Page {
    pub cell: String,
    pub pdf: Vec<u8>,
}

/// The media box of every page.
pub const MEDIA: &str = "0 0 16 16";

/// The object's square: every builder paints it, and only it.
pub const SQUARE: &str = "2 2 12 12 re";

/// Object bodies from number 5 (the numbering of [`common::Pdf`]).
#[derive(Default)]
pub struct Objs(pub Vec<Vec<u8>>);

impl Objs {
    /// Adds an object; its reference.
    pub fn add(&mut self, body: Vec<u8>) -> String {
        self.0.push(body);
        format!("{} 0 R", 4 + self.0.len())
    }
}

/// A page from its parts: resources (without `<< >>`), content, objects, extra page keys and
/// catalog keys.
pub fn page(cell: String, resources: &str, content: &[u8], objs: Objs, page: &str) -> Page {
    let mut pdf = common::Pdf::new(MEDIA, "");
    pdf.content = content.to_vec();
    pdf.resources = resources.into();
    pdf.objects = objs.0;
    if !page.is_empty() {
        pdf.page = format!("{} {page}", pdf.page);
    }
    Page {
        cell,
        pdf: pdf.bytes(),
    }
}

/// Every page of the table.
fn pages() -> Vec<Page> {
    let mut out = standard::colour::pages();
    out.extend(standard::image::pages());
    out.extend(standard::annot::pages());
    out.extend(standard::pattern::pages());
    out.extend(standard::form::pages());
    out.extend(standard::t3::pages());
    out.extend(standard::t3::paints());
    out.extend(standard::t3::transparency());
    out.extend(standard::t3::parts());
    out.extend(standard::t3::masks());
    out.extend(standard::blend::pages());
    out.extend(standard::ops::pages());
    out
}

/// An expectation of a row.
#[derive(Clone, Debug)]
enum Expect {
    /// Marks, and with a code its warning.
    Marks(Option<String>),
    /// No marks, and with a code its warning.
    None(Option<String>),
    /// The object left out, the note of the code (`pdf.content` where none) naming the clause.
    Object(String, Option<String>),
    Eq(String, Option<String>),
}

fn expect_of(text: &str) -> Result<Expect, String> {
    if text == "marks" {
        return Ok(Expect::Marks(None));
    }
    if let Some(code) = text.strip_prefix("marks:") {
        return Ok(Expect::Marks(Some(code.to_string())));
    }
    if text == "none" {
        return Ok(Expect::None(None));
    }
    if let Some(code) = text.strip_prefix("none:") {
        return Ok(Expect::None(Some(code.to_string())));
    }
    if let Some(rest) = text.strip_prefix("object:") {
        let mut parts = rest.splitn(2, ':');
        let clause = parts.next().unwrap_or_default().to_string();
        return Ok(Expect::Object(clause, parts.next().map(str::to_string)));
    }
    if let Some(rest) = text.strip_prefix("eq:") {
        let mut parts = rest.splitn(2, ':');
        let twin = parts.next().unwrap_or_default().to_string();
        return Ok(Expect::Eq(twin, parts.next().map(str::to_string)));
    }
    Err(format!("unknown expectation {text:?}"))
}

/// A row of `cells.tsv`.
struct Row {
    plates: Expect,
    process: Expect,
    /// The clause of a forbidden row: its note names it.
    clause: Option<String>,
}

/// A row of an open file.
struct Open {
    piece: &'static str,
    refusal: Option<String>,
}

const CELLS: &str = include_str!("standard/cells.tsv");
const OPEN: [(&str, &str); 8] = [
    ("P3b", include_str!("standard/open-P3b.tsv")),
    ("P3c", include_str!("standard/open-P3c.tsv")),
    ("P3d", include_str!("standard/open-P3d.tsv")),
    ("P3e", include_str!("standard/open-P3e.tsv")),
    ("P3f", include_str!("standard/open-P3f.tsv")),
    ("P3g", include_str!("standard/open-P3g.tsv")),
    ("P3h", include_str!("standard/open-P3h.tsv")),
    ("P3i", include_str!("standard/open-P3i.tsv")),
];

/// The data lines of a TSV after its header.
fn lines(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
}

fn rows(bad: &mut Vec<String>) -> BTreeMap<String, Row> {
    let mut out = BTreeMap::new();
    for cols in lines(CELLS) {
        if cols.len() != 6 {
            bad.push(format!("cells.tsv: not 6 columns: {cols:?}"));
            continue;
        }
        let (first, second) = match cols[5].split_once(" process=") {
            Some((a, b)) => (a, Some(b)),
            None => (cols[5], None),
        };
        let plates = expect_of(first);
        let process = second.map_or_else(|| plates.clone(), expect_of);
        match (plates, process) {
            (Ok(plates), Ok(process)) => {
                let clause = (cols[3] == "forbidden").then(|| cols[4].to_string());
                let row = Row {
                    plates,
                    process,
                    clause,
                };
                if out.insert(cols[0].to_string(), row).is_some() {
                    bad.push(format!("cells.tsv: {} twice", cols[0]));
                }
            }
            (a, b) => bad.push(format!("cells.tsv: {}: {a:?} {b:?}", cols[0])),
        }
    }
    out
}

fn opens(bad: &mut Vec<String>) -> BTreeMap<String, Open> {
    let mut out = BTreeMap::new();
    for (piece, text) in OPEN {
        for cols in lines(text) {
            if cols.len() != 3 {
                bad.push(format!("open-{piece}.tsv: not 3 columns: {cols:?}"));
                continue;
            }
            let refusal = (cols[1] != "-").then(|| cols[1].to_string());
            if let Some(old) = out.insert(cols[0].to_string(), Open { piece, refusal }) {
                bad.push(format!(
                    "cell {} sits in two open files: open-{} and open-{piece}",
                    cols[0], old.piece
                ));
            }
        }
    }
    out
}

/// The render target of a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Plates,
    Rgb,
}

/// What a render gives: the planes by name, the warning codes and texts and the records of what
/// it left out, or the error.
#[derive(Clone, Debug)]
struct Out {
    planes: Vec<(Vec<u8>, Vec<u16>)>,
    warnings: Vec<(&'static str, String)>,
    omitted: ifpdf_render::Omissions,
}

fn options(target: Target) -> Options {
    let mut options = Options::new(72);
    if target == Target::Rgb {
        options.profiles = ifpdf_render::Profiles::new(
            Arc::from(common::GREY),
            Arc::from(common::SRGB),
            Arc::from(common::ISOCOATED),
            Arc::from(common::SRGB),
        );
        options.process = ifpdf_render::Process::Rgb;
    }
    options
}

fn run(pdf: &[u8], options: &Options) -> Result<Out, String> {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &Limits::default())
        .map_err(|e| format!("open: {}: {}", e.kind.code(), e.message))?;
    let page = match doc.page(1) {
        Some(Ok(page)) => page,
        Some(Err(e)) => return Err(format!("page: {}: {}", e.kind.code(), e.message)),
        None => return Err("no page 1".into()),
    };
    let rendered = ifpdf_render::render(&doc, &page, options).map_err(|e| e.to_string())?;
    let planes = rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                Samples::U8(v) => v.iter().map(|&s| u16::from(s)).collect(),
                Samples::U16(v) => v.clone(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .collect();
    let warnings = rendered
        .warnings
        .iter()
        .chain(&rendered.repairs)
        .map(|w| (w.code, w.text.clone()))
        .collect();
    Ok(Out {
        planes,
        warnings,
        omitted: rendered.omitted,
    })
}

/// The blank value of the plane `name` on a target: that of the blank page, else 0.
fn blank_value(blank: &Out, name: &[u8]) -> u16 {
    blank
        .planes
        .iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, s)| s.first().copied())
        .unwrap_or(0)
}

fn is_blank(out: &Out, blank: &Out) -> bool {
    out.planes.iter().all(|(name, samples)| {
        let value = blank_value(blank, name);
        samples.iter().all(|&s| s == value)
    })
}

/// The planes of `a` and `b` agree within 1 (a plane absent on one side is blank there).
fn same(a: &Out, b: &Out, blank: &Out) -> Result<(), String> {
    let names: BTreeSet<&Vec<u8>> = a.planes.iter().chain(&b.planes).map(|(n, _)| n).collect();
    for name in names {
        let value = blank_value(blank, name);
        let of = |out: &Out| {
            out.planes
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, s)| s.clone())
        };
        let (sa, sb) = (of(a), of(b));
        let len = sa.as_ref().or(sb.as_ref()).map_or(0, Vec::len);
        let sa = sa.unwrap_or_else(|| vec![value; len]);
        let sb = sb.unwrap_or_else(|| vec![value; len]);
        if sa.len() != sb.len() {
            return Err(format!(
                "plane {} sizes differ",
                String::from_utf8_lossy(name)
            ));
        }
        if let Some((k, (x, y))) = sa
            .iter()
            .zip(&sb)
            .enumerate()
            .find(|(_, (x, y))| x.abs_diff(**y) > 1)
        {
            return Err(format!(
                "plane {} differs at sample {k}: {x} against {y}",
                String::from_utf8_lossy(name)
            ));
        }
    }
    Ok(())
}

/// Whether `got` meets `expect` on a target: `Ok`, or the reason it misses.
fn meets(
    got: &Result<Out, String>,
    expect: &Expect,
    twin: Option<&Result<Out, String>>,
    blank: &Out,
    clause: Option<&str>,
) -> Result<(), String> {
    let out = got.as_ref().map_err(|e| format!("refuses: {e}"))?;
    let warned = |code: &str, text: Option<&str>| {
        out.warnings
            .iter()
            .any(|(c, t)| *c == code && text.is_none_or(|text| t.contains(text)))
    };
    let noted = |code: &Option<String>| {
        let Some(code) = code else { return Ok(()) };
        let (code, absent) = match code.split_once(":!") {
            Some((code, absent)) => (code, Some(absent)),
            None => (code.as_str(), None),
        };
        if !warned(code, clause) {
            return Err(match clause {
                Some(clause) => format!("no {code} warning naming {clause}"),
                None => format!("no {code} warning"),
            });
        }
        match absent.filter(|absent| out.warnings.iter().any(|(_, t)| t.contains(absent))) {
            Some(absent) => Err(format!("a warning naming {absent}")),
            None => Ok(()),
        }
    };
    let drawn = match expect {
        Expect::Marks(_) if is_blank(out, blank) => Err("blank, marks expected".into()),
        Expect::Marks(code) => noted(code),
        Expect::None(code) if is_blank(out, blank) => noted(code),
        Expect::None(_) => Err("marks, none expected".into()),
        Expect::Object(clause, code) => {
            let code = code.as_deref().unwrap_or("pdf.content");
            if !is_blank(out, blank) {
                Err("the object is drawn".into())
            } else if !warned(code, Some(clause)) {
                Err(format!("no {code} warning naming {clause}"))
            } else {
                Ok(())
            }
        }
        Expect::Eq(name, code) => {
            let twin = match twin {
                Some(Ok(twin)) => twin,
                Some(Err(e)) => return Err(format!("twin {name} refuses: {e}")),
                None => return Err(format!("twin {name} not rendered")),
            };
            same(out, twin, blank).map_err(|e| format!("differs from {name}: {e}"))?;
            noted(code)
        }
    };
    drawn?;
    // The records: the object of an `object:` row is left out, every record naming the row's
    // clause and whole, except a Text record of a glyph's inner site (the show is drawn in
    // part); any other row leaves nothing out but a soft or image mask (`mask_dropped`, in
    // part).
    let set = &out.omitted;
    let none = set.list.is_empty() && set.more.is_empty();
    match expect {
        Expect::Object(clause, _) => {
            let named = format!("ISO 32000-2 {clause}");
            let whole =
                |r: &ifpdf_render::Omitted| r.whole || r.kind == ifpdf_render::Painted::Text;
            match set
                .list
                .iter()
                .find(|r| !whole(r) || r.clause != Some(named.as_str()))
            {
                _ if none => Err(format!("no record; notes {:?}", out.warnings)),
                Some(r) => Err(format!(
                    "a record {} {:?}, whole {}",
                    r.reason, r.clause, r.whole
                )),
                None => Ok(()),
            }
        }
        _ => {
            let mask = |r: &ifpdf_render::Omitted| r.reason == "mask_dropped" && !r.whole;
            let masks = set.more.keys().all(|reason| *reason == "mask_dropped");
            if set.list.iter().all(mask) && masks {
                Ok(())
            } else {
                Err(format!("records, none expected: {set:?}"))
            }
        }
    }
}

/// Renders the jobs over threads; the results in job order.
fn render_all(jobs: &[(usize, Target)], pages: &[Page]) -> Vec<Result<Out, String>> {
    let plates = options(Target::Plates);
    let rgb = options(Target::Rgb);
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(8);
    let mut results: Vec<(usize, Result<Out, String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(index, target)) = jobs.get(at) else {
                            break;
                        };
                        let options = if target == Target::Rgb { &rgb } else { &plates };
                        done.push((at, run(&pages[index].pdf, options)));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("a render thread panicked"))
            .collect()
    });
    results.sort_by_key(|(at, _)| *at);
    results.into_iter().map(|(_, r)| r).collect()
}

/// The targets of a cell: a colour row renders on both.
fn targets(cell: &str) -> &'static [Target] {
    // `t3.`: `Plates` draws a glyph without the compositor, `Rgb` with it.
    if cell.starts_with("col.") || cell.starts_with("t3.") {
        &[Target::Plates, Target::Rgb]
    } else {
        &[Target::Plates]
    }
}

#[test]
fn standard_table() {
    let started = std::time::Instant::now();
    let mut bad = Vec::new();
    let mut warn = Vec::new();
    let rows = rows(&mut bad);
    let opens = opens(&mut bad);
    let piece = std::env::var("STANDARD_PIECE").ok();
    if let Some(piece) = &piece
        && !OPEN.iter().any(|(name, _)| name == piece)
    {
        bad.push(format!(
            "STANDARD_PIECE={piece} names no piece with an open file"
        ));
    }
    let pages = pages();
    let mut index = BTreeMap::new();
    for (k, page) in pages.iter().enumerate() {
        if index.insert(page.cell.clone(), k).is_some() {
            bad.push(format!("builder cell {} twice", page.cell));
        }
    }
    for cell in index.keys() {
        if !rows.contains_key(cell) {
            bad.push(format!(
                "lookup miss: builder cell {cell} has no cells.tsv row"
            ));
        }
    }
    for (cell, row) in &rows {
        if !index.contains_key(cell) {
            bad.push(format!("lookup miss: cells.tsv row {cell} has no builder"));
        }
        for expect in [&row.plates, &row.process] {
            if let Expect::Eq(twin, _) = expect
                && !index.contains_key(twin)
            {
                bad.push(format!("cell {cell}: unknown twin {twin}"));
            }
        }
    }
    for cell in opens.keys() {
        if !rows.contains_key(cell) {
            bad.push(format!("open entry names an unknown cell {cell}"));
        }
    }
    let blank_pdf = page("blank".into(), "", b"", Objs::default(), "");
    let blanks: Vec<Page> = vec![blank_pdf];
    let blank = render_all(&[(0, Target::Plates), (0, Target::Rgb)], &blanks);
    let (Ok(blank_plates), Ok(blank_rgb)) = (&blank[0], &blank[1]) else {
        panic!("the blank page refuses: {blank:?}");
    };
    let jobs: Vec<(usize, Target)> = index
        .iter()
        .filter(|(cell, _)| rows.contains_key(*cell))
        .flat_map(|(cell, &k)| targets(cell).iter().map(move |&t| (k, t)))
        .collect();
    let results = render_all(&jobs, &pages);
    let got: BTreeMap<(usize, Target), &Result<Out, String>> =
        jobs.iter().copied().zip(&results).collect();
    for (cell, row) in &rows {
        let Some(&k) = index.get(cell) else { continue };
        let mut misses = Vec::new();
        for &target in targets(cell) {
            let (expect, blank) = match target {
                Target::Plates => (&row.plates, blank_plates),
                Target::Rgb => (&row.process, blank_rgb),
            };
            let twin = match expect {
                Expect::Eq(twin, _) => index
                    .get(twin)
                    .and_then(|&t| got.get(&(t, target)).copied()),
                _ => None,
            };
            let clause = row.clause.as_deref();
            if let Err(reason) = meets(got[&(k, target)], expect, twin, blank, clause) {
                misses.push((target, reason));
            }
        }
        match (opens.get(cell), misses.is_empty()) {
            (None, true) => {}
            (None, false) => {
                for (target, reason) in misses {
                    bad.push(format!("FAIL\t{cell}\t{target:?}\t{reason}"));
                }
            }
            (Some(open), true) => {
                let text = format!(
                    "cell {cell} is closed: delete its open row (open-{}.tsv)",
                    open.piece
                );
                match &piece {
                    Some(piece) if piece != open.piece => warn.push(text),
                    _ => bad.push(text),
                }
            }
            (Some(open), false) => match &open.refusal {
                Some(refusal) => {
                    let held = misses
                        .iter()
                        .any(|(_, r)| r.starts_with("refuses: ") && r.contains(refusal.as_str()));
                    if !held {
                        bad.push(format!(
                            "cell {cell}: open with refusal {refusal:?}, but: {misses:?}"
                        ));
                    }
                }
                None => {
                    if misses.iter().any(|(_, r)| r.starts_with("refuses: ")) {
                        bad.push(format!("cell {cell}: open as rendering, but: {misses:?}"));
                    }
                }
            },
        }
    }
    for line in &warn {
        eprintln!("warning: {line}");
    }
    let spent = started.elapsed();
    eprintln!(
        "standard: {} cells, {} renders, {:.1} s",
        rows.len(),
        jobs.len(),
        spent.as_secs_f64()
    );
    assert!(
        spent.as_secs() <= 120,
        "the table took {spent:?}: over 120 s"
    );
    assert!(
        bad.is_empty(),
        "{} failures:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The pages into `STANDARD_DUMP` as `<cell>.pdf` (the gs measurement of the table).
#[test]
#[ignore]
fn dump_pages() {
    let dir = std::env::var_os("STANDARD_DUMP").expect("STANDARD_DUMP names the folder");
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the dump folder");
    for page in pages() {
        let path = dir.join(format!("{}.pdf", page.cell));
        std::fs::write(&path, &page.pdf).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
}

/// The filter and codec axes are exhaustive matches over the engine's own enums: a new variant
/// fails to compile until it has its rows, and every row it names exists.
#[test]
fn axes_have_rows() {
    let cells: BTreeSet<String> = pages().into_iter().map(|p| p.cell).collect();
    let mut missing = Vec::new();
    for rows in standard::image::FILTERS
        .iter()
        .map(|&f| standard::image::filter_rows(f))
        .chain(
            standard::image::CODECS
                .iter()
                .map(|&c| standard::image::codec_rows(c)),
        )
        .chain(
            standard::annot::SUBTYPES
                .iter()
                .map(|s| vec![format!("ann.noap17.{s}")]),
        )
    {
        missing.extend(rows.into_iter().filter(|r| !cells.contains(r)));
    }
    let _: fn(&ifpdf_content::ColorSpace) -> &'static [standard::colour::M] =
        standard::colour::members_of;
    for member in standard::colour::MEMBERS {
        let id = format!("col.fill.{}", member.id());
        if !cells.contains(&id) {
            missing.push(id);
        }
    }
    assert!(missing.is_empty(), "axis rows without a page: {missing:?}");
}
