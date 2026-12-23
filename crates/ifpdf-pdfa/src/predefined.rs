//! What is predefined for rows 44–45 (T17, T39): the properties that ISO 19005 itself predefines,
//! the structure types of the extension descriptions and access to the lists of the XMP
//! Specification 2004 (part 1) and 2005 (parts 2/3) — `xmp_lists.rs`, generated from tables. The
//! source — per row.
use std::cmp::Ordering;

use crate::claim::PDFAID;
use crate::xmp_lists::{
    FIELDS_2004, FIELDS_2005, PROPERTIES_2004, PROPERTIES_2005, TYPES_2004, TYPES_2005,
};

/// The description container (ISO 19005-2, 6.6.2.3.3, Table 2; part 1 — Cor.1, 6.7.8, Table 2).
pub(crate) const EXTENSION: &str = "http://www.aiim.org/pdfa/ns/extension/";
/// The container prefix: 'The required schema namespace prefix is pdfaExtension'.
pub(crate) const EXTENSION_PREFIX: &str = "pdfaExtension";
/// A container property.
pub(crate) const SCHEMAS: &str = "schemas";
/// The XMP Media Management namespace (ISO 19005-1 Cor.2, 6.7.2).
const MM: &str = "http://ns.adobe.com/xap/1.0/mm/";

/// A property predefined by ISO 19005: the namespace, the local name, the type by text and the
/// source.
#[derive(Debug)]
pub(crate) struct Defined {
    pub uri: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    #[allow(dead_code)] // The source of a data row — for the reader.
    pub source: &'static str,
}

const fn defined(
    uri: &'static str,
    name: &'static str,
    kind: &'static str,
    source: &'static str,
) -> Defined {
    Defined {
        uri,
        name,
        kind,
        source,
    }
}

/// Part 1: 'the extension schemas defined in this part' (Cor.2, 6.7.2) and `xmpMM:InstanceID`.
const PART1: &[Defined] = &[
    defined(
        PDFAID,
        "part",
        "Open Choice of Integer",
        "ISO 19005-1, 6.7.11, Table 7 (Cor.2 — Table 8)",
    ),
    defined(
        PDFAID,
        "amd",
        "Open Choice of Text",
        "ISO 19005-1, 6.7.11, Table 7 (Cor.2 — Table 8)",
    ),
    defined(
        PDFAID,
        "conformance",
        "Closed Choice of Text",
        "ISO 19005-1, 6.7.11, Table 7 (Cor.2 — Table 8)",
    ),
    defined(
        EXTENSION,
        SCHEMAS,
        "bag Schema",
        "ISO 19005-1 Cor.1, 6.7.8, Table 2 (Cor.2 — Table 3)",
    ),
    defined(MM, "InstanceID", "URI", "ISO 19005-1 Cor.2, 6.7.2, Table 1"),
];

/// Part 2: the schemas of its own part and of ISO 19005-1 (6.6.2.3.1: 'the XMP Specification, ISO
/// 19005-1 or this part of ISO 19005').
const PART2: &[Defined] = &[
    defined(
        PDFAID,
        "part",
        "Open Choice of Integer",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "amd",
        "Open Choice of Text",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "corr",
        "Open Choice of Text",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "conformance",
        "Closed Choice of Text",
        "ISO 19005-2, 6.6.4, Table 8",
    ),
    defined(
        EXTENSION,
        SCHEMAS,
        "Bag Schema",
        "ISO 19005-2, 6.6.2.3.3, Table 2",
    ),
    defined(
        MM,
        "InstanceID",
        "URI",
        "ISO 19005-1 Cor.2, 6.7.2, Table 1 (via ISO 19005-2, 6.6.2.3.1)",
    ),
];

/// Part 3: the same by the text of ISO 19005-3 (the part introduces no schemas of its own besides
/// these).
const PART3: &[Defined] = &[
    defined(
        PDFAID,
        "part",
        "Open Choice of Integer",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "amd",
        "Open Choice of Text",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "corr",
        "Open Choice of Text",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        PDFAID,
        "conformance",
        "Closed Choice of Text",
        "ISO 19005-3, 6.6.4, Table 8",
    ),
    defined(
        EXTENSION,
        SCHEMAS,
        "Bag Schema",
        "ISO 19005-3, 6.6.2.3.3, Table 2",
    ),
    defined(
        MM,
        "InstanceID",
        "URI",
        "ISO 19005-1 Cor.2, 6.7.2, Table 1 (via ISO 19005-3, 6.6.2.3.1)",
    ),
];

/// The properties predefined by ISO 19005 for part `number`.
pub(crate) fn predefined(number: u8) -> &'static [Defined] {
    match number {
        1 => PART1,
        2 => PART2,
        _ => PART3,
    }
}

