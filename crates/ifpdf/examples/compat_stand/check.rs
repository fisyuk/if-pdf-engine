//! Reading the output without unpacking pixels, the `pdfwrite` page-painted flag, the corpus
//! sample selection. Shared by the example `compat_stand`, the tests `compat_stand` and `callers`
//! (`#[path]`).
#![allow(dead_code)]

use ifpdf_model::{Bytes, Document};

/// The device output format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Tiff,
    Pam,
    Psd,
    Pbm,
    /// `inkcov`, `ink_cov`: lines of text.
    Lines,
    Pdf,
    /// `nullpage`: no output.
    Null,
}

/// Device → output extension and format. Outside the table — `None`.
pub fn device_kind(device: &str) -> Option<(&'static str, Kind)> {
    Some(match device {
        "png16m" | "pngalpha" | "png16malpha" | "pnggray" | "pngmono" | "pngmonod" => {
            ("png", Kind::Png)
        }
        "jpeg" | "jpeggray" | "jpegcmyk" => ("jpg", Kind::Jpeg),
        "tiffsep" | "tiff32nc" | "tiff64nc" | "tiff24nc" | "tiffgray" | "tiffscaled32"
        | "tiffscaled8" | "tiffscaled24" | "tiffsep1" | "tiffscaled" | "tiffscaled4" => {
            ("tif", Kind::Tiff)
        }
        "pamcmyk32" => ("pam", Kind::Pam),
        "psdcmyk" | "psdcmyk16" | "psdrgb" | "psdrgb16" => ("psd", Kind::Psd),
        "pbmraw" => ("pbm", Kind::Pbm),
        "inkcov" | "ink_cov" => ("txt", Kind::Lines),
        "pdfwrite" => ("pdf", Kind::Pdf),
        "nullpage" => ("", Kind::Null),
        _ => return None,
    })
}

/// The frames of a file (W × H each) from the headers; `None` — not readable.
pub fn frames(kind: Kind, b: &[u8]) -> Option<Vec<(u32, u32)>> {
    match kind {
        Kind::Png => png(b).map(|f| vec![f]),
        Kind::Jpeg => jpeg(b).map(|f| vec![f]),
        Kind::Tiff => tiff(b),
        Kind::Pam => pam(b),
        Kind::Psd => psd(b).map(|f| vec![f]),
        Kind::Pbm => pbm(b),
        Kind::Lines | Kind::Pdf | Kind::Null => None,
    }
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// PNG: IHDR is the first chunk after the signature.
fn png(b: &[u8]) -> Option<(u32, u32)> {
    (b.get(..8)? == b"\x89PNG\r\n\x1a\n" && b.get(12..16)? == b"IHDR")
        .then(|| Some((be32(b, 16)?, be32(b, 20)?)))?
}

/// JPEG: the first SOF marker (C0–CF, except C4, C8, CC).
fn jpeg(b: &[u8]) -> Option<(u32, u32)> {
    if b.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2;
    loop {
        while *b.get(i)? != 0xFF {
            i += 1;
        }
        while *b.get(i)? == 0xFF {
            i += 1;
        }
        let marker = *b.get(i)?;
        i += 1;
        if matches!(marker, 0xD0..=0xD9 | 0x01) {
            continue;
        }
        let len = usize::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let h = u16::from_be_bytes([*b.get(i + 3)?, *b.get(i + 4)?]);
            let w = u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]);
            return Some((u32::from(w), u32::from(h)));
        }
        i += len;
    }
}

