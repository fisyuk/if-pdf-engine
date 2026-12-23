//! The JSON schema of every public type with `JsonSchema` has no Cyrillic text: the
//! descriptions of the schema are the doc comments of the types and fields.

use schemars::JsonSchema;

/// Whether `text` has a character of the Cyrillic block U+0400–U+04FF.
fn cyrillic(text: &str) -> Option<usize> {
    text.char_indices()
        .find(|(_, c)| ('\u{400}'..='\u{4FF}').contains(c))
        .map(|(at, _)| at)
}

/// The schema of `T` as text; the assert message names the type and shows the place.
fn english<T: JsonSchema>(name: &str) {
    let text = schemars::schema_for!(T).as_value().to_string();
    if let Some(at) = cyrillic(&text) {
        let from = text[..at]
            .char_indices()
            .rev()
            .nth(40)
            .map_or(0, |(i, _)| i);
        let to = text[at..]
            .char_indices()
            .nth(40)
            .map_or(text.len(), |(i, _)| at + i);
        panic!(
            "the schema of `{name}` has Cyrillic text: …{}…",
            &text[from..to]
        );
    }
}

#[test]
fn schemas_are_english() {
    english::<ifpdf_conform::Strength>("Strength");
    english::<ifpdf_conform::Scope>("Scope");
    english::<ifpdf_conform::Carrier>("Carrier");
    english::<ifpdf_conform::Claim>("Claim");
    english::<ifpdf_conform::Verdict>("Verdict");
    english::<ifpdf_conform::Level>("Level");
    english::<ifpdf_conform::Cause>("Cause");
    english::<ifpdf_conform::Place>("Place");
    english::<ifpdf_conform::Finding>("Finding");
    english::<ifpdf_conform::Unchecked>("Unchecked");
    english::<ifpdf_conform::NotChecked>("NotChecked");
    english::<ifpdf_conform::Note>("Note");
    english::<ifpdf_conform::Report>("Report");
}
