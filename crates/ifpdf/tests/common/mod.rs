//! Common to the CLI tests: one function to call the binary and the PDF synthetics.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ifpdf_cos::Entry as XrefEntry;
use ifpdf_model::{Body, Bytes, Document, Limits, ObjId};

/// The binary path: `CARGO_BIN_EXE_*` — only here.
pub fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ifpdf"))
}

/// Run a program without the gs environment.
pub fn call(program: &Path, args: &[&str], cwd: &Path) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env_remove("GS_OPTIONS")
        .env_remove("GS_DEVICE")
        .output()
        .expect("binary run")
}

/// An empty test folder under `CARGO_TARGET_TMPDIR`.
pub fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("s147")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("test folder");
    d
}

/// PDF 1.7 without compression, pages 72 × 36 pt: a content stream per page.
pub fn pdf(contents: &[&str]) -> Vec<u8> {
    let mut objs: Vec<String> = vec![String::new(); 3 + 2 * contents.len()];
    let mut kids = Vec::new();
    for (i, c) in contents.iter().enumerate() {
        let (cn, pn) = (3 + 2 * i, 4 + 2 * i);
        objs[cn] = format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len());
        objs[pn] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {cn} 0 R /Resources << >> >>"
        );
        kids.push(format!("{pn} 0 R"));
    }
    objs[1] = "<< /Type /Catalog /Pages 2 0 R >>".into();
    objs[2] = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        kids.len()
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate().skip(1) {
        offs.push(out.len());
        out.extend_from_slice(format!("{i} 0 obj\n{o}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len()).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len()
        )
        .as_bytes(),
    );
    out
}

/// A stream: a dictionary with `extra` and `/Length`.
pub fn stream(extra: &str, data: &str) -> String {
    format!(
        "<< {extra} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// A PDF from object bodies: `objs[0]` is object 1 (the catalog), then in order.
pub fn raw_pdf(objs: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// One page 72 × 36 pt: content, resources, the rest of the page dictionary, the rest of
/// the catalog and objects from number 5.
pub fn page_pdf(
    content: &str,
    resources: &str,
    page: &str,
    catalog: &str,
    extra: &[String],
) -> Vec<u8> {
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << {resources} >> {page} >>"
        ),
        stream("", content),
    ];
    objs.extend_from_slice(extra);
    raw_pdf(&objs)
}

/// A `/Square` annotation (or another `subtype`) with `/F` (`None` — without the key) and an
/// appearance.
pub fn annot_pdf(flags: Option<u32>, subtype: &str, ap: bool) -> Vec<u8> {
    let f = flags.map(|f| format!("/F {f}")).unwrap_or_default();
    let ap_key = if ap { "/AP << /N 6 0 R >>" } else { "" };
    page_pdf(
        "",
        "",
        "/Annots [5 0 R]",
        "",
        &[
            format!("<< /Type /Annot /Subtype /{subtype} /Rect [10 10 30 30] {f} {ap_key} >>"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
                "0 0 0 1 k 0 0 20 20 re f",
            ),
        ],
    )
}

/// Synthetics of step 0: files in `d`.
pub fn synth(d: &Path) {
    let rect = |c: &str| format!("{c} 10 10 30 10 re f");
    let mut broken = pdf(&[&rect("1 0 0 0 k")]);
    // The xref offsets are shifted by 7 (brokenxref.pdf of step 0).
    let text = String::from_utf8(broken.clone()).expect("ASCII");
    let at = text.find("xref\n").expect("xref") + "xref\n0 6\n0000000000 65535 f \n".len();
    let mut fixed = text[..at].to_owned();
    for line in text[at..].lines() {
        match line.strip_suffix(" 00000 n ") {
            Some(off) => fixed.push_str(&format!(
                "{:010} 00000 n \n",
                off.parse::<usize>().expect("offset") + 7
            )),
            None => {
                fixed.push_str(line);
                fixed.push('\n');
            }
        }
    }
    broken = fixed.into_bytes();
    let files: [(&str, Vec<u8>); 7] = [
        ("one.pdf", pdf(&[&rect("1 0 0 0 k")])),
        ("two.pdf", pdf(&[&rect("1 0 0 0 k"), &rect("0 1 0 0 k")])),
        (
            "three.pdf",
            pdf(&[
                "1 0 0 0 k 0 0 72 36 re f",
                "0 1 0 0 k 0 0 72 36 re f",
                "0 0 1 0 k 0 0 72 36 re f",
            ]),
        ),
        ("bad.pdf", b"%PDF-1.4\nmusor\n".to_vec()),
        ("brokenxref.pdf", broken),
        ("sp.ps", b" ".to_vec()),
        // Not an ICC profile (Table G of part P1).
        ("junk.icc", b"junk".to_vec()),
    ];
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).expect("synthetics");
    }
}

