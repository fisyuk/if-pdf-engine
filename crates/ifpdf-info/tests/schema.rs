//! A4 of brief S1-9: the golden `data` of the synthetic file byte for byte, two runs are equal; the
//! `Data` schema by the rules of `check_schema` of `pdfe-ops`; the pair `(SCHEMA, sha256 of the
//! schema without "description")`. Rebuild the golden: `PDFE_INFO_BLESS=1`.
mod common;

use common::schema::{rules, schema, validate};
use common::*;
use ifpdf_info::SCHEMA;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn pretty(bytes: &[u8]) -> String {
    let data = data(bytes);
    let mut text = serde_json::to_string_pretty(&data).expect("JSON");
    text.push('\n');
    text
}

#[test]
fn golden_data() {
    let bytes = rich();
    let first = pretty(&bytes);
    assert_eq!(first, pretty(&bytes), "two runs are equal");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/rich.json");
    if std::env::var_os("PDFE_INFO_BLESS").is_some() {
        std::fs::write(path, &first).expect("the golden is written");
    }
    let golden = std::fs::read_to_string(path).expect("the golden exists");
    assert_eq!(first, golden, "golden {path}");
}

#[test]
fn schema_follows_ops_rules() {
    rules(schema()).expect("the rules of check_schema");
}

#[test]
fn validator_rejects() {
    let data = serde_json::to_value(data(&rich())).expect("JSON");
    validate(schema(), &data, "data").expect("the golden passes");
    let mut extra = data.clone();
    extra
        .as_object_mut()
        .expect("object")
        .insert("lost".into(), Value::Bool(true));
    assert!(validate(schema(), &extra, "data").is_err());
    let mut wrong = data.clone();
    wrong["pages"][0]["size"] = serde_json::json!([1.0, null]);
    assert!(validate(schema(), &wrong, "data").is_err());
    let mut kind = data;
    kind["inks"][0]["kind"] = Value::String("plate".into());
    assert!(validate(schema(), &kind, "data").is_err());
    let unknown = serde_json::json!({"type": "object", "patternProperties": {}});
    assert!(validate(&unknown, &serde_json::json!({}), "x").is_err());
}

fn strip(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("description");
            map.values_mut().for_each(strip);
        }
        Value::Array(items) => items.iter_mut().for_each(strip),
        _ => {}
    }
}

/// The schema grows with any edit: a new one — a new `SCHEMA` and a new pair here.
#[test]
fn schema_number_and_hash() {
    let mut value = schema().clone();
    strip(&mut value);
    let text = serde_json::to_string(&value).expect("JSON");
    let hash: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        (SCHEMA, hash.as_str()),
        (
            14,
            "04f5329cd08619725180152988bb8b8defee5c63a6916291edbb951a21b072ef"
        )
    );
}

/// `docs/guide/info-schema.json` is the published schema of `Data`: the pretty JSON of
/// `schema()` plus a newline. `PDFE_DOCS_BLESS=1` rewrites the file first.
#[test]
fn schema_file() {
    let mut text = serde_json::to_string_pretty(schema()).expect("JSON");
    text.push('\n');
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/guide/info-schema.json"
    );
    if std::env::var_os("PDFE_DOCS_BLESS").is_some_and(|v| v == "1") {
        std::fs::write(path, &text).expect("the schema file is written");
    }
    let file = std::fs::read_to_string(path).unwrap_or_default();
    let line = file
        .lines()
        .zip(text.lines())
        .position(|(a, b)| a != b)
        .unwrap_or(file.lines().count().min(text.lines().count()))
        + 1;
    assert!(
        file == text,
        "{path}: differs from the schema of `Data` at line {line}; rewrite it with \
         `PDFE_DOCS_BLESS=1 cargo test -p ifpdf-info --test schema schema_file`"
    );
}