/// TIFF: tags 256, 257 of every IFD of the chain, `II` and `MM`; classic TIFF (signature 42) and
/// BigTIFF (signature 43: 8-byte offsets, the IFD entry count is 8 bytes, an entry — 20 bytes, type
/// 16 — LONG8; https://www.awaresystems.be/imaging/tiff/bigtiff.html). Our `tiffsep` at 60 008 × 60
/// 008 writes BigTIFF (measured).
fn tiff(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let le = match b.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let int = |i: usize, n: usize| -> Option<u64> {
        let x = b.get(i..i.checked_add(n)?)?;
        let mut v = 0u64;
        for k in 0..n {
            let byte = if le { x[n - 1 - k] } else { x[k] };
            v = (v << 8) | u64::from(byte);
        }
        Some(v)
    };
    // (the offset size, the entry count size, the entry size)
    let (off, cnt, ent): (usize, usize, usize) = match int(2, 2)? {
        42 => (4, 2, 12),
        43 if int(4, 2)? == 8 && int(6, 2)? == 0 => (8, 8, 20),
        _ => return None,
    };
    let at = |i: u64| usize::try_from(i).ok();
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let mut ifd = at(int(4 + 4 * (off / 8), off)?)?;
    while ifd != 0 {
        if seen.contains(&ifd) || seen.len() > 100_000 {
            return None;
        }
        seen.push(ifd);
        let n = at(int(ifd, cnt)?)?;
        let (mut w, mut h) = (None, None);
        for k in 0..n {
            let e = ifd.checked_add(cnt)?.checked_add(ent.checked_mul(k)?)?;
            let v = e.checked_add(4 + off)?;
            let v = match int(e + 2, 2)? {
                3 => int(v, 2)?,
                4 => int(v, 4)?,
                16 if off == 8 => int(v, 8)?,
                _ => continue,
            };
            match int(e, 2)? {
                256 => w = Some(u32::try_from(v).ok()?),
                257 => h = Some(u32::try_from(v).ok()?),
                _ => {}
            }
        }
        out.push((w?, h?));
        ifd = at(int(
            ifd.checked_add(cnt)?.checked_add(ent.checked_mul(n)?)?,
            off,
        )?)?;
    }
    Some(out)
}

/// A PNM/PAM header word: skipping blanks and `#` comments.
fn word<'a>(b: &'a [u8], i: &mut usize) -> Option<&'a [u8]> {
    loop {
        match *b.get(*i)? {
            b'#' => {
                while *b.get(*i)? != b'\n' {
                    *i += 1;
                }
            }
            c if c.is_ascii_whitespace() => *i += 1,
            _ => break,
        }
    }
    let start = *i;
    while b.get(*i).is_some_and(|c| !c.is_ascii_whitespace()) {
        *i += 1;
    }
    Some(&b[start..*i])
}

fn number(w: &[u8]) -> Option<u64> {
    std::str::from_utf8(w).ok()?.parse().ok()
}

/// PAM: `WIDTH`, `HEIGHT` of each image; the data is skipped by `DEPTH`, `MAXVAL`.
fn pam(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if word(b, &mut i)? != b"P7" {
            return None;
        }
        let (mut w, mut h, mut depth, mut max) = (None, None, None, None);
        loop {
            match word(b, &mut i)? {
                b"ENDHDR" => break,
                b"WIDTH" => w = number(word(b, &mut i)?),
                b"HEIGHT" => h = number(word(b, &mut i)?),
                b"DEPTH" => depth = number(word(b, &mut i)?),
                b"MAXVAL" => max = number(word(b, &mut i)?),
                b"TUPLTYPE" => {
                    word(b, &mut i)?;
                }
                _ => return None,
            }
        }
        i += 1;
        let (w, h) = (w?, h?);
        let sample = if max? > 255 { 2 } else { 1 };
        i = i.checked_add(usize::try_from(w * h * depth? * sample).ok()?)?;
        if i > b.len() {
            return None;
        }
        out.push((u32::try_from(w).ok()?, u32::try_from(h).ok()?));
    }
    (!out.is_empty()).then_some(out)
}

/// PSD: the height — bytes 14–17, the width — 18–21, big-endian.
fn psd(b: &[u8]) -> Option<(u32, u32)> {
    (b.get(..4)? == b"8BPS").then(|| Some((be32(b, 18)?, be32(b, 14)?)))?
}