/// `pdfwrite`, path (A): three pages 72 × 36 pt with marks `%<prefix>page-N` in the
/// uncompressed content; outline o1→1, o2→2 (`/GoTo`), o3→3; the `/Names /Dests` tree
/// n1–n3; `/Dests` d1 (an array), d3 (a dictionary with `/D`); on page 2 links: `/Dest [1]`,
/// `/GoTo [3]`, `/Dest (n3)`, `/Dest /d1`, `/Dest [2]` (as measured with gs).
/// Numbers: pages 3–5, content 6–8, outline 9–12, trees 13–14, links 15–19.
pub fn nav_pdf(prefix: &str) -> Vec<u8> {
    raw_pdf(&nav_objs(prefix))
}

/// Objects of `nav_pdf` in number order (object `n` is element `n - 1`).
pub fn nav_objs(prefix: &str) -> Vec<String> {
    let link = |x: u32, action: &str| {
        format!(
            "<< /Type /Annot /Subtype /Link /Rect [{x} 0 {} 10] /Border [0 0 0] {action} >>",
            x + 10
        )
    };
    let page = |content: u32, annots: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {content} 0 R \
             /Resources << >> {annots} >>"
        )
    };
    vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R /Names << /Dests 13 0 R >> \
         /Dests 14 0 R >>"
            .to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_owned(),
        page(6, ""),
        page(7, "/Annots [15 0 R 16 0 R 17 0 R 18 0 R 19 0 R]"),
        page(8, ""),
        stream("", &format!("%{prefix}page-1\n1 0 0 0 k 0 0 72 36 re f")),
        stream("", &format!("%{prefix}page-2\n0 1 0 0 k 0 0 72 36 re f")),
        stream("", &format!("%{prefix}page-3\n0 0 1 0 k 0 0 72 36 re f")),
        "<< /Type /Outlines /First 10 0 R /Last 12 0 R /Count 3 >>".to_owned(),
        "<< /Title (o1) /Parent 9 0 R /Next 11 0 R /Dest [3 0 R /Fit] >>".to_owned(),
        "<< /Title (o2) /Parent 9 0 R /Prev 10 0 R /Next 12 0 R /A << /S /GoTo /D [4 0 R /Fit] >> >>"
            .to_owned(),
        "<< /Title (o3) /Parent 9 0 R /Prev 11 0 R /Dest [5 0 R /Fit] >>".to_owned(),
        "<< /Names [(n1) [3 0 R /Fit] (n2) [4 0 R /Fit] (n3) [5 0 R /Fit]] >>".to_owned(),
        "<< /d1 [3 0 R /Fit] /d3 << /D [5 0 R /Fit] >> >>".to_owned(),
        link(0, "/Dest [3 0 R /Fit]"),
        link(10, "/A << /S /GoTo /D [5 0 R /Fit] >>"),
        link(20, "/Dest (n3)"),
        link(30, "/Dest /d1"),
        link(40, "/Dest [4 0 R /Fit]"),
    ]
}

/// One page with boxes: `media` and the rest of the page dictionary `more`; the content strip
/// −20…220 in width goes beyond MediaBox (as measured with gs).
pub fn boxes_pdf(media: &str, more: &str) -> Vec<u8> {
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] {more} /Contents 4 0 R /Resources << >> >>"
        ),
        stream(
            "",
            "0 0 0 1 k -20 95 240 10 re f 1 0 0 0 k 20 20 160 160 re S 0 1 0 0 k 40 40 30 30 re f",
        ),
    ])
}

/// Pages of different size in order (the page order of the output is visible by the sizes):
/// `sizes[i]` is the width and height of page `i + 1`, the mark `%size-N`.
pub fn sizes_pdf(sizes: &[(u32, u32)]) -> Vec<u8> {
    let n = sizes.len();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {n} >>",
            (0..n)
                .map(|i| format!("{} 0 R", 3 + i))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ];
    for (i, (w, h)) in sizes.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R /Resources << >> >>",
            3 + n + i
        ));
    }
    for (i, (w, h)) in sizes.iter().enumerate() {
        objs.push(stream(
            "",
            &format!("%size-{}\n0 0 0 1 k 0 0 {} {} re f", i + 1, w / 2, h / 2),
        ));
    }
    raw_pdf(&objs)
}

/// A document from bytes with the default limits.
pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("the PDF opens")
}

/// Bytes of the values by number (`File::raw_value`), for streams the data too.
pub fn raws(bytes: &[u8]) -> std::collections::BTreeMap<u32, Vec<u8>> {
    let doc = open(bytes);
    let file = doc.store().file().expect("file");
    let mut out = std::collections::BTreeMap::new();
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            XrefEntry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            XrefEntry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let mut raw = file
            .raw_value(id)
            .expect("raw bytes")
            .map(|r| r.to_vec())
            .unwrap_or_default();
        if let Some(parsed) = doc.get(id).expect("object")
            && let Body::Stream(s) = &parsed.body
        {
            raw.extend_from_slice(s.data.as_ref());
        }
        out.insert(number, raw);
    }
    out
}

