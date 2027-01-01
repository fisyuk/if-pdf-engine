//! A PDF value without a copy: a parsed indirect object and the path to the value in it.
use std::sync::Arc;

use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Parsed, Stream};

/// A path step inside an indirect object: a dictionary key (for a stream — its dictionary) or an
/// array index.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Step {
    Key(Key),
    Index(usize),
}

impl Step {
    /// The step to the key `key` of `dict`: with the name the dictionary holds, so the bytes are
    /// not copied. A key it lacks makes a step that leads nowhere in it.
    pub(crate) fn key(dict: Option<&Dict>, key: &[u8]) -> Step {
        let pair = dict.and_then(|dict| dict.position(key));
        match pair.and_then(|pair| Some((dict?.pair(pair)?.0, pair))) {
            Some((name, pair)) => Step::pair(name, pair),
            None => Step::Key(Name::new(key).into()),
        }
    }

    /// The step to the pair number `pair` of a dictionary, whose key is `name`.
    pub(crate) fn pair(name: &Name, pair: usize) -> Step {
        Step::Key(Key {
            name: name.clone(),
            pair,
        })
    }
}

/// The key of a step: its name and, as a hint, the number of its pair in the dictionary the step
/// was made on. The steps of a value are walked again at every read of it: the pair is found by the
/// number, without a comparison of the name's bytes, however long it is. Equality, order, hash and
/// `Debug` are by the name alone.
#[derive(Clone)]
pub struct Key {
    name: Name,
    pair: usize,
}

impl Key {
    pub fn name(&self) -> &Name {
        &self.name
    }

    /// The value of the key in `dict`. The number counts only where the pair has the very name of
    /// the step; in another parse of the object the key is looked up.
    fn find<'d>(&self, dict: &'d Dict) -> Option<&'d Object> {
        match dict.pair(self.pair) {
            Some((name, value)) if name.shares(&self.name) => Some(value),
            _ => dict.get(self.name.as_bytes()),
        }
    }
}

impl From<Name> for Key {
    fn from(name: Name) -> Key {
        Key { name, pair: 0 }
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        self.name == other.name
    }
}

impl Eq for Key {}

impl Ord for Key {
    fn cmp(&self, other: &Key) -> std::cmp::Ordering {
        self.name.cmp(&other.name)
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Key) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::hash::Hash for Key {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.name.fmt(f)
    }
}

/// A PDF value without a copy: the `Arc<Parsed>` of the indirect object where it lies and the path
/// to it.
#[derive(Clone, Debug)]
pub struct Value {
    parsed: Arc<Parsed>,
    holder: ObjId,
    path: Vec<Step>,
}

/// What lies on the path: a value or a whole stream.
pub(crate) enum Target<'p> {
    Object(&'p Object),
    Stream(&'p Stream),
}

/// Walk the path from the object body; `None` — no path.
pub(crate) fn navigate<'p>(parsed: &'p Parsed, path: &[Step]) -> Option<Target<'p>> {
    let mut steps = path.iter();
    let mut current = match &parsed.body {
        Body::Object(object) => object,
        Body::Stream(stream) => match steps.next() {
            None => return Some(Target::Stream(stream)),
            Some(Step::Key(key)) => key.find(&stream.dict)?,
            Some(Step::Index(_)) => return None,
        },
    };
    for step in steps {
        current = match (step, current) {
            (Step::Key(key), Object::Dict(dict)) => key.find(dict)?,
            (Step::Index(index), Object::Array(items)) => items.get(*index)?,
            _ => return None,
        };
    }
    Some(Target::Object(current))
}

/// An empty dictionary for places where there is no dictionary.
pub(crate) fn empty() -> &'static Dict {
    static EMPTY: std::sync::OnceLock<Dict> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Dict::default)
}

impl Value {
    pub(crate) fn new(parsed: Arc<Parsed>, holder: ObjId, path: Vec<Step>) -> Self {
        Self {
            parsed,
            holder,
            path,
        }
    }

    /// The whole indirect object.
    pub(crate) fn whole(parsed: Arc<Parsed>, id: ObjId) -> Self {
        Self::new(parsed, id, Vec::new())
    }

