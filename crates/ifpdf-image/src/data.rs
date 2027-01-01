//! Opening an image and data rows.
//!
//! Without a codec the rows go as the data is decompressed: the whole image is not held in memory.
//! A codec delivers the whole image, within R13. The output of any codec is a byte stream that the
//! image cuts into its own rows (M2).

use ifpdf_content::{ColorSpace, Flow, IccNumbers, Image, Src};
use ifpdf_cos::filter::{self, Filter, FlateIndex, Params, Predictor, Work};
use ifpdf_model::{Bytes, Dict, Document, ErrorKind, Name, Object, RepairKind, Warning};

use crate::ccitt;
use crate::dict::{self, Item};
use crate::jbig2::{self, Scan};
use crate::jpx::{self, Plan};
use crate::key::ColorKey;
use crate::numbers::{Decode, Rules};
use crate::{
    Branch, Codec, Error, JpxColor, Layout, Limits, MAX_COMPONENTS, Notes, drawn,
    limit as limit_error, not_ready, repair,
};

/// The names of `/Filter` an image is opened with, the first ones: the longest chain that is drawn
/// has a leading `/Crypt`, [`filter::MAX_FILTERS`] filters and a codec, so one name more ends in
/// the refusal of a long chain or of one of them.
pub(crate) const FILTERS: usize = filter::MAX_FILTERS + 3;

/// A filter in the chain of an inline image.
#[derive(Clone, Debug)]
struct Link {
    filter: Filter,
    params: Params,
}

/// A codec and its state after opening.
#[derive(Clone, Debug)]
enum CodecState {
    None,
    /// `/ColorTransform` from `/DecodeParms`, if it is the integer 0 or 1.
    Dct(Option<u8>),
    Jpx(Box<Plan>),
    Jbig2 {
        scan: Box<Scan>,
        globals: Option<Box<jbig2::Globals>>,
        /// The `/JBIG2Globals` stream has its data in an external file (`/F`).
        outside: bool,
    },
    Ccitt(ccitt::Params),
}

/// What opening needs from the image: an interpreter event or the dictionary of a `/Mask` mask as a
/// stream.
struct Info<'a> {
    /// A dictionary: an XObject stream or an inline image's dictionary.
    src: &'a Src,
    width: f64,
    height: f64,
    bits: Option<i64>,
    stencil: bool,
    filters: Vec<Name>,
    space: Option<&'a ColorSpace>,
    /// The opacity channel of JPX data in place of the colour ([`opacity`]).
    opacity: bool,
}

/// An open image: the dictionary, codec and header are parsed, there is no data yet.
pub struct Opened<'a> {
    doc: &'a Document,
    src: &'a Src,
    /// No filters: the data is the stream itself.
    raw: bool,
    inline: Option<&'a [u8]>,
    /// The data of the external file of an image XObject, decoded here as inline data are.
    ///
    external: Option<Vec<u8>>,
    limits: Limits,
    layout: Layout,
    decode: Decode,
    key: Option<ColorKey>,
    /// The filters in the chain before the codec for an inline image (for an XObject the chain is
    /// run by `Document::decode`).
    links: Vec<Link>,
    predictor: Option<Predictor>,
    codec: CodecState,
    /// The codec input read at open (JPX, JBIG2).
    input: Option<Vec<u8>>,
    /// The kinds found at open.
    notes: Notes,
    /// A soft mask or a stencil `/Mask`: its data is decoded without the partial switch (not
    /// measured).
    mask: bool,
    /// The threads of the codec's decode ([`Opened::with_threads`]).
    threads: usize,
    /// The room of the next decode ([`Opened::set_room`]).
    room: Option<Room>,
    /// The last DCT decode ([`Opened::working`]).
    ran: crate::dct::Ran,
    /// The next decode builds the Flate restart index ([`Opened::build_index`]).
    build: bool,
    /// The index the decode built and kept.
    built: Option<FlateIndex>,
    /// The default `/Decode` of an ICCBased `/N 3` image waiting for its profile header:
    /// [`Opened::settle`].
    pending: Option<Pending>,
    /// The header's answer once [`Opened::settle`] ran over a pending header: `Lab ` or not.
    answer: Option<bool>,
    /// The profile stream of that header.
    profile: Option<ifpdf_model::Value>,
    /// The default pairs waiting for [`Opened::answer_numbers`].
    ranged: Option<Ranged>,
}

/// The opacity channel of a JPX image ([`crate::opacity`]).
pub enum Opacity<'a> {
    /// The data have none: the image is opaque, with this `pdf.gs_repair` text.
    Absent(String),
    /// A DeviceGray image of the parent's size.
    Channel(Box<Opened<'a>>),
}

/// The room of a decode ([`Opened::set_room`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
    /// The caller's live bytes, this image's output held.
    pub(crate) used: u64,
    /// The caller's memory limit.
    pub(crate) limit: u64,
}

impl Room {
    /// The bytes left.
    pub(crate) fn left(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }
}

/// An ICCBased `/N 3` image without `/Decode` whose default pairs wait for the profile header:
/// the profile stream, and the depth and rules its pairs are built with.
struct Pending {
    profile: ifpdf_model::Value,
    bits: u8,
    rules: Rules,
}

/// The default `/Decode` pairs of a space ([`crate::default_decode`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DefaultDecode {
    pairs: Vec<(f32, f32)>,
    /// The `/Range` of an ICCBased space, other than [0 1] per component, that `pairs` does not
    /// follow: it is the pairs only where the space's numbers are those of its `/Alternate`.
    range: Option<Vec<(f32, f32)>>,
}

impl DefaultDecode {
    /// The pairs: before [`DefaultDecode::answer`], [0 1] per component where it is awaited.
    pub fn pairs(&self) -> &[(f32, f32)] {
        &self.pairs
    }

    /// Whether the pairs wait for [`DefaultDecode::answer`]: the space has a `/Range` other than
    /// [0 1] per component and no header named Lab data.
    pub fn asks(&self) -> bool {
        self.range.is_some()
    }

    /// Sets the pairs by the answer of the colour conversion
    /// (`ifpdf_color::Converter::image_numbers`). No effect where none is awaited.
    pub fn answer(&mut self, numbers: IccNumbers) {
        let Some(range) = self.range.take() else {
            return;
        };
        match numbers {
            IccNumbers::Unit => {}
            IccNumbers::Lab => lab_pairs(&mut self.pairs),
            IccNumbers::Range => self.pairs = range,
        }
    }
}

/// The Lab range of a profile into the first three of `pairs`.
fn lab_pairs(pairs: &mut [(f32, f32)]) {
    for (pair, lab) in pairs.iter_mut().zip(ifpdf_content::LAB_RANGE) {
        *pair = lab;
    }
}

/// The default pairs of an opened image that wait for the answer of the colour conversion, with the
/// depth and rules its [`Decode`] is built with.
struct Ranged {
    default: DefaultDecode,
    bits: u8,
    rules: Rules,
}

/// The least decoded size of an image whose data a decode indexes: below it a window's
/// rows cost little to inflate whole.
const INDEX_MIN: u64 = 2 << 20;

