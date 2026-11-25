use napi_derive::napi;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

const REDACTED: &str = "***";
const SECRET_KEYS: [&str; 8] = ["key", "keys", "secret", "token", "password", "cookie", "imei", "credential"];

fn query_secret_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(
        r"(?i)([?&](?:st|e|sig|sign|token|key|apiKey|api_key|secret|password)=)[^&]*"
    ).expect("config query redaction regex is valid"))
}

fn bearer_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(
        r"(?i)(Bearer\s+)[A-Za-z0-9._-]+"
    ).expect("config bearer redaction regex is valid"))
}

fn redact_string(value: &str) -> String {
    let query_masked = query_secret_regex().replace_all(value, format!("$1{REDACTED}"));
    bearer_regex().replace_all(query_masked.as_ref(), format!("$1{REDACTED}")).into_owned()
}

fn redact_value(key: &str, value: &Value) -> Value {
    if SECRET_KEYS.iter().any(|word| key.to_lowercase().contains(word)) {
        return Value::String(REDACTED.to_string());
    }
    match value {
        Value::String(text) => Value::String(redact_string(text)),
        // Legacy behavior masks direct string array elements only.
        Value::Array(items) => Value::Array(items.iter().map(|item| {
            if item.is_string() { Value::String(REDACTED.to_string()) } else { item.clone() }
        }).collect()),
        Value::Object(object) => redact_object(object),
        _ => value.clone(),
    }
}

fn redact_object(input: &Map<String, Value>) -> Value {
    let mut output = Map::new();
    for (key, value) in input {
        output.insert(key.clone(), redact_value(key, value));
    }
    Value::Object(output)
}

#[napi(js_name = "configRedactJson")]
pub fn config_redact_json(input_json: String) -> napi::Result<String> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid config redaction JSON: {error}")))?;
    let redacted = match &parsed {
        Value::Object(object) => redact_object(object),
        _ => parsed,
    };
    serde_json::to_string(&redacted)
        .map_err(|error| napi::Error::from_reason(format!("serialize redacted config: {error}")))
}

fn is_js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().map(|number| number != 0.0).unwrap_or(false),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn is_finite_number(value: Option<&Value>) -> bool {
    value.and_then(Value::as_f64).map(f64::is_finite).unwrap_or(false)
}

fn validate_config_value(config: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if !matches!(config.get("prefix"), Some(Value::String(value)) if !value.is_empty()) {
        errors.push("prefix phải là chuỗi không rỗng".to_string());
    }
    if !matches!(config.get("admin_bot"), Some(Value::Array(_))) {
        errors.push("admin_bot phải là mảng".to_string());
    }
    let privacy = config.get("privacy");
    if is_js_truthy(privacy) &&
        !matches!(privacy.and_then(|value| value.get("allow_all_hosts")), Some(Value::Bool(_)))
    {
        errors.push("privacy.allow_all_hosts phải là boolean".to_string());
    }
    let music = config.get("music");
    if is_js_truthy(music) {
        let maximum = music.and_then(|value| value.get("max_results"));
        if !is_finite_number(maximum) ||
            maximum.and_then(Value::as_f64).unwrap_or(f64::NAN) < 1.0
        {
            errors.push("music.max_results phải là số >= 1".to_string());
        }
    }
    let panel = config.get("panel");
    if is_js_truthy(panel) {
        let enabled = panel.and_then(|value| value.get("enabled"));
        if is_js_truthy(enabled) && !is_finite_number(panel.and_then(|value| value.get("port"))) {
            errors.push("panel.port phải là số khi panel.enabled = true".to_string());
        }
        if let Some(panel_object) = panel.and_then(Value::as_object) {
            if panel_object.contains_key("allowed_origins") &&
                !matches!(panel_object.get("allowed_origins"), Some(Value::Array(_)))
            {
                errors.push("panel.allowed_origins phải là mảng origin".to_string());
            }
        }
    }
    errors
}

#[napi(js_name = "configValidateJson")]
pub fn config_validate_json(input_json: String) -> napi::Result<String> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid config validation JSON: {error}")))?;
    serde_json::to_string(&validate_config_value(&parsed))
        .map_err(|error| napi::Error::from_reason(format!("serialize config validation errors: {error}")))
}