/// Untouched objects — byte for byte with the old numbers (principle 1): the output object with
/// the input's number equals it, except tree and page nodes and the numbers `changed`. The result
/// is the number of equal ones.
pub fn untouched(input: &[u8], output: &[u8], changed: &[u32]) -> usize {
    let (a, b) = (raws(input), raws(output));
    let doc = open(output);
    let mut same = 0;
    for (number, raw) in &b {
        let Some(before) = a.get(number) else {
            continue;
        };
        if before == raw {
            same += 1;
            continue;
        }
        let text = String::from_utf8_lossy(raw);
        let kind = doc
            .value(ObjId::new(*number, 0))
            .ok()
            .flatten()
            .and_then(|v| v.dict().and_then(|d| d.get(b"Type")).cloned());
        let tree = matches!(&kind, Some(ifpdf_model::Object::Name(n))
            if matches!(n.as_bytes(), b"Page" | b"Pages"));
        assert!(
            tree || changed.contains(number),
            "object {number} is changed:\n{}\n→\n{text}",
            String::from_utf8_lossy(before)
        );
    }
    same
}

/// Plates of the page render.
pub fn plates(bytes: &[u8], page: usize, options: &ifpdf_render::Options) -> ifpdf_render::Plates {
    let doc = open(bytes);
    let page = doc.page(page).expect("page").expect("readable");
    ifpdf_render::render(&doc, &page, options)
        .expect("render")
        .plates
}

/// Raw 16-bit samples of an uncompressed `II` TIFF: strips by tags 273 and 279 (SHORT or LONG).
/// IFD entries: tag → (type, count, value or offset).
pub type Tags = std::collections::BTreeMap<u16, (u16, u32, u32)>;

pub fn tiff_tags(b: &[u8]) -> Tags {
    assert_eq!(&b[..2], b"II");
    let le16 = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let le32 = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let ifd = le32(4) as usize;
    let mut tags = std::collections::BTreeMap::new();
    for i in 0..le16(ifd) as usize {
        let e = ifd + 2 + 12 * i;
        tags.insert(le16(e), (le16(e + 2), le32(e + 4), le32(e + 8)));
    }
    tags
}

pub fn tiff16(b: &[u8]) -> (Vec<u16>, Tags) {
    let le16 = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let le32 = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let tags = tiff_tags(b);
    let list = |tag: u16| -> Vec<usize> {
        let (typ, count, value) = tags[&tag];
        let size = if typ == 3 { 2 } else { 4 };
        if count as usize * size <= 4 {
            return if typ == 3 {
                vec![(value & 0xFFFF) as usize]
            } else {
                vec![value as usize]
            };
        }
        (0..count as usize)
            .map(|i| {
                let at = value as usize + i * size;
                if typ == 3 {
                    le16(at) as usize
                } else {
                    le32(at) as usize
                }
            })
            .collect()
    };
    let mut raw = Vec::new();
    for (at, len) in list(273).into_iter().zip(list(279)) {
        raw.extend_from_slice(&b[at..at + len]);
    }
    let v = raw
        .chunks(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect();
    (v, tags)
}

/// A 72 × 36 pt page with a spot ink: a CMYK rectangle and a rectangle of the ink `/Orange`
/// (Separation, alternate DeviceCMYK). The input of the documentation examples.
///
pub fn spot_pdf() -> Vec<u8> {
    page_pdf(
        "0 0 0 1 k 4 4 30 28 re f /CS0 cs 1 scn 38 4 30 28 re f",
        "/ColorSpace << /CS0 [/Separation /Orange /DeviceCMYK 5 0 R] >>",
        "",
        "",
        &["<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>".to_owned()],
    )
}

// Moved from `geometry.rs`, bodies unchanged (`stream` is now `stream_bytes`).
//

pub const GS: &str = gsref::manifest::DEFAULT_GS;

/// The check against gs is only on macOS (the `gsref` keg), as for the other stands.
pub fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: the check against gs is skipped — gs only on macOS");
    }
    skip
}

/// PDF 1.7 from objects (bytes as is), without compression.
pub fn raw(objs: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

pub fn stream_bytes(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< /Length {} {dict} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// PNG chunks: type and data.
pub fn chunks(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut out) = (8, Vec::new());
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        out.push((
            png[at + 4..at + 8].try_into().unwrap(),
            png[at + 8..at + 8 + len].to_vec(),
        ));
        at += 12 + len;
    }
    out
}

pub fn chunk(png: &[u8], kind: &[u8; 4]) -> Option<Vec<u8>> {
    chunks(png)
        .into_iter()
        .find(|(k, _)| k == kind)
        .map(|(_, d)| d)
}

pub fn inflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    ifpdf_cos::filter::inflate(data, 1 << 30, |b| out.extend_from_slice(b)).unwrap();
    out
}

