//! DCT (measurement M3): the colour is decided by the markers only, decompression — `ifpdf-jpeg`
//! (libjpeg-turbo 3.2.1, as in gs).

use ifpdf_jpeg::{ErrorKind, JpegColor};

use crate::data::Room;

use ifpdf_model::filter::Work;

use crate::{DrawnNote, Error, Limits, Notes, drawn, limit, not_ready, repair};

/// Colour (ISO 32000-1, Table 13): the transform from Adobe APP14; without the marker, the
/// dictionary's `/ColorTransform` (`dict`); without both, 1 for three components and 0 for the
/// others. gs does not read `/ColorTransform`: a known discrepancy (decision 2026-11-29). JFIF
/// and the component numbers are not taken into account.
pub fn color_of(
    components: u8,
    adobe_transform: Option<u8>,
    dict: Option<u8>,
) -> Option<JpegColor> {
    let transform = adobe_transform
        .or(dict)
        .unwrap_or(u8::from(components == 3));
    match (components, transform) {
        (1, _) => Some(JpegColor::Gray),
        (3, 0) => Some(JpegColor::Rgb),
        (3, _) => Some(JpegColor::YCbCr),
        (4, 0) => Some(JpegColor::Cmyk),
        (4, _) => Some(JpegColor::Ycck),
        _ => None,
    }
}

fn limits_of(limits: &Limits) -> ifpdf_jpeg::Limits {
    ifpdf_jpeg::Limits {
        max_output_bytes: limits.image_bytes,
        coefficient_memory: limits.codec_memory,
        max_scans: MAX_SCANS,
    }
}

/// The facade's scan count (R13: 'DCT — facade limits, `max_scans` 500').
const MAX_SCANS: u32 = 500;

/// Marker walk data before decompression.
#[derive(Debug, Default, PartialEq)]
struct Markers {
    /// SOS markers before EOI.
    scans: u64,
    /// The first SOF.
    frame: Option<Frame>,
    /// The number of components `Ns` of the first SOS (ITU-T T.81, B.2.3).
    first_scan: Option<u8>,
    /// A DRI with Ri > 0 before the first SOS (ITU-T T.81, B.2.4.4).
    restart: bool,
}

/// The width, the height and the sampling factors (H, V) of the components from the SOF.
#[derive(Debug, Default, PartialEq)]
struct Frame {
    /// The SOF marker (ITU-T T.81, Table B.1): `C0` baseline, `C1` extended sequential Huffman.
    marker: u8,
    width: u32,
    height: u32,
    sampling: Vec<(u8, u8)>,
}

/// A walk over JPEG markers (ITU-T T.81, B.1): segments with a length; after SOS — entropy data up
/// to the nearest 0xFF followed by neither 0x00, nor RST, nor 0xFF. The scan count — up to EOI or
/// the end of data. Linear in the input.
fn markers(data: &[u8]) -> Markers {
    let mut out = Markers::default();
    let byte = |i: usize| data.get(i).copied();
    let mut pos = 0usize;
    while let Some(start) = data
        .get(pos..)
        .and_then(|t| t.iter().position(|&b| b == 0xFF))
    {
        pos += start + 1;
        // 0xFF fill bytes before a marker.
        while byte(pos) == Some(0xFF) {
            pos += 1;
        }
        let Some(marker) = byte(pos) else { break };
        pos += 1;
        match marker {
            0xD9 => break,
            0x00 | 0x01 | 0xD0..=0xD8 => continue,
            _ => {}
        }
        let (Some(hi), Some(lo)) = (byte(pos), byte(pos + 1)) else {
            break;
        };
        let length = usize::from(u16::from_be_bytes([hi, lo]));
        let segment = data.get(pos + 2..pos + length.max(2)).unwrap_or(&[]);
        if matches!(marker, 0xC0..=0xCF)
            && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
            && out.frame.is_none()
        {
            let get = |i: usize| segment.get(i).copied().unwrap_or(0);
            let height = u32::from(u16::from_be_bytes([get(1), get(2)]));
            let width = u32::from(u16::from_be_bytes([get(3), get(4)]));
            let sampling = (0..usize::from(get(5)))
                .map(|c| {
                    let hv = get(6 + 3 * c + 1);
                    (hv >> 4, hv & 0x0F)
                })
                .collect();
            out.frame = Some(Frame {
                marker,
                width,
                height,
                sampling,
            });
        }
        if marker == 0xDD && out.scans == 0 && segment.get(..2).is_some_and(|ri| ri != [0, 0]) {
            out.restart = true;
        }
        if marker == 0xDA {
            out.scans += 1;
            if out.first_scan.is_none() {
                out.first_scan = segment.first().copied();
            }
        }
        pos += length;
        if marker == 0xDA {
            // Entropy data: 0xFF 0x00 and RST are inside a scan.
            loop {
                let Some(next) = data
                    .get(pos..)
                    .and_then(|t| t.iter().position(|&b| b == 0xFF))
                else {
                    return out;
                };
                pos += next;
                match byte(pos + 1) {
                    Some(0x00 | 0xD0..=0xD7) => pos += 2,
                    Some(0xFF) => pos += 1,
                    _ => break,
                }
            }
        }
    }
    out
}

