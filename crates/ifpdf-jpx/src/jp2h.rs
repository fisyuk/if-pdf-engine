//! Own parsing of JP2 boxes (ISO/IEC 15444-1 = T.800, Annex I): `ihdr`, `colr`, `pclr`, `cmap`,
//! `cdef` inside `jp2h`. The public OpenJPEG API reduces them to `OPJ_CLRSPC_*`. No `unsafe`, no
//! allocations by file numbers beyond the length of the data itself.

use crate::{ChannelDef, Colr, Error, ErrorKind, Palette};

/// The `ihdr` box (I.5.3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ihdr {
    pub height: u32,
    pub width: u32,
    pub components: u16,
    /// BPC: 255 means it differs between components (then `bpcc` is present), otherwise (precision
    /// − 1) | sign << 7.
    pub bpc: u8,
    pub compression: u8,
}

/// The `jp2h` boxes: `colr` by [`Parsed::sort`], the others in file order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub ihdr: Option<Ihdr>,
    pub colr: Vec<Colr>,
    /// The place in `colr` of the file's first box.
    pub colr_first: usize,
    /// PREC and APPROX of each of `colr` (I.5.3.3; T.801, M.11.7.2).
    ranks: Vec<(i8, u8)>,
    pub pclr: Option<Palette>,
    pub cmap: Option<Vec<(u16, u8, u8)>>,
    pub cdef: Vec<ChannelDef>,
    pub has_jp2h: bool,
    pub has_jp2c: bool,
}

/// The JP2 signature (I.5.1).
pub(crate) const SIGNATURE: [u8; 12] = [0, 0, 0, 12, b'j', b'P', b' ', b' ', 13, 10, 0x87, 10];
/// The start of a J2K codestream: SOC and SIZ (T.800, A.4.1, A.5.1).
pub(crate) const SOC_SIZ: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];
/// The bit of Rsiz that says the codestream uses an extension of Part 2 (T.801, Table A.2).
pub(crate) const PART2: u16 = 1 << 15;

/// The rows of a `cdef` or a `cmap` and the `colr` boxes a file may have, at most: a palette has at
/// most 255 columns, their number being one byte (I.5.3.4), and no image that is drawn has more
/// channels. OpenJPEG takes time by the square of the rows of a `cdef`.
const ENTRIES: usize = 255;

/// Refuses `count` entries of the kind `what` over [`ENTRIES`].
fn bounded(count: usize, what: &str) -> Result<(), Error> {
    match count > ENTRIES {
        true => Err(malformed(format!("JP2: more than {ENTRIES} {what}"))),
        false => Ok(()),
    }
}

/// The bound of the rows of a `cdef` box, kept here or not: OpenJPEG takes the first it meets. One
/// too short for its number of rows is not judged.
fn bounded_cdef(body: &[u8]) -> Result<(), Error> {
    bounded(be16(body, 0).map_or(0, usize::from), "cdef rows")
}

/// Rsiz of the codestream: the two bytes after Lsiz of the SIZ segment, which stands right after
/// SOC (T.800, A.5.1), at the start of the `jp2c` body in a JP2. `None`: not found.
pub(crate) fn rsiz(data: &[u8]) -> Option<u16> {
    let stream = if data.starts_with(&SIGNATURE) {
        let top = boxes(data).ok()?;
        top.iter().find(|(kind, _)| kind == b"jp2c")?.1
    } else {
        data
    };
    let siz = stream.strip_prefix(&SOC_SIZ)?;
    be16(siz, 2).ok()
}

impl Parsed {
    /// The `colr` boxes in the order 7.4.9 of ISO 32000-2 asks for, "the highest precedence and best
    /// approximation value": PREC from the highest, then APPROX 1 (accurate) to 4, then 0 (not
    /// said); at a tie the file order (T.801, Tables M.23, M.24).
    fn sort(&mut self) {
        let mut order: Vec<usize> = (0..self.ranks.len()).collect();
        order.sort_by_key(|&at| {
            let (prec, approx) = self.ranks.get(at).copied().unwrap_or_default();
            (std::cmp::Reverse(prec), approx.wrapping_sub(1))
        });
        self.colr = order
            .iter()
            .filter_map(|&at| self.colr.get(at).cloned())
            .collect();
        self.colr_first = order.iter().position(|&at| at == 0).unwrap_or(0);
    }
}