/// PNG 8 bit, colour type 0, 2 or 6: width, channels and unfiltered samples (PNG 3rd ed. §9).
pub fn pixels(png: &[u8]) -> (usize, usize, Vec<u8>) {
    let ihdr = chunk(png, b"IHDR").unwrap();
    let w = u32::from_be_bytes(ihdr[..4].try_into().unwrap()) as usize;
    let h = u32::from_be_bytes(ihdr[4..8].try_into().unwrap()) as usize;
    assert_eq!(ihdr[8], 8);
    let n = match ihdr[9] {
        0 => 1,
        2 => 3,
        6 => 4,
        t => panic!("colour type {t}"),
    };
    let idat: Vec<u8> = chunks(png)
        .into_iter()
        .filter(|(k, _)| k == b"IDAT")
        .flat_map(|(_, d)| d)
        .collect();
    let raw = inflate(&idat);
    let stride = w * n;
    let mut out = vec![0u8; stride * h];
    for y in 0..h {
        let line = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        for x in 0..stride {
            let a = if x >= n { out[y * stride + x - n] } else { 0 };
            let b = if y > 0 { out[(y - 1) * stride + x] } else { 0 };
            let c = if x >= n && y > 0 {
                out[(y - 1) * stride + x - n]
            } else {
                0
            };
            let paeth = {
                let p = i16::from(a) + i16::from(b) - i16::from(c);
                let (pa, pb, pc) = (
                    (p - i16::from(a)).abs(),
                    (p - i16::from(b)).abs(),
                    (p - i16::from(c)).abs(),
                );
                if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                }
            };
            let pred = match line[0] {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => paeth,
                f => panic!("filter {f}"),
            };
            out[y * stride + x] = line[1 + x].wrapping_add(pred);
        }
    }
    (w, n, out)
}

