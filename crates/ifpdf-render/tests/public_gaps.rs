//! Synthetics of the gaps of public sets against gs. The hashes — `tests/public_gaps.tsv` (stand
//! `tests/r11/harness.rs`). The cases — as the measurements of step 0: WinAnsi, note 3 (R2), a
//! stroke in a `d1` glyph (R3), MMType1 (R4), Widget without `/AP` (R5), xref (R6), part 2 —
//! `/DefaultGray`, `/DefaultCMYK` (`dgc-*`). The Type 1 and CFF fonts are built here; TrueType —
//! Liberation Sans 2.1.5 of the engine's map.
//!
//!
//!
//! Catches: a raster ≠ gs on the gaps of the public sets (WinAnsi, Type 1/MM, d1, widgets, xref,
//! `/DefaultRGB`, `/DefaultGray`/`/DefaultCMYK`); axes: 72 and 300 ppi on `tiffsep`; `psdcmyk16` —
//! one case per family of wa, x, w, mm, d1, all cases of dr and dgc; dgc at 300 ppi only with an
//! image or a shading — sampled paths; dr at 72 ppi only.

mod common;
#[path = "r11/harness.rs"]
mod harness;

use harness::{Case, Expect, case};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/public_gaps.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test public_gaps";
const TITLE: &str = "gaps of the public suites";

/// At 72 ppi gs adjusts the stroke itself (`/SA` is `false` by default, ISO 32000-2 table 51 and
/// 10.7.5), the pixels of these cases match.
///
const STROKE_SA: &str = "table 51 and 10.7.5";
/// A stroke in a `d1` glyph has the nonstroking colour of the show at every size.
const D1_STROKE: &str = "ISO 32000-2 Table 111";

// ---------------------------------------------------------------- PDF

#[derive(Default)]
struct Doc {
    objs: Vec<Vec<u8>>,
}

impl Doc {
    fn add(&mut self, body: impl Into<Vec<u8>>) -> usize {
        self.objs.push(body.into());
        self.objs.len()
    }

    fn reserve(&mut self) -> usize {
        self.add(Vec::new())
    }

    fn bytes(&self, root: usize) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offs = Vec::new();
        for (i, body) in self.objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let x = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", self.objs.len() + 1).as_bytes(),
        );
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{x}\n%%EOF\n",
                self.objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// A `media` page with the content `content`, the resources `res`, the page keys `page` and the
    /// catalog keys `cat`.
    fn finish(
        mut self,
        content: &[u8],
        res: &str,
        media: (u32, u32),
        page: &str,
        cat: &str,
    ) -> Vec<u8> {
        let c = self.add(stream("", content));
        let pages = self.reserve();
        let pg = self.reserve();
        self.objs[pg - 1] = format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 {} {}] /Resources << {res} >> \
             /Contents {c} 0 R {page} >>",
            media.0, media.1
        )
        .into_bytes();
        self.objs[pages - 1] = format!("<< /Type /Pages /Kids [{pg} 0 R] /Count 1 >>").into_bytes();
        let root = self.add(format!("<< /Type /Catalog /Pages {pages} 0 R {cat} >>"));
        self.bytes(root)
    }
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

// ---------------------------------------------------------------- fonts

/// The number of a Type 1 and Type 2 charstring (−1131…1131).
fn num(v: i32) -> Vec<u8> {
    match v {
        -107..=107 => vec![(v + 139) as u8],
        108..=1131 => {
            let v = v - 108;
            vec![(247 + v / 256) as u8, (v % 256) as u8]
        }
        -1131..=-108 => {
            let v = -v - 108;
            vec![(251 + v / 256) as u8, (v % 256) as u8]
        }
        _ => panic!("{v}"),
    }
}

enum Cs {
    N(i32),
    Op(u8),
}

fn charstring(prog: &[Cs]) -> Vec<u8> {
    prog.iter()
        .flat_map(|p| match p {
            Cs::N(v) => num(*v),
            Cs::Op(op) => vec![*op],
        })
        .collect()
}

fn encrypt(plain: &[u8], mut r: u16) -> Vec<u8> {
    plain
        .iter()
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = (u16::from(c).wrapping_add(r))
                .wrapping_mul(52845)
                .wrapping_add(22719);
            c
        })
        .collect()
}

const HSBW: u8 = 13;
const RMOVETO: u8 = 21;
const RLINETO: u8 = 5;
const CLOSEPATH: u8 = 9;
const ENDCHAR: u8 = 14;

/// Type 1 (`FontFile`): the glyphs `.notdef`, `bullet` (a square), `A` (a triangle); with `blend` —
/// `/WeightVector` and `/Blend` in the clear-text portion (masters). The result — the program and
/// the lengths Length1–3.
fn type1_font(blend: bool) -> (Vec<u8>, [usize; 3]) {
    use Cs::{N, Op};
    let glyphs: [(&str, Vec<u8>); 3] = [
        (
            ".notdef",
            charstring(&[N(0), N(600), Op(HSBW), Op(ENDCHAR)]),
        ),
        (
            "bullet",
            charstring(&[
                N(0),
                N(600),
                Op(HSBW),
                N(150),
                N(250),
                Op(RMOVETO),
                N(300),
                N(0),
                Op(RLINETO),
                N(0),
                N(300),
                Op(RLINETO),
                N(-300),
                N(0),
                Op(RLINETO),
                Op(CLOSEPATH),
                Op(ENDCHAR),
            ]),
        ),
        (
            "A",
            charstring(&[
                N(0),
                N(600),
                Op(HSBW),
                N(100),
                N(0),
                Op(RMOVETO),
                N(400),
                N(0),
                Op(RLINETO),
                N(-200),
                N(650),
                Op(RLINETO),
                Op(CLOSEPATH),
                Op(ENDCHAR),
            ]),
        ),
    ];
    let extra = if blend {
        "/WeightVector [0.5 0.5] def\n/Blend 1 dict dup begin /FontBBox {{0 0 1000 1000} \
         {0 0 1000 1000}} def end readonly def\n"
    } else {
        ""
    };
    let clear = format!(
        "%!PS-AdobeFont-1.0: PdfeStep0 001.000\n12 dict begin\n/FontName /PdfeStep0 def\n\
         /Encoding StandardEncoding def\n/PaintType 0 def\n/FontType 1 def\n\
         /FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/FontBBox {{0 0 1000 1000}} readonly def\n\
         {extra}currentdict end\ncurrentfile eexec\n"
    )
    .into_bytes();
    let mut private = format!(
        "dup /Private 8 dict dup begin\n/RD{{string currentfile exch readstring pop}}executeonly def\n\
         /ND{{noaccess def}}executeonly def\n/NP{{noaccess put}}executeonly def\n/BlueValues [] def\n\
         /MinFeature {{16 16}} def\n/password 5839 def\n/lenIV 4 def\n/Subrs 0 array ND\n\
         2 index /CharStrings {} dict dup begin\n",
        glyphs.len()
    )
    .into_bytes();
    for (name, cs) in &glyphs {
        let mut plain = vec![0u8; 4];
        plain.extend_from_slice(cs);
        let enc = encrypt(&plain, 4330);
        private.extend_from_slice(format!("/{name} {} RD ", enc.len()).as_bytes());
        private.extend_from_slice(&enc);
        private.extend_from_slice(b" ND\n");
    }
    private.extend_from_slice(
        b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\n\
          mark currentfile closefile\n",
    );
    let mut plain = vec![0u8; 4];
    plain.extend_from_slice(&private);
    let body = encrypt(&plain, 55665);
    let mut tail = Vec::new();
    for _ in 0..8 {
        tail.extend_from_slice(&[b'0'; 64]);
        tail.push(b'\n');
    }
    tail.extend_from_slice(b"cleartomark\n");
    let lengths = [clear.len(), body.len(), tail.len()];
    let mut out = clear;
    out.extend_from_slice(&body);
    out.extend_from_slice(&tail);
    (out, lengths)
}

fn cff_index(items: &[Vec<u8>]) -> Vec<u8> {
    if items.is_empty() {
        return vec![0, 0];
    }
    let mut offs = vec![1u32];
    for it in items {
        offs.push(offs.last().unwrap() + it.len() as u32);
    }
    let size = if *offs.last().unwrap() < 0x100 { 1 } else { 4 };
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    out.push(size as u8);
    for o in offs {
        out.extend_from_slice(&o.to_be_bytes()[4 - size..]);
    }
    for it in items {
        out.extend_from_slice(it);
    }
    out
}

fn int5(v: usize) -> Vec<u8> {
    let mut out = vec![29];
    out.extend_from_slice(&(v as i32).to_be_bytes());
    out
}

/// A bare CFF (Type1C): `.notdef`, `bullet` (SID 116), `A` (SID 34); with `masters` — the operator
/// Top DICT (12, 24) MultipleMaster.
fn cff_font(masters: bool) -> Vec<u8> {
    use Cs::{N, Op};
    let glyphs = vec![
        charstring(&[Op(ENDCHAR)]),
        charstring(&[
            N(150),
            N(250),
            Op(RMOVETO),
            N(300),
            N(0),
            N(0),
            N(300),
            N(-300),
            N(0),
            Op(RLINETO),
            Op(ENDCHAR),
        ]),
        charstring(&[
            N(100),
            N(0),
            Op(RMOVETO),
            N(400),
            N(0),
            N(-200),
            N(650),
            Op(RLINETO),
            Op(ENDCHAR),
        ]),
    ];
    let name = cff_index(&[b"PdfeStep0".to_vec()]);
    let strings = cff_index(&[]);
    let gsubrs = cff_index(&[]);
    let charset = [0u8, 0, 116, 0, 34];
    let chars = cff_index(&glyphs);
    let private = [139u8, 20];
    let top = |cs_at: usize, ch_at: usize, pr_at: usize| {
        let mut t = Vec::new();
        if masters {
            t.extend_from_slice(&[141, 140, 139, 139, 12, 24]);
        }
        t.extend(int5(cs_at));
        t.push(15);
        t.extend(int5(ch_at));
        t.push(17);
        t.extend(int5(private.len()));
        t.extend(int5(pr_at));
        t.push(18);
        t
    };
    let probe = cff_index(&[top(0, 0, 0)]);
    let at_charset = 4 + name.len() + probe.len() + strings.len() + gsubrs.len();
    let at_chars = at_charset + charset.len();
    let at_private = at_chars + chars.len();
    let mut out = vec![1, 0, 4, 4];
    out.extend(name);
    out.extend(cff_index(&[top(at_charset, at_chars, at_private)]));
    out.extend(strings);
    out.extend(gsubrs);
    out.extend_from_slice(&charset);
    out.extend(chars);
    out.extend_from_slice(&private);
    out
}

fn liberation() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf"
    );
    std::fs::read(path).expect("Liberation Sans")
}

/// Liberation Sans with one cmap subtable (3,1): symbolic without (3,0).
fn tt_only31(data: &[u8]) -> Vec<u8> {
    let be16 = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]) as usize;
    let be32 = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let n = be16(4);
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..n)
        .map(|i| {
            let e = 12 + 16 * i;
            let tag: [u8; 4] = data[e..e + 4].try_into().unwrap();
            let (off, len) = (be32(e + 8), be32(e + 12));
            (tag, data[off..off + len].to_vec())
        })
        .collect();
    for (tag, table) in tables.iter_mut() {
        if tag != b"cmap" {
            continue;
        }
        let t = table.clone();
        let count = u16::from_be_bytes([t[2], t[3]]) as usize;
        let sub = (0..count)
            .find_map(|i| {
                let r = 4 + 8 * i;
                let (p, e) = (
                    u16::from_be_bytes([t[r], t[r + 1]]),
                    u16::from_be_bytes([t[r + 2], t[r + 3]]),
                );
                let o = u32::from_be_bytes(t[r + 4..r + 8].try_into().unwrap()) as usize;
                let len = u16::from_be_bytes([t[o + 2], t[o + 3]]) as usize;
                ((p, e) == (3, 1)).then(|| t[o..o + len].to_vec())
            })
            .expect("(3,1)");
        let mut cmap = vec![0, 0, 0, 1, 0, 3, 0, 1, 0, 0, 0, 12];
        cmap.extend(sub);
        *table = cmap;
    }
    tables.sort_by_key(|(tag, _)| *tag);
    let mut out = data[..4].to_vec();
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&data[6..12]);
    let mut at = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (tag, t) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&((at + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        body.extend_from_slice(t);
        body.resize(body.len().div_ceil(4) * 4, 0);
    }
    at += body.len();
    let _ = at;
    out.extend(body);
    out
}

fn descriptor(d: &mut Doc, key: &str, program: &[u8], extra: &str, flags: u32) -> usize {
    let f = d.add(stream(extra, program));
    d.add(format!(
        "<< /Type /FontDescriptor /FontName /PdfeStep0 /Flags {flags} /FontBBox [0 0 1000 1000] \
         /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 700 /StemV 80 /{key} {f} 0 R >>"
    ))
}

fn widths() -> String {
    format!(
        "/FirstChar 0 /LastChar 255 /Widths [{}]",
        "600 ".repeat(256)
    )
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Type1,
    Cff,
    TrueType,
    TrueTypeSymbolic,
    Type3,
    Standard,
}

fn font(d: &mut Doc, kind: Kind, enc: &str) -> usize {
    let e = if enc.is_empty() {
        String::new()
    } else {
        format!(" /Encoding {enc}")
    };
    let w = widths();
    match kind {
        Kind::Type1 => {
            let (prog, [l1, l2, l3]) = type1_font(false);
            let fd = descriptor(
                d,
                "FontFile",
                &prog,
                &format!("/Length1 {l1} /Length2 {l2} /Length3 {l3}"),
                32,
            );
            d.add(format!("<< /Type /Font /Subtype /Type1 /BaseFont /PdfeStep0 {w} /FontDescriptor {fd} 0 R{e} >>"))
        }
        Kind::Cff => {
            let fd = descriptor(d, "FontFile3", &cff_font(false), "/Subtype /Type1C", 32);
            d.add(format!("<< /Type /Font /Subtype /Type1 /BaseFont /PdfeStep0 {w} /FontDescriptor {fd} 0 R{e} >>"))
        }
        Kind::TrueType | Kind::TrueTypeSymbolic => {
            let mut data = liberation();
            let mut flags = 32;
            if let Kind::TrueTypeSymbolic = kind {
                data = tt_only31(&data);
                flags = 4;
            }
            let fd = descriptor(
                d,
                "FontFile2",
                &data,
                &format!("/Length1 {}", data.len()),
                flags,
            );
            d.add(format!("<< /Type /Font /Subtype /TrueType /BaseFont /PdfeStep0 {w} /FontDescriptor {fd} 0 R{e} >>"))
        }
        Kind::Type3 => {
            let bullet = d.add(stream("", b"600 0 0 0 1000 1000 d1 150 250 300 300 re f"));
            let a = d.add(stream(
                "",
                b"600 0 0 0 1000 1000 d1 100 0 m 500 0 l 300 650 l h f",
            ));
            d.add(format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
                 /CharProcs << /bullet {bullet} 0 R /A {a} 0 R >> {w}{e} >>"
            ))
        }
        Kind::Standard => d.add(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica{e} >>"
        )),
    }
}

// ---------------------------------------------------------------- R2: WinAnsi

const ENC_BASE: &str = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding >>";
const ENC_DIFF: &str = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [65 /A] >>";
const ENC_D127: &str = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [127 /A] >>";

fn text_page(kind: Kind, enc: &str, code: u8) -> Vec<u8> {
    let mut d = Doc::default();
    let f = font(&mut d, kind, enc);
    let content = format!("BT /F1 40 Tf 20 20 Td <{code:02x}> Tj ET");
    d.finish(
        content.as_bytes(),
        &format!("/Font << /F1 {f} 0 R >>"),
        (100, 80),
        "",
        "",
    )
}

/// The `/Encoding` variants of the font kind: the label and the value.
type Encodings = &'static [(&'static str, &'static str)];

fn winansi() -> Vec<Case> {
    let mut out = Vec::new();
    let kinds: [(Kind, &str, Encodings); 6] = [
        (Kind::Type1, "t1", &[("base", ENC_BASE), ("diff", ENC_DIFF)]),
        (Kind::Cff, "cff", &[("base", ENC_BASE), ("diff", ENC_DIFF)]),
        (
            Kind::TrueType,
            "ttn",
            &[
                ("name", "/WinAnsiEncoding"),
                ("diff", ENC_DIFF),
                ("none", ""),
            ],
        ),
        (
            Kind::TrueTypeSymbolic,
            "tts",
            &[("name", "/WinAnsiEncoding"), ("diff", ENC_DIFF)],
        ),
        (Kind::Type3, "t3", &[("base", ENC_BASE), ("diff", ENC_DIFF)]),
        (
            Kind::Standard,
            "std",
            &[("base", ENC_BASE), ("diff", ENC_DIFF)],
        ),
    ];
    for (kind, label, encs) in kinds {
        for (elabel, enc) in encs {
            for code in [127u8, 129, 141, 143, 144, 157] {
                out.push(case(
                    format!("wa-{label}-{elabel}-{code}"),
                    text_page(kind, enc, code),
                ));
            }
        }
        out.push(case(
            format!("wa-{label}-d127"),
            text_page(kind, ENC_D127, 127),
        ));
    }
    out
}

// ---------------------------------------------------------------- R3: stroke in a `d1` glyph

