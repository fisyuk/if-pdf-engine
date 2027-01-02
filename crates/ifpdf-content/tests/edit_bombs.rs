//! The overlay bombs (`place`) are in the product, `pdfe-overlay/tests/bombs.rs`. Release only,
//! one at a time: `cargo test --release -p ifpdf-content --features probes --test edit_bombs --
//! --ignored --exact <name>`; the peak memory is `/usr/bin/time -l` on the test binary with the
//! same filter.
//!
//!
//!
//!
//!
use std::collections::BTreeSet;
use std::time::Instant;

use ifpdf_content::edit::annots::{self, Annotations, Purpose, Types, unlink};
use ifpdf_content::edit::{Rewrite, Scope, isolate, plan_pages, resolve_dict, taken_names};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_cos::testing::zlib;
use ifpdf_model::{Bytes, Category, Document, EditOptions, Limits, Object, SaveOptions};
use ifpdf_model::{ErrorKind, ObjId};

/// A PDF 1.7 from the bodies of objects 1…n in order (the number = the place + 1); a body is
/// written straight into the output, without intermediate copies.
fn file(count: u32, body: impl Fn(u32, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::with_capacity(count as usize);
    for number in 1..=count {
        offsets.push(out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        body(number, &mut out);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", count + 1).as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            count + 1
        )
        .as_bytes(),
    );
    out
}

fn stream_into(out: &mut Vec<u8>, dict: &str, data: &[u8]) {
    out.extend_from_slice(format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
}

fn open(bytes: Vec<u8>) -> Document {
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    Document::open(Bytes::from(bytes), &limits).expect("the file opens")
}

/// A document of `pages` pages under one node: 1 the catalog, 2 the node, 3… the pages (the
/// dictionary is `page(k)`), then `rest` objects (`body(number, k)`, k from 0).
fn many(
    pages: u32,
    rest: u32,
    page: impl Fn(u32) -> String,
    body: impl Fn(u32, u32, &mut Vec<u8>),
) -> Vec<u8> {
    file(2 + pages + rest, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => {
            out.extend_from_slice(b"<< /Type /Pages /Kids [");
            for k in 0..pages {
                out.extend_from_slice(format!("{} 0 R ", 3 + k).as_bytes());
            }
            out.extend_from_slice(format!("] /Count {pages} >>").as_bytes());
        }
        n if n < 3 + pages => out.extend_from_slice(page(n - 3).as_bytes()),
        n => body(n, n - 3 - pages, out),
    })
}

/// 270 pages of 1 MiB of their own content (together more than the 256 MiB unpacking budget): the
/// isolation plan with the taken names (as for an overlay on top) and the taken names alone (as for
/// one below) for all pages in one call and `Rewrite` with an edit in each part in one `apply`:
/// `Ok`: the budget is per page and per stream, as in the interpreter. The file is without
/// compression (283 MB), the document parse limits are `file_bytes` 1 GiB. The same case with
/// `place` is in the product.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn plan_and_rewrite_on_270_pages_of_1_mib() {
    const PAGES: u32 = 270;
    const UNIT: &[u8] = b"0 0 10 10 re f\n";
    let data = UNIT.repeat((1 << 20) / UNIT.len() + 1);
    let bytes = many(
        PAGES,
        PAGES,
        |k| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
                 /Contents {} 0 R >>",
                3 + PAGES + k
            )
        },
        |_, _, out| stream_into(out, "", &data),
    );
    let limits = Limits {
        entries: 200_000,
        file_bytes: 1 << 30,
        ..Limits::default()
    };
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let doc = Document::open(Bytes::from(bytes.clone()), &limits).unwrap();
    for isolate in [true, false] {
        let start = Instant::now();
        let plans = plan_pages(&doc, &pages, isolate, true).unwrap();
        println!(
            "plan-270x1mib-{isolate}\t{:.3} s",
            start.elapsed().as_secs_f64()
        );
        assert_eq!(plans.len(), PAGES as usize);
    }
    let mut doc = Document::open(Bytes::from(bytes), &limits).unwrap();
    let mut rewrite = Rewrite::new();
    for k in 0..PAGES {
        rewrite.insert(Scope::Object, part(3 + PAGES + k, 0), b"q Q".to_vec());
    }
    let start = Instant::now();
    let done = rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
    println!("rewrite-270x1mib\t{:.3} s", start.elapsed().as_secs_f64());
    assert_eq!(done.streams.len(), PAGES as usize);
}