/// libjpeg's coefficient buffer for multi-scan images (`jdcoefct.c` `jinit_d_coef_controller`,
/// `jdinput.c` `initial_setup`, libjpeg-turbo 3.2.1): per component ⌈W·Hᵢ/(8·Hmax)⌉ ×
/// ⌈H·Vᵢ/(8·Vmax)⌉ blocks, padded to multiples of Hᵢ and Vᵢ, 64 coefficients of 2 bytes each.
fn coefficient_bytes(frame: &Frame) -> u64 {
    let Frame {
        width,
        height,
        sampling,
        ..
    } = frame;
    let hmax = sampling
        .iter()
        .map(|s| u64::from(s.0))
        .max()
        .unwrap_or(1)
        .max(1);
    let vmax = sampling
        .iter()
        .map(|s| u64::from(s.1))
        .max()
        .unwrap_or(1)
        .max(1);
    let round_up = |v: u64, m: u64| v.div_ceil(m.max(1)) * m.max(1);
    sampling
        .iter()
        .map(|&(h, v)| {
            let (h, v) = (u64::from(h), u64::from(v));
            let blocks_w = round_up((u64::from(*width) * h).div_ceil(8 * hmax), h);
            let blocks_h = round_up((u64::from(*height) * v).div_ceil(8 * vmax), v);
            blocks_w.saturating_mul(blocks_h).saturating_mul(128)
        })
        .fold(0u64, u64::saturating_add)
}

/// A frame of several scans (progressive, or a first scan without every component): libjpeg
/// decodes it through the coefficient buffer [`coefficient_bytes`].
fn multi_scan(found: &Markers, frame: &Frame) -> bool {
    let progressive = matches!(frame.marker, 0xC2 | 0xC6 | 0xCA | 0xCE);
    progressive || found.first_scan.map(usize::from) < Some(frame.sampling.len())
}

/// libjpeg's working memory W by the frame: per decoder 32 KiB, and per component of width wᵢ =
/// 8·⌈X·Hᵢ/(8·Hmax)⌉ samples its main buffer of 8·Vᵢ rows (10·Vᵢ when a component is subsampled
/// vertically: the context rows of fancy upsampling) and, when subsampled, an upsampling buffer of
/// Vmax rows of the padded output width; with several scans (progressive, or a first scan without
/// every component) also the coefficient buffer [`coefficient_bytes`]. The band path
/// ([`ifpdf_jpeg::decode_threaded`]: a baseline frame without vertical subsampling, one scan and a
/// DRI) runs up to `threads` decoders at once, each with its own working set. The set of one
/// decoder and whether the bands run: [`Needs::run`] makes W of them.
///
fn working_set(found: &Markers) -> (u64, bool) {
    let Some(frame) = found.frame.as_ref() else {
        return (0, false);
    };
    let hmax = frame
        .sampling
        .iter()
        .map(|s| u64::from(s.0))
        .max()
        .unwrap_or(1)
        .max(1);
    let vmax = frame
        .sampling
        .iter()
        .map(|s| u64::from(s.1))
        .max()
        .unwrap_or(1)
        .max(1);
    let x = u64::from(frame.width);
    let context = frame.sampling.iter().any(|s| u64::from(s.1) < vmax);
    let out_width = x.div_ceil(8 * hmax).saturating_mul(8 * hmax);
    let set = frame
        .sampling
        .iter()
        .map(|&(h, v)| {
            let (h, v) = (u64::from(h).max(1), u64::from(v).max(1));
            let width = x.saturating_mul(h).div_ceil(8 * hmax).saturating_mul(8);
            let rows = if context { 10 * v } else { 8 * v };
            let up = if (h, v) == (hmax, vmax) {
                0
            } else {
                vmax.saturating_mul(out_width)
            };
            width.saturating_mul(rows).saturating_add(up)
        })
        .fold(32 << 10, u64::saturating_add);
    if multi_scan(found, frame) {
        return (set.saturating_add(coefficient_bytes(frame)), false);
    }
    let banded = matches!(frame.marker, 0xC0 | 0xC1)
        && found.restart
        && found.scans == 1
        && frame.sampling.iter().all(|s| s.1 == 1);
    (set, banded)
}