/// PBM (`P4`): the width and height of each image.
fn pbm(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if word(b, &mut i)? != b"P4" {
            return None;
        }
        let w = number(word(b, &mut i)?)?;
        let h = number(word(b, &mut i)?)?;
        i += 1;
        i = i.checked_add(usize::try_from(w.div_ceil(8) * h).ok()?)?;
        if i > b.len() {
            return None;
        }
        out.push((u32::try_from(w).ok()?, u32::try_from(h).ok()?));
    }
    (!out.is_empty()).then_some(out)
}

/// A `pdfwrite` page: the effective boxes from the start of MediaBox (Media, Crop, Bleed, Trim,
/// Art), `/Rotate`, `/UserUnit` (`ifpdf-info`, as `sheets` in `tests/pdfwrite_gs.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub boxes: [[f64; 4]; 5],
    pub rotate: u16,
    pub unit: f64,
}

impl Sheet {
    /// Equal within 0.01 pt.
    pub fn near(&self, o: &Sheet) -> bool {
        self.rotate == o.rotate
            && (self.unit - o.unit).abs() <= 1e-6
            && self
                .boxes
                .iter()
                .flatten()
                .zip(o.boxes.iter().flatten())
                .all(|(a, b)| (a - b).abs() <= 0.01)
    }
}

fn open(bytes: &[u8]) -> Option<Document> {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).ok()
}

