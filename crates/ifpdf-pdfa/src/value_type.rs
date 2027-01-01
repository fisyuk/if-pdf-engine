//! The XMP value type record (T17, T39): one parse function for the types from the XMP text,
//! `pdfaProperty:valueType` and `pdfaField:valueType`.
//!
//! The grammar: words without regard to ASCII case, exactly one space between words;
//! recursively:
//! - the name of a text type of the edition (`data/xmp-types-*.tsv`, including those of several
//!   words: `Lang Alt`, `OECF/SFR`);
//! - a `pdfaType:type` of the same schema (an own type; the name — as written);
//! - `alt|bag|seq <record>`; bare `Alt`, `Bag`, `Seq` — an array without an element type (TN 0009,
//!   4.5);
//! - `[open|closed] Choice of <record>` — as `<record>`; `Choice`, `open Choice`, `closed Choice` —
//!   as `Text`.
//!
//! A record of more than 64 words is not parsed.
//!
//! Names of the kind `undefined` (T17) — only in an XMP text record: `String`, `Choice Text`,
//! `Closed Choice Text` — `Text`; `Seq of points (Integer, Integer)` — a `seq` of simple values
//! (the point record is not checked). In an extension description such a name is not defined (-8,
//! -17).
use crate::predefined::{Edition, Listed, XmpType};

/// The most words of a record: each word can be a level of the parse, with a copy of the words
/// after it.
const MAX_WORDS: usize = 64;

/// The array kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Array {
    Alt,
    Bag,
    Seq,
}

/// A parsed type record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Type {
    /// A simple text type — a name from the list (`Text`, `Integer`, `Date`, …).
    Simple(&'static str),
    /// `Lang Alt`.
    LangAlt,
    /// An array of a kind with an element type or without one.
    Array(Array, Option<Box<Type>>),
    /// A structure type of the text of the edition.
    Structure(&'static XmpType),
    /// An own type: a `pdfaType:type` of the same schema.
    Custom(String),
    /// The record is not parsed or the type is not defined.
    Unknown,
}

/// Where the record comes from: the XMP text (names of the kind `undefined` are fine) or an
/// extension description.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Origin {
    Text,
    Description,
}

/// The type of a name of the kind `undefined` in an XMP text record (T17); a new name is 'unknown'
/// (the module test catches this).
fn undefined(name: &str) -> Type {
    match name {
        "String" | "Choice Text" | "Closed Choice Text" => Type::Simple("Text"),
        "Seq of points (Integer, Integer)" => {
            Type::Array(Array::Seq, Some(Box::new(Type::Simple("Text"))))
        }
        _ => Type::Unknown,
    }
}

/// The parse of record `written` of a type of edition `edition`; `custom` — whether the same schema
/// has an own type with such a name.
pub(crate) fn parse(
    written: &str,
    edition: &Edition,
    origin: Origin,
    custom: &dyn Fn(&str) -> bool,
) -> Type {
    let words: Vec<&str> = written.split(' ').take(MAX_WORDS + 1).collect();
    if words.len() > MAX_WORDS || words.iter().any(|word| word.is_empty()) {
        return Type::Unknown;
    }
    words_of(&words, edition, origin, custom)
}

