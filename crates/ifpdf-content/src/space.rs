//! The parse of a colour space (§8.6, Table 62) from a file value or from the dictionary of an
//! inline image. An invalid space is a refusal of the operator (class G).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_model::{Category, Error, Name, Object, Value};

use crate::census::Feature;
use crate::cie::{CalFault, IccHeader};
use crate::color::{ColorSpace, Derived, Src, cmyk_process_space, ink_name};
use crate::font::Refusal;
use crate::image::{DictNote, NoteKind};
use crate::read::{Reads, number, resolve};
use crate::run::{Level, Run};
use crate::state::Group;

/// The parse refusal of an `/Indexed` space without its fourth member or with one that refers to
/// an undefined object (ISO 32000-2 §8.6.6.3, §7.3.10).
const INDEXED_NO_TABLE: &str = "Indexed has no table";

/// The parse refusal of an `/Indexed` lookup that is neither a byte string nor a stream, a direct
/// null included (ISO 32000-2 §8.6.6.3).
const INDEXED_NOT_A_TABLE: &str = "Indexed table is neither a string nor a stream";

/// The parse refusal past the nesting limit [`DEPTH`]: not measured, it keeps refusing at every
/// site (brief S1-138, D1).
const NESTED_TOO_DEEPLY: &str = "colour space is nested too deeply";

/// The parse refusal of a Separation or DeviceN alternate that is Pattern (ISO 32000-2 §8.6.6.4):
/// gs skips `cs` and does not draw an image in such a space (S1-138 measures `s1138_more`
/// `o_sepaltpat`, `s1138_gap` `dn_altpat`).
const ALTERNATE_PATTERN: &str = "alternate colour space is Pattern";

/// The parse refusal of a Separation or DeviceN alternate that is a Separation outside the reading
/// of [`Reading::inner`] (ISO 32000-2 §8.6.6.4): a Separation alternate below the top of the
/// space, a chain of special alternates, an outer `All` or `None` (an inner one is read). Not
/// measured, it keeps refusing at every site (brief S1-148, D1); it is also the refusal the other sites keep
/// for that reading, and the one of a `/Colorants` entry ([`parse_entry`]).
const ALTERNATE_NOT_DEVICE_OR_CIE: &str = "alternate colour space is neither device nor CIE";

/// The parse refusal of a Separation or DeviceN alternate that is `/Indexed` or DeviceN (ISO
/// 32000-2 §8.6.6.4): gs skips `cs` and does not draw an image in such a space (brief S1-148, D1;
/// measures `s1148` `alt_sepdn`, `alt_sepix`, `alt_dndn`, `s1148b` `alt_dnix_*`).
const ALTERNATE_INDEXED_OR_DEVICEN: &str = "alternate colour space is Indexed or DeviceN";

/// The part of the parse refusal of an inner Separation `/All` or `/None` over a broken CalRGB or
/// CalGray that follows the fault's text (brief S1-252, P3h H2).
const INNER_CAL_FAULT: &str = ", under the inner Separation /";

/// The start of the parse refusal of a DeviceN `/Process /ColorSpace` that is, or is an `/All`
/// over, a broken CalRGB or CalGray (brief S1-252, P3h H2), and the words before the fault's text.
const PROCESS_CAL_FAULT: (&str, &str) =
    ("DeviceN /Process /ColorSpace", " a broken CIE dictionary: ");

/// The refusal an image or an inline image gives in a space read as the inner Separation of its
/// Separation alternate ([`Reading::inner`]): gs does not draw it (brief S1-148, D1; measure
/// `s1148` `alt_*_img`).
pub(crate) const ALTERNATE_SEPARATION_IMAGE: &str = "Separation alternate of a Separation or DeviceN (ISO 32000-2 §8.6.6.4): the image is not drawn";

/// The refusal of a Lab space whose `/Range` is not an array of four numbers (ISO 32000-2
/// §8.6.5.4): gs reads it as a space of an unknown family at every measured site (brief S1-172,
/// D6; measure `s1172_more` `lab_*`).
pub(crate) const LAB_RANGE_BROKEN: &str =
    "Lab /Range is not an array of 4 numbers (ISO 32000-2 8.6.5.4)";

/// The note of an `/Indexed` space whose table is shorter than (hival + 1)·m bytes (ISO 32000-2
/// §8.6.6.3), the text of the converter's refusal: at `cs`, `CS` and an image gs reads the missing
/// bytes as 0 and stops on it under `-dPDFSTOPONERROR` (brief S1-148, D7; measure `s1148` `sh_*`).
pub(crate) const SHORT_TABLE: &str =
    "Indexed table is shorter than (hival + 1)·m bytes (ISO 32000-2 §8.6.6.3)";

/// Whether the top of `space` is an `/Indexed` whose table is shorter than (hival + 1)·m bytes
/// (brief S1-148, D7): a string by its length, a stream by its decoded length through
/// [`Reads::table_len`]. A length that is not learnt is not short: the use keeps refusing.
pub(crate) fn short_table(reads: &mut dyn Reads, space: &ColorSpace) -> bool {
    let ColorSpace::Indexed {
        base,
        hival,
        lookup,
    } = space
    else {
        return false;
    };
    let need = (usize::from(*hival) + 1).saturating_mul(base.components());
    let found = match lookup {
        Src::Value(value) => match value.object() {
            Some(Object::Str(bytes)) => Some(bytes.len()),
            _ => reads.table_len(value),
        },
        Src::Inline(Object::Str(bytes)) => Some(bytes.len()),
        Src::Inline(_) => None,
    };
    found.is_some_and(|len| len < need)
}

/// The start of a parse refusal for a member of the space (an `/Indexed` base or lookup, an
/// ICCBased profile, a Separation or DeviceN alternate) whose reference leads to an object above
/// `/Size`: missing by ISO 32000-2 Table 15, where gs reads the object (brief S1-148, D4).
const ABOVE_SIZE: &str = "is above /Size: missing (ISO 32000-2 Table 15), ";

/// Whether a parse refusal is a member above `/Size` ([`ABOVE_SIZE`]): at `cs`, `CS` and an image
/// a `pdf.by_standard` note, never a stop (brief S1-148, D4).
pub(crate) fn above_size(refusal: &str) -> bool {
    refusal.starts_with("object ") && refusal.contains(ABOVE_SIZE)
}

/// A parse refusal as the sites outside `cs`, `CS` and an image give it: without the above-`/Size`
/// start of [`above_size`] (brief S1-148, D4: they keep their refusal text).
fn plain(refusal: Refusal) -> Refusal {
    if above_size(&refusal)
        && let Some(at) = refusal.find(ABOVE_SIZE)
    {
        return refusal[at + ABOVE_SIZE.len()..].to_string();
    }
    refusal
}

/// Whether a parse refusal of [`parse`] keeps refusing where a space that does not parse is
/// otherwise skipped (`cs`, `CS`) or not drawn (an image): the kinds gs does not draw that way or
/// that are not measured (brief S1-138, D1). A nested refusal is passed up unchanged, so the text
/// names the kind wherever it is nested.
pub(crate) fn kept(refusal: &str) -> bool {
    refusal == NESTED_TOO_DEEPLY || refusal == ALTERNATE_NOT_DEVICE_OR_CIE
}

/// The `pdf.content` note of a Pattern space whose underlying space is a Pattern space (brief
/// S1-252, P3h H4).
pub(crate) const PATTERN_UNDER_PATTERN: &str = "Pattern colour space over a Pattern colour space (ISO 32000-2 §8.7.3.3: the scn operands shall include a colour value in the underlying colour space): an uncoloured pattern paints nothing";

/// The `pdf.content` note of an ICCBased stream without an ICC profile header whose `/Alternate`
/// is a Pattern space (brief S1-252, P3h H5).
const ICC_PATTERN_ALTERNATE: &str = "ICCBased stream without an ICC profile header and with a Pattern /Alternate (ISO 32000-2 Table 65): read as that Pattern space";

/// The largest nesting of spaces: the base, the alternate.
const DEPTH: usize = 8;

/// The parse refusal past [`DEPTH`] reached through `/ColorSpace` resource names of the gs reading
/// (brief S1-198, D3; measure `s1198` `ix_loop`): a space that does not parse, not a kept kind, so
/// `cs` skips it and stops on it under `-dPDFSTOPONERROR`.
const NAMES_TOO_DEEPLY: &str =
    "colour space is nested too deeply through /ColorSpace resource names";

/// A space node: a file value (dereferenced) or an inline object.
#[derive(Clone, Debug)]
pub(crate) enum Node {
    File(Value),
    Inline(Object),
}

impl Node {
    fn object(&self) -> Option<&Object> {
        match self {
            Node::File(value) => value.object(),
            Node::Inline(object) => Some(object),
        }
    }

    fn inline(&self) -> bool {
        matches!(self, Node::Inline(_))
    }

    /// An array element after dereferencing.
    fn item(&self, reads: &mut dyn Reads, index: usize) -> Result<Option<Node>, Error> {
        match self {
            Node::File(value) => match value.item(index) {
                Some(child) => Ok(resolve(reads, child)?.map(Node::File)),
                None => Ok(None),
            },
            Node::Inline(Object::Array(items)) => Ok(items.get(index).cloned().map(Node::Inline)),
            Node::Inline(_) => Ok(None),
        }
    }

    fn len(&self) -> usize {
        match self.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        }
    }

    pub(crate) fn name(&self) -> Option<Name> {
        match self.object() {
            Some(Object::Name(name)) => Some(name.clone()),
            _ => None,
        }
    }

    fn src(self) -> Src {
        match self {
            Node::File(value) => Src::Value(value),
            Node::Inline(object) => Src::Inline(object),
        }
    }
}

/// A family by name without resources: `DeviceGray`, `DeviceRGB`, `DeviceCMYK`, `Pattern`; for an
/// inline image also the abbreviations `G`, `RGB`, `CMYK` (Table 93).
pub(crate) fn device(name: &[u8], inline: bool) -> Option<ColorSpace> {
    Some(match name {
        b"DeviceGray" => ColorSpace::DeviceGray,
        b"DeviceRGB" => ColorSpace::DeviceRGB,
        b"DeviceCMYK" => ColorSpace::DeviceCMYK,
        b"Pattern" => ColorSpace::Pattern { base: None },
        b"G" if inline => ColorSpace::DeviceGray,
        b"RGB" if inline => ColorSpace::DeviceRGB,
        b"CMYK" if inline => ColorSpace::DeviceCMYK,
        _ => return None,
    })
}

/// A reading of a space whose parse or drawing refused before S1-138 and which gs draws (brief
/// S1-138, D4, D5, D6): its notes at `cs`, `CS` and an image, and the refusal the other sites keep.
#[derive(Clone, Debug)]
pub(crate) struct Reading {
    pub(crate) notes: Vec<DictNote>,
    /// The refusal of the space before S1-138 (of its first reading that has one); `None`: the
    /// other sites read the space silently (an `/Indexed` hival written as a real; brief S1-148,
    /// D2).
    pub(crate) refusal: Option<Refusal>,
    /// The space is the inner Separation of a Separation or DeviceN whose alternate is that
    /// Separation (brief S1-148, D1): at `cs` and `CS` its note is a stop kind, an image in it is
    /// not drawn ([`ALTERNATE_SEPARATION_IMAGE`]).
    pub(crate) inner: bool,
    /// The space itself is the ICCBased read as the device space of its `/N` under
    /// `-dPDFSTOPONERROR` (brief S1-138, D6): at `cs` and `CS` the colour is kept or zero (brief
    /// S1-148, D6).
    pub(crate) by_n: bool,
    /// The space as read before S1-138 when D6 is its only reading (the ICCBased by `/N` with its
    /// profile, also under `-dPDFSTOPONERROR`): a group `/CS` draws with it ([`as_before`]).
    pub(crate) before: Option<Arc<ColorSpace>>,
    /// Every reading taken is D6's.
    only_d6: bool,
    /// The readings of a name inside the colour space (brief S1-198, D1, D2), without the site
    /// prefix: `cs`, `CS`, an image and an inline image give them with theirs, the other sites
    /// read the space silently.
    pub(crate) named: Vec<DictNote>,
    /// The text of a note among `notes` whose fault makes the space paint nothing (a Separation
    /// `/None` as an alternate): at `cs` and `CS` the colour carries it
    /// ([`crate::state::GState::space_fault`]), and its paints birth their records.
    pub(crate) nothing: Option<String>,
}