impl Opened<'_> {
    /// The opened image marked as a mask: its decoding faults keep the refusing kinds of a mask.
    /// Set by [`crate::open_mask`] and [`crate::smask::open_smask`]; a renderer that opens a soft
    /// mask with [`crate::open`] calls it itself.
    ///
    pub fn marked_mask(mut self) -> Self {
        self.mask = true;
        self
    }

    /// The colour of a JPX image with `/SMaskInData 2`, whose samples are stored multiplied by the
    /// opacity channel (ITU-T T.800, Table I.16): the decode divides them by it, before any
    /// conversion and `/Decode`. Nothing changes without an opacity channel and for Indexed, whose
    /// colour table is multiplied, not its indices (ISO 32000-2, 11.6.5.2).
    pub fn divided_by_opacity(mut self) -> Self {
        if let CodecState::Jpx(plan) = &mut self.codec {
            plan.divide();
            let need = self.layout.row_bytes as u64 * u64::from(self.layout.height);
            self.layout.codec_memory = plan.held(need);
        }
        self
    }

    /// The opened image with `threads` threads for its decode (1 when not set): a baseline
    /// `DCTDecode` image with restart markers decodes in bands on them
    /// ([`ifpdf_jpeg::decode_threaded`]). The rows, notes and errors are those of one thread, byte
    /// for byte. A band that fails decodes the image a second time, charged to the page's
    /// `image_work` too; the bands run only when the work left covers that decode.
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// The room of the next decode: `used`, the caller's live bytes with this image's output held,
    /// and `limit`, its memory limit. A DCT or JPX codec then takes at most min(`codec_memory`,
    /// the room) of working memory, every allocation checked; DCT checks its working memory W by
    /// the frame before it starts, JBIG2 with symbols the budget of each step before the step. A
    /// stop by the room is `Limit memory` (`need` above `limit`, `limit`); a stop by
    /// `codec_memory` is as without a room. Without a room the codecs keep their `Limits`.
    ///
    pub fn set_room(&mut self, used: u64, limit: u64) {
        self.room = Some(Room { used, limit });
    }

    /// The codec's working memory W of the last decode: DCT's by the frame (0 before a decode with a
    /// room), JBIG2's symbol budget beside [`Layout::codec_memory`] (0 without symbols); JPX's
    /// [`Layout::codec_memory`] part beyond the planes is in the layout.
    pub fn working(&self) -> u64 {
        self.ran.working
    }

    /// Whether the decode reads the room ([`Opened::set_room`]): DCT, JPX, and JBIG2 with symbol
    /// dictionaries or text regions, whose bitmaps' sizes only the coded data give.
    ///
    #[doc(hidden)]
    pub fn reads_room(&self) -> bool {
        match &self.codec {
            CodecState::Dct(_) | CodecState::Jpx(_) => true,
            CodecState::Jbig2 { scan, globals, .. } => {
                scan.coded() || globals.as_ref().is_some_and(|g| g.scan.coded())
            }
            CodecState::None | CodecState::Ccitt(_) => false,
        }
    }

    /// What a record of the last decode's rows holds for [`Opened::served`]: one decoder's working
    /// set, whether it decodes in bands and the charge of one decode; the thread count it ran with
    /// where the charge of a decode on several threads is known for this count alone, 1 where it is
    /// not known; whether such a decode is charged once more than one on one thread. JBIG2 with
    /// symbols: its W as the working set, no bands and no charge. All zero for another codec.
    ///
    #[doc(hidden)]
    pub fn needs(&self) -> ((u64, bool, u64), Option<usize>, bool) {
        let crate::dct::Ran {
            needs,
            bound,
            again,
            ..
        } = self.ran;
        ((needs.set, needs.bands, needs.charge), bound, again)
    }

    /// The threads of the image's decode ([`Opened::with_threads`]).
    #[doc(hidden)]
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// W and the second charge of the decode that a record of `needs` and `again`
    /// ([`Opened::needs`]) stands for, with `left` of the work after the decode's first charge: the
    /// second one is 0 on one thread. `None` where that decode may refuse within the room
    /// ([`Opened::set_room`]): DCT's W passes it, or it sets the budget of a JPX decode, whose W is
    /// held with the output (0 here, as without a room).
    #[doc(hidden)]
    pub fn served(
        &self,
        (set, bands, charge): (u64, bool, u64),
        again: bool,
        left: u64,
    ) -> Option<(u64, u64)> {
        if let (CodecState::Jpx(plan), Some(room)) = (&self.codec, self.room) {
            return plan
                .bound_by(room, &self.limits)
                .is_none()
                .then_some((0, 0));
        }
        let needs = crate::dct::Needs { set, bands, charge };
        let (threads, working) = needs.run(self.threads, left);
        let second = if again && threads > 1 { charge } else { 0 };
        match self.room {
            Some(room) => (working <= room.left()).then_some((working, second)),
            None => Some((0, second)),
        }
    }

    /// Where the rows lie as they are, for an image XObject without a filter: the buffer of the
    /// stream's data and the offset of row 0 in it. Every row [`Opened::rows`] gives follows the
    /// one before it, a last row completed by the end-of-line bytes before `endstream` too; the
    /// buffer goes on past the image. `None` with a filter, for an inline image and for data in
    /// an external file.
    #[doc(hidden)]
    pub fn own_rows(&self) -> Option<(Bytes, usize)> {
        if !self.raw || self.inline.is_some() || self.external.is_some() {
            return None;
        }
        let Src::Value(value) = self.src else {
            return None;
        };
        let data = &value.stream()?.data;
        Some((data.bytes().clone(), data.range().start))
    }

    /// Whether the document repaired the checksum of the image's own data by now: it warns once per
    /// object it decodes, so rows served in place of a decode would lose the warning of another
    /// object, or of another document.
    #[doc(hidden)]
    pub fn repaired_checksum(&self) -> bool {
        match self.src {
            Src::Value(value) => value.stream(),
            Src::Inline(_) => None,
        }
        .is_some_and(|stream| self.doc.repaired_checksum(stream))
    }

    /// Whether the `/JBIG2Globals` stream of the image has its data in an external file (`/F`,
    /// ISO 32000-2, 7.3.8.2): with the image's own stream, all its rows are decoded from.
    ///
    #[doc(hidden)]
    pub fn globals_outside(&self) -> bool {
        matches!(self.codec, CodecState::Jbig2 { outside: true, .. })
    }

    /// Whether [`Opened::header_answer`] may stand for a later read of the profile header: not
    /// where the profile stream has its data in an external file (`/F`), which may change, nor
    /// where its checksum was repaired.
    #[doc(hidden)]
    pub fn answer_keeps(&self) -> bool {
        self.profile
            .as_ref()
            .and_then(ifpdf_model::Value::stream)
            .is_none_or(|stream| {
                stream.dict.get(b"F").is_none() && !self.doc.repaired_checksum(stream)
            })
    }

    /// The next decode of [`Opened::rows`] also builds the Flate restart index of the image's
    /// data: an image XObject of at least 2 MiB decoded whose data `Document` indexes (its chain
    /// one `/FlateDecode`, a predictor's row the image row). The rows, notes, errors and work
    /// are those of the decode without it. The index is kept when the decode ended without an
    /// error or a fault and no incomplete predictor row was passed inside the `/Height` rows;
    /// [`Opened::take_index`] gives it.
    #[doc(hidden)]
    pub fn build_index(&mut self) {
        self.build = true;
    }

    /// The index the last decode built and kept ([`Opened::build_index`]).
    #[doc(hidden)]
    pub fn take_index(&mut self) -> Option<FlateIndex> {
        self.built.take()
    }

    /// The image rows from row `from` on, inflated from `index` (built by a decode of this
    /// image's data, [`Opened::build_index`]): whole rows of `layout().row_bytes`, numbered, up to
    /// the `/Height` rows, until `row` answers `Flow::Stop`. The notes and the work are those of
    /// the decode that built the index; this reading charges nothing.
    #[doc(hidden)]
    pub fn resumed_rows(
        &self,
        index: &FlateIndex,
        from: u32,
        mut row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<(), Error> {
        let stream = match self.src {
            Src::Value(value) => value.stream(),
            Src::Inline(_) => None,
        }
        .ok_or_else(|| not_ready("image XObject is not a stream"))?;
        let (height, row_bytes) = (self.layout.height, self.layout.row_bytes);
        self.doc
            .resume(stream, index, u64::from(from), |y, data| {
                u32::try_from(y).is_ok_and(|y| {
                    y < height && data.len() == row_bytes && row(y, data) == Flow::Continue
                })
            })
            .map_err(|error| from_model(error, "image_bytes", self.limits.image_bytes))
    }
}

fn is_codec(name: &[u8]) -> Option<Codec> {
    Some(match name {
        b"DCTDecode" | b"DCT" => Codec::Dct,
        b"JPXDecode" => Codec::Jpx,
        b"JBIG2Decode" => Codec::Jbig2,
        b"CCITTFaxDecode" | b"CCF" => Codec::Ccitt,
        _ => return None,
    })
}

/// A model error at decompression: a limit — `Limit`, otherwise a kind R3.
fn from_model(error: ifpdf_model::Error, what: &'static str, limit: u64) -> Error {
    match error.kind {
        ErrorKind::Limit => limit_error(what, limit.saturating_add(1), limit),
        ErrorKind::Unsupported => not_ready(format!("decompression: {}", error.message)),
        _ => Error::Pdf(error),
    }
}

/// `/DecodeParms` by filters: one entry per filter (`None` — absent or not a dictionary). With
/// `external` the parameters are `/FDecodeParms`, which apply to the external file's data (ISO
/// 32000-2, Table 5). With no filter the parameters are not read; extra items that are all null are
/// ignored with the `pdf.gs_reading` image warning, as the chain of `ifpdf-cos` reads them; the
/// extra items are image work ([`dict::charge_items`]).
fn parms_list<'d>(
    doc: &Document,
    dict: &'d Dict,
    inline: bool,
    count: usize,
    external: bool,
    notes: &mut Notes,
    work: &mut Work,
) -> Result<Vec<Option<Item<'d>>>, Error> {
    let mut out = vec![None; count];
    if count == 0 {
        return Ok(out);
    }
    let item = match external {
        true => dict::get(doc, dict, inline, b"FDecodeParms", b"FDecodeParms")?,
        false => dict::get(doc, dict, inline, b"DecodeParms", b"DP")?,
    };
    let Some(item) = item else {
        return Ok(out);
    };
    match item.object() {
        Some(Object::Dict(_)) => {
            if let Some(slot) = out.first_mut() {
                *slot = Some(item.clone());
            }
        }
        Some(Object::Array(items)) => {
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = (item.item(doc, index)?).filter(|parms| parms.dict().is_some());
            }
            dict::charge_items(work, items.len().saturating_sub(count))?;
            let mut extra_null = items.len() > count;
            for object in items.iter().skip(count) {
                let item = dict::resolve(doc, object)?;
                extra_null &= matches!(
                    item.as_ref().and_then(Item::object),
                    None | Some(Object::Null)
                );
            }
            if extra_null {
                notes.warn(format!("pdf.gs_reading: {EXTRA_NULL_PARMS}"));
            }
        }
        _ => {}
    }
    Ok(out)
}

/// The `pdf.gs_reading` text of extra null `/DecodeParms` items, as `ifpdf-cos` gives it.
///
const EXTRA_NULL_PARMS: &str = "/DecodeParms has more items than /Filter: the extra null items \
     ignored (ISO 32000-2, Table 5: one item per filter)";

/// The `pdf.by_standard` text of a dropped `/Crypt /Identity`, as `ifpdf-cos` gives it.
///
const CRYPT_IDENTITY: &str = "/Crypt /Identity passes the data unchanged (ISO 32000-2, 7.4.10, \
     Table 26)";