/// What a decode's thread count and working memory W are made of: a record of its rows holds it,
/// since neither is in the record's key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    /// One decoder's working set, its coefficient buffer included ([`working_set`]).
    pub(crate) set: u64,
    /// The bands decode in parallel.
    pub(crate) bands: bool,
    /// The charge of one decode.
    pub(crate) charge: u64,
}

impl Needs {
    /// The threads of a decode asked for `threads` and its W, with `left` of the work after its
    /// first charge. A failed band decodes the image again (`fallback`): the bands run only when
    /// the work left covers that decode, which is charged to the page as the first one.
    pub(crate) fn run(&self, threads: usize, left: u64) -> (usize, u64) {
        let threads = if left < self.charge {
            1
        } else {
            threads.max(1)
        };
        let decoders = if self.bands { threads as u64 } else { 1 };
        (threads, self.set.saturating_mul(decoders))
    }

    /// The thread count that a decode run on `threads` ([`Needs::run`]) is known for alone, `None`
    /// where its charge is known for every count at which the decoders' sets fit `codec_memory`.
    /// On several threads that is so where they fit it at `threads`: whether a band fails then
    /// depends on the data alone, but for a second decode (`again`) of data that decode `clean` as
    /// a whole (a failed allocation). One thread does not tell whether damaged data would be tried
    /// in bands.
    fn bound(&self, threads: usize, codec_memory: u64, clean: bool, again: bool) -> Option<usize> {
        let known = if threads > 1 {
            self.set.saturating_mul(threads as u64) <= codec_memory && !(clean && again)
        } else {
            clean
        };
        (self.bands && !known).then_some(threads)
    }
}

/// The last decode ([`decode`]): what a record of its rows needs of it beside them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ran {
    pub(crate) needs: Needs,
    /// W checked against the room; 0 without a room.
    pub(crate) working: u64,
    /// The one count of several threads its charge is known for, or 1 where it is known for one
    /// thread only; `None` where it is known for every count ([`Needs::bound`]). The first charge
    /// is the charge on one thread always.
    pub(crate) bound: Option<usize>,
    /// It fell back to a second decode: a decode on several threads is charged once more.
    pub(crate) again: bool,
}

/// A facade refusal. `output` — W·H·components by the header: the `need` of the `image_bytes`
/// limit. The facade checks the output limit before decompression; scans — along the way
/// (`max_scans`); the other limits are libjpeg memory (`codec_memory`), `need` — the coefficient
/// buffer `coefficients`. A stop by the room is `memory`, `need` above the room's limit (the
/// codec's count at the refusal is not kept).
fn error_of(
    error: ifpdf_jpeg::Error,
    limits: &Limits,
    output: Option<u64>,
    coefficients: u64,
    room: Option<Room>,
) -> Error {
    match error.kind {
        ErrorKind::Limit if error.message.starts_with(ifpdf_jpeg::ROOM) => {
            let limit_of = room.map_or(u64::MAX, |room| room.limit);
            limit("memory", limit_of.saturating_add(1), limit_of)
        }
        ErrorKind::Limit if error.message.contains("output") => limit(
            "image_bytes",
            output.unwrap_or(limits.image_bytes.saturating_add(1)),
            limits.image_bytes,
        ),
        ErrorKind::Limit if error.message.contains("maximum scans") => {
            limit("max_scans", u64::from(MAX_SCANS) + 1, u64::from(MAX_SCANS))
        }
        ErrorKind::Limit => limit(
            "codec_memory",
            coefficients.max(limits.codec_memory.saturating_add(1)),
            limits.codec_memory,
        ),
        ErrorKind::Unsupported | ErrorKind::Usage => not_ready(format!("DCT: {}", error.message)),
        _ => repair(format!(
            "DCT: stream did not decompress, not drawn: {}",
            error.message
        )),
    }
}

/// Decompression: libjpeg's output rows as one stream, the output size. Before decompression,
/// output × the number of scans is charged to `work` (the page's `image_work`): each libjpeg scan
/// passes through the whole coefficient buffer; more than `max_scans` scans — `Limit max_scans`
/// by the marker count, without decompression. `inline`: the data of an inline image. `threads`:
/// the threads of [`ifpdf_jpeg::decode_threaded`], the same bytes as one; its bands run only when
/// `work` also covers a second decode, which a band that fails costs and which is then charged
/// too.
///
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode(
    data: &[u8],
    transform: Option<u8>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
    inline: bool,
    threads: usize,
    room: Option<Room>,
    ran: &mut Ran,
) -> Result<(Vec<u8>, u32, u32), Error> {
    let lead = lead_before_soi(data);
    let data = data.get(lead..).unwrap_or(data);
    let decoded = decode_jpeg(data, transform, limits, work, notes, threads, room, ran)
        .map_err(|error| undrawn_data(data, inline, error))?;
    if lead > 0 {
        notes.warn(format!(
            "DCT: {lead} bytes before SOI dropped (ISO/IEC 10918-1 Annex B: the data \
             starts with SOI)"
        ));
    }
    Ok(decoded)
}

