//! Builders of synthetic PDFs for tests with gs: objects numbered from 1, one page, an xref
//! table. Our own, not shared with `ifpdf-render` (PR5).
#![allow(dead_code)]

/// A document of objects; the object number is its place in the list, from 1.
#[derive(Default)]
pub struct Pdf {
    objects: Vec<Vec<u8>>,
}

impl Pdf {
    /// An object with body `body`; returns the number.
    pub fn obj(&mut self, body: &str) -> usize {
        self.objects.push(body.as_bytes().to_vec());
        self.objects.len()
    }

    /// A stream with dictionary `dict` (without `/Length`) and data `data`.
    pub fn stream(&mut self, dict: &str, data: &str) -> usize {
        let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data.as_bytes());
        body.extend_from_slice(b"\nendstream");
        self.objects.push(body);
        self.objects.len()
    }

    /// A type 2 function: C0 — zeros, C1 — `c1`, N 1.
    pub fn fn2(&mut self, c1: &[f64]) -> usize {
        let c0 = vec!["0"; c1.len()].join(" ");
        let c1: Vec<String> = c1.iter().map(|&c| num(c)).collect();
        self.obj(&format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{}] /N 1 >>",
            c1.join(" ")
        ))
    }

    /// A type 4 function (PostScript calculator) `code` with `inputs` inputs and `outputs` outputs,
    /// all in [0 1].
    pub fn fn4(&mut self, code: &str, inputs: usize, outputs: usize) -> usize {
        let domain = vec!["0 1"; inputs].join(" ");
        let range = vec!["0 1"; outputs].join(" ");
        self.stream(
            &format!("/FunctionType 4 /Domain [{domain}] /Range [{range}]"),
            code,
        )
    }

    /// Separation `/name` with alternate `alternate` and function `function`.
    pub fn sep(&mut self, name: &str, alternate: &str, function: usize) -> usize {
        self.obj(&format!("[/Separation /{name} {alternate} {function} 0 R]"))
    }

    /// A one-page document `w` × `h` pt with content `content` and resources `resources`.
    pub fn page(mut self, content: &str, resources: &str, w: u32, h: u32) -> Vec<u8> {
        let contents = self.stream("", content);
        let pages = self.objects.len() + 2;
        let page = self.obj(&format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 {w} {h}] /Resources {resources} \
             /Contents {contents} 0 R >>"
        ));
        self.obj(&format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"));
        let root = self.obj(&format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::with_capacity(self.objects.len());
        for (k, object) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", self.objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

/// A grid of 4 × 4 pt cells without gaps, up to 32 per row.
pub struct Grid {
    cols: usize,
    rows: usize,
}

const CELL: usize = 4;

impl Grid {
    pub fn new(cells: usize) -> Self {
        let cols = cells.clamp(1, 32);
        Self {
            cols,
            rows: cells.div_ceil(cols).max(1),
        }
    }

    /// The rectangle of cell `i` (without a painting operator).
    pub fn rect(&self, i: usize) -> String {
        let x = (i % self.cols) * CELL;
        let y = (i / self.cols) * CELL;
        format!("{x} {y} {CELL} {CELL} re")
    }

    pub fn width(&self) -> u32 {
        (self.cols * CELL) as u32
    }

    pub fn height(&self) -> u32 {
        (self.rows * CELL) as u32
    }
}

/// A number for PDF: up to 6 digits after the point, without trailing zeros.
pub fn num(x: f64) -> String {
    let text = format!("{x:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".into()
    } else {
        text.into()
    }
}