/// The `pamcmyk32` output on stdout: ours and gs, both with code 0.
pub fn pam_both(d: &Path, input: &str, args: &[&str]) -> (Vec<u8>, Vec<u8>) {
    let mut line = vec!["-q", "-sDEVICE=pamcmyk32", "-o", "-"];
    line.extend_from_slice(args);
    line.push(input);
    let ours = call(&bin(), &line, d);
    assert!(
        ours.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let gs = call(Path::new(GS), &line, d);
    assert!(gs.status.success(), "gs {args:?}");
    (plain(&ours.stdout), plain(&gs.stdout))
}

/// PAM without the header comment lines (gs writes its own signature).
pub fn plain(b: &[u8]) -> Vec<u8> {
    let end = b.windows(7).position(|w| w == b"ENDHDR\n").expect("ENDHDR") + 7;
    let head: String = String::from_utf8_lossy(&b[..end])
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut out = head.into_bytes();
    out.extend_from_slice(&b[end..]);
    out
}

/// Values of tags 282, 283 of the first TIFF IFD: (numerator, denominator).
pub fn tiff_resolution(tiff: &[u8]) -> [(u32, u32); 2] {
    let little = &tiff[..2] == b"II";
    let u16_at = |i: usize| {
        let b = [tiff[i], tiff[i + 1]];
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |i: usize| {
        let b: [u8; 4] = tiff[i..i + 4].try_into().unwrap();
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = u32_at(4) as usize;
    let tag = |t: u16| {
        let at = (0..usize::from(u16_at(ifd)))
            .map(|k| ifd + 2 + 12 * k)
            .find(|&e| u16_at(e) == t)
            .expect("tag");
        let value = u32_at(at + 8) as usize;
        (u32_at(value), u32_at(value + 4))
    };
    [tag(282), tag(283)]
}

/// Data of the PSD resource 1005.
pub fn psd_1005(psd: &[u8]) -> Vec<u8> {
    let be32 = |i: usize| u32::from_be_bytes(psd[i..i + 4].try_into().unwrap()) as usize;
    let mut q = 26 + 4 + be32(26) + 4;
    loop {
        let rid = u16::from_be_bytes([psd[q + 4], psd[q + 5]]);
        let name = usize::from(psd[q + 6]);
        q += 7 + name + (1 + name) % 2;
        let size = be32(q);
        if rid == 1005 {
            return psd[q + 4..q + 4 + size].to_vec();
        }
        q += 4 + size + size % 2;
    }
}

/// A page `w × h` pt with the MediaBox origin (x0, y0), keys `extra` and content `content`
/// (by default the measurement markup: K = 1 over the whole page, a 6 × 6 pt C mark in the top
/// left corner).
pub fn boxed(x0: f64, y0: f64, w: f64, h: f64, extra: &str, content: Option<&str>) -> Vec<u8> {
    let marks = format!(
        "0 0 0 1 k {x0} {y0} {w} {h} re f 1 0 0 0 k {x0} {} 6 6 re f",
        y0 + h - 6.0
    );
    let content = content.unwrap_or(&marks);
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{x0} {y0} {} {}] {extra} /Resources << >> \
             /Contents 4 0 R >>",
            x0 + w,
            y0 + h
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
    ];
    raw(&objs)
}

/// The eight-slot pages of the render-key requests and "= gs" on them: 240 × 100 pt at
/// `-r72`, slots 30 pt wide, the probe of slot i is pixel (14 + 30·i, 50). Both programs
/// name the profiles of the repository; gs takes the font map of the engine
/// (`gsref::fonts`).
pub mod slots {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::{GS, bin, call, dir, raw, stream_bytes, without_gs};

    pub struct Case {
        pub name: &'static str,
        pub resources: &'static str,
        pub content: &'static str,
        /// Objects 5, 6, …: bodies as in the request.
        pub extra: &'static [&'static str],
    }

    /// Case `kinds` of `p3_filter`.
    pub const KINDS: Case = Case {
        name: "kinds",
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [94 0 114 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.9 0.2] /C1 [0.1 0.9 0.2] /N 1 >> /Extend [true true] >> >>",
        content: "0.1 0.9 0.2 rg\n0.1 0.9 0.2 RG\nBT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET\n34 15 20 70 re f\nq 20 0 0 70 64 15 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q\nq 94 15 20 70 re W n /Sh0 sh Q\nq 20 0 0 70 124 15 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q\n20 w 164 15 m 164 85 l S\nBT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET",
        extra: &["<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream"],
    };

    pub const MAX: u64 = 1 << 24;
    pub const WIDTH: usize = 240;

    pub fn case_pdf(case: &Case) -> Vec<u8> {
        let mut objs = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 100] /Resources << {} >> /Contents \
                 4 0 R >>",
                case.resources
            )
            .into_bytes(),
            stream_bytes("", case.content.as_bytes()),
        ];
        objs.extend(case.extra.iter().map(|body| body.as_bytes().to_vec()));
        raw(&objs)
    }

    pub fn repo(path: &str) -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
            .canonicalize()
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .display()
            .to_string()
    }

    /// The profiles of the repository, for both programs: gs never reads its own defaults.
    pub fn profile_keys() -> Vec<String> {
        let dir = "crates/ifpdf-color/profiles";
        vec![
            format!(
                "-sDefaultGrayProfile={}",
                repo(&format!("{dir}/sGrey-v4.icc"))
            ),
            format!("-sDefaultRGBProfile={}", repo(&format!("{dir}/sRGB.icc"))),
            format!(
                "-sDefaultCMYKProfile={}",
                repo(&format!("{dir}/ISOcoated_v2_bas.ICC"))
            ),
            format!(
                "-sOutputICCProfile={}",
                repo(&format!("{dir}/ISOcoated_v2_bas.ICC"))
            ),
        ]
    }

    /// One run: the program writes the file `out` (and the plates of `tiffsep`) into `d`.
    pub fn run(d: &Path, gs: bool, device: &str, keys: &[&str], out: &str) -> std::process::Output {
        let mut args: Vec<String> = ["-q", "-dBATCH", "-dNOPAUSE", "-r72"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.push(format!("-sDEVICE={device}"));
        if device.starts_with("tiff") {
            args.push("-sCompression=none".into());
        }
        args.extend(profile_keys());
        if gs {
            let (map, _) = gsref::fonts::prepare(&d.join("gsfonts")).expect("font map");
            args.push("-dSAFER".into());
            args.push("-dNONATIVEFONTMAP".into());
            args.push(format!("-sFONTMAP={}", map.display()));
            args.push(format!(
                "--permit-file-read={}/",
                repo("crates/ifpdf-color/profiles")
            ));
            args.push(format!(
                "--permit-file-read={}/",
                d.join("gsfonts").display()
            ));
            // The profiles the colour keys name.
            args.push(format!(
                "--permit-file-read={}/",
                repo("crates/ifpdf-icc/tests/fixtures/icc")
            ));
            for path in keys.iter().filter_map(|key| key.split_once('=')) {
                let path = Path::new(path.1);
                if let (true, Some(folder)) = (path.is_absolute(), path.parent()) {
                    args.push(format!("--permit-file-read={}/", folder.display()));
                }
            }
        }
        args.extend(keys.iter().map(|s| s.to_string()));
        args.push("-o".into());
        args.push(out.into());
        args.push("in.pdf".into());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let program = if gs { PathBuf::from(GS) } else { bin() };
        call(&program, &args, d)
    }

    pub fn ok(d: &Path, gs: bool, device: &str, keys: &[&str], out: &str) {
        let done = run(d, gs, device, keys, &format!("{out}.tif"));
        assert!(
            done.status.success(),
            "{} {device} {keys:?}: {}",
            if gs { "gs" } else { "ours" },
            String::from_utf8_lossy(&done.stderr)
        );
    }

    /// The files of a run whose names start with `stem`: name → bytes.
    pub fn files(d: &Path, stem: &str) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in std::fs::read_dir(d).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_file() && name.starts_with(stem) {
                out.insert(
                    name[stem.len()..].to_string(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
        out
    }

    /// Probe values of the eight slots, by plate: ink, 0 — none. `tiff32nc` — `C`, `M`, `Y`,
    /// `K` of the composite; `tiffsep` — every plate file, by the rest of its name.
    pub fn probes(d: &Path, device: &str, stem: &str) -> BTreeMap<String, [u8; 8]> {
        let at = |i: usize| 50 * WIDTH + 14 + 30 * i;
        let mut out = BTreeMap::new();
        for (rest, bytes) in files(d, stem) {
            if rest == ".tif" && device == "tiff32nc" {
                let (w, _, raw) = gsref::read::tiff_composite(&bytes, MAX).expect("composite");
                assert_eq!(w as usize, WIDTH);
                for (c, name) in ["C", "M", "Y", "K"].iter().enumerate() {
                    out.insert(
                        name.to_string(),
                        std::array::from_fn(|i| raw[at(i) * 4 + c]),
                    );
                }
            } else if rest != ".tif" {
                let plate = gsref::read::tiff(&bytes, MAX).expect("plate");
                assert_eq!(plate.width as usize, WIDTH);
                let gsref::Samples::U8(ink) = plate.ink else {
                    panic!("{rest}: 8 bit expected")
                };
                out.insert(rest, std::array::from_fn(|i| ink[at(i)]));
            }
        }
        assert!(!out.is_empty(), "{stem}: no plates");
        out
    }

    pub fn near(a: &BTreeMap<String, [u8; 8]>, b: &BTreeMap<String, [u8; 8]>, slot: usize) -> bool {
        a.len() == b.len()
            && a.iter().all(|(plate, values)| {
                b.get(plate)
                    .is_some_and(|other| values[slot].abs_diff(other[slot]) <= 1)
            })
    }

    /// "= gs" of one case on one device: for each key set the slots kept by the base run are
    /// within ±1 of gs. `kept` — how many slots the base run must keep; `skip` — slots left
    /// out for a set (key set index, slot): deliberate differences.
    pub fn equals_gs(
        test: &str,
        case: &Case,
        device: &str,
        sets: &[&[&str]],
        kept: usize,
        skip: &[(usize, usize)],
    ) {
        if without_gs(test) {
            return;
        }
        let d = dir(&format!("{test}_{}_{device}", case.name));
        std::fs::write(d.join("in.pdf"), case_pdf(case)).unwrap();
        // `over` overprints a spot ink: ours is drawn as in print without the key, gs through the
        // alternate colour.
        let own: &[&str] = match (case.name, device) {
            ("over", "tiff32nc") => &["-difPDFProof=false"],
            _ => &[],
        };
        ok(&d, false, device, own, "ob");
        ok(&d, true, device, &[], "gb");
        let (ours, gs) = (probes(&d, device, "ob"), probes(&d, device, "gb"));
        let slots: Vec<usize> = (0..8).filter(|&slot| near(&ours, &gs, slot)).collect();
        eprintln!("{test} {} {device}: base slots kept {slots:?}", case.name);
        assert_eq!(
            slots.len(),
            kept,
            "{} {device}: slots kept {slots:?}",
            case.name
        );
        for (n, keys) in sets.iter().enumerate() {
            ok(&d, false, device, keys, &format!("o{n}"));
            ok(&d, true, device, keys, &format!("g{n}"));
            let ours = probes(&d, device, &format!("o{n}"));
            let gs = probes(&d, device, &format!("g{n}"));
            for &slot in &slots {
                if skip.contains(&(n, slot)) {
                    continue;
                }
                assert!(
                    near(&ours, &gs, slot),
                    "{} {device} {keys:?}, slot {slot}: ours {ours:?}, gs {gs:?}",
                    case.name
                );
            }
        }
    }
}

/// 1-bit readers: `gsref::read` decodes 8 and 16 bit only. Pixels come out one byte per
/// sample, 0 or 1 as stored; padding bits are not compared.
pub mod onebit {
    use std::collections::BTreeMap;

    /// The first IFD of a TIFF: every tag's values (RATIONAL as numerator, denominator; an
    /// UNDEFINED or ASCII value as its count) and the strips joined.
    pub struct Tiff {
        pub tags: BTreeMap<u16, Vec<u64>>,
        pub strips: Vec<u8>,
    }

    impl Tiff {
        pub fn tag(&self, tag: u16) -> Option<u64> {
            self.tags.get(&tag).and_then(|v| v.first().copied())
        }

        /// Width, height, samples per pixel and the unpacked samples; the strips must be
        /// uncompressed (tag 259 = 1).
        pub fn pixels(&self) -> (u32, u32, u32, Vec<u8>) {
            assert_eq!(self.tag(259), Some(1), "uncompressed strips only");
            assert_eq!(self.tag(258).unwrap_or(1), 1, "1 bit per sample");
            let w = self.tag(256).expect("width") as u32;
            let h = self.tag(257).expect("height") as u32;
            let spp = self.tag(277).unwrap_or(1) as u32;
            (w, h, spp, unpack(&self.strips, w * spp, h))
        }
    }

    /// TIFF 6.0 section 2: header, the first IFD, the strips.
    pub fn tiff(t: &[u8]) -> Tiff {
        let le = &t[..2] == b"II";
        let u16_at = |at: usize| {
            let b = [t[at], t[at + 1]];
            u64::from(if le {
                u16::from_le_bytes(b)
            } else {
                u16::from_be_bytes(b)
            })
        };
        let u32_at = |at: usize| {
            let b: [u8; 4] = t[at..at + 4].try_into().unwrap();
            u64::from(if le {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            })
        };
        let ifd = u32_at(4) as usize;
        let mut tags = BTreeMap::new();
        for i in 0..u16_at(ifd) as usize {
            let at = ifd + 2 + 12 * i;
            let (tag, kind, count) = (u16_at(at) as u16, u16_at(at + 2), u32_at(at + 4) as usize);
            let size = match kind {
                3 => 2,
                4 => 4,
                5 => 8,
                _ => 1,
            };
            let src = if size * count <= 4 {
                at + 8
            } else {
                u32_at(at + 8) as usize
            };
            let values = match kind {
                3 => (0..count).map(|k| u16_at(src + 2 * k)).collect(),
                4 => (0..count).map(|k| u32_at(src + 4 * k)).collect(),
                5 => (0..2 * count).map(|k| u32_at(src + 4 * k)).collect(),
                _ => vec![count as u64],
            };
            tags.insert(tag, values);
        }
        let mut strips = Vec::new();
        for (&o, &c) in tags[&273].iter().zip(&tags[&279]) {
            strips.extend_from_slice(&t[o as usize..(o + c) as usize]);
        }
        Tiff { tags, strips }
    }

    /// Rows of `w` bits each, padded to a byte, into one byte per bit.
    pub fn unpack(rows: &[u8], w: u32, h: u32) -> Vec<u8> {
        let bytes = (w as usize).div_ceil(8);
        let mut out = Vec::with_capacity(w as usize * h as usize);
        for row in rows.chunks_exact(bytes).take(h as usize) {
            out.extend((0..w as usize).map(|x| (row[x / 8] >> (7 - x % 8)) & 1));
        }
        assert_eq!(out.len(), w as usize * h as usize, "short raster");
        out
    }

    /// PBM P4 images one after another (Netpbm PBM): (width, height, pixels with 1 = black);
    /// a comment line (gs writes one) is skipped.
    pub fn pbm(mut b: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
        let mut images = Vec::new();
        while !b.is_empty() {
            let mut fields = Vec::new();
            let mut at = 2;
            assert_eq!(&b[..2], b"P4", "P4");
            while fields.len() < 2 {
                match b[at] {
                    b'#' => {
                        while b[at] != b'\n' {
                            at += 1;
                        }
                    }
                    c if c.is_ascii_digit() => {
                        let start = at;
                        while b[at].is_ascii_digit() {
                            at += 1;
                        }
                        let text = std::str::from_utf8(&b[start..at]).unwrap();
                        fields.push(text.parse::<u32>().unwrap());
                        continue;
                    }
                    _ => {}
                }
                at += 1;
            }
            at += 1;
            let (w, h) = (fields[0], fields[1]);
            let len = (w as usize).div_ceil(8) * h as usize;
            images.push((w, h, unpack(&b[at..at + len], w, h)));
            b = &b[at + len..];
        }
        images
    }

    /// PNG (3rd ed.): IHDR (width, height, bit depth, colour type), the chunk names, and the
    /// pixels of a 1-bit gray image: IDAT inflated, each row's filter undone (§9.2, types 0–4;
    /// below 8 bits the byte to the left is the previous byte).
    pub fn png(b: &[u8]) -> (u32, u32, u8, u8, Vec<String>, Vec<u8>) {
        assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
        let (mut at, mut names, mut idat) = (8, Vec::new(), Vec::new());
        let mut head = (0, 0, 0, 0);
        while at < b.len() {
            let len = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
            let name = std::str::from_utf8(&b[at + 4..at + 8]).unwrap().to_string();
            let data = &b[at + 8..at + 8 + len];
            if name == "IHDR" {
                let be = |k: usize| u32::from_be_bytes(data[k..k + 4].try_into().unwrap());
                head = (be(0), be(4), data[8], data[9]);
            } else if name == "IDAT" {
                idat.extend_from_slice(data);
            }
            names.push(name);
            at += 12 + len;
        }
        let (w, h, depth, colour) = head;
        assert_eq!((depth, colour), (1, 0), "1-bit gray PNG");
        let mut raw = Vec::new();
        ifpdf_cos::filter::inflate(&idat, 1 << 28, |p| raw.extend_from_slice(p)).expect("IDAT");
        let bytes = (w as usize).div_ceil(8);
        let mut prev = vec![0u8; bytes];
        let mut rows = Vec::with_capacity(bytes * h as usize);
        for line in raw.chunks_exact(bytes + 1).take(h as usize) {
            let (kind, data) = (line[0], &line[1..]);
            let mut cur = vec![0u8; bytes];
            for x in 0..bytes {
                let a = if x > 0 { cur[x - 1] } else { 0 };
                let (up, c) = (prev[x], if x > 0 { prev[x - 1] } else { 0 });
                let pred = match kind {
                    0 => 0,
                    1 => a,
                    2 => up,
                    3 => ((u16::from(a) + u16::from(up)) / 2) as u8,
                    4 => {
                        let p = i16::from(a) + i16::from(up) - i16::from(c);
                        let (pa, pb, pc) = (
                            (p - i16::from(a)).abs(),
                            (p - i16::from(up)).abs(),
                            (p - i16::from(c)).abs(),
                        );
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            up
                        } else {
                            c
                        }
                    }
                    other => panic!("PNG filter type {other}"),
                };
                cur[x] = data[x].wrapping_add(pred);
            }
            rows.extend_from_slice(&cur);
            prev = cur;
        }
        (w, h, depth, colour, names, unpack(&rows, w, h))
    }
}

/// The stderr lines whose text names another program, an embedded library or an internal label:
/// the `Error: ` or `Warning: ` prefix and the code are cut, then the names and label shapes of
/// the `Prog` rule are looked for, with the operator `gs` (ISO 32000-2 Table 57) left alone.
/// Catches a text assembled at run time, which `Prog` cannot see.
pub fn foreign_lines(err: &str) -> Vec<String> {
    err.lines()
        .filter(|line| foreign(text_of(line)))
        .map(str::to_owned)
        .collect()
}

/// A stderr line without its `Error: ` or `Warning: ` prefix and its code.
fn text_of(line: &str) -> &str {
    let Some(rest) = line
        .strip_prefix("Error: ")
        .or_else(|| line.strip_prefix("Warning: "))
    else {
        return line;
    };
    match rest.split_once(": ") {
        Some((code, text)) if code.contains('.') && !code.contains(' ') => text,
        _ => rest,
    }
}

fn foreign(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let word = |at: usize, len: usize, extra: &[u8]| {
        let b = lower.as_bytes();
        let ok = |c: u8| !(c.is_ascii_alphanumeric() || c == b'_' || extra.contains(&c));
        (at == 0 || ok(b[at - 1])) && b.get(at + len).is_none_or(|&c| ok(c))
    };
    let found = |name: &str, extra: &[u8]| {
        lower
            .match_indices(name)
            .any(|(at, _)| word(at, name.len(), extra))
    };
    let names = [
        "ghostscript",
        "mupdf",
        "mutool",
        "qpdf",
        "verapdf",
        "freetype",
        "lcms",
        "lcms2",
        "littlecms",
        "libjpeg",
        "openjpeg",
    ];
    names.iter().any(|n| found(n, b"/-")) || gs_word(text) || label(text)
}

/// `gs` as a word that is not the operator: not after `/`, not in a dotted code (`gs.` followed by
/// a letter, a digit or `_`), not the operator prefix `gs:` where a text starts (at the start or
/// after `: `), not after a name operand with only whitespace after it (`/GS0 gs`), not next to
/// the word `operator`.
fn gs_word(text: &str) -> bool {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    text.match_indices("gs").any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| b[i]);
        let after = b.get(at + 2).copied();
        let edge = |c: Option<u8>| c.is_none_or(|c| !word(c));
        if !edge(before) || !edge(after) || before == Some(b'/') || before == Some(b'.') {
            return false;
        }
        if after == Some(b'.') && b.get(at + 3).copied().is_some_and(word) {
            return false;
        }
        if after == Some(b':') && (at == 0 || text[..at].ends_with(": ")) {
            return false;
        }
        let head = text[..at].trim_end();
        let tail = text[at + 2..].trim_start();
        let name_before = tail.is_empty()
            && head
                .rsplit(char::is_whitespace)
                .next()
                .is_some_and(|w| w.starts_with('/') && w.len() > 1);
        !(name_before || head.ends_with("operator") || tail.starts_with("operator"))
    })
}

