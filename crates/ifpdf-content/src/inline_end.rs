//! Where the coded data of a filtered inline image end: at the end-of-data code of their first
//! filter, the coding of the bytes in the file (ISO 32000-2, 8.9.7: the data are treated as those of
//! a stream; 7.3.8.2: "an explicit end-of-data (EOD) marker delimits the extent of the data"). gs
//! reads them so.
use hayro_ccitt::{DecodeSettings, Decoder, DecoderContext, EncodingMode};
use ifpdf_cos::filter::{Filter, Params, coded_end};
use ifpdf_cos::lexer::{boundary, whitespace};
use ifpdf_model::{Dict, Object};

use crate::content::inline_get;
use crate::image::{DictKeys, Shape, check_dict};
use crate::read::number;

/// What the walks of one content stream may read and inflate in all: the data of two images overlap
/// only behind a `BI` that [`is_image`] does not see, so ordinary content does not come near.
pub(crate) const WALKS: usize = 1 << 28;

/// The bytes a walk reads and inflates for a unit of [`crate::Limits::work`].
pub(crate) const WALKED_PER_WORK: u64 = 32;

/// The keys of an inline image dictionary (ISO 32000-2, Table 91).
const KEYS: [&[u8]; 21] = [
    b"BPC",
    b"BitsPerComponent",
    b"CS",
    b"ColorSpace",
    b"D",
    b"Decode",
    b"DP",
    b"DecodeParms",
    b"F",
    b"Filter",
    b"H",
    b"Height",
    b"IM",
    b"ImageMask",
    b"Intent",
    b"I",
    b"Interpolate",
    b"L",
    b"Length",
    b"W",
    b"Width",
];

/// Whether the token `BI` at `at` begins an inline image: after optional white-space the token `ID`
/// or a key of Table 91 follows, so that `BI` inside coded data rarely counts.
pub(crate) fn is_image(bytes: &[u8], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|prior| bytes.get(prior));
    if !before.is_none_or(|byte| boundary(*byte)) {
        return false;
    }
    let after = bytes.get(at + 2..).unwrap_or_default();
    let white = after.iter().take_while(|byte| whitespace(**byte)).count();
    let next = after.get(white..).unwrap_or_default();
    // The first word of `next`; the longest key has 16 bytes.
    let word = |next: &'_ [u8]| next.iter().take(17).take_while(|b| !boundary(**b)).count();
    match next.strip_prefix(b"/") {
        Some(name) => (name.get(..word(name))).is_some_and(|name| KEYS.contains(&name)),
        // `BIID` is one word.
        None => white > 0 && next.get(..word(next)) == Some(b"ID"),
    }
}

/// The coding of the bytes in the file, where a walk knows its end: not JPXDecode and JBIG2Decode
/// (8.9.7: not for inline images), nor an unknown filter.
pub(crate) enum Coding {
    Bytes(Filter),
    Dct,
    Ccitt,
}

impl Coding {
    /// The first filter of the dictionary of an inline image, without null entries.
    pub(crate) fn of(dict: &Dict) -> Option<Self> {
        let name = match inline_get(dict, b"F", b"Filter")? {
            Object::Array(items) => items.first()?,
            filter => filter,
        };
        let Object::Name(name) = name else {
            return None;
        };
        Some(match name.as_bytes() {
            b"DCTDecode" | b"DCT" => Self::Dct,
            b"CCITTFaxDecode" | b"CCF" => Self::Ccitt,
            name => Self::Bytes(Filter::from_name(name)?),
        })
    }

    /// RunLengthDecode, LZWDecode and the ASCII filters: a walk is cheaper than the decoder, which
    /// refuses bytes after the end-of-data code, so these are no data. The decoders of the other codings
    /// say themselves what they make of such bytes, and a walk costs as much as they do.
    pub(crate) fn is_bytewise(&self) -> bool {
        matches!(self, Self::Bytes(filter) if *filter != Filter::Flate)
    }

