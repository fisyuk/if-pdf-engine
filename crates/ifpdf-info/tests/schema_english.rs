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
    english::<ifpdf_info::Data>("Data");
    english::<ifpdf_info::ValueKind>("ValueKind");
    english::<ifpdf_info::MetadataData>("MetadataData");
    english::<ifpdf_info::FileData>("FileData");
    english::<ifpdf_info::IntentData>("IntentData");
    english::<ifpdf_info::ProfileData>("ProfileData");
    english::<ifpdf_info::State>("State");
    english::<ifpdf_info::LayerData>("LayerData");
    english::<ifpdf_info::LayerConfig>("LayerConfig");
    english::<ifpdf_info::AlternateConfig>("AlternateConfig");
    english::<ifpdf_info::AlternateLayer>("AlternateLayer");
    english::<ifpdf_info::OrderEntry>("OrderEntry");
    english::<ifpdf_info::RefusalData>("RefusalData");
    english::<ifpdf_info::BoxName>("BoxName");
    english::<ifpdf_info::Boxes>("Boxes");
    english::<ifpdf_info::DeclaredBoxes>("DeclaredBoxes");
    english::<ifpdf_info::AnnotationCount>("AnnotationCount");
    english::<ifpdf_info::PageError>("PageError");
    english::<ifpdf_info::PageData>("PageData");
    english::<ifpdf_info::InkKind>("InkKind");
    english::<ifpdf_info::InkData>("InkData");
    english::<ifpdf_info::DefSource>("DefSource");
    english::<ifpdf_info::InkDefData>("InkDefData");
    english::<ifpdf_info::Context>("Context");
    english::<ifpdf_info::ColorSpaceData>("ColorSpaceData");
    english::<ifpdf_info::FontData>("FontData");
    english::<ifpdf_info::Role>("Role");
    english::<ifpdf_info::SpaceData>("SpaceData");
    english::<ifpdf_info::ImageData>("ImageData");
}
