//! Formats 0, 1 and 4 of `txtwrite` (the gs output defects are copied).
//!
use std::io::Write;

use super::collect::Piece;

/// Half away from zero.
fn round(v: f64) -> i64 {
    v.round() as i64
}

/// `c` of formats 0 and 1 (§5).
fn escape(out: &mut Vec<u8>, c: char) {
    match c {
        '<' => out.extend_from_slice(b"&lt;"),
        '>' => out.extend_from_slice(b"&gt;"),
        '&' => out.extend_from_slice(b"&amp;"),
        '"' => out.extend_from_slice(b"&quot;"),
        '\'' => out.extend_from_slice(b"&apos;"),
        ' '..='\u{7f}' => out.push(c as u8),
        _ => {
            let _ = write!(out, "&#x{:x};", u32::from(c));
        }
    }
}

/// A span of formats 0 and 1 with its chars (§5).
pub fn span(out: &mut Vec<u8>, p: &Piece) {
    let (x0, y0) = (p.x0(), p.y0());
    let _ = write!(
        out,
        "<span bbox=\"{} {} {} {}\" font=\"",
        round(x0),
        round(y0),
        round(p.end[0]),
        round(p.end[1])
    );
    out.extend_from_slice(&p.font);
    let size = (p.size * 10_000.0).round() / 10_000.0;
    let _ = writeln!(out, "\" size=\"{size:.4}\">");
    let mut a = x0 as f32;
    for u in &p.units {
        let b = a + u.dx as f32;
        let _ = write!(
            out,
            "<char bbox=\"{} {} {} {}\" c=\"",
            round(f64::from(a)),
            round(y0),
            round(f64::from(b)),
            round(p.end[1])
        );
        escape(out, u.c);
        out.extend_from_slice(b"\"/>\n");
        a = b;
    }
    out.extend_from_slice(b"</span>\n");
}

/// Format 0: the pieces in drawing order.
pub fn format0(pieces: &[Piece]) -> Vec<u8> {
    let mut out = b"<page>\n".to_vec();
    for p in pieces {
        span(&mut out, p);
    }
    out.extend_from_slice(b"</page>\n");
    out
}

/// Format 1: blocks of block lines (§4).
pub fn format1(blocks: &[Vec<Vec<&Piece>>]) -> Vec<u8> {
    let mut out = b"<page>\n".to_vec();
    for block in blocks {
        out.extend_from_slice(b"<block>\n");
        for line in block {
            out.extend_from_slice(b"<line>\n");
            for p in line {
                span(&mut out, p);
            }
            out.extend_from_slice(b"</line>\n");
        }
        out.extend_from_slice(b"</block>\n");
    }
    out.extend_from_slice(b"</page>\n");
    out
}

/// Format 4 (§6): the XML declaration on every page, `c` and `font_name` not escaped.
pub fn format4(pieces: &[Piece]) -> Vec<u8> {
    let mut out = b"<?xml version=\"1.0\"?>\n<page>\n".to_vec();
    for p in pieces {
        let [a, b, c, d] = p.ctm;
        // A Type 3 piece starts at start − end in device pixels, not divided by the `ctm`, and keeps
        // that `y` (`Piece::type3_end`), others at 0, 0; the sum is single precision.
        //
        let start = [p.x0(), p.y0()];
        let at = p.type3_end.unwrap_or(start);
        let mut x = (start[0] - at[0]) as f32;
        let y = start[1] - at[1];
        let ctm = format!("{a:.6} {b:.6} {c:.6} {d:.6} {:.6} {:.6}", at[0], at[1]);
        let _ = write!(
            out,
            "<span ctm=\"{ctm}\" ctm_orig=\"{ctm}\" trm=\"{s:.6} 0.000000 0.000000 {s:.6} 0.000000 0.000000\" len=\"{}\" wmode=\"0\" font_name=\"",
            p.units.len(),
            s = p.size
        );
        out.extend_from_slice(&p.font);
        out.extend_from_slice(b"\">\n");
        for u in &p.units {
            let n = u32::from(u.c);
            let c = if (32..127).contains(&n) && u.c != '"' {
                u.c
            } else {
                '.'
            };
            let _ = writeln!(
                out,
                "<char x=\"{x:.6}\" y=\"{y:.6}\" c=\"{c}\" ucs=\"{n}\" adv=\"{:.6}\"/>",
                u.adv
            );
            x += u.step as f32;
        }
        out.extend_from_slice(b"</span>\n");
    }
    out.extend_from_slice(b"</page>\n");
    out
}