/// The bytes before SOI that gs drops silently (`s1172_more`, `dct_smask`): data that does not
/// start with `FF` and whose first `FF` is followed by `D8`. Data whose first `FF` is followed by
/// anything else (`FF 00`, `A FF A` before SOI), data without `FF`, and data that starts with
/// `FF` keep their outcome: gs does not draw those. A scan for `FF D8` anywhere would draw `A FF
/// A`, which gs does not.
fn lead_before_soi(data: &[u8]) -> usize {
    if data.first() == Some(&0xFF) {
        return 0;
    }
    match data.iter().position(|b| *b == 0xFF) {
        Some(at) if data.get(at + 1) == Some(&0xD8) => at,
        _ => 0,
    }
}

/// The PNG file signature (ISO/IEC 15948, 5.2; <https://www.w3.org/TR/png-3/#5PNG-file-signature>).
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// The libjpeg message of data with SOI and no image (`JERR_NO_IMAGE`), as the facade gives it.
const NO_IMAGE: &str = "JPEG datastream contains no image";

/// DCT data gs does not draw (a measured gs repair kind is drawn as gs): the page is drawn
/// without the image ([`Error::Drawn`], the G error in `was`).
/// - Data that starts with the PNG signature, is empty, or starts `FF FF D8`, on every path; but
///   PNG or empty data of an inline image stays G (gs paints nothing more of that stream:
///   `inline_after_png`, `inline_after_empty`).
///
/// - K9 (`dct_soi`, `dct_soi_eoi`): data with SOI and no image, for the own data of an image
///   XObject only (`own_only`); an inline image stays G.
///
/// Any other decode failure is not measured as drawn and stays as it was. Non-`FF` bytes before
/// SOI are dropped before decoding ([`lead_before_soi`]).
fn undrawn_data(data: &[u8], inline: bool, error: Error) -> Error {
    let Error::Repair(text) = error else {
        return error;
    };
    let png_or_empty = data.starts_with(&PNG_SIGNATURE) || data.is_empty();
    if (png_or_empty && !inline) || data.starts_with(&[0xFF, 0xFF, 0xD8]) {
        return drawn(text.clone(), Error::Repair(text), false);
    }
    if !inline && data.starts_with(&[0xFF, 0xD8]) && text.contains(NO_IMAGE) {
        return drawn(text.clone(), Error::Repair(text), true);
    }
    Error::Repair(text)
}