#[derive(Clone, Copy)]
struct D1<'a> {
    shape: &'a str,
    colors: &'a str,
    tr: u8,
    size: u32,
    gs: &'a str,
    compose: bool,
    bg: bool,
    media: u32,
}

const D1_BASE: D1<'static> = D1 {
    shape: "40 w 200 200 600 600 re S",
    colors: "1 0 0 0 k 0 1 0 0 K",
    tr: 0,
    size: 50,
    gs: "",
    compose: false,
    bg: false,
    media: 100,
};

fn d1_page(p: D1<'_>) -> Vec<u8> {
    let mut d = Doc::default();
    let glyph = d.add(stream(
        "",
        format!("1000 0 0 0 1000 1000 d1 {}", p.shape).as_bytes(),
    ));
    let f = d.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
         /CharProcs << /a {glyph} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
         /FirstChar 97 /LastChar 97 /Widths [1000] >>"
    ));
    let res = format!(
        "/Font << /F3 {f} 0 R >> /ExtGState << /G1 << {} >>{} >>",
        p.gs,
        // Transparency in the resources turns the compositor on in both gs and the engine: only for
        // `compose`.
        if p.compose { " /G9 << /ca 0.5 >>" } else { "" }
    );
    let mut c = String::new();
    if p.bg {
        c += &format!("0 1 0 0 k 0 0 {0} {0} re f ", p.media);
    }
    if p.compose {
        c += "q /G9 gs 0 0 0 1 k 0 0 3 3 re f Q ";
    }
    c += &format!(
        "/G1 gs {} BT /F3 {} Tf {} Tr 10 10 Td (a) Tj ET",
        p.colors, p.size, p.tr
    );
    d.finish(c.as_bytes(), &res, (p.media, p.media), "", "")
}

fn d1() -> Vec<Case> {
    let mut out = Vec::new();
    let shapes = [
        ("S", "40 w 200 200 600 600 re S"),
        ("fS", "100 100 300 300 re f 40 w 500 500 400 400 re S"),
        ("B", "40 w 200 200 600 600 re B"),
    ];
    for (label, shape) in shapes {
        for compose in [false, true] {
            for tr in 0..4 {
                let c = if compose { "c" } else { "n" };
                let one = case(
                    format!("d1-{label}-{c}-tr{tr}"),
                    d1_page(D1 {
                        shape,
                        tr,
                        compose,
                        ..D1_BASE
                    }),
                );
                out.push(if tr == 3 {
                    one
                } else {
                    one.match_counted(STROKE_SA)
                });
            }
        }
    }
    for compose in [false, true] {
        for (op, big_op) in [("true", "false"), ("false", "true")] {
            let c = if compose { "c" } else { "n" };
            let gs = format!("/OPM 1 /op {op} /OP {big_op}");
            out.push(case(
                format!("d1-op-{c}-{op}-{big_op}"),
                d1_page(D1 {
                    colors: "1 0 0 0 k 1 0 0 0 K",
                    gs: &gs,
                    compose,
                    bg: true,
                    ..D1_BASE
                }),
            ));
        }
        for shape in ["40 w 200 200 600 600 re S", "40 w 200 200 600 600 re B"] {
            let c = if compose { "c" } else { "n" };
            let s = if shape.ends_with('S') { "S" } else { "B" };
            // Over the glyph cache gs strokes in the stroking colour; the twin has it equal to the
            // nonstroking one.
            let page = D1 {
                shape,
                size: 600,
                compose,
                media: 700,
                ..D1_BASE
            };
            let twin = D1 {
                colors: "1 0 0 0 k 1 0 0 0 K",
                ..page
            };
            out.push(
                case(format!("d1-big-{s}-{c}"), d1_page(page))
                    .standard_as(D1_STROKE, d1_page(twin)),
            );
        }
    }
    for (ca, big_ca) in [("0.5", "1"), ("1", "0.5")] {
        let gs = format!("/ca {ca} /CA {big_ca}");
        out.push(case(
            format!("d1-alpha-{ca}-{big_ca}"),
            d1_page(D1 {
                colors: "1 0 0 0 k 1 0 0 0 K",
                gs: &gs,
                ..D1_BASE
            }),
        ));
    }
    //
    out.into_iter()
        .map(|c| {
            if c.name.ends_with("tr3") || c.counted.is_some() || c.twin.is_some() {
                c
            } else {
                c.match_counted(STROKE_SA)
            }
        })
        .collect()
}

// ---------------------------------------------------------------- R4: MMType1

fn mm_page(subtype: &str, cff: bool, masters: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let fd = if cff {
        descriptor(
            &mut d,
            "FontFile3",
            &cff_font(masters),
            "/Subtype /Type1C",
            32,
        )
    } else {
        let (prog, [l1, l2, l3]) = type1_font(masters);
        descriptor(
            &mut d,
            "FontFile",
            &prog,
            &format!("/Length1 {l1} /Length2 {l2} /Length3 {l3}"),
            32,
        )
    };
    let f = d.add(format!(
        "<< /Type /Font /Subtype /{subtype} /BaseFont /PdfeStep0 {} /FontDescriptor {fd} 0 R \
         /Encoding /WinAnsiEncoding >>",
        widths()
    ));
    d.finish(
        b"BT /F1 40 Tf 10 20 Td <9541> Tj ET",
        &format!("/Font << /F1 {f} 0 R >>"),
        (120, 80),
        "",
        "",
    )
}

fn mmtype1() -> Vec<Case> {
    vec![
        case("mm-cff", mm_page("MMType1", true, false)),
        case("mm-t1", mm_page("MMType1", false, false)),
        // CFF (12, 24) is read as the program without the operator, with a `pdf.gs_reading` note;
        // `/WeightVector` with `/Blend` reads as the font without a program (its `pdf.gs_repair`
        // goes to `Rendered::repairs`).
        //
        case("mm-cff-masters", mm_page("MMType1", true, true)).warns("pdf.gs_reading"),
        case("mm-t1-masters", mm_page("MMType1", false, true)).complaint(),
    ]
}

// ---------------------------------------------------------------- R5: Widget

fn widget_page(annots: &[String], fields: &str, extra: &[String]) -> Vec<u8> {
    let mut d = Doc::default();
    for body in extra {
        d.add(body.as_bytes());
    }
    let refs: Vec<String> = annots
        .iter()
        .map(|a| format!("{} 0 R", d.add(a.as_bytes())))
        .collect();
    let refs = refs.join(" ");
    let fields = if fields.is_empty() {
        refs.as_str()
    } else {
        fields
    };
    d.finish(
        b"0 0 1 0 k 10 10 30 30 re f",
        "",
        (200, 100),
        &format!("/Annots [{refs}]"),
        &format!("/AcroForm << /Fields [{fields}] /SigFlags 3 >>"),
    )
}

fn widgets() -> Vec<Case> {
    let mut out = Vec::new();
    let r = "/Rect [60 20 160 70]";
    for ft in ["Sig", "Btn"] {
        let f = ft.to_lowercase();
        for (label, mk) in [("nomk", ""), ("mkempty", "/MK << >>")] {
            out.push(case(
                format!("w-{f}-{label}"),
                widget_page(
                    &[format!(
                        "<< /Type /Annot /Subtype /Widget /FT /{ft} /T (x) /F 4 {r} {mk} >>"
                    )],
                    "",
                    &[],
                ),
            ));
            out.push(case(
                format!("w-{f}-{label}-zero"),
                widget_page(
                    &[format!("<< /Type /Annot /Subtype /Widget /FT /{ft} /T (x) /F 132 /Rect [-10 -10 -10 -10] {mk} >>")],
                    "",
                    &[],
                ),
            ));
        }
        out.push(case(
            format!("w-{f}-parent"),
            widget_page(
                &[format!(
                    "<< /Type /Annot /Subtype /Widget /FT /{ft} /Parent 1 0 R /F 4 {r} /MK << >> >>"
                )],
                "1 0 R",
                &[format!("<< /T (p) /FT /{ft} /Kids [2 0 R] >>")],
            ),
        ));
        // The `/MK` border, drawn as gs draws it; the stroke of `/BC` on whole points gives
        // the pixels of gs at 72 ppi with the stroke note.
        for (label, mk) in [
            ("bg", "/MK << /BG [1 0 0] >>"),
            ("bc", "/MK << /BC [0 0 1] >>"),
        ] {
            let one = case(
                format!("w-{f}-{label}"),
                widget_page(
                    &[format!(
                        "<< /Type /Annot /Subtype /Widget /FT /{ft} /T (x) /F 4 {r} {mk} >>"
                    )],
                    "",
                    &[],
                ),
            );
            out.push(if label == "bc" {
                one.match_counted(STROKE_SA)
            } else {
                one
            });
        }
    }
    out.push(case(
        "w-btn-v",
        widget_page(
            &[format!(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /T (x) /V /Yes /AS /Yes /F 4 {r} >>"
            )],
            "",
            &[],
        ),
    ));
    out.push(case(
        "w-sig-v",
        widget_page(
            &[format!(
                "<< /Type /Annot /Subtype /Widget /FT /Sig /T (x) /V << /Type /Sig /Filter /Adobe.PPKLite \
                 /Contents <00> >> /F 4 {r} >>"
            )],
            "",
            &[],
        ),
    ));
    out.push(case(
        "w-btn-parent-v",
        widget_page(
            &[format!(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /Parent 1 0 R /AS /Yes /F 4 {r} >>"
            )],
            "1 0 R",
            &["<< /T (p) /FT /Btn /V /Yes /Kids [2 0 R] >>".to_string()],
        ),
    ));
    out
}

// ---------------------------------------------------------------- R6: xref

const XREF_BODY: [&str; 4] = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 REF R >>",
    "<< /Length 26 >>\nstream\n0 0 1 0 k 10 10 50 50 re f\nendstream",
];

/// A classic table: the generation of object 0, free object 5, object 4 — the generations of the
/// entry, the reference and the header.
pub fn xref_classic(gen0: u32, free5: Option<u32>, occupied: (u32, u32, u32)) -> Vec<u8> {
    let (eg, rg, hg) = occupied;
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, body) in XREF_BODY.iter().enumerate() {
        offs.push(out.len());
        let generation = if i == 3 { hg } else { 0 };
        out.extend_from_slice(
            format!(
                "{} {generation} obj\n{}\nendobj\n",
                i + 1,
                body.replace("REF", &rg.to_string())
            )
            .as_bytes(),
        );
    }
    let x = out.len();
    let size = if free5.is_some() { 6 } else { 5 };
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 {gen0:05} f \n").as_bytes());
    for (i, o) in offs.iter().enumerate() {
        let generation = if i == 3 { eg } else { 0 };
        out.extend_from_slice(format!("{o:010} {generation:05} n \n").as_bytes());
    }
    if let Some(g) = free5 {
        out.extend_from_slice(format!("0000000000 {g:05} f \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n").as_bytes(),
    );
    out
}

/// An xref stream (`/W [1 4 width]`): the generation of object 0, free object 5.
pub fn xref_stream(gen0: u64, free5: Option<u64>, width: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, body) in XREF_BODY.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(
            format!("{} 0 obj\n{}\nendobj\n", i + 1, body.replace("REF", "0")).as_bytes(),
        );
    }
    let n = if free5.is_some() { 6 } else { 5 };
    let mut rows: Vec<(u8, u64, u64)> = vec![(0, 0, gen0)];
    rows.extend(offs.iter().map(|&o| (1, o as u64, 0)));
    if let Some(g) = free5 {
        rows.push((0, 0, g));
    }
    let x = out.len();
    rows.push((1, x as u64, 0));
    let mut data = Vec::new();
    for (t, f2, g) in rows {
        data.push(t);
        data.extend_from_slice(&(f2 as u32).to_be_bytes());
        data.extend_from_slice(&g.to_be_bytes()[8 - width..]);
    }
    out.extend_from_slice(
        format!(
            "{n} 0 obj\n<< /Type /XRef /Size {} /W [1 4 {width}] /Root 1 0 R /Length {} >>\nstream\n",
            n + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{x}\n%%EOF\n").as_bytes());
    out
}

fn xref() -> Vec<Case> {
    // The open warnings (`pdf.xref_free0`, `pdf.xref_free_gen`) belong to the document, not to the
    // page render: they are checked by the `ifpdf-cos` tests (`xref/tests.rs`).
    vec![
        case("x-c0-65536", xref_classic(65536, None, (0, 0, 0))),
        case("x-c0-99999", xref_classic(99999, None, (0, 0, 0))),
        case("x-s0-65536", xref_stream(65536, None, 3)),
        case("x-s0-99999", xref_stream(99999, None, 3)),
        case("x-c5-65536", xref_classic(65535, Some(65536), (0, 0, 0))),
        case("x-s5-65536-w3", xref_stream(65535, Some(65536), 3)),
        case(
            "x-s5-4294967296-w5",
            xref_stream(65535, Some(4_294_967_296), 5),
        ),
        case(
            "x-occ-65536-65536-65536",
            xref_classic(65535, None, (65536, 65536, 65536)),
        )
        .expect(Expect::Error),
        case(
            "x-occ-65536-65536-0",
            xref_classic(65535, None, (65536, 65536, 0)),
        )
        .expect(Expect::Error),
        case("x-occ-0-0-65536", xref_classic(65535, None, (0, 0, 65536))).expect(Expect::Error),
    ]
}

// ---------------------------------------------------------------- R10: `/DefaultRGB`

/// The colour `1 0.5 0.25`: for a DeviceN of 3 colourants — the colourant sums 4 : 2 : 1 (Sh0.6).
const DR_C: &str = "1 0.5 0.25";
const DR_RECT: &str = " 10 10 50 50 re f";
const SRGB_ICC: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const WIDE_ICC: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
/// `colr` 18 of 2 × 1 without `/ColorSpace`, and its pixels by IEC 61966-2-1 Amd 1 Annex F
/// (`image_kinds` `jpx_sycc_is_drawn_by_annex_f`).
const JPX18: &[u8] = include_bytes!("fixtures/jpx_sycc_2x1.jp2");
const JPX18_RGB: &[u8] = &[255, 37, 128, 218, 104, 15];
/// The `pdf.by_standard` entry of `/DefaultRGB`.
const DR_CLAUSE: &str = "§8.6.5.6";
/// The colourants of the default spaces: page, form, glyph, annotation appearance (Sh0.6).
const PG: [&str; 3] = ["PA", "PB", "PC"];
const FM: [&str; 3] = ["FA", "FB", "FC"];
const GL: [&str; 3] = ["GA", "GB", "GC"];
const AN: [&str; 3] = ["AA", "AB", "AC"];

/// A type 4 function: `n_in` inputs → `n_out` zeros.
fn fn_zero(d: &mut Doc, n_in: usize, n_out: usize) -> usize {
    let dict = format!(
        "/FunctionType 4 /Domain [{}] /Range [{}]",
        "0 1 ".repeat(n_in),
        "0 1 ".repeat(n_out)
    );
    let prog = format!("{{{}{}}}", "pop ".repeat(n_in), "0 ".repeat(n_out));
    d.add(stream(&dict, prog.as_bytes()))
}

/// A DeviceN on the colourants `names` with the alternate `alt` and a zero function.
fn dr_dn(d: &mut Doc, names: &[&str], alt: &str) -> String {
    let n_out = if alt == "/DeviceRGB" { 3 } else { 4 };
    let f = fn_zero(d, names.len(), n_out);
    let names: Vec<String> = names.iter().map(|n| format!("/{n}")).collect();
    format!("[/DeviceN [{}] {alt} {f} 0 R]", names.join(" "))
}

fn dr_icc(d: &mut Doc, data: &[u8], n: u32, extra: &str) -> String {
    format!(
        "[/ICCBased {} 0 R]",
        d.add(stream(&format!("/N {n} {extra}"), data))
    )
}

/// CalRGB: the columns of the sRGB D65 matrix in the order `perm` (0 — red, 1 — green, 2 — blue),
/// gamma `gamma`.
fn dr_cal(perm: [usize; 3], gamma: &str) -> String {
    let cols = [
        "0.4124 0.2126 0.0193",
        "0.3576 0.7152 0.1192",
        "0.1805 0.0722 0.9505",
    ];
    format!(
        "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [{gamma} {gamma} {gamma}] /Matrix [{} {} \
         {}] >>]",
        cols[perm[0]], cols[perm[1]], cols[perm[2]]
    )
}

/// The kind of `/DefaultRGB` (the recipe's ICCBased and another, CalRGB, a DeviceN of 3
/// colourants with the alternate DeviceCMYK and DeviceRGB, `/DeviceRGB`).
#[derive(Clone, Copy)]
enum Dflt {
    DnCmyk,
    DnRgb,
    IccSrgb,
    IccWide,
    Cal,
    Dev,
}

fn dr_space(d: &mut Doc, kind: Dflt, inks: [&str; 3]) -> String {
    match kind {
        Dflt::DnCmyk => dr_dn(d, &inks, "/DeviceCMYK"),
        Dflt::DnRgb => dr_dn(d, &inks, "/DeviceRGB"),
        Dflt::IccSrgb => dr_icc(d, SRGB_ICC, 3, ""),
        Dflt::IccWide => dr_icc(d, WIDE_ICC, 3, ""),
        // Red ↔ green.
        Dflt::Cal => dr_cal([1, 0, 2], "2.2"),
        Dflt::Dev => "/DeviceRGB".into(),
    }
}

/// The resources `res` and `/ColorSpace << cs >>` (merging with a ready `/ColorSpace` dictionary).
fn with_cs(res: &str, cs: &str) -> String {
    if res.contains("/ColorSpace << ") {
        res.replacen("/ColorSpace << ", &format!("/ColorSpace << {cs} "), 1)
    } else {
        format!("{res} /ColorSpace << {cs} >>")
    }
}

fn dr_form(d: &mut Doc, content: &[u8], res: Option<&str>, extra: &str) -> usize {
    let r = res.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 200 100] {r} {extra}"),
        content,
    ))
}