/// A `/Crypt` that is the first filter, with parameters that name `/Identity` or no `/Name` (ISO
/// 32000-2, Table 14), is dropped with its parameters item (Table 26: the data pass unchanged),
/// with the `pdf.by_standard` note. A `/Crypt` elsewhere (§7.4.10: "shall be the first filter") or
/// naming another crypt filter (none is defined without `/Encrypt`) is R7+, as the image chain
/// refused every `/Crypt` before.
fn crypt_identity(
    doc: &Document,
    names: &mut Vec<&[u8]>,
    parms: &mut Vec<Option<Item<'_>>>,
    notes: &mut Notes,
) -> Result<(), Error> {
    let not_first = || not_ready("filter /Crypt is not the first filter");
    if names.first() != Some(&&b"Crypt"[..]) {
        return match names.contains(&&b"Crypt"[..]) {
            true => Err(not_first()),
            false => Ok(()),
        };
    }
    let first = parms.first().and_then(|p| p.as_ref()?.dict());
    let name = match first.and_then(|parms| parms.get(b"Name")) {
        None => None,
        Some(object) => match dict::resolve(doc, object)?.as_ref().and_then(Item::object) {
            None | Some(Object::Null) => None,
            Some(Object::Name(name)) => Some(name.clone()),
            Some(_) => {
                return Err(not_ready(
                    "unreadable /Name of the /Crypt filter parameters",
                ));
            }
        },
    };
    if let Some(name) = name.filter(|name| name.as_bytes() != b"Identity") {
        return Err(not_ready(format!(
            "crypt filter /{} is not defined (no /Encrypt)",
            ifpdf_cos::quote(name.as_bytes())
        )));
    }
    names.remove(0);
    if !parms.is_empty() {
        parms.remove(0);
    }
    if names.contains(&&b"Crypt"[..]) {
        return Err(not_first());
    }
    notes.by_standard(CRYPT_IDENTITY);
    Ok(())
}

/// The data of an image XObject whose `/F` is a file specification come from that file (ISO
/// 32000-2, 7.3.8.2), with the `pdf.by_standard` note `ifpdf-cos` gives. `None` for inline data and
/// a stream without `/F` (a null one is none). The file is read within what `work` (the page's
/// `image_work`) has left, and its bytes are charged to it. A file that gives no data, or an `/F`
/// that is no file specification, is [`Error::External`], the refusal of the decode (R7+) as `was`:
/// `ifpdf-content` skips such an image with `pdf.external_file` before it reaches the image chain,
/// the render skips one whose file is over the remainder of `work` and one whose `/Mask` or
/// `/SMask` stream has no data.
///
fn external_data(
    doc: &Document,
    src: &Src,
    dict: &Dict,
    inline: bool,
    notes: &mut Notes,
    work: &mut Work,
) -> Result<Option<Vec<u8>>, Error> {
    if inline || !matches!(src, Src::Value(_)) {
        return Ok(None);
    }
    let refused = |text: String| Error::External {
        text: format!("external stream file {text}"),
        was: Box::new(not_ready(format!(
            "decompression: external stream file {text}"
        ))),
    };
    let (Some(path), Some(bytes)) = (
        doc.external_file(dict, work.left()),
        doc.external_bytes(dict, work.left()),
    ) else {
        return Ok(None);
    };
    let path = path.map_err(refused)?;
    let bytes = bytes.map_err(refused)?;
    charge(work, bytes.len())?;
    notes.by_standard(format!(
        "stream data read from the external file {} (ISO 32000-2, 7.3.8.2)",
        path.display()
    ));
    Ok(Some(bytes))
}

/// A [`Error::Limit`] of the page's image work raised while decoding the data of an external file
/// (`external`: the data source, not the text) is [`Error::External`], the limit as `was`; any
/// other error as it is.
fn external_limit(error: Error, external: bool) -> Error {
    match error {
        Error::Limit {
            what: "image_work", ..
        } if external => Error::External {
            text: format!(
                "external stream file: its /FFilter output is over the image work left ({error})"
            ),
            was: Box::new(error),
        },
        other => other,
    }
}

/// Parameters of an inline image's filter: `/EarlyChange` and the predictor (as
/// `File::decode_params`).
fn link_params(
    doc: &Document,
    filter: Filter,
    parms: Option<&Dict>,
) -> Result<(Params, Option<Predictor>), Error> {
    let mut params = Params::default();
    let Some(parms) = parms else {
        return Ok((params, None));
    };
    if filter == Filter::Lzw
        && let Some(early) = dict::int(doc, parms, b"EarlyChange")?
    {
        params.early_change = early != 0;
    }
    let predictive = matches!(filter, Filter::Flate | Filter::Lzw);
    let predictor = dict::int(doc, parms, b"Predictor")?.unwrap_or(1);
    if !predictive || predictor == 1 {
        return Ok((params, None));
    }
    let colors = dict::int(doc, parms, b"Colors")?.unwrap_or(1);
    let bits = dict::int(doc, parms, b"BitsPerComponent")?.unwrap_or(8);
    let columns = dict::int(doc, parms, b"Columns")?.unwrap_or(1);
    let predictor = Predictor::new(predictor, colors, bits, columns).map_err(|error| {
        repair(format!(
            "invalid predictor parameters: {}, not drawn",
            error.message
        ))
    })?;
    Ok((params, Some(predictor)))
}

/// A filter the model does not know (outside ISO 32000-2 Table 6): broken input, G drawn on every
/// path ([`Error::Drawn`], the R7+ error in `was`): a sampled image, an `/ImageMask` image, a
/// `/Mask`, an `/SMask`, an inline image. gs 10.08 draws the page without the image whatever the
/// name: six names on every path, `/FooDecode` on an image XObject. `/BrotliDecode` stays R7+: gs
/// 10.08 decodes Brotli data, as a form with it stays refused.
///
///
///
fn unknown_filter(name: &[u8]) -> Error {
    let quoted = ifpdf_cos::quote(name);
    if name == b"BrotliDecode" {
        return not_ready(format!("filter /{quoted}"));
    }
    drawn(
        format!("filter /{quoted}: the image is not drawn"),
        not_ready(format!("filter /{quoted}")),
        false,
    )
}

pub(crate) fn open<'a>(
    doc: &'a Document,
    image: &'a Image,
    inline: Option<&'a [u8]>,
    limits: &Limits,
    work: &mut Work,
    settle: bool,
) -> Result<Opened<'a>, Error> {
    let info = Info {
        src: &image.dict,
        width: image.width,
        height: image.height,
        bits: image.bits,
        stencil: image.masks.stencil,
        filters: image.filters.iter().take(FILTERS).cloned().collect(),
        space: image.space.as_deref(),
        opacity: false,
    };
    open_info(doc, &info, inline, limits, work, settle)
}

/// See [`crate::opacity`].
pub(crate) fn opacity<'a>(
    doc: &'a Document,
    image: &'a Image,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opacity<'a>, Error> {
    let info = Info {
        src: &image.dict,
        width: image.width,
        height: image.height,
        bits: None,
        stencil: false,
        filters: image.filters.iter().take(FILTERS).cloned().collect(),
        space: None,
        opacity: true,
    };
    match open_info(doc, &info, None, limits, work, true) {
        Err(Error::Drawn { text, .. }) if text == jpx::NO_OPACITY => Ok(Opacity::Absent(text)),
        opened => Ok(Opacity::Channel(Box::new(opened?.marked_mask()))),
    }
}

/// A `/Mask` as a stream: a one-bit image with its own `/Width`, `/Height`, `/Decode` and filters,
/// a sample 0 opens (with `/Decode [1 0]` — 1). `src` is the mask stream: its `/F` is a file
/// specification (Table 5), the abbreviation of `/Filter` is for inline images only (§8.9.7); the
/// other abbreviations are read as gs reads them, with a note each. BPC other than 1 —
/// [`Error::Forbidden`] (Table 87: an image mask).
pub(crate) fn open_mask<'a>(
    doc: &'a Document,
    src: &'a Src,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opened<'a>, Error> {
    let dict = dict::of(src).ok_or_else(|| not_ready("/Mask: not a stream"))?;
    let number = |long: &[u8], short: &[u8]| -> Result<Option<f64>, Error> {
        Ok(dict::get(doc, dict, false, long, short)?
            .as_ref()
            .and_then(dict::Item::object)
            .and_then(dict::number))
    };
    let (Some(width), Some(height)) = (number(b"Width", b"W")?, number(b"Height", b"H")?) else {
        return Err(repair("/Mask without /Width or /Height: not drawn"));
    };
    let bits = number(b"BitsPerComponent", b"BPC")?;
    if let Some(bits) = bits.filter(|&b| b != 1.0) {
        return Err(Error::Forbidden {
            text: crate::mask_bits_text(bits),
            clause: crate::MASK_BITS_CLAUSE,
        });
    }
    let mut filters = Vec::new();
    let filter = dict.get(b"Filter").map(|item| dict::resolve(doc, item));
    if let Some(item) = filter.transpose()?.flatten() {
        match item.object() {
            Some(Object::Name(name)) => filters.push(name.clone()),
            Some(Object::Array(items)) => {
                for object in items.iter().take(FILTERS) {
                    match dict::resolve(doc, object)?
                        .as_ref()
                        .and_then(dict::Item::object)
                    {
                        Some(Object::Name(name)) => filters.push(name.clone()),
                        _ => return Err(not_ready("/Mask: /Filter is not made of names")),
                    }
                }
            }
            // `null` — no filter, as for image data.
            None | Some(Object::Null) => {}
            Some(_) => return Err(not_ready("/Mask: /Filter is neither a name nor an array")),
        }
    }
    let mut keys = vec![
        ("Width", "W"),
        ("Height", "H"),
        ("BitsPerComponent", "BPC"),
        ("Decode", "D"),
    ];
    if !filters.is_empty() {
        keys.push(("DecodeParms", "DP"));
    }
    let abbreviated = dict::abbreviations(doc, dict, "/Mask", &keys)?;
    let beside = dict::beside(doc, dict, "/Mask", &keys)?;
    let info = Info {
        src,
        width: width.max(0.0).trunc(),
        height: height.max(0.0).trunc(),
        bits: Some(1),
        stencil: true,
        filters,
        space: None,
        opacity: false,
    };
    let mut opened = open_info(doc, &info, None, limits, work, true)?;
    for note in abbreviated {
        opened.notes.warn(note);
    }
    if let Some(note) = beside {
        opened.notes.by_standard(note);
    }
    Ok(opened.marked_mask())
}