/// The PDF pages in page-number order; `None` — not readable.
pub fn sheets(bytes: &[u8]) -> Option<Vec<Sheet>> {
    let doc = open(bytes)?;
    let data = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .ok()?
        .data;
    let mut out: Vec<(u32, Sheet)> = Vec::new();
    for group in &data.pages {
        let b = group.boxes.as_ref()?;
        let (x, y) = (b.media[0], b.media[1]);
        let rel = |r: [f64; 4]| [r[0] - x, r[1] - y, r[2] - x, r[3] - y];
        let sheet = Sheet {
            boxes: [b.media, b.crop, b.bleed, b.trim, b.art].map(rel),
            rotate: group.rotate.unwrap_or(0),
            unit: group.user_unit.unwrap_or(1.0),
        };
        for [first, last] in &group.numbers {
            for n in *first..=*last {
                out.push((n, sheet.clone()));
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    (out.len() == data.page_count as usize).then(|| out.into_iter().map(|(_, s)| s).collect())
}

/// Whether the page has painting: the content has an operator other than `q`, `Q`, `cm`
/// (measurement G). By page; `None` — not readable.
pub fn drawing(bytes: &[u8]) -> Option<Vec<bool>> {
    let doc = open(bytes)?;
    let mut out = Vec::new();
    for n in 1..=doc.page_count() {
        let page = doc.page(n)?.ok()?;
        let mut data = Vec::new();
        for part in page.contents().ok()?.value {
            let stream = part.stream()?;
            let mut work = ifpdf_model::filter::Work::new(1 << 30);
            doc.decode(stream, 1 << 30, &mut work, |c| data.extend_from_slice(c))
                .ok()?;
            data.push(b'\n');
        }
        out.push(draws(&data));
    }
    Some(out)
}

/// The content operators: words outside strings, names, numbers and dictionaries.
pub fn draws(b: &[u8]) -> bool {
    let delim = |c: u8| c.is_ascii_whitespace() || b"()<>[]{}/%".contains(&c);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            _ if c.is_ascii_whitespace() || b"[]{}".contains(&c) => i += 1,
            b'%' => {
                while i < b.len() && b[i] != b'\n' && b[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                let mut depth = 0usize;
                while i < b.len() {
                    match b[i] {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
            }
            b'<' if b.get(i + 1) == Some(&b'<') => i += 2,
            b'>' if b.get(i + 1) == Some(&b'>') => i += 2,
            b'<' => {
                while i < b.len() && b[i] != b'>' {
                    i += 1;
                }
                i += 1;
            }
            _ => {
                let start = i;
                i += 1;
                while i < b.len() && !delim(b[i]) {
                    i += 1;
                }
                let w = &b[start..i];
                let numeric = w.iter().all(|c| c.is_ascii_digit() || b"+-.".contains(c));
                if c == b'/' || numeric || matches!(w, b"true" | b"false" | b"null") {
                    continue;
                }
                if !matches!(w, b"q" | b"Q" | b"cm") {
                    return true;
                }
            }
        }
    }
    false
}

/// The corpus sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    /// `*.pdf` case-insensitive.
    Web,
    /// Names `bN-NN.pdf`.
    Prod,
}

/// Whether a path (relative to the sample root) suits the sample — by file name.
pub fn fits(set: Set, path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match set {
        Set::Web => name.to_ascii_lowercase().ends_with(".pdf"),
        Set::Prod => {
            let Some(stem) = name.strip_suffix(".pdf") else {
                return false;
            };
            let Some((a, b)) = stem.split_once('-') else {
                return false;
            };
            a.strip_prefix('b')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
                && !b.is_empty()
                && b.bytes().all(|c| c.is_ascii_digit())
        }
    }
}

/// Selection: a name filter, sorting by the path bytes, every `step`-th from the first.
pub fn select(set: Set, paths: &[String], step: usize) -> Vec<String> {
    let mut list: Vec<&String> = paths.iter().filter(|p| fits(set, p)).collect();
    list.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    list.into_iter().step_by(step.max(1)).cloned().collect()
}

/// The output file of a side of a pair: the name and the frames (W × H each), `None` — not
/// readable.
pub type Out = (String, Option<Vec<(u32, u32)>>);

/// Spot-ink plates on a page for gs without `-dMaxSpots`: no more than 10.
///
pub const GS_SPOTS: usize = 10;

/// The `tiffsep` process plates.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// A `tiffsep` plate: `<base>(<ink>).<ext>`, where `<base>.<ext>` is the page file
/// from the same list (the shortest such base). The result — (the page file, the ink).
fn plate<'a>(name: &'a str, all: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let body = stem.strip_suffix(')')?;
    all.iter()
        .filter_map(|page| {
            let base = page.strip_suffix(ext)?.strip_suffix('.')?;
            let ink = body.strip_prefix(base)?.strip_prefix('(')?;
            Some((*page, base.len(), ink))
        })
        .min_by_key(|(_, len, _)| *len)
        .map(|(page, _, ink)| (page, ink))
}

/// The class 'spots over 10': gs without `-dMaxSpots` writes 10 spot-ink plates on a page, we
/// write all (principle 4). True if gs's names are a strict subset of ours; each extra file of
/// ours is a spot-ink plate of a page for which gs wrote exactly [`GS_SPOTS`] spot-ink plates;
/// the shared files are equal by frames and W × H.
///
pub fn spots_over_ten(gs: &[Out], ours: &[Out]) -> bool {
    let theirs: Vec<&str> = gs.iter().map(|f| f.0.as_str()).collect();
    let mine: Vec<&str> = ours.iter().map(|f| f.0.as_str()).collect();
    let same = gs
        .iter()
        .all(|g| ours.iter().any(|o| o.0 == g.0 && o.1 == g.1));
    let extra: Vec<&str> = mine
        .iter()
        .copied()
        .filter(|n| !theirs.contains(n))
        .collect();
    let spots = |page: &str| {
        theirs
            .iter()
            .filter_map(|n| plate(n, &theirs))
            .filter(|(p, ink)| *p == page && !PROCESS.contains(ink))
            .count()
    };
    same && !extra.is_empty()
        && extra.iter().all(|n| {
            plate(n, &mine).is_some_and(|(page, ink)| {
                !PROCESS.contains(&ink) && theirs.contains(&page) && spots(page) == GS_SPOTS
            })
        })
}

/// The codes of the K11 column 'render not ready / limit': an explicit refusal with `Error:` and
/// code 1 — not silently another output.
///
pub const GAP_CODES: [&str; 2] = ["render.not_ready", "pdf.limit"];

/// The K11 column 'render not ready / limit': gs gave an output (`gs_gave`), we have code 1 with a
/// code `err` from [`GAP_CODES`], and the 'Expectation' column of the row (`column`) does not
/// contain that code. The result — our code; otherwise `None`: a code from the column is outcome
/// (b), another code 1 with a gs output is 'red'.
pub fn render_gap(
    gs_gave: bool,
    code: Option<i64>,
    err: &str,
    column: &[&str],
) -> Option<&'static str> {
    if !gs_gave || code != Some(1) || column.contains(&err) {
        return None;
    }
    GAP_CODES.iter().copied().find(|c| *c == err)
}

/// The divergence class 'spots over 10' (`spots_over_ten`): in K11 — its own column, not 'a' and
/// not 'red'.
pub const SPOTS: &str = "плашки сверх 10";

/// The codes of the K11 column 'reader refusal': our reader refusal on the input with a gs output
/// is not 'red', but its own column with a count.
///
pub const READER_CODES: [&str; 1] = ["pdf.unsupported"];

/// The K11 column 'reader refusal'.
pub const READER: &str = "отказ читателя";

/// The class 'gs default rotation': the boxes and `/UserUnit` are equal, our `/Rotate` is 0, gs has
/// another — the `-dAutoRotatePages` heuristic of gs `pdfwrite`; with `-dAutoRotatePages=/None` in
/// the line the class disappears. With equal boxes the input's `/Rotate` is 0 (gs moves it into the
/// boxes), so our non-0 is our error, not a class.
///
pub const ROT_AUTO: &str = "поворот gs по умолчанию";

/// The class 'the input's `/Rotate` in gs's boxes': we have the input's `/Rotate` (principle 1), gs
/// moves the rotation into the page — gs's boxes are rotated (at 90 and 270 W and H swap), its
/// `/Rotate` is 0, without `/None` — any (the `-h` help).
pub const ROT_INPUT: &str = "/Rotate входа в боксах у gs";

/// The K11 column of the class [`ROT_AUTO`].
pub const ROTATION: &str = "поворот gs по умолчанию";

/// The K11 column of the class [`ROT_INPUT`] — a deliberate difference from the `-h` help: the
/// premise of decision 4 does not hold for the class.
pub const ROTATE_INPUT: &str = "/Rotate входа (справка -h)";

/// The `pdfwrite` page rotation class (`ours`, `gs` — in page-number order) or `None`:
/// [`ROT_INPUT`] if at least one page is rotated into the boxes by gs, otherwise [`ROT_AUTO`];
/// `None` — the pages are equal ([`Sheet::near`]) or at least one differs otherwise. `explicit` —
/// the line has `-dAutoRotatePages`: then only [`ROT_INPUT`] with gs `/Rotate` 0.
pub fn rotation(ours: &[Sheet], gs: &[Sheet], explicit: bool) -> Option<&'static str> {
    if ours.len() != gs.len() {
        return None;
    }
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= 0.01);
    let size = |r: [f64; 4], turn: bool| {
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        if turn {
            [0.0, 0.0, h, w]
        } else {
            [0.0, 0.0, w, h]
        }
    };
    let (mut auto, mut input) = (false, false);
    for (o, g) in ours.iter().zip(gs) {
        if o.near(g) {
            continue;
        }
        if (o.unit - g.unit).abs() > 1e-6 {
            return None;
        }
        let same = o.boxes.iter().zip(&g.boxes).all(|(a, b)| near(*a, *b));
        let turned = o.rotate % 90 == 0
            && o.rotate != 0
            && (!explicit || g.rotate == 0)
            && o.boxes
                .iter()
                .zip(&g.boxes)
                .all(|(a, b)| near(size(*a, o.rotate % 180 == 90), size(*b, false)));
        if same && !explicit && o.rotate == 0 {
            auto = true;
        } else if turned {
            input = true;
        } else {
            return None;
        }
    }
    match (auto, input) {
        (_, true) => Some(ROT_INPUT),
        (true, false) => Some(ROT_AUTO),
        _ => None,
    }
}