fn dr_shading(space: &str) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 200 0] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [{DR_C}] /C1 [{DR_C}] /N 1 >> >>"
    )
}

/// A 1×1 image `FF 80 40` in the space `space`; `extra` — the dictionary keys.
fn dr_image(d: &mut Doc, space: &str, extra: &str) -> usize {
    d.add(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
             {space} {extra}"
        ),
        b"\xff\x80\x40",
    ))
}

/// The places of the R10 table.
#[derive(Clone, Copy)]
enum Place {
    Rg,
    Stroke,
    Cs,
    Text,
    Inline,
    InlineDev,
    Image,
    Sh,
    Pattern,
    Indexed,
    Jpx18,
}

impl Place {
    const ALL: [Place; 11] = [
        Place::Rg,
        Place::Stroke,
        Place::Cs,
        Place::Text,
        Place::Inline,
        Place::InlineDev,
        Place::Image,
        Place::Sh,
        Place::Pattern,
        Place::Indexed,
        Place::Jpx18,
    ];

    fn name(self) -> &'static str {
        match self {
            Place::Rg => "rg",
            Place::Stroke => "stroke",
            Place::Cs => "cs",
            Place::Text => "text",
            Place::Inline => "inline",
            Place::InlineDev => "inline-dev",
            Place::Image => "image",
            Place::Sh => "sh",
            Place::Pattern => "pattern",
            Place::Indexed => "indexed",
            Place::Jpx18 => "jpx18",
        }
    }
}

/// The content and resources of the place `place` (without `/DefaultRGB`).
fn dr_place(d: &mut Doc, place: Place) -> (Vec<u8>, String) {
    match place {
        Place::Rg => (format!("{DR_C} rg{DR_RECT}").into_bytes(), String::new()),
        Place::Cs => (
            format!("/DeviceRGB cs {DR_C} sc{DR_RECT}").into_bytes(),
            String::new(),
        ),
        // An explicit `/SA false`: at 72 ppi gs otherwise adjusts the stroke itself.
        Place::Stroke => (
            format!("/SA0 gs {DR_C} RG 8 w 10 10 50 50 re S").into_bytes(),
            "/ExtGState << /SA0 << /SA false >> >>".into(),
        ),
        Place::Text => (
            format!("{DR_C} rg BT /Helvetica 40 Tf 10 20 Td (HH) Tj ET").into_bytes(),
            "/Font << /Helvetica << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        ),
        Place::Inline | Place::InlineDev => {
            let cs = if matches!(place, Place::Inline) {
                "/RGB"
            } else {
                "/DeviceRGB"
            };
            let mut content =
                format!("q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS {cs} ID ").into_bytes();
            content.extend_from_slice(b"\xff\x80\x40 EI Q");
            (content, String::new())
        }
        Place::Image => {
            let im = dr_image(d, "/DeviceRGB", "");
            (
                b"q 50 0 0 50 10 10 cm /Im1 Do Q".to_vec(),
                format!("/XObject << /Im1 {im} 0 R >>"),
            )
        }
        Place::Sh => (
            b"q 10 10 50 50 re W n /Sh1 sh Q".to_vec(),
            format!("/Shading << /Sh1 {} >>", dr_shading("/DeviceRGB")),
        ),
        Place::Pattern => (
            format!("/Pattern cs /P1 scn{DR_RECT}").into_bytes(),
            format!(
                "/Pattern << /P1 << /PatternType 2 /Shading {} >> >>",
                dr_shading("/DeviceRGB")
            ),
        ),
        Place::Indexed => (
            format!("/CSI cs 0 sc{DR_RECT}").into_bytes(),
            "/ColorSpace << /CSI [/Indexed /DeviceRGB 0 <ff8040>] >>".into(),
        ),
        Place::Jpx18 => {
            let im = d.add(stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /Filter /JPXDecode",
                JPX18,
            ));
            (
                b"q 50 0 0 50 10 10 cm /Im1 Do Q".to_vec(),
                format!("/XObject << /Im1 {im} 0 R >>"),
            )
        }
    }
}

/// A 100×100 page: the place `place`, the page `/DefaultRGB` — `kind` (or none).
fn dr_page(place: Place, kind: Option<Dflt>) -> Vec<u8> {
    let mut d = Doc::default();
    let (content, mut res) = dr_place(&mut d, place);
    if let Some(kind) = kind {
        let s = dr_space(&mut d, kind, PG);
        res = with_cs(&res, &format!("/DefaultRGB {s}"));
    }
    d.finish(&content, &res, (100, 100), "", "")
}

/// The twin of `dr-page-jpx18`: its pixels in sRGB (`/ICCBased`), the page's colourants registered
/// ([`Dfl::Registered`]).
fn dr_jpx18_twin() -> Vec<u8> {
    let mut d = Doc::default();
    let srgb = dr_space(&mut d, Dflt::IccSrgb, PG);
    let im = d.add(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {srgb}"
        ),
        JPX18_RGB,
    ));
    let res = format!("/XObject << /Im1 {im} 0 R >>");
    let (res, prefix) = dr_dfl(&mut d, &res, Dfl::Registered, PG, "PQ");
    let content = format!("{prefix}q 50 0 0 50 10 10 cm /Im1 Do Q");
    d.finish(content.as_bytes(), &res, (100, 100), "", "")
}

/// The `/DefaultRGB` of the page (and of the calling form) — DeviceN PA…PC (FA…FC for the form).
#[derive(Clone, Copy, PartialEq)]
enum Dfl {
    /// Present.
    On,
    /// Absent, while the same colourants are registered by `cs` with the same DeviceN under another
    /// name at the start of the stream: a twin by the standard, where the default space is not
    /// taken, and its colourants are registered by gs and the own render on entry (measurement
    /// Sh0.9).
    Registered,
}

/// The stream resources with a `/DefaultRGB` of the kind `dfl` (colourants `inks`, the name for
/// `Registered` — `name`) and the content prefix.
fn dr_dfl(d: &mut Doc, res: &str, dfl: Dfl, inks: [&str; 3], name: &str) -> (String, String) {
    match dfl {
        Dfl::On => {
            let s = dr_dn(d, &inks, "/DeviceCMYK");
            (with_cs(res, &format!("/DefaultRGB {s}")), String::new())
        }
        Dfl::Registered => {
            let s = dr_dn(d, &inks, "/DeviceCMYK");
            (
                with_cs(res, &format!("/{name} {s}")),
                format!("/{name} cs "),
            )
        }
    }
}

/// The form resources.
#[derive(Clone, Copy, PartialEq)]
enum FormRes {
    /// An own `/DefaultRGB` (FA…FC).
    Own,
    /// Own `/Resources` without `/DefaultRGB`.
    OwnNone,
    /// An own `/DefaultRGB /DeviceRGB`.
    OwnDev,
    /// An own broken `/DefaultRGB` (Lab).
    OwnLab,
    /// Without `/Resources`: the names are in the page resources.
    NoRes,
}

/// A page with a form `/Fx`: the place `place` in a form with the resources `fres`; the page
/// `/DefaultRGB` — `page`.
fn dr_form_page(place: Place, fres: FormRes, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let (inner, ires) = dr_place(&mut d, place);
    let mut pres = String::new();
    let fx = match fres {
        FormRes::NoRes => {
            pres = ires;
            dr_form(&mut d, &inner, None, "")
        }
        FormRes::Own => {
            let s = dr_dn(&mut d, &FM, "/DeviceCMYK");
            dr_form(
                &mut d,
                &inner,
                Some(&with_cs(&ires, &format!("/DefaultRGB {s}"))),
                "",
            )
        }
        FormRes::OwnDev => dr_form(
            &mut d,
            &inner,
            Some(&with_cs(&ires, "/DefaultRGB /DeviceRGB")),
            "",
        ),
        FormRes::OwnLab => dr_form(
            &mut d,
            &inner,
            Some(&with_cs(
                &ires,
                "/DefaultRGB [/Lab << /WhitePoint [0.9505 1 1.089] >>]",
            )),
            "",
        ),
        FormRes::OwnNone => dr_form(&mut d, &inner, Some(&format!("{ires} /ProcSet [/PDF]")), ""),
    };
    let (page_res, prefix) = dr_dfl(
        &mut d,
        &format!("{pres} /XObject << /Fx {fx} 0 R >>"),
        page,
        PG,
        "PQ",
    );
    d.finish(
        format!("{prefix}/Fx Do").as_bytes(),
        &page_res,
        (100, 100),
        "",
        "",
    )
}

/// Nested forms: F1 with its own `/DefaultRGB` FA…FC (`f1`), F2 with `rg` — without `/Resources` or
/// with its own without `/DefaultRGB`; the page — PA…PC (`page`).
fn dr_nested(f2_res: bool, f1: Dfl, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let content = format!("{DR_C} rg{DR_RECT}");
    let f2 = dr_form(
        &mut d,
        content.as_bytes(),
        f2_res.then_some("/ProcSet [/PDF]"),
        "",
    );
    let (f1_res, f1_prefix) = dr_dfl(
        &mut d,
        &format!("/XObject << /F2 {f2} 0 R >>"),
        f1,
        FM,
        "FQ",
    );
    let f1 = dr_form(
        &mut d,
        format!("{f1_prefix}/F2 Do").as_bytes(),
        Some(&f1_res),
        "",
    );
    let (page_res, prefix) = dr_dfl(
        &mut d,
        &format!("/XObject << /F1 {f1} 0 R >>"),
        page,
        PG,
        "PQ",
    );
    d.finish(
        format!("{prefix}/F1 Do").as_bytes(),
        &page_res,
        (100, 100),
        "",
        "",
    )
}

/// The twin `dr-nested-nores` by the standard: F2 with its own `/Resources` with the page's
/// `/DefaultRGB` (PA…PC); F1 and the page — as in `dr_nested(false, Dfl::On, Dfl::On)`.
///
fn dr_nested_page_twin() -> Vec<u8> {
    let mut d = Doc::default();
    let content = format!("{DR_C} rg{DR_RECT}");
    let (f2_res, _) = dr_dfl(&mut d, "/ProcSet [/PDF]", Dfl::On, PG, "PQ");
    let f2 = dr_form(&mut d, content.as_bytes(), Some(&f2_res), "");
    let (f1_res, _) = dr_dfl(
        &mut d,
        &format!("/XObject << /F2 {f2} 0 R >>"),
        Dfl::On,
        FM,
        "FQ",
    );
    let f1 = dr_form(&mut d, b"/F2 Do", Some(&f1_res), "");
    let (page_res, _) = dr_dfl(
        &mut d,
        &format!("/XObject << /F1 {f1} 0 R >>"),
        Dfl::On,
        PG,
        "PQ",
    );
    d.finish(b"/F1 Do", &page_res, (100, 100), "", "")
}

/// The Type 3 font resources.
#[derive(Clone, Copy, PartialEq)]
enum GlyphRes {
    /// An own `/DefaultRGB` (GA…GC).
    Own,
    /// Own `/Resources` without `/DefaultRGB`.
    OwnNone,
    /// Without `/Resources`.
    NoRes,
    /// A twin by the standard for `Own`: `/Y` = GA…GC in the font resources, the glyph — `/Y cs …
    /// scn`.
    TwinOwn,
    /// A twin by the standard for `NoRes` in a form: `/Y` = the page's DeviceN PA…PC in the font
    /// resources, the glyph — `/Y cs … scn`.
    TwinPage,
}

/// A Type 3 glyph (`d0`, the colour in the glyph): text on the page or in a form with its own
/// `/DefaultRGB` FA…FC (`in_form`); the page — PA…PC (`page`).
fn dr_glyph(gres: GlyphRes, in_form: bool, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let glyph = match gres {
        GlyphRes::TwinOwn | GlyphRes::TwinPage => {
            format!("1000 0 d0 /Y cs {DR_C} scn 0 0 1000 1000 re f")
        }
        _ => format!("1000 0 d0 {DR_C} rg 0 0 1000 1000 re f"),
    };
    let g = d.add(stream("", glyph.as_bytes()));
    let fres = match gres {
        GlyphRes::Own => format!(
            "/Resources << /ColorSpace << /DefaultRGB {} >> >>",
            dr_dn(&mut d, &GL, "/DeviceCMYK")
        ),
        GlyphRes::TwinOwn => format!(
            "/Resources << /ColorSpace << /Y {} >> >>",
            dr_dn(&mut d, &GL, "/DeviceCMYK")
        ),
        GlyphRes::TwinPage => format!(
            "/Resources << /ColorSpace << /Y {} >> >>",
            dr_dn(&mut d, &PG, "/DeviceCMYK")
        ),
        GlyphRes::OwnNone => "/Resources << /ProcSet [/PDF] >>".into(),
        GlyphRes::NoRes => String::new(),
    };
    let f = d.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 \
         0 0] /CharProcs << /a {g} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
         /FirstChar 97 /LastChar 97 /Widths [1000] {fres} >>"
    ));
    let text = b"BT /F3 50 Tf 10 10 Td (a) Tj ET";
    let page_res = if in_form {
        let s = dr_dn(&mut d, &FM, "/DeviceCMYK");
        let fx = dr_form(
            &mut d,
            text,
            Some(&format!(
                "/Font << /F3 {f} 0 R >> /ColorSpace << /DefaultRGB {s} >>"
            )),
            "",
        );
        format!("/XObject << /Fx {fx} 0 R >>")
    } else {
        format!("/Font << /F3 {f} 0 R >>")
    };
    let (page_res, prefix) = dr_dfl(&mut d, &page_res, page, PG, "PQ");
    let content: &[u8] = if in_form { b"/Fx Do" } else { text };
    let mut bytes = prefix.into_bytes();
    bytes.extend_from_slice(content);
    d.finish(&bytes, &page_res, (100, 100), "", "")
}

/// An annotation appearance `/Square` with `rg`: own resources with `/DefaultRGB` AA…AC
/// (`Some(true)`), own without it (`Some(false)`), without `/Resources` (`None`); the page — PA…PC
/// (`page`).
fn dr_annot(own: Option<bool>, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let ares = match own {
        Some(true) => format!(
            "/Resources << /ColorSpace << /DefaultRGB {} >> >>",
            dr_dn(&mut d, &AN, "/DeviceCMYK")
        ),
        Some(false) => "/Resources << /ProcSet [/PDF] >>".into(),
        None => String::new(),
    };
    let ap = d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 50 50] {ares}"),
        format!("{DR_C} rg 0 0 50 50 re f").as_bytes(),
    ));
    let an = d.add(format!(
        "<< /Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP << /N {ap} 0 R >> >>"
    ));
    let (res, prefix) = dr_dfl(&mut d, "", page, PG, "PQ");
    d.finish(
        prefix.as_bytes(),
        &res,
        (100, 100),
        &format!("/Annots [{an} 0 R]"),
        "",
    )
}

/// A DeviceN on the colourants `inks` with the alternate DeviceRGB and a component permutation
/// `prog` (a type 4 function): in a soft mask group the colourants are not registered, the
/// luminosity — by the alternate.
fn dr_dn_perm(d: &mut Doc, inks: [&str; 3], prog: &str) -> String {
    let f = d.add(stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        prog.as_bytes(),
    ));
    format!(
        "[/DeviceN [/{} /{} /{}] /DeviceRGB {f} 0 R]",
        inks[0], inks[1], inks[2]
    )
}

/// A soft mask (luminosity) with `1 0 0 rg` in the mask group `/CS /DeviceRGB`: the mask's own
/// resources with `/DefaultRGB` — DeviceN MA…MC, red → blue (`Some(true)`), own without
/// (`Some(false)`), without `/Resources` (`None`); the page — DeviceN PA…PC, red → green (`page`).
fn dr_smask(own: Option<bool>, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let mres = match own {
        Some(true) => Some(format!(
            "/ColorSpace << /DefaultRGB {} >>",
            dr_dn_perm(&mut d, ["MA", "MB", "MC"], "{3 -1 roll}")
        )),
        Some(false) => Some("/ProcSet [/PDF]".to_string()),
        None => None,
    };
    dr_smask_in(d, mres, b"1 0 0 rg 0 0 200 100 re f", page)
}

/// The twin of `dr-smask-nores`: the page's DeviceN PA…PC given in the mask group explicitly
/// (`/PQ cs 1 0 0 scn`), the page's colourants registered ([`Dfl::Registered`]).
fn dr_smask_explicit() -> Vec<u8> {
    let mut d = Doc::default();
    let mres = format!(
        "/ColorSpace << /PQ {} >>",
        dr_dn_perm(&mut d, PG, "{3 1 roll}")
    );
    dr_smask_in(
        d,
        Some(mres),
        b"/PQ cs 1 0 0 scn 0 0 200 100 re f",
        Dfl::Registered,
    )
}

