//! The one reading of a value the crate judges: the value itself, or the object at the end of its
//! chain of references (ISO 32000-2 §7.3.10). A `null`, a reference to an undefined object and a
//! chain that loops are an absent key (§7.3.7). [`Document::follow`] walks each chain once.
use std::sync::Arc;

use ifpdf_model::{Body, Chain, Dict, Document, Error, ErrorKind, ObjId, Object, Parsed};

/// The value of a key, without a copy: as it stands in its dictionary, or an indirect object.
pub(crate) enum Held<'v> {
    Here(&'v Object),
    At(ObjId, Arc<Parsed>),
}

impl Held<'_> {
    /// The value; `None` for a stream.
    pub(crate) fn object(&self) -> Option<&Object> {
        match self {
            Held::Here(object) => Some(object),
            Held::At(_, parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    /// A dictionary, not that of a stream.
    pub(crate) fn dict(&self) -> Option<&Dict> {
        self.object().and_then(Object::as_dict)
    }

    pub(crate) fn name(&self) -> Option<&[u8]> {
        self.object().and_then(Object::as_name)
    }

    pub(crate) fn number(&self) -> Option<f64> {
        match self.object()? {
            Object::Int(value) => Some(*value as f64),
            Object::Real(real) => Some(real.value()),
            _ => None,
        }
    }

    /// The number of a stream and its dictionary.
    pub(crate) fn stream(&self) -> Option<(ObjId, &Dict)> {
        match self {
            Held::At(id, parsed) => match &parsed.body {
                Body::Stream(stream) => Some((*id, &stream.dict)),
                Body::Object(_) => None,
            },
            Held::Here(_) => None,
        }
    }
}

/// The value of a dictionary entry or of an array item; `None` — absent.
pub(crate) fn held<'v>(
    doc: &Document,
    value: Option<&'v Object>,
) -> Result<Option<Held<'v>>, Error> {
    let first = match value {
        None | Some(Object::Null) => return Ok(None),
        Some(Object::Ref(id)) => *id,
        Some(value) => return Ok(Some(Held::Here(value))),
    };
    let Some(mut parsed) = doc.get(first)? else {
        return Ok(None);
    };
    let mut id = first;
    if matches!(parsed.body, Body::Object(Object::Ref(_))) {
        let Chain::End(end) = doc.follow(first)? else {
            return Ok(None);
        };
        let Some(last) = doc.get(end)? else {
            return Ok(None);
        };
        (id, parsed) = (end, last);
    }
    Ok(match parsed.body {
        Body::Object(Object::Null) => None,
        _ => Some(Held::At(id, parsed)),
    })
}

/// The object cannot be read: it is broken, or nested too deeply or too long to parse.
fn unreadable(error: &Error) -> bool {
    matches!(error.kind, ErrorKind::Malformed | ErrorKind::Limit)
}

/// `read` with no value where the object cannot be read. Any other error goes up.
pub(crate) fn readable<T>(read: Result<Option<T>, Error>) -> Result<Option<T>, Error> {
    match read {
        Err(error) if unreadable(&error) => Ok(None),
        read => read,
    }
}

/// Whether a key has a value, and not a `neutral` one. A value that cannot be read is taken for
/// such: the key that names a broken object goes, and the file is not refused for it.
pub(crate) fn set(
    doc: &Document,
    value: Option<&Object>,
    neutral: impl FnOnce(&Object) -> bool,
) -> Result<bool, Error> {
    match held(doc, value) {
        Ok(None) => Ok(false),
        Ok(Some(held)) => Ok(!held.object().is_some_and(neutral)),
        Err(error) if unreadable(&error) => Ok(true),
        Err(error) => Err(error),
    }
}