/// The label shapes of the `Prog` rule: `(` with one or two capitals and digits closed by a later
/// `)` (`(K20)`, `(E8, E9)`, `(SG8)`, `(M8, class 2)`, `(T6 a)`, `(M8, see (x))`), `S1-<digits>`,
/// `R5:` or `R5+:`, `task R<digits>`, `tasks R<digits>`, `queue line <digits>`,
/// `research/<digits>`, `gs-repair` (a label of the render's census).
fn label(text: &str) -> bool {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let bound = |at: usize| at == 0 || !word(b[at - 1]);
    // The end of the digits at `from`; None where there is none.
    let digits = |from: usize| {
        let n = b.get(from..).map_or(0, |rest| {
            rest.iter().take_while(|c| c.is_ascii_digit()).count()
        });
        (n > 0).then_some(from + n)
    };
    // `needle` at a word start, followed by digits.
    let numbered = |needle: &str| {
        text.match_indices(needle)
            .any(|(at, _)| bound(at) && digits(at + needle.len()).is_some())
    };
    let paren = text.match_indices('(').any(|(at, _)| {
        let capitals = b[at + 1..]
            .iter()
            .take_while(|c| c.is_ascii_uppercase())
            .count();
        if !(1..=2).contains(&capitals) {
            return false;
        }
        let Some(i) = digits(at + 1 + capitals) else {
            return false;
        };
        text[i..].contains(')')
    });
    let task = text.match_indices('R').any(|(at, _)| {
        bound(at)
            && digits(at + 1).is_some_and(|i| {
                let i = if b.get(i) == Some(&b'+') { i + 1 } else { i };
                b.get(i) == Some(&b':')
            })
    });
    let repair = text
        .match_indices("gs-repair")
        .any(|(at, _)| bound(at) && !b.get(at + 9).copied().is_some_and(word));
    paren
        || numbered("S1-")
        || task
        || numbered("task R")
        || numbered("tasks R")
        || numbered("queue line ")
        || text
            .match_indices("research/")
            .any(|(at, _)| digits(at + 9).is_some())
        || repair
}