/// The outcome of a caller pair in K11.
///
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K11 {
    /// (a): both code 0, no divergence by item 5.
    Same,
    /// (b): our code 1 with a code from the 'Expectation' column.
    Refused,
    /// (v): gs gave no output (item 5); our outcome goes to the report.
    GsNone,
    /// The column [`SPOTS`].
    Spots,
    /// The column [`READER`]: our code.
    Reader(&'static str),
    /// The column [`ROTATION`].
    Rotation,
    /// The column [`ROTATE_INPUT`].
    RotateInput,
    /// The column 'render not ready / limit' (`render_gap`): our code.
    Gap(&'static str),
    /// Red.
    Red,
}

/// Outcome of a caller pair in K11. `code` is our exit code (`None`: a signal or 'time'),
/// `timed_out` is our 'time', `err` is the code of our `Error: <code>:` line (empty: no line),
/// `column` is the 'Expectation' column of the row, `div` is the divergence class at 'both code 0'
/// (`None`: a match). Red without reservation: a crash on our side and our code 1 without `Error:`.
/// Otherwise gs gave no exit — (v); at a gs exit, red is code 0 with a divergence outside
/// [`SPOTS`], [`ROT_AUTO`], [`ROT_INPUT`], code 1 outside the column, [`READER_CODES`] and the
/// `render_gap` column, our 'time'.
pub fn outcome(
    gs_gave: bool,
    code: Option<i64>,
    timed_out: bool,
    err: &str,
    column: &[&str],
    div: Option<&str>,
) -> K11 {
    let crashed = !matches!(code, Some(0 | 1)) && !timed_out;
    if crashed || (code == Some(1) && err.is_empty()) {
        return K11::Red;
    }
    if !gs_gave {
        return K11::GsNone;
    }
    match code {
        Some(0) if div.is_none() => K11::Same,
        Some(0) if div == Some(SPOTS) => K11::Spots,
        Some(0) if div == Some(ROT_AUTO) => K11::Rotation,
        Some(0) if div == Some(ROT_INPUT) => K11::RotateInput,
        Some(1) if column.contains(&err) => K11::Refused,
        Some(1) if READER_CODES.contains(&err) => READER_CODES
            .iter()
            .copied()
            .find(|c| *c == err)
            .map_or(K11::Red, K11::Reader),
        _ => render_gap(gs_gave, code, err, column).map_or(K11::Red, K11::Gap),
    }
}

/// Causes of the `render.not_ready` refusal from our stderr. The result is the pairs [task,
/// feature] in order without repeats: the whole task (`not supported yet`; with its subject, `not
/// supported yet: tiling pattern`), the feature without the kind in brackets; a group with kinds
/// only (`not repaired: (<kinds>)`) gives the pair [task, "(<kinds>)"]. `None`: there is no line
/// or it does not parse.
///
///
///
///
pub fn not_ready_causes(stderr: &str) -> Option<Vec<(String, String)>> {
    let line = stderr
        .lines()
        .find_map(|l| l.strip_prefix("Error: render.not_ready: "))?;
    let line = line.strip_suffix(ifpdf_render::DRAFT_HINT).unwrap_or(line);
    let mut rest = match line.find(": page ") {
        Some(i) => {
            let page = &line[i + ": page ".len()..];
            let (n, tail) = page.split_once(": ")?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            tail
        }
        None => line,
    };
    let mut out: Vec<(String, String)> = Vec::new();
    loop {
        let (task, after) = rest.split_once(": ")?;
        // Words with a subject (`not supported yet: tiling pattern: <feature>`): the task runs to
        // the last ": " before the features.
        let end = after.find(['(', ';']).unwrap_or(after.len());
        let (task, after) = match after[..end].rfind(": ") {
            Some(i) => (&rest[..task.len() + 2 + i], &after[i + 2..]),
            None => (task, after),
        };
        let end = after.find(['(', ';']).unwrap_or(after.len());
        // The kinds in brackets after the features, nested brackets included.
        let kinds = if after[end..].starts_with('(') {
            let mut depth = 0usize;
            let close = after[end..].char_indices().find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(i)
            })?;
            &after[end..end + close + 1]
        } else {
            ""
        };
        let names: Vec<&str> = match after[..end].trim_end() {
            // A group with kinds only (`not repaired: (<kinds>)`): its kinds stand for the feature.
            "" if end == 0 && !kinds.is_empty() => vec![kinds],
            "" => return None,
            names => names.split(", ").collect(),
        };
        let feature = |name: &str| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        if end > 0 && !names.iter().all(|name| feature(name)) {
            return None;
        }
        for name in names {
            let pair = (task.to_owned(), name.to_owned());
            if !out.contains(&pair) {
                out.push(pair);
            }
        }
        rest = &after[end + kinds.len()..];
        match rest.strip_prefix("; ") {
            Some(r) => rest = r,
            None if rest.is_empty() => return Some(out),
            None => return None,
        }
    }
}