/// Whether an `ftyp` box (I.5.2: BR, MinV, then the CL list) names the brand `jpx ` or `jpxb`,
/// whose files give PREC and APPROX a meaning (T.801, M.11.7.2).
fn extended(ftyp: &[u8]) -> bool {
    let (words, _) = ftyp.as_chunks::<4>();
    (words.iter().enumerate()).any(|(at, word)| at != 1 && matches!(word, b"jpx " | b"jpxb"))
}

fn malformed(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Malformed, text)
}

/// The box type and body.
type Box4<'a> = ([u8; 4], &'a [u8]);

/// Consecutive boxes in `data`: (type, body). Length 0 means to the end of the data; 1 means XLBox.
fn boxes(data: &[u8]) -> Result<Vec<Box4<'_>>, Error> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let lbox = be32(data, pos)? as u64;
        let kind = data
            .get(pos + 4..pos + 8)
            .and_then(|k| <[u8; 4]>::try_from(k).ok())
            .ok_or_else(|| malformed("JP2: box header is truncated"))?;
        let (header, len) = match lbox {
            0 => (8u64, (data.len() - pos) as u64),
            1 => {
                let high = be32(data, pos + 8)? as u64;
                let low = be32(data, pos + 12)? as u64;
                (16, (high << 32) | low)
            }
            2..=7 => {
                return Err(malformed(format!(
                    "JP2: box length {lbox} is less than the header"
                )));
            }
            n => (8, n),
        };
        if len < header {
            return Err(malformed("JP2: box length is less than the header"));
        }
        let end = (pos as u64)
            .checked_add(len)
            .filter(|&e| e <= data.len() as u64)
            .ok_or_else(|| malformed("JP2: box is longer than the data"))?
            as usize;
        let body = data
            .get(pos + header as usize..end)
            .ok_or_else(|| malformed("JP2: box is longer than the data"))?;
        out.push((kind, body));
        if lbox == 0 {
            break;
        }
        pos = end;
    }
    Ok(out)
}

fn be16(b: &[u8], at: usize) -> Result<u16, Error> {
    b.get(at..at + 2)
        .and_then(|x| <[u8; 2]>::try_from(x).ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| malformed("JP2: box is truncated"))
}

fn be32(b: &[u8], at: usize) -> Result<u32, Error> {
    b.get(at..at + 4)
        .and_then(|x| <[u8; 4]>::try_from(x).ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| malformed("JP2: box is truncated"))
}

fn byte(b: &[u8], at: usize) -> Result<u8, Error> {
    b.get(at)
        .copied()
        .ok_or_else(|| malformed("JP2: box is truncated"))
}

/// Parsing a JP2 file after the signature. The codestream is not touched.
pub(crate) fn parse(data: &[u8]) -> Result<Parsed, Error> {
    let mut parsed = Parsed::default();
    let top = boxes(data)?;
    let ftyp = top.iter().find(|(kind, _)| kind == b"ftyp");
    let extended = ftyp.is_some_and(|(_, body)| extended(body));
    match top.first() {
        Some((kind, body)) if kind == b"jP  " && *body == [13, 10, 0x87, 10] => {}
        _ => return Err(malformed("JP2: no signature")),
    }
    for (kind, body) in top.iter().skip(1) {
        match kind {
            b"jp2h" if !parsed.has_jp2h => {
                parsed.has_jp2h = true;
                header(body, &mut parsed)?;
            }
            // OpenJPEG reads these too, once it has a header; a header whose boxes do not read it
            // refuses itself.
            b"jp2h" => {
                for (_, body) in
                    (boxes(body).unwrap_or_default().iter()).filter(|(kind, _)| kind == b"cdef")
                {
                    bounded_cdef(body)?;
                }
            }
            b"cdef" if parsed.has_jp2h => bounded_cdef(body)?,
            b"jp2c" => {
                parsed.has_jp2c = true;
                break;
            }
            _ => {}
        }
    }
    if extended {
        parsed.sort();
    }
    Ok(parsed)
}