/// The `taken_names` of a page with a chain of 1,000 nested forms and 10⁴ shared forms ≤ 1 s.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn taken_names_nested_and_shared() {
    const CHAIN: u32 = 1_000;
    const SHARED: u32 = 10_000;
    // 1 the catalog, 2 the node, 3 and 4 pages, 5 the content, 6 the resources of the shared forms,
    // 7…1006 the chain, 1007…11006 the shared forms.
    let chain = |k: u32| 7 + k;
    let shared = |k: u32| 7 + CHAIN + k;
    let bytes = file(6 + CHAIN + SHARED, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        3 | 4 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources 6 0 R \
              /Contents 5 0 R >>",
        ),
        5 => {
            let mut data = b"/C0 Do".to_vec();
            for k in 0..SHARED {
                data.extend_from_slice(format!(" /S{k} Do").as_bytes());
            }
            stream_into(out, "", &data);
        }
        6 => {
            out.extend_from_slice(format!("<< /XObject << /C0 {} 0 R", chain(0)).as_bytes());
            for k in 0..SHARED {
                out.extend_from_slice(format!(" /S{k} {} 0 R", shared(k)).as_bytes());
            }
            out.extend_from_slice(b" >> >>");
        }
        n if n < shared(0) => {
            let k = n - chain(0);
            let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
            if k + 1 < CHAIN {
                stream_into(
                    out,
                    &format!(
                        "{form} /Resources << /XObject << /N {} 0 R >> >>",
                        chain(k + 1)
                    ),
                    b"/N Do",
                );
            } else {
                // The last form of the chain has no resources of its own: it takes the name from
                // the page.
                stream_into(out, form, b"/Deep 12 Tf");
            }
        }
        n => {
            let k = n - shared(0);
            stream_into(
                out,
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
                format!("/G{k} gs").as_bytes(),
            );
        }
    });
    let doc = open(bytes);
    let start = Instant::now();
    let taken = taken_names(&doc, &[1, 2]).unwrap();
    let spent = start.elapsed().as_secs_f64();
    println!("taken-names-nested\t{spent:.3} s\tnames {}", taken.len());
    assert!(taken.iter().any(|(_, name)| name.as_bytes() == b"Deep"));
    assert!(spent <= 1.0, "{spent} s");
}

fn part(id: u32, offset: usize) -> Pos {
    Pos {
        stream: StreamRef::Contents {
            part: 0,
            id: ObjId::new(id, 0),
        },
        offset: offset as u64,
    }
}

/// One page with the content `data` (object 4).
fn one_page(data: &[u8]) -> Vec<u8> {
    file(4, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
              /Contents 4 0 R >>",
        ),
        _ => stream_into(out, "", data),
    })
}

/// `Rewrite` with 10⁶ edits in one stream ≤ 2 s.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn rewrite_million_edits() {
    const UNIT: &[u8] = b"0 g\n";
    let data = UNIT.repeat(1_000_000);
    let mut doc = open(one_page(&data));
    let mut rewrite = Rewrite::new();
    for k in (0..1_000_000).rev() {
        rewrite.insert(Scope::Object, part(4, k * UNIT.len()), b" ".to_vec());
    }
    let start = Instant::now();
    let done = rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
    let spent = start.elapsed().as_secs_f64();
    println!("rewrite-1e6\t{spent:.3} s");
    assert_eq!(done.streams.len(), 1);
    assert!(spent <= 2.0, "{spent} s");
}