/// Our `error` record: the first `Error: …` line of stderr as a whole, the input path `input`
/// replaced by `<in>`; `None`: there is no line.
pub fn error_line(stderr: &str, input: &str) -> Option<String> {
    let line = stderr.lines().find(|l| l.starts_with("Error: "))?;
    Some(if input.is_empty() {
        line.to_owned()
    } else {
        line.replace(input, "<in>")
    })
}

/// Limit of `detail`, bytes.
pub const DETAIL_MAX: usize = 200;

/// `detail` of an `error` line: the text after the code without the place `<in>: str. N: ` (the
/// Russian 'str.', letter by letter) or `<in>: `, no longer than [`DETAIL_MAX`] bytes, cut at a
/// character boundary. The place `<in>: page N: ` too: both forms are in our `REC` 2 records
/// (`pdf.unsupported`, measurement P6b).
pub fn detail(error: &str) -> String {
    let rest = error.strip_prefix("Error: ").unwrap_or(error);
    let mut rest = rest.split_once(": ").map_or("", |(_, r)| r);
    if let Some(r) = rest.strip_prefix("<in>: ") {
        rest = r;
        if let Some(page) = rest
            .strip_prefix("стр. ")
            .or_else(|| rest.strip_prefix("page "))
            && let Some((n, r)) = page.split_once(": ")
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
        {
            rest = r;
        }
    }
    let mut end = rest.len().min(DETAIL_MAX);
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    rest[..end].to_owned()
}

/// A `%8.5f` number in units of 10⁻⁵ without `f64`: digits, a point, exactly five digits;
/// otherwise `None`.
pub fn fixed5(text: &str) -> Option<i64> {
    let (int, frac) = text.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || frac.len() != 5 || !digits(frac) || int.len() > 12 {
        return None;
    }
    Some(int.parse::<i64>().ok()? * 100_000 + frac.parse::<i64>().ok()?)
}

/// `cov` of the `inkcov`, `ink_cov` output: per page line, C, M, Y, K in units of 10⁻⁵. A
/// page line: its first four words are read by [`fixed5`]; other lines are skipped.
///
pub fn cov(stdout: &str) -> Vec<[i64; 4]> {
    stdout
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().take(4).collect();
            if w.len() != 4 {
                return None;
            }
            Some([fixed5(w[0])?, fixed5(w[1])?, fixed5(w[2])?, fixed5(w[3])?])
        })
        .collect()
}
