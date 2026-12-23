//! The `Data` schema with the settings of `pdfe-ops` (`schema_value`) and the check of data
//! against it.
use std::sync::OnceLock;

use schemars::generate::SchemaSettings;
use serde_json::Value;

/// The `Data` schema: draft 2020-12, `inline_subschemas`, `for_serialize`.
pub fn schema() -> &'static Value {
    static SCHEMA: OnceLock<Value> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let settings = SchemaSettings::draft2020_12()
            .with(|settings| settings.inline_subschemas = true)
            .for_serialize();
        settings
            .into_generator()
            .into_root_schema_for::<ifpdf_info::Data>()
            .to_value()
    })
}

/// Rules of `check_schema` of `pdfe-ops`: the root is `type: object`, no `$ref`, an object with
/// `properties` has `additionalProperties: false`.
pub fn rules(value: &Value) -> Result<(), String> {
    if value.get("type").and_then(Value::as_str) != Some("object") {
        return Err("the root is not type: object".into());
    }
    walk(value)
}

fn walk(value: &Value) -> Result<(), String> {
    match value {
        Value::Array(items) => items.iter().try_for_each(walk),
        Value::Object(map) => {
            if map.contains_key("$ref") {
                return Err("$ref".into());
            }
            if map.contains_key("properties")
                && map.get("additionalProperties") != Some(&Value::Bool(false))
            {
                return Err(format!("no additionalProperties: false: {value}"));
            }
            map.values().try_for_each(walk)
        }
        _ => Ok(()),
    }
}

fn type_ok(name: &str, data: &Value) -> bool {
    match name {
        "object" => data.is_object(),
        "array" => data.is_array(),
        "string" => data.is_string(),
        "boolean" => data.is_boolean(),
        "null" => data.is_null(),
        "integer" => data.is_i64() || data.is_u64(),
        "number" => data.is_number(),
        _ => false,
    }
}

/// Data against the schema. Understands `type` (also as an array), `properties`, `required`,
/// `additionalProperties` (`false` or a schema), `items`, `prefixItems`, `minItems`, `maxItems`,
/// `minimum`, `maximum`, `anyOf`, `oneOf`, `const`, `enum`; skips the annotations `$schema`,
/// `title`, `description`, `format`. Anything else — a failure.
pub fn validate(schema: &Value, data: &Value, path: &str) -> Result<(), String> {
    let Value::Object(map) = schema else {
        return match schema {
            Value::Bool(true) => Ok(()),
            _ => Err(format!("{path}: the schema is not an object")),
        };
    };
    for (key, rule) in map {
        match key.as_str() {
            "$schema" | "title" | "description" | "format" => {}
            "type" => {
                let ok = match rule {
                    Value::String(name) => type_ok(name, data),
                    Value::Array(names) => names
                        .iter()
                        .any(|name| name.as_str().is_some_and(|name| type_ok(name, data))),
                    _ => false,
                };
                if !ok {
                    return Err(format!("{path}: type {rule} of {data}"));
                }
            }
            "properties" => {
                if let (Value::Object(properties), Value::Object(object)) = (rule, data) {
                    for (name, sub) in properties {
                        if let Some(found) = object.get(name) {
                            validate(sub, found, &format!("{path}.{name}"))?;
                        }
                    }
                }
            }
            "required" => {
                if let (Value::Array(names), Value::Object(object)) = (rule, data) {
                    for name in names.iter().filter_map(Value::as_str) {
                        if !object.contains_key(name) {
                            return Err(format!("{path}: нет {name}"));
                        }
                    }
                }
            }
            "additionalProperties" => {
                if let Value::Object(object) = data {
                    let known = map.get("properties").and_then(Value::as_object);
                    for (name, found) in object {
                        if known.is_some_and(|known| known.contains_key(name)) {
                            continue;
                        }
                        match rule {
                            Value::Bool(false) => {
                                return Err(format!("{path}: extra field {name}"));
                            }
                            other => validate(other, found, &format!("{path}.{name}"))?,
                        }
                    }
                }
            }
            "items" => {
                if let Value::Array(items) = data {
                    let skip = map
                        .get("prefixItems")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    for (index, item) in items.iter().enumerate().skip(skip) {
                        validate(rule, item, &format!("{path}[{index}]"))?;
                    }
                }
            }
            "prefixItems" => {
                if let (Value::Array(rules), Value::Array(items)) = (rule, data) {
                    for (index, (sub, item)) in rules.iter().zip(items).enumerate() {
                        validate(sub, item, &format!("{path}[{index}]"))?;
                    }
                }
            }
            "minItems" | "maxItems" => {
                if let Value::Array(items) = data {
                    let bound = rule.as_u64().ok_or(format!("{path}: {key}"))? as usize;
                    let ok = if key == "minItems" {
                        items.len() >= bound
                    } else {
                        items.len() <= bound
                    };
                    if !ok {
                        return Err(format!("{path}: {key} {bound}, length {}", items.len()));
                    }
                }
            }
            "minimum" | "maximum" => {
                if let Some(number) = data.as_f64() {
                    let bound = rule.as_f64().ok_or(format!("{path}: {key}"))?;
                    let ok = if key == "minimum" {
                        number >= bound
                    } else {
                        number <= bound
                    };
                    if !ok {
                        return Err(format!("{path}: {key} {bound}, value {number}"));
                    }
                }
            }
            "anyOf" | "oneOf" => {
                let options = rule.as_array().ok_or(format!("{path}: {key}"))?;
                let passed = options
                    .iter()
                    .filter(|sub| validate(sub, data, path).is_ok())
                    .count();
                let ok = if key == "anyOf" {
                    passed > 0
                } else {
                    passed == 1
                };
                if !ok {
                    return Err(format!("{path}: {key} — {passed} matched for {data}"));
                }
            }
            "const" => {
                if rule != data {
                    return Err(format!("{path}: const {rule}, value {data}"));
                }
            }
            "enum" => {
                if !rule.as_array().is_some_and(|values| values.contains(data)) {
                    return Err(format!("{path}: enum {rule}, value {data}"));
                }
            }
            other => return Err(format!("{path}: unknown keyword {other}")),
        }
    }
    Ok(())
}

/// The data pass the schema and the invariants `page_count`, `unread`.
pub fn check(data: &ifpdf_info::Data) {
    super::invariants(data);
    let value = serde_json::to_value(data).expect("data into JSON");
    if let Err(problem) = validate(schema(), &value, "data") {
        panic!("data does not pass the schema: {problem}");
    }
}