/// The kind of an XMP text type (`data/xmp-types-*.tsv`, column `kind`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Listed {
    /// A simple type (`Text`, `Integer`, `Date`, …).
    Simple,
    /// `Lang Alt`.
    Array,
    /// A structure type with fields.
    Structure,
    /// The name is used in the text but not defined (T17): `String`, `Choice Text`, …
    Undefined,
}

/// An XMP text property: the namespace, the local name, the type verbatim, the source.
#[derive(Debug)]
pub(crate) struct XmpProperty {
    pub uri: &'static str,
    pub name: &'static str,
    pub written: &'static str,
    #[allow(dead_code)] // The source of a data row — for the reader.
    pub source: &'static str,
}

pub(crate) const fn xmp_property(
    uri: &'static str,
    name: &'static str,
    written: &'static str,
    source: &'static str,
) -> XmpProperty {
    XmpProperty {
        uri,
        name,
        written,
        source,
    }
}

/// An XMP text type: the name, the kind, the field URIs (for a structure; synonyms — by T17), the
/// source.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct XmpType {
    pub name: &'static str,
    pub kind: Listed,
    pub uris: &'static [&'static str],
    pub source: &'static str,
}

pub(crate) const fn xmp_type(
    name: &'static str,
    kind: Listed,
    uris: &'static [&'static str],
    source: &'static str,
) -> XmpType {
    XmpType {
        name,
        kind,
        uris,
        source,
    }
}

/// A field of an XMP text structure type: the type, the field name, the field type verbatim, the
/// source.
#[derive(Debug)]
pub(crate) struct XmpField {
    pub owner: &'static str,
    pub name: &'static str,
    pub written: &'static str,
    #[allow(dead_code)] // The source of a data row — for the reader.
    pub source: &'static str,
}

pub(crate) const fn xmp_field(
    owner: &'static str,
    name: &'static str,
    written: &'static str,
    source: &'static str,
) -> XmpField {
    XmpField {
        owner,
        name,
        written,
        source,
    }
}

/// The lists of one edition of the XMP text.
#[derive(Debug)]
pub(crate) struct Edition {
    #[allow(dead_code)] // The edition year — for the reader and for debugging.
    pub year: u16,
    pub properties: &'static [XmpProperty],
    pub types: &'static [XmpType],
    pub fields: &'static [XmpField],
}

const EDITION_2004: Edition = Edition {
    year: 2004,
    properties: PROPERTIES_2004,
    types: TYPES_2004,
    fields: FIELDS_2004,
};

const EDITION_2005: Edition = Edition {
    year: 2005,
    properties: PROPERTIES_2005,
    types: TYPES_2005,
    fields: FIELDS_2005,
};

/// The edition of the XMP text of part `number`: part 1 — 2004 (ISO 19005-1, clause 2), parts 2/3 —
/// 2005 (ISO 19005-3, clause 2; T17).
pub(crate) fn edition(number: u8) -> &'static Edition {
    if number == 1 {
        &EDITION_2004
    } else {
        &EDITION_2005
    }
}

/// The comparison of names without regard to ASCII case — the order of the type slices.
pub(crate) fn cmp_ignore_case(left: &str, right: &str) -> Ordering {
    left.bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(right.bytes().map(|byte| byte.to_ascii_lowercase()))
}

impl Edition {
    /// A text property (URI, name).
    pub(crate) fn property(&self, uri: &str, name: &str) -> Option<&'static XmpProperty> {
        let properties = self.properties;
        properties
            .binary_search_by(|item| (item.uri, item.name).cmp(&(uri, name)))
            .ok()
            .and_then(|at| properties.get(at))
    }

    /// A text type by name without regard to ASCII case.
    pub(crate) fn xmp_type(&self, name: &str) -> Option<&'static XmpType> {
        let types = self.types;
        types
            .binary_search_by(|item| cmp_ignore_case(item.name, name))
            .ok()
            .and_then(|at| types.get(at))
    }

    /// The fields of structure type `owner` (the name — as in the list).
    pub(crate) fn fields(&self, owner: &str) -> &'static [XmpField] {
        let fields = self.fields;
        let start = fields.partition_point(|item| item.owner < owner);
        let end = fields.partition_point(|item| item.owner <= owner);
        fields.get(start..end).unwrap_or_default()
    }
}

/// The type record of a predefined property of part `number`: ISO 19005 (`predefined`) or the XMP
/// text of the edition of the part (T17). Not predefined — `None`.
pub(crate) fn predefined_type(number: u8, uri: &str, name: &str) -> Option<&'static str> {
    predefined(number)
        .iter()
        .find(|item| item.uri == uri && item.name == name)
        .map(|item| item.kind)
        .or_else(|| edition(number).property(uri, name).map(|item| item.written))
}