// Keep the database driver's security-sensitive opt-ins in the Rust domain layer.
// Values are passed as an allow-listed object by the JS environment adapter.
fn js_env_string(input: &Value, key: &str) -> String {
    let Some(value) = input.get(key) else { return String::new(); };
    if !is_js_truthy(Some(value)) {
        return String::new();
    }
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(items) => items.iter().map(|item| match item {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            Value::Bool(value) => value.to_string(),
            Value::Number(value) => value.to_string(),
            Value::Array(_) => "[object Array]".to_string(),
            Value::Object(_) => "[object Object]".to_string(),
        }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
        Value::Null => String::new(),
    }
}

fn resolve_database_config_value(input: &Value) -> Result<Value, String> {
    let requested_driver = js_env_string(input, "JT_DB_DRIVER").trim().to_lowercase();
    if !requested_driver.is_empty() && requested_driver != "json" && requested_driver != "supabase" {
        return Err("JT_DB_DRIVER chỉ nhận json hoặc supabase.".to_string());
    }

    let url = js_env_string(input, "SUPABASE_URL").trim().to_string();
    let secret_key_present = input.get("SUPABASE_SECRET_KEY")
        .map(|value| is_js_truthy(Some(value)))
        .unwrap_or(false);
    let (service_key_source, key_name) = if secret_key_present {
        ("SUPABASE_SECRET_KEY", "SUPABASE_SECRET_KEY")
    } else {
        ("SUPABASE_SERVICE_KEY", "SUPABASE_SERVICE_KEY")
    };
    let service_key = js_env_string(input, service_key_source).trim().to_string();
    let disabled = js_env_string(input, "SUPABASE_DISABLE").trim().eq_ignore_ascii_case("true");

    let explicitly_json = requested_driver == "json";
    let explicitly_supabase = requested_driver == "supabase";
    let remote_database_enabled = js_env_string(input, "JT_ENABLE_REMOTE_DATABASE")
        .trim().eq_ignore_ascii_case("true");

    if disabled && explicitly_supabase {
        return Err("Cấu hình xung đột: JT_DB_DRIVER=supabase nhưng SUPABASE_DISABLE=true.".to_string());
    }

    // A copied/legacy .env file must never silently turn on remote database I/O.
    if !explicitly_supabase || !remote_database_enabled {
        return Ok(json!({
            "driver": "json",
            "url": "",
            "serviceKey": "",
            "forced": explicitly_json || disabled || explicitly_supabase
        }));
    }

    if url.is_empty() || service_key.is_empty() {
        return Err(
            "Thiếu cấu hình Supabase: cần SUPABASE_URL và SUPABASE_SECRET_KEY (hoặc SUPABASE_SERVICE_KEY cũ). Không dùng anon/publishable key cho bot."
                .to_string()
        );
    }

    Ok(json!({
        "driver": "supabase",
        "url": url,
        "serviceKey": service_key,
        "keyName": key_name,
        "forced": true
    }))
}