/// `Scope::Page` on each of 10,000 pages in one `apply` ≤ 2 s (the index is once).
#[test]
#[ignore = "bomb A7: release, one by one"]
fn rewrite_page_scope_on_10000_pages() {
    const PAGES: u32 = 10_000;
    let bytes = file(2 + 2 * PAGES, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => {
            out.extend_from_slice(b"<< /Type /Pages /Kids [");
            for page in 0..PAGES {
                out.extend_from_slice(format!("{} 0 R ", 3 + page).as_bytes());
            }
            out.extend_from_slice(format!("] /Count {PAGES} >>").as_bytes());
        }
        n if n < 3 + PAGES => out.extend_from_slice(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
                 /Contents {} 0 R >>",
                n + PAGES
            )
            .as_bytes(),
        ),
        _ => stream_into(out, "", b"1 0 0 rg 0 0 1 1 re f"),
    });
    let mut doc = open(bytes);
    let mut rewrite = Rewrite::new();
    for page in 1..=PAGES {
        let id = 3 + PAGES + page - 1;
        rewrite.replace(
            Scope::Page(page as usize),
            Span {
                from: part(id, 0),
                to: part(id, 8),
            },
            b"0 0 0 1 k".to_vec(),
        );
    }
    let start = Instant::now();
    let done = rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
    let spent = start.elapsed().as_secs_f64();
    println!("rewrite-page-10000\t{spent:.3} s");
    assert_eq!(done.streams.len(), PAGES as usize);
    assert!(spent <= 2.0, "{spent} s");
}

/// An edit that inflates the stream beyond `file_bytes` is `Limit`, the document unchanged.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn rewrite_over_file_bytes() {
    let mut doc = open(one_page(b"0 g"));
    let limit = doc.store().limits().file_bytes;
    let mut rewrite = Rewrite::new();
    rewrite.insert(Scope::Object, part(4, 3), vec![b' '; limit + 1]);
    let start = Instant::now();
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    println!("rewrite-over-limit\t{:.3} s", start.elapsed().as_secs_f64());
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(doc.store().changed().count(), 0);
}

/// A chain of 10⁵ nested forms: `taken_names` and the isolation plan with taken names: `Limit`
/// (deeper than `Limits::depth`), no panic and no stack overflow. The same case with `place` is
/// in the product.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn chain_of_100000_forms() {
    const CHAIN: u32 = 100_000;
    // 1 the catalog, 2 the node, 3 the page, 4 the content, 5… the chain.
    let bytes = file(4 + CHAIN, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject \
              << /C 5 0 R >> >> /Contents 4 0 R >>",
        ),
        4 => stream_into(out, "", b"/C Do"),
        n => {
            let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
            if n < 4 + CHAIN {
                stream_into(
                    out,
                    &format!("{form} /Resources << /XObject << /N {} 0 R >> >>", n + 1),
                    b"/N Do",
                );
            } else {
                stream_into(out, form, b"/Deep 12 Tf");
            }
        }
    });
    let doc = Document::open(
        Bytes::from(bytes),
        &Limits {
            entries: 200_000,
            ..Limits::default()
        },
    )
    .unwrap();
    let start = Instant::now();
    let taken = taken_names(&doc, &[1]).map(|_| ()).map_err(|e| e.kind);
    let planned = plan_pages(&doc, &[1], true, true)
        .map(|_| ())
        .map_err(|e| e.kind);
    println!(
        "chain-100000\t{:.3} s\t{taken:?} {planned:?}",
        start.elapsed().as_secs_f64()
    );
    assert_eq!(taken, Err(ErrorKind::Limit));
    assert_eq!(planned, Err(ErrorKind::Limit));
}