/// The structure of an extension description.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Struct {
    Schema,
    Property,
    ValueType,
    Field,
}

/// The kind of a field value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// `Text`, `Open Choice of Text` — a simple value.
    Text,
    /// `URI` — a simple value.
    Uri,
    /// `Closed Choice of Text` of the field `pdfaProperty:category`: `internal` or `external` (ISO
    /// 19005-2, Table 4: 'Property category: internal or external').
    Category,
    /// `Seq <structure>` — an `rdf:Seq` of structures.
    Seq(Struct),
}

/// A structure field: the local name, the kind, the type by the text of ISO 19005-2 and the profile
/// check number in 6.6.2.3.3 (part 1 — the number is one more in 6.7.8).
#[derive(Debug)]
pub(crate) struct FieldDef {
    pub name: &'static str,
    pub kind: Kind,
    pub written: &'static str,
    pub check: u8,
}

const fn field(name: &'static str, kind: Kind, written: &'static str, check: u8) -> FieldDef {
    FieldDef {
        name,
        kind,
        written,
        check,
    }
}

/// A description structure type: the field namespace, the required prefix, the fields, the source.
#[derive(Debug)]
pub(crate) struct StructDef {
    pub uri: &'static str,
    pub prefix: &'static str,
    pub fields: &'static [FieldDef],
    #[allow(dead_code)] // The source of a data row — for the reader.
    pub source: &'static str,
}

const SCHEMA: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/schema#",
    prefix: "pdfaSchema",
    fields: &[
        field("schema", Kind::Text, "Text", 2),
        field("namespaceURI", Kind::Uri, "URI", 3),
        field("prefix", Kind::Text, "Text", 4),
        field("property", Kind::Seq(Struct::Property), "Seq Property", 5),
        field(
            "valueType",
            Kind::Seq(Struct::ValueType),
            "Seq ValueType",
            6,
        ),
    ],
    source: "ISO 19005-2, Table 3; ISO 19005-1 Cor.1, 6.7.8, Table 3 (Cor.2 — Table 4)",
};

const PROPERTY: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/property#",
    prefix: "pdfaProperty",
    fields: &[
        field("name", Kind::Text, "Text", 7),
        field("valueType", Kind::Text, "Open Choice of Text", 8),
        field("category", Kind::Category, "Closed Choice of Text", 9),
        field("description", Kind::Text, "Text", 10),
    ],
    source: "ISO 19005-2, Table 4; ISO 19005-1 Cor.1, 6.7.8, Table 4 (Cor.2 — Table 5)",
};

const VALUE_TYPE: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/type#",
    prefix: "pdfaType",
    fields: &[
        field("type", Kind::Text, "Text", 11),
        field("namespaceURI", Kind::Uri, "URI", 12),
        field("prefix", Kind::Text, "Text", 13),
        field("description", Kind::Text, "Text", 14),
        field("field", Kind::Seq(Struct::Field), "Seq Field", 15),
    ],
    source: "ISO 19005-2, Table 5; ISO 19005-1 Cor.1, 6.7.8, Table 5 (Cor.2 — Table 6)",
};

const FIELD: StructDef = StructDef {
    uri: "http://www.aiim.org/pdfa/ns/field#",
    prefix: "pdfaField",
    fields: &[
        field("name", Kind::Text, "Text", 16),
        field("valueType", Kind::Text, "Open Choice of Text", 17),
        field("description", Kind::Text, "Text", 18),
    ],
    source: "ISO 19005-2, Table 6; ISO 19005-1 Cor.1, 6.7.8, Table 6 (Cor.2 — Table 7)",
};

/// The structure type `which`.
pub(crate) fn structure(which: Struct) -> &'static StructDef {
    match which {
        Struct::Schema => &SCHEMA,
        Struct::Property => &PROPERTY,
        Struct::ValueType => &VALUE_TYPE,
        Struct::Field => &FIELD,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field check numbers are 2…18 without gaps and repeats (6.6.2.3.3-2…-18), each data row
    /// has a source.
    #[test]
    fn field_checks_cover_the_clause() {
        let mut checks: Vec<u8> = [
            Struct::Schema,
            Struct::Property,
            Struct::ValueType,
            Struct::Field,
        ]
        .iter()
        .flat_map(|which| structure(*which).fields.iter().map(|field| field.check))
        .collect();
        checks.sort_unstable();
        assert_eq!(checks, (2..=18).collect::<Vec<u8>>());
        for number in 1..=3 {
            assert!(
                predefined(number)
                    .iter()
                    .all(|item| !item.source.is_empty())
            );
        }
    }
}
