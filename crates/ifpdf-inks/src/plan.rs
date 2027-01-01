//! The edit plan (R9–R14): the check of the ticket, the census of the name places, the conversion
//! inks, the warnings and the conversion edits. The document does not change.
use std::collections::BTreeSet;

use ifpdf_content::colorants::At;
use ifpdf_content::edit::Scope;
use ifpdf_content::{Span, ink_name, no_ink, process};
use ifpdf_info::InkData;
use ifpdf_model::{Document, Name, ObjId, Object};

use crate::convert::ImageSpace;
use crate::walk::{Step, walk};
use crate::{Error, Ticket, Warning};

/// The length of a name in bytes: not more than this (ISO 32000-1 Annex C).
pub const MAX_NAME: usize = 127;
/// Work of the plan per call: resolutions of references of the place walk and of the name
/// checks, beyond that — `pdf.limit`.
pub(crate) const RULES_WORK: u64 = 1 << 25;

/// The edit plan: what to change and where; the document is untouched.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The inks of R3 before the edit (all places and the inks of the census, without the reserved
    /// ones), as [`key`].
    pub(crate) universe: BTreeSet<Vec<u8>>,
    pub warnings: Vec<Warning>,
    /// The inks of `info` before the edit (`ifpdf_info::inks_with` with [`crate::equivalent`]).
    pub inks: Vec<InkData>,
    /// The replacement of spot inks by process inks (R9–R14): the resource entries and the stream
    /// edits.
    pub(crate) convert: Option<crate::convert::Conversion>,
    /// The notes of the same census: the next edit takes them with `inks` if the document did not
    /// change.
    pub notes: Vec<ifpdf_info::Note>,
}

impl Plan {
    /// The census of overprint, item 10 (`Limits::overprint_census` or a document with overprint
    /// without `/OPM 1`).
    #[doc(hidden)]
    pub fn overprint_census(&self) -> Option<crate::Census> {
        self.convert.as_ref().and_then(|c| c.census.clone())
    }

    /// The stream edits of the conversion: the scope, the span and the new bytes, by places; the
    /// caller puts them into its own `Rewrite`. The scope is always `Scope::Object`.
    pub fn stream_edits(&self) -> impl Iterator<Item = (Scope, Span, &[u8])> + '_ {
        self.convert
            .iter()
            .flat_map(|c| c.streams.iter())
            .map(|(span, bytes)| (Scope::Object, *span, bytes.as_slice()))
    }

    /// The replaced definitions of the conversion: the `/ColorSpace` entries, the images and
    /// masks, the shadings: the place of the write and the kind of output, in the order of the
    /// write of [`crate::apply::write`].
    pub fn replaced(&self) -> Vec<Replaced> {
        let Some(convert) = &self.convert else {
            return Vec::new();
        };
        // NChannel with a process space not on the output profile: the output is not on P.
        let off = |holder: ObjId, output: Output| match convert.process_off.contains(&Some(holder))
        {
            true => Output::Alternate,
            false => output,
        };
        let entries = convert
            .entries
            .iter()
            .map(|(holder, path, space)| Replaced {
                place: Place::Entry {
                    holder: *holder,
                    path: path.clone(),
                },
                output: Some(off(*holder, output(space))),
            });
        let images = convert.images.iter().map(|image| Replaced {
            place: Place::Image(image.id),
            output: image
                .space
                .as_ref()
                .map(|(space, _)| off(image.id, output(space))),
        });
        let shadings = convert.shadings.iter().map(|shading| Replaced {
            place: Place::Shading {
                holder: shading.holder,
                path: shading.path.clone(),
            },
            output: Some(off(shading.holder, output(&shading.space))),
        });
        entries.chain(images).chain(shadings).collect()
    }

    /// The holders of an NChannel whose process space is not on the output profile of [`plan_to`]
    /// (`None` is without a holder); for [`plan`] and [`plan_with`] it is empty.
    pub fn process_off(&self) -> Vec<Option<ObjId>> {
        self.convert
            .iter()
            .flat_map(|c| c.process_off.iter().copied())
            .collect()
    }

    /// There are no edits: the output is the input itself.
    pub fn is_empty(&self) -> bool {
        self.convert.as_ref().is_none_or(|c| c.is_empty())
    }

    /// The inks of R3 that are not in `inks` (defined but not registered), as `ifpdf_info::name`
    /// strings by bytes (R8).
    pub fn defined(&self, inks: &[InkData]) -> Vec<String> {
        let listed: BTreeSet<&str> = inks.iter().map(|ink| ink.name.as_str()).collect();
        self.universe
            .iter()
            .map(|name| ifpdf_info::name(name.strip_suffix(&[0]).unwrap_or(name)))
            .filter(|name| !listed.contains(name.as_str()))
            .collect()
    }
}

