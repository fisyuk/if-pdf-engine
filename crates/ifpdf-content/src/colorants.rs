//! The one reading of the colorant names of a Separation or DeviceN and of the process components
//! of an NChannel (ISO 32000-2 §8.6.6.4, §8.6.6.5, Tables 70 to 72). The parse of a space, the walk
//! over the ink names of a document and the conversion of inks (`ifpdf-inks`) take it from here,
//! each with its own way to read a reference ([`Follow`]).
use std::sync::Arc;

use ifpdf_model::{Dict, Name, ObjId, Object, Value};

use crate::color::{cmyk_process_space, ink_name, process_place};
use crate::read::number;

/// How a reader reads references: "any object value may be a direct or an indirect reference"
/// (ISO 32000-2 §7.3.10).
pub trait Follow {
    type Error;

    /// The object at the end of the reference `id`, past a reference chain; `None`: missing.
    fn end(&mut self, id: ObjId) -> Result<Option<Value>, Self::Error>;

    /// The ink of the colorant name `name`, read past the reference `reference` (`None`: direct):
    /// [`ink_name`]. A reader of many references to one name can keep its ink: made anew, the ink
    /// of a name that byte 0 cuts is a copy of its bytes.
    fn ink(&mut self, name: &Name, _reference: Option<ObjId>) -> Result<Name, Self::Error> {
        Ok(ink_name(name))
    }
}

/// A value: direct, or the object at the end of its reference.
pub enum At<'a> {
    Direct(&'a Object),
    End(Value),
}

impl At<'_> {
    /// The value; a stream has none.
    pub fn object(&self) -> Option<&Object> {
        match self {
            At::Direct(object) => Some(object),
            At::End(value) => value.object(),
        }
    }

    /// The dictionary of the value; of a stream, its dictionary.
    pub fn dict(&self) -> Option<&Dict> {
        match self {
            At::Direct(object) => object.as_dict(),
            At::End(value) => value.dict(),
        }
    }

    fn name(&self) -> Option<&Name> {
        match self.object() {
            Some(Object::Name(name)) => Some(name),
            _ => None,
        }
    }
}

/// The value `object` past its reference; `None`: missing.
pub fn at<'a, F: Follow + ?Sized>(
    object: &'a Object,
    from: &mut F,
) -> Result<Option<At<'a>>, F::Error> {
    match object {
        Object::Ref(id) => Ok(from.end(*id)?.map(At::End)),
        direct => Ok(Some(At::Direct(direct))),
    }
}

fn key<'a, F: Follow + ?Sized>(
    dict: &'a Dict,
    key: &[u8],
    from: &mut F,
) -> Result<Option<At<'a>>, F::Error> {
    match dict.get(key) {
        Some(object) => at(object, from),
        None => Ok(None),
    }
}

/// A colorant name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colorant {
    /// The name as it is in the file.
    pub written: Name,
    /// Its ink ([`ink_name`]).
    pub ink: Name,
    /// The reference that stands for the name, as it stands; `None`: the name is direct.
    pub reference: Option<ObjId>,
}

impl Colorant {
    /// Byte 0 cut the name. gs draws a Separation or DeviceN `/All#00X` on a spot plate `All` and
    /// a Separation `/None#00X` through the alternate, silently; the warning is the parser's
    /// `pdf.name_nul`.
    pub fn cut(&self) -> bool {
        self.ink.as_bytes().len() != self.written.as_bytes().len()
    }
}

/// The colorant name `item`: an element of an array of names, or the name of a Separation, as it
/// stands. `None`: no name there.
pub fn colorant<F: Follow + ?Sized>(
    item: &Object,
    from: &mut F,
) -> Result<Option<Colorant>, F::Error> {
    let Some(written) = at(item, from)?.and_then(|found| found.name().cloned()) else {
        return Ok(None);
    };
    let reference = item.as_ref_id();
    Ok(Some(Colorant {
        ink: from.ink(&written, reference)?,
        written,
        reference,
    }))
}

/// Whether the DeviceN attributes `attributes` are of an NChannel (ISO 32000-2 Table 70).
pub fn nchannel<F: Follow + ?Sized>(attributes: &Dict, from: &mut F) -> Result<bool, F::Error> {
    Ok(key(attributes, b"Subtype", from)?
        .is_some_and(|subtype| subtype.name().is_some_and(|n| n.as_bytes() == b"NChannel")))
}

/// A CMYK `/Process /ColorSpace`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmyk {
    Device,
    /// ICCBased; the object of its profile stream.
    Profile(Option<ObjId>),
}