#[allow(clippy::too_many_arguments)]
fn decode_jpeg(
    data: &[u8],
    transform: Option<u8>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
    threads: usize,
    room: Option<Room>,
    ran: &mut Ran,
) -> Result<(Vec<u8>, u32, u32), Error> {
    *ran = Ran::default();
    let found = markers(data);
    let coefficients = found.frame.as_ref().map_or(0, coefficient_bytes);
    let header = ifpdf_jpeg::read_header(data, &limits_of(limits))
        .map_err(|e| error_of(e, limits, None, coefficients, room))?;
    let output = u64::from(header.width)
        .saturating_mul(u64::from(header.height))
        .saturating_mul(u64::from(header.components));
    if found.scans > u64::from(MAX_SCANS) {
        return Err(limit("max_scans", found.scans, u64::from(MAX_SCANS)));
    }
    let need = output.saturating_mul(found.scans.max(1));
    let left = work.left() as u64;
    if need > left {
        return Err(limit("image_work", need, left));
    }
    *work = Work::new(work.left() - need as usize);
    if header.precision != 8 {
        return Err(repair(format!(
            "DCT: precision {} bits, not drawn",
            header.precision
        )));
    }
    let color = color_of(header.components, header.adobe_transform, transform)
        .ok_or_else(|| not_ready(format!("DCT: {} components", header.components)))?;
    let (set, bands) = working_set(&found);
    ran.needs = Needs {
        set,
        bands,
        charge: need,
    };
    let (threads, w) = ran.needs.run(threads, work.left() as u64);
    let mut again = false;
    let mut fallback = || again = true;
    let decoded = match room {
        // W by the frame against the room before libjpeg starts, then the room as libjpeg's
        // budget.
        Some(room) => {
            // The facade's output limit, which it checks before libjpeg starts, keeps its kind
            // ahead of the room's.
            if output > limits.image_bytes {
                return Err(limit("image_bytes", output, limits.image_bytes));
            }
            // So does libjpeg's `codec_memory` refusal of the coefficient buffer, which B gave
            // whatever the room.
            let multi = found.frame.as_ref().is_some_and(|f| multi_scan(&found, f));
            if multi && coefficients > limits.codec_memory {
                return Err(limit("codec_memory", coefficients, limits.codec_memory));
            }
            ran.working = w;
            if w > room.left() {
                return Err(limit("memory", room.used.saturating_add(w), room.limit));
            }
            let jpeg = &limits_of(limits);
            ifpdf_jpeg::decode_threaded_in(
                data,
                jpeg,
                Some(color),
                threads,
                room.left(),
                &mut fallback,
            )
            .map(|(decoded, _)| decoded)
        }
        None => ifpdf_jpeg::decode_threaded(
            data,
            &limits_of(limits),
            Some(color),
            threads,
            &mut fallback,
        ),
    };
    if again {
        *work = Work::new(work.left().saturating_sub(need as usize));
    }
    // Before the `?`: a page record counts an image that does not decode too.
    let clean = (decoded.as_ref())
        .is_ok_and(|decoded| decoded.fault.is_none() && decoded.warning_codes.is_empty());
    ran.again = again;
    ran.bound = (ran.needs).bound(threads, limits.codec_memory, clean, again);
    let decoded = decoded.map_err(|e| error_of(e, limits, Some(output), coefficients, room))?;
    let eof = ifpdf_jpeg::warning_code_eof();
    if decoded.warning_codes.contains(&eof) {
        // Truncated data are drawn as decoded on every image route (measures `images`, `ends`,
        // `mask`): gs draws them, silently, wherever the data end after the scan began. The rows
        // of the cut block or MCU row differ from gs where bytes follow the data in the file: gs
        // decodes those too, past `/Length` (ISO 32000-2, 7.3.8.2).
        notes.not_ready(TRUNCATED);
        notes.drawn_note(DrawnNote {
            text: DRAWN_TRUNCATED.into(),
            was: Some(TRUNCATED.into()),
        });
    }
    if let Some(fault) = &decoded.fault {
        // A fault met after the last row (measure `jpeg`): gs draws the rows libjpeg gives,
        // silently, whatever the fault. Drawn and refused as truncated data.
        let was = format!("DCT: damaged data ({fault})");
        notes.not_ready(&was);
        notes.drawn_note(DrawnNote {
            text: format!("{was}: drawn as decoded"),
            was: Some(was),
        });
    }
    if decoded
        .warning_codes
        .iter()
        .any(|c| *c != ifpdf_jpeg::warning_code_eof())
    {
        let first = decoded.warnings.first().cloned().unwrap_or_default();
        notes.warn(format!("DCT: JPEG decoder warning: {first}"));
    }
    Ok((decoded.data, decoded.width, decoded.height))
}

/// The `not_ready` kind of DCT data that ends early: the reading of a caller that does not draw as
/// gs ([`Notes::undrawn`]).
const TRUNCATED: &str = "DCT: data truncated (JWRN_JPEG_EOF)";
/// The note of the same data drawn, which stands for [`TRUNCATED`].
const DRAWN_TRUNCATED: &str = "DCT: data ends without EOI (JWRN_JPEG_EOF): drawn as decoded";

#[cfg(test)]
mod tests {
    use ifpdf_model::filter::Work;

    use super::markers;
    use crate::{Error, Limits, Notes};

    /// A valid 2 × 2 gray JPEG.
    const JPEG: [&str; 9] = [
        "ffd8ffe000104a46494600010100000100010000ffdb0043000101010101010101010101010101010101010101",
        "0101010101010101010101010101010101010101010101010101010101010101010101010101010101010101ff",
        "c0000b080002000201011100ffc4001f0000010501010101010100000000000000000102030405060708090a0b",
        "ffc400b5100002010303020403050504040000017d01020300041105122131410613516107227114328191a108",
        "2342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a53545556",
        "5758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9",
        "aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7",
        "f8f9faffda0008010100003f00fecd3e0ffec8dfb28d9fc25f85d6969fb317ecf56b696bf0ebc136d6d6d6df05",
        "be1bc16f6d6f0786b4c8a1820862f0d2c70c30c6ab1c5146aa91a2aa2285000fffd9",
    ];