fn open_info<'a>(
    doc: &'a Document,
    image: &Info<'a>,
    inline: Option<&'a [u8]>,
    limits: &Limits,
    work: &mut Work,
    settle: bool,
) -> Result<Opened<'a>, Error> {
    let dict =
        dict::of(image.src).ok_or_else(|| not_ready("image dictionary is not a dictionary"))?;
    let mut notes = Notes::default();
    if !(image.width >= 1.0 && image.height >= 1.0) {
        return Err(repair("image /Width 0 or /Height 0: nothing is drawn"));
    }
    if image.width > f64::from(u32::MAX) || image.height > f64::from(u32::MAX) {
        return Err(limit_error("image_bytes", u64::MAX, limits.image_bytes));
    }
    let (width, height) = (image.width as u32, image.height as u32);
    let stencil = image.stencil;

    // The filter chain: for external data the names are `/FFilter` (`ifpdf-content` reads them).
    let external = external_data(doc, image.src, dict, inline.is_some(), &mut notes, work)?;
    let mut names: Vec<&[u8]> = image.filters.iter().map(|n| n.as_bytes()).collect();
    let mut parms = parms_list(
        doc,
        dict,
        dict::is_inline(image.src),
        names.len(),
        external.is_some(),
        &mut notes,
        work,
    )?;
    crypt_identity(doc, &mut names, &mut parms, &mut notes)?;
    // The data decoded here, not by `Document::decode`: inline or external.
    let here = inline.or(external.as_deref());
    let mut codec = Codec::None;
    let mut links = Vec::new();
    let mut predictor = None;
    for (index, name) in names.iter().enumerate() {
        let last = index + 1 == names.len();
        let link_parms = parms.get(index).and_then(|p| p.as_ref()?.dict());
        if let Some(found) = is_codec(name) {
            if !last {
                return Err(not_ready(
                    "image filter is not the last filter in the chain",
                ));
            }
            codec = found;
            continue;
        }
        let filter = Filter::from_name(name).ok_or_else(|| unknown_filter(name))?;
        let (params, link_predictor) = link_params(doc, filter, link_parms)?;
        let next_is_codec = names.get(index + 1).is_some_and(|n| is_codec(n).is_some());
        if link_predictor.is_some() && !(last || next_is_codec) {
            return Err(not_ready(
                "predictor is not on the last filter in the filter chain",
            ));
        }
        predictor = link_predictor;
        links.push(Link { filter, params });
    }
    // A chain of more general filters than `ifpdf-cos` decodes: gs 10.08 draws the page without
    // the image of five `/ASCIIHexDecode`: G drawn, for the own data of an image XObject (the
    // measured path); a `/Mask` or `/SMask` keeps the R7+ kind.
    //
    if links.len() > filter::MAX_FILTERS {
        let text = format!(
            "decompression: filter chain longer than {}",
            filter::MAX_FILTERS
        );
        return Err(drawn(
            format!("{text}: the image is not drawn"),
            not_ready(text),
            true,
        ));
    }
    let codec_parms = if codec == Codec::None {
        None
    } else {
        parms.last().and_then(|p| p.as_ref()?.dict())
    };

    // Components and bits.
    let space = image.space;
    let indexed = matches!(space, Some(ColorSpace::Indexed { .. }));
    let mut input = None;
    let mut state = CodecState::None;
    let mut codec_memory = 0u64;
    let (components, bits, jpx_color) = if stencil {
        (1usize, 1u8, None)
    } else if codec == Codec::Jpx {
        let bytes = codec_input(
            doc, image.src, here, &links, predictor, limits, work, &mut notes,
        )
        .map_err(|error| external_limit(error, external.is_some()))?;
        // The header of a one-tile image takes about 90 KB, whatever its size.
        let head = limits.codec_memory.max(jpx::HEADER);
        let header = ifpdf_jpx::read_header(
            &bytes,
            &ifpdf_jpx::Limits {
                max_output_bytes: limits.image_bytes,
                max_memory: head,
                max_components: MAX_COMPONENTS,
            },
        )
        .map_err(|error| match error.kind {
            // The tables of every tile, by SIZ; else a header made large by other segments.
            ifpdf_jpx::ErrorKind::Limit if error.message.contains("codec_memory") => {
                let need = ifpdf_jpx::header_memory(&bytes).filter(|need| *need > head);
                let need = need.unwrap_or(head.saturating_add(1));
                limit_error("codec_memory", need, limits.codec_memory)
            }
            ifpdf_jpx::ErrorKind::Limit => limit_error(
                "image_bytes",
                limits.image_bytes.saturating_add(1),
                limits.image_bytes,
            ),
            ifpdf_jpx::ErrorKind::Unsupported | ifpdf_jpx::ErrorKind::Usage => {
                not_ready(format!("JPX: {}", error.message))
            }
            ifpdf_jpx::ErrorKind::Malformed => repair(format!(
                "JPX: header not parsed, not drawn: {}",
                error.message
            )),
        })?;
        let value = crate::smask::flag(doc, dict)?;
        // gs leaves out an image or a mask with another depth there. One that cannot be read is
        // ignored too. The opacity channel has the dictionary of its image.
        let depth = dict::get(doc, dict, inline.is_some(), b"BitsPerComponent", b"BPC");
        if let Ok(Some(depth)) = depth
            .as_ref()
            .map(|item| item.as_ref().and_then(Item::object))
            && !image.opacity
            && !matches!(depth, Object::Null)
            && !dict::number(depth).is_some_and(|n| [1.0, 2.0, 4.0, 8.0, 16.0].contains(&n))
        {
            notes.by_standard(
                "JPX: /BitsPerComponent is not 1, 2, 4, 8 or 16: ignored, the data give the depth (ISO 32000-2 Table 87)",
            );
        }
        let plan = if image.opacity {
            jpx::opacity(&header, value)?
        } else {
            let components = space.map(ColorSpace::components);
            jpx::plan(&header, components, indexed, value != 0)?
        };
        notes.extend(plan.notes.clone());
        if (header.width, header.height) != (width, height) {
            notes.warn("JPX: codestream size is not as in the dictionary: a byte stream");
        }
        let components = space.map_or(plan.keep.len(), ColorSpace::components);
        let color = plan.color.clone();
        let bits = plan.bits;
        // The facade limit — before decompression and before the page memory count (as for CCITT):
        // a header bomb is `codec_memory`, not the general `memory`. The output of the codestream
        // size is under `image_bytes` here, the one of the dictionary below.
        plan.size.check(plan.planes, plan.working, limits)?;
        input = Some(bytes);
        state = CodecState::Jpx(Box::new(plan));
        (components, bits, color)
    } else {
        let space = space.ok_or_else(|| repair("image XObject without /ColorSpace: not drawn"))?;
        let bits = match image.bits {
            Some(b @ (1 | 2 | 4 | 8 | 16)) => b as u8,
            _ => {
                return Err(repair(
                    "/BitsPerComponent is not one of 1, 2, 4, 8, 16: not drawn",
                ));
            }
        };
        (space.components(), bits, None)
    };
    if components == 0 || components > usize::from(MAX_COMPONENTS) {
        return Err(not_ready(format!("{components} image components")));
    }

    // /Decode (§8; M8). The default — PDF 32000-1, Table 90: Indexed [0 2^bpc − 1], Lab [0 100 amin
    // amax bmin bmax] by /Range, ICCBased — the /Range of the profile stream; others [0 1]. Lab and
    // ICCBased — by the standard, the comparison with gs — family Z A3 (measurement M4 of step 7).
    let n = 1u32 << bits;
    // For JPX without `/ColorSpace` that is not a mask `/Decode` has no effect (ISO 32000-2 §7.4.9,
    // Table 87: "If ColorSpace is absent"; gs applies it, K9 — a known divergence, decision
    // 2026-11-29); beside `/ColorSpace` it applies.
    let jpx_decode = codec == Codec::Jpx && !stencil && space.is_none();
    // Past a reference chain. Without it the default pairs are the `/Decode`: only then do
    // they wait for an ICCBased profile's header.
    let written = dict::get_end(doc, dict, dict::is_inline(image.src), b"Decode", b"D")?
        .filter(|_| !jpx_decode);
    let defaults = written.is_none();
    let mut ranged = None;
    let mut pairs = match space {
        Some(ColorSpace::Indexed { .. }) => vec![(0.0, (n - 1) as f32); components],
        Some(space) => {
            let default = default_pairs(doc, space, components, work, false)?;
            let pairs = default.pairs.clone();
            ranged = Some(default).filter(|default| defaults && default.asks());
            pairs
        }
        None => match &jpx_color {
            Some(JpxColor::Lab(range)) => {
                let [a0, a1, b0, b1] = range.get();
                vec![(0.0, 100.0), (a0, a1), (b0, b1)]
            }
            // As an ICCBased space of the profile (ISO 32000-2 §8.6.5.5).
            Some(JpxColor::Icc(profile)) if profile.get(16..20) == Some(&b"Lab "[..]) => {
                ifpdf_content::LAB_RANGE.to_vec()
            }
            _ => vec![(0.0, 1.0); components],
        },
    };
    if jpx_decode
        && !image.opacity
        && dict::get(doc, dict, dict::is_inline(image.src), b"Decode", b"D")?.is_some()
    {
        notes.by_standard("JPX: /Decode has no effect without /ColorSpace (ISO 32000-2 §7.4.9)");
    }
    // Pairs as written (double) — for the `Indexed` index by the standard (§8.6.6.3).
    let mut exact: Vec<(f64, f64)> = Vec::new();
    if let Some(item) = written {
        let list = dict::numbers(doc, &item, 2 * components, work)?
            .ok_or_else(|| not_ready("/Decode is not an array"))?;
        if list.iter().any(Option::is_none) {
            return Err(repair("/Decode with a non-number: not drawn"));
        }
        if list.len() % 2 != 0 {
            return Err(not_ready("odd /Decode"));
        }
        for (c, pair) in pairs.iter_mut().enumerate() {
            // Missing pairs — [0 1] (E11), extra ones have no effect.
            let written = match (
                list.get(2 * c).copied().flatten(),
                list.get(2 * c + 1).copied().flatten(),
            ) {
                (Some(d0), Some(d1)) => (d0, d1),
                _ => (0.0, 1.0),
            };
            let written = match &state {
                CodecState::Jpx(plan) => plan.index_range(c, written),
                _ => written,
            };
            *pair = (written.0 as f32, written.1 as f32);
            exact.push(written);
        }
    }
    // The `Indexed` index is the sample itself (ISO 32000-1 §8.6.6.3): for 16 bits without gs's
    // `frac` (samples 1, 3 give indices 0, 2 in gs — X6, a known divergence).
    let rules = Rules {
        frac16: !indexed,
        ..Rules::default()
    };
    let decode = Decode::new(&pairs, bits, rules).with_exact(&exact);
    let pending = match space {
        Some(ColorSpace::IccBased {
            n: 3,
            profile: Src::Value(profile),
            ..
        }) if defaults && components == 3 => Some(Pending {
            profile: profile.clone(),
            bits,
            rules,
        }),
        _ => None,
    };
    let ranged = ranged.map(|default| Ranged {
        default,
        bits,
        rules,
    });

    // The colour key (§5.3), past a reference chain.
    let mut key = None;
    if !stencil
        && !image.opacity
        && let Some(item) = dict
            .get(b"Mask")
            .map(|o| dict::resolve_end(doc, o))
            .transpose()?
            .flatten()
        && let Some(list) = dict::numbers(doc, &item, 2 * components, work)?
    {
        let numbers: Option<Vec<f64>> = list.into_iter().collect();
        let numbers = numbers.ok_or_else(|| not_ready("/Mask with a non-number"))?;
        // 16 bits — with samples (ISO 32000-1 §8.9.6.4), not with gs's `frac` (§5.3, M21, M22 — a
        // known divergence).
        // JPX: the numbers are in units of the precision sample p (§8.9.6.4), the sample — to
        // `bits`; where the sample loses the coded value, the decoder compares.
        let numbers = match &mut state {
            CodecState::Jpx(plan) if plan.loses_codes() && plan.keep.len() == components => {
                plan.set_key(&numbers, limits)?;
                key = plan.key.clone();
                None
            }
            CodecState::Jpx(plan) => crate::jpx::key_numbers(&numbers, plan),
            _ => Some(numbers),
        };
        if let Some(numbers) = numbers {
            key = ColorKey::new(&numbers, bits, components, indexed, false)?;
        }
    }

    // The row size and the data limit: for decompression and the codec — by W·H before
    // decompression; without filters the data is the stream itself, already in the file's memory
    // (A5: 2^31 × 1 and 10 bytes — G 'less data').
    let row_bits = u64::from(width) * components as u64 * u64::from(bits);
    let row_bytes = row_bits.div_ceil(8);
    let need = row_bytes.saturating_mul(u64::from(height));
    if !names.is_empty() && need > limits.image_bytes {
        return Err(limit_error("image_bytes", need, limits.image_bytes));
    }
    let row_bytes = usize::try_from(row_bytes)
        .map_err(|_| limit_error("image_bytes", row_bytes, limits.image_bytes))?;
    // Held with OpenJPEG's memory: what the decode holds past the output of the dictionary's size.
    if let CodecState::Jpx(plan) = &state {
        codec_memory = plan.held(need);
    }

    // The codec: parameters and headers before decompression.
    match codec {
        Codec::Ccitt => {
            let params = ccitt_params(doc, codec_parms)?;
            if params.memory() > limits.codec_memory {
                return Err(limit_error(
                    "codec_memory",
                    params.memory(),
                    limits.codec_memory,
                ));
            }
            codec_memory = params.memory();
            state = CodecState::Ccitt(params);
        }
        Codec::Jbig2 => {
            let bytes = codec_input(
                doc, image.src, here, &links, predictor, limits, work, &mut notes,
            )
            .map_err(|error| external_limit(error, external.is_some()))?;
            let mut outside = false;
            let globals = match codec_parms.and_then(|p| p.get(b"JBIG2Globals")) {
                Some(object) => {
                    let item = dict::resolve(doc, object)?;
                    match item.as_ref().and_then(Item::stream) {
                        Some(stream) => {
                            outside = stream.dict.get(b"F").is_some();
                            let (data, _) = charged_decode(
                                stream.data.len(),
                                limits,
                                work,
                                |budget, work, out| {
                                    doc.decode(stream, budget, work, |b| out.extend_from_slice(b))
                                },
                            )?;
                            let shared = jbig2::scan_globals(&data)?;
                            if shared.0.truncated {
                                notes.warn("JBIG2: /JBIG2Globals truncated or garbage: skipped");
                            }
                            Some((data, shared))
                        }
                        None => None,
                    }
                }
                None => None,
            };
            // The dictionaries of the globals: kept through the page, decoded once a pass.
            //
            let scan = jbig2::scan_page(&bytes, globals.as_ref().map(|(_, s)| s), Some(height))?;
            let globals = globals.map(|(data, (scan, _))| Box::new(jbig2::Globals { data, scan }));
            // The memory of `hayro-jbig2`: 2 page rasters, region rasters, the headers of data and
            // global segments, the global data. Without a page there is no decompression.
            //
            if scan.page.is_some() {
                let page = scan.page_bytes();
                if page > limits.image_bytes {
                    return Err(limit_error("image_bytes", page, limits.image_bytes));
                }
                let need = scan.memory().saturating_add(
                    globals
                        .as_ref()
                        .map_or(0, |g| g.scan.headers() + g.data.len() as u64),
                );
                if need > limits.codec_memory {
                    return Err(limit_error("codec_memory", need, limits.codec_memory));
                }
                codec_memory = need;
            }
            input = Some(bytes);
            state = CodecState::Jbig2 {
                scan: Box::new(scan),
                globals,
                outside,
            };
        }
        Codec::Dct => {
            // `/ColorTransform` acts without an Adobe marker (ISO 32000-1, Table 13; gs does not
            // read it — a known divergence, decision 2026-11-29).
            let transform = match codec_parms.and_then(|p| p.get(b"ColorTransform")) {
                Some(object) => match dict::resolve(doc, object)?
                    .as_ref()
                    .and_then(dict::Item::object)
                {
                    Some(Object::Int(v @ (0 | 1))) => Some(*v as u8),
                    _ => None,
                },
                None => None,
            };
            state = CodecState::Dct(transform);
        }
        Codec::Jpx | Codec::None => {}
    }

    let branch = if stencil || (components == 1 && bits <= 8) {
        Branch::Mono
    } else if bits == 16 {
        Branch::Frac
    } else {
        Branch::Color
    };
    let layout = Layout {
        width,
        height,
        components: components as u8,
        bits,
        row_bytes,
        stencil,
        branch,
        codec,
        jpx: jpx_color,
        codec_memory,
    };
    let mut opened = Opened {
        mask: false,
        threads: 1,
        room: None,
        ran: crate::dct::Ran::default(),
        build: false,
        built: None,
        pending,
        answer: None,
        profile: None,
        ranged,
        doc,
        src: image.src,
        raw: names.is_empty(),
        inline,
        external,
        limits: *limits,
        layout,
        decode,
        key,
        links,
        predictor,
        codec: state,
        input,
        notes,
    };
    if settle {
        opened.settle(None, work);
    }
    Ok(opened)
}