/// 1,000 streams of 1 MiB unpacked (Flate) with an edit in each in one `apply`: the unpacked data
/// is freed stream by stream, the new data of the call is not more than `file_bytes` (256 MiB):
/// `Limit`, the document unchanged; the peak memory is measured outside.
///
#[test]
#[ignore = "bomb A7: release, one by one"]
fn rewrite_1000_streams_of_1_mib() {
    const PAGES: u32 = 1_000;
    const UNIT: &[u8] = b"0 0 10 10 re f\n";
    let packed = zlib(&UNIT.repeat((1 << 20) / UNIT.len() + 1));
    let bytes = many(
        PAGES,
        PAGES,
        |k| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
                 /Contents {} 0 R >>",
                3 + PAGES + k
            )
        },
        |_, _, out| stream_into(out, "/Filter /FlateDecode", &packed),
    );
    let mut doc = open(bytes);
    let mut rewrite = Rewrite::new();
    for k in 0..PAGES {
        rewrite.insert(Scope::Object, part(3 + PAGES + k, 0), b"q Q".to_vec());
    }
    let start = Instant::now();
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    println!(
        "rewrite-1000x1mib\t{:.3} s\t{}",
        start.elapsed().as_secs_f64(),
        error.message
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("new data of the call"),
        "{}",
        error.message
    );
    assert_eq!(doc.store().changed().count(), 0);
}

/// A shared form without resources of its own of 1 MiB with ten inline images `/CS /CSk`, each of
/// 1,024 pages has its own set of `/CSk` (1 or 3 components): the answers differ on pages, the form
/// is read again: the repeats are from the shared budget of the call, beyond 256 MiB `Limit`.
///
#[test]
#[ignore = "bomb A7: release, one by one"]
fn repeated_reads_with_other_answers_are_bounded() {
    const PAGES: u32 = 1_024;
    const UNIT: &[u8] = b"0 0 1 1 re f\n";
    let mut big = Vec::new();
    for k in 0..10 {
        big.extend_from_slice(format!("BI /W 1 /H 1 /CS /CS{k} /BPC 8 ID abc EI\n").as_bytes());
    }
    while big.len() < 1 << 20 {
        big.extend_from_slice(UNIT);
    }
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    // 3…1026 the pages, 1027 the form, 1028… the content.
    let shared = 3 + PAGES;
    let bytes = many(
        PAGES,
        1 + PAGES,
        |k| {
            let spaces: Vec<String> = (0..10)
                .map(|bit| {
                    let space = if k >> bit & 1 == 1 { rgb } else { gray };
                    format!("/CS{bit} {space}")
                })
                .collect();
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject \
                 << /X1 {shared} 0 R >> /ColorSpace << {} >> >> /Contents {} 0 R >>",
                spaces.join(" "),
                shared + 1 + k
            )
        },
        |_, k, out| match k {
            0 => stream_into(
                out,
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                &big,
            ),
            _ => stream_into(out, "", b"/X1 Do"),
        },
    );
    let doc = open(bytes);
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let start = Instant::now();
    let error = taken_names(&doc, &pages).unwrap_err();
    println!(
        "repeated-reads\t{:.3} s\t{}",
        start.elapsed().as_secs_f64(),
        error.message
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("shared-stream re-read"),
        "{}",
        error.message
    );
    // The same pages one at a time: no refusal: there are no repeats in one call.
    assert!(taken_names(&doc, &[1]).is_ok() && taken_names(&doc, &[PAGES as usize]).is_ok());
}

