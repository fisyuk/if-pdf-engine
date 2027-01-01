//! Checks of CIE-based colour spaces shared by the interpreter and the converter: the CalRGB
//! and CalGray dictionary over values already read, the Lab range of an ICC profile and the
//! header of an ICCBased profile stream.
use std::collections::BTreeMap;
use std::sync::Mutex;

use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ErrorKind, ObjId, Value};

use crate::memo::decode_charge;

/// The Lab range of an ICC Lab profile, L\*, a\*, b\*: L\* 0…100, a\* and b\* −128…127 (the
/// PCSLAB encoding, ICC.1:2022 §6.3.4.2, Tables 12 and 13). An ICCBased Lab `/Range` that differs
/// from it is read with it.
pub const LAB_RANGE: [(f32, f32); 3] = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];

/// The `pdf.content` note of an ICCBased Lab `/Range` that does not match the Lab range of the
/// profile (ISO 32000-2 §8.6.5.5, Table 65 'shall match'): the space reads with [`LAB_RANGE`].
///
pub const ICC_LAB_RANGE_NOTE: &str = "ICCBased Lab: /Range does not match the profile (ISO 32000-2 §8.6.5.5, Table 65): read with the Lab range of the profile";

/// The `pdf.content` note of an ICCBased `/Range` other than [0 1] per component over a Gray, RGB
/// or CMYK profile, or over a Device space taken for one that is not processed (ISO 32000-2
/// 8.6.5.5, Table 65: the values "shall match the information in the ICC profile").
pub const ICC_RANGE_NOTE: &str = "ICCBased: /Range does not match the profile (ISO 32000-2 8.6.5.5, Table 65): an image reads without it, a colour is clamped to it";

/// The `pdf.content` note of an ICCBased `/Range` that gives no 2·N numbers (ISO 32000-2 Table 65):
/// the default, [0 1] per component, stands.
pub const ICC_RANGE_SHORT_NOTE: &str =
    "ICCBased: /Range is not 2·N numbers, read as absent (ISO 32000-2 8.6.5.5, Table 65)";

/// What the samples of an image in an ICCBased space stand for, so its default `/Decode` and the
/// clamp of its numbers (ISO 32000-2 8.6.5.5, Table 65). The profile stream's header names no
/// more than the data space, so the colour conversion answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IccNumbers {
    /// [0 1] per component whatever the `/Range`: a processed Gray, RGB or CMYK profile, or a Device
    /// space in place of one that is not processed.
    Unit,
    /// [`LAB_RANGE`]: a processed Lab profile.
    Lab,
    /// The `/Range` of the space: the numbers are those of the `/Alternate`, not a Device space,
    /// taken in place of a profile that is not processed.
    Range,
}

/// The points of a CalRGB or CalGray dictionary that passes [`cal_check`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalPoints {
    /// `/WhitePoint`; `None`: a CalGray without one, read with the D50 white point by the caller
    /// (gs draws it so, the table cell `col.fill.calgray_nowp`).
    pub white: Option<[f32; 3]>,
    /// `/BlackPoint`, 0 0 0 where absent (Tables 62, 63).
    pub black: [f32; 3],
}

/// A fault of a CalRGB or CalGray dictionary (ISO 32000-2 Tables 62, 63): broken input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalFault {
    /// A CalRGB without `/WhitePoint` (Table 63: required).
    NoWhite,
    /// `/WhitePoint` not of three numbers (Tables 62, 63).
    White,
    /// `/BlackPoint` not of three numbers (Tables 62, 63).
    Black,
    /// `/Matrix` of a CalRGB not of nine numbers (Table 63).
    Matrix,
    /// `/Gamma` of a CalRGB not of three numbers (Table 63).
    Gamma,
}