/// The refusal of an ICCBased space whose `/N` disagrees with its profile, as the render gives it
/// on a space read by `/N` (S1-50 int. 3): the sites outside D6 keep it (brief S1-138, "Shape").
pub(crate) const N_NOT_PROFILE: &str =
    "ICCBased: /N is not equal to the number of profile channels";

/// Add a reading: its note; the refusal of the first reading that has one stays. `d6`: the
/// reading is D6's; a reading without a refusal does not count against `only_d6`.
fn read_as(
    reading: &mut Option<Reading>,
    kind: NoteKind,
    text: String,
    refusal: Option<Refusal>,
    d6: bool,
) {
    let found = reading.get_or_insert_with(Reading::empty);
    found.notes.push(DictNote {
        omit: None,
        kind,
        text,
    });
    if refusal.is_some() {
        found.only_d6 &= d6;
    }
    if found.refusal.is_none() {
        found.refusal = refusal;
    }
}

impl Reading {
    fn empty() -> Reading {
        Reading {
            notes: Vec::new(),
            refusal: None,
            inner: false,
            by_n: false,
            before: None,
            only_d6: true,
            named: Vec::new(),
            nothing: None,
        }
    }
}

/// Add a reading of a name inside the colour space (brief S1-198, D1, D2): its note, without a
/// refusal.
fn read_named(reading: &mut Option<Reading>, kind: NoteKind, text: String) {
    reading
        .get_or_insert_with(Reading::empty)
        .named
        .push(DictNote {
            omit: None,
            kind,
            text,
        });
}

/// Add the readings of a nested parse that succeeded ([`read_as`] for each).
fn merge(reading: &mut Option<Reading>, found: Option<Reading>) {
    let Some(found) = found else {
        return;
    };
    let target = reading.get_or_insert_with(Reading::empty);
    target.notes.extend(found.notes);
    target.named.extend(found.named);
    target.only_d6 &= found.only_d6;
    target.inner |= found.inner;
    if target.refusal.is_none() {
        target.refusal = found.refusal;
    }
}

/// A parsed space and the readings it took: at the top of the space, at depth 1 in an `/Indexed`
/// base, a Separation or DeviceN alternate and a Pattern base (brief S1-148, D3), an `/Indexed`
/// hival at any depth (D2); a deeper shape is not measured and keeps refusing.
pub(crate) type Parsed = (Arc<ColorSpace>, Option<Arc<Reading>>);

/// The space of a parse at a site outside `cs`, `CS` and an image (brief S1-138, "Sites"): a space
/// read by D4 or D5 keeps the refusal it had before.
/// A reading without a refusal (D2 of S1-148) passes, silently; a member above `/Size` keeps the
/// refusal text it had (D4).
pub(crate) fn strict(found: Result<Parsed, Refusal>) -> Result<Arc<ColorSpace>, Refusal> {
    match found {
        Ok((space, None)) => Ok(space),
        Ok((space, Some(reading))) => match &reading.refusal {
            Some(refusal) => Err(plain(refusal.clone())),
            None => Ok(space),
        },
        Err(refusal) => Err(plain(refusal)),
    }
}

/// The space of a group `/CS` (brief S1-138, "Sites"; diff review P1, F1): a space whose only
/// reading is D6's draws as before S1-138, by its profile; a reading of D4 or D5 keeps its refusal
/// ([`strict`]).
pub(crate) fn as_before(found: Result<Parsed, Refusal>) -> Result<Arc<ColorSpace>, Refusal> {
    if let Ok((_, Some(reading))) = &found
        && let Some(before) = &reading.before
    {
        return Ok(Arc::clone(before));
    }
    strict(found)
}

/// Parse a space with its reading ([`Parsed`]).
pub(crate) fn parse_read(
    reads: &mut dyn Reads,
    node: Node,
) -> Result<Result<Parsed, Refusal>, Error> {
    let mut reading = None;
    let at = Pos {
        top: true,
        reach: true,
        d1: true,
        member: Member::Value,
        names: 0,
    };
    let found = parse_in(reads, node.clone(), 0, at, &mut reading)?;
    if found.is_ok()
        && let Some(reading) = reading.as_mut()
        && reading.only_d6
        && reading.refusal.is_some()
    {
        // Without D6 (`top` false) the parse is the one before S1-138.
        reading.before = parse_in(reads, node, 0, Pos { top: false, ..at }, &mut None)?
            .ok()
            .map(Arc::new);
    }
    Ok(found.map(|space| (Arc::new(space), reading.map(Arc::new))))
}

/// Parse a space: a family name or an array; its readings are not reported. A shape of D4 or D5 of
/// S1-138 below depth 1 refuses; at depth 0 the space reads as a site reads it (its inks, its
/// operands), D1 of S1-148 included.
pub(crate) fn parse(
    reads: &mut dyn Reads,
    node: Node,
    depth: usize,
) -> Result<Result<ColorSpace, Refusal>, Error> {
    let at = Pos {
        top: false,
        reach: depth == 0,
        d1: true,
        member: Member::No,
        names: 0,
    };
    parse_in(reads, node, depth, at, &mut None)
}

/// [`parse`] of an entry of DeviceN `/Colorants`, not a site: a Separation alternate keeps
/// `ALTERNATE_NOT_DEVICE_OR_CIE` (D1 of S1-148 holds at the sites only; diff review P1).
pub(crate) fn parse_entry(
    reads: &mut dyn Reads,
    node: Node,
) -> Result<Result<ColorSpace, Refusal>, Error> {
    // S1-198 D1: at the inks' first setting a name entry is resolved where the reader looks
    // names up.
    let at = Pos {
        top: false,
        reach: true,
        d1: false,
        member: Member::Value,
        names: 0,
    };
    parse_in(reads, node, 0, at, &mut None)
}

/// What a name node of a space is for the member lookup of the gs reading (brief S1-198, D1, D2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Member {
    /// Not looked up: a space read without the lookup, an ICCBased `/Alternate`.
    No,
    /// A member inside an array (an `/Indexed` base, a Separation or DeviceN alternate, a Pattern
    /// base): `/G`, `/RGB`, `/CMYK` read as their device family (D2), another name is looked up.
    Array,
    /// The top of a space at a site with the lookup, or the value found for a name: a name is
    /// looked up, without D2 (not measured).
    Value,
}

/// Where a node of [`parse_in`] stands. `top`: the space parsed at a site ([`parse_read`]) or the
/// base of an `/Indexed` space there, where D6 holds (measures `s1138_more` `n_ixicc`,
/// `s1138_third`). `reach`: the readings of D4 and D5 of S1-138 hold here, at the top of the space
/// and at depth 1 in an `/Indexed` base, a Separation or DeviceN alternate and a Pattern base
/// (brief S1-148, D3; measure `s1148` `n_*`). `d1`: the reading of D1 of S1-148 holds at depth 0
/// (not in a `/Colorants` entry, [`parse_entry`]). `member`: the node for the member lookup;
/// `names`: the names resolved on the way here, each a level of [`DEPTH`] (brief S1-198, D1, D3).
#[derive(Clone, Copy, Debug)]
struct Pos {
    top: bool,
    reach: bool,
    d1: bool,
    member: Member,
    names: usize,
}

impl Pos {
    /// A member of the array at `depth` (brief S1-198, D1): `top` as given, the readings of S1-148
    /// D3 at depth 1, the member lookup.
    fn member(self, depth: usize, top: bool) -> Pos {
        Pos {
            top,
            reach: depth == 0,
            d1: false,
            member: Member::Array,
            names: self.names,
        }
    }
}