/// The notes of the limit of the ink collection `info.limit` as warnings.
pub fn limit_notes(notes: &[ifpdf_info::Note]) -> Vec<Warning> {
    notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .map(|note| Warning {
            object: None,
            code: "info.limit",
            text: note.text.clone(),
        })
        .collect()
}

/// The key of the ink `ink` ([`ink_name`]) in the plan. `cut`: byte 0 cut its name; one cut to
/// `All` is a spot plate `All`, not the colorant All: its key is `All` and one byte 0, whatever
/// followed.
pub(crate) fn key(ink: &Name, cut: bool) -> &[u8] {
    match cut && ink.as_bytes() == b"All" {
        true => b"All\0",
        false => ink.as_bytes(),
    }
}

/// [`key`] as a name that shares the bytes of `ink`: a kept key of a name object costs a pointer.
pub(crate) fn shared_key(ink: &Name, cut: bool) -> Name {
    let key = key(ink, cut);
    match key.len() == ink.as_bytes().len() {
        true => ink.clone(),
        false => Name::new(key),
    }
}

/// [`key`] of a name as it is written.
fn written_key(name: &Name) -> Vec<u8> {
    let ink = ink_name(name);
    let cut = ink.as_bytes().len() != name.as_bytes().len();
    key(&ink, cut).to_vec()
}

/// The names `names`, each an ink and whether byte 0 cut it, without the repeats of one copy of the
/// bytes: a name read by reference shares them, so n references to it give it once, and what copies
/// a name copies it once.
pub(crate) fn distinct<'a>(
    names: impl Iterator<Item = (&'a Name, bool)>,
) -> impl Iterator<Item = (&'a Name, bool)> {
    let mut seen = BTreeSet::new();
    names.filter(move |(name, _)| seen.insert(name.as_bytes().as_ptr()))
}

/// A name is an ink of the plan if it is not process, not `All`, not `Default`, not `None`
/// ([`ifpdf_content::no_ink`]); the empty name, `N`, `No`, `Non` are inks.
pub fn ink(name: &[u8]) -> bool {
    !process(name) && !no_ink(name) && name != b"All" && name != b"Default"
}

/// The check of the ticket without a document (R1: `ticket.invalid` comes before the file is
/// opened).
pub fn check(ticket: &Ticket) -> Result<(), Error> {
    if let Some(convert) = &ticket.convert {
        for text in &convert.inks {
            selector(text)?;
        }
    }
    Ok(())
}

/// One string of [`crate::Convert::inks`] (R4): `*` alone is every ink (`None`); any other string
/// is one ink name in the notation of `ifpdf_info::name_bytes` (`#2a` is a literal `*`). A `*`
/// elsewhere or a malformed name is `ticket.invalid`.
fn selector(text: &str) -> Result<Option<Vec<u8>>, Error> {
    if text == "*" {
        return Ok(None);
    }
    if text.contains('*') {
        return Err(Error::new(
            "ticket.invalid",
            format!("ink {text}: a `*` stands alone and means every ink; a `*` in a name is #2a"),
        ));
    }
    ifpdf_info::name_bytes(text)
        .map(Some)
        .map_err(|message| Error::new("ticket.invalid", message))
}

/// The inks of `convert` (R4): for `*` every ink of the universe, else each named ink the document
/// has (a name it lacks selects nothing); a process name, `All` or `None` named explicitly is
/// `inks.reserved`.
fn targets(
    convert: &crate::Convert,
    universe: &BTreeSet<Vec<u8>>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut out = BTreeSet::new();
    for text in &convert.inks {
        match selector(text)? {
            None => out.extend(universe.iter().cloned()),
            Some(name) => {
                let name = written_key(&Name::new(name));
                if process(&name) || name == b"All" || no_ink(&name) {
                    return Err(Error::new(
                        "inks.reserved",
                        format!("ink {text} is not converted: process or reserved"),
                    ));
                }
                if universe.contains(&name) {
                    out.insert(name);
                }
            }
        }
    }
    Ok(out)
}