#[napi(js_name = "configResolveDatabaseConfig")]
pub fn config_resolve_database_config(input_json: String) -> napi::Result<String> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid database config JSON: {error}")))?;
    let response = match resolve_database_config_value(&parsed) {
        Ok(config) => json!({ "ok": true, "config": config }),
        Err(error) => json!({ "ok": false, "error": error }),
    };
    serde_json::to_string(&response)
        .map_err(|error| napi::Error::from_reason(format!("serialize database config result: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_driver_defaults_to_json_even_when_legacy_credentials_exist() {
        let input: Value = serde_json::from_str(r#"{
            "SUPABASE_URL":"https://unit-test.supabase.co",
            "SUPABASE_SERVICE_KEY":"legacy-secret"
        }"#).unwrap();
        let result = resolve_database_config_value(&input).unwrap();
        assert_eq!(result["driver"], "json");
        assert_eq!(result["url"], "");
        assert_eq!(result["serviceKey"], "");
        assert_eq!(result["forced"], false);
    }

    #[test]
    fn database_driver_requires_two_explicit_supabase_opt_ins() {
        let input: Value = serde_json::from_str(r#"{
            "JT_DB_DRIVER":"supabase",
            "SUPABASE_URL":"https://unit-test.supabase.co",
            "SUPABASE_SERVICE_KEY":"legacy-secret"
        }"#).unwrap();
        let result = resolve_database_config_value(&input).unwrap();
        assert_eq!(result["driver"], "json");
        assert_eq!(result["forced"], true);
    }

    #[test]
    fn database_driver_prefers_secret_key_after_both_opt_ins() {
        let input: Value = serde_json::from_str(r#"{
            "JT_DB_DRIVER":" SUPABASE ",
            "JT_ENABLE_REMOTE_DATABASE":" TRUE ",
            "SUPABASE_URL":" https://unit-test.supabase.co ",
            "SUPABASE_SECRET_KEY":" sb_secret_new ",
            "SUPABASE_SERVICE_KEY":"legacy-secret"
        }"#).unwrap();
        let result = resolve_database_config_value(&input).unwrap();
        assert_eq!(result["driver"], "supabase");
        assert_eq!(result["url"], "https://unit-test.supabase.co");
        assert_eq!(result["serviceKey"], "sb_secret_new");
        assert_eq!(result["keyName"], "SUPABASE_SECRET_KEY");
        assert_eq!(result["forced"], true);
    }

    #[test]
    fn database_driver_rejects_conflicts_unknown_drivers_and_missing_credentials() {
        let conflict: Value = serde_json::from_str(r#"{
            "JT_DB_DRIVER":"supabase","SUPABASE_DISABLE":"true"
        }"#).unwrap();
        assert!(resolve_database_config_value(&conflict).unwrap_err().contains("xung đột"));

        let unknown: Value = serde_json::from_str(r#"{"JT_DB_DRIVER":"postgres"}"#).unwrap();
        assert!(resolve_database_config_value(&unknown).unwrap_err().contains("chỉ nhận json hoặc supabase"));

        let missing: Value = serde_json::from_str(r#"{
            "JT_DB_DRIVER":"supabase","JT_ENABLE_REMOTE_DATABASE":"true",
            "SUPABASE_URL":"https://unit-test.supabase.co"
        }"#).unwrap();
        assert!(resolve_database_config_value(&missing).unwrap_err().contains("SUPABASE_SERVICE_KEY"));
    }

    #[test]
    fn redaction_masks_secret_keys_query_values_bearer_and_array_strings() {
        let input: Value = serde_json::from_str(r#"{
            "api_key":"should-hide",
            "normal":"https://host.test/x?token=abc&keep=yes",
            "authorization":"Bearer abc.DEF-123",
            "nested":{"cookieValue":"secret","visible":"ok"},
            "items":["visible",{"token":"nested-array-object-is-left-alone"}]
        }"#).unwrap();
        let output = redact_object(input.as_object().unwrap());
        assert_eq!(output["api_key"], REDACTED);
        assert_eq!(output["normal"], "https://host.test/x?token=***&keep=yes");
        assert_eq!(output["authorization"], "Bearer ***");
        assert_eq!(output["nested"]["cookieValue"], REDACTED);
        assert_eq!(output["nested"]["visible"], "ok");
        assert_eq!(output["items"][0], REDACTED);
        assert_eq!(output["items"][1]["token"], "nested-array-object-is-left-alone");
    }

    #[test]
    fn validation_returns_existing_errors_in_the_same_order() {
        let invalid: Value = serde_json::from_str(r#"{
            "prefix":"",
            "admin_bot":"not-an-array",
            "privacy":{},
            "music":{"max_results":0},
            "panel":{"enabled":true,"port":"3000","allowed_origins":null}
        }"#).unwrap();
        assert_eq!(validate_config_value(&invalid), vec![
            "prefix phải là chuỗi không rỗng",
            "admin_bot phải là mảng",
            "privacy.allow_all_hosts phải là boolean",
            "music.max_results phải là số >= 1",
            "panel.port phải là số khi panel.enabled = true",
            "panel.allowed_origins phải là mảng origin"
        ]);
    }

    #[test]
    fn validation_preserves_javascript_truthiness_for_null_sections() {
        let valid: Value = serde_json::from_str(r#"{
            "prefix":"/","admin_bot":[],
            "privacy":{"allow_all_hosts":false},
            "music":{"max_results":1},
            "panel":{"enabled":true,"port":3000,"allowed_origins":[]}
        }"#).unwrap();
        assert!(validate_config_value(&valid).is_empty());
        let null_sections: Value = serde_json::from_str(r#"{
            "prefix":"/","admin_bot":[],"panel":null,"privacy":null,"music":null
        }"#).unwrap();
        assert!(validate_config_value(&null_sections).is_empty());
    }
}