fn words_of(
    words: &[&str],
    edition: &Edition,
    origin: Origin,
    custom: &dyn Fn(&str) -> bool,
) -> Type {
    let whole = words.join(" ");
    if let Some(listed) = edition.xmp_type(&whole) {
        return match (listed.kind, origin) {
            (Listed::Simple, _) => Type::Simple(listed.name),
            (Listed::Array, _) => Type::LangAlt,
            (Listed::Structure, _) => Type::Structure(listed),
            (Listed::Undefined, Origin::Text) => undefined(listed.name),
            (Listed::Undefined, Origin::Description) => Type::Unknown,
        };
    }
    if custom(&whole) {
        return Type::Custom(whole);
    }
    // One joined copy alive at a time: the calls below join the words again.
    drop(whole);
    let Some((first, rest)) = words.split_first() else {
        return Type::Unknown;
    };
    let array = if first.eq_ignore_ascii_case("alt") {
        Some(Array::Alt)
    } else if first.eq_ignore_ascii_case("bag") {
        Some(Array::Bag)
    } else if first.eq_ignore_ascii_case("seq") {
        Some(Array::Seq)
    } else {
        None
    };
    if let Some(array) = array {
        if rest.is_empty() {
            return Type::Array(array, None);
        }
        return match words_of(rest, edition, origin, custom) {
            Type::Unknown => Type::Unknown,
            item => Type::Array(array, Some(Box::new(item))),
        };
    }
    let choice = if first.eq_ignore_ascii_case("open") || first.eq_ignore_ascii_case("closed") {
        match rest.split_first() {
            Some((word, tail)) if word.eq_ignore_ascii_case("choice") => Some(tail),
            _ => None,
        }
    } else if first.eq_ignore_ascii_case("choice") {
        Some(rest)
    } else {
        None
    };
    match choice {
        Some([]) => Type::Simple("Text"),
        Some([of, tail @ ..]) if of.eq_ignore_ascii_case("of") && !tail.is_empty() => {
            words_of(tail, edition, origin, custom)
        }
        _ => Type::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::*;
    use crate::predefined::{cmp_ignore_case, edition};

    /// The TSV rows of edition `year` (without the header), the columns by the header name.
    fn tsv(name: &str) -> Vec<std::collections::BTreeMap<String, String>> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/tasks/S1-60/data")
            .join(name);
        let text = std::fs::read_to_string(&path).expect("TSV of the list");
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().expect("header").split('\t').collect();
        lines
            .map(|line| {
                head.iter()
                    .zip(line.split('\t').chain(std::iter::repeat("")))
                    .map(|(key, value)| ((*key).to_owned(), value.to_owned()))
                    .collect()
            })
            .collect()
    }

    fn number(year: u16) -> u8 {
        if year == 2004 { 1 } else { 2 }
    }

    /// `xmp_lists.rs` matches the TSV row by row: the properties (URI, name, type), the types
    /// (name, kind, field URIs without synonyms), the fields (type, name, field type); the row
    /// counts are equal.
    #[test]
    fn lists_match_tsv() {
        if closed_absent("docs/tasks/S1-60/data") {
            return;
        }
        for year in [2004u16, 2005] {
            let ed = edition(number(year));
            assert_eq!(ed.year, year);
            let props = tsv(&format!("xmp-predefined-{year}.tsv"));
            assert_eq!(props.len(), ed.properties.len(), "properties {year}");
            for row in &props {
                let item = ed
                    .property(&row["namespace_uri"], &row["property"])
                    .unwrap_or_else(|| panic!("{year}: no {row:?}"));
                assert_eq!(item.written, row["value_type"], "{year}: {row:?}");
                assert_eq!(item.source, format!("XMP {year}, p. {}", row["page"]));
            }
            let types = tsv(&format!("xmp-types-{year}.tsv"));
            let (fields, kinds): (Vec<_>, Vec<_>) =
                types.iter().partition(|row| !row["field"].is_empty());
            assert_eq!(kinds.len(), ed.types.len(), "types {year}");
            assert_eq!(fields.len(), ed.fields.len(), "fields {year}");
            for row in kinds {
                let item = ed.xmp_type(&row["type"]).expect("type");
                assert_eq!(item.name, row["type"]);
                let kind = match row["kind"].as_str() {
                    "simple" => Listed::Simple,
                    "array" => Listed::Array,
                    "structure" => Listed::Structure,
                    _ => Listed::Undefined,
                };
                assert_eq!(item.kind, kind, "{year}: {row:?}");
                let uri = row["namespace_uri"].as_str();
                assert_eq!(item.uris.first().copied().unwrap_or(""), uri);
            }
            for row in fields {
                let found = ed.fields(&row["type"]);
                let item = found
                    .iter()
                    .find(|item| item.name == row["field"])
                    .unwrap_or_else(|| panic!("{year}: no field {row:?}"));
                assert_eq!(item.written, row["field_type"], "{year}: {row:?}");
            }
        }
    }

    /// The slices strictly increase by the search key.
    #[test]
    fn lists_are_sorted() {
        for number in [1, 2] {
            let ed = edition(number);
            assert!(
                ed.properties
                    .windows(2)
                    .all(|pair| (pair[0].uri, pair[0].name) < (pair[1].uri, pair[1].name))
            );
            assert!(ed.types.windows(2).all(|pair| {
                cmp_ignore_case(pair[0].name, pair[1].name) == std::cmp::Ordering::Less
            }));
            assert!(
                ed.fields
                    .windows(2)
                    .all(|pair| (pair[0].owner, pair[0].name) < (pair[1].owner, pair[1].name))
            );
        }
    }

    /// Each spelling of `value_type` and `field_type` of both TSV files is parsed as a text record
    /// without 'unknown'.
    #[test]
    fn every_listed_spelling_parses() {
        if closed_absent("docs/tasks/S1-60/data") {
            return;
        }
        let none = |_: &str| false;
        for year in [2004u16, 2005] {
            let ed = edition(number(year));
            let mut spellings = BTreeSet::new();
            for row in tsv(&format!("xmp-predefined-{year}.tsv")) {
                spellings.insert(row["value_type"].clone());
            }
            for row in tsv(&format!("xmp-types-{year}.tsv")) {
                if !row["field_type"].is_empty() {
                    spellings.insert(row["field_type"].clone());
                }
            }
            for written in spellings {
                let parsed = parse(&written, ed, Origin::Text, &none);
                assert_ne!(parsed, Type::Unknown, "{year}: «{written}»");
            }
        }
    }

    /// The recursion, the case, the spaces, bare arrays, `undefined` names and an own type (T39).
    #[test]
    fn grammar() {
        let none = |_: &str| false;
        let ed = edition(2);
        let text = Type::Simple("Text");
        let seq_int = Type::Array(Array::Seq, Some(Box::new(Type::Simple("Integer"))));
        let d = Origin::Description;
        assert_eq!(parse("Closed Choice of seq Integer", ed, d, &none), seq_int);
        assert_eq!(
            parse("bag open Choice", ed, d, &none),
            Type::Array(Array::Bag, Some(Box::new(text.clone())))
        );
        for same in ["bag Text", "Bag Text", "BAG text"] {
            assert_eq!(
                parse(same, ed, d, &none),
                Type::Array(Array::Bag, Some(Box::new(text.clone())))
            );
        }
        assert_eq!(parse("bag  Text", ed, d, &none), Type::Unknown);
        assert_eq!(parse(" Text", ed, d, &none), Type::Unknown);
        assert_eq!(parse("closed choice of text", ed, d, &none), text);
        assert_eq!(parse("Seq", ed, d, &none), Type::Array(Array::Seq, None));
        assert_eq!(parse("Choice of", ed, d, &none), Type::Unknown);
        assert_eq!(parse("String", ed, Origin::Text, &none), text);
        assert_eq!(parse("String", ed, d, &none), Type::Unknown);
        assert_eq!(parse("Lang Alt", ed, d, &none), Type::LangAlt);
        assert!(matches!(
            parse("Bag Font", ed, d, &none),
            Type::Array(Array::Bag, Some(inner)) if matches!(*inner, Type::Structure(t) if t.name == "Font")
        ));
        let mine = |name: &str| name == "Mine";
        assert_eq!(
            parse("seq Mine", ed, d, &mine),
            Type::Array(Array::Seq, Some(Box::new(Type::Custom("Mine".to_owned()))))
        );
        assert_eq!(parse("mine", ed, d, &mine), Type::Unknown);
        // The edition: `Colorant` is only in 2005, `Thumbnail` — in both.
        assert_eq!(parse("Colorant", edition(1), d, &none), Type::Unknown);
        assert!(matches!(
            parse("Colorant", ed, d, &none),
            Type::Structure(_)
        ));
        assert!(matches!(
            parse("Thumbnail", edition(1), d, &none),
            Type::Structure(_)
        ));
    }

    /// A record of very many words is 'unknown' without a level of the parse for each
    /// word: on a stack of 256 KiB.
    #[test]
    fn many_words_are_unknown() {
        let written = "seq ".repeat(100_000) + "Text";
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                let none = |_: &str| false;
                let parsed = parse(&written, edition(2), Origin::Description, &none);
                assert_eq!(parsed, Type::Unknown);
            })
            .expect("thread")
            .join()
            .expect("parsed");
    }

    /// Whether the closed directory `path` starts with is absent, as in the public tree; if
    /// so, prints the skip line.
    fn closed_absent(path: &str) -> bool {
        let dir: String = path.split_inclusive('/').take(2).collect();
        let absent = !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(dir)
            .is_dir();
        if absent {
            eprintln!("skipped: {path} is not in this tree");
        }
        absent
    }
}