/// [`dr_smask`] with the mask's resources `mres` and content `fill` given.
fn dr_smask_in(mut d: Doc, mres: Option<String>, fill: &[u8], page: Dfl) -> Vec<u8> {
    let mask = dr_form(
        &mut d,
        fill,
        mres.as_deref(),
        "/Group << /S /Transparency /CS /DeviceRGB >>",
    );
    let gs = format!("/ExtGState << /M << /SMask << /S /Luminosity /G {mask} 0 R >> >> >>");
    let (res, prefix) = match page {
        Dfl::On => (
            format!(
                "{gs} /ColorSpace << /DefaultRGB {} >>",
                dr_dn_perm(&mut d, PG, "{3 1 roll}")
            ),
            String::new(),
        ),
        Dfl::Registered => (
            format!(
                "{gs} /ColorSpace << /PQ {} >>",
                dr_dn_perm(&mut d, PG, "{3 1 roll}")
            ),
            "/PQ cs ".to_string(),
        ),
    };
    d.finish(
        format!("{prefix}/M gs 1 0 0 0 k 0 0 200 100 re f").as_bytes(),
        &res,
        (200, 100),
        "",
        "",
    )
}

/// Two objects with `ca` 0.5 (cyan and yellow DeviceCMYK): the blending goes in the values of the
/// group space.
const DR_GROUP_OBJ: &[u8] = b"/H gs 1 0 0 0 k 20 20 100 60 re f 0 0 1 0 k 60 40 100 50 re f";
const DR_GROUP_GS: &str = "/ExtGState << /H << /ca 0.5 >> >>";

/// The default space for the `/CS` of groups.
#[derive(Clone, Copy)]
enum GroupDflt {
    /// CalRGB: a CIE-based blending space by its profile (before, `group_space`).
    Cal,
    /// ICCBased WideGamutCompat.
    Icc,
    /// DeviceN PA…PC: not a blending space (§11.3.4).
    Dn,
}

fn dr_group_space(d: &mut Doc, kind: GroupDflt, gamma: &str) -> String {
    match kind {
        GroupDflt::Cal => dr_cal([0, 1, 2], gamma),
        GroupDflt::Icc => dr_icc(d, WIDE_ICC, 3, ""),
        GroupDflt::Dn => dr_dn(d, &PG, "/DeviceCMYK"),
    }
}

/// A CalRGB group space (`/DefaultRGB` [`dr_cal`] `[0, 1, 2]` replacing the group `/CS
/// /DeviceRGB`): allowed and drawn by its profile (ISO 32000-2 §11.6.6, Table 145, §8.6.5.6).
///
const GROUP_CAL: &str = "§11.6.6, Table 145";

/// The group `/CS` of the `dr-group-*` cases: `/DeviceRGB`, or (`twin`) an ICCBased stream holding
/// the engine's profile of the CalRGB `/DefaultRGB` that replaces it, gamma `gamma` (the twin of
/// [`GROUP_CAL`]).
fn dr_group_cs(d: &mut Doc, twin: bool, gamma: f32) -> String {
    if !twin {
        return "/DeviceRGB".into();
    }
    let profile = ifpdf_color::transform_api::cal_profile_bytes(
        [0.9505, 1.0, 1.089],
        [0.0; 3],
        &[gamma; 3],
        Some([
            0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
        ]),
    );
    dr_icc(d, &profile, 3, "")
}

/// The page group `/CS /DeviceRGB` (its twin by [`dr_group_cs`] with the page's γ 1 if `twin`);
/// the page `/DefaultRGB` — `kind` (CalRGB γ 1).
fn dr_group_page(kind: GroupDflt, twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let s = dr_group_space(&mut d, kind, "1");
    let cs = dr_group_cs(&mut d, twin, 1.0);
    d.finish(
        DR_GROUP_OBJ,
        &format!("{DR_GROUP_GS} /ColorSpace << /DefaultRGB {s} >>"),
        (200, 100),
        &format!("/Group << /S /Transparency /CS {cs} /I true >>"),
        "",
    )
}

/// The form group `/CS /DeviceRGB` (its twin by [`dr_group_cs`] with the caller's γ 3 if `twin`):
/// the form's own `/DefaultRGB` — CalRGB γ 1 (if `own`), the page's — `kind` (CalRGB γ 3).
fn dr_group_form(own: bool, kind: GroupDflt, twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let mut fres = DR_GROUP_GS.to_string();
    if own {
        fres = with_cs(&fres, &format!("/DefaultRGB {}", dr_cal([0, 1, 2], "1")));
    }
    let page = dr_group_space(&mut d, kind, "3");
    let cs = dr_group_cs(&mut d, twin, 3.0);
    let fx = dr_form(
        &mut d,
        DR_GROUP_OBJ,
        Some(&fres),
        &format!("/Group << /S /Transparency /CS {cs} /I true >>"),
    );
    d.finish(
        b"/Fx Do",
        &format!("/XObject << /Fx {fx} 0 R >> /ColorSpace << /DefaultRGB {page} >>"),
        (200, 100),
        "",
        "",
    )
}

/// The group `/CS /DeviceRGB` of a nested form F2 in F1 with its own `/DefaultRGB` γ 1; the page —
/// γ 3. With `twin`, the F2 group `/CS` by [`dr_group_cs`] with the caller's (F1) γ 1.
fn dr_group_nested(twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let cs = dr_group_cs(&mut d, twin, 1.0);
    let f2 = dr_form(
        &mut d,
        DR_GROUP_OBJ,
        Some(DR_GROUP_GS),
        &format!("/Group << /S /Transparency /CS {cs} /I true >>"),
    );
    let f1 = dr_form(
        &mut d,
        b"/F2 Do",
        Some(&format!(
            "/XObject << /F2 {f2} 0 R >> /ColorSpace << /DefaultRGB {} >>",
            dr_cal([0, 1, 2], "1")
        )),
        "",
    );
    d.finish(
        b"/F1 Do",
        &format!(
            "/XObject << /F1 {f1} 0 R >> /ColorSpace << /DefaultRGB {} >>",
            dr_cal([0, 1, 2], "3")
        ),
        (200, 100),
        "",
        "",
    )
}

/// The soft mask group `/CS /DeviceRGB`: the mask's own `/DefaultRGB` — γ 1 (if `own`), the page's
/// — γ 3; `blend` — two objects with `ca` 0.5 in the mask group.
fn dr_mask_group(own: bool, blend: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let mut mres = if blend {
        DR_GROUP_GS.to_string()
    } else {
        "/ProcSet [/PDF]".to_string()
    };
    if own {
        mres = with_cs(&mres, &format!("/DefaultRGB {}", dr_cal([0, 1, 2], "1")));
    }
    let content: &[u8] = if blend {
        b"/H gs 0.6 0 0 0 k 0 0 150 100 re f 0 0 0.9 0 k 50 0 150 100 re f"
    } else {
        b"0.6 0 0 0 k 0 0 200 100 re f"
    };
    let mask = dr_form(
        &mut d,
        content,
        Some(&mres),
        "/Group << /S /Transparency /CS /DeviceRGB >>",
    );
    d.finish(
        b"/M gs 0 1 0 0 k 0 0 200 100 re f",
        &format!(
            "/ColorSpace << /DefaultRGB {} >> /ExtGState << /M << /SMask << /S /Luminosity /G \
             {mask} 0 R >> >> >>",
            dr_cal([0, 1, 2], "3")
        ),
        (200, 100),
        "",
        "",
    )
}

/// A shared Indexed (by reference) on the page (PA…PC) and in a form with its own `/DefaultRGB`
/// (FA…FC).
fn dr_shared_indexed() -> Vec<u8> {
    let mut d = Doc::default();
    let ind = d.add("[/Indexed /DeviceRGB 0 <ff8040>]");
    let fs = dr_dn(&mut d, &FM, "/DeviceCMYK");
    let fx = dr_form(
        &mut d,
        b"/CSI cs 0 sc 50 50 40 40 re f",
        Some(&format!(
            "/ColorSpace << /CSI {ind} 0 R /DefaultRGB {fs} >>"
        )),
        "",
    );
    let ps = dr_dn(&mut d, &PG, "/DeviceCMYK");
    d.finish(
        b"/CSI cs 0 sc 10 10 30 30 re f /Fx Do",
        &format!("/XObject << /Fx {fx} 0 R >> /ColorSpace << /CSI {ind} 0 R /DefaultRGB {ps} >>"),
        (100, 100),
        "",
        "",
    )
}

/// A `/Spot` spot colourant with the alternate `alt` on a page with `/DefaultRGB` PA…PC.
fn dr_spot(alt_rgb: bool, default: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (alt, c1) = if alt_rgb {
        ("/DeviceRGB", "[1 0.5 0.25]".to_string())
    } else {
        ("/DeviceCMYK", "[0 0.5 0.75 0]".to_string())
    };
    let c0 = if alt_rgb { "[1 1 1]" } else { "[0 0 0 0]" };
    let sep = d.add(format!(
        "[/Separation /Spot {alt} << /FunctionType 2 /Domain [0 1] /C0 {c0} /C1 {c1} /N 1 >>]"
    ));
    let s = dr_dn(&mut d, &PG, "/DeviceCMYK");
    // The twin sets the DeviceN under another name and paints nothing in it: gs gives its
    // colourants (empty) plates as the engine does for the input.
    let (default, set) = if default {
        (format!(" /DefaultRGB {s}"), "")
    } else {
        (format!(" /U {s}"), "/U cs ")
    };
    d.finish(
        format!("{set}/S1 cs 1 sc{DR_RECT}").as_bytes(),
        &format!("/ColorSpace << /S1 {sep} 0 R{default} >>"),
        (100, 100),
        "",
        "",
    )
}

/// Broken `/DefaultRGB` (Sh0.6): gs draws as without it, silently.
fn dr_broken(label: &str) -> Vec<u8> {
    let mut d = Doc::default();
    let value = match label {
        "lab" => "[/Lab << /WhitePoint [0.9505 1 1.089] >>]".to_string(),
        "indexed" => "[/Indexed /DeviceRGB 0 <ff0000>]".into(),
        "pattern" => "/Pattern".into(),
        "icc4" => dr_icc(&mut d, common::ISOCOATED, 4, ""),
        "cmyk" => "/DeviceCMYK".into(),
        "gray" => "/DeviceGray".into(),
        "sep" => {
            let f = fn_zero(&mut d, 1, 4);
            format!("[/Separation /SX /DeviceCMYK {f} 0 R]")
        }
        "dn4" => dr_dn(&mut d, &["QA", "QB", "QC", "QD"], "/DeviceCMYK"),
        "number" => "5".into(),
        "dict" => "<< /A 1 >>".into(),
        "badref" => "99 0 R".into(),
        "badicc" => format!(
            "[/ICCBased {} 0 R]",
            d.add(stream("/N 3", &b"not a profile".repeat(10)))
        ),
        _ => panic!("{label}"),
    };
    d.finish(
        format!("{DR_C} rg{DR_RECT}").as_bytes(),
        &format!("/ColorSpace << /DefaultRGB {value} >>"),
        (100, 100),
        "",
        "",
    )
}