/// The lookup of a space name among the callers through a chain of 1,000 forms: one name `/CS0` of
/// 100,000 inline images of the deepest form: the outcome is remembered on the frames, ≤ 1 s;
/// 20,000 different names that exist nowhere: each walks the whole chain, more than 2^22 steps is
/// `Limit`.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn lookups_through_a_deep_chain() {
    const CHAIN: u32 = 1_000;
    let build = |inner: &[u8]| {
        file(4 + CHAIN, |number, out| match number {
            1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
            2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            3 => out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << \
                  /ColorSpace << /CS0 /DeviceGray >> /XObject << /C 5 0 R >> >> \
                  /Contents 4 0 R >>",
            ),
            4 => stream_into(out, "", b"/C Do"),
            n => {
                let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
                if n < 4 + CHAIN {
                    stream_into(
                        out,
                        &format!("{form} /Resources << /XObject << /N {} 0 R >> >>", n + 1),
                        b"/N Do",
                    );
                } else {
                    stream_into(out, &format!("{form} /Resources << >>"), inner);
                }
            }
        })
    };
    let mut same = Vec::new();
    for _ in 0..100_000 {
        same.extend_from_slice(b"BI /W 1 /H 1 /CS /CS0 /BPC 8 ID x EI\n");
    }
    let doc = open(build(&same));
    let start = Instant::now();
    let taken = taken_names(&doc, &[1]);
    let spent = start.elapsed().as_secs_f64();
    println!(
        "lookups-same-name\t{spent:.3} s\t{:?}",
        taken.as_ref().map(|t| t.len()).map_err(|e| e.kind)
    );
    assert!(taken.is_ok() && spent <= 1.0, "{spent} s");
    let mut distinct = Vec::new();
    for k in 0..20_000 {
        distinct.extend_from_slice(format!("BI /W 1 /H 1 /CS /N{k} /BPC 8 ID x EI\n").as_bytes());
    }
    let doc = open(build(&distinct));
    let start = Instant::now();
    let error = taken_names(&doc, &[1]).unwrap_err();
    println!(
        "lookups-distinct-names\t{:.3} s\t{}",
        start.elapsed().as_secs_f64(),
        error.message
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("step limit exceeded in the search"),
        "{}",
        error.message
    );
}

/// 2,000 pages over one content of 500,000 open `q`: the closing parts of the pages are 1 MB each,
/// 2 GB together. The plan and the isolation are `Limit`, the document stays whole.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn plans_of_2000_pages_of_500000_q() {
    const PAGES: u32 = 2_000;
    let bytes = many(
        PAGES,
        1,
        |_| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {} 0 R >>",
                3 + PAGES
            )
        },
        |_, _, out| stream_into(out, "", &b"q ".repeat(500_000)),
    );
    let size = bytes.len();
    let mut doc = open(bytes);
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let start = Instant::now();
    let plans = plan_pages(&doc, &pages, true, true).map(|plans| plans.len());
    let planned = start.elapsed().as_secs_f64();
    assert_eq!(plans.unwrap_err().kind, ErrorKind::Limit);
    let isolated = isolate(&mut doc, &pages, &EditOptions::default()).map(|pages| pages.len());
    let spent = start.elapsed().as_secs_f64();
    assert_eq!(isolated.unwrap_err().kind, ErrorKind::Limit);
    assert_eq!(doc.store().changed().count(), 0);
    println!("plans-q\tfile {size}\tplan {planned:.3} s\tboth {spent:.3} s");
}

/// 1,000 pages, each with a direct `/Resources` over one `/XObject` of 20,000 forms, get an
/// overlay in one edit, and a second one after saving and opening: both pass, and all pages of an
/// edit refer to one new `/XObject` dictionary.
#[test]
#[ignore = "bomb A7: release, one by one"]
fn two_overlays_on_1000_pages_over_20000_forms() {
    const PAGES: u32 = 1_000;
    const FORMS: u32 = 20_000;
    // 3… the pages, then the shared dictionary, then the forms.
    let shared = 3 + PAGES;
    let mut bytes = many(
        PAGES,
        1 + FORMS,
        |_| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
                 /Resources << /XObject {shared} 0 R >> >>"
            )
        },
        |number, _, out| {
            if number > shared {
                let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << >>";
                return stream_into(out, form, b"0 0 1 1 re f");
            }
            out.extend_from_slice(b"<<");
            for k in 0..FORMS {
                out.extend_from_slice(format!(" /X{k} {} 0 R", shared + 1 + k).as_bytes());
            }
            out.extend_from_slice(b" >>");
        },
    );
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let overlay = Object::Ref(ObjId::new(shared + 1, 0));
    for round in 1..=2usize {
        let mut doc = open(bytes);
        let start = Instant::now();
        let plans = plan_pages(&doc, &pages, true, true).expect("the plans");
        let planned = start.elapsed().as_secs_f64();
        doc.edit_pages(|edit| {
            for plan in &plans {
                let value = overlay.clone();
                edit.add_resource(plan.page, Category::XObject, value, None, &plan.taken)?;
            }
            Ok(())
        })
        .expect("the overlay");
        let spent = start.elapsed().as_secs_f64();
        let dictionaries: BTreeSet<ObjId> = pages
            .iter()
            .map(|&number| {
                let page = doc.page(number).unwrap().unwrap();
                let value = page.resources().dict().get(b"XObject").cloned();
                value
                    .and_then(|value| value.as_ref_id())
                    .expect("a reference")
            })
            .collect();
        assert_eq!(dictionaries.len(), 1, "round {round}");
        // The pages and that dictionary.
        assert_eq!(doc.store().changed().count(), pages.len() + 1);
        let new = Object::Ref(*dictionaries.first().expect("a dictionary"));
        let names = resolve_dict(&doc, &new).unwrap().expect("the dictionary");
        assert_eq!(names.len(), FORMS as usize + round);
        bytes = doc
            .save(&SaveOptions::default())
            .expect("the save")
            .bytes
            .to_vec();
        println!("overlays\tround {round}\tplan {planned:.3} s\tedit {spent:.3} s");
    }
}