/// The plan: it changes nothing (R8). The limits are [`crate::Limits::default`].
pub fn plan(doc: &Document, ticket: &Ticket) -> Result<Plan, Error> {
    plan_with(doc, ticket, &crate::Limits::default())
}

/// The plan with the limits of the caller.
pub fn plan_with(doc: &Document, ticket: &Ticket, limits: &crate::Limits) -> Result<Plan, Error> {
    plan_to(doc, ticket, limits, Destination::Render)
}

/// The output profile that the ICCBased alternate N = 4 is compared with (R11): one equal to it is
/// converted to DeviceCMYK with the same numbers.
#[derive(Clone, Copy, Default)]
pub enum Destination<'a> {
    /// The profile of the printing condition of the file, as [`plan_with`]: where the file claims
    /// PDF/X, that of its one `/GTS_PDFX` output intent, and no profile at all where that cannot be
    /// used; else the default output profile of the render (`ifpdf_color::is_output_profile`).
    #[default]
    Render,
    /// The rule of the caller over the decompressed profile bytes.
    Bytes(&'a dyn Fn(&[u8]) -> bool),
    /// An answer known in advance for every ICCBased N = 4: the profile stream is not decompressed.
    Known(bool),
}

impl std::fmt::Debug for Destination<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Destination::Render => f.write_str("Render"),
            Destination::Bytes(_) => f.write_str("Bytes(..)"),
            Destination::Known(answer) => write!(f, "Known({answer})"),
        }
    }
}

/// A replaced definition of the conversion: the place of the write and the kind of output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replaced {
    pub place: Place,
    /// `None` is a mask where only `/Matte` changes.
    pub output: Option<Output>,
}

/// The place of the conversion write.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// A `/ColorSpace` entry: the holder and the path to the key.
    Entry { holder: ObjId, path: Vec<Step> },
    /// The dictionary (and the data) of an image or mask: the whole object.
    Image(ObjId),
    /// The shading dictionary: the holder and the path (empty is the whole object).
    Shading { holder: ObjId, path: Vec<Step> },
}

/// The kind of output of the conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Output {
    /// DeviceCMYK (the alternate DeviceCMYK, ICCBased N = 4 equal to the output profile, NChannel).
    DeviceCmyk,
    /// The DeviceN of process inks over DeviceCMYK (overprint, item 10).
    ProcessN,
    /// DeviceGray.
    DeviceGray,
    /// The alternate as in the file: DeviceRGB, ICCBased with an N not equal to the output profile,
    /// Lab, Cal.
    Alternate,
}

/// Kind of the output of the new space; for Indexed and a pattern — by the base.
fn output(space: &ImageSpace) -> Output {
    match space {
        ImageSpace::Process(_) | ImageSpace::Wrapped(..) => Output::ProcessN,
        ImageSpace::Object(object) => output_of(object, 0),
    }
}

fn output_of(object: &Object, depth: usize) -> Output {
    match object {
        Object::Name(name) if name.as_bytes() == b"DeviceCMYK" => Output::DeviceCmyk,
        Object::Name(name) if name.as_bytes() == b"DeviceGray" => Output::DeviceGray,
        Object::Array(items) if depth < 4 => match (items.first(), items.get(1)) {
            (Some(Object::Name(family)), Some(base))
                if matches!(family.as_bytes(), b"Indexed" | b"Pattern") =>
            {
                output_of(base, depth + 1)
            }
            _ => Output::Alternate,
        },
        _ => Output::Alternate,
    }
}

/// [`plan_with`] with the output profile of the caller: the rule is carried by all the converters
/// of the plan, and the survey of the spaces too.
pub fn plan_to(
    doc: &Document,
    ticket: &Ticket,
    limits: &crate::Limits,
    destination: Destination<'_>,
) -> Result<Plan, Error> {
    plan_composed(doc, ticket, limits, destination, Compose::default())
}