    /// The byte of `data` after the end-of-data code. `ends`: `EI` follows this place after optional
    /// white-space. `work` pays the bytes read and the output, and bounds both. `None`: no such code,
    /// data the decoder refuses, or `work` spent.
    pub(crate) fn end(
        &self,
        dict: &Dict,
        data: &[u8],
        work: &mut usize,
        ends: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        let params = match inline_get(dict, b"DP", b"DecodeParms") {
            Some(Object::Array(items)) => items.first(),
            params => params,
        };
        let params = match params {
            None | Some(Object::Null) => None,
            Some(Object::Dict(params)) => Some(params),
            Some(_) => return None,
        };
        match self {
            Self::Bytes(filter) => {
                let early_change = *filter != Filter::Lzw || int(params, b"EarlyChange", 1)? != 0;
                coded_end(*filter, Params { early_change }, data, work)
            }
            Self::Dct => dct_end(data, work),
            Self::Ccitt => ccitt_end(dict, params, data, work, ends),
        }
    }
}

/// An integer of a parameter dictionary, `default` for an absent key or null; `None`: another value.
fn int(params: Option<&Dict>, key: &[u8], default: i64) -> Option<i64> {
    match params.and_then(|params| params.get(key)) {
        None | Some(Object::Null) => Some(default),
        Some(value) => number(value)
            .filter(|value| value.fract() == 0.0 && value.abs() < 9.0e15)
            .map(|value| value as i64),
    }
}

/// The same for a boolean.
fn flag(params: Option<&Dict>, key: &[u8], default: bool) -> Option<bool> {
    match params.and_then(|params| params.get(key)) {
        None | Some(Object::Null) => Some(default),
        Some(Object::Bool(value)) => Some(*value),
        Some(_) => None,
    }
}

/// The byte after the marker EOI (ITU-T T.81, B.1): marker segments by their length, a scan up to
/// the marker after it. A second SOI and a marker outside the interchange format have no end.
fn dct_end(data: &[u8], work: &mut usize) -> Option<usize> {
    let data = data.get(..(*work).min(data.len())).unwrap_or(data);
    let mut at = 0;
    let end = jpeg_end(data, &mut at);
    *work -= at.min(data.len());
    end
}

fn jpeg_end(data: &[u8], at: &mut usize) -> Option<usize> {
    if !data.starts_with(b"\xff\xd8") {
        return None;
    }
    *at = 2;
    loop {
        if data.get(*at)? != &0xff {
            return None;
        }
        // A marker may have fill bytes FF before it.
        let marker = loop {
            *at += 1;
            match *data.get(*at)? {
                0xff => {}
                marker => break marker,
            }
        };
        *at += 1;
        match marker {
            0xd9 => return Some(*at),
            // SOF, DHT, DAC; SOS, DQT, DNL, DRI; APPn; COM.
            0xc0..=0xc7 | 0xc9..=0xcf | 0xda..=0xdd | 0xe0..=0xef | 0xfe => {}
            _ => return None,
        }
        let length = data.get(*at..)?.first_chunk::<2>()?;
        let length = usize::from(u16::from_be_bytes(*length));
        if length < 2 {
            return None;
        }
        *at += length;
        if marker == 0xda {
            loop {
                let rest = data.get(*at..)?;
                *at += rest
                    .iter()
                    .position(|byte| *byte == 0xff)
                    .unwrap_or(rest.len());
                match data.get(*at + 1)? {
                    // A stuffed byte, RSTn.
                    0x00 | 0xd0..=0xd7 => *at += 2,
                    _ => break,
                }
            }
        }
    }
}

/// The rows of a walk over CCITT data.
struct Count(usize);

impl Decoder for Count {
    fn push_row(&mut self, _: &[u32]) {
        self.0 += 1;
    }
}

