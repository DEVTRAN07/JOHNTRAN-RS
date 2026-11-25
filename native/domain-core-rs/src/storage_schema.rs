//! Rust-owned JSON storage schema, serialization and atomic file replacement.
//! Node is only the compatibility boundary for legacy object references and optional toJSON values.

use napi_derive::napi;
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

pub(crate) fn storage_normalize_store_value(
    parsed: Value,
    table_names: &[String],
) -> napi::Result<Value> {
    let Some(input) = parsed.as_object() else {
        return Err(napi::Error::from_reason("Cấu trúc database JSON không hợp lệ"));
    };

    let mut output = Map::new();
    for name in table_names {
        let value = input.get(name).cloned().unwrap_or(Value::Null);
        if !value.is_null() && !value.is_object() {
            return Err(napi::Error::from_reason(format!(
                "Bảng {name} không phải object hợp lệ"
            )));
        }
        output.insert(name.clone(), if value.is_null() {
            Value::Object(Map::new())
        } else {
            value
        });
    }
    Ok(Value::Object(output))
}

#[napi]
pub fn storage_normalize_store_data(
    input_json: String,
    table_names: Vec<String>,
) -> napi::Result<String> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|_| napi::Error::from_reason("Cấu trúc database JSON không hợp lệ"))?;
    let output = storage_normalize_store_value(parsed, &table_names)?;
    serde_json::to_string(&output)
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}

#[napi]
pub fn storage_count_store_records(
    input_json: String,
    table_names: Vec<String>,
) -> napi::Result<u32> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(error.to_string()))?;
    let Some(data) = parsed.as_object() else { return Ok(0); };
    let count = table_names.iter()
        .filter_map(|name| data.get(name).and_then(Value::as_object))
        .map(Map::len)
        .sum::<usize>();
    Ok(count.min(u32::MAX as usize) as u32)
}

#[napi]
pub fn storage_serialize_store_pretty(data: Value) -> napi::Result<String> {
    serde_json::to_string_pretty(&data)
        .map_err(|error| napi::Error::from_reason(format!("serialize JSON store: {error}")))
}

#[napi]
pub fn storage_write_atomic(
    target_path: String,
    temporary_path: String,
    contents: String,
) -> napi::Result<bool> {
    let target = Path::new(&target_path);
    let temporary = Path::new(&temporary_path);
    let target_parent = target.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temporary_parent = temporary.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if target_parent != temporary_parent {
        return Err(napi::Error::from_reason(
            "JSON writer temporary file must be in the target directory"
        ));
    }

    fs::create_dir_all(target_parent)
        .map_err(|error| napi::Error::from_reason(format!("create JSON store directory: {error}")))?;

    if let Err(error) = fs::write(temporary, contents.as_bytes()) {
        let _ = fs::remove_file(temporary);
        return Err(napi::Error::from_reason(format!("write JSON store temporary file: {error}")));
    }

    if let Err(error) = fs::rename(temporary, target) {
        let _ = fs::remove_file(temporary);
        return Err(napi::Error::from_reason(format!("atomically replace JSON store: {error}")));
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn table_names() -> Vec<String> {
        ["Users", "Threads", "Metrics", "BotStats", "MediaCache"]
            .into_iter().map(String::from).collect()
    }

    #[test]
    fn normalization_preserves_legacy_records_and_initializes_missing_tables() {
        let input = r#"{"Users":{"u1":{"data":{"balance":10},"legacy":true}},"Threads":{"g1":{"data":{"bot_enabled":true}}},"Ignored":{"x":{}}}"#;
        let output = storage_normalize_store_data(input.to_string(), table_names()).unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["Users"]["u1"]["data"]["balance"], 10);
        assert_eq!(value["Users"]["u1"]["legacy"], true);
        assert_eq!(value["Threads"]["g1"]["data"]["bot_enabled"], true);
        assert_eq!(value["Metrics"], Value::Object(Map::new()));
        assert_eq!(value["BotStats"], Value::Object(Map::new()));
        assert_eq!(value["MediaCache"], Value::Object(Map::new()));
        assert!(value.get("Ignored").is_none());
    }

    #[test]
    fn invalid_roots_and_non_object_tables_are_rejected() {
        assert!(storage_normalize_store_data("[]".to_string(), vec!["Users".to_string()]).is_err());
        assert!(storage_normalize_store_data(r#"{"Users":[]}"#.to_string(), vec!["Users".to_string()]).is_err());
        assert!(storage_normalize_store_data(r#"{"Threads":"invalid"}"#.to_string(), vec!["Threads".to_string()]).is_err());
    }

    #[test]
    fn record_count_only_counts_requested_object_tables() {
        let count = storage_count_store_records(
            r#"{"Users":{"u1":{},"u2":{}},"Threads":{"g1":{}},"Ignored":{"x":{}},"Metrics":[]}"#.to_string(),
            vec!["Users".to_string(), "Threads".to_string(), "Metrics".to_string()]
        ).unwrap();
        assert_eq!(count, 3);
        assert_eq!(storage_count_store_records("[]".to_string(), vec!["Users".to_string()]).unwrap(), 0);
    }

    #[test]
    fn pretty_serializer_keeps_unicode_and_nested_shape() {
        let serialized = storage_serialize_store_pretty(serde_json::json!({
            "Users": { "u1": { "label": "Hà Tĩnh", "balance": 99 } },
            "Threads": {}
        })).unwrap();
        assert!(serialized.contains("Hà Tĩnh"));
        let decoded: Value = serde_json::from_str(&serialized).unwrap();
        assert_eq!(decoded["Users"]["u1"]["balance"], 99);
    }

    #[test]
    fn atomic_writer_replaces_target_from_a_sibling_temp_file() {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!("johntran-storage-schema-{}-{nonce}", std::process::id()));
        let target = directory.join("store.json");
        let temporary = directory.join("store.json.tmp");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&target, "old").unwrap();
        let result = storage_write_atomic(
            target.to_string_lossy().into_owned(),
            temporary.to_string_lossy().into_owned(),
            r#"{"Users":{"u1":{"balance":7}}}"#.to_string()
        ).unwrap();
        assert!(result);
        assert_eq!(fs::read_to_string(&target).unwrap(), r#"{"Users":{"u1":{"balance":7}}}"#);
        assert!(!temporary.exists());
        fs::remove_dir_all(&directory).unwrap();
    }
}