/// [`parse`] with its readings in `reading`, the node `node` at `depth` standing at `at`.
fn parse_in(
    reads: &mut dyn Reads,
    node: Node,
    depth: usize,
    at: Pos,
    reading: &mut Option<Reading>,
) -> Result<Result<ColorSpace, Refusal>, Error> {
    if depth + at.names > DEPTH {
        return Ok(Err(if at.names > 0 {
            NAMES_TOO_DEEPLY.into()
        } else {
            NESTED_TOO_DEEPLY.into()
        }));
    }
    let Pos { top, reach, d1, .. } = at;
    let inline = node.inline();
    if let Some(name) = node.name() {
        if let Some(space) = device(name.as_bytes(), inline) {
            return Ok(Ok(space));
        }
        return member_name(reads, &name, depth, at, reading);
    }
    if !matches!(node.object(), Some(Object::Array(_))) {
        return Ok(Err("colour space is neither a name nor an array".into()));
    }
    let Some(family) = node.item(reads, 0)?.and_then(|item| item.name()) else {
        return Ok(Err("colour space family is not a name".into()));
    };
    let len = node.len();
    let item = |reads: &mut dyn Reads, index: usize| node.item(reads, index);
    let space = match family.as_bytes() {
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"G" | b"RGB" | b"CMYK" if len == 1 => {
            match device(family.as_bytes(), inline) {
                Some(space) => space,
                None => return Ok(Err("unknown colour space".into())),
            }
        }
        // S1-138 D4 (measures `s1138_more` `o_devarg`, `s1138_third` `dev_gray1`, `dev_cmyk2`):
        // gs reads a device family array whose further members are numbers as the family; only
        // number members were measured, only at the top of the space and at depth 1 of S1-148 D3
        // (measure `s1148` `n_ixdev`, `n_sepdev`, `n_dndev`, `n_patdev`).
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"
            if reach && numbers_after(reads, &node, len)? =>
        {
            let name = String::from_utf8_lossy(family.as_bytes()).into_owned();
            read_as(
                reading,
                NoteKind::Reading,
                format!("{name} array with more members: read as /{name}"),
                Some(unknown_family(&family)),
                false,
            );
            match device(family.as_bytes(), false) {
                Some(space) => space,
                None => return Ok(Err(unknown_family(&family))),
            }
        }
        b"Pattern" => match item(reads, 1)? {
            None => ColorSpace::Pattern { base: None },
            Some(base) => {
                match parse_in(reads, base, depth + 1, at.member(depth, false), reading)? {
                    Ok(base) => {
                        // P3h H4: the `scn` operands of an uncoloured pattern "shall include a
                        // colour value in the underlying colour space" (8.7.3.3), which a Pattern
                        // space has not: nothing is painted (gs and the engine alike).
                        if matches!(base, ColorSpace::Pattern { .. }) {
                            read_as(
                                reading,
                                NoteKind::Content,
                                PATTERN_UNDER_PATTERN.into(),
                                None,
                                false,
                            );
                        }
                        ColorSpace::Pattern {
                            base: Some(Box::new(base)),
                        }
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                }
            }
        },
        b"CalGray" | b"CalRGB" | b"CalCMYK" | b"Lab" => {
            let Some(dict) =
                item(reads, 1)?.filter(|dict| matches!(dict.object(), Some(Object::Dict(_))))
            else {
                return Ok(Err("CIE space has no dictionary".into()));
            };
            if family.as_bytes() == b"Lab" && lab_range_broken(reads, &dict)? {
                return Ok(Err(LAB_RANGE_BROKEN.into()));
            }
            let src = dict.src();
            match family.as_bytes() {
                b"CalGray" => ColorSpace::CalGray(src),
                b"CalRGB" => ColorSpace::CalRGB(src),
                b"CalCMYK" => ColorSpace::CalCMYK(src),
                _ => ColorSpace::Lab(src),
            }
        }
        b"ICCBased" => {
            let Some(Node::File(profile)) = item(reads, 1)? else {
                return Ok(Err(missing(
                    reads,
                    &node,
                    1,
                    "ICCBased has no profile stream",
                )));
            };
            if profile.stream().is_none() {
                return Ok(Err("ICCBased has no profile stream".into()));
            }
            let n = match profile.key(b"N") {
                Some(child) => {
                    resolve(reads, child)?.and_then(|found| found.object().and_then(number))
                }
                None => None,
            };
            let n = match n {
                Some(n) if n == 1.0 || n == 3.0 || n == 4.0 => n as u8,
                _ => {
                    return Ok(Err(
                        "/N of the ICCBased profile is not 1, 3 or 4 (ISO 32000-2 Table 65)".into(),
                    ));
                }
            };
            let mut alternate_dropped = false;
            let mut alternate = None;
            let found = match profile.key(b"Alternate") {
                // The `/Alternate` chain ends at the depth limit: Device by `/N` there (S1-50
                // C7; ISO 32000-2 Table 65).
                Some(_) if depth >= DEPTH => None,
                Some(child) => resolve(reads, child)?,
                None => None,
            };
            if let Some(found) = found {
                // The readings of an alternate that does not parse are not taken.
                let mut own = None;
                // Not a member: no lookup, no D2 (brief S1-198, D1).
                let alternate_at = Pos {
                    top: false,
                    reach: false,
                    d1: false,
                    member: Member::No,
                    names: at.names,
                };
                match parse_in(reads, Node::File(found), depth + 1, alternate_at, &mut own)? {
                    Ok(space) => {
                        merge(reading, own);
                        alternate = Some(Box::new(space));
                    }
                    // S1-138 D5 (measures `s1138_more` `n_iccaltbad`, `n_iccaltix`,
                    // `s1138_third` `iccbad_altfoo`): read as without `/Alternate`; only at the
                    // top of the space and at depth 1 of S1-148 D3 (measure `s1148`
                    // `n_ixiccalt`, `n_sepiccalt`, `n_paticcalt`), the kept kinds keep refusing.
                    Err(refusal) if reach && !kept(&refusal) => {
                        read_as(
                            reading,
                            NoteKind::Content,
                            format!(
                                "ICCBased /Alternate does not parse ({refusal}): not used (ISO 32000-2 Table 65)"
                            ),
                            Some(refusal),
                            false,
                        );
                        alternate_dropped = true;
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                }
            }
            // P3h H5 (measure `p3h_review` `icc_fill`, `icc_image`, `icc_idx`; `research/23` §4.5):
            // gs reads a stream without an ICC header and with the `/Alternate /Pattern` as that
            // Pattern space at every site; a header or an unknown answer keeps the reading by
            // `/N` (S1-138 D5, D6). Only the measured shape: an uncoloured `[/Pattern <base>]`
            // alternate stays read by `/N`, where gs draws the table cell `col.iccalt.pat_unc` as
            // its twin `col.twin.rgb0` (measure `table`).
            if let Some(pattern @ ColorSpace::Pattern { base: None }) = alternate.as_deref()
                && reads.profile_header(&profile) == IccHeader::NoHeader
            {
                read_as(
                    reading,
                    NoteKind::Content,
                    ICC_PATTERN_ALTERNATE.into(),
                    None,
                    false,
                );
                return Ok(Ok(pattern.clone()));
            }
            // S1-138 D6 (measures `s1138_spaces`, `s1138_more`, `s1138_third`, `s1138_gap`): under
            // the gs reading a profile whose data space has P ≠ `/N` components is read with P;
            // under `-dPDFSTOPONERROR` the space is the device space of `/N` (the coordinator's
            // ruling, option A). Only at a site's top and an `/Indexed` base there.
            let mut p = None;
            if top
                && let Some(count) = reads.profile_count(&profile)
                && count != n
            {
                if reads.device_by_n() {
                    read_as(
                        reading,
                        NoteKind::DrawnRepair,
                        format!(
                            "ICCBased /N {n} does not match the {count}-component profile: /N selects the device space under -dPDFSTOPONERROR (ISO 32000-2 Table 65)"
                        ),
                        Some(N_NOT_PROFILE.into()),
                        true,
                    );
                    // S1-148 D6 only for a space with no `/Alternate` that parses: with one gs
                    // reads the space through it ("using alternate") and sets its initial colour
                    // (S1-138 K1 `cs-icc_n4rgbalt`; S1-148 K2).
                    if depth == 0
                        && alternate.is_none()
                        && let Some(reading) = reading.as_mut()
                    {
                        reading.by_n = true;
                    }
                    return Ok(Ok(match n {
                        1 => ColorSpace::DeviceGray,
                        3 => ColorSpace::DeviceRGB,
                        _ => ColorSpace::DeviceCMYK,
                    }));
                }
                read_as(
                    reading,
                    NoteKind::DrawnRepair,
                    format!(
                        "ICCBased /N {n} does not match the {count}-component profile: read with {count} components (ISO 32000-2 Table 65)"
                    ),
                    Some(N_NOT_PROFILE.into()),
                    true,
                );
                p = Some(count);
            }
            ColorSpace::IccBased {
                n,
                p,
                alternate,
                alternate_dropped,
                profile: Src::Value(profile),
            }
        }
        b"Indexed" | b"I" if family.as_bytes() == b"Indexed" || inline => {
            let Some(base) = item(reads, 1)? else {
                return Ok(Err(missing(reads, &node, 1, "Indexed has no base")));
            };
            let base = match parse_in(reads, base, depth + 1, at.member(depth, top), reading)? {
                Ok(base) => base,
                Err(refusal) => return Ok(Err(refusal)),
            };
            if matches!(
                base,
                ColorSpace::Pattern { .. } | ColorSpace::Indexed { .. }
            ) {
                return Ok(Err(
                    "Indexed base is Pattern or Indexed (ISO 32000-2 §8.6.6.3)".into(),
                ));
            }
            let raw = item(reads, 2)?.and_then(|hival| hival.object().cloned());
            let value = raw.as_ref().and_then(number);
            let hival = match value {
                Some(value) if (0.0..=255.0).contains(&value) && value.fract() == 0.0 => {
                    value as u8
                }
                _ => {
                    return Ok(Err(
                        "Indexed hival is not an integer 0…255 (ISO 32000-2 §8.6.6.3)".into(),
                    ));
                }
            };
            // S1-148 D2 (measure `s1148` `hr_1`, `hr_255`, `hr_img1`): gs reads an integral real
            // with a warning, also under the switch; at any depth, with no refusal at the other
            // sites.
            if let Some(Object::Real(real)) = &raw {
                read_as(
                    reading,
                    NoteKind::Reading,
                    format!(
                        "Indexed hival is the real {:?} (ISO 32000-2 §8.6.6.3: an integer): read as {hival}",
                        real.value()
                    ),
                    None,
                    false,
                );
            }
            let Some(lookup) = item(reads, 3)? else {
                return Ok(Err(missing(reads, &node, 3, INDEXED_NO_TABLE)));
            };
            let string = matches!(lookup.object(), Some(Object::Str(_)));
            let stream = matches!(&lookup, Node::File(value) if value.stream().is_some());
            if !string && !stream {
                return Ok(Err(INDEXED_NOT_A_TABLE.into()));
            }
            ColorSpace::Indexed {
                base: Box::new(base),
                hival,
                lookup: lookup.src(),
            }
        }
        b"Separation" => {
            let Some(name) = item(reads, 1)?.and_then(|name| name.name()) else {
                return Ok(Err("Separation colourant name is not a name".into()));
            };
            let (name, cut) = colorant(&name);
            let cut = matches!(name.as_bytes(), b"All" | b"None") && cut;
            // D1 of S1-148 not under an outer `All` or `None` (not measured).
            let inner = d1 && depth == 0 && !matches!(name.as_bytes(), b"All" | b"None");
            let (alternate, tint) =
                match alternate_and_tint(reads, &node, (depth, at), inner, "§8.6.6.4", reading)? {
                    Ok(Alternate::Space(alternate, tint)) => (alternate, tint),
                    Ok(Alternate::Inner(inner, from)) => {
                        return Ok(Ok(read_inner(reading, *inner, from, "§8.6.6.4")));
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                };
            ColorSpace::Separation {
                name,
                alternate,
                tint,
                cut,
            }
        }
        b"DeviceN" => {
            let Some(names) = item(reads, 1)? else {
                return Ok(Err("DeviceN has no names".into()));
            };
            let count = names.len();
            if count == 0 || !matches!(names.object(), Some(Object::Array(_))) {
                return Ok(Err("DeviceN names are not a non-empty array".into()));
            }
            let mut list = Vec::with_capacity(count);
            let mut cuts = Vec::with_capacity(count);
            for index in 0..count {
                match names.item(reads, index)?.and_then(|name| name.name()) {
                    Some(name) => {
                        // S1-148 D5 (measure `s1148` `b0_dnnone1`): a DeviceN name cut to `None`
                        // is `None`; one cut to `All` is a spot colourant `All`.
                        let (name, cut) = colorant(&name);
                        cuts.push(cut && name.as_bytes() == b"All");
                        list.push(name);
                    }
                    None => return Ok(Err("DeviceN colourant name is not a name".into())),
                }
            }
            // D1 of S1-148 with no name `All` or `None` (not measured).
            let inner = d1
                && depth == 0
                && !list
                    .iter()
                    .any(|name| matches!(name.as_bytes(), b"All" | b"None"));
            let (alternate, tint) =
                match alternate_and_tint(reads, &node, (depth, at), inner, "§8.6.6.5", reading)? {
                    Ok(Alternate::Space(alternate, tint)) => (alternate, tint),
                    Ok(Alternate::Inner(inner, from)) => {
                        return Ok(Ok(read_inner(reading, *inner, from, "§8.6.6.5")));
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                };
            let attributes = item(reads, 4)?;
            let (colorants, nchannel, process, cmyk, held) = match &attributes {
                Some(attributes) => match self::attributes(reads, attributes, reading)? {
                    Ok(found) => found,
                    Err(refusal) => return Ok(Err(refusal)),
                },
                None => (Vec::new(), false, Vec::new(), false, Vec::new()),
            };
            let derived = Derived::new(&list, &cuts, &colorants, &process, nchannel, cmyk, held);
            ColorSpace::DeviceN {
                names: list,
                alternate,
                tint,
                attributes: attributes.map(Node::src),
                colorants,
                nchannel,
                process,
                derived,
            }
        }
        _ => return Ok(Err(unknown_family(&family))),
    };
    Ok(Ok(space))
}

/// A name that is no device family at the node standing at `at` (brief S1-198): in the gs reading
/// at a site with the member lookup ([`Reads::members`]), a member `/G`, `/RGB`, `/CMYK` reads as
/// its device family before any lookup (D2), and a name outside the families and the
/// abbreviations is looked up as `cs` looks it up and its value parsed in place of it, one level
/// of [`DEPTH`] more (D1); any other name, and a name not held, refuses as before (D3).
fn member_name(
    reads: &mut dyn Reads,
    name: &Name,
    depth: usize,
    at: Pos,
    reading: &mut Option<Reading>,
) -> Result<Result<ColorSpace, Refusal>, Error> {
    let quoted = ifpdf_cos::quote(name.as_bytes());
    let unknown = || Ok(Err(format!("unknown colour space /{quoted}")));
    if at.member == Member::No || !reads.members() {
        return unknown();
    }
    // D2 (measure `s1198` `ab_*`): gs reads the device family, also where the resources hold the
    // name, and never stops.
    if at.member == Member::Array
        && let Some(space) = device(name.as_bytes(), true)
    {
        read_named(
            reading,
            NoteKind::DrawnRepair,
            format!(
                "/{quoted} inside the colour space is an inline-image abbreviation (ISO 32000-2 \
                 8.9.7, Table 92): read as {}",
                space.family()
            ),
        );
        return Ok(Ok(space));
    }
    if known_family(name.as_bytes()) {
        return unknown();
    }
    // D1 (measure `s1198` `ix_*`, `sep_*`, `dn_cs`, `pat_cs`, `top_chain`): gs reads the
    // resource silently, never a stop; D3: a name not held refuses (`nf_ix_cs`, `nf_ix_im`).
    let Some(found) = held(reads, name)? else {
        return unknown();
    };
    read_resource(reading, &quoted);
    let found_at = Pos {
        member: Member::Value,
        names: at.names + 1,
        ..at
    };
    parse_in(reads, Node::File(found), depth, found_at, reading)
}

/// The `pdf.gs_reading` note of a held name `/quoted` inside the colour space (brief S1-198, D1).
fn read_resource(reading: &mut Option<Reading>, quoted: &str) {
    read_named(
        reading,
        NoteKind::Reading,
        format!(
            "/{quoted} inside the colour space names a /ColorSpace resource (ISO 32000-2 8.6.3: \
             a colour space defined in terms of another is given directly): read as that \
             resource"
        ),
    );
}

/// The value a `/ColorSpace` resource holds for the member name `name` ([`Reads::space_name`]),
/// dereferenced; `None`: not held, held as null or dangling (brief S1-198, D3).
fn held(reads: &mut dyn Reads, name: &Name) -> Result<Option<Value>, Error> {
    let found = match reads.space_name(name)? {
        Some(found) => resolve(reads, found)?,
        None => None,
    };
    Ok(found.filter(|found| !matches!(found.object(), Some(Object::Null))))
}

/// A name of the DeviceN attributes (`/Colorants` entry, `/Process /ColorSpace`) looked up where
/// the reader looks member names up (brief S1-198, D1, D3): `Ok(None)` not looked up (no lookup,
/// not a name, a family or an abbreviation), `Ok(Some(value))` the held value, `Err` the refusal of
/// a name not held. A held name gives D1's note ([`read_resource`]).
fn attribute_name(
    reads: &mut dyn Reads,
    node: &Node,
    reading: &mut Option<Reading>,
) -> Result<Result<Option<Value>, Refusal>, Error> {
    let Some(name) = node.name() else {
        return Ok(Ok(None));
    };
    if !reads.members() || known_family(name.as_bytes()) {
        return Ok(Ok(None));
    }
    let quoted = ifpdf_cos::quote(name.as_bytes());
    Ok(match held(reads, &name)? {
        Some(found) => {
            read_resource(reading, &quoted);
            Ok(Some(found))
        }
        None => Err(format!("unknown colour space /{quoted}")),
    })
}

/// Whether `value` is an array whose first item is a name outside the colour space families and
/// the abbreviations (brief S1-198, D5; measure `s1198` `pg_bad`).
pub(crate) fn unknown_family_array(reads: &mut dyn Reads, value: &Value) -> Result<bool, Error> {
    let node = Node::File(value.clone());
    if !matches!(node.object(), Some(Object::Array(_))) {
        return Ok(false);
    }
    Ok(node
        .item(reads, 0)?
        .and_then(|item| item.name())
        .is_some_and(|name| !known_family(name.as_bytes())))
}

/// The parse refusal of an unknown family.
fn unknown_family(family: &Name) -> Refusal {
    format!(
        "unknown colour space family /{}",
        ifpdf_cos::quote(family.as_bytes())
    )
}

/// Whether `name` is a colour space family of ISO 32000-2 §8.6.3, or an abbreviation of Table 92
/// (§8.9.7): every other name is an unknown family.
fn known_family(name: &[u8]) -> bool {
    matches!(
        name,
        b"DeviceGray"
            | b"DeviceRGB"
            | b"DeviceCMYK"
            | b"CalGray"
            | b"CalRGB"
            | b"CalCMYK"
            | b"Lab"
            | b"ICCBased"
            | b"Indexed"
            | b"Pattern"
            | b"Separation"
            | b"DeviceN"
            | b"G"
            | b"RGB"
            | b"CMYK"
            | b"I"
    )
}

/// The kind of a shading's `/ColorSpace` that does not parse (brief S1-184, D1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShadingRefusal {
    /// An unknown family at a measured position: a name or the family of an array at the top of
    /// the space, or the family of an array that is the base of an `/Indexed` at the top (measure
    /// `s1184` `sh_fooname`, `sh_foo`, `sh_ixfoo`): at `sh` gs paints nothing and stops on it
    /// under `-dPDFSTOPONERROR`; at `scn` or `SCN` of a shading pattern gs skips the operator and
    /// keeps the colour, never a stop (brief S1-189, D1; measure `s1189` `pt_*`). Outside the gs
    /// reading a name at the top that the `/ColorSpace` resources hold is not one (the caller's
    /// lookup); under it the name reads as that resource (brief S1-194, D1).
    UnknownFamily,
    /// Any other refusal, an unknown family elsewhere (a Separation alternate, a Pattern base)
    /// and, outside the gs reading, a top-level name the `/ColorSpace` resources hold (gs resolves
    /// it and paints, S1-184 P1 diff review, item 1) among them: it keeps refusing.
    Other,
}

/// The [`ShadingRefusal`] of a shading's `/ColorSpace` whose parse refused, by its shape (never by
/// the refusal text, which is the same at every depth).
pub(crate) fn shading_refusal(reads: &mut dyn Reads, node: Node) -> Result<ShadingRefusal, Error> {
    let unknown = |node: &Node| {
        node.name()
            .is_some_and(|name| !known_family(name.as_bytes()))
    };
    if unknown(&node) {
        return Ok(ShadingRefusal::UnknownFamily);
    }
    if !matches!(node.object(), Some(Object::Array(_))) {
        return Ok(ShadingRefusal::Other);
    }
    let Some(family) = node.item(reads, 0)? else {
        return Ok(ShadingRefusal::Other);
    };
    if unknown(&family) {
        return Ok(ShadingRefusal::UnknownFamily);
    }
    if family
        .name()
        .is_some_and(|name| name.as_bytes() == b"Indexed")
        && let Some(base) = node.item(reads, 1)?
        && matches!(base.object(), Some(Object::Array(_)))
        && let Some(base_family) = base.item(reads, 0)?
        && unknown(&base_family)
    {
        return Ok(ShadingRefusal::UnknownFamily);
    }
    Ok(ShadingRefusal::Other)
}

/// Whether the members 1… of an array of `len` members are all numbers (S1-138 D4).
fn numbers_after(reads: &mut dyn Reads, node: &Node, len: usize) -> Result<bool, Error> {
    for index in 1..len {
        let item = node.item(reads, index)?;
        if !item.is_some_and(|item| item.object().and_then(number).is_some()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether the Lab dictionary `dict` has a `/Range` that is not an array of four numbers (ISO
/// 32000-2 §8.6.5.4); a `/Range` that is absent or null takes the default (brief S1-172, D6).
fn lab_range_broken(reads: &mut dyn Reads, dict: &Node) -> Result<bool, Error> {
    let range = match dict {
        Node::File(value) => match value.key(b"Range") {
            Some(child) => resolve(reads, child)?.map(Node::File),
            None => None,
        },
        Node::Inline(Object::Dict(dict)) => dict.get(b"Range").cloned().map(Node::Inline),
        Node::Inline(_) => None,
    };
    let Some(range) = range else {
        return Ok(false);
    };
    if matches!(range.object(), Some(Object::Null)) {
        return Ok(false);
    }
    if !matches!(range.object(), Some(Object::Array(_))) || range.len() != 4 {
        return Ok(true);
    }
    for index in 0..4 {
        let item = range.item(reads, index)?;
        if !item.is_some_and(|item| item.object().and_then(number).is_some()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The ink of a Separation or DeviceN colourant name ([`ink_name`]) and whether byte 0 cut it.
/// gs draws a Separation or DeviceN `/All#00X` on a spot plate `All` and a Separation `/None#00X`
/// through the alternate, silently (measure s195_p02 of S1-95; brief S1-148, D5, measure `s1148`
/// `b0_*`): the parse marks such a name ([`ColorSpace::cut_name`]), the warning is the parser's
/// `pdf.name_nul`.
fn colorant(name: &Name) -> (Name, bool) {
    let ink = ink_name(name);
    let cut = ink.as_bytes().len() != name.as_bytes().len();
    (ink, cut)
}

/// The parse refusal `refusal` of a member `index` of an array space that is missing, with the
/// start of [`ABOVE_SIZE`] when its reference leads to an object above `/Size` (brief S1-148,
/// D4).
fn missing(reads: &mut dyn Reads, node: &Node, index: usize, refusal: &str) -> Refusal {
    let end = match node {
        Node::File(value) => value
            .item(index)
            .and_then(|child| child.object().and_then(|raw| reads.size_miss(raw))),
        Node::Inline(_) => None,
    };
    match end {
        Some(end) => format!("object {} {ABOVE_SIZE}{refusal}", end.num),
        None => refusal.into(),
    }
}

/// The alternate of a Separation or DeviceN space.
enum Alternate {
    /// The alternate and the tint transform.
    Space(Box<ColorSpace>, Src),
    /// At the top of the space, a forbidden alternate read as a Separation of its own: the space
    /// is read as that Separation (brief S1-148, D1; brief S1-252, P3e).
    Inner(Box<ColorSpace>, Inner),
}

/// Where the Separation of [`Alternate::Inner`] comes from.
#[derive(Clone, Copy)]
enum Inner {
    /// The alternate is that Separation.
    Separation,
    /// The alternate is a DeviceN, NChannel or not, and the Separation is the one entry of its
    /// `/Colorants`.
    Colorant,
}

/// The reading of D1 of S1-148 (measures `s1148` `alt_sepsep`, `alt_dnsep`, `s1148b`
/// `alt_sepsep_st`; S1-252 P3e measures `p3e_alt` and `p3e_cie`, the inner `/All`, `/None` and
/// the DeviceN alternate with one `/Colorants` entry): gs sets the inner Separation as the current space with its initial colour and
/// does not apply the outer tint transform, and stops on it under `-dPDFSTOPONERROR`; the other
/// sites keep the refusal. `clause`: the clause of the outer family (ISO 32000-2 §8.6.6.4 for a
/// Separation, §8.6.6.5 for a DeviceN). An inner `/None` paints nothing: the object is not drawn,
/// with a `pdf.content` note naming the clause (brief S1-252, D2).
fn read_inner(
    reading: &mut Option<Reading>,
    inner: ColorSpace,
    from: Inner,
    clause: &str,
) -> ColorSpace {
    let (name, none) = match &inner {
        ColorSpace::Separation { name, .. } => (
            ifpdf_cos::quote(name.as_bytes()),
            name.as_bytes() == b"None",
        ),
        _ => (String::new(), false),
    };
    // The other sites keep the refusal they gave before the reading.
    let (text, refusal) = match from {
        Inner::Separation => (
            format!(
                "Separation alternate of a Separation or DeviceN (ISO 32000-2 {clause}): the inner Separation /{name} is set"
            ),
            ALTERNATE_NOT_DEVICE_OR_CIE,
        ),
        Inner::Colorant => (
            format!(
                "DeviceN alternate of a Separation or DeviceN (ISO 32000-2 {clause}): the Separation /{name} of its /Colorants is set"
            ),
            ALTERNATE_INDEXED_OR_DEVICEN,
        ),
    };
    read_as(
        reading,
        NoteKind::StopRepair,
        text,
        Some(refusal.into()),
        false,
    );
    if none {
        let text = format!(
            "Separation /None as the alternate of a Separation or DeviceN (ISO 32000-2 {clause}): the object is not drawn"
        );
        read_as(reading, NoteKind::Content, text.clone(), None, false);
        if let Some(reading) = reading.as_mut() {
            reading.nothing = Some(text);
        }
    }
    if let Some(reading) = reading.as_mut() {
        reading.inner = true;
    }
    inner
}

/// The alternate (member 2) and the tint transform (member 3) of a Separation or DeviceN space at
/// `depth` standing at `pos`, with the readings of the alternate in `reading`. `inner`: the
/// reading of D1 of S1-148 holds here (depth 0, not a `/Colorants` entry, no outer name `All` or
/// `None`). `clause`: the clause of the outer family (§8.6.6.4, §8.6.6.5), appended to the
/// refusal of a special alternate (brief S1-252, P3h H1) and named by the fault of an inner `/All`
/// or `/None` over a broken CalRGB or CalGray (H2).
fn alternate_and_tint(
    reads: &mut dyn Reads,
    node: &Node,
    (depth, pos): (usize, Pos),
    inner: bool,
    clause: &str,
    reading: &mut Option<Reading>,
) -> Result<Result<Alternate, Refusal>, Error> {
    let at = 2;
    let Some(alternate) = node.item(reads, at)? else {
        return Ok(Err(missing(reads, node, at, "no alternate colour space")));
    };
    // A Separation or DeviceN alternate whose own alternate is special: a chain, not measured.
    let chain = alternate
        .item(reads, 0)?
        .and_then(|family| family.name())
        .is_some_and(|family| matches!(family.as_bytes(), b"Separation" | b"DeviceN"));
    let alternate_node = alternate.clone();
    let alternate = match parse_in(
        reads,
        alternate,
        depth + 1,
        pos.member(depth, false),
        reading,
    )? {
        Ok(space) => space,
        Err(refusal) if chain && refusal.starts_with(ALTERNATE_INDEXED_OR_DEVICEN) => {
            return Ok(Err(ALTERNATE_NOT_DEVICE_OR_CIE.into()));
        }
        Err(refusal) => return Ok(Err(refusal)),
    };
    if matches!(alternate, ColorSpace::Pattern { .. }) {
        return Ok(Err(format!("{ALTERNATE_PATTERN} (ISO 32000-2 {clause})")));
    }
    if matches!(
        alternate,
        ColorSpace::Indexed { .. } | ColorSpace::DeviceN { .. }
    ) {
        // S1-252 P3e (measures `p3e_alt` `nch_*`, `p3e_cie` `dnsub_*`; diff review S1): at the
        // top of the space, a DeviceN alternate, NChannel or not, with one `/Colorants` entry that
        // is a Separation: gs sets that Separation, whatever the outer names, with its initial
        // colour; without `/Colorants` it skips the operator.
        if inner
            && let ColorSpace::DeviceN { colorants, .. } = &alternate
            && colorants.len() == 1
            && node.item(reads, at + 1)?.is_some()
            && let Some(found) = only_colorant(reads, &alternate_node)?
        {
            return Ok(Ok(Alternate::Inner(Box::new(found), Inner::Colorant)));
        }
        return Ok(Err(format!(
            "{ALTERNATE_INDEXED_OR_DEVICEN} (ISO 32000-2 {clause})"
        )));
    }
    let tint = node.item(reads, at + 1)?;
    if let ColorSpace::Separation {
        name,
        alternate: under,
        ..
    } = &alternate
    {
        // S1-252 P3e (measures `p3e_alt` `all_*`, `none_*`, `dn_*`, `p3e_cie`; diff review M1):
        // an inner `/All` or `/None` is read as any inner Separation, over a device or a
        // CIE-based space alike (the inner space parsed, its own alternate is one of these).
        // P3h H2 (measure `p3h_review` `allbad_pre`, `nonebad_pre` and the other Cal faults): over
        // a broken CalRGB or CalGray gs skips the operator: the space refuses, not kept.
        if inner && tint.is_some() {
            if matches!(name.as_bytes(), b"All" | b"None")
                && let Some(fault) = cal_fault(reads, under)?
            {
                return Ok(Err(format!(
                    "{}{INNER_CAL_FAULT}{} of a Separation or DeviceN alternate (ISO 32000-2 {clause})",
                    fault.text(),
                    ifpdf_cos::quote(name.as_bytes())
                )));
            }
            return Ok(Ok(Alternate::Inner(Box::new(alternate), Inner::Separation)));
        }
        return Ok(Err(ALTERNATE_NOT_DEVICE_OR_CIE.into()));
    }
    let Some(tint) = tint else {
        return Ok(Err("no tint function".into()));
    };
    Ok(Ok(Alternate::Space(Box::new(alternate), tint.src())))
}

/// The numbers of the array under `key` of the dictionary node `dict`, as the converter reads them:
/// `None` where the key is absent or its value is not an array of numbers.
fn dict_numbers(reads: &mut dyn Reads, dict: &Node, key: &[u8]) -> Result<Option<Vec<f32>>, Error> {
    let Some(array) = dict_get(reads, dict, key)? else {
        return Ok(None);
    };
    if !matches!(array.object(), Some(Object::Array(_))) {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(array.len().min(16));
    for index in 0..array.len() {
        match array
            .item(reads, index)?
            .and_then(|item| item.object().and_then(number))
        {
            Some(value) => out.push(value as f32),
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// The fault of the dictionary `dict` of a CalRGB (`rgb`) or CalGray space by [`crate::cal_check`]
/// (brief S1-252, P3h H2), read here as the converter reads it.
fn cal_dict_fault(
    reads: &mut dyn Reads,
    dict: &Node,
    rgb: bool,
) -> Result<Option<CalFault>, Error> {
    let white = dict_numbers(reads, dict, b"WhitePoint")?;
    let black = dict_numbers(reads, dict, b"BlackPoint")?;
    let (gamma, matrix) = if rgb {
        (
            dict_numbers(reads, dict, b"Gamma")?,
            dict_numbers(reads, dict, b"Matrix")?,
        )
    } else {
        (None, None)
    };
    Ok(crate::cal_check(
        white.as_deref(),
        black.as_deref(),
        gamma.as_deref(),
        matrix.as_deref(),
        rgb,
    )
    .err())
}

/// The fault of a parsed CalRGB or CalGray space ([`cal_dict_fault`]); `None` for another space.
pub(crate) fn cal_fault(
    reads: &mut dyn Reads,
    space: &ColorSpace,
) -> Result<Option<CalFault>, Error> {
    let (src, rgb) = match space {
        ColorSpace::CalRGB(src) => (src, true),
        ColorSpace::CalGray(src) => (src, false),
        _ => return Ok(None),
    };
    let dict = match src {
        Src::Value(value) => Node::File(value.clone()),
        Src::Inline(object) => Node::Inline(object.clone()),
    };
    cal_dict_fault(reads, &dict, rgb)
}

/// The converter's note of a CalGray without `/WhitePoint` (Table 62: required), the same bytes: the
/// interpreter's record of an object in it carries it.
pub(crate) const CALGRAY_NO_WHITE: &str =
    "CalGray without /WhitePoint (ISO 32000-2 Table 62: required): read with the D50 white point";

/// The CalGray dictionary the colours of `space` go through: its own, or that of the space under a
/// Separation, a DeviceN, an Indexed or an uncoloured pattern.
pub(crate) fn cal_gray(space: &ColorSpace) -> Option<&Src> {
    match space {
        ColorSpace::CalGray(src) => Some(src),
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            cal_gray(alternate)
        }
        ColorSpace::Indexed { base, .. } => cal_gray(base),
        ColorSpace::Pattern { base } => base.as_deref().and_then(cal_gray),
        _ => None,
    }
}

/// Whether the CalGray of `space` ([`cal_gray`]) lacks `/WhitePoint` and has no fault that leaves
/// the object out.
pub(crate) fn no_white(reads: &mut dyn Reads, space: &ColorSpace) -> Result<bool, Error> {
    let dict = match cal_gray(space) {
        Some(Src::Value(value)) => Node::File(value.clone()),
        Some(Src::Inline(object)) => Node::Inline(object.clone()),
        None => return Ok(false),
    };
    Ok(dict_numbers(reads, &dict, b"WhitePoint")?.is_none()
        && cal_dict_fault(reads, &dict, false)?.is_none())
}

/// The fault of the CalRGB or CalGray array `space` (`[/CalRGB << … >>]`), unparsed; `None` for
/// another node.
fn cal_array_fault(reads: &mut dyn Reads, space: &Node) -> Result<Option<CalFault>, Error> {
    let rgb = match space.item(reads, 0)?.and_then(|family| family.name()) {
        Some(family) if family.as_bytes() == b"CalRGB" => true,
        Some(family) if family.as_bytes() == b"CalGray" => false,
        _ => return Ok(None),
    };
    match space.item(reads, 1)? {
        Some(dict) if matches!(dict.object(), Some(Object::Dict(_))) => {
            cal_dict_fault(reads, &dict, rgb)
        }
        _ => Ok(None),
    }
}

/// Whether a parse refusal is a Separation or DeviceN alternate that is Indexed, Pattern or
/// DeviceN (ISO 32000-2 §8.6.6.4, §8.6.6.5): `sh` takes only its object (brief S1-252, P3h H9).
pub(crate) fn special_alternate(refusal: &str) -> bool {
    refusal.starts_with(ALTERNATE_PATTERN) || refusal.starts_with(ALTERNATE_INDEXED_OR_DEVICEN)
}

/// Whether a parse refusal is a CIE fault of P3h H2 (brief S1-252): an inner Separation `/All` or
/// `/None` over a broken CalRGB or CalGray (ISO 32000-2 §8.6.6.4, §8.6.6.5), or a DeviceN
/// `/Process /ColorSpace` that is, or is an `/All` over, one (Table 71). Such a space drew at `sh`
/// and a shading pattern's `scn` before H2; there it takes only its object (the diff review of
/// P3h, ruling 1). A nested refusal is passed up unchanged, so the text is found at any depth.
pub(crate) fn cal_alternate(refusal: &str) -> bool {
    let (start, words) = PROCESS_CAL_FAULT;
    refusal.contains(INNER_CAL_FAULT) || (refusal.starts_with(start) && refusal.contains(words))
}

/// The Separation of the one `/Colorants` entry of the DeviceN array `node` (S1-252 P3e, measure
/// `p3e_alt` `nch_*`): `None` where there is not exactly one entry, or it does not parse as a
/// Separation of a colourant other than `All` and `None`.
fn only_colorant(reads: &mut dyn Reads, node: &Node) -> Result<Option<ColorSpace>, Error> {
    let Some(attributes) = node.item(reads, 4)? else {
        return Ok(None);
    };
    let Some(colorants) = dict_get(reads, &attributes, b"Colorants")? else {
        return Ok(None);
    };
    let key = match colorants.object() {
        Some(Object::Dict(dict)) if dict.iter().count() == 1 => {
            dict.iter().next().map(|(k, _)| k.clone())
        }
        _ => None,
    };
    let Some(key) = key else {
        return Ok(None);
    };
    let Some(entry) = dict_get(reads, &colorants, key.as_bytes())? else {
        return Ok(None);
    };
    Ok(match parse_entry(reads, entry)? {
        Ok(found @ ColorSpace::Separation { .. })
            if !matches!(&found, ColorSpace::Separation { name, .. }
                if matches!(name.as_bytes(), b"All" | b"None")) =>
        {
            Some(found)
        }
        _ => None,
    })
}

/// The value of `key` in the dictionary node `node`, dereferenced.
fn dict_get(reads: &mut dyn Reads, node: &Node, key: &[u8]) -> Result<Option<Node>, Error> {
    match node {
        Node::File(value) => match value.key(key) {
            Some(child) => Ok(resolve(reads, child)?.map(Node::File)),
            None => Ok(None),
        },
        Node::Inline(object) => Ok(object
            .as_dict()
            .and_then(|dict| dict.get(key))
            .cloned()
            .map(Node::Inline)),
    }
}

/// The DeviceN attributes (Table 71): the `/Colorants` keys in dictionary order, whether it is
/// NChannel, the names of `/Process /Components`, whether `/Process /ColorSpace` is CMYK
/// ([`cmyk_process_space`]), the held `/Colorants` values. Where the reader looks member names up
/// (brief S1-198, D1, D3), a `/Colorants` entry or a `/Process /ColorSpace` that is a name is
/// looked up: not held, the space refuses; a held `/Colorants` value is not parsed here but kept
/// with its dictionary key, in dictionary order (brief S1-200, D2); a held `/Process /ColorSpace`
/// value is read as a direct one; a held name gives D1's note.
#[allow(clippy::type_complexity)]
fn attributes(
    reads: &mut dyn Reads,
    node: &Node,
    reading: &mut Option<Reading>,
) -> Result<Result<(Vec<Name>, bool, Vec<Name>, bool, Vec<(Name, Value)>), Refusal>, Error> {
    let get = dict_get;
    let nchannel = get(reads, node, b"Subtype")?
        .and_then(|subtype| subtype.name())
        .is_some_and(|name| name.as_bytes() == b"NChannel");
    let mut held = Vec::new();
    let colorants = match get(reads, node, b"Colorants")? {
        Some(found) => match found.object() {
            Some(Object::Dict(dict)) => {
                let keys: Vec<Name> = dict.iter().map(|(name, _)| name.clone()).collect();
                // S1-198 D3 (measure `s1198` `nch_colfoo`): an entry name no resource holds
                // refuses the space; a held one is not parsed here (D1), its value is kept for the
                // composite (S1-200 D2).
                if reads.members() {
                    for key in &keys {
                        if let Some(entry) = get(reads, &found, key.as_bytes())? {
                            match attribute_name(reads, &entry, reading)? {
                                Ok(Some(value)) => held.push((key.clone(), value)),
                                Ok(None) => {}
                                Err(refusal) => return Ok(Err(refusal)),
                            }
                        }
                    }
                }
                keys.iter().map(ink_name).collect()
            }
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    let mut process = Vec::new();
    let mut cmyk = false;
    if let Some(found) = get(reads, node, b"Process")? {
        if let Some(mut space) = get(reads, &found, b"ColorSpace")? {
            // S1-198 D1, D3 (measure `s1198` `nch_proc`, `nch_procfoo`).
            match attribute_name(reads, &space, reading)? {
                Ok(Some(held)) => space = Node::File(held),
                Ok(None) => {}
                Err(refusal) => return Ok(Err(refusal)),
            }
            // P3h H2 (measure `p3h_review` `nchproc_cal`, `nchproc_bad`): a `/Process
            // /ColorSpace` that is, or is an `/All` over, a broken CalRGB or CalGray: gs skips the
            // operator; the space refuses, not kept.
            if let Some(text) = process_cal_fault(reads, &space)? {
                return Ok(Err(text));
            }
            process_space_note(reads, &space, reading)?;
            cmyk = match space.name() {
                Some(family) => cmyk_process_space(family.as_bytes(), None),
                None => {
                    let family = space.item(reads, 0)?.and_then(|family| family.name());
                    let n = match space.item(reads, 1)? {
                        Some(Node::File(profile)) => match profile.key(b"N") {
                            Some(child) => resolve(reads, child)?
                                .and_then(|found| found.object().and_then(number)),
                            None => None,
                        },
                        _ => None,
                    };
                    family.is_some_and(|family| cmyk_process_space(family.as_bytes(), n))
                }
            };
        }
        if let Some(components) = get(reads, &found, b"Components")? {
            for index in 0..components.len() {
                if let Some(name) = components.item(reads, index)?.and_then(|name| name.name()) {
                    process.push(ink_name(&name));
                }
            }
        }
    }
    Ok(Ok((colorants, nchannel, process, cmyk, held)))
}

/// The refusal of a DeviceN `/Process /ColorSpace` that is, or is a Separation `/All` over, a
/// CalRGB or CalGray with a fault of [`crate::cal_check`] (brief S1-252, P3h H2): the fault's text
/// and Table 71.
fn process_cal_fault(reads: &mut dyn Reads, space: &Node) -> Result<Option<Refusal>, Error> {
    let family = space.item(reads, 0)?.and_then(|family| family.name());
    let under_all = family
        .as_ref()
        .is_some_and(|family| family.as_bytes() == b"Separation")
        && space
            .item(reads, 1)?
            .and_then(|name| name.name())
            .is_some_and(|name| name.as_bytes() == b"All");
    let (cal, what) = if under_all {
        match space.item(reads, 2)? {
            Some(alternate) => (alternate, " /All over"),
            None => return Ok(None),
        }
    } else {
        (space.clone(), "")
    };
    let (start, words) = PROCESS_CAL_FAULT;
    Ok(cal_array_fault(reads, &cal)?.map(|fault| {
        format!(
            "{start}{what}{words}{} (ISO 32000-2 Table 71)",
            fault.text()
        )
    }))
}

/// The note of a DeviceN `/Process /ColorSpace` that is not a device or CIE-based space other than
/// Lab (ISO 32000-2 Table 71; brief S1-252, D7): an entry that only informs, ignored with a
/// `pdf.content` note; the colour goes through the alternate (D2). An ICCBased space is allowed
/// whatever its profile (D5, D7).
fn process_space_note(
    reads: &mut dyn Reads,
    space: &Node,
    reading: &mut Option<Reading>,
) -> Result<(), Error> {
    let family = match space.name() {
        Some(family) => Some(family),
        None => space.item(reads, 0)?.and_then(|family| family.name()),
    };
    let allowed = family.as_ref().is_some_and(|family| {
        matches!(
            family.as_bytes(),
            b"DeviceGray"
                | b"DeviceRGB"
                | b"DeviceCMYK"
                | b"CalGray"
                | b"CalRGB"
                | b"CalCMYK"
                | b"ICCBased"
        )
    });
    // P3h H6: an ICCBased `/Process /ColorSpace` with a Lab profile whose `/Range` differs from
    // the profile's Lab range: the R2 note (brief S1-252, R2; Table 65).
    if family
        .as_ref()
        .is_some_and(|family| family.as_bytes() == b"ICCBased")
        && let Some(Node::File(profile)) = space.item(reads, 1)?
        && profile.stream().is_some()
        && reads.profile_header(&profile).lab()
        && !lab_range_matches(reads, &Node::File(profile))?
    {
        read_as(
            reading,
            NoteKind::Content,
            format!(
                "DeviceN /Process /ColorSpace: {}",
                crate::ICC_LAB_RANGE_NOTE
            ),
            None,
            false,
        );
    }
    if !allowed {
        let what = family.map_or_else(
            || "not a colour space family".to_string(),
            |family| format!("/{}", ifpdf_cos::quote(family.as_bytes())),
        );
        read_as(
            reading,
            NoteKind::Content,
            format!(
                "DeviceN /Process /ColorSpace {what} is not a device or CIE-based space other than Lab (ISO 32000-2 Table 71): ignored, the colour goes through the alternate"
            ),
            None,
            false,
        );
    }
    Ok(())
}

/// Whether the ICCBased stream `profile` of a Lab profile is read with the Lab range of the
/// profile ([`crate::LAB_RANGE`]), as the converter reads its `/Range` (`ifpdf-color`, the
/// ICCBased profile; the diff review of P3h, ruling 2): with `/N` 3, the first six numbers of a
/// `/Range` of at least six; an absent `/Range`, one that is not an array of numbers, one of
/// fewer than six numbers, or another `/N` reads as the Lab range.
fn lab_range_matches(reads: &mut dyn Reads, profile: &Node) -> Result<bool, Error> {
    let n = dict_get(reads, profile, b"N")?.and_then(|n| n.object().and_then(number));
    let Some(range) = dict_numbers(reads, profile, b"Range")? else {
        return Ok(true);
    };
    let lab: Vec<f32> = crate::LAB_RANGE
        .iter()
        .flat_map(|&(low, high)| [low, high])
        .collect();
    if n != Some(3.0) || range.len() < lab.len() {
        return Ok(true);
    }
    Ok(range.get(..lab.len()) == Some(lab.as_slice()))
}

/// The names of spot colourants that the capacity scan finds (E1, 'Output'): Separation, the
/// DeviceN names, the Indexed and Pattern bases, without the `/Colorants` keys.
pub(crate) fn declared(space: &ColorSpace, out: &mut BTreeSet<Name>) {
    match space {
        ColorSpace::Separation { name, cut, .. } => {
            if crate::color::counted(name.as_bytes()) || (*cut && name.as_bytes() == b"All") {
                out.insert(name.clone());
            }
        }
        ColorSpace::DeviceN { names, .. } => {
            for (index, name) in names.iter().enumerate() {
                if crate::color::counted(name.as_bytes()) || space.cut_name(index) {
                    out.insert(name.clone());
                }
            }
        }
        ColorSpace::Indexed { base, .. } => declared(base, out),
        ColorSpace::Pattern { base: Some(base) } => declared(base, out),
        _ => {}
    }
}

/// The key of a default space (ISO 32000-2 §8.6.5.6): `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK`
/// (brief S1-34, R10; brief S1-49, part 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum DefaultKey {
    Gray,
    Rgb,
    Cmyk,
}

impl DefaultKey {
    pub(crate) const ALL: [DefaultKey; 3] = [DefaultKey::Gray, DefaultKey::Rgb, DefaultKey::Cmyk];

    /// The name of the key in the `/ColorSpace` of the resources.
    pub fn name(self) -> &'static str {
        match self {
            DefaultKey::Gray => "DefaultGray",
            DefaultKey::Rgb => "DefaultRGB",
            DefaultKey::Cmyk => "DefaultCMYK",
        }
    }

    /// The name of the Device space that is replaced.
    fn device_name(self) -> &'static str {
        match self {
            DefaultKey::Gray => "DeviceGray",
            DefaultKey::Rgb => "DeviceRGB",
            DefaultKey::Cmyk => "DeviceCMYK",
        }
    }

    /// The number of components of the default space: the same as in the Device space that is
    /// replaced.
    fn components(self) -> usize {
        match self {
            DefaultKey::Gray => 1,
            DefaultKey::Rgb => 3,
            DefaultKey::Cmyk => 4,
        }
    }

    /// The number of the key in the arrays by keys (frame, cache).
    pub(crate) fn index(self) -> usize {
        match self {
            DefaultKey::Gray => 0,
            DefaultKey::Rgb => 1,
            DefaultKey::Cmyk => 2,
        }
    }

    /// The key that replaces the Device space `space`.
    fn of_device(space: &ColorSpace) -> Option<DefaultKey> {
        match space {
            ColorSpace::DeviceGray => Some(DefaultKey::Gray),
            ColorSpace::DeviceRGB => Some(DefaultKey::Rgb),
            ColorSpace::DeviceCMYK => Some(DefaultKey::Cmyk),
            _ => None,
        }
    }

    /// The census feature of the key.
    fn feature(self) -> Feature {
        match self {
            DefaultKey::Rgb => Feature::DefaultRgb,
            DefaultKey::Gray | DefaultKey::Cmyk => Feature::DefaultSpace,
        }
    }

    /// Whether the key replaces in a soft mask group: `/DefaultRGB` does (brief S1-34, R10),
    /// `/DefaultGray` and `/DefaultCMYK` do not (brief S1-49, part 2: as the `/CS` of the mask
    /// group and by the decision of 2026-12-01 'a luminosity mask is without colour management').
    fn in_mask(self) -> bool {
        self == DefaultKey::Rgb
    }
}

/// The `/Default*` of the resources of one stream (ISO 32000-2 §8.6.5.6; brief S1-34, R10).
#[derive(Clone, Debug)]
pub(crate) enum DefaultValue {
    /// There is no key.
    Absent,
    /// The same Device space (`/DefaultRGB /DeviceRGB` and the like): allowed (§8.6.5.6: any but
    /// Lab, Indexed, Pattern), the replacement changes nothing.
    Device,
    /// A valid space with the number of components of the key.
    Space(Arc<ColorSpace>),
    /// An invalid value (Lab, Indexed, Pattern, a wrong number of components, not a space): gs
    /// draws as without it and complains (measurement Sh0.9 of S1-34; §5 and step 0 of part 2 of
    /// S1-49): drawn as without it with `pdf.content` on entry into the stream (brief S1-252,
    /// D2; [`Run::entered_defaults`]) and in a Type 3 glyph, whose resources gs does not look at.
    /// gs registers Separation and DeviceN: `inks`. `space`: the value was parsed as a space (measurement: gs
    /// gives a warning for such a `/Default*` value); no: not a space at all: the reaction of gs
    /// differs by kind (`[/Separation /SpotA]` is silent and draws as without it; diff review of
    /// part 2, M5).
    Broken {
        what: String,
        inks: Option<Arc<ColorSpace>>,
        space: bool,
    },
}

/// What was said about the `/Default*` of a context (diff review of S1-34, S1): a complaint (or
/// `pdf.content` for a Device space) on entry into a stream and `pdf.content` for a Type 3 glyph or
/// a pattern cell, separately, once per context and key each: one does not silence the other.
#[derive(Clone, Copy, Default)]
pub(crate) struct Said {
    pub(crate) entered: bool,
    pub(crate) inside: bool,
}

/// The `/Default*` along the gs chain of a frame (diff review of S1-34, S2): the space and its
/// context; `None`: there is no valid one (or, in a mask group, no replacement).
pub(crate) type GsDefault = Option<(Arc<ColorSpace>, usize)>;

impl DefaultValue {
    pub(crate) fn space(&self) -> Option<&Arc<ColorSpace>> {
        match self {
            DefaultValue::Space(space) => Some(space),
            _ => None,
        }
    }

    /// The parsed value of the `/Default*` of the key `key`.
    fn of(space: &Arc<ColorSpace>, key: DefaultKey) -> DefaultValue {
        let n = key.components();
        let broken = |inks: Option<Arc<ColorSpace>>| DefaultValue::Broken {
            what: format!("{} with {} components", space.family(), space.components()),
            inks,
            space: true,
        };
        if DefaultKey::of_device(space) == Some(key) {
            return DefaultValue::Device;
        }
        match &**space {
            ColorSpace::Lab(_) | ColorSpace::Indexed { .. } | ColorSpace::Pattern { .. } => {
                broken(None)
            }
            ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
                if space.components() != n =>
            {
                broken(Some(space.clone()))
            }
            _ if space.components() != n => broken(None),
            _ => DefaultValue::Space(space.clone()),
        }
    }
}

/// The space at selection (brief S1-34, R10).
pub(crate) struct Selected {
    pub(crate) space: Arc<ColorSpace>,
    /// The space by the gs model (measurement Sh0.6) is not the one by the standard: the painting
    /// goes to the count of `Outcome::default_gs_differs`. In gs mode it is always no.
    pub(crate) differs: bool,
    /// What the Device space is replaced by (the key and the default space); `None`: no
    /// replacement.
    pub(crate) applied: Option<(DefaultKey, Arc<ColorSpace>)>,
}

/// The place of a Device space in the tree that `/Default*` replaces (§8.6.5.6): itself, the
/// Indexed base, the Separation and DeviceN alternate, the lower space of Pattern (an uncoloured
/// pattern; brief S1-49, part 3, M3: gs replaces it in the same way, scene `pt2_gray_default`), and
/// the replacement key. The `/Alternate` of ICCBased does not: it is not selected in the PDF.
pub(crate) fn slot(space: &ColorSpace) -> Option<DefaultKey> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => slot(base),
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            DefaultKey::of_device(alternate)
        }
        other => DefaultKey::of_device(other),
    }
}

/// The place of a Device space is the alternate of Separation or DeviceN (and of an Indexed base).
fn special_slot(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            special_slot(base)
        }
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            DefaultKey::of_device(alternate).is_some()
        }
        _ => false,
    }
}

/// The tree with the Device space place of the key `key` replaced by `default`. Inside `default`
/// there is no replacement: its alternate and base are not replaced a second time (R10; brief
/// S1-49, part 2: 'the replacement acts once').
fn substitute(space: &ColorSpace, key: DefaultKey, default: &ColorSpace) -> ColorSpace {
    match space {
        ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } => ColorSpace::Indexed {
            base: Box::new(substitute(base, key, default)),
            hival: *hival,
            lookup: lookup.clone(),
        },
        ColorSpace::Pattern { base: Some(base) } => ColorSpace::Pattern {
            base: Some(Box::new(substitute(base, key, default))),
        },
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => {
            let mut out = space.clone();
            if let ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } =
                &mut out
                && DefaultKey::of_device(alternate) == Some(key)
            {
                **alternate = default.clone();
            }
            out
        }
        other if DefaultKey::of_device(other) == Some(key) => default.clone(),
        other => other.clone(),
    }
}

/// The default space is not valid as the blending space of a group (§11.3.4, Table 147): Separation
/// and DeviceN.
pub(crate) fn not_blending(space: &ColorSpace) -> bool {
    matches!(
        space,
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
    )
}

/// The default space converts the colour through its profile: ICCBased and CalGray (the note
/// `render.default_applied`, Ilya's decision 2026-12-03; for CMYK the render still checks the
/// profile against the output one).
fn profiled(space: &ColorSpace) -> bool {
    matches!(space, ColorSpace::IccBased { .. } | ColorSpace::CalGray(_))
}

impl Run<'_, '_> {
    /// The `/Default*` of the key `key` of the resources of the context `context` of the frame
    /// `frame`: the parse is one per context and key per run. It is looked up only in the
    /// dictionary of the context, not in the callers' (R10). The lookup event comes at every
    /// access, from the cache too (fourth review of the changes of part 1a of S1-44, S2): this is
    /// the only place of the event of the `/Default*` spaces (three keys): the key here, the rest
    /// is [`Run::resolve_in`] and [`Run::report`].
    pub(crate) fn default_of(
        &mut self,
        context: usize,
        frame: usize,
        key: DefaultKey,
    ) -> Result<DefaultValue, Error> {
        let name = key.name().as_bytes();
        if let Some((found, _, value)) = self.cache.defaults.get(&(context, key)) {
            let (found, value) = (found.clone(), value.clone());
            let value = value.as_ref().map(|value| (value, context));
            self.report(Category::ColorSpace, name, value, frame);
            return Ok(found);
        }
        let lookup = self.resolve_in(context, frame, Category::ColorSpace, name)?;
        let value = lookup.as_ref().map(|(value, _)| value.clone());
        let found = match lookup {
            None => DefaultValue::Absent,
            Some((value, place)) => match strict(self.space_at(place, value, false)?.0) {
                Ok(space) => DefaultValue::of(&space, key),
                Err(refusal) => DefaultValue::Broken {
                    what: refusal,
                    inks: None,
                    space: false,
                },
            },
        };
        self.memo.retain(crate::memo::ENTRY, None)?;
        self.cache
            .defaults
            .insert((context, key), (found.clone(), Said::default(), value));
        Ok(found)
    }

    /// The `/Default*` of the key `key` of the context for the gs chain ([`Run::gs_default`]): a
    /// parsed one comes from the cache without an event (its value was reported on entry into the
    /// stream or at the substitution in it, on the side of that stream; a chain outside gs mode
    /// does not change the drawing, only the census count; S1-44, the coordinator's decisions on
    /// the check of the changes of the fourth review, item 3), an unparsed one comes from
    /// [`Run::default_of`] with an event.
    fn default_known(
        &mut self,
        context: usize,
        frame: usize,
        key: DefaultKey,
    ) -> Result<DefaultValue, Error> {
        match self.cache.defaults.get(&(context, key)) {
            Some((found, _, _)) => Ok(found.clone()),
            None => self.default_of(context, frame, key),
        }
    }

    /// Mark what was said about the `/Default*` of a context (`pick` is which of the two); `true`:
    /// it was already said.
    fn said(&mut self, context: usize, key: DefaultKey, pick: fn(&mut Said) -> &mut bool) -> bool {
        self.cache
            .defaults
            .get_mut(&(context, key))
            .is_some_and(|(_, said, _)| std::mem::replace(pick(said), true))
    }

    /// Whether the `/Default*` of a context was reported on entry into the stream.
    fn said_on_entry(&self, context: usize, key: DefaultKey) -> bool {
        self.cache
            .defaults
            .get(&(context, key))
            .is_some_and(|(_, said, _)| said.entered)
    }

    /// Entry into a stream with its own resources (a page, a form, an annotation appearance, a soft
    /// mask group; brief S1-34, R10; measurement Sh0.9; S1-49 §5): gs parses the `/Default*` of the
    /// stream resources on entry, not when a Device space is selected. The Separation and DeviceN
    /// colourants are registered even without painting (empty plates; in a mask group they are not,
    /// as with any spot colourant); for an invalid value gs reports that the default space is wrong
    /// and skipped: drawn as without it, `pdf.content` naming §8.6.5.6, once per context and key
    /// (brief S1-252, D2). For `/DefaultRGB /DeviceRGB` and `/DefaultCMYK /DeviceCMYK` gs complains in the same
    /// way but draws as the standard says: `pdf.content` once per context (the interpretation of
    /// 2026-11-27 on 'outside the structure'; diff review M1); for `/DefaultGray /DeviceGray` gs is
    /// silent (S1-49 §5). A Type 3 glyph does not come here: gs does not look at its resources.
    pub(crate) fn entered_defaults(&mut self, context: usize) -> Result<(), Error> {
        let top = self.frames.len().saturating_sub(1);
        if !self.frame().is_some_and(|frame| frame.mode.mask) {
            self.cache.default_outside_mask.insert(context);
        }
        for key in DefaultKey::ALL {
            self.entered_default(context, top, key)?;
        }
        Ok(())
    }

    fn entered_default(
        &mut self,
        context: usize,
        frame: usize,
        key: DefaultKey,
    ) -> Result<(), Error> {
        let found = self.default_of(context, frame, key)?;
        let name = key.name();
        match &found {
            DefaultValue::Space(space)
                if matches!(
                    **space,
                    ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
                ) =>
            {
                self.register(space, 0)?;
            }
            DefaultValue::Device if key != DefaultKey::Gray => {
                if !self.said(context, key, |said| &mut said.entered) {
                    let device = key.device_name();
                    self.content(
                        format!(
                            "/{name} /{device}: allowed by the standard and changes nothing (ISO 32000-2 §8.6.5.6)"
                        ),
                        0,
                    );
                }
            }
            // S1-252 P3e (brief D2, D5): broken input that only informs; the Device space stays,
            // with a `pdf.content` note naming the clause, once per context and key.
            DefaultValue::Broken { what, inks, space } => {
                if !self.said(context, key, |said| &mut said.entered) {
                    let n = key.components();
                    let text = if *space {
                        format!(
                            "default_space (/{name} {what}): not a default space (ISO 32000-2 §8.6.5.6: {n} components, not Lab, Indexed, Pattern): drawn as without it"
                        )
                    } else {
                        format!(
                            "default_space (/{name} {what}): not a colour space (ISO 32000-2 §8.6.5.6): drawn as without it"
                        )
                    };
                    self.content(text, 0);
                }
                if let Some(inks) = inks {
                    self.register(inks, 0)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The `/Default*` by the gs model (measurement Sh0.6 of S1-34; S1-49 §5, §8.3, step 0 of part
    /// 2): the chain of streams from the frame `top` to the page, like the names among the callers;
    /// a Type 3 glyph adds no resources of its own to the chain; a Device space and an invalid
    /// value are skipped. In a soft mask group the `/DefaultGray` and `/DefaultCMYK` of its own
    /// frame are without replacement, except Separation and DeviceN (step 0: gs does not apply the
    /// own ICCBased of a mask, and applies the own Separation). The frame outcome is held in it
    /// until exit (`Frame::gs_default`; diff review S2): for a frame with a valid own one it is its
    /// own, otherwise the outcome of the frame below, at the bottom the page one. The frames are
    /// counted from the top down to the first ready or valid own one (the same parse order as
    /// without remembering), each once per life: the selection costs O(1) on average.
    fn gs_default(&mut self, top: Option<usize>, key: DefaultKey) -> Result<GsDefault, Error> {
        let page = self.page_context;
        let page_default = |run: &mut Self| -> Result<GsDefault, Error> {
            Ok(run
                .default_known(page, 0, key)?
                .space()
                .cloned()
                .map(|s| (s, page)))
        };
        let Some(top) = top.filter(|&top| top < self.frames.len()) else {
            return page_default(self);
        };
        let at = key.index();
        // `low` is the bottom frame without an outcome: from it to `top` the outcome is `value`.
        let mut low = top + 1;
        let value = loop {
            let Some(below) = low.checked_sub(1) else {
                break page_default(self)?;
            };
            let Some(frame) = self.frames.get(below) else {
                break page_default(self)?;
            };
            if let Some(known) = frame.gs_default.get(at).and_then(Option::as_ref) {
                break known.clone();
            }
            // The gs model is the gs context of the frame (part Ts6 of S1-50).
            let (level, context, mask) = (frame.level, frame.gs_context, frame.mode.mask);
            low = below;
            if level != Level::Glyph
                && let DefaultValue::Space(space) = self.default_known(context, below, key)?
            {
                // The own resources of a mask frame are a context other than that of the frame
                // below (without `/Resources` a form lives in the dictionary of its caller).
                let own = match below.checked_sub(1) {
                    Some(under) => self.frames.get(under).map(|f| f.gs_context) != Some(context),
                    None => context != page,
                };
                if mask && own && !key.in_mask() && !not_blending(&space) {
                    break None;
                }
                break Some((space, context));
            }
        };
        for frame in self.frames.iter_mut().take(top + 1).skip(low) {
            if let Some(slot) = frame.gs_default.get_mut(at) {
                *slot = Some(value.clone());
            }
        }
        Ok(value)
    }

    /// The top frame and its context (for a page before entry, the page context).
    pub(crate) fn top_context(&self) -> (usize, Option<usize>) {
        let top = self.frames.len().checked_sub(1);
        let context = top
            .and_then(|top| self.frames.get(top))
            .map_or(self.page_context, |frame| frame.context);
        (context, top)
    }

    /// The space selection (§8.6.5.6; brief S1-34, R10; brief S1-49, part 2): the places
    /// DeviceGray, DeviceRGB, DeviceCMYK take the `/Default*` of the resources of the top frame; in
    /// gs mode along its chain. A replaced ICCBased or CalGray at Gray and CMYK is remembered for
    /// the note `render.default_applied`. `shared`: `space` is the common `Arc` of the run: the
    /// replacement is remembered.
    pub(crate) fn select(
        &mut self,
        space: &Arc<ColorSpace>,
        shared: bool,
        at: usize,
    ) -> Result<Selected, Error> {
        let (context, top) = self.top_context();
        let selected = self.select_in(space, shared, at, context, top)?;
        // The Separation and DeviceN alternate is not selected at selection: the colourant exists
        // (§8.6.5.6: the replacement 'only if the alternate colour space is actually selected');
        // there is no note (diff review of part 2, M1).
        if !special_slot(space)
            && let Some((key, default)) = &selected.applied
        {
            self.note_applied(*key, default)?;
        }
        Ok(selected)
    }

    /// Remember the replaced `/DefaultGray` or `/DefaultCMYK` with the profile (once per space).
    pub(crate) fn note_applied(
        &mut self,
        key: DefaultKey,
        default: &Arc<ColorSpace>,
    ) -> Result<(), Error> {
        if key == DefaultKey::Rgb || !profiled(default) {
            return Ok(());
        }
        let known = self
            .default_applied
            .iter()
            .any(|(k, s)| *k == key && Arc::ptr_eq(s, default));
        if !known {
            self.memo.retain(crate::memo::ENTRY, None)?;
            self.default_applied.push((key, default.clone()));
        }
        Ok(())
    }

    /// The selection in the stream `context` with the gs chain from the frame `top`. An invalid
    /// `/Default*` is as without it (`pdf.content` and the colourants on entry into the stream,
    /// `entered_defaults`; for a Type 3 glyph and a pattern cell, where there is no entry,
    /// `pdf.content`, no colourants: diff review S1, Zh1). In a soft mask group `/DefaultGray` and
    /// `/DefaultCMYK` do not replace; where gs replaces, the count is `differs`.
    pub(crate) fn select_in(
        &mut self,
        space: &Arc<ColorSpace>,
        shared: bool,
        at: usize,
        context: usize,
        top: Option<usize>,
    ) -> Result<Selected, Error> {
        let unchanged = |differs| Selected {
            space: space.clone(),
            differs,
            applied: None,
        };
        let Some(key) = slot(space) else {
            return Ok(unchanged(false));
        };
        let name = key.name();
        let own = self.default_of(context, top.unwrap_or(0), key)?;
        if !matches!(own, DefaultValue::Absent) {
            self.memo.feature(key.feature());
        }
        // A stream that was entered said it on entry (`entered_defaults`); here is the top frame
        // without an entry: a Type 3 glyph (gs does not look at its resources and does not
        // complain, registers no colourants, measurement Sh0.9) or a pattern cell (not measured).
        // The page group (`top`: no frame) is before entry into the page: silently.
        let top_frame = top.and_then(|top| self.frames.get(top));
        let masked = top_frame.is_some_and(|frame| frame.mode.mask);
        let unentered = top_frame
            .map(|frame| frame.level)
            .filter(|level| matches!(level, Level::Glyph | Level::Pattern));
        if let DefaultValue::Broken { what, .. } = &own
            && let Some(level) = unentered
            && !self.said_on_entry(context, key)
            && !self.said(context, key, |said| &mut said.inside)
        {
            let whose = if level == Level::Glyph {
                "a Type 3 glyph"
            } else {
                "a pattern cell"
            };
            let n = key.components();
            self.content(
                format!(
                    "/{name} ({what}) in the resources of {whose} is not a default space (ISO 32000-2 §8.6.5.6: {n} components, not Lab, Indexed, Pattern): drawn as without it (class 2)"
                ),
                at,
            );
        }
        let gs = self.gs_default(top, key)?;
        let gs_mode = self.it.gs_mode;
        // In a soft mask group by the standard `/DefaultGray` and `/DefaultCMYK` do not replace
        // (brief S1-49, part 2; coordinator's decision 6 on the repeated review).
        let standard = if masked && !key.in_mask() {
            None
        } else {
            own.space().cloned()
        };
        // The Separation and DeviceN alternate is not selected (the colourant exists, §8.6.5.6):
        // its replacement is visible neither by the standard nor in gs: no count (diff review of
        // part 2, M1). One thing is visible: the `/Default*` of the gs chain is Separation or
        // DeviceN, and gs refuses the operator with the complaint 'error executing PDF token' (step
        // 0, the DeviceN twin; measurement `s149p2f_spotdn_form_dn`: the spot colourant of the form
        // is not drawn by gs), while by the standard the spot colourant is drawn.
        let inks = |space: Option<&Arc<ColorSpace>>| space.is_some_and(|s| not_blending(s));
        let differs = !gs_mode
            && if special_slot(space) {
                inks(gs.as_ref().map(|(space, _)| space)) && !inks(standard.as_ref())
            } else {
                match (standard.as_ref(), &gs) {
                    (Some(a), Some((b, _))) => !(Arc::ptr_eq(a, b) || a.same(b)),
                    (None, None) => false,
                    _ => true,
                }
            };
        // In gs mode the chain substitutes: the event is also by the dictionary that gave the value
        // (S2).
        if gs_mode
            && let Some((_, from)) = &gs
            && *from != context
        {
            let from = *from;
            let frame = self
                .frames
                .iter()
                .rposition(|frame| frame.gs_context == from)
                .unwrap_or(0);
            self.default_of(from, frame, key)?;
        }
        let chosen = if gs_mode {
            gs
        } else {
            standard.map(|space| (space, context))
        };
        let Some((default, from)) = chosen else {
            return Ok(unchanged(differs));
        };
        // Separation or DeviceN of a stream parsed outside a soft mask group, inside the group: ISO
        // 32000-2 §8.6.5.6 substitutes it as a default of the mask's own stream is; the spot colour
        // goes through its alternate into the group space (§11.7.3), then the luminosity (§11.5.3).
        // gs draws the luminosity otherwise than for the same space given in the group explicitly
        // (measurement Sh0.9, `dr-smask-nores`; S1-49 step 0 of part 2, `m_g_sep_page`): no rule to
        // repeat, so the gs mode draws it by the standard too (brief S1-280 P1, S1).
        if not_blending(&default) && masked && self.cache.default_outside_mask.contains(&from) {
            self.note(
                crate::BY_STANDARD,
                format!(
                    "default_space (/{name} Separation or DeviceN of the calling stream in a soft mask group): substituted as a default of the mask's own stream, the spot colour through its alternate into the group space (ISO 32000-2 §8.6.5.6, §11.6.5.1, §11.7.3)"
                ),
                at,
            );
        }
        // Separation or DeviceN as the alternate of Separation and DeviceN (coordinator's ruling on
        // the S1-263 P5 step 4 stop, item 2): ISO 32000-2 §8.6.5.6 substitutes a default space for
        // an alternate only where the alternate is actually selected, and §8.6.6.4, §8.6.6.5 do not
        // allow a special space as an alternate: the alternate is used as written. gs refuses the
        // operator with a complaint (measurement Sh0.9, `dr-spot-alt-rgb`; S1-49 step 0 of part 2,
        // the DeviceN twin).
        if not_blending(&default) && special_slot(space) {
            self.note(
                crate::BY_STANDARD,
                format!(
                    "default_space (/{name} Separation or DeviceN as an alternate of Separation or DeviceN): not substituted, the alternate used as written (ISO 32000-2 §8.6.5.6: only for an alternate actually selected; §8.6.6.4: an alternate is not a special colour space)"
                ),
                at,
            );
            return Ok(unchanged(differs));
        }
        Ok(Selected {
            space: self.substituted(space, key, &default, shared)?,
            differs,
            applied: Some((key, default)),
        })
    }

    /// The `/CS` and `/ColorSpace` of a group in a Device space (Table 147; brief S1-34, R10;
    /// measurement Sh0.6; S1-49 step 0 of part 2): for a page group (`page`, no frames yet) the
    /// `/Default*` of the page, for a form and appearance group that of the calling stream (the top
    /// frame), as gs does; in gs mode the chain from it. A soft mask group does not come here: the
    /// gs outcome does not depend on its `/CS`. Separation and DeviceN are not a blending space
    /// (§11.3.4): for a page, the blending is in a Device space, the colourants are registered (as
    /// gs does, Sh0.6) and the call returns them, the frame for registration is not yet open; for a
    /// form, a replacement that is not ready is marked by `group_space`.
    pub(crate) fn group_select(
        &mut self,
        group: &mut Group,
        page: bool,
        at: usize,
    ) -> Result<Option<Arc<ColorSpace>>, Error> {
        let mut inks = None;
        for slot in [&mut group.space, &mut group.color_space] {
            let Some(space) = slot.as_ref() else {
                continue;
            };
            let Some(key) = DefaultKey::of_device(space) else {
                continue;
            };
            let (context, top) = if page {
                (self.page_context, None)
            } else {
                self.top_context()
            };
            let selected = self.select_in(space, true, at, context, top)?;
            if selected.differs {
                self.default_gs_differs += 1;
            }
            if page && not_blending(&selected.space) {
                let name = key.name();
                self.content(
                    format!(
                        "/{name} Separation or DeviceN for the /CS of the page group is not a blending space (ISO 32000-2 §11.3.4): blending in a Device space, the colourants are registered (class 2)"
                    ),
                    at,
                );
                inks = Some(selected.space);
                continue;
            }
            // The replacement of the `/CS` of a group is the application of the file's `/Default*`
            // (ISO 32000-2, Table 145, `CS`): the blending goes in its profile, pure K may become
            // composite: a note, as at selection (diff review of part 2, Zh1).
            if let Some((key, default)) = &selected.applied {
                self.note_applied(*key, default)?;
            }
            *slot = Some(selected.space);
        }
        Ok(inks)
    }

    /// The tree with the replacement; a shared one (`shared`) is one replacement per pair (space,
    /// `/Default*`) per run: a copy of DeviceN is not made for N names at every `cs`. The
    /// replacement does not enter the parse cache (`space_at`): an Indexed by reference, shared by
    /// two streams with different `/Default*`, gets its own base in each (R10).
    fn substituted(
        &mut self,
        space: &Arc<ColorSpace>,
        key: DefaultKey,
        default: &Arc<ColorSpace>,
        shared: bool,
    ) -> Result<Arc<ColorSpace>, Error> {
        if DefaultKey::of_device(space) == Some(key) {
            return Ok(default.clone());
        }
        let ptr = (Arc::as_ptr(space) as usize, Arc::as_ptr(default) as usize);
        if shared && let Some((_, found)) = self.cache.substituted.get(&ptr) {
            return Ok(found.clone());
        }
        let made = Arc::new(substitute(space, key, default));
        self.memo.retain(crate::memo::ENTRY + made.weight(), None)?;
        if shared {
            // We hold the original too: its address is the key, it is not freed during the run.
            self.cache
                .substituted
                .insert(ptr, (space.clone(), made.clone()));
        }
        Ok(made)
    }
}