impl CalFault {
    /// The text of the fault, naming its table.
    pub fn text(self) -> &'static str {
        match self {
            CalFault::NoWhite => "CalRGB without /WhitePoint (ISO 32000-2 Table 63: required)",
            CalFault::White => {
                "CalRGB or CalGray: /WhitePoint is not made of three numbers (ISO 32000-2 Tables 62, 63)"
            }
            CalFault::Black => {
                "CalRGB or CalGray: /BlackPoint is not made of three numbers (ISO 32000-2 Tables 62, 63)"
            }
            CalFault::Matrix => {
                "CalRGB: /Matrix is not made of nine numbers (ISO 32000-2 Table 63)"
            }
            CalFault::Gamma => "CalRGB: /Gamma is not made of three numbers (ISO 32000-2 Table 63)",
        }
    }

    /// The note of a paint whose colour space has the fault: nothing of that colour is drawn.
    pub fn note(self) -> &'static str {
        match self {
            CalFault::NoWhite => {
                "CalRGB without /WhitePoint (ISO 32000-2 Table 63: required): the object is not drawn"
            }
            CalFault::White => {
                "CalRGB or CalGray: /WhitePoint is not made of three numbers (ISO 32000-2 Tables 62, 63): the object is not drawn"
            }
            CalFault::Black => {
                "CalRGB or CalGray: /BlackPoint is not made of three numbers (ISO 32000-2 Tables 62, 63): the object is not drawn"
            }
            CalFault::Matrix => {
                "CalRGB: /Matrix is not made of nine numbers (ISO 32000-2 Table 63): the object is not drawn"
            }
            CalFault::Gamma => {
                "CalRGB: /Gamma is not made of three numbers (ISO 32000-2 Table 63): the object is not drawn"
            }
        }
    }
}

/// The check of a CalRGB (`rgb`) or CalGray dictionary over its arrays as read, each `None` where
/// the key is absent or is not an array of numbers: the points, or the first fault in the order
/// `/WhitePoint`, `/BlackPoint`, `/Matrix`, `/Gamma` (Tables 62, 63). A CalGray's `/Gamma` is a
/// number and its dictionary has no `/Matrix`: both are not checked. Pure: no reader, no note.
pub fn cal_check(
    white: Option<&[f32]>,
    black: Option<&[f32]>,
    gamma: Option<&[f32]>,
    matrix: Option<&[f32]>,
    rgb: bool,
) -> Result<CalPoints, CalFault> {
    let white = match white {
        Some(&[x, y, z]) => Some([x, y, z]),
        Some(_) => return Err(CalFault::White),
        None if rgb => return Err(CalFault::NoWhite),
        None => None,
    };
    let black = match black {
        Some(&[x, y, z]) => [x, y, z],
        Some(_) => return Err(CalFault::Black),
        None => [0.0; 3],
    };
    if rgb {
        if matrix.is_some_and(|matrix| matrix.len() != 9) {
            return Err(CalFault::Matrix);
        }
        if gamma.is_some_and(|gamma| gamma.len() != 3) {
            return Err(CalFault::Gamma);
        }
    }
    Ok(CalPoints { white, black })
}

/// The header bytes read from an ICCBased profile stream: the data colour space at bytes 16–19
/// and the profile file signature `acsp` at bytes 36–39 (ICC.1:2022 §7.2.6, §7.2.9).
const HEADER: usize = 40;

/// What the first [`HEADER`] bytes of an ICCBased profile stream say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IccHeader {
    /// A header: bytes 36–39 are `acsp`; the data colour space signature of bytes 16–19 (`GRAY`,
    /// `RGB `, `CMYK`, `Lab ` and any other).
    Header([u8; 4]),
    /// No header: the stream decodes, but is shorter than 40 bytes or bytes 36–39 are not `acsp`.
    NoHeader,
    /// Unknown: a decode error, an image filter or a spent budget (and, for a run that does not
    /// read headers, any stream): the space keeps the reading it had without the header.
    Unknown,
}

impl IccHeader {
    /// The number of components of a header's data colour space: `GRAY` 1, `RGB ` 3, `CMYK` 4;
    /// `None` for another space, no header or unknown.
    pub fn count(self) -> Option<u8> {
        match self {
            IccHeader::Header(space) => match &space {
                b"GRAY" => Some(1),
                b"RGB " => Some(3),
                b"CMYK" => Some(4),
                _ => None,
            },
            IccHeader::NoHeader | IccHeader::Unknown => None,
        }
    }

    /// Whether the header's data colour space is `Lab `.
    pub fn lab(self) -> bool {
        self == IccHeader::Header(*b"Lab ")
    }
}