fn header(data: &[u8], parsed: &mut Parsed) -> Result<(), Error> {
    for (kind, body) in boxes(data)? {
        if &kind == b"cdef" {
            bounded_cdef(body)?;
        }
        match &kind {
            b"ihdr" => {
                parsed.ihdr = Some(Ihdr {
                    height: be32(body, 0)?,
                    width: be32(body, 4)?,
                    components: be16(body, 8)?,
                    bpc: byte(body, 10)?,
                    compression: byte(body, 11)?,
                });
            }
            b"colr" => {
                bounded(parsed.colr.len() + 1, "colr boxes")?;
                parsed.colr.push(colr(body)?);
                let field = |at: usize| body.get(at).copied().unwrap_or(0);
                parsed.ranks.push((field(1).cast_signed(), field(2)));
            }
            b"pclr" if parsed.pclr.is_none() => parsed.pclr = Some(pclr(body)?),
            b"cmap" if parsed.cmap.is_none() => {
                if body.len() % 4 != 0 {
                    return Err(malformed("JP2: cmap length is not a multiple of 4"));
                }
                bounded(body.len() / 4, "cmap rows")?;
                let mut rows = Vec::with_capacity(body.len() / 4);
                for at in (0..body.len()).step_by(4) {
                    rows.push((be16(body, at)?, byte(body, at + 2)?, byte(body, at + 3)?));
                }
                parsed.cmap = Some(rows);
            }
            b"cdef" if parsed.cdef.is_empty() => {
                let n = be16(body, 0)? as usize;
                let mut rows = Vec::with_capacity(n.min(body.len() / 6));
                for i in 0..n {
                    let at = 2 + 6 * i;
                    rows.push(ChannelDef {
                        index: be16(body, at)?,
                        kind: be16(body, at + 2)?,
                        assoc: be16(body, at + 4)?,
                    });
                }
                parsed.cdef = rows;
            }
            _ => {}
        }
    }
    if let (Some(pclr), Some(cmap)) = (parsed.pclr.as_mut(), parsed.cmap.as_ref()) {
        pclr.cmap = cmap.clone();
    }
    Ok(())
}

fn colr(body: &[u8]) -> Result<Colr, Error> {
    let method = byte(body, 0)?;
    let rest = |at: usize| body.get(at..).map(<[u8]>::to_vec).unwrap_or_default();
    match method {
        1 => match be32(body, 3)? {
            14 => Ok(Colr::CieLab(rest(7))),
            space => Ok(Colr::Enumerated(space)),
        },
        // METH 3, any ICC profile (T.801, `colr` of JPX), holds it as METH 2 does.
        2 | 3 => Ok(Colr::Icc(rest(3))),
        _ => Ok(Colr::Other { method }),
    }
}

fn pclr(body: &[u8]) -> Result<Palette, Error> {
    let entries = be16(body, 0)?;
    let ncols = byte(body, 2)? as usize;
    if entries == 0 || entries > 1024 || ncols == 0 {
        return Err(malformed(
            "JP2: pclr entry count is not 1…1024 or it has no columns",
        ));
    }
    let mut columns = Vec::with_capacity(ncols);
    for i in 0..ncols {
        let b = byte(body, 3 + i)?;
        columns.push(((b & 0x7F) + 1, b & 0x80 != 0));
    }
    let mut values = Vec::with_capacity(entries as usize * ncols);
    let mut pos = 3 + ncols;
    for _ in 0..entries {
        for &(bits, _) in &columns {
            let n = (bits as usize).div_ceil(8);
            if n > 4 {
                return Err(malformed("JP2: pclr column is wider than 32 bits"));
            }
            let raw = body
                .get(pos..pos + n)
                .ok_or_else(|| malformed("JP2: pclr box is truncated"))?;
            values.push(raw.iter().fold(0u32, |acc, &b| (acc << 8) | b as u32));
            pos += n;
        }
    }
    Ok(Palette {
        entries,
        columns,
        values,
        cmap: Vec::new(),
    })
}
