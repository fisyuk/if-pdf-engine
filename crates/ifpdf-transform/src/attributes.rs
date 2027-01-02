//! DeviceN attributes (§8.6.6.5, Tables 70–71): `/Colorants` entries and `/Process /ColorSpace`.
//! `ifpdf_content::ColorSpace` does not parse the entries (`colorants` is only names, `attributes`
//! is `Src`), so the raw values are parsed here: a `/Colorants` entry is a Separation with a
//! Device* alternate, ICCBased, Lab, CalGray, CalRGB; `/Process /ColorSpace` — the same without
//! Separation. The values are dereferenced, as in `ifpdf-content` (`Src::Value` of the dereferenced
//! element), so that the `Src` of an entry's function compares with the one that the same array has
//! as a resource.
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::{Document, Name, Object, Value};

/// A `/Colorants` entry: a colourant name and a Separation.
#[derive(Clone, Debug)]
pub(crate) struct Colorant {
    pub space: Arc<ColorSpace>,
    /// The family of the entry's Device alternate (the scope's `/Default*` are not substituted for
    /// it — the place is `Collected::colorant_devices`).
    pub device: Option<&'static str>,
}

/// Parsed DeviceN attributes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Attributes {
    /// The number that `parse` was given for `/Colorants`: many spaces can share one dictionary.
    pub colorants: Option<usize>,
    /// `/Process /ColorSpace`.
    pub process: Option<Arc<ColorSpace>>,
}

/// Dereferencing a value (a reference is an indirect object).
pub(crate) fn resolved(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => doc.value(*id).ok().flatten(),
        _ => Some(value),
    }
}

/// The DeviceN attributes of `src`. `Err` — a `transform.not_ready` kind of refusal. `shared`: the
/// number of a `/Colorants` dictionary, which [`colorants`] reads once.
pub(crate) fn parse(
    doc: &Document,
    src: &Src,
    shared: impl FnOnce(&Value) -> Result<usize, &'static str>,
) -> Result<Attributes, &'static str> {
    let Src::Value(value) = src else {
        return Err("DeviceN attributes inline");
    };
    let mut out = Attributes::default();
    if let Some(colorants) = value.key(b"Colorants").and_then(|v| resolved(doc, v)) {
        out.colorants = Some(shared(&colorants)?);
    }
    if let Some(process) = value.key(b"Process").and_then(|v| resolved(doc, v)) {
        let space = process
            .key(b"ColorSpace")
            .and_then(|v| resolved(doc, v))
            .ok_or("DeviceN /Process without /ColorSpace")?;
        out.process = Some(Arc::new(simple(doc, &space)?.0));
    }
    Ok(out)
}

/// The entries of the `/Colorants` dictionary `value`.
pub(crate) fn colorants(doc: &Document, value: &Value) -> Result<Vec<Colorant>, &'static str> {
    let Some(dict) = value.dict() else {
        return Err("DeviceN /Colorants not a dictionary");
    };
    let entry = |(name, _): (&Name, &Object)| {
        crate::rows::steps(1);
        let entry = (value.key(name.as_bytes()))
            .and_then(|v| resolved(doc, v))
            .ok_or("DeviceN /Colorants entry not readable")?;
        separation(doc, &entry, ifpdf_content::ink_name(name))
    };
    dict.iter().map(entry).collect()
}

/// A `/Colorants` entry — an array of Separations.
pub(crate) fn separation(
    doc: &Document,
    entry: &Value,
    name: Name,
) -> Result<Colorant, &'static str> {
    let unreadable = "DeviceN /Colorants entry not a Separation";
    match entry.object() {
        Some(Object::Array(items))
            if items.len() == 4
                && items.first().and_then(Object::as_name) == Some(&b"Separation"[..]) => {}
        _ => return Err(unreadable),
    }
    let alternate = entry
        .item(2)
        .and_then(|v| resolved(doc, v))
        .ok_or(unreadable)?;
    let tint = entry
        .item(3)
        .and_then(|v| resolved(doc, v))
        .ok_or(unreadable)?;
    let (alternate, device) = simple(doc, &alternate)?;
    Ok(Colorant {
        space: Arc::new(ColorSpace::Separation {
            name,
            alternate: Box::new(alternate),
            tint: Src::Value(tint),
            // A `/Colorants` entry by its key: no name read from a cut.
            cut: false,
        }),
        device,
    })
}

/// The space of a name in a stream without calls, of its shadings and shading patterns: one of
/// [`simple`] or a Separation over it.
pub(crate) fn plain(doc: &Document, value: &Value) -> Option<ColorSpace> {
    if let Some(Object::Array(items)) = value.object()
        && items.first().and_then(Object::as_name) == Some(&b"Separation"[..])
    {
        let name = value.item(1).and_then(|name| resolved(doc, name))?;
        let name = ifpdf_content::ink_name(&Name::new(name.object()?.as_name()?));
        let colorant = separation(doc, value, name).ok()?;
        return Arc::into_inner(colorant.space);
    }
    simple(doc, value).ok().map(|(space, _)| space)
}

/// The alternate of an entry or `/Process /ColorSpace`: Device* (and the family), ICCBased (`/N` 1,
/// 3, 4; `/Alternate` is not read), Lab, CalGray, CalRGB.
pub(crate) fn simple(
    doc: &Document,
    value: &Value,
) -> Result<(ColorSpace, Option<&'static str>), &'static str> {
    let unreadable = "DeviceN attribute color space not readable";
    match value.object() {
        Some(Object::Name(name)) => match name.as_bytes() {
            b"DeviceGray" => Ok((ColorSpace::DeviceGray, Some("Gray"))),
            b"DeviceRGB" => Ok((ColorSpace::DeviceRGB, Some("RGB"))),
            b"DeviceCMYK" => Ok((ColorSpace::DeviceCMYK, Some("CMYK"))),
            _ => Err(unreadable),
        },
        Some(Object::Array(items)) => {
            let family = items.first().and_then(Object::as_name).ok_or(unreadable)?;
            let second = value
                .item(1)
                .and_then(|v| resolved(doc, v))
                .ok_or(unreadable)?;
            match family {
                b"ICCBased" => {
                    let n = second
                        .dict()
                        .and_then(|d| d.get(b"N"))
                        .and_then(|n| match n {
                            Object::Int(i) => Some(*i),
                            _ => None,
                        })
                        .ok_or(unreadable)?;
                    if second.stream().is_none() || !matches!(n, 1 | 3 | 4) {
                        return Err(unreadable);
                    }
                    Ok((
                        ColorSpace::IccBased {
                            n: n as u8,
                            p: None,
                            alternate: None,
                            alternate_dropped: false,
                            profile: Src::Value(second),
                        },
                        None,
                    ))
                }
                b"Lab" | b"CalGray" | b"CalRGB" => {
                    if !matches!(second.object(), Some(Object::Dict(_))) {
                        return Err(unreadable);
                    }
                    let src = Src::Value(second);
                    Ok((
                        match family {
                            b"Lab" => ColorSpace::Lab(src),
                            b"CalGray" => ColorSpace::CalGray(src),
                            _ => ColorSpace::CalRGB(src),
                        },
                        None,
                    ))
                }
                _ => Err(unreadable),
            }
        }
        _ => Err(unreadable),
    }
}