/// Which definitions the conversion takes: Separation, DeviceN (NChannel counts as
/// DeviceN), and optionally only those whose alternate is the named Device space. A
/// rejected definition is left untouched. `Default`: both kinds, any alternate.
///
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub separation: bool,
    pub device_n: bool,
    /// `Some(name)`: only definitions whose alternate is the Device space `name`.
    pub alternate: Option<ifpdf_model::Name>,
}

impl Default for Filter {
    fn default() -> Filter {
        Filter {
            separation: true,
            device_n: true,
            alternate: None,
        }
    }
}

impl Filter {
    /// Scope of the given kinds and alternate.
    pub fn new(separation: bool, device_n: bool, alternate: Option<ifpdf_model::Name>) -> Filter {
        Filter {
            separation,
            device_n,
            alternate,
        }
    }
}

/// Per definition, a new alternate (a Device space name) and a composed function g, a type
/// 0 stream in `functions`. The conversion takes g and the new alternate as if the file
/// had them.
pub struct Alternates {
    /// Document holding the composed functions.
    pub functions: Document,
    /// [`definition_key`] of the definition → new alternate and g's number in `functions`.
    pub map: std::collections::BTreeMap<DefinitionKey, (ifpdf_model::Name, ObjId)>,
}

/// Key of a Separation or DeviceN definition in [`Alternates::map`]: the [`tint_key`] of
/// its tint function, then its alternate as [`definition_key`] writes it. Two definitions
/// with one tint function record and different alternates have different keys.
pub type DefinitionKey = (Vec<u8>, Vec<u8>);

/// Key of a tint function: its record as written in the definition (a reference, or the
/// direct value).
pub fn tint_key(tint: &Object) -> Vec<u8> {
    let mut key = Vec::new();
    // Writing into a `Vec` does not fail on I/O; a value it cannot write gets an empty key.
    if ifpdf_cos::write::object(&mut key, tint).is_err() {
        key.clear();
    }
    key
}

/// `object` as written; `None` for a value that cannot be written.
fn written(object: &Object) -> Option<Vec<u8>> {
    let mut key = Vec::new();
    ifpdf_cos::write::object(&mut key, object).ok()?;
    Some(key)
}

/// `object` with one reference followed, as the content interpreter reads a colour space.
fn resolved<'a>(doc: &Document, object: &'a Object) -> Option<At<'a>> {
    Some(match object {
        Object::Ref(id) => At::End(doc.value(*id).ok()??),
        other => At::Direct(other),
    })
}

/// [`DefinitionKey`] of the definition with the alternate record `alternate` and the tint
/// function record `tint` of the file. The alternate is taken in the form
/// [`space_key`] gives for the same definition parsed by the content interpreter: a
/// reference to it followed once; an array as its family name and its parameter as
/// written (`[/ICCBased 5 0 R]`, `[/Lab << … >>]`); a one-item array as its name. `None`:
/// a record that cannot be read or written; such a definition is not in the map.
pub fn definition_key(doc: &Document, alternate: &Object, tint: &Object) -> Option<DefinitionKey> {
    let alternate = resolved(doc, alternate)?;
    let alternate = alternate.object()?;
    let items = match alternate {
        Object::Array(items) => items.as_slice(),
        _ => &[],
    };
    let family = items.first().and_then(|item| resolved(doc, item));
    let alternate = match (family.as_ref().and_then(At::object), items.get(1)) {
        (Some(family @ Object::Name(_)), None) => written(family)?,
        (Some(family @ Object::Name(_)), Some(parameter)) => {
            written(&Object::Array(vec![family.clone(), parameter.clone()]))?
        }
        _ => written(alternate)?,
    };
    Some((written(tint)?, alternate))
}