//
fn times() -> u32 {
    let times = std::env::var("S476_TIMES").ok();
    times.map_or(1, |times| times.parse().expect("S476_TIMES is a number"))
}

/// `count` texts of `text(k)`.
fn each(count: u32, text: impl Fn(u32) -> String) -> String {
    (0..count).map(text).collect()
}

fn stream(dict: &str, data: &str) -> Vec<u8> {
    let mut out = Vec::new();
    stream_into(&mut out, dict, data.as_bytes());
    out
}

/// A document of `pages` pages with the entries `page(k)`. The object `n` of `objects` is numbered
/// 3 + `n`, and after them stand `repeated` times the body `body(k)`; then the pages.
fn sharing(
    root: &str,
    objects: &[Vec<u8>],
    (repeated, body): (u32, &dyn Fn(u32) -> Vec<u8>),
    (pages, page): (u32, &dyn Fn(u32) -> String),
) -> Document {
    let fixed = 3 + objects.len() as u32;
    let first = fixed + repeated;
    let bytes = file(first - 1 + pages, |number, out| match number {
        1 => out.extend_from_slice(format!("<< /Type /Catalog /Pages 2 0 R {root} >>").as_bytes()),
        2 => {
            let kids = each(pages, |k| format!("{} 0 R ", first + k));
            let node = format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>");
            out.extend_from_slice(node.as_bytes());
        }
        n if n < fixed => out.extend_from_slice(&objects[n as usize - 3]),
        n if n < first => out.extend_from_slice(&body(n - fixed)),
        n => {
            let entries = page(n - first);
            let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] {entries} >>");
            out.extend_from_slice(page.as_bytes());
        }
    });
    open(bytes)
}

/// Runs the edit `run`, prints its time and its outcome, which is `Ok` or `Limit`.
fn timed(label: &str, run: impl FnOnce() -> Result<(), ifpdf_model::Error>) {
    let start = Instant::now();
    let done = run();
    let spent = start.elapsed().as_secs_f64();
    let outcome = match &done {
        Ok(()) => "ok",
        Err(error) => &error.message,
    };
    println!("{label} x{}\t{spent:.3} s\t{outcome}", times());
    if let Err(error) = done {
        assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    }
}

fn first_token(doc: &Document, id: u32) -> Result<(), ifpdf_model::Error> {
    let mut rewrite = Rewrite::new();
    let span = Span {
        from: part(id, 0),
        to: part(id, 1),
    };
    rewrite.replace(Scope::Object, span, b"b".to_vec());
    rewrite.prepare(doc).map(|_| ())
}

fn drawn(doc: &Document, stamp: Types) -> Result<(), ifpdf_model::Error> {
    let plan = Annotations {
        keep: Types::None,
        stamp,
        purpose: Purpose::Print,
    };
    annots::prepare(doc, &plan, &EditOptions::default()).map(|_| ())
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 9 9]";