/// A3 `/DefaultRGB` (measurements Sh0.6): the places of the R10 table on a page, the kinds of the
/// default space, forms, a Type 3 glyph, an annotation appearance, a soft mask, the `/CS` of a
/// group, a shared Indexed, a spot colourant, broken kinds, `/DefaultGray` and `/DefaultCMYK`.
/// Where gs takes the page's (or the caller's) — 'by the standard' with a twin by the standard; the
/// gs mode is checked by [`gs_mode_is_gs`].
fn default_rgb() -> Vec<Case> {
    let mut out = Vec::new();
    // The places on a page: DeviceN PA…PC with the alternate DeviceCMYK. JPX `colr` 16 — in A2
    // (`tests/default_rgb.rs`): the 9/7 decompression diverges from gs even without
    // `/DefaultRGB`.
    for place in Place::ALL {
        let c = case(
            format!("dr-page-{}", place.name()),
            dr_page(place, Some(Dflt::DnCmyk)),
        );
        out.push(match place {
            // sYCC of the JPX is not DeviceRGB: the default space does not touch it; gs puts it there.
            Place::Jpx18 => c.standard_as(DR_CLAUSE, dr_jpx18_twin()),
            _ => c,
        });
    }
    // The kinds of the default space at `rg` and an image (and Indexed, `sh`).
    for (label, kind) in [
        ("dn-rgb", Dflt::DnRgb),
        ("icc-srgb", Dflt::IccSrgb),
        ("icc-wide", Dflt::IccWide),
        ("cal", Dflt::Cal),
        ("dev", Dflt::Dev),
    ] {
        for place in [Place::Rg, Place::Image] {
            let c = case(
                format!("dr-{label}-{}", place.name()),
                dr_page(place, Some(kind)),
            );
            // `/DefaultRGB /DeviceRGB` is not broken (R10), but gs complains (measurement Sh0.9).
            out.push(if matches!(kind, Dflt::Dev) {
                c.complaint()
            } else {
                c
            });
        }
    }
    out.push(case(
        "dr-cal-indexed",
        dr_page(Place::Indexed, Some(Dflt::Cal)),
    ));
    out.push(case(
        "dr-icc-wide-sh",
        dr_page(Place::Sh, Some(Dflt::IccWide)),
    ));
    out.push(case(
        "dr-icc-wide-inline",
        dr_page(Place::Inline, Some(Dflt::IccWide)),
    ));
    // Forms: an own `/DefaultRGB` and without `/Resources` — as gs.
    for place in [
        Place::Rg,
        Place::Image,
        Place::Sh,
        Place::Pattern,
        Place::Indexed,
        Place::Inline,
    ] {
        out.push(case(
            format!("dr-form-own-{}", place.name()),
            dr_form_page(place, FormRes::Own, Dfl::On),
        ));
    }
    for place in [Place::Rg, Place::Sh, Place::Indexed, Place::Inline] {
        let c = case(
            format!("dr-form-nores-{}", place.name()),
            dr_form_page(place, FormRes::NoRes, Dfl::On),
        );
        // A name from the caller's resources: gs complains 'stream inherited a resource'.
        out.push(if matches!(place, Place::Sh | Place::Indexed) {
            c.complaint()
        } else {
            c
        });
    }
    // Forms with their own `/Resources` without `/DefaultRGB` or with `/DefaultRGB /DeviceRGB`: by
    // the standard — DeviceRGB (the twin — the page without `/DefaultRGB`), gs — the page's.
    for (label, fres, places) in [
        (
            "none",
            FormRes::OwnNone,
            &[Place::Rg, Place::Image, Place::Sh, Place::Indexed][..],
        ),
        ("dev", FormRes::OwnDev, &[Place::Rg, Place::Image][..]),
    ] {
        for &place in places {
            let c = case(
                format!("dr-form-{label}-{}", place.name()),
                dr_form_page(place, fres, Dfl::On),
            )
            .standard_as(
                DR_CLAUSE,
                dr_form_page(place, FormRes::OwnNone, Dfl::Registered),
            );
            out.push(if fres == FormRes::OwnDev {
                c.complaint()
            } else {
                c
            });
        }
    }
    // An own invalid `/DefaultRGB` of a form: broken input that only informs: by the standard
    // DeviceRGB stays, as with an own `/DefaultRGB /DeviceRGB`; gs complains and takes the page's
    // along its chain.
    out.push(
        case(
            "dr-form-lab-rg",
            dr_form_page(Place::Rg, FormRes::OwnLab, Dfl::On),
        )
        .standard_as(
            DR_CLAUSE,
            dr_form_page(Place::Rg, FormRes::OwnNone, Dfl::Registered),
        )
        .complaint(),
    );
    // A nested form: F2 without `/Resources` by the standard — the page's dictionary (ISO 32000-2
    // §7.8.3, §8.6.5.6; the twin — F2 with its own `/Resources` with the page's `/DefaultRGB`), gs
    // — F1; F2 with its own without `/DefaultRGB` — by the standard DeviceRGB, gs — F1.
    //
    out.push(
        case("dr-nested-nores", dr_nested(false, Dfl::On, Dfl::On))
            .standard_as(DR_CLAUSE, dr_nested_page_twin()),
    );
    out.push(
        case("dr-nested-own-none", dr_nested(true, Dfl::On, Dfl::On))
            .standard_as(DR_CLAUSE, dr_nested(true, Dfl::Registered, Dfl::Registered)),
    );
    // A Type 3 glyph.
    out.push(case(
        "dr-glyph-nores",
        dr_glyph(GlyphRes::NoRes, false, Dfl::On),
    ));
    out.push(
        case("dr-glyph-own", dr_glyph(GlyphRes::Own, false, Dfl::On))
            .standard_as(DR_CLAUSE, dr_glyph(GlyphRes::TwinOwn, false, Dfl::On)),
    );
    out.push(
        case(
            "dr-glyph-own-none",
            dr_glyph(GlyphRes::OwnNone, false, Dfl::On),
        )
        .standard_as(
            DR_CLAUSE,
            dr_glyph(GlyphRes::OwnNone, false, Dfl::Registered),
        ),
    );
    out.push(
        case(
            "dr-glyph-inform-own",
            dr_glyph(GlyphRes::Own, true, Dfl::On),
        )
        .standard_as(DR_CLAUSE, dr_glyph(GlyphRes::TwinOwn, true, Dfl::On)),
    );
    // A glyph without the font's `/Resources` in a form: by the standard — the page's resources
    // (Table 112), gs — the form's.
    out.push(
        case(
            "dr-glyph-inform-nores",
            dr_glyph(GlyphRes::NoRes, true, Dfl::On),
        )
        .standard_as(DR_CLAUSE, dr_glyph(GlyphRes::TwinPage, true, Dfl::On)),
    );
    // Kind of annotation.
    out.push(case("dr-annot-own", dr_annot(Some(true), Dfl::On)));
    out.push(
        case("dr-annot-own-none", dr_annot(Some(false), Dfl::On))
            .standard_as(DR_CLAUSE, dr_annot(Some(false), Dfl::Registered)),
    );
    out.push(case("dr-annot-nores", dr_annot(None, Dfl::On)));
    // Soft mask (colour in the mask group).
    out.push(case("dr-smask-own", dr_smask(Some(true), Dfl::On)));
    out.push(
        case("dr-smask-own-none", dr_smask(Some(false), Dfl::On))
            .standard_as(DR_CLAUSE, dr_smask(Some(false), Dfl::Registered)),
    );
    // Page DeviceN in a soft mask group: substituted as a default of the mask's own stream, as the
    // same space given in the mask group explicitly (ISO 32000-2 §8.6.5.6, §11.6.5.1); the
    // luminosity in gs differs (measurement Sh0.9).
    out.push(
        case("dr-smask-nores", dr_smask(None, Dfl::On))
            .standard_as(MASK_DEFAULT, dr_smask_explicit()),
    );
    // `/CS /DeviceRGB` of the groups. A CalRGB group space is allowed and drawn by its profile,
    // gs draws otherwise: the twin holds the same profile as an ICCBased `/CS`. The page group's
    // twin is checked on `tiffsep` only: on `psdcmyk16` gs draws it otherwise, while the engine
    // draws it as the own one on both devices.
    out.push(
        case("dr-group-page-cal", dr_group_page(GroupDflt::Cal, false))
            .allowed(GROUP_CAL, Some(dr_group_page(GroupDflt::Cal, true)))
            .twin_tiffsep_only(),
    );
    out.push(case(
        "dr-group-page-icc",
        dr_group_page(GroupDflt::Icc, false),
    ));
    out.push(case(
        "dr-group-page-dn",
        dr_group_page(GroupDflt::Dn, false),
    ));
    out.push(
        case(
            "dr-group-form-own-cal",
            dr_group_form(true, GroupDflt::Cal, false),
        )
        .allowed(GROUP_CAL, Some(dr_group_form(true, GroupDflt::Cal, true))),
    );
    out.push(
        case(
            "dr-group-form-none-cal",
            dr_group_form(false, GroupDflt::Cal, false),
        )
        .allowed(GROUP_CAL, Some(dr_group_form(false, GroupDflt::Cal, true))),
    );
    out.push(case(
        "dr-group-form-none-icc",
        dr_group_form(false, GroupDflt::Icc, false),
    ));
    out.push(
        case("dr-group-nested-cal", dr_group_nested(false))
            .allowed(GROUP_CAL, Some(dr_group_nested(true))),
    );
    out.push(
        case("dr-mgroup-own", dr_mask_group(true, false)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    out.push(
        case("dr-mgroup-none", dr_mask_group(false, false)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    out.push(
        case("dr-mgroup2-own", dr_mask_group(true, true)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    out.push(
        case("dr-mgroup2-none", dr_mask_group(false, true)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    // Shared Indexed, spot colourants.
    out.push(case("dr-shared-indexed", dr_shared_indexed()));
    // An alternate DeviceRGB of a spot colourant → DeviceN: gs complains; by the standard the
    // alternate is used as written: the twin has no `/DefaultRGB`.
    //
    out.push(
        case("dr-spot-alt-rgb", dr_spot(true, true))
            .standard_as(ALT_AS_WRITTEN, dr_spot(true, false))
            .complaint(),
    );
    out.push(case("dr-spot-alt-cmyk", dr_spot(false, true)));
    // Invalid ones: broken input that only informs (ISO 32000-2 §8.6.5.6): drawn as without it
    // with `pdf.content`, equal to gs, which complains (measurement Sh0.9). A reference to an
    // undefined object in `/ColorSpace` is null (ISO 32000-2 §7.3.10), so the entry is absent
    // (§7.3.7): drawn as without it, equal to gs, which complains.
    for label in [
        "lab", "indexed", "pattern", "icc4", "cmyk", "gray", "sep", "dn4", "number", "dict",
    ] {
        out.push(case(format!("dr-bad-{label}"), dr_broken(label)).complaint());
    }
    // A `/DefaultRGB` ICCBased whose profile the engine does not process, no `/Alternate`:
    // Device by `/N` (ISO 32000-2 Table 65), as gs paints it with a complaint; not counted
    // (D:205).
    out.push(case("dr-bad-badicc", dr_broken("badicc")).complaint());
    out.push(case("dr-bad-badref", dr_broken("badref")).complaint());
    out
}

// `/DefaultGray`, `/DefaultCMYK`

/// Cases 'by the standard' where the gs mode does not repeat the gs chain: Separation or DeviceN of
/// the calling stream in a soft mask group — in the gs mode the chain substitutes and the mask
/// draws by the standard with the note, like `dr-smask-nores` (step 0, `m_g_sep_page`,
/// `m_k_dn_page`: gs's luminosity has no described rule); ICCBased of the caller — the chain
/// replaces, but in the gs mode the luminosity of the mask is without colour management (decision
/// 2026-12-01): K 127 and C84 … K98, in gs — K 55 and C49 … K57 (§8.3, step 0 `m_k_none`). The
/// normal mode draws `-none` as gs.
///
const GS_MODE_ILYA: [&str; 6] = [
    "dgc-mask-g-sep-page",
    "dgc-mask-k-dn-page",
    "dgc-mask-g-none",
    "dgc-mask-g-own",
    "dgc-mask-k-none",
    "dgc-mask-k-own",
];

/// The JPX `colr` 18 cases under a page `/DefaultRGB`: the gs mode draws them by the standard, not
/// as gs. ISO 32000-2 §8.6.5.6 replaces DeviceRGB only and §7.4.9 makes `colr` 18 sYCC, a space of
/// its own; the kind has no rule of the gs mode (`GS_MODE_RECORDS`), and gs's sYCC conversion is 1
/// level off IEC 61966-2-1/Amd 1, Annex F, so a substitution would not equal gs either.
///
const GS_MODE_SYCC: [&str; 1] = ["dr-page-jpx18"];

/// The `pdf.by_standard` text of [`GS_MODE_SYCC`] (`JPX_SYCC_DEFAULT` of `ifpdf-render`).
const JPX_SYCC_DEFAULT: &str = "image: by the standard (ISO 32000-2 §8.6.5.6, §7.4.9): a JPX colr 18 (sYCC) image is not replaced by /DefaultRGB, which replaces DeviceRGB only";

/// Kind of `/DefaultGray` or `/DefaultCMYK` (step 0 of part 2).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dg {
    None,
    /// ICCBased that is not the output profile: gamma 2.2 for Gray, PSO Uncoated for CMYK.
    Icc,
    /// ICCBased of the output profile (ISOcoated v2) — CMYK only.
    Out,
    /// CalGray gamma 2.2 — Gray only.
    Cal,
    /// Separation SpotA — Gray only.
    Sep,
    /// DeviceN [PA PB PC PD] with an alternate DeviceCMYK, the function is the identity — CMYK
    /// only.
    Dn4,
    /// The same Device space.
    Dev,
}

const SEP_A: &str = "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 \
                     0] /C1 [0 0.8 0.2 0.1] /N 1 >>]";

fn dg_value(d: &mut Doc, cmyk: bool, kind: Dg) -> Option<String> {
    Some(match kind {
        Dg::None => return None,
        Dg::Icc if cmyk => dr_icc(d, common::PSO, 4, ""),
        Dg::Icc => dr_icc(d, &common::g22_icc(), 1, ""),
        Dg::Out => dr_icc(d, common::ISOCOATED, 4, ""),
        Dg::Cal => "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]".into(),
        Dg::Sep => SEP_A.into(),
        Dg::Dn4 => {
            let f = d.add(stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{}",
            ));
            format!("[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK {f} 0 R]")
        }
        Dg::Dev if cmyk => "/DeviceCMYK".into(),
        Dg::Dev => "/DeviceGray".into(),
    })
}

/// Key and Device space.
fn dg_key(cmyk: bool) -> (&'static str, &'static str) {
    if cmyk {
        ("DefaultCMYK", "/DeviceCMYK")
    } else {
        ("DefaultGray", "/DeviceGray")
    }
}

/// Black and mid-tone: components.
fn dg_tones(cmyk: bool) -> (&'static str, &'static str) {
    if cmyk {
        ("0 0 0 1", "0.2 0.4 0.6 0.1")
    } else {
        ("0", "0.5")
    }
}

/// Fill (`stroke` — stroke) with colour `c`: by a device operator or an explicit `/X`.
fn dg_paint(cmyk: bool, twin: bool, stroke: bool, c: &str) -> String {
    match (twin, stroke, cmyk) {
        (true, false, _) => format!("/X cs {c} scn"),
        (true, true, _) => format!("/X CS {c} SCN"),
        (false, false, true) => format!("{c} k"),
        (false, true, true) => format!("{c} K"),
        (false, false, false) => format!("{c} g"),
        (false, true, false) => format!("{c} G"),
    }
}

/// Places on a 200×100 page (step 0 of part 2): the top row — fill with black and mid-tone, stroke,
/// an XObject image, an inline one; the bottom — Indexed with a Device* base, `sh`, a shading
/// pattern, an Indexed image, an image in black. `twin` — the twin: without `/Default*`, the
/// default space written explicitly everywhere.
///
fn dgc_page(cmyk: bool, kind: Dg, twin: bool, stroke: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, cmyk, kind);
    let (key, dev) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let space = match (&value, twin) {
        (Some(v), true) => v.clone(),
        _ => dev.to_string(),
    };
    let (bk, md): (&[u8], &[u8]) = if cmyk {
        (&[0, 0, 0, 255], &[0x33, 0x66, 0x99, 0x1a])
    } else {
        (&[0], &[0x80])
    };
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let image = |d: &mut Doc, sp: &str, data: &[u8]| {
        d.add(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {sp}"
            ),
            data,
        ))
    };
    let im = image(&mut d, &space, md);
    let ib = image(&mut d, &space, bk);
    let indexed = format!("[/Indexed {space} 1 <{}{}>]", hex(bk), hex(md));
    let ii = image(&mut d, &indexed, &[1]);
    let sh = format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 200 0] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [{mid}] /C1 [{mid}] /N 1 >> >>"
    );
    let inline = match (twin, cmyk) {
        (true, _) => "/X",
        (false, true) => "/CMYK",
        (false, false) => "/G",
    };
    let content = format!(
        "q {} 0 60 20 20 re f Q q {} 40 60 20 20 re f Q q 8 w {}{} \
         q 20 0 0 20 120 60 cm /Im Do Q \
         q 20 0 0 20 160 60 cm BI /W 1 /H 1 /BPC 8 /CS {inline} /F /AHx ID {}> EI Q \
         q /I cs 1 sc 0 10 20 20 re f Q q 40 10 20 20 re W n /S sh Q \
         q /Pattern cs /P scn 80 10 20 20 re f Q q 20 0 0 20 120 10 cm /Ii Do Q \
         q 20 0 0 20 160 10 cm /Ib Do Q",
        dg_paint(cmyk, twin, false, black),
        dg_paint(cmyk, twin, false, mid),
        dg_paint(cmyk, twin, true, mid),
        if stroke {
            " 80 70 m 100 70 l S Q"
        } else {
            " Q"
        },
        hex(md),
    );
    let default = match (&value, twin) {
        (Some(v), false) => format!("/{key} {v}"),
        _ => String::new(),
    };
    d.finish(
        content.as_bytes(),
        &format!(
            "/ColorSpace << {default} /X {space} /I {indexed} >> /XObject << /Im {im} 0 R /Ii \
             {ii} 0 R /Ib {ib} 0 R >> /Shading << /S {sh} >> /Pattern << /P << /PatternType 2 \
             /Shading {sh} >> >>"
        ),
        (200, 100),
        "",
        "",
    )
}

/// JPX without `/ColorSpace` (`colr` 17 — gray, `colr` 12 — CMYK) with `/Default*` of kind `kind`;
/// `twin` — the same image with `/ColorSpace` of the default space, without `/Default*` (`kind`
/// `None` — `/ColorSpace` Device*).
fn dgc_jpx(cmyk: bool, kind: Dg, twin: bool) -> Vec<u8> {
    let (data, w, h): (&[u8], u32, u32) = if cmyk {
        (JPX12, 40, 30)
    } else {
        (JPX17, 37, 23)
    };
    dg_jpx_page(data, (w, h), cmyk, kind, twin)
}

/// [`dgc_jpx`] of the JPX `data` of `size`.
fn dg_jpx_page(data: &[u8], (w, h): (u32, u32), cmyk: bool, kind: Dg, twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, cmyk, kind);
    let (key, dev) = dg_key(cmyk);
    let cs = if twin {
        format!("/ColorSpace {}", value.clone().unwrap_or(dev.into()))
    } else {
        String::new()
    };
    let im = d.add(stream(
        &format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /Filter /JPXDecode {cs}"),
        data,
    ));
    let default = match (&value, twin) {
        (Some(v), false) => format!("/ColorSpace << /{key} {v} >>"),
        _ => String::new(),
    };
    d.finish(
        b"q 80 0 0 60 10 20 cm /Im Do Q",
        &format!("{default} /XObject << /Im {im} 0 R >>"),
        (100, 100),
        "",
        "",
    )
}

/// A JPX `colr` 17 without `/ColorSpace`: its space is the gray of the sRGB curve, which no
/// `/DefaultGray` replaces.
const JPX_GREY: &str = "§7.4.9, colr 17";

/// The gray [`dgc_jpx`] of `kind` whose image has its own space, `sGrey-v4.icc`, as `/ColorSpace`.
/// The year of the profile's creation date (ICC.1:2022, 7.2, bytes 24 and 25) differs: over the
/// bytes of its own gray profile gs draws DeviceGray, the K curve (`images.rs`, `WHY_JPX17`).
fn dgc_jpx17_grey(kind: Dg) -> Vec<u8> {
    let mut d = Doc::default();
    let default = dg_value(&mut d, false, kind).expect("a /DefaultGray");
    let mut profile = common::GREY.to_vec();
    profile[25] ^= 1;
    let own = dr_icc(&mut d, &profile, 1, "");
    let im = d.add(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 37 /Height 23 /Filter /JPXDecode /ColorSpace {own}"
        ),
        JPX17,
    ));
    d.finish(
        b"q 80 0 0 60 10 20 cm /Im Do Q",
        &format!("/ColorSpace << /DefaultGray {default} >> /XObject << /Im {im} 0 R >>"),
        (100, 100),
        "",
        "",
    )
}

const JPX17: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
const JPX12: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/cmyk8_53.jp2");

/// Resources of a form and an annotation: its own `/Default*` (`Some(true)`), its own without
/// (`Some(false)`), without `/Resources` (`None`).
fn dg_own(d: &mut Doc, cmyk: bool, own: Option<bool>) -> String {
    let (key, _) = dg_key(cmyk);
    match own {
        Some(true) => {
            let v = dg_value(d, cmyk, Dg::Icc).unwrap_or_default();
            format!("/Resources << /ColorSpace << /{key} {v} >> >>")
        }
        Some(false) => "/Resources << >>".into(),
        None => String::new(),
    }
}

/// A page with `/Default*` ICCBased that is not the output one (`page`; otherwise — without): A —
/// the black of the page (by an explicit `/X` if `twin`), D — a form with its own resources `own`
/// and black.
fn dgc_form(cmyk: bool, page: bool, own: Option<bool>, twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, dev) = dg_key(cmyk);
    let (black, _) = dg_tones(cmyk);
    let fres = dg_own(&mut d, cmyk, own);
    let fx = d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 20 20] {fres}"),
        format!("{} 0 0 20 20 re f", dg_paint(cmyk, false, false, black)).as_bytes(),
    ));
    let value = if page || twin {
        dg_value(&mut d, cmyk, Dg::Icc)
    } else {
        None
    };
    let x = value.clone().unwrap_or(dev.into());
    let default = match (&value, twin) {
        (Some(v), false) => format!("/{key} {v}"),
        _ => String::new(),
    };
    d.finish(
        format!(
            "q {} 0 40 20 20 re f Q q 1 0 0 1 60 40 cm /Fx Do Q",
            dg_paint(cmyk, twin, false, black)
        )
        .as_bytes(),
        &format!("/ColorSpace << {default} /X {x} >> /XObject << /Fx {fx} 0 R >>"),
        (100, 100),
        "",
        "",
    )
}