/// The header of the ICCBased profile stream `profile` in `doc`, decoded within `budget` bytes:
/// a whole decode, the first 40 bytes kept, the decode's warnings dropped. Also what the decode cost,
/// an error too, for the caller's budget: the decoded bytes, the external ones included, or more
/// where the middle of the filter chain is larger than its end or the decode fails.
///
pub fn icc_header(doc: &Document, profile: &Value, budget: usize) -> (IccHeader, usize) {
    let read = read_header(doc, profile, budget);
    (read.header, read.charge)
}

/// One read of a profile's header: [`icc_header`] and what it needed.
#[derive(Clone, Copy, Debug)]
struct HeaderRead {
    header: IccHeader,
    charge: usize,
    /// The least budget under which a read of the same profile gives the same header and charge;
    /// `None`: not known, so the read holds for its own budget alone.
    need: Option<usize>,
}

fn read_header(doc: &Document, profile: &Value, budget: usize) -> HeaderRead {
    let Some(stream) = profile.stream() else {
        return HeaderRead {
            header: IccHeader::Unknown,
            charge: 0,
            need: None,
        };
    };
    let mut work = Work::new(budget);
    let mut head = [0u8; HEADER];
    let mut total = 0usize;
    let decoded = doc.decode(stream, budget, &mut work, |block| {
        if let Some(rest) = head.get_mut(total.min(HEADER)..) {
            let take = rest.len().min(block.len());
            if let (Some(to), Some(from)) = (rest.get_mut(..take), block.get(..take)) {
                to.copy_from_slice(from);
            }
        }
        total = total.saturating_add(block.len());
    });
    let whole = decoded
        .as_ref()
        .ok()
        .filter(|decoded| decoded.image.is_none());
    let external = whole.map_or(0, |decoded| decoded.external);
    let used = budget - work.left();
    let charge = decode_charge(used, total, external, whole.is_some());
    // Half of the bytes read is counted only up to what is left, so a read that took all of its
    // budget may cost more under a larger one. A predictor row over the budget is refused before
    // it is counted: where no byte came out, only the budget itself is known to be enough.
    let limited = decoded
        .as_ref()
        .is_err_and(|error| error.kind == ErrorKind::Limit);
    let kept = !limited && work.left() > 0 && stream.dict.get(b"F").is_none();
    let need = kept.then(|| match total {
        0 => budget,
        _ => used.max(total),
    });
    let header = match decoded {
        Err(_) => IccHeader::Unknown,
        Ok(decoded) if decoded.image.is_some() => IccHeader::Unknown,
        Ok(_) if total < HEADER || head.get(36..HEADER) != Some(b"acsp".as_slice()) => {
            IccHeader::NoHeader
        }
        Ok(_) => match head.get(16..20) {
            Some(&[a, b, c, d]) => IccHeader::Header([a, b, c, d]),
            _ => IccHeader::Unknown,
        },
    };
    HeaderRead {
        header,
        charge,
        need,
    }
}

/// The headers of the profiles read under one interpreter, by profile object: each page run asks
/// here before it reads the profile. A kept read answers only a run that has left what the read
/// needs, at the same charge, so neither the header nor the charge of a run depends on the runs
/// before it or beside it.
#[derive(Debug, Default)]
pub(crate) struct ProfileHeaders {
    read: Mutex<BTreeMap<ObjId, HeaderRead>>,
    /// The profiles decoded.
    #[cfg(test)]
    pub(crate) decodes: std::sync::atomic::AtomicUsize,
}

impl ProfileHeaders {
    /// [`icc_header`] of the profile object `id`. The lock is not held during a decode: two runs
    /// at one time may decode one profile once each.
    pub(crate) fn header(
        &self,
        doc: &Document,
        id: ObjId,
        profile: &Value,
        budget: usize,
    ) -> (IccHeader, usize) {
        let kept = self
            .read
            .lock()
            .ok()
            .and_then(|read| read.get(&id).copied())
            .filter(|kept| kept.need.is_some_and(|need| need <= budget));
        if let Some(kept) = kept {
            return (kept.header, kept.charge);
        }
        #[cfg(test)]
        self.decodes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let found = read_header(doc, profile, budget);
        if found.need.is_some()
            && let Ok(mut read) = self.read.lock()
        {
            read.insert(id, found);
        }
        (found.header, found.charge)
    }
}