    /// `Some` — the value is itself an indirect object (it was a reference).
    pub fn id(&self) -> Option<ObjId> {
        self.path.is_empty().then_some(self.holder)
    }

    /// The indirect object in which the value lies: the caller keeps count of what was read by
    /// it.
    pub fn holder(&self) -> ObjId {
        self.holder
    }

    /// The value of a dictionary key (or stream dictionary) without dereferencing: a reference
    /// stays a reference. No key or not a dictionary — `None`.
    pub fn key(&self, key: &[u8]) -> Option<Value> {
        let dict = self.dict()?;
        let pair = dict.position(key)?;
        let (name, _) = dict.pair(pair)?;
        Some(self.child(Step::pair(name, pair)))
    }

    /// An array element without dereferencing. No element or not an array — `None`.
    pub fn item(&self, index: usize) -> Option<Value> {
        match self.object()? {
            Object::Array(items) if index < items.len() => Some(self.child(Step::Index(index))),
            _ => None,
        }
    }

    /// The value; `None` for a stream.
    pub fn object(&self) -> Option<&Object> {
        match navigate(&self.parsed, &self.path)? {
            Target::Object(object) => Some(object),
            Target::Stream(_) => None,
        }
    }

    /// A dictionary or a stream dictionary.
    pub fn dict(&self) -> Option<&Dict> {
        match navigate(&self.parsed, &self.path)? {
            Target::Object(object) => object.as_dict(),
            Target::Stream(stream) => Some(&stream.dict),
        }
    }

    pub fn stream(&self) -> Option<&Stream> {
        match navigate(&self.parsed, &self.path)? {
            Target::Stream(stream) => Some(stream),
            Target::Object(_) => None,
        }
    }

    /// The weight of the indirect object in which the value lies, what reading it costs: its array
    /// items and dictionary pairs, at least 1 (`Limits::value_items`).
    pub fn items(&self) -> usize {
        self.parsed.items
    }

    /// The way to the value inside [`Value::holder`], empty for a whole object: two values of one
    /// holder are one value only if their paths are equal.
    pub fn path(&self) -> &[Step] {
        &self.path
    }

    /// The parsed indirect object where the value lies: the holder of a tree entry is pinned by
    /// this `Arc`. For the crates of the engine: what the value keeps alive.
    #[doc(hidden)]
    pub fn parsed(&self) -> &Arc<Parsed> {
        &self.parsed
    }

    /// The value one step deeper without a copy.
    pub(crate) fn child(&self, step: Step) -> Value {
        let mut path = self.path.clone();
        path.push(step);
        Value::new(self.parsed.clone(), self.holder, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bytes, Document, Limits};

    /// The pair number of a step is a hint; in another parse of the object with the keys in
    /// another order the path leads to its own key, and is the same path.
    #[test]
    fn path_on_another_parse() {
        let at = |body: &str| {
            let first = format!("%PDF-1.7\n1 0 obj\n{body}\nendobj\n");
            let second = "2 0 obj\n<</Type /Pages /Kids [3 0 R] /Count 1>>\nendobj\n";
            let third = "3 0 obj\n<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9]>>\nendobj\n";
            let file = format!(
                "{first}{second}{third}xref\n0 4\n0000000000 65535 f \n0000000009 00000 n \n{:010} 00000 n \n{:010} 00000 n \ntrailer\n<</Size 4 /Root 1 0 R>>\nstartxref\n{}\n%%EOF\n",
                first.len(),
                first.len() + second.len(),
                first.len() + second.len() + third.len()
            );
            let doc = Document::open(Bytes::from(file.into_bytes()), &Limits::default());
            let whole = doc.expect("file").value(ObjId::new(1, 0)).expect("object");
            let whole = whole.expect("present");
            let step = whole.key(b"A").expect("/A").path().to_vec();
            (whole.parsed().clone(), step)
        };
        let (_, path) = at("<</A 1 /B 2 /Type /Catalog /Pages 2 0 R>>");
        let (parsed, other) = at("<</B 2 /A 1 /Type /Catalog /Pages 2 0 R>>");
        let Some(Target::Object(found)) = navigate(&parsed, &path) else {
            panic!("no value at the path");
        };
        assert_eq!(found, &Object::Int(1));
        assert_eq!(path, other);
    }
}
