use napi_derive::napi;
use regex::Regex;
use serde_json::{Map, Value};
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

#[cfg(test)]
mod tests {
    use super::*;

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