    fn jpeg() -> Vec<u8> {
        let hex = JPEG.concat();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    type Decoded = Result<(Vec<u8>, u32, u32), Error>;

    /// A baseline gray JPEG of 4096 x 2048, 8 MiB of output: two bands at the 4 MiB floor of
    /// `decode_threaded`. One Huffman code of 1 bit per table (DC difference category 0, AC EOB),
    /// so every block is flat and an MCU row of 512 blocks is 128 zero bytes; a restart interval of
    /// one MCU row (ITU-T T.81, B.2.4.1–B.2.4.4, F.1.2). `short`: MCU row 200 lacks its last 16
    /// bytes, so libjpeg reaches the RST marker inside it and warns.
    fn restart_jpeg(short: bool) -> Vec<u8> {
        restart_jpeg_of(2048, short)
    }

    /// [`restart_jpeg`] of `height` rows: 4096 gives four bands.
    fn restart_jpeg_of(height: u16, short: bool) -> Vec<u8> {
        let width = 4096u16;
        let [w1, w0] = width.to_be_bytes();
        let [h1, h0] = height.to_be_bytes();
        let per_row = width / 8;
        let [r1, r0] = per_row.to_be_bytes();
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0];
        data.extend([1u8; 64]);
        data.extend([0xFF, 0xC0, 0, 11, 8, h1, h0, w1, w0, 1, 1, 0x11, 0]);
        for class in [0x00, 0x10] {
            data.extend([0xFF, 0xC4, 0, 20, class, 1]);
            data.extend([0u8; 15]);
            data.push(0);
        }
        data.extend([0xFF, 0xDD, 0, 4, r1, r0]);
        data.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0]);
        for row in 0..height / 8 {
            if row > 0 {
                data.extend([0xFF, 0xD0 + ((row - 1) % 8) as u8]);
            }
            let cut = if short && row == 200 { 16 } else { 0 };
            data.extend(vec![0u8; usize::from(per_row) / 4 - cut]);
        }
        data.extend([0xFF, 0xD9]);
        data
    }

    /// The band path's fallback is charged: with 4 threads the image and its notes are those of one
    /// thread; an intact image is charged as on one thread (output x scans, `decode`'s rule); a damaged
    /// one, whose band warns and which then decodes whole, twice that; with a budget one short of two
    /// decodes, the work left after the first cannot cover a second, so no band runs and the charge is
    /// that of one thread. Catches a fallback outside the page's `image_work`, a charge on a band path
    /// that kept its bands, and a band path that could exceed the work left.
    #[test]
    fn band_fallback_is_charged() {
        let run = |data: &[u8], threads: usize, budget: usize| {
            let mut notes = Notes::default();
            let mut work = Work::new(budget);
            let limits = Limits::default();
            let result = super::decode(
                data,
                None,
                &limits,
                &mut work,
                &mut notes,
                false,
                threads,
                None,
                &mut Default::default(),
            );
            (result, notes, budget - work.left())
        };
        // Compared without printing the 8 MiB of rows.
        let same = |a: &(Decoded, Notes, usize), b: &(Decoded, Notes, usize)| {
            assert!(a.0 == b.0, "rows or error differ");
            assert_eq!((&a.1, a.2), (&b.1, b.2));
        };
        let output = 4096 * 2048;
        let intact = restart_jpeg(false);
        let one = run(&intact, 1, usize::MAX);
        assert_eq!(one.2, output);
        same(&run(&intact, 4, usize::MAX), &one);
        let damaged = restart_jpeg(true);
        let one = run(&damaged, 1, usize::MAX);
        assert!(one.0.is_ok() && !one.1.warnings.is_empty(), "{:?}", one.1);
        let four = run(&damaged, 4, usize::MAX);
        same(&four, &(one.0.clone(), one.1.clone(), 2 * one.2));
        let short = 2 * one.2 - 1;
        same(&run(&damaged, 4, short), &run(&damaged, 1, short));
    }

    fn decode(data: &[u8]) -> (Decoded, Notes) {
        let mut notes = Notes::default();
        let limits = Limits::default();
        let mut work = Work::new(usize::MAX);
        let result = super::decode(
            data,
            None,
            &limits,
            &mut work,
            &mut notes,
            false,
            1,
            None,
            &mut Default::default(),
        );
        (result, notes)
    }

    /// non-`FF` bytes before SOI whose first `FF` starts SOI are dropped, with one class 2 note,
    /// and the image equals the plain JPEG; `FF 00` and `A FF A` before SOI keep the outcome of
    /// today (gs does not draw them). Catches a rule too narrow (spaces only) or too wide (a scan
    /// for `FF D8`).
    #[test]
    fn bytes_before_soi_are_dropped_when_the_first_ff_starts_soi() {
        let plain = decode(&jpeg());
        let (Ok(image), notes) = plain else {
            panic!("the plain JPEG decodes");
        };
        assert_eq!(notes, Notes::default());
        let lead_100 = vec![b'x'; 100];
        for lead in [&b"\n"[..], b"\r\n", b"A", &lead_100] {
            let mut data = lead.to_vec();
            data.extend(jpeg());
            let (result, notes) = decode(&data);
            assert_eq!(result.as_ref().ok(), Some(&image), "{lead:?}");
            let text = format!(
                "DCT: {} bytes before SOI dropped (ISO/IEC 10918-1 Annex B: the data \
                 starts with SOI)",
                lead.len()
            );
            let expected = Notes {
                warnings: vec![text],
                ..Notes::default()
            };
            assert_eq!(notes, expected, "{lead:?}");
        }
        for lead in [&[0xFF, 0x00][..], &[b'A', 0xFF, b'A']] {
            let mut data = lead.to_vec();
            data.extend(jpeg());
            let (result, _) = decode(&data);
            assert!(
                matches!(result, Err(Error::Repair(_))),
                "{lead:?}: {result:?}"
            );
        }
    }

    /// A `w × h` pattern of `n` components: ramps that differ per component, so no block is flat.
    fn pattern(w: u32, h: u32, n: u32) -> Vec<u8> {
        (0..w * h * n)
            .map(|i| {
                let (p, c) = (i / n, i % n);
                ((p % w).wrapping_mul(3 + c) ^ (p / w).wrapping_mul(5)) as u8
            })
            .collect()
    }

    /// [`pattern`] encoded by `ifpdf_jpeg::encode` at its defaults: RGB as YCbCr 4:2:0, CMYK as
    /// given at 1 × 1.
    fn encoded(w: u32, h: u32, pixels: ifpdf_jpeg::Pixels) -> Vec<u8> {
        let n = match pixels {
            ifpdf_jpeg::Pixels::Gray => 1,
            ifpdf_jpeg::Pixels::Rgb => 3,
            ifpdf_jpeg::Pixels::Cmyk => 4,
        };
        let data = pattern(w, h, n);
        let image = ifpdf_jpeg::Image {
            width: w,
            height: h,
            pixels,
            data: &data,
        };
        ifpdf_jpeg::encode(&image, &ifpdf_jpeg::EncodeOptions::default()).unwrap()
    }

    /// The headers of a progressive gray `w × h` JPEG and of its first DC scan, without entropy
    /// data (as `image_bombs.rs` `bare_jpeg` of `ifpdf-render`): libjpeg makes the coefficient
    /// buffer, then reaches the end of the data.
    fn progressive_gray(w: u16, h: u16) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
        j.extend_from_slice(&[1u8; 64]);
        j.extend_from_slice(&[0xFF, 0xC2, 0x00, 11, 8]);
        j.extend_from_slice(&h.to_be_bytes());
        j.extend_from_slice(&w.to_be_bytes());
        j.extend_from_slice(&[1, 1, 0x11, 0x00]);
        for class in [0x00u8, 0x10] {
            j.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, class, 1]);
            j.extend_from_slice(&[0u8; 15]);
            j.push(0);
        }
        j.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 0, 0, 0xFF, 0xD9]);
        j
    }

    /// W of a decode on `threads` with the work to spare.
    fn working_bytes(found: &super::Markers, threads: usize) -> u64 {
        let (set, bands) = super::working_set(found);
        let needs = super::Needs {
            set,
            bands,
            charge: 0,
        };
        needs.run(threads, 0).1
    }

    /// libjpeg's counted peak of a decode on `threads` within `room`.
    fn peak(
        data: &[u8],
        threads: usize,
        limits: &Limits,
        room: u64,
    ) -> Result<u64, ifpdf_jpeg::Error> {
        let jpeg = super::limits_of(limits);
        ifpdf_jpeg::decode_threaded_in(data, &jpeg, None, threads, room, &mut || {})
            .map(|(_, peak)| peak)
    }

    /// W ([`super::Needs::run`]) against libjpeg's counted peak, peak ≤ W ≤ 1.25 · peak + 256
    /// KiB, on four shapes that each change libjpeg's allocation: the upsampling buffers with
    /// subsampling, four components at 1 × 1, the coefficient buffer of a multi-scan frame, one
    /// working set per band decoder. Catches W missing the working set (a refusal inside the
    /// codec after partial work) and W counting coefficients for one scan.
    #[test]
    fn working_bytes_bound_the_counted_peak() {
        let shapes = [
            (
                "baseline 4:2:0 YCbCr",
                encoded(2048, 256, ifpdf_jpeg::Pixels::Rgb),
                1,
            ),
            (
                "baseline 4:4:4 CMYK",
                encoded(1024, 256, ifpdf_jpeg::Pixels::Cmyk),
                1,
            ),
            ("progressive gray", progressive_gray(2048, 2048), 1),
            ("band path", restart_jpeg_of(4096, false), 4),
        ];
        for (name, data, threads) in shapes {
            let peak = peak(&data, threads, &Limits::default(), u64::MAX).unwrap();
            let w = working_bytes(&markers(&data), threads);
            assert!(
                peak <= w && w <= peak + peak / 4 + (256 << 10),
                "{name}: peak {peak}, W {w}"
            );
        }
    }

    /// A budget of half the unbounded peak stops the decode by the limit that set it: the room
    /// gives `memory`, `codec_memory` gives `codec_memory`, on the progressive gray (its
    /// coefficient buffer: libjpeg asks the budget left, the shortfall stops at the backing store)
    /// and the baseline 4:2:0 (a refused pool block). Half, not one byte below: the baseline 4:2:0
    /// decoded within a budget one byte below its unbounded peak, with a lower peak. A room below
    /// W does not hide `codec_memory` of a multi-scan frame.
    ///
    #[test]
    fn a_stop_keeps_its_limit() {
        let limits = Limits::default();
        let shapes = [
            ("progressive gray", progressive_gray(2048, 2048)),
            (
                "baseline 4:2:0",
                encoded(2048, 256, ifpdf_jpeg::Pixels::Rgb),
            ),
        ];
        for (name, data) in shapes {
            let full = peak(&data, 1, &limits, u64::MAX).unwrap();
            let room = crate::data::Room {
                used: 0,
                limit: full / 2,
            };
            let error = peak(&data, 1, &limits, full / 2).unwrap_err();
            let got = super::error_of(error, &limits, None, 0, Some(room));
            assert!(
                matches!(got, Error::Limit { what: "memory", .. }),
                "{name}, room: {got:?}"
            );
            let tight = Limits {
                codec_memory: full / 2,
                ..limits
            };
            let error = peak(&data, 1, &tight, u64::MAX).unwrap_err();
            let wide = crate::data::Room {
                used: 0,
                limit: u64::MAX,
            };
            let got = super::error_of(error, &tight, None, 0, Some(wide));
            assert!(
                matches!(
                    got,
                    Error::Limit {
                        what: "codec_memory",
                        ..
                    }
                ),
                "{name}, codec_memory: {got:?}"
            );
        }
        // A room below W on a multi-scan frame whose coefficient buffer is over `codec_memory`:
        // `codec_memory`, the limit libjpeg refuses by whatever the room.
        let data = progressive_gray(2048, 2048);
        let found = markers(&data);
        let coefficients = super::coefficient_bytes(found.frame.as_ref().expect("a frame"));
        let tight = Limits {
            codec_memory: coefficients / 2,
            ..limits
        };
        let room = crate::data::Room {
            used: 0,
            limit: working_bytes(&found, 1) / 2,
        };
        let got = super::decode(
            &data,
            None,
            &tight,
            &mut Work::new(usize::MAX),
            &mut Notes::default(),
            false,
            1,
            Some(room),
            &mut Default::default(),
        );
        assert!(
            matches!(
                got,
                Err(Error::Limit {
                    what: "codec_memory",
                    ..
                })
            ),
            "room below W, codec_memory below the coefficients: {got:?}"
        );
    }

    /// A decode refused by a room of 64 KiB leaves the thread's next libjpeg sessions alone:
    /// `ifpdf_jpeg::encode` after it and an `Encoder` started before it and finished after it give
    /// the bytes of the same calls without the decode. Catches a budget or count kept per thread
    /// and not cleared.
    #[test]
    fn a_refused_decode_leaves_encoders_alone() {
        use ifpdf_jpeg::{EncodeOptions, Encoder, Image, Pixels};
        let data = encoded(2048, 256, Pixels::Rgb);
        let rgb = pattern(512, 64, 3);
        let image = Image {
            width: 512,
            height: 64,
            pixels: Pixels::Rgb,
            data: &rgb,
        };
        let options = EncodeOptions::default();
        let calls = |decode: bool| {
            let mut encoder = Encoder::new(512, 64, Pixels::Rgb, &options).unwrap();
            encoder.write_rows(&rgb[..rgb.len() / 2]).unwrap();
            if decode {
                let error = peak(&data, 1, &Limits::default(), 64 << 10).unwrap_err();
                assert!(error.message.starts_with(ifpdf_jpeg::ROOM), "{error:?}");
            }
            let whole = ifpdf_jpeg::encode(&image, &options).unwrap();
            encoder.write_rows(&rgb[rgb.len() / 2..]).unwrap();
            encoder.finish().unwrap();
            (whole, encoder.output().to_vec())
        };
        assert!(calls(true) == calls(false), "the encoders' bytes differ");
    }
}