/// An appearance of a `/Square` annotation with black and mid-tone; the page — with `/Default*`
/// ICCBased that is not the output one (`page`) or without; the resources of the appearance —
/// `own`.
fn dgc_annot(cmyk: bool, page: bool, own: Option<bool>) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, _) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let fres = dg_own(&mut d, cmyk, own);
    let ap = d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 20] {fres}"),
        format!(
            "{} 0 0 20 20 re f {} 40 0 20 20 re f",
            dg_paint(cmyk, false, false, black),
            dg_paint(cmyk, false, false, mid)
        )
        .as_bytes(),
    ));
    let annot = d.add(format!(
        "<< /Type /Annot /Subtype /Square /F 4 /Rect [0 40 100 60] /AP << /N {ap} 0 R >> >>"
    ));
    let res = if page {
        let v = dg_value(&mut d, cmyk, Dg::Icc).unwrap_or_default();
        format!("/ColorSpace << /{key} {v} >>")
    } else {
        String::new()
    };
    d.finish(b"", &res, (100, 100), &format!("/Annots [{annot} 0 R]"), "")
}

/// A Type 3 glyph (`d0`, black and mid-tone in the glyph) with its own resources `own`; the page —
/// with `/Default*` ICCBased that is not the output one (`page`) or without.
fn dgc_glyph(cmyk: bool, page: bool, own: Option<bool>) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, _) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let fres = dg_own(&mut d, cmyk, own);
    let ga = d.add(stream(
        "",
        format!(
            "1000 0 d0 {} 0 0 1000 1000 re f",
            dg_paint(cmyk, false, false, black)
        )
        .as_bytes(),
    ));
    let gb = d.add(stream(
        "",
        format!(
            "1000 0 d0 {} 0 0 1000 1000 re f",
            dg_paint(cmyk, false, false, mid)
        )
        .as_bytes(),
    ));
    let font = d.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 \
         0 0] /CharProcs << /a {ga} 0 R /b {gb} 0 R >> /Encoding << /Type /Encoding \
         /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [1000 1000] {fres} >>"
    ));
    let cs = if page {
        let v = dg_value(&mut d, cmyk, Dg::Icc).unwrap_or_default();
        format!("/ColorSpace << /{key} {v} >>")
    } else {
        String::new()
    };
    d.finish(
        b"BT /F3 20 Tf 0 40 Td (a) Tj ET BT /F3 20 Tf 40 40 Td (b) Tj ET",
        &format!("/Font << /F3 {font} 0 R >> {cs}"),
        (100, 100),
        "",
        "",
    )
}

/// A `/Luminosity` soft mask: the mask group `/CS Device*`, `fill` over the whole form; under the
/// mask — CMYK black `under` (by an operator or an explicit `/X`). `page` — the value of the page's
/// `/Default*`, `mres` — `/Resources` of the mask form (`None` — without), `more` — more resources
/// of the page (the twin).
fn dgc_mask(
    d: &mut Doc,
    cmyk: bool,
    page: Option<&str>,
    mres: Option<&str>,
    fill: &str,
    under: &str,
    more: &str,
) -> Vec<u8> {
    let (key, dev) = dg_key(cmyk);
    let mres = mres.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    let form = d.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS \
             {dev} >> {mres}"
        ),
        format!("{fill} 0 0 100 100 re f").as_bytes(),
    ));
    let default = page.map_or(String::new(), |v| format!("/{key} {v}"));
    let content = format!("q /M gs {under} 20 20 60 60 re f Q");
    let d = std::mem::take(d);
    d.finish(
        content.as_bytes(),
        &format!(
            "/ExtGState << /M << /SMask << /S /Luminosity /G {form} 0 R >> >> >> /ColorSpace << \
             {default} {more} >>"
        ),
        (100, 100),
        "",
        "",
    )
}

/// Soft mask scenes of step 0 (`m_*`): (name, page, the twin by the standard; `None` — 'matched').
/// The default space of the mask's own stream replaces in the mask, by its own profile: that of
/// the page for a form without `/Resources` (`-none`, as gs), none over empty `/Resources`
/// (`-own`; gs takes the page's), its own (`-def`, `-ownonly`; gs takes none).
fn dgc_masks() -> Vec<(String, Vec<u8>, Option<Vec<u8>>)> {
    let mut out = Vec::new();
    // Gray: the page gamma 2.2; the mask `0.5 g`; under the mask `0 0 0 1 k`.
    let mut acting = Vec::new();
    for (label, mres) in [("none", None), ("own", Some("")), ("def", Some("own"))] {
        let mut d = Doc::default();
        let v = dg_value(&mut d, false, Dg::Icc).unwrap_or_default();
        let own = format!("/ColorSpace << /DefaultGray {v} >>");
        let mres = mres.map(|m| if m == "own" { own.as_str() } else { m });
        let pdf = dgc_mask(&mut d, false, Some(&v), mres, "0.5 g", "0 0 0 1 k", "");
        let twin = match label {
            "own" => Some(dgc_mask_unreplaced(false)),
            "def" => Some(acting.clone()),
            _ => None,
        };
        if label == "none" {
            acting.clone_from(&pdf);
        }
        out.push((format!("dgc-mask-g-{label}"), pdf, twin));
    }
    // CMYK: the page PSO; the mask `0 0 0 0.5 k`; under the mask — the black of the page
    // (replaced).
    for (label, page, mres) in [
        ("none", true, None),
        ("own", true, Some("")),
        ("def", true, Some("own")),
        ("ownonly", false, Some("own")),
    ] {
        let mut d = Doc::default();
        let v = dg_value(&mut d, true, Dg::Icc).unwrap_or_default();
        let own = format!("/ColorSpace << /DefaultCMYK {v} >>");
        let mres = mres.map(|m| if m == "own" { own.as_str() } else { m });
        let pdf = dgc_mask(
            &mut d,
            true,
            page.then_some(v.as_str()),
            mres,
            "0 0 0 0.5 k",
            "0 0 0 1 k",
            "",
        );
        let twin = match label {
            "own" => Some(dgc_mask_unreplaced(true)),
            "def" => Some(acting.clone()),
            "ownonly" => Some(dgc_mask(
                &mut Doc::default(),
                true,
                None,
                None,
                MASK_K_HALF,
                "0 0 0 1 k",
                "",
            )),
            _ => None,
        };
        if label == "none" {
            acting.clone_from(&pdf);
        }
        out.push((format!("dgc-mask-k-{label}"), pdf, twin));
    }
    // Separation as `/DefaultGray` of the mask (its own: it acts, as in gs) and of the page.
    let own = format!("/ColorSpace << /DefaultGray {SEP_A} >>");
    out.push((
        "dgc-mask-g-sep-own".into(),
        dgc_mask(
            &mut Doc::default(),
            false,
            None,
            Some(&own),
            "0.5 g",
            "0 0 0 1 k",
            "",
        ),
        // `psdcmyk16` only: gs is two of 65535 off there.
        Some(dgc_mask(
            &mut Doc::default(),
            false,
            None,
            None,
            MASK_SEP_HALF,
            "0 0 0 1 k",
            "",
        )),
    ));
    // The page's: by the standard as the same space given in the mask group explicitly
    // ([`dgc_mask_explicit`], checked in `gs_mode_of_mask_cases`), the luminosity in gs differs (as
    // `dr-smask-nores`). The colourant SpotA is registered on entry: the twin has `cs` at the start.
    out.push((
        "dgc-mask-g-sep-page".into(),
        dgc_mask(
            &mut Doc::default(),
            false,
            Some(SEP_A),
            None,
            "0.5 g",
            "0 0 0 1 k",
            "",
        ),
        Some(dgc_mask(
            &mut Doc::default(),
            false,
            None,
            None,
            MASK_SEP_HALF,
            "/R cs 0 0 0 1 k",
            &format!("/R {SEP_A}"),
        )),
    ));
    // DeviceN as `/DefaultCMYK` of the mask (its own: the alternate is the identity, 'matched') and
    // of the page.
    let mut d = Doc::default();
    let v = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
    let own = format!("/ColorSpace << /DefaultCMYK {v} >>");
    out.push((
        "dgc-mask-k-dn-own".into(),
        dgc_mask(
            &mut d,
            true,
            None,
            Some(&own),
            "0.2 0.4 0.6 0.1 k",
            "0 0 0 1 k",
            "",
        ),
        None,
    ));
    let mut d = Doc::default();
    let v = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
    let pdf = dgc_mask(
        &mut d,
        true,
        Some(&v),
        None,
        "0.2 0.4 0.6 0.1 k",
        "0 0 0 1 k",
        "",
    );
    let twin = dgc_mask_explicit(true);
    out.push(("dgc-mask-k-dn-page".into(), pdf, Some(twin)));
    out
}

/// The value of `0 0 0 0.5 k` in the mask group by the PSO profile with black point compensation, as
/// a gray: 18950 of 65535 on the 16-bit plate, 74 of 255 (gs, measure `s458`: 74).
const MASK_K_HALF: &str = "0.28916 g";

/// The value of [`SEP_A`] at 0.5 in the mask group, as a gray: 45373 of 65535 on the 16-bit plate,
/// where gs gives 45375 for the same space set explicitly.
const MASK_SEP_HALF: &str = "0.69235 g";

/// The mask of `dgc-mask-g-none` (`cmyk` false) or `dgc-mask-k-none` without a replacement in it,
/// what is under the mask unchanged: the twin of the `-own` cases by the standard, and what the gs
/// mode draws for the `-none` ones.
fn dgc_mask_unreplaced(cmyk: bool) -> Vec<u8> {
    let mut d = Doc::default();
    if !cmyk {
        return dgc_mask(&mut d, false, None, None, "0.5 g", "0 0 0 1 k", "");
    }
    let v = dg_value(&mut d, true, Dg::Icc).unwrap_or_default();
    let more = format!("/X {v}");
    let under = "/X cs 0 0 0 1 scn";
    dgc_mask(&mut d, true, None, None, "0 0 0 0.5 k", under, &more)
}

/// The twin of `dgc-mask-g-sep-page` (`cmyk` false) and `dgc-mask-k-dn-page` in both modes: the
/// page's Separation or DeviceN given in the mask group explicitly, the page's colourants
/// registered, no `/Default*`.
fn dgc_mask_explicit(cmyk: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (v, fill, under) = if cmyk {
        let v = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
        (v, "/S cs 0.2 0.4 0.6 0.1 scn", "/X cs 0 0 0 1 scn")
    } else {
        (SEP_A.to_string(), "/S cs 0.5 scn", "/X cs 0 0 0 1 k")
    };
    let mres = format!("/ColorSpace << /S {v} >>");
    dgc_mask(
        &mut d,
        cmyk,
        None,
        Some(&mres),
        fill,
        under,
        &format!("/X {v}"),
    )
}

/// A page group `/CS Device*` (`form` — full-page forms with `/I true`) with `/Default*` ICCBased
/// that is not the output one on the page (`page`) and on the form (`own`): A — black, B —
/// mid-tone, C — `1 0 0 rg`, D — B and A over it with `ca` 0.5, E — `1 0 0 rg` with `ca` 0.5. The
/// form has RGB only (A, B — `0 0 1 rg`, `0 1 0 rg`): the blending space is visible, while the
/// replacement of the content of a form with its own `/Resources` is the case `dgc-form-*-own`.
fn dgc_group(cmyk: bool, form: bool, page: bool, own: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, dev) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let (a, b) = if form {
        ("0 0 1 rg".to_string(), "0 1 0 rg".to_string())
    } else {
        (
            dg_paint(cmyk, false, false, black),
            dg_paint(cmyk, false, false, mid),
        )
    };
    let content = format!(
        "q {a} 0 40 20 20 re f Q q {b} 40 40 20 20 re f Q q 1 0 0 rg 80 40 20 20 re f Q \
         q {b} 120 40 20 20 re f Q q /T gs {a} 120 40 20 20 re f Q \
         q /T gs 1 0 0 rg 160 40 20 20 re f Q"
    );
    let gs = "/ExtGState << /T << /ca 0.5 >> >>";
    let cs = |d: &mut Doc, on: bool| {
        if on {
            let v = dg_value(d, cmyk, Dg::Icc).unwrap_or_default();
            format!("/ColorSpace << /{key} {v} >>")
        } else {
            String::new()
        }
    };
    let pres = cs(&mut d, page);
    if form {
        let fres = cs(&mut d, own);
        let fx = d.add(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
                 /CS {dev} /I true >> /Resources << {gs} {fres} >>"
            ),
            content.as_bytes(),
        ));
        d.finish(
            b"/Fx Do",
            &format!("{pres} /XObject << /Fx {fx} 0 R >>"),
            (200, 100),
            "",
            "",
        )
    } else {
        d.finish(
            content.as_bytes(),
            &format!("{pres} {gs}"),
            (200, 100),
            &format!("/Group << /S /Transparency /CS {dev} >>"),
            "",
        )
    }
}

/// Overprint: the background `0.3 0.3 0.3 0.3 k` and over it, under `/OP true`, a spot colourant
/// SpotB 0.5; then under `/OP true /OPM opm`: A — black, B — `0.2 0 0 0.5 k` (for Gray — `0.5 g`).
/// `twin` — without `/Default*`, everything by an explicit `/X`; `op` `false` — the same without
/// overprint for A and B (the baseline of the rule).
fn dgc_op(cmyk: bool, kind: Dg, opm: u8, twin: bool, op: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, cmyk, kind);
    let (key, dev) = dg_key(cmyk);
    let x = value.clone().unwrap_or(dev.into());
    let spot = if cmyk {
        "[/Separation /SpotB /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.5] /N \
         1 >>]"
    } else {
        "[/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 \
         [0.5 0 0.5 0] /N 1 >>]"
    };
    let default = match (&value, twin) {
        (Some(v), false) => format!("/{key} {v}"),
        _ => String::new(),
    };
    let bg = if twin && cmyk {
        "/X cs 0.3 0.3 0.3 0.3 scn"
    } else {
        "0.3 0.3 0.3 0.3 k"
    };
    let (a, b) = if cmyk {
        ("0 0 0 1", "0.2 0 0 0.5")
    } else {
        ("0", "0.5")
    };
    // In the twin the colourants of the spaces are registered first, as with `/Default*` on entry.
    let first = if twin { "q /X cs Q " } else { "" };
    let content = format!(
        "{first}{bg} 0 0 100 100 re f q /On gs /SB cs 0.5 scn 0 0 100 100 re f Q q /O gs {} 0 40 20 20 \
         re f {} 40 40 20 20 re f Q",
        dg_paint(cmyk, twin, false, a),
        dg_paint(cmyk, twin, false, b)
    );
    let flag = if op { "true" } else { "false" };
    d.finish(
        content.as_bytes(),
        &format!(
            "/ColorSpace << /SB {spot} /X {x} {default} >> /ExtGState << /On << /OP true /op \
             true /OPM 1 >> /O << /OP {flag} /op {flag} /OPM {opm} >> >>"
        ),
        (100, 100),
        "",
        "",
    )
}

/// An invalid `/Default*` (`label`) on a page with black and mid-tone; `extra` — more resources.
/// ISO 32000-2 §8.6.5.6 substitutes a default space for an alternate only where it is actually
/// selected, and §8.6.6.4 does not allow a special space as an alternate: a Separation or DeviceN
/// `/Default*` is not substituted for the alternate of Separation or DeviceN.
///
const ALT_AS_WRITTEN: &str = "ISO 32000-2 §8.6.5.6, §8.6.6.4";

/// A Separation or DeviceN `/Default*` of the calling stream in a soft mask group: substituted as a
/// default of the mask's own stream.
const MASK_DEFAULT: &str = "ISO 32000-2 §8.6.5.6, §11.6.5.1";

/// The twin of [`dgc_bad`] with the DeviceN of `dn4` for `DN4` in `extra` and no `/Default*`.
fn dgc_no_default(content: &str, extra: &str) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
    let extra = extra.replace("DN4", &value);
    d.finish(
        content.as_bytes(),
        &format!("/ColorSpace << {extra} >>"),
        (100, 100),
        "",
        "",
    )
}

fn dgc_bad(cmyk: bool, value: &str, content: &str, extra: &str) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, _) = dg_key(cmyk);
    let value = if value == "dn4" {
        dg_value(&mut d, true, Dg::Dn4).unwrap_or_default()
    } else {
        value.to_string()
    };
    let extra = extra.replace("DN4", &value);
    d.finish(
        content.as_bytes(),
        &format!("/ColorSpace << /{key} {value} {extra} >>"),
        (100, 100),
        "",
        "",
    )
}

/// Fill kinds of the invalid ones: black and mid-tone.
fn dg_fill(cmyk: bool) -> String {
    let (black, mid) = dg_tones(cmyk);
    format!(
        "{} 0 40 20 20 re f {} 40 40 20 20 re f",
        dg_paint(cmyk, false, false, black),
        dg_paint(cmyk, false, false, mid)
    )
}