/// `/DecodeParms` CCITT (§6.4).
fn ccitt_params(doc: &Document, parms: Option<&Dict>) -> Result<ccitt::Params, Error> {
    let mut params = ccitt::Params::default();
    let Some(parms) = parms else {
        return Ok(params);
    };
    if let Some(k) = dict::int(doc, parms, b"K")? {
        params.k = k;
    }
    if let Some(columns) = dict::int(doc, parms, b"Columns")? {
        params.columns = u32::try_from(columns)
            .ok()
            .filter(|c| *c >= 1)
            .ok_or_else(|| not_ready("CCITT /Columns outside 1…2^32"))?;
    }
    if let Some(rows) = dict::int(doc, parms, b"Rows")? {
        params.rows = u32::try_from(rows).unwrap_or(0);
    }
    if let Some(v) = dict::boolean(doc, parms, b"EndOfLine")? {
        params.end_of_line = v;
    }
    if let Some(v) = dict::boolean(doc, parms, b"EncodedByteAlign")? {
        params.byte_align = v;
    }
    if let Some(v) = dict::boolean(doc, parms, b"EndOfBlock")? {
        params.end_of_block = v;
    }
    if let Some(v) = dict::boolean(doc, parms, b"BlackIs1")? {
        params.black_is_1 = v;
    }
    if let Some(v) = dict::int(doc, parms, b"DamagedRowsBeforeError")? {
        params.damaged_rows = v;
    }
    Ok(params)
}