/// [`DefinitionKey`] of a definition parsed by the content interpreter: its alternate
/// space and its tint function record ([`definition_key`] of the same definition in the
/// file). `None`: an alternate the interpreter does not give to a definition, or a value
/// that cannot be written.
pub fn space_key(alternate: &ifpdf_content::ColorSpace, tint: &Object) -> Option<DefinitionKey> {
    use ifpdf_content::ColorSpace;
    let name = |name: &str| Object::Name(ifpdf_model::Name::new(name));
    let family = |family: &str, parameter: &ifpdf_content::Src| {
        Object::Array(vec![name(family), crate::convert::tint_record(parameter)])
    };
    let alternate = match alternate {
        ColorSpace::DeviceGray => name("DeviceGray"),
        ColorSpace::DeviceRGB => name("DeviceRGB"),
        ColorSpace::DeviceCMYK => name("DeviceCMYK"),
        ColorSpace::CalGray(parameter) => family("CalGray", parameter),
        ColorSpace::CalRGB(parameter) => family("CalRGB", parameter),
        ColorSpace::CalCMYK(parameter) => family("CalCMYK", parameter),
        ColorSpace::Lab(parameter) => family("Lab", parameter),
        ColorSpace::IccBased { profile, .. } => family("ICCBased", profile),
        _ => return None,
    };
    Some((written(tint)?, written(&alternate)?))
}

/// The caller's composition.
#[derive(Clone, Default)]
pub struct Compose<'a> {
    pub alternates: Option<&'a Alternates>,
    pub scope: Filter,
    /// The caller's target is not DeviceCMYK: an NChannel converts whole, through its alternate and
    /// tint function. The mix of `/Colorants` adds CMYK and has no meaning there.
    pub whole_nchannel: bool,
}

/// [`plan_to`] with the caller's composition: the alternate map and the definition scope.
pub fn plan_composed(
    doc: &Document,
    ticket: &Ticket,
    limits: &crate::Limits,
    destination: Destination<'_>,
    compose: Compose<'_>,
) -> Result<Plan, Error> {
    check(ticket)?;
    let census =
        ifpdf_info::inks_with(doc, &ifpdf_info::Limits::default(), Some(crate::equivalent))?;
    let inks = census.inks;
    let notes = census.notes;
    let mut budget = Budget::default();
    let walked = walk(doc, &mut budget)?;
    // The limits of ink collection (call ceiling, bases, equivalents, signatures) — warnings of the
    // edit: the list of inks may be incomplete.
    let mut warnings = limit_notes(&notes);
    warnings.extend(walked.warnings);
    // As in [`distinct`]; here the order is of no use.
    let names = walked.containers.iter().flat_map(|c| c.names.iter());
    let mut names: Vec<&Name> = names.collect();
    names.sort_unstable_by_key(|name| name.as_bytes().as_ptr());
    names.dedup_by(|name, last| name.shares(last));
    for name in &names {
        budget.name(name.as_bytes())?;
    }
    let universe: BTreeSet<Vec<u8>> = names
        .into_iter()
        .map(written_key)
        // An ink painted only from an inline image stands in no object (D6).
        .chain(
            inks.iter()
                .filter_map(|ink| ifpdf_info::name_bytes(&ink.name).ok()),
        )
        .filter(|name| ink(name))
        .collect();
    let convert = match &ticket.convert {
        Some(convert) => {
            let targets = targets(convert, &universe)?;
            let conversion = crate::convert::prepare(
                doc,
                (&walked.links, walked.seen),
                targets,
                limits,
                convert.overprint_zero,
                destination,
                compose,
            )?;
            warnings.extend(conversion.warnings.iter().cloned());
            Some(conversion)
        }
        None => None,
    };
    Ok(Plan {
        convert,
        universe,
        warnings,
        inks,
        notes,
    })
}

/// The work of the plan per call: the reference resolutions of the walk over places and the work of
/// the caller over the result of the walk through [`Budget::spend`].
///
#[derive(Default)]
pub struct Budget {
    work: u64,
}

impl Budget {
    /// Spends the work `amount`; above the limit, `pdf.limit`.
    pub fn spend(&mut self, amount: usize) -> Result<(), Error> {
        self.work = self.work.saturating_add(amount as u64);
        match self.work > RULES_WORK {
            true => Err(Error::new(
                "pdf.limit",
                format!(
                    "edit plan: work exceeds {RULES_WORK} checks of names and elements of the allowed objects"
                ),
            )),
            false => Ok(()),
        }
    }

    /// Spends the reading of the name `name`, its comparison or its copy: one for each
    /// [`MAX_NAME`] + 1 bytes, so a name of a usual length costs only its element.
    pub(crate) fn name(&mut self, name: &[u8]) -> Result<(), Error> {
        self.spend(name.len() / (MAX_NAME + 1))
    }
}