/// A3 `/DefaultGray`, `/DefaultCMYK`: places, kinds, JPX, forms, appearance of an annotation, Type
/// 3 glyph, soft mask, groups, overprint, invalid ones.
///
fn default_gray_cmyk() -> Vec<Case> {
    let mut out = Vec::new();
    for (cmyk, kinds) in [
        (false, &[Dg::Icc, Dg::Cal, Dg::Sep, Dg::Dev][..]),
        (true, &[Dg::Icc, Dg::Out, Dg::Dn4, Dg::Dev][..]),
    ] {
        let k = if cmyk { "k" } else { "g" };
        for &kind in kinds {
            let c = case(
                format!("dgc-page-{k}-{kind:?}").to_lowercase(),
                dgc_page(cmyk, kind, false, false),
            );
            // `/DefaultCMYK /DeviceCMYK`: valid, gs complains (like `/DefaultRGB /DeviceRGB`).
            out.push(if cmyk && kind == Dg::Dev {
                c.complaint()
            } else {
                c
            });
        }
        let jpx: &[Dg] = if cmyk {
            &[Dg::Icc, Dg::Out, Dg::Dn4]
        } else {
            &[Dg::Icc, Dg::Sep]
        };
        for &kind in jpx {
            let c = case(
                format!("dgc-jpx-{k}-{kind:?}").to_lowercase(),
                dgc_jpx(cmyk, kind, false),
            );
            //
            //
            //
            out.push(if cmyk {
                c
            } else {
                c.standard_as(JPX_GREY, dgc_jpx17_grey(kind))
            });
        }
        // Forms: their own `/Resources` without `/Default*` — by the standard without replacement,
        // gs — the page one; without `/Resources` and with their own — 'matched'.
        out.push(
            case(
                format!("dgc-form-{k}-own"),
                dgc_form(cmyk, true, Some(false), false),
            )
            .standard_as(DR_CLAUSE, dgc_form(cmyk, false, Some(false), true)),
        );
        out.push(case(
            format!("dgc-form-{k}-nores"),
            dgc_form(cmyk, true, None, false),
        ));
        out.push(case(
            format!("dgc-form-{k}-def"),
            dgc_form(cmyk, true, Some(true), false),
        ));
        out.push(case(
            format!("dgc-annot-{k}-own"),
            dgc_annot(cmyk, false, Some(true)),
        ));
        out.push(
            case(
                format!("dgc-annot-{k}-own-none"),
                dgc_annot(cmyk, true, Some(false)),
            )
            .standard_as(DR_CLAUSE, dgc_annot(cmyk, false, Some(false))),
        );
        out.push(case(
            format!("dgc-annot-{k}-nores"),
            dgc_annot(cmyk, true, None),
        ));
        // A Type 3 glyph: gs does not look at its own resources.
        out.push(
            case(
                format!("dgc-glyph-{k}-own-none"),
                dgc_glyph(cmyk, true, Some(false)),
            )
            .standard_as(DR_CLAUSE, dgc_glyph(cmyk, false, Some(false))),
        );
        out.push(case(
            format!("dgc-glyph-{k}-nores"),
            dgc_glyph(cmyk, true, None),
        ));
        // Groups.
        for (label, form, page, own) in [
            ("page", false, true, false),
            ("form-callers", true, true, false),
            ("form-own", true, false, true),
        ] {
            out.push(case(
                format!("dgc-group-{k}-{label}"),
                dgc_group(cmyk, form, page, own),
            ));
        }
        // Overprint: gs = the rule of item 2.
        let op: &[Dg] = if cmyk {
            &[Dg::None, Dg::Icc, Dg::Out, Dg::Dn4]
        } else {
            &[Dg::None, Dg::Icc, Dg::Sep]
        };
        for &kind in op {
            for opm in [0, 1] {
                out.push(case(
                    format!("dgc-op-{k}-{kind:?}-{opm}").to_lowercase(),
                    dgc_op(cmyk, kind, opm, false, true),
                ));
            }
        }
    }
    for (name, pdf, twin) in dgc_masks() {
        let clause = if name.ends_with("-page") {
            MASK_DEFAULT
        } else {
            DR_CLAUSE
        };
        let own_sep = name == "dgc-mask-g-sep-own";
        let c = case(name, pdf);
        out.push(match twin {
            Some(twin) if own_sep => c
                .allowed(DR_CLAUSE, Some(twin))
                .expect(Expect::Match)
                .on_psd(Expect::Allowed(DR_CLAUSE)),
            Some(twin) => c.standard_as(clause, twin),
            None => c,
        });
    }
    // `/DefaultGray /DeviceGray` — gs is silent; Separation without gray — an empty plate.
    out.push(case(
        "dgc-sep-unused",
        dgc_bad(false, SEP_A, "0 0 0 1 k 0 40 20 20 re f", ""),
    ));
    // Invalid ones: drawn as without them with `pdf.content`, equal to gs, which complains.
    //
    for (cmyk, label, value) in [
        (
            false,
            "calrgb",
            "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]",
        ),
        (false, "lab", "[/Lab << /WhitePoint [0.9505 1 1.089] >>]"),
        (false, "indexed", "[/Indexed /DeviceGray 1 <0080>]"),
        (false, "pattern", "/Pattern"),
        (true, "sep", SEP_A),
        (true, "indexed", "[/Indexed /DeviceCMYK 0 <00000000>]"),
        (true, "pattern", "/Pattern"),
        (true, "gray", "/DeviceGray"),
    ] {
        let k = if cmyk { "k" } else { "g" };
        out.push(
            case(
                format!("dgc-bad-{k}-{label}"),
                dgc_bad(cmyk, value, &dg_fill(cmyk), ""),
            )
            .complaint(),
        );
    }
    // The explicit DeviceN twin on a page with the same DeviceN in `/DefaultCMYK`: gs refuses
    // `cs` with a complaint (step 0, `k_dn4`); by the standard the alternate is used as written.
    let explicit = "/X cs 0.2 0.4 0.6 0.1 scn 0 40 20 20 re f";
    out.push(
        case("dgc-dn4-explicit", dgc_bad(true, "dn4", explicit, "/X DN4"))
            .standard_as(ALT_AS_WRITTEN, dgc_no_default(explicit, "/X DN4"))
            .complaint(),
    );
    // A spot colourant with an alternate DeviceCMYK under a PSO `/DefaultCMYK` (the alternate is
    // replaced) and DeviceN (by the standard, as `dgc-dn4-explicit`).
    let spot = "/S [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 \
                0] /C1 [0 0.5 0.75 0] /N 1 >>]";
    let mut d = Doc::default();
    let pso = dg_value(&mut d, true, Dg::Icc).unwrap_or_default();
    out.push(case(
        "dgc-spot-alt-cmyk-icc",
        d.finish(
            b"/S cs 1 sc 10 10 50 50 re f",
            &format!("/ColorSpace << /DefaultCMYK {pso} {spot} >>"),
            (100, 100),
            "",
            "",
        ),
    ));
    let spot_fill = "/S cs 1 sc 10 10 50 50 re f";
    out.push(
        case(
            "dgc-spot-alt-cmyk-dn4",
            dgc_bad(true, "dn4", spot_fill, spot),
        )
        .standard_as(
            ALT_AS_WRITTEN,
            dgc_no_default(&format!("/U cs {spot_fill}"), &format!("{spot} /U DN4")),
        )
        .complaint(),
    );
    out
}

// ---------------------------------------------------------------- A2 without gs (part 2)

/// The own render (recipe profiles): plates, the count of divergences from gs, the texts
/// `render.default_applied`, `pdf.by_standard` `/Default*`.
struct Own {
    hash: String,
    plates: gsref::Rendered,
    differs: u64,
    applied: Vec<String>,
    standard: bool,
}

fn own_render(pdf: &[u8], gs_mode: bool) -> Own {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let mut options = common::gs_options(72);
    options.profiles = common::Set::Gsref.render();
    common::gs_rules(&mut options, gs_mode);
    let r = ifpdf_render::render(&doc, &page, &options).expect("own render");
    let plates = common::to_gsref(&r.plates);
    Own {
        hash: common::plates_hash(&plates),
        plates,
        differs: r.spent.default_gs_differs,
        applied: r
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_render::DEFAULT_APPLIED)
            .map(|w| w.text.clone())
            .collect(),
        standard: r.warnings.iter().any(|w| {
            w.code == ifpdf_content::BY_STANDARD && w.text == ifpdf_content::DEFAULT_RGB_BY_STANDARD
        }),
    }
}

/// Sample of the plate `name` at the point (x, y) of pixels from the top; no such plate — 0.
fn px(r: &gsref::Rendered, name: &[u8], x: u32, y: u32) -> u32 {
    let at = (y * r.width + x) as usize;
    r.plates
        .iter()
        .find(|p| p.name == name)
        .map_or(0, |p| match &p.ink {
            gsref::Samples::U8(v) => u32::from(v[at]),
            gsref::Samples::U16(v) => u32::from(v[at]),
        })
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Hash of the process plates.
fn process_hash(r: &gsref::Rendered) -> String {
    let mut r = r.clone();
    r.plates.retain(|p| PROCESS.contains(&p.name.as_slice()));
    common::plates_hash(&r)
}

/// A note is expected for ICCBased and CalGray, except for an ICCBased of the output profile.
fn noted(kind: Dg) -> bool {
    matches!(kind, Dg::Icc | Dg::Cal)
}

#[test]
fn gray_cmyk_places_equal_twin() {
    // The engine = the own render of the twin `/X cs`: the places of the page and JPX, both modes;
    // the note — once per page and key, the text byte for byte.
    for (cmyk, kinds) in [
        (false, &[Dg::Icc, Dg::Cal, Dg::Sep, Dg::Dev][..]),
        (true, &[Dg::Icc, Dg::Out, Dg::Dn4, Dg::Dev][..]),
    ] {
        let key = if cmyk {
            ifpdf_content::DefaultKey::Cmyk
        } else {
            ifpdf_content::DefaultKey::Gray
        };
        let none = own_render(&dgc_page(cmyk, Dg::None, false, true), false).hash;
        for &kind in kinds {
            let name = format!("{kind:?} cmyk={cmyk}");
            let own = own_render(&dgc_page(cmyk, kind, false, true), false);
            let twin = own_render(&dgc_page(cmyk, kind, true, true), false);
            assert_eq!(own.hash, twin.hash, "{name}: ≠ the twin");
            // The gs mode — against the gs mode of the twin: the stroke in it by the gs rule.
            assert_eq!(
                own_render(&dgc_page(cmyk, kind, false, true), true).hash,
                own_render(&dgc_page(cmyk, kind, true, true), true).hash,
                "{name}: gs mode"
            );
            assert_eq!((own.differs, own.standard), (0, false), "{name}: count");
            if matches!(kind, Dg::Icc | Dg::Cal | Dg::Sep | Dg::Dn4) {
                assert_ne!(own.hash, none, "{name}: no replacement");
            }
            let want: Vec<String> = if noted(kind) {
                vec![ifpdf_render::default_applied_text(key).into()]
            } else {
                Vec::new()
            };
            assert_eq!(own.applied, want, "{name}: note");
        }
        // JPX: `colr` 12 is replaced, `colr` 17 is not (step 0, `jpx_*`).
        let jpx: &[Dg] = if cmyk {
            &[Dg::Icc, Dg::Out, Dg::Dn4]
        } else {
            &[Dg::Icc, Dg::Sep]
        };
        let plain = process_hash(&own_render(&dgc_jpx(cmyk, Dg::None, false), false).plates);
        for &kind in jpx {
            let own = own_render(&dgc_jpx(cmyk, kind, false), false);
            // The colourants of a Separation `/DefaultGray` are registered on entry (an empty
            // plate) — for gray the process ones are compared.
            let (got, want) = if cmyk {
                (own.hash, own_render(&dgc_jpx(cmyk, kind, true), false).hash)
            } else {
                (process_hash(&own.plates), plain.clone())
            };
            assert_eq!(got, want, "JPX {kind:?} cmyk={cmyk}");
            let note = cmyk && kind == Dg::Icc;
            assert_eq!(own.applied.len(), usize::from(note), "JPX {kind:?}: note");
        }
    }
}

/// A 1-channel JPX whose only `colr` box is EnumCS 19 reads as DeviceGray (ISO 32000-2 §7.4.9),
/// which a `/DefaultGray` that is not the output profile replaces (§8.6.5.6): the same samples
/// tagged `/DefaultGray`, with its note (`colr` 17 is not replaced:
/// [`gray_cmyk_places_equal_twin`]).
#[test]
fn jpx_gray_fallback_takes_gray_default_space() {
    let mut jab = JPX17.to_vec();
    let at = jab.windows(5).position(|w| w == b"colr\x01").expect("colr");
    assert_eq!(jab[at + 7..at + 11], 17u32.to_be_bytes());
    jab[at + 7..at + 11].copy_from_slice(&19u32.to_be_bytes());
    let page = |kind, twin| own_render(&dg_jpx_page(&jab, (37, 23), false, kind, twin), false);
    let own = page(Dg::Icc, false);
    assert_eq!(own.hash, page(Dg::Icc, true).hash, "≠ the twin");
    assert_ne!(own.hash, page(Dg::None, false).hash, "no replacement");
    let note = ifpdf_render::default_applied_text(ifpdf_content::DefaultKey::Gray);
    assert_eq!(own.applied, [note], "note");
}

#[test]
fn default_applied_once_per_page_and_key() {
    // The note `render.default_applied` — once per page and key: `/Default*` ICCBased of the page
    // and an own ICCBased of a form — two different spaces of one key on one page, one note; both
    // modes.
    for cmyk in [false, true] {
        let key = if cmyk {
            ifpdf_content::DefaultKey::Cmyk
        } else {
            ifpdf_content::DefaultKey::Gray
        };
        let pdf = dgc_form(cmyk, true, Some(true), false);
        for gs_mode in [false, true] {
            assert_eq!(
                own_render(&pdf, gs_mode).applied,
                [ifpdf_render::default_applied_text(key)],
                "cmyk={cmyk}, gs mode {gs_mode}"
            );
        }
    }
}

/// A page group `/CS Device*`, `/Default*` ICCBased that is not the output one on the page
/// (`page`); on the page only `1 0 0 rg` with `ca` 0.5: the Device space of the key is not
/// selected, the replacement is only at the `/CS` of the group (scene `s149r2_grp_note`).
///
fn dgc_group_rgb(cmyk: bool, page: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, dev) = dg_key(cmyk);
    let pres = if page {
        let v = dg_value(&mut d, cmyk, Dg::Icc).unwrap_or_default();
        format!("/ColorSpace << /{key} {v} >>")
    } else {
        String::new()
    };
    d.finish(
        b"q /T gs 1 0 0 rg 0 40 20 20 re f Q",
        &format!("{pres} /ExtGState << /T << /ca 0.5 >> >>"),
        (200, 100),
        &format!("/Group << /S /Transparency /CS {dev} >>"),
        "",
    )
}

#[test]
fn default_applied_on_group_space() {
    // The replacement of the group's `/CS` is an application of `/Default*` (ISO 32000-2, Table
    // 145, `CS`): the note `render.default_applied` once per key, both modes — for the page group
    // (`/Default*` of the page) and for the form group (`/Default*` of the caller, step 0 of part
    // 2). The own `/Default*` of a form does not replace its `/CS` — no note.
    //
    for cmyk in [false, true] {
        let key = if cmyk {
            ifpdf_content::DefaultKey::Cmyk
        } else {
            ifpdf_content::DefaultKey::Gray
        };
        let note = [ifpdf_render::default_applied_text(key)];
        let page = dgc_group_rgb(cmyk, true);
        for gs_mode in [false, true] {
            assert_eq!(
                own_render(&page, gs_mode).applied,
                note,
                "cmyk={cmyk}, gs mode {gs_mode}: page group"
            );
            assert_eq!(
                own_render(&dgc_group(cmyk, true, true, false), gs_mode).applied,
                note,
                "cmyk={cmyk}, gs mode {gs_mode}: form group"
            );
            assert!(
                own_render(&dgc_group(cmyk, true, false, true), gs_mode)
                    .applied
                    .is_empty(),
                "cmyk={cmyk}, gs mode {gs_mode}: own /Default* of the form"
            );
        }
        // The replacement is visible: blending `ca` 0.5 in the `/Default*` profile (step 0, scenes
        // `grp_page_*`).
        assert_ne!(
            own_render(&page, false).hash,
            own_render(&dgc_group_rgb(cmyk, false), false).hash,
            "cmyk={cmyk}: no /CS replacement"
        );
    }
}

/// A spot colourant SpotB with an alternate DeviceCMYK, `1 sc` in (0…20, 40…60), under a
/// `/DefaultCMYK` of the page of kind `page`: on the page or (`form`) in a form with its own
/// `/Resources` without `/Default*` (scenes `s149r2_note_spot`, `s149r2_note_spot_form`,
/// `s149p2f_spotdn_form`).
fn dgc_spot(page: Dg, form: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let dflt = dg_value(&mut d, true, page)
        .map(|v| format!("/DefaultCMYK {v}"))
        .unwrap_or_default();
    let spot = "[/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 0.5 0.75 0] /N 1 >>]";
    let paint = b"/S cs 1 sc 0 40 20 20 re f";
    if form {
        let fx = d.add(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Resources << /ColorSpace \
                 << /S {spot} >> >>"
            ),
            paint,
        ));
        d.finish(
            b"/F Do",
            &format!("/ColorSpace << {dflt} >> /XObject << /F {fx} 0 R >>"),
            (200, 100),
            "",
            "",
        )
    } else {
        d.finish(
            paint,
            &format!("/ColorSpace << {dflt} /S {spot} >>"),
            (200, 100),
            "",
            "",
        )
    }
}