/// The codec input: the data after the filters before it, whole, within the `image_bytes` limit and
/// what the page counter `work` has left, charged by [`charged_decode`]. `here`: the inline or
/// external data, decoded here with the document's repair kind `adler32`, whose note goes to
/// `notes`.
#[allow(clippy::too_many_arguments)]
fn codec_input(
    doc: &Document,
    src: &Src,
    here: Option<&[u8]>,
    links: &[Link],
    predictor: Option<Predictor>,
    limits: &Limits,
    work: &mut Work,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    match (here, src) {
        (Some(data), _) => {
            let filters: Vec<Filter> = links.iter().map(|l| l.filter).collect();
            let params: Vec<Params> = links.iter().map(|l| l.params).collect();
            let (out, warnings) = charged_decode(data.len(), limits, work, |budget, work, out| {
                filter::decode_predicted_repair(
                    data,
                    &filters,
                    &params,
                    predictor,
                    budget,
                    work,
                    |b| out.extend_from_slice(b),
                    adler32(doc),
                )
            })?;
            for warning in warnings.iter().filter(|w| w.code == "pdf.repair_adler32") {
                note_warning(notes, warning, false, true);
            }
            Ok(out)
        }
        (None, Src::Value(value)) => {
            let stream = value
                .stream()
                .ok_or_else(|| not_ready("image XObject is not a stream"))?;
            charged_decode(stream.data.len(), limits, work, |budget, work, out| {
                doc.decode(stream, budget, work, |b| out.extend_from_slice(b))
            })
            .map(|(out, _)| out)
        }
        (None, Src::Inline(_)) => Err(not_ready("inline image without data")),
    }
}

/// Decode a chain of filters whole, within `image_bytes` and what the page counter `page` has
/// left, and charge the page what was done, on an error too. `decode` gets the budget, a counter
/// of its own, which tells the limit `image_work` from `image_bytes`, and the output. The charge
/// is the largest of three: the output of every filter; the length of the result (data without a
/// filter); half the `input` bytes, as the first filter can read any number of them and give
/// nothing (encoders give at least a byte for two).
///
fn charged_decode<T>(
    input: usize,
    limits: &Limits,
    page: &mut Work,
    decode: impl FnOnce(usize, &mut Work, &mut Vec<u8>) -> Result<T, ifpdf_model::Error>,
) -> Result<(Vec<u8>, T), Error> {
    let budget = usize::try_from(limits.image_bytes).unwrap_or(usize::MAX);
    let left = page.left();
    let start = left.min(budget);
    let mut work = Work::new(start);
    let mut out = Vec::new();
    let result = decode(budget, &mut work, &mut out);
    let lost = start.saturating_sub(work.left());
    charge(page, lost.max(out.len()).max(input / 2))?;
    match result {
        Ok(more) => Ok((out, more)),
        Err(error) => Err(codec_input_error(error, limits, left)),
    }
}

/// A codec input decompression error; `left` — the page counter's remainder at the start: less than
/// `image_bytes` — the `image_work` limit.
fn codec_input_error(error: ifpdf_model::Error, limits: &Limits, left: usize) -> Error {
    match error.kind {
        ErrorKind::Limit if (left as u64) < limits.image_bytes => {
            limit_error("image_work", (left as u64).saturating_add(1), left as u64)
        }
        ErrorKind::Limit => from_model(error, "image_bytes", limits.image_bytes),
        ErrorKind::Unsupported => not_ready(format!("decompression: {}", error.message)),
        _ => repair(format!(
            "decompression error of the codec input, not drawn: {}",
            error.message
        )),
    }
}

/// Cutting a byte stream into image rows. A row grows as data arrives: with 10 bytes of an image of
/// width 2^31, 10 bytes are allocated, not a row (A5).
struct Cut<'f, F: FnMut(u32, &[u8]) -> Flow> {
    row: Vec<u8>,
    row_bytes: usize,
    y: u32,
    height: u32,
    extra: u64,
    stopped: bool,
    callback: &'f mut F,
}

impl<F: FnMut(u32, &[u8]) -> Flow> Cut<'_, F> {
    /// A row the block holds whole goes to the callback straight from the block; the row buffer
    /// takes only a row split across blocks.
    fn feed(&mut self, mut block: &[u8]) {
        while !block.is_empty() {
            if self.y >= self.height {
                self.extra += block.len() as u64;
                return;
            }
            if self.row.is_empty()
                && let Some((whole, tail)) = block.split_at_checked(self.row_bytes)
            {
                if !self.stopped && (self.callback)(self.y, whole) == Flow::Stop {
                    self.stopped = true;
                }
                self.y += 1;
                block = tail;
                continue;
            }
            let take = (self.row_bytes - self.row.len()).min(block.len());
            let (head, tail) = block.split_at(take);
            self.row.extend_from_slice(head);
            block = tail;
            if self.row.len() == self.row_bytes {
                if !self.stopped && (self.callback)(self.y, &self.row) == Flow::Stop {
                    self.stopped = true;
                }
                self.y += 1;
                self.row.clear();
            }
        }
    }
}

/// The length of the gap between stream data and the keyword `endstream` when it is one of the
/// sequences measured against gs 10.08 (`s196_e1_edges`): LF, CR, CR LF, SP LF, SP CR LF.
///
fn before_endstream(after: &[u8]) -> Option<usize> {
    [&b"\n"[..], b"\r", b"\r\n", b" \n", b" \r\n"]
        .into_iter()
        .find(|gap| {
            after
                .strip_prefix(*gap)
                .is_some_and(|rest| rest.starts_with(b"endstream"))
        })
        .map(<[u8]>::len)
}

/// A decompression warning → kind R3 (M1, M9). `pdf.gs_repair` (a passed predictor tail) is
/// drawn as gs draws it; `excess` — the tail lies past the image: class 2. `pdf.repair_adler32`
/// gives no note for data `Document::decode` decodes: it records it for the source file, whose
/// repair warnings carry it once. For data decoded `here` (inline or external) it is the image
/// warning "pdf.repair_adler32: …". `pdf.by_standard` is the image note of that kind.
///
fn note_warning(notes: &mut Notes, warning: &Warning, excess: bool, here: bool) {
    match warning.code {
        "pdf.repair_adler32" if !here => {}
        "pdf.by_standard" => notes.by_standard(warning.text.clone()),
        "pdf.predictor_real" => notes.repair("/Predictor in fractional notation"),
        "pdf.gs_repair" if excess => notes.warn(warning.text.clone()),
        "pdf.gs_repair" => notes.drawn(warning.text.clone()),
        "pdf.flate_checksum" => {
            notes.warn("FlateDecode: incomplete adler32 (class 2)");
        }
        code => notes.warn(format!("{code}: {}", warning.text)),
    }
}

/// The repair kind `adler32` of the document's set.
fn adler32(doc: &Document) -> bool {
    doc.repair().contains(RepairKind::Adler32)
}

/// Charge `bytes` from the page's common decompression counter.
pub(crate) fn charge(work: &mut Work, bytes: usize) -> Result<(), Error> {
    if bytes > work.left() {
        return Err(limit_error("image_work", bytes as u64, work.left() as u64));
    }
    *work = Work::new(work.left() - bytes);
    Ok(())
}

/// A codec's work in pixels (JBIG2, CCITT, JPX) — before decompression, into `image_work`.
pub(crate) fn charge_pixels(work: &mut Work, pixels: u64) -> Result<(), Error> {
    charge(work, usize::try_from(pixels).unwrap_or(usize::MAX))
}