/// Pages over one `/Contents` of 10⁵ parts, page 1 edited.
#[test]
#[ignore = "M1: release, one by one"]
fn m1_pages_over_one_list_of_parts() {
    const PARTS: u32 = 100_000;
    let list = format!("[{}]", each(PARTS, |k| format!("{} 0 R ", 4 + k)));
    let doc = sharing(
        "",
        &[list.into_bytes()],
        (PARTS, &|_| stream("", "a")),
        (500 * times(), &|_| "/Contents 3 0 R".into()),
    );
    timed("m1", || first_token(&doc, 4));
}

/// Pages over one `/XObject` of 3,000 forms, page 1 edited.
#[test]
#[ignore = "M2: release, one by one"]
fn m2_pages_over_many_forms() {
    const FORMS: u32 = 3_000;
    let list = format!("<< {} >>", each(FORMS, |k| format!("/X{k} {} 0 R ", 5 + k)));
    let doc = sharing(
        "",
        &[stream("", "a"), list.into_bytes()],
        (FORMS, &|_| stream(FORM, "")),
        (3_000 * times(), &|_| {
            "/Contents 3 0 R /Resources << /XObject 4 0 R >>".into()
        }),
    );
    timed("m2", || first_token(&doc, 3));
}

/// Pages over one `/Annots` of 10⁵, the annotations drawn into the pages.
#[test]
#[ignore = "M3: release, one by one"]
fn m3_pages_over_one_list_of_annotations() {
    let annot = "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [0 0 9 9] /AP << /N 3 0 R >> >>";
    let list = format!("[{}]", "4 0 R ".repeat(100_000));
    let doc = sharing(
        "",
        &[stream(FORM, ""), annot.into(), list.into_bytes()],
        (0, &|_| Vec::new()),
        (100 * times(), &|_| "/Annots 5 0 R".into()),
    );
    timed("m3", || drawn(&doc, Types::All));
}

/// A stream of short tokens, 2²⁴ bytes and with `S476_TIMES=8` 2²⁷: a plan and an edit.
///
#[test]
#[ignore = "M4: release, one by one"]
fn m4_a_stream_of_tokens() {
    let data = zlib(&b"a ".repeat((1 << 23) * times() as usize));
    let mut content = Vec::new();
    stream_into(&mut content, "/Filter /FlateDecode", &data);
    let doc = sharing(
        "",
        &[content],
        (0, &|_| Vec::new()),
        (1, &|_| "/Contents 3 0 R".into()),
    );
    timed("m4 plan", || plan_pages(&doc, &[1], true, true).map(|_| ()));
    timed("m4 edit", || first_token(&doc, 3));
}

/// Annotations whose `/Subtype` is one array of 10⁵; an appearance that uses a name of such a
/// dictionary beside a `/DR`.
#[test]
#[ignore = "M5: release, one by one"]
fn m5_questions_over_one_large_object() {
    let nulls = "null ".repeat(100_000);
    let annot = "<< /Type /Annot /Subtype 3 0 R /Rect [0 0 9 9] >> ";
    let typed = sharing(
        "",
        &[format!("[{nulls}]").into_bytes()],
        (0, &|_| Vec::new()),
        (1, &|_| {
            format!("/Annots [{}]", annot.repeat(10_000 * times() as usize))
        }),
    );
    timed("m5 subtype", || drawn(&typed, Types::None));
    let look = format!("{FORM} /Resources << /ExtGState 4 0 R >>");
    let annot = "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [0 0 9 9] /AP << /N 3 0 R >> >>";
    let named = sharing(
        "/AcroForm << /DR << /ExtGState << /b << >> >> >> >>",
        &[
            stream(&look, &"/a gs ".repeat(10_000 * times() as usize)),
            format!("<< /a << /LW 1 >> /z [{nulls}] >>").into_bytes(),
        ],
        (0, &|_| Vec::new()),
        (1, &|_| format!("/Annots [{annot}]")),
    );
    timed("m5 names", || drawn(&named, Types::All));
}