#[test]
fn spot_alternate_not_selected() {
    // The alternate of a spot colourant is replaced only if it is selected (ISO 32000-2 §8.6.5.6);
    // a colourant exists — not selected: under a PSO `/DefaultCMYK` the spot colourant is as
    // without it, no note, no count and no entry — both on the page and in a form with its own
    // `/Resources` without `/Default*` (the gs chain would give PSO, but the alternate is not
    // selected in gs either: SpotB 255).
    for form in [false, true] {
        let none = own_render(&dgc_spot(Dg::None, form), false);
        let pso = own_render(&dgc_spot(Dg::Icc, form), false);
        assert_eq!(pso.hash, none.hash, "form={form}: ≠ without /DefaultCMYK");
        assert_eq!(px(&pso.plates, b"SpotB", 10, 50), 255, "form={form}: SpotB");
        assert!(pso.applied.is_empty(), "form={form}: note");
        assert_eq!(
            (pso.differs, pso.standard),
            (0, false),
            "form={form}: count"
        );
    }
    // The count stays where gs sees otherwise: the `/DefaultCMYK` DeviceN of a page by the gs chain
    // in a form — gs refuses `cs` with the complaint 'error executing PDF token', no spot colourant
    // (measurement `s149p2f_spotdn_form_dn`: A — 0, without `/DefaultCMYK` — SpotB 255); by the
    // standard there is no replacement — SpotB 255, 'by the standard'.
    let dn = own_render(&dgc_spot(Dg::Dn4, true), false);
    assert_eq!(px(&dn.plates, b"SpotB", 10, 50), 255, "DeviceN: SpotB");
    assert!(
        dn.differs > 0 && dn.standard,
        "DeviceN: count {}",
        dn.differs
    );
}

#[test]
fn gs_mode_of_mask_cases() {
    // Six `GS_MODE_ILYA` cases in the gs mode: the outcome is fixed. For an ICCBased of the caller
    // in a mask group the gs chain substitutes, but the luminosity of the mask in the gs mode is
    // without colour management (decision 2026-12-01), and the substitution does not change it (gs
    // differs: K55): the picture is the one without a replacement, no count and no entry. The
    // normal mode gives that picture for `-own` too, by the standard and counted; `-none` it draws
    // as gs, not counted. Separation and DeviceN of the caller in a mask group (like
    // `dr-smask-nores`): substituted by the gs chain and drawn by the standard with the note (ISO
    // 32000-2 §8.6.5.6, §11.6.5.1), as the same space given in the mask group explicitly; the gap
    // to gs: [`gs_mode_is_gs`].
    //
    let masks = dgc_masks();
    for name in GS_MODE_ILYA {
        let Some((_, pdf, _)) = masks.iter().find(|(n, ..)| n == name) else {
            panic!("{name}: no such case");
        };
        if name.ends_with("-page") {
            let explicit = dgc_mask_explicit(name.contains("-k-"));
            assert_eq!(
                own_render(pdf, false).hash,
                own_render(&explicit, false).hash,
                "{name}: normal ≠ the space given in the mask group explicitly"
            );
            let r = mask_page_gs_mode(pdf).unwrap_or_else(|e| panic!("{name}: {e}"));
            let twin = mask_page_gs_mode(&explicit).unwrap_or_else(|e| panic!("{name} twin: {e}"));
            assert_eq!(
                common::plates_hash(&common::to_gsref(&r.plates)),
                common::plates_hash(&common::to_gsref(&twin.plates)),
                "{name}: ≠ the space given in the mask group explicitly"
            );
            assert!(
                r.warnings
                    .iter()
                    .any(|w| w.code == "pdf.by_standard" && w.text.contains("§11.6.5.1")),
                "{name}: {:?}",
                r.warnings
            );
        } else {
            let standard = own_render(pdf, false);
            let gs = own_render(pdf, true);
            let without = own_render(&dgc_mask_unreplaced(name.contains("-k-")), false);
            assert_eq!(gs.hash, without.hash, "{name}: gs mode ≠ no replacement");
            let own = name.ends_with("-own");
            assert_eq!(gs.hash == standard.hash, own, "{name}: gs mode and normal");
            assert_eq!(
                (standard.differs > 0, standard.standard),
                (own, own),
                "{name}: normal"
            );
            assert_eq!((gs.differs, gs.standard), (0, false), "{name}: gs mode");
        }
    }
}

#[test]
fn gray_cmyk_overprint_equals_twin_and_rule() {
    // Under overprint the replacement is like an explicit space: the engine = the twin; the plate
    // numbers — by the rule: an ICCBased that is not the output one and Gray paint all four process
    // plates (as without overprint), the output one at OPM 1 leaves the zero ones alone, DeviceN
    // and Separation — their own colourants; the spot colourant of the background SpotB is always
    // the background.
    let (ax, bx, y) = (10, 50, 50);
    for (cmyk, kinds) in [
        (false, &[Dg::None, Dg::Icc, Dg::Sep][..]),
        (true, &[Dg::None, Dg::Icc, Dg::Out, Dg::Dn4][..]),
    ] {
        for &kind in kinds {
            for opm in [0u8, 1] {
                let name = format!("{kind:?} cmyk={cmyk} OPM {opm}");
                let own = own_render(&dgc_op(cmyk, kind, opm, false, true), false);
                let twin = own_render(&dgc_op(cmyk, kind, opm, true, true), false);
                assert_eq!(own.hash, twin.hash, "{name}: ≠ the twin");
                let plain = own_render(&dgc_op(cmyk, kind, opm, false, false), false).plates;
                let p = &own.plates;
                let bg = |n: &[u8]| px(p, n, 90, y);
                for x in [ax, bx] {
                    assert_eq!(
                        px(p, b"SpotB", x, y),
                        bg(b"SpotB"),
                        "{name}: background spot colourant"
                    );
                    let inks: Vec<&[u8]> = match kind {
                        Dg::Dn4 => vec![b"PA", b"PB", b"PC", b"PD"],
                        Dg::Sep => vec![b"SpotA"],
                        _ => PROCESS.to_vec(),
                    };
                    let kept_zero = cmyk && opm == 1 && matches!(kind, Dg::None | Dg::Out);
                    for ink in inks {
                        let painted = px(&plain, ink, x, y);
                        let want = if kept_zero && painted == 0 {
                            bg(ink)
                        } else {
                            painted
                        };
                        assert_eq!(
                            px(p, ink, x, y),
                            want,
                            "{name}: {} at x {x}",
                            String::from_utf8_lossy(ink)
                        );
                    }
                    if matches!(kind, Dg::Sep) {
                        for ink in PROCESS {
                            assert_eq!(
                                px(p, ink, x, y),
                                bg(ink),
                                "{name}: the process ones are untouched"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn gray_cmyk_by_standard_counts() {
    // A form with its own `/Resources` without `/Default*`: by the standard there is no replacement
    // — the square D (60…80) — DeviceGray 0 → K 255 (or DeviceCMYK K 1 → K 255), count > 0, an
    // entry.
    for cmyk in [false, true] {
        let own = own_render(&dgc_form(cmyk, true, Some(false), false), false);
        assert!(own.differs > 0 && own.standard, "cmyk={cmyk}: count");
        for (x, y) in [(62, 42), (77, 42), (62, 57), (77, 57)] {
            let at = |n: &[u8]| px(&own.plates, n, x, 99 - y);
            assert_eq!(
                [at(b"Cyan"), at(b"Magenta"), at(b"Yellow"), at(b"Black")],
                [0, 0, 0, 255],
                "cmyk={cmyk}: D at ({x}, {y})"
            );
        }
        let gs = own_render(&dgc_form(cmyk, true, Some(false), false), true);
        assert_eq!((gs.differs, gs.standard), (0, false), "gs mode: count");
    }
    // A soft mask group: the default space of the mask's own stream replaces, K 55 or 56 under the
    // mask, none over empty `/Resources`, K 127. gs takes the page's in all three.
    for (label, pdf) in dgc_masks().into_iter().map(|(n, p, _)| (n, p)) {
        if !label.starts_with("dgc-mask-g-") || label.contains("sep") {
            continue;
        }
        let own = own_render(&pdf, false);
        for (x, y) in [(30, 30), (70, 30), (30, 70), (70, 70)] {
            let k = px(&own.plates, b"Black", x, y);
            let want = if label.ends_with("-own") {
                127..=127
            } else {
                55..=56
            };
            assert!(want.contains(&k), "{label}: ({x}, {y}): {k}");
        }
        assert_eq!(
            own.differs > 0,
            !label.ends_with("-none"),
            "{label}: count {}",
            own.differs
        );
    }
    let nodef = dgc_mask(
        &mut Doc::default(),
        false,
        None,
        None,
        "0.5 g",
        "0 0 0 1 k",
        "",
    );
    assert_eq!(px(&own_render(&nodef, false).plates, b"Black", 50, 50), 127);
}

// ---------------------------------------------------------------- assembly

/// A soft mask group with CMYK inside (`dr-mgroup*`), `psdcmyk16`: the nodes of the mask's CMYK
/// profile — without corrections; the check against gs —
/// |Δ| ≤ 2 per plate, the file holds its
/// own hash.
const MASK_CMYK_16: u16 = 2;

/// Families on `tiffsep` at 72 and 300 ppi, `psdcmyk16` only for the first case of the family
/// at 72 ppi.
const TIFFSEP_FAMILIES: [&str; 5] = ["wa", "x", "w", "mm", "d1"];

/// Families at 72 ppi only, except the cases with an image or a shading ([`samples`]) — also
/// at 300 ppi.
const LOW_FAMILIES: [&str; 1] = ["dgc"];

//
//
const LOW_ONLY_FAMILIES: [&str; 1] = ["dr"];

/// Family of a case: its name up to the first `-` (`dr-page-rg` — dr).
fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// The file draws an image (`/Subtype /Image`, inline `BI`) or a shading (`/ShadingType`).
fn samples(pdf: &[u8]) -> bool {
    [&b"/Subtype /Image"[..], b"/ShadingType", b" BI "]
        .iter()
        .any(|m| pdf.windows(m.len()).any(|w| w == *m))
}

/// All cases at 72 ppi and the same ones at 300 ppi (A3), by the axis rules of [`TIFFSEP_FAMILIES`]
/// and [`LOW_FAMILIES`].
fn all() -> Vec<Case> {
    let mut base: Vec<Case> = Vec::new();
    base.extend(winansi());
    base.extend(d1());
    base.extend(mmtype1());
    base.extend(widgets());
    base.extend(xref());
    base.extend(default_rgb());
    base.extend(default_gray_cmyk());
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for mut c in base {
        let fam = family(&c.name).to_string();
        let tiffsep_only = TIFFSEP_FAMILIES.contains(&fam.as_str());
        let first = seen.insert(fam.clone());
        if tiffsep_only && !first {
            c.psd_job = false;
        }
        if LOW_ONLY_FAMILIES.contains(&fam.as_str())
            || (LOW_FAMILIES.contains(&fam.as_str()) && !samples(&c.pdf))
        {
            out.push(c);
            continue;
        }
        let mut hi = case(format!("{}@300", c.name), c.pdf.clone()).at_ppi(300);
        hi.psd_job = !tiffsep_only;
        hi.expect = c.expect;
        hi.psd = c.psd;
        hi.codes = c.codes.clone();
        hi.complaint = c.complaint;
        hi.twin = c.twin.clone();
        //
        if c.name.starts_with("dgc-") {
            hi.counted = c.counted;
        }
        out.push(c);
        out.push(hi);
    }
    out
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
    // After the stand, in the same test: gs — one process at a time.
    gs_mode_is_gs();
}

/// Cases `/DefaultRGB` 'by the standard': gs takes another space. Except `dr-smask-own-none` and
/// `dr-smask-nores`: there the gs mode takes the page DeviceN in a soft mask group and draws it by
/// the standard with the note ([`MASK_DEFAULT`], measurement Sh0.9). An alternate used as written
/// ([`ALT_AS_WRITTEN`]) is by the standard in the gs mode too, and a JPX `colr` 17 ([`JPX_GREY`]) is
/// no case of a default space: its own space differs from gs. The two mask `-page` cases of
/// [`GS_MODE_ILYA`] come in for their gap (drawn by the standard, [`MASK_DEFAULT`]).
fn gs_differs_cases() -> Vec<Case> {
    all()
        .into_iter()
        .filter(|c| {
            let page = GS_MODE_ILYA
                .iter()
                .any(|n| c.name == *n && n.ends_with("-page"));
            (c.name.starts_with("dr-") || c.name.starts_with("dgc-"))
                && !c.name.starts_with("dr-smask-own-none")
                && c.name != "dr-smask-nores"
                && (page || !GS_MODE_ILYA.iter().any(|n| c.name.starts_with(n)))
                && matches!(c.expect, Expect::StandardAs(clause) if clause != ALT_AS_WRITTEN && clause != JPX_GREY)
        })
        .collect()
}

/// The render of a mask `-page` case of [`GS_MODE_ILYA`] in the gs mode at 72 ppi (recipe
/// profiles).
fn mask_page_gs_mode(pdf: &[u8]) -> Result<ifpdf_render::Rendered, ifpdf_render::Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let mut options = common::gs_options(72);
    options.profiles = common::Set::Gsref.render();
    common::gs_rules(&mut options, true);
    ifpdf_render::render(&doc, &page, &options)
}

/// The own render of a case in the gs mode (`Options::gs_mode`, recipe profiles): the hash of the
/// plates, the divergence count and `pdf.by_standard`.
fn own_gs_mode(c: &Case) -> (String, u64, usize) {
    let doc = common::open(&c.pdf);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let mut options = common::gs_options(c.ppi);
    options.profiles = common::Set::Gsref.render();
    common::gs_rules(&mut options, true);
    let r = ifpdf_render::render(&doc, &page, &options).expect("render in the gs mode");
    let standard = r
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.by_standard")
        .count();
    (
        common::plates_hash(&common::to_gsref(&r.plates)),
        r.spent.default_gs_differs,
        standard,
    )
}

/// A case of [`GS_MODE_SYCC`] against the hash of its gs reference: the own render in the gs mode
/// differs from gs (equal: the gap is stale), equals the own render of the usual mode, counts no
/// divergence of a default space and carries one `pdf.by_standard`, [`JPX_SYCC_DEFAULT`].
fn sycc_gs_mode(c: &Case, gs: &str) -> Result<(), String> {
    let doc = common::open(&c.pdf);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let render = |gs_mode: bool| {
        let mut options = common::gs_options(c.ppi);
        options.profiles = common::Set::Gsref.render();
        common::gs_rules(&mut options, gs_mode);
        let r = ifpdf_render::render(&doc, &page, &options).expect("own render");
        (common::plates_hash(&common::to_gsref(&r.plates)), r)
    };
    let ((usual, _), (own, r)) = (render(false), render(true));
    if own == gs {
        return Err("by the standard, but = gs: stale".into());
    }
    if own != usual {
        return Err(format!("gs mode {own} ≠ usual mode {usual}"));
    }
    if r.spent.default_gs_differs != 0 {
        return Err(format!("count {}", r.spent.default_gs_differs));
    }
    let notes: Vec<&str> = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.as_str())
        .collect();
    if notes != [JPX_SYCC_DEFAULT] {
        return Err(format!("pdf.by_standard {notes:?}"));
    }
    Ok(())
}

/// The gs mode = gs: for the cases 'by the standard' the own render in the gs mode equals the gs
/// reference `tiffsep` (72 and 300 ppi), without a count and without `pdf.by_standard`. Drawn by
/// the standard here too: the mask `-page` cases of [`GS_MODE_ILYA`] and [`GS_MODE_SYCC`].
///
fn gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cases = gs_differs_cases();
    assert!(!cases.is_empty(), "no cases 'by the standard' /DefaultRGB");
    let cache = common::cache();
    let dir = common::Temp::new("s134-gs-mode");
    let mut errors = Vec::new();
    for c in &cases {
        let input = common::input(&dir.0, &c.name, &c.pdf);
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, c.ppi);
        recipe.profiles = Some(common::Set::Gsref.recipe());
        let reference = match gsref::reference_full(&cache, &input, 1, &recipe) {
            Ok((reference, _)) => reference,
            Err(e) => {
                errors.push(format!("{}: нет эталона gs: {e:?}", c.name));
                continue;
            }
        };
        let gs = common::plates_hash(&reference);
        let (own, differs, standard) = own_gs_mode(c);
        // A mask `-page` case: drawn by the standard with the note, where gs differs (the gap).
        if GS_MODE_ILYA
            .iter()
            .any(|n| c.name == *n && n.ends_with("-page"))
        {
            match mask_page_gs_mode(&c.pdf) {
                Ok(r) if own != gs => eprintln!(
                    "{} @{}: gs mode, by the standard, own ≠ gs: {}",
                    c.name,
                    c.ppi,
                    harness::per_plate(
                        &common::to_gsref(&r.plates),
                        &reference,
                        &gsref::Thresholds::default()
                    )
                ),
                Ok(_) => errors.push(format!("{}: by the standard, but = gs: stale", c.name)),
                Err(e) => errors.push(format!("{}: {e}", c.name)),
            }
            continue;
        }
        // A JPX `colr` 18 case: by the standard in the gs mode too, with its one note (the gap).
        if GS_MODE_SYCC.contains(&c.name.as_str()) {
            if let Err(e) = sycc_gs_mode(c, &gs) {
                errors.push(format!("{} @{}: {e}", c.name, c.ppi));
            }
            continue;
        }
        if own != gs || differs != 0 || standard != 0 {
            errors.push(format!(
                "{} @{}: режим gs {own} ≠ gs {gs} или счёт {differs}, pdf.by_standard {standard}",
                c.name, c.ppi
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "gs mode /DefaultRGB: {} of {} wrong:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
    eprintln!(
        "gs mode /DefaultRGB = gs: {} of {}",
        cases.len(),
        cases.len()
    );
}