impl Opened<'_> {
    pub fn layout(&self) -> Layout {
        self.layout.clone()
    }

    /// Settles the default `/Decode` of an ICCBased `/N 3` image without `/Decode`
    /// ([`crate::open_deferred`]): a profile header naming the `Lab ` data colour space gives the
    /// Lab range of the profile ([`ifpdf_content::LAB_RANGE`]), whatever `/Range`. `answer`, the
    /// answer of a record of the same reading ([`Opened::header_answer`]), is taken as it is:
    /// nothing is read. Without it the header is read within `ifpdf-image`'s cap and the
    /// remainder of `work`, charged to it. Any other image, or a settled one: no effect.
    pub fn settle(&mut self, answer: Option<bool>, work: &mut Work) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let lab = answer.unwrap_or_else(|| lab_header(self.doc, &pending.profile, work));
        if lab {
            let pairs: Vec<(f32, f32)> = ifpdf_content::LAB_RANGE.to_vec();
            self.decode = Decode::new(&pairs, pending.bits, pending.rules);
            self.ranged = None;
        }
        self.answer = Some(lab);
        self.profile = Some(pending.profile);
    }

    /// Whether the default `/Decode` waits for [`Opened::settle`].
    pub fn header_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the default `/Decode`, once settled ([`Opened::settle`]), waits for
    /// [`Opened::answer_numbers`]: the ICCBased space has a `/Range` other than [0 1] per component
    /// and its header, where one was read, does not name Lab data. Until then, and without an
    /// answer, the pairs are [0 1].
    pub fn asks_numbers(&self) -> bool {
        self.ranged.is_some()
    }

    /// Sets the default `/Decode` by the answer of the colour conversion
    /// (`ifpdf_color::Converter::image_numbers`), which alone knows whether the profile is
    /// processed. No effect where [`Opened::asks_numbers`] is false.
    pub fn answer_numbers(&mut self, numbers: IccNumbers) {
        if let Some(mut ranged) = self.ranged.take()
            && numbers != IccNumbers::Unit
        {
            ranged.default.answer(numbers);
            self.decode = Decode::new(ranged.default.pairs(), ranged.bits, ranged.rules);
        }
    }

    /// The header's answer of [`Opened::settle`]: `Some(true)` where the pairs took the Lab
    /// range, `Some(false)` where the header does not name Lab data or was not read; `None` where nothing waited for a
    /// header, or not settled yet.
    pub fn header_answer(&self) -> Option<bool> {
        self.answer
    }

    /// The sample numbers by `/Decode` (§3.2–3.5); for an `ImageMask`, the mask pair.
    pub fn decode(&self) -> &Decode {
        &self.decode
    }

    /// The colour key (§5.3), if it is in effect.
    pub fn color_key(&self) -> Option<&ColorKey> {
        self.key.as_ref()
    }

    /// The bits of a sample in JPEG 2000 data: of the first component the rows hold, the index of an
    /// `Indexed` image. The rows can have more ([`Layout::bits`]). `None` for another codec.
    pub fn jpx_precision(&self) -> Option<u8> {
        match &self.codec {
            CodecState::Jpx(plan) => plan.precisions.first().copied(),
            _ => None,
        }
    }

    /// The image rows of `layout().row_bytes` bytes each, as decompression goes. Too little data is
    /// G, the rows are delivered to the end; extra data is class 2 (M2). `Flow::Stop` in the answer
    /// stops the delivery of rows.
    pub fn rows(
        &mut self,
        work: &mut Work,
        row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<Notes, Error> {
        self.read(work, None, row)
    }

    /// As [`Opened::rows`], then the incomplete last row completed with `fill` bytes and every
    /// missing row as `row_bytes` bytes of `fill`: the callback sees all `/Height` rows (gs
    /// uses the present part of the incomplete row of a short smoothed `ImageMask` and takes
    /// every missing sample as 1). The E1 note is as in [`Opened::rows`].
    pub fn rows_padded(
        &mut self,
        work: &mut Work,
        fill: u8,
        row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<Notes, Error> {
        self.read(work, Some(fill), row)
    }

    fn read(
        &mut self,
        work: &mut Work,
        pad: Option<u8>,
        mut row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<Notes, Error> {
        let mut notes = self.notes.clone();
        let budget = usize::try_from(self.limits.image_bytes).unwrap_or(usize::MAX);
        // The bytes decoded from an XObject stream without a codec (rule P, the excess tail).
        let mut decoded = 0u64;
        // Short data without a filter before a gap that is not measured (rule T).
        let mut unmeasured_gap = false;
        let mut cut = Cut {
            row: Vec::with_capacity(self.layout.row_bytes.min(1 << 16)),
            row_bytes: self.layout.row_bytes,
            y: 0,
            height: self.layout.height,
            extra: 0,
            stopped: false,
            callback: &mut row,
        };
        // A fault of `Work::fault` in the image XObject's own data.
        let mut fault = false;
        // The data of an external file, whose decode over the image work left is
        // [`Error::External`] ([`external_limit`]); the work left at the start tells the limit, as
        // for the codec input ([`codec_input_error`]).
        let external = self.inline.is_none() && self.external.is_some();
        let left = work.left();
        let failure = match &mut self.codec {
            CodecState::None => {
                // Data without a filter is not charged by `ifpdf-cos` (no decompression): it is
                // charged here, as much as the image takes.
                let here = self.inline.or(self.external.as_deref());
                if self.raw {
                    let len = match (here, self.src) {
                        (Some(data), _) => data.len(),
                        (None, Src::Value(value)) => {
                            value.stream().map_or(0, |stream| stream.data.len())
                        }
                        (None, Src::Inline(_)) => 0,
                    };
                    let need = self.layout.row_bytes as u64 * u64::from(self.layout.height);
                    charge(
                        work,
                        usize::try_from(need).map_or(len, |need| len.min(need)),
                    )
                    .map_err(|error| external_limit(error, external))?;
                }
                let result = match (here, self.src) {
                    (Some(data), _) => {
                        let filters: Vec<Filter> = self.links.iter().map(|l| l.filter).collect();
                        let params: Vec<Params> = self.links.iter().map(|l| l.params).collect();
                        // External data are decoded whole before a row is painted, so an image
                        // left out for a decode over the image work paints nothing; the bytes
                        // past W·H are counted, not kept, as `Cut` does.
                        let need = usize::try_from(
                            self.layout.row_bytes as u64 * u64::from(self.layout.height),
                        )
                        .unwrap_or(usize::MAX);
                        let mut held = Vec::new();
                        let mut over = 0u64;
                        let result = filter::decode_predicted_repair(
                            data,
                            &filters,
                            &params,
                            self.predictor,
                            budget,
                            work,
                            |b| {
                                if !external {
                                    return cut.feed(b);
                                }
                                let (kept, past) =
                                    b.split_at(need.saturating_sub(held.len()).min(b.len()));
                                held.extend_from_slice(kept);
                                over += past.len() as u64;
                            },
                            adler32(self.doc),
                        );
                        if external
                            && !matches!(&result, Err(error) if error.kind == ErrorKind::Limit)
                        {
                            cut.feed(&held);
                            cut.extra += over;
                        }
                        result
                    }
                    (None, Src::Value(value)) => {
                        let stream = value
                            .stream()
                            .ok_or_else(|| not_ready("image XObject is not a stream"))?;
                        // Rule P: the incomplete last predictor row of image XObject data
                        // without a codec is passed, as gs does; only here.
                        work.set_tail(true);
                        // The bytes inflated before the fault are passed; not for a mask.
                        //
                        //
                        work.set_partial(!self.mask);
                        let mut append = |b: &[u8]| {
                            decoded += b.len() as u64;
                            cut.feed(b)
                        };
                        // The build of the Flate restart index, the same decode.
                        let need = self.layout.row_bytes as u64 * u64::from(self.layout.height);
                        let mut index = None;
                        let result = if self.build && !self.raw && need >= INDEX_MIN {
                            let span = need.div_ceil(64).max(1 << 20);
                            let row_bytes = self.layout.row_bytes;
                            self.doc
                                .decode_indexed(stream, budget, work, &mut append, row_bytes, span)
                                .map(|(decoded, built)| {
                                    index = built;
                                    decoded
                                })
                        } else {
                            self.doc.decode(stream, budget, work, &mut append)
                        };
                        work.set_tail(false);
                        fault = work.fault().is_some();
                        work.set_partial(false);
                        let height = u64::from(self.layout.height);
                        self.built = index.filter(|index| {
                            result.is_ok() && !fault && !(index.tail() && index.rows() < height)
                        });
                        // Rule T: data without a filter shorter than W·H takes the measured
                        // end-of-line bytes before `endstream`, as gs does; never past the
                        // shortfall. Another gap is not measured: E1 stays G.
                        if self.raw && result.is_ok() && cut.y < cut.height {
                            let missing = u64::from(cut.height - cut.y)
                                .saturating_mul(cut.row_bytes as u64)
                                .saturating_sub(cut.row.len() as u64);
                            let data = &stream.data;
                            let after = data.bytes().get(data.range().end..).unwrap_or_default();
                            match before_endstream(after) {
                                Some(gap) => {
                                    let fed = gap.min(usize::try_from(missing).unwrap_or(gap));
                                    // At most 3 bytes past the charged data: not charged.
                                    cut.feed(after.get(..fed).unwrap_or_default());
                                    notes.drawn(format!(
                                        "{fed} bytes before endstream taken as image data"
                                    ));
                                }
                                None => unmeasured_gap = true,
                            }
                        }
                        result.map(|decoded| decoded.warnings)
                    }
                    (None, Src::Inline(_)) => {
                        return Err(not_ready("inline image without data"));
                    }
                };
                // A passed predictor tail that lies wholly past `/Height` rows: the image was
                // complete without it, the note is class 2 like E2.
                let excess = self
                    .predictor
                    .map(|p| p.row_bytes())
                    .filter(|&n| n > 0)
                    .is_some_and(|n| decoded % n <= cut.extra);
                match result {
                    Ok(warnings) => {
                        for warning in &warnings {
                            note_warning(&mut notes, warning, excess, here.is_some());
                        }
                        None
                    }
                    Err(error) => Some(error),
                }
            }
            codec => {
                // The codec input is charged to `image_work` by [`codec_input`]. JPX and JBIG2 read
                // and charged it (and `/JBIG2Globals`) at opening.
                let mut input = match self.input.take() {
                    Some(bytes) => bytes,
                    None => codec_input(
                        self.doc,
                        self.src,
                        self.inline.or(self.external.as_deref()),
                        &self.links,
                        self.predictor,
                        &self.limits,
                        work,
                        &mut notes,
                    )
                    .map_err(|error| external_limit(error, self.external.is_some()))?,
                };
                // Every codec charges its work before decompression: DCT output × scans itself, JBIG2 its pixels
                // at each pass, CCITT its pixels, JPX its output of the codestream size ([`jpx::Size::work`]).
                //
                let output = match codec {
                    CodecState::Jpx(plan) => {
                        charge_pixels(work, plan.size.work())?;
                        jpx::decode(&input, plan, &self.limits, self.room, &mut notes)?
                    }
                    CodecState::Jbig2 { scan, globals, .. } => {
                        if scan.page.is_some_and(|(w, h, _)| {
                            (w, h) != (self.layout.width, self.layout.height)
                        }) {
                            notes.warn(
                                "JBIG2: page size is not as in the dictionary: a byte stream",
                            );
                        }
                        let bounds = jbig2::Bounds {
                            memory: self.layout.codec_memory,
                            limits: &self.limits,
                            room: self.room,
                        };
                        let mut working = 0;
                        let rows = jbig2::decode(
                            std::mem::take(&mut input),
                            globals.as_deref_mut(),
                            scan,
                            &bounds,
                            work,
                            &mut working,
                            &mut notes,
                        );
                        // One working set, whatever the threads and the charge.
                        self.ran = crate::dct::Ran {
                            needs: crate::dct::Needs {
                                set: working,
                                bands: false,
                                charge: 0,
                            },
                            working,
                            ..Default::default()
                        };
                        rows?
                    }
                    CodecState::Ccitt(params) => {
                        if params.columns != self.layout.width
                            || self.layout.bits != 1
                            || self.layout.components != 1
                        {
                            notes.warn("CCITT: /Columns is not as /Width: the byte stream is cut by image rows");
                        }
                        let need = self.layout.row_bytes as u64 * u64::from(self.layout.height);
                        let rows = need.div_ceil(params.row_bytes().max(1) as u64);
                        let rows = u32::try_from(rows).unwrap_or(u32::MAX);
                        charge_pixels(
                            work,
                            u64::from(params.columns).saturating_mul(u64::from(rows)),
                        )?;
                        ccitt::decode(&mut input, params, rows, work, &mut notes)?
                    }
                    CodecState::Dct(transform) => {
                        let (bytes, w, h) = crate::dct::decode(
                            &input,
                            *transform,
                            &self.limits,
                            work,
                            &mut notes,
                            self.inline.is_some(),
                            self.threads,
                            self.room,
                            &mut self.ran,
                        )?;
                        if (w, h) != (self.layout.width, self.layout.height) {
                            notes.warn("DCT: size is not as in the dictionary: a byte stream");
                        }
                        bytes
                    }
                    CodecState::None => Vec::new(),
                };
                cut.feed(&output);
                None
            }
        };
        if let Some(error) = failure {
            match error.kind {
                ErrorKind::Limit => {
                    let what = if work.left() == 0
                        || (external && (left as u64) < self.limits.image_bytes)
                    {
                        "image_work"
                    } else {
                        "image_bytes"
                    };
                    return Err(external_limit(
                        limit_error(
                            what,
                            self.limits.image_bytes.saturating_add(1),
                            self.limits.image_bytes,
                        ),
                        external,
                    ));
                }
                ErrorKind::Unsupported => {
                    notes.not_ready(format!("decompression: {}", error.message))
                }
                _ => {
                    let text =
                        format!("decompression error, the rows before it: {}", error.message);
                    // Drawn, in every reading.
                    if fault {
                        notes.drawn(text);
                    } else {
                        notes.repair(text);
                    }
                }
            }
        }
        let (y, extra) = (cut.y, cut.extra);
        if y < self.layout.height {
            let text = format!("data is less than W·H: rows {y} of {}", self.layout.height);
            // Rule R: measured against gs without a codec (the standard filters and predictors),
            // with DCT and CCITT; JBIG2 and JPX output is not measured.
            match self.codec {
                CodecState::Jbig2 { .. } | CodecState::Jpx(_) => notes.repair(text),
                _ if unmeasured_gap => {
                    notes.repair(format!("{text} — bytes before endstream not measured"))
                }
                _ => notes.drawn(text),
            }
        }
        if extra > 0 {
            notes.warn("data is more than W·H: the excess has no effect");
        }
        if let Some(fill) = pad
            && y < self.layout.height
        {
            let missing = u64::from(self.layout.height - y)
                .saturating_mul(self.layout.row_bytes as u64)
                .saturating_sub(cut.row.len() as u64);
            let block = vec![fill; self.layout.row_bytes.clamp(1, 1 << 16)];
            // They cost their bytes, as rows that are there do.
            if missing > 0 && !cut.stopped {
                charge_pixels(work, missing)?;
            }
            let mut left = missing;
            while left > 0 && !cut.stopped {
                let n = left.min(block.len() as u64) as usize;
                cut.feed(block.get(..n).unwrap_or_default());
                left -= n as u64;
            }
        }
        Ok(notes)
    }
}

/// The decoded bytes an ICCBased profile stream may take for reading its header in
/// [`default_pairs`] (`ifpdf-image`'s own cap). Past it the header is unknown and the pairs are
/// the colour conversion's to answer.
const ICC_HEADER_BYTES: usize = 4 << 20;

/// Whether an ICCBased space of `/N` `n` has a profile whose header names the `Lab ` data colour
/// space: read for `/N 3` only (the count of Lab), within [`ICC_HEADER_BYTES`] and the remainder of
/// the page's decompression counter `work`, which is charged with the bytes decoded (on a fault
/// too). A spent counter or cap leaves the header unknown, as one of another data space.
fn lab_profile(doc: &Document, n: u8, profile: &Src, work: &mut Work) -> bool {
    match profile {
        Src::Value(value) if n == 3 => lab_header(doc, value, work),
        _ => false,
    }
}

/// Whether the ICCBased profile stream `value` has a header naming the `Lab ` data colour space,
/// read as in [`lab_profile`].
fn lab_header(doc: &Document, value: &ifpdf_model::Value, work: &mut Work) -> bool {
    let left = work.left();
    let (header, spent) = ifpdf_content::icc_header(doc, value, ICC_HEADER_BYTES.min(left));
    *work = Work::new(left.saturating_sub(spent));
    header.lab()
}

/// The default `/Decode` pairs of Lab and ICCBased (ISO 32000-2 Table 88): Lab — L [0 100] and a, b
/// by `/Range` (none — [−100 100]), ICCBased — [0 1] per component. With `header` the profile
/// header is read, charged to the page's decompression counter `work` ([`lab_profile`]): an
/// ICCBased `/N 3` space whose profile header names the `Lab ` data colour space takes the Lab
/// range of the profile ([`ifpdf_content::LAB_RANGE`]), whatever `/Range` (8.6.5.5, Table 65: the
/// `/Range` "shall match" the profile). Else a `/Range` other than [0 1] per component is kept for
/// the answer of the colour conversion ([`DefaultDecode::asks`]): the values are its own only where
/// the `/Alternate` stands in for the profile. Fewer than 2·N numbers, or not numbers, read as
/// absent. The notes of a `/Range` that does not match are the colour conversion's. The items of a
/// `/Range` beyond 2·N, for Lab beyond 4, are charged to `work` ([`dict::numbers`]).
///
pub(crate) fn default_pairs(
    doc: &Document,
    space: &ColorSpace,
    components: usize,
    work: &mut Work,
    header: bool,
) -> Result<DefaultDecode, Error> {
    let mut pairs = vec![(0.0f32, 1.0f32); components];
    let mut kept = None;
    let range = |src: &Src, allowed: usize, work: &mut Work| -> Result<Option<Vec<f64>>, Error> {
        // A Lab dictionary or an ICCBased profile stream's dictionary.
        let Some(dict) = dict::of(src) else {
            return Ok(None);
        };
        let Some(item) = dict::get(doc, dict, false, b"Range", b"Range")? else {
            return Ok(None);
        };
        Ok(dict::numbers(doc, &item, allowed, work)?.and_then(|list| list.into_iter().collect()))
    };
    match space {
        ColorSpace::Lab(src) => {
            let ab = match range(src, 4, work)?.as_deref() {
                Some(&[a0, a1, b0, b1]) => [(a0, a1), (b0, b1)],
                _ => [(-100.0, 100.0); 2],
            };
            for (pair, value) in pairs.iter_mut().zip([(0.0, 100.0), ab[0], ab[1]]) {
                *pair = (value.0 as f32, value.1 as f32);
            }
        }
        ColorSpace::IccBased { n, profile, .. }
            if header && lab_profile(doc, *n, profile, work) =>
        {
            lab_pairs(&mut pairs);
        }
        ColorSpace::IccBased { profile, .. } => {
            kept = range(profile, 2 * components, work)?
                .filter(|list| list.len() >= 2 * components)
                .map(|list| {
                    let list = list.as_chunks::<2>().0.iter().take(components);
                    list.map(|&[lo, hi]| (lo as f32, hi as f32)).collect()
                })
                .filter(|list| *list != pairs);
        }
        _ => {}
    }
    Ok(DefaultDecode { pairs, range: kept })
}

#[cfg(test)]
mod tests {
    use ifpdf_content::Flow;

    use super::Cut;

    /// The rows a [`Cut`] of 5-byte rows and 6 rows passes for `blocks`, with the callback asking
    /// to stop at row 2; then its row count, extra bytes and stop.
    fn cut(blocks: &[&[u8]]) -> (Vec<(u32, Vec<u8>)>, u32, u64, bool) {
        let mut rows = Vec::new();
        let mut callback = |y: u32, row: &[u8]| {
            rows.push((y, row.to_vec()));
            if y == 2 { Flow::Stop } else { Flow::Continue }
        };
        let mut cut = Cut {
            row: Vec::new(),
            row_bytes: 5,
            y: 0,
            height: 6,
            extra: 0,
            stopped: false,
            callback: &mut callback,
        };
        for block in blocks {
            cut.feed(block);
        }
        let (y, extra, stopped) = (cut.y, cut.extra, cut.stopped);
        (rows, y, extra, stopped)
    }

    /// Blocks with the tail of a row, whole rows and the head of the next, a stop in the middle
    /// of a block, and bytes past the last row give the rows, row numbers, extra bytes and stop
    /// of a byte-by-byte feed. Catches the direct path skipping a buffered head or miscounting
    /// the extra bytes after the last row.
    #[test]
    fn cut_whole_and_split_rows() {
        let data: Vec<u8> = (0..37).collect();
        let bytes: Vec<&[u8]> = data.chunks(1).collect();
        let expected = cut(&bytes);
        assert_eq!(expected.0.len(), 3);
        assert_eq!((expected.1, expected.2, expected.3), (6, 7, true));
        // A row's head; its tail, rows 1 and 2 whole, the head of row 3; the tail of row 3, rows
        // 4 and 5 whole, 7 bytes past the last row.
        let blocks = [&data[..3], &data[3..16], &data[16..]];
        assert_eq!(cut(&blocks), expected);
    }
}