/// `unlink` of pages over one array of 3,000, and of fields over one `/Kids` of 10⁵.
#[test]
#[ignore = "M6: release, one by one"]
fn m6_links_over_one_array() {
    const ITEMS: u32 = 3_000;
    let gone = |doc: &Document| unlink(doc, &[(1, ObjId::new(3, 0))]).map(|_| ());
    let list = format!("[3 0 R {}]", each(ITEMS, |k| format!("{} 0 R ", 5 + k)));
    let pages = sharing(
        "",
        &[
            b"<< /Type /Annot /Subtype /Popup /Rect [0 0 9 9] >>".to_vec(),
            list.into_bytes(),
        ],
        (ITEMS, &|_| b"<< /Type /Annot /Subtype /Link >>".to_vec()),
        (3_000 * times(), &|_| "/Annots 4 0 R".into()),
    );
    timed("m6 pages", || gone(&pages));
    let nodes = 10_000 * times();
    let fields = each(nodes, |k| format!("{} 0 R ", 5 + k));
    let kids = sharing(
        &format!("/AcroForm << /Fields [3 0 R {fields}] >>"),
        &[
            b"<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] >>".to_vec(),
            format!("[{}]", "null ".repeat(100_000)).into_bytes(),
        ],
        (nodes, &|_| b"<< /Kids 4 0 R >>".to_vec()),
        (1, &|_| "/Annots [3 0 R]".into()),
    );
    timed("m6 kids", || gone(&kids));
}

/// An entry walked, a name lent, a state of an appearance.
///
#[test]
#[ignore = "M7: release, one by one"]
fn m7_prices_of_work() {
    const FORMS: u32 = 100_000;
    const NAMES: u32 = 20_000;
    let pages = 100 * times();
    let all: Vec<usize> = (1..=pages as usize).collect();
    let unlike = |k| format!("/Resources << /XObject 4 0 R /Font << /F{k} null >> >>");
    let list = format!("<< {} >>", each(FORMS, |k| format!("/X{k} 3 0 R ")));
    let walks = sharing(
        "",
        &[stream(FORM, ""), list.into_bytes()],
        (0, &|_| Vec::new()),
        (pages, &unlike),
    );
    timed("m7 walks", || {
        plan_pages(&walks, &all, true, true).map(|_| ())
    });
    let names = each(NAMES, |k| format!("/N{k} gs "));
    let stamp = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N 3 0 R >> >>";
    let loans = sharing(
        "",
        &[stream(FORM, &names), b"<< /X 3 0 R >>".to_vec()],
        (0, &|_| Vec::new()),
        (pages, &|k| format!("{} /Annots [{stamp}]", unlike(k))),
    );
    timed("m7 loans", || {
        plan_pages(&loans, &all, true, true).map(|_| ())
    });
    let states = each(10_000, |k| format!("/S{k} 3 0 R "));
    let annot = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP 4 0 R >> ";
    let looks = sharing(
        "",
        &[
            stream(FORM, ""),
            format!("<< /N << {states} >> >>").into_bytes(),
        ],
        (0, &|_| Vec::new()),
        (1, &|_| {
            format!("/Annots [{}]", annot.repeat(pages as usize))
        }),
    );
    timed("m7 states", || {
        plan_pages(&looks, &[1], true, true).map(|_| ())
    });
}

/// A page with a stream of 20 MB, edited in 1,000 places.
#[test]
#[ignore = "O2: release, one by one"]
fn o2_a_large_stream_with_1000_edits() {
    const UNIT: &[u8] = b"0.5 0 0 rg 10.25 20.5 30 40 re f\n";
    const UNITS: usize = 20_000_000 / UNIT.len();
    let mut doc = open(one_page(&UNIT.repeat(UNITS)));
    let mut rewrite = Rewrite::new();
    for k in 0..1_000 {
        let at = k * (UNITS / 1_000) * UNIT.len();
        let span = Span {
            from: part(4, at),
            to: part(4, at + 3),
        };
        rewrite.replace(Scope::Object, span, b"0.25".to_vec());
    }
    timed("o2", || {
        rewrite.apply(&mut doc, &EditOptions::default()).map(|_| ())
    });
}