/// The end of CCITT data (ISO 32000-2, 7.4.6, Table 11): under `/EndOfBlock true` the end-of-block
/// code, wherever it stands, if `EI` follows it; else the rows the decoder takes, with an end-of-block
/// code after them.
fn ccitt_end(
    dict: &Dict,
    params: Option<&Dict>,
    data: &[u8],
    work: &mut usize,
    mut ends: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let columns = u32::try_from(int(params, b"Columns", 1728)?).ok()?;
    let row_bytes = columns.div_ceil(8) as usize;
    let settings = DecodeSettings {
        columns,
        rows: 0,
        end_of_block: true,
        end_of_line: flag(params, b"EndOfLine", false)?,
        rows_are_byte_aligned: flag(params, b"EncodedByteAlign", false)?,
        encoding: match int(params, b"K", 0)? {
            ..0 => EncodingMode::Group4,
            0 => EncodingMode::Group3_1D,
            _ => EncodingMode::Group3_2D,
        },
        strict: true,
    };
    // `rows`: `None` for as many as `work` allows.
    let mut walk = |rows: Option<u32>| {
        // The two lists of changes of a row, 4 bytes a column each, are held at a time.
        if row_bytes == 0 || row_bytes.saturating_mul(64) > *work {
            return None;
        }
        let most = u32::try_from(*work / row_bytes).unwrap_or(u32::MAX);
        let rows = rows.unwrap_or(most);
        if rows == 0 || rows > most {
            return None;
        }
        let data = data.get(..(*work).min(data.len())).unwrap_or(data);
        let mut count = Count(0);
        let mut context = DecoderContext::new(DecodeSettings { rows, ..settings });
        let end = hayro_ccitt::decode(data, &mut count, &mut context).ok();
        let output = count.0.saturating_mul(row_bytes);
        *work = work.saturating_sub(end.unwrap_or(data.len()).saturating_add(output));
        end
    };
    let block = flag(params, b"EndOfBlock", true)?;
    if block && let Some(end) = walk(None).filter(|end| ends(*end)) {
        return Some(end);
    }
    let height = match inline_get(dict, b"H", b"Height")? {
        Object::Int(height) => u32::try_from(*height).ok()?,
        _ => return None,
    };
    let rows = u32::try_from(int(params, b"Rows", 0)?).unwrap_or(0);
    walk(Some(if !block && rows > 0 {
        rows.min(height)
    } else {
        height
    }))
}