/// The `/Process /ColorSpace` `space` if it is CMYK ([`cmyk_process_space`]): the family and the
/// `/N` of its profile, each resolved.
pub fn cmyk_space<F: Follow + ?Sized>(
    space: &Object,
    from: &mut F,
) -> Result<Option<Cmyk>, F::Error> {
    let Some(space) = at(space, from)? else {
        return Ok(None);
    };
    match space.object() {
        Some(Object::Name(family)) => {
            Ok(cmyk_process_space(family.as_bytes(), None).then_some(Cmyk::Device))
        }
        Some(Object::Array(items)) => {
            let family = match items.first() {
                Some(family) => at(family, from)?,
                None => None,
            };
            let profile = match items.get(1) {
                Some(profile) => at(profile, from)?,
                None => None,
            };
            let n = match profile.as_ref().and_then(At::dict) {
                Some(profile) => key(profile, b"N", from)?
                    .as_ref()
                    .and_then(At::object)
                    .and_then(number),
                None => None,
            };
            let family = family.as_ref().and_then(At::name).map(Name::as_bytes);
            Ok(match family {
                Some(b"DeviceCMYK") => Some(Cmyk::Device),
                Some(family) if cmyk_process_space(family, n) => {
                    Some(Cmyk::Profile(match profile {
                        Some(At::End(profile)) => Some(profile.holder()),
                        _ => None,
                    }))
                }
                _ => None,
            })
        }
        _ => Ok(None),
    }
}

/// The CMYK `/Process /ColorSpace` of the DeviceN attributes `attributes` ([`cmyk_space`]).
pub fn cmyk_process<F: Follow + ?Sized>(
    attributes: &Dict,
    from: &mut F,
) -> Result<Option<Cmyk>, F::Error> {
    let process = key(attributes, b"Process", from)?;
    match process
        .as_ref()
        .and_then(At::dict)
        .and_then(|process| process.get(b"ColorSpace"))
    {
        Some(space) => cmyk_space(space, from),
        None => Ok(None),
    }
}

/// The names of the `/Components` of the `/Process` dictionary `process` in order; an element that
/// is no name is skipped.
pub fn components<F: Follow + ?Sized>(
    process: &Dict,
    from: &mut F,
) -> Result<Vec<Colorant>, F::Error> {
    match process.get(b"Components") {
        Some(list) => names_of(list, usize::MAX, from),
        None => Ok(Vec::new()),
    }
}

/// The names of the `/Components` value `list`, at most `most` ([`components`]).
fn names_of<F: Follow + ?Sized>(
    list: &Object,
    most: usize,
    from: &mut F,
) -> Result<Vec<Colorant>, F::Error> {
    let mut names = Vec::new();
    let list = at(list, from)?;
    if let Some(Object::Array(items)) = list.as_ref().and_then(At::object) {
        for item in items {
            if names.len() >= most {
                break;
            }
            names.extend(colorant(item, from)?);
        }
    }
    Ok(names)
}

/// The process components of an NChannel over a CMYK `/Process /ColorSpace`: the inks of the first
/// four `/Components`, on the planes C, M, Y, K in order (ISO 32000-2 Table 71). Empty for every
/// other DeviceN: then no name of it is a component by its place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessInks(Option<Arc<[Name]>>);

impl ProcessInks {
    /// The components of the `/Process` value `process` of an NChannel ([`nchannel`]); `read`
    /// reads its `/Components` value ([`ProcessInks::of_components`]), so a reader can keep the
    /// answer per object.
    pub fn of_process<F: Follow + ?Sized>(
        process: &Object,
        from: &mut F,
        read: impl FnOnce(&Object, &mut F) -> Result<ProcessInks, F::Error>,
    ) -> Result<ProcessInks, F::Error> {
        let process = at(process, from)?;
        let Some(process) = process.as_ref().and_then(At::dict) else {
            return Ok(ProcessInks::default());
        };
        match (process.get(b"ColorSpace"), process.get(b"Components")) {
            (Some(space), Some(list)) if cmyk_space(space, from)?.is_some() => read(list, from),
            _ => Ok(ProcessInks::default()),
        }
    }

    /// The components of the `/Components` value `list` of a CMYK `/Process`.
    pub fn of_components<F: Follow + ?Sized>(
        list: &Object,
        from: &mut F,
    ) -> Result<ProcessInks, F::Error> {
        let inks: Arc<[Name]> = names_of(list, 4, from)?
            .into_iter()
            .map(|component| component.ink)
            .collect();
        Ok(ProcessInks((!inks.is_empty()).then_some(inks)))
    }

    /// The inks in the order of their planes.
    pub fn inks(&self) -> &[Name] {
        self.0.as_deref().unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The process plane (0…3 = C, M, Y, K) of the component `ink` ([`process_place`]); `None`: it
    /// is no component.
    pub fn plane(&self, ink: &Name) -> Option<usize> {
        process_place(self.inks().iter().map(Name::as_bytes), ink.as_bytes())
    }

    /// The components of both readers of one place; a name that one of them has as a colorant of
    /// its own stays an ink there. The planes are of no use past it.
    pub fn both(&self, other: &ProcessInks) -> ProcessInks {
        if self == other {
            return self.clone();
        }
        let inks: Arc<[Name]> = self
            .inks()
            .iter()
            .filter(|ink| other.plane(ink).is_some())
            .cloned()
            .collect();
        ProcessInks((!inks.is_empty()).then_some(inks))
    }
}
