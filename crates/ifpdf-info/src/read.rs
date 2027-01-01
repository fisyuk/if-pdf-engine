//! Reading of the values that `info` reads itself: a reference to a missing object, a wrong type
//! or a `get` error give a skip and a note — `info.value` or the core code of the `get` error.
//!
use ifpdf_model::{Document, Name, Object, Value};

/// Code of a value of the wrong type where `info` reads a dictionary itself.
pub const VALUE: &str = "info.value";

/// A longer reference chain — the value is not found.
const CHAIN: usize = 8;

/// A note without a page: code and text.
pub type Raw = (&'static str, String);

/// Reader of document values: errors — into `notes`.
pub struct Reader<'d> {
    pub doc: &'d Document,
    pub notes: Vec<Raw>,
}

impl<'d> Reader<'d> {
    pub fn new(doc: &'d Document) -> Reader<'d> {
        Reader {
            doc,
            notes: Vec::new(),
        }
    }

    pub fn note(&mut self, code: &'static str, text: String) {
        self.notes.push((code, text));
    }

    /// A value with the reference chain dereferenced; a missing object — `None` and `info.value`, a
    /// read error — `None` and the core code.
    pub fn deref(&mut self, value: Value, what: &str) -> Option<Value> {
        let mut current = value;
        for _ in 0..CHAIN {
            let Some(Object::Ref(id)) = current.object() else {
                return Some(current);
            };
            let id = *id;
            match self.doc.value(id) {
                Ok(Some(found)) => current = found,
                Ok(None) => {
                    self.note(
                        VALUE,
                        format!(
                            "{what}: reference to a missing object {} {}",
                            id.num, id.r#gen
                        ),
                    );
                    return None;
                }
                Err(error) => {
                    self.note(error.code(), format!("{what}: {error}"));
                    return None;
                }
            }
        }
        self.note(
            VALUE,
            format!("{what}: reference chain is longer than {CHAIN}"),
        );
        None
    }

    /// Value of a key of the dictionary `holder` with dereferencing; no key — `None` without a
    /// note.
    pub fn get(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<Value> {
        let found = holder.key(key)?;
        self.deref(found, what)
    }

    /// Integer of a key; another type — `None` and `info.value`.
    pub fn integer(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<i64> {
        let found = self.get(holder, key, what)?;
        match found.object() {
            Some(Object::Int(value)) => Some(*value),
            Some(Object::Null) => None,
            _ => {
                self.note(VALUE, format!("{what}: not an integer"));
                None
            }
        }
    }

    /// Name of a key, a shared copy; another type — `None` and `info.value`.
    pub fn name(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<Name> {
        let found = self.get(holder, key, what)?;
        match found.object() {
            Some(Object::Name(name)) => Some(name.clone()),
            Some(Object::Null) => None,
            _ => {
                self.note(VALUE, format!("{what}: not a name"));
                None
            }
        }
    }

    /// String of a key (bytes); another type — `None` and `info.value`.
    pub fn string(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<Vec<u8>> {
        let found = self.get(holder, key, what)?;
        match found.object() {
            Some(Object::Str(bytes)) => Some(bytes.clone()),
            Some(Object::Null) => None,
            _ => {
                self.note(VALUE, format!("{what}: not a string"));
                None
            }
        }
    }
}

/// Value of a dictionary that `info` holds as `Dict` (catalog, trailer, `/Info`): direct or found
/// by reference.
pub enum Found<'a> {
    Direct(&'a Object),
    Value(Value),
}

impl Found<'_> {
    pub fn object(&self) -> Option<&Object> {
        match self {
            Found::Direct(object) => Some(object),
            Found::Value(value) => value.object(),
        }
    }
}

impl<'d> Reader<'d> {
    /// A direct value or one found by reference.
    pub fn found<'a>(&mut self, object: &'a Object, what: &str) -> Option<Found<'a>> {
        match object {
            Object::Ref(id) => match self.doc.value(*id) {
                Ok(Some(value)) => self.deref(value, what).map(Found::Value),
                Ok(None) => {
                    self.note(
                        VALUE,
                        format!(
                            "{what}: reference to a missing object {} {}",
                            id.num, id.r#gen
                        ),
                    );
                    None
                }
                Err(error) => {
                    self.note(error.code(), format!("{what}: {error}"));
                    None
                }
            },
            other => Some(Found::Direct(other)),
        }
    }
}

/// Object number as the string `"N G"`.
pub fn object(id: ifpdf_model::ObjId) -> String {
    format!("{} {}", id.num, id.r#gen)
}
