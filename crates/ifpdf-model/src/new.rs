//! A new document without an original.
use ifpdf_cos::{Dict, Error, Limits, Name, Object, Put, Store, Version};

use crate::document::Document;

impl Document {
    /// An empty document: the tree root `<< /Type /Pages /Kids [] /Count 0 >>` (object 1), the
    /// catalog `<< /Type /Catalog /Pages 1 0 R >>` (object 2), `/Root` in the trailer. The header
    /// version is `version`; there are no pages until the first insertion, and a document without
    /// pages cannot be saved ([`Document::save`]).
    pub fn new(version: Version, limits: &Limits) -> Result<Document, Error> {
        let mut store = Store::new(version, limits);
        let root = store.add(Put::Object(Object::Dict(Dict::from_pairs(vec![
            (Name::new("Type"), Object::Name(Name::new("Pages"))),
            (Name::new("Kids"), Object::Array(Vec::new())),
            (Name::new("Count"), Object::Int(0)),
        ])?)))?;
        let catalog = store.add(Put::Object(Object::Dict(Dict::from_pairs(vec![
            (Name::new("Type"), Object::Name(Name::new("Catalog"))),
            (Name::new("Pages"), Object::Ref(root)),
        ])?)))?;
        store.set_trailer(Name::new("Root"), Some(Object::Ref(catalog)))?;
        Document::from_store(store, limits)
    }
}
