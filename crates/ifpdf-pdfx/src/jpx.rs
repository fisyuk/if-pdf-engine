//! JPEG 2000 images (design "P5", step 5; 15930-7 §6.27, T17): `pdfx.jpx.channels`,
//! `colr_count`, `ciejab`, `depth`, by the `jp2h` boxes and the codestream header
//! (`ifpdf_jpx::read_header`).
//!
//! The images are the printing image XObjects with `JPXDecode` of the object walk
//! ([`crate::walk::Objects::jpx`]). A JPX image without `/ColorSpace` whose `colr` is EnumCS 12
//! (CMYK) without an ICC profile is DeviceCMYK for `pdfx.color.device_space` (§6.27,
//! [`bare_cmyk`]).
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_jpx::{Colr, ErrorKind};
use ifpdf_model::{Body, ObjId};

use crate::facts::Facts;

const CHANNELS: &str = "pdfx.jpx.channels";
const COLR_COUNT: &str = "pdfx.jpx.colr_count";
const CIEJAB: &str = "pdfx.jpx.ciejab";
const DEPTH: &str = "pdfx.jpx.depth";

/// EnumCS of CIEJab, as 15930-7 §6.27 names it.
const ENUM_CIEJAB: u32 = 19;
/// EnumCS of CMYK, as 15930-7 §6.27 names it.
const ENUM_CMYK: u32 = 12;

/// What §6.27 asks of a JPX image, from its header.
#[derive(Clone, Debug)]
pub(crate) struct Summary {
    /// A raw codestream, without the JP2/JPX boxes.
    pub codestream_only: bool,
    /// Components of the codestream.
    pub channels: usize,
    /// The `colr` boxes of `jp2h` in order: the EnumCS of a method 1 box, `None` for
    /// another method.
    pub colr: Vec<Option<u32>>,
    /// Some `colr` box carries an ICC profile (method 2).
    pub icc: bool,
    /// Bit depth of each component, in order.
    pub depths: Vec<u8>,
}

/// The header of one image, or why it cannot be read.
pub(crate) type Read = Result<Summary, (Cause, String)>;

/// Read the header of the image object `id` (once per object: [`Facts::jpx`]).
pub(crate) fn read(facts: &Facts<'_>, id: ObjId) -> Read {
    let file = |reason: String| (Cause::File, reason);
    let parsed = match facts.doc.get(id) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => return Err(file("the object is free".to_string())),
        Err(error) => return Err(file(format!("object: {error}"))),
    };
    let Body::Stream(stream) = &parsed.body else {
        return Err(file("not a stream".to_string()));
    };
    let data = facts.jpx_data(stream)?;
    let header = ifpdf_jpx::read_header(&data, &ifpdf_jpx::Limits::default()).map_err(|error| {
        let cause = match error.kind {
            ErrorKind::Malformed => Cause::File,
            ErrorKind::Unsupported | ErrorKind::Limit | ErrorKind::Usage => Cause::Engine,
        };
        (cause, format!("JPX header: {error}"))
    })?;
    // T17: channels and depth by the `jp2h` boxes (`ihdr`); a raw codestream has none. BPC 255
    // means a depth per channel in `bpcc`, which equals the codestream SIZ (ITU-T T.800
    // I.5.3.2), so those depths come from the codestream.
    let ihdr = header.boxes.ihdr.as_ref();
    let channels = ihdr.map_or(header.components.len(), |ihdr| usize::from(ihdr.components));
    let depths = match ihdr {
        Some(ihdr) if ihdr.bpc != 255 => vec![(ihdr.bpc & 0x7F) + 1; channels],
        _ => header.components.iter().map(|c| c.precision).collect(),
    };
    Ok(Summary {
        codestream_only: header.codestream_only,
        channels,
        colr: header
            .boxes
            .colr
            .iter()
            .map(|colr| match colr {
                Colr::Enumerated(space) => Some(*space),
                Colr::CieLab(_) => Some(14),
                _ => None,
            })
            .collect(),
        icc: header
            .boxes
            .colr
            .iter()
            .any(|colr| matches!(colr, Colr::Icc(_))),
        depths,
    })
}

/// A JPX image without `/ColorSpace` that is DeviceCMYK (§6.27): a `colr` with EnumCS 12
/// and none with an ICC profile.
pub(crate) fn bare_cmyk(summary: &Summary) -> bool {
    summary.colr.contains(&Some(ENUM_CMYK)) && !summary.icc
}

/// Run `problem` on the header of every printing JPX image; a header that cannot be read
/// gives `unchecked` with its cause.
fn each(
    facts: &Facts<'_>,
    out: &mut Collector,
    rule: &'static str,
    problem: fn(&Summary) -> Option<String>,
) {
    let objects = facts.objects();
    if let Some(text) = &objects.unread {
        out.unchecked(rule, text.clone(), Cause::File);
    }
    for &id in &objects.jpx {
        if facts.cancel.is_cancelled() {
            return;
        }
        match facts.jpx(id) {
            Ok(summary) => {
                if let Some(text) = problem(&summary) {
                    let place = Place {
                        object: Some(id),
                        ..Place::default()
                    };
                    out.finding(rule, Level::Error, place, format!("JPX image: {text}"));
                }
            }
            Err((cause, reason)) => out.unchecked(
                rule,
                format!("JPX image {} {}: {reason}", id.num, id.r#gen),
                cause,
            ),
        }
    }
}

/// `pdfx.jpx.channels` (§6.27): 1, 3 or 4 channels.
pub(crate) fn channels(facts: &Facts<'_>, out: &mut Collector) {
    each(facts, out, CHANNELS, |summary| {
        let n = summary.channels;
        (!matches!(n, 1 | 3 | 4)).then(|| format!("{n} channels, not 1, 3 or 4"))
    });
}

/// `pdfx.jpx.colr_count` (§6.27): at most one colour specification box ("the maximum number of
/// colour spaces … shall be 1"). A raw codestream is not the JPX file format §6.27 asks for; with
/// no rule of its own, it is reported here under its own text.
pub(crate) fn colr_count(facts: &Facts<'_>, out: &mut Collector) {
    each(facts, out, COLR_COUNT, |summary| {
        if summary.codestream_only {
            return Some("raw JPEG 2000 codestream, not the JPX file format".to_string());
        }
        let n = summary.colr.len();
        (n > 1).then(|| format!("{n} colour specification (colr) boxes, more than one"))
    });
}

/// `pdfx.jpx.ciejab` (§6.27): no `colr` with EnumCS 19 (CIEJab).
pub(crate) fn ciejab(facts: &Facts<'_>, out: &mut Collector) {
    each(facts, out, CIEJAB, |summary| {
        summary
            .colr
            .contains(&Some(ENUM_CIEJAB))
            .then(|| "a colr box with EnumCS 19 (CIEJab)".to_string())
    });
}

/// `pdfx.jpx.depth` (§6.27): bit depth 1, 8 or 16, the same for every channel.
pub(crate) fn depth(facts: &Facts<'_>, out: &mut Collector) {
    each(facts, out, DEPTH, |summary| {
        let depths = &summary.depths;
        let first = depths.first().copied()?;
        let list = || {
            depths
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        if depths.iter().any(|&depth| depth != first) {
            Some(format!("channel bit depths differ: {}", list()))
        } else if !matches!(first, 1 | 8 | 16) {
            Some(format!("bit depth {first}, not 1, 8 or 16"))
        } else {
            None
        }
    });
}