/// The data length of an inline image without a filter is the interpreter's count (`ops.rs`,
/// `inline_image`): the rules E8, E9 (stencil mask), E12 (no `/CS` means DeviceRGB), the values
/// after `check_dict`, `H · ⌈W · components · BPC / 8⌉`. With a filter, with a space refusal or
/// unknown sizes, `None` (the end is looked up by `EI`). `space` is the components of the value of
/// `/CS`. The multiplications are checked: an
/// overflow gives `None`.
pub(crate) fn inline_length(dict: &Dict, space: &dyn Fn(&Object) -> Option<usize>) -> Option<u128> {
    let filter = inline_get(dict, b"F", b"Filter");
    let filtered = filter.is_some();
    let jpx = match filter {
        Some(Object::Name(name)) => name.as_bytes() == b"JPXDecode",
        Some(Object::Array(items)) => items
            .iter()
            .rev()
            .find_map(|item| match item {
                Object::Name(name) => Some(name),
                _ => None,
            })
            .is_some_and(|name| name.as_bytes() == b"JPXDecode"),
        _ => false,
    };
    let image_mask = matches!(
        inline_get(dict, b"IM", b"ImageMask"),
        Some(Object::Bool(true))
    );
    let width = inline_get(dict, b"W", b"Width");
    let height = inline_get(dict, b"H", b"Height");
    let bits = inline_get(dict, b"BPC", b"BitsPerComponent");
    let mask = inline_get(dict, b"Mask", b"Mask");
    let cs = inline_get(dict, b"CS", b"ColorSpace");
    let both = image_mask && cs.is_some();
    let bpc_one = bits.is_none_or(|found| number(found) == Some(1.0));
    let stencil = image_mask && (!both || (bpc_one && mask.is_none()));
    let components = if stencil {
        Some(1usize)
    } else {
        match cs {
            Some(cs) => space(cs),
            // E12: without `/ColorSpace` it is DeviceRGB; for JPX the file gives the space.
            None if !jpx => Some(3),
            None => None,
        }
    };
    let items = |object: &Object| -> Vec<Option<f64>> {
        match object {
            Object::Array(items) => items.iter().map(number).collect(),
            _ => vec![None],
        }
    };
    let keys = DictKeys {
        width,
        height,
        bits,
        decode: inline_get(dict, b"D", b"Decode").map(items),
        key: mask.filter(|m| matches!(m, Object::Array(_))).map(items),
        intent: inline_get(dict, b"Intent", b"Intent"),
        interpolate: inline_get(dict, b"I", b"Interpolate"),
        abbreviated: Vec::new(),
        beside: Vec::new(),
    };
    let checked = check_dict(
        &keys,
        &Shape {
            stencil,
            components,
            jpx,
        },
    );
    let width = width.and_then(number).map(|_| checked.width);
    let height = height.and_then(number).map(|_| checked.height);
    let bpc = if stencil {
        Some(1.0)
    } else {
        checked.bits.map(|b| b as f64)
    };
    match (filtered, width, height, bpc, components) {
        (false, Some(w), Some(h), Some(b), Some(c))
            if w >= 0.0 && h >= 0.0 && b > 0.0 && w < 1e15 && h < 1e15 =>
        {
            let row = (w as u128)
                .checked_mul(c as u128)?
                .checked_mul(b as u128)?
                .div_ceil(8);
            row.checked_mul(h as u128)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::inline_dict;

    /// The end of `data` with the keys `keys`; `EI` is taken to follow the byte `holds`.
    fn end(keys: &str, data: &[u8], holds: usize) -> Option<usize> {
        let dict = inline_dict(keys.as_bytes(), &ifpdf_model::Limits::default()).unwrap();
        let mut work = WALKS;
        Coding::of(&dict)?.end(&dict, data, &mut work, |end| end == holds)
    }

    /// A stuffed byte, a restart marker and a fill byte in the scan; a cut end marker, a second SOI
    /// and a marker without a meaning end nothing.
    #[test]
    fn dct_data_end_at_their_end_marker() {
        let data = b"\xff\xd8\xff\xda\x00\x03\x00\x12\xff\x00\xff\xd0\x34\xff\xff\xd9";
        let more = [&data[..], b" EI \xff\xd9"].concat();
        assert_eq!(end("/F/DCT", &more, 0), Some(data.len()));
        assert_eq!(end("/F/DCT", &data[..data.len() - 1], 0), None);
        assert_eq!(end("/F/DCT", b"\xff\xd8\xff\xd8\xff\xd9", 0), None);
        assert_eq!(end("/F/DCT", b"\xff\xd8\xff\x01\xff\xd9", 0), None);
    }

    /// Eight rows of ITU-T T.6 of 128 columns with their end-of-block code: it ends them past the
    /// height, if `EI` follows; without the code the rows do, those of the height where `/Rows` is
    /// absent.
    #[test]
    fn ccitt_data_end_at_their_block_or_their_rows() {
        let data = b"38\xc9Q\x1e#\xc5 EI \xe2\x223\xf4f\x8e\x00 \x02";
        let keys = |height: usize, more: &str| {
            format!("/F/CCF/H {height}/DP[<</K -1/Columns 128/Rows null{more}>>]")
        };
        let more = [&data[..], b" EI Q"].concat();
        assert_eq!(end(&keys(3, ""), &more, data.len()), Some(data.len()));
        let rows = data.len() - 3;
        let more = [&data[..rows], b"\nEI Q"].concat();
        let fixed = "/EndOfBlock false";
        assert_eq!(end(&keys(8, fixed), &more, 0), Some(rows));
        assert_eq!(end(&keys(8, fixed), &data[..rows - 2], 0), None);
        assert_eq!(end(&keys(8, "/EndOfLine 1"), &more, 0), None);
    }
}
