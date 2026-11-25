use napi::Result;
use napi_derive::napi;
use serde_json::{json, Map, Value};

#[napi(object)]
pub struct ParsedCommand {
    pub matched: bool,
    pub command: String,
    pub args: Vec<String>,
}

fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn parse_command_inner(message_text: &str, prefix: &str) -> ParsedCommand {
    if prefix.is_empty() {
        return ParsedCommand { matched: false, command: String::new(), args: Vec::new() };
    }

    let Some(remainder) = message_text.strip_prefix(prefix) else {
        return ParsedCommand { matched: false, command: String::new(), args: Vec::new() };
    };

    let remainder = remainder.trim_matches(is_js_whitespace);
    if remainder.is_empty() {
        return ParsedCommand { matched: true, command: String::new(), args: Vec::new() };
    }

    let mut tokens = remainder.split(is_js_whitespace).filter(|token| !token.is_empty());
    let command = tokens.next().unwrap_or_default().to_lowercase();
    let args = tokens.map(str::to_owned).collect();

    ParsedCommand { matched: true, command, args }
}

/// Keep parity with the legacy JavaScript split(/\s+/) command-token contract.
#[napi]
pub fn parse_command(message_text: String, prefix: String) -> Result<ParsedCommand> {
    Ok(parse_command_inner(&message_text, &prefix))
}


fn audit_js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().map(|number| number != 0.0).unwrap_or(true),
        Some(Value::String(value)) => !value.is_empty(),
        Some(_) => true,
    }
}

fn audit_path_value<'a>(root: &'a Value, key_path: &str) -> Option<&'a Value> {
    let mut current = root;
    for segment in key_path.split('.') {
        current = match current {
            Value::Object(values) => values.get(segment)?,
            Value::Array(values) => values.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn audit_is_missing(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(value)) => value.trim_matches(|character: char| {
            character.is_whitespace() || character == '\u{FEFF}'
        }).is_empty(),
        Some(Value::Array(values)) => values.is_empty(),
        Some(Value::Bool(false)) => true,
        _ => false,
    }
}

fn audit_command_status(name: Option<&Value>, plugin_config: Option<&Value>, config: &Value) -> Value {
    let requires = plugin_config
        .and_then(|value| value.get("requires"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut missing = Vec::new();
    let mut optional = Vec::new();

    for requirement in requires {
        let key = requirement.get("key");
        if !audit_js_truthy(key) {
            continue;
        }
        let Some(key_path) = key.and_then(Value::as_str) else {
            // Project configuration stores dotted requirement paths as strings.
            // Ignore malformed non-string keys rather than aborting the full report.
            continue;
        };
        if !audit_is_missing(audit_path_value(config, key_path)) {
            continue;
        }

        let label = requirement.get("label")
            .filter(|value| audit_js_truthy(Some(value)))
            .or(key)
            .cloned()
            .unwrap_or(Value::Null);

        if audit_js_truthy(requirement.get("optional")) {
            optional.push(label);
        } else {
            missing.push(label);
        }
    }

    let fallback_name = name.cloned().unwrap_or(Value::Null);
    let category = plugin_config.and_then(|value| value.get("category"))
        .filter(|value| audit_js_truthy(Some(value)))
        .cloned().unwrap_or_else(|| json!("Khác"));
    let description = plugin_config.and_then(|value| value.get("description"))
        .filter(|value| audit_js_truthy(Some(value)))
        .cloned().unwrap_or_else(|| json!(""));
    let role = plugin_config.and_then(|value| value.get("role"))
        .filter(|value| audit_js_truthy(Some(value)))
        .cloned().unwrap_or_else(|| json!(0));
    let usage = plugin_config.and_then(|value| value.get("usage"))
        .filter(|value| audit_js_truthy(Some(value)))
        .cloned().unwrap_or_else(|| fallback_name.clone());

    json!({
        "name": fallback_name,
        "category": category,
        "description": description,
        "role": role,
        "usage": usage,
        "ready": missing.is_empty(),
        "missing": missing,
        "optionalMissing": optional
    })
}

fn audit_build_statuses(config: &Value, commands: &[Value]) -> Vec<Value> {
    commands.iter().map(|command| {
        audit_command_status(
            command.get("name"),
            command.get("config"),
            config
        )
    }).collect()
}

fn audit_summarize(list: &[Value]) -> Value {
    let total = list.len();
    let mut ready = 0usize;
    let mut blocked_list = Vec::new();

    for command in list {
        if audit_js_truthy(command.get("ready")) {
            ready += 1;
            continue;
        }
        let mut blocked = Map::new();
        if let Some(name) = command.get("name") {
            blocked.insert("name".to_string(), name.clone());
        }
        if let Some(missing) = command.get("missing") {
            blocked.insert("missing".to_string(), missing.clone());
        }
        blocked_list.push(Value::Object(blocked));
    }

    json!({
        "total": total,
        "ready": ready,
        "blocked": total.saturating_sub(ready),
        "blockedList": blocked_list
    })
}

/// Batch configuration audit. One N-API crossing handles every loaded command,
/// keeping the JavaScript layer as a thin adapter and preserving its public shape.
#[napi]
pub fn command_audit_operation(operation: String, payload: String) -> Result<String> {
    let input: Value = serde_json::from_str(&payload)
        .map_err(|error| napi::Error::from_reason(format!("invalid command audit payload: {error}")))?;

    let output = match operation.as_str() {
        "command_status" => {
            audit_command_status(input.get("name"), input.get("pluginConfig"), input.get("config").unwrap_or(&Value::Null))
        }
        "build_statuses" => {
            let commands = input.get("commands").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            audit_build_statuses(input.get("config").unwrap_or(&Value::Null), commands).into()
        }
        "summarize" => {
            let list = input.as_array().map(Vec::as_slice).unwrap_or(&[]);
            audit_summarize(list)
        }
        _ => return Err(napi::Error::from_reason(format!("unsupported command audit operation: {operation}"))),
    };

    serde_json::to_string(&output)
        .map_err(|error| napi::Error::from_reason(format!("serialize command audit result: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_audit_matches_nested_required_and_optional_config_rules() {
        let config = json!({
            "services": {
                "media_downloader_url": " ",
                "disabled": false,
                "features": []
            }
        });
        let plugin = json!({
            "category": "Tiện ích",
            "description": "Kiểm tra cấu hình",
            "role": 1,
            "usage": "audit",
            "requires": [
                {"key":"services.media_downloader_url","label":"Endpoint"},
                {"key":"services.disabled","optional":true},
                {"key":"services.features","optional":true},
                {"key":"services.token","label":"Token"}
            ]
        });
        let status = audit_command_status(Some(&json!("audit")), Some(&plugin), &config);
        assert_eq!(status["ready"], false);
        assert_eq!(status["missing"], json!(["Endpoint", "Token"]));
        assert_eq!(status["optionalMissing"], json!(["services.disabled", "services.features"]));
        assert_eq!(status["category"], "Tiện ích");
        assert_eq!(status["usage"], "audit");
    }

    #[test]
    fn command_audit_preserves_javascript_truthiness_defaults() {
        let plugin = json!({
            "category": "",
            "description": "",
            "role": 0,
            "usage": "",
            "requires": []
        });
        let status = audit_command_status(Some(&json!("sample")), Some(&plugin), &Value::Null);
        assert_eq!(status["category"], "Khác");
        assert_eq!(status["description"], "");
        assert_eq!(status["role"], 0);
        assert_eq!(status["usage"], "sample");
        assert_eq!(status["ready"], true);
    }

    #[test]
    fn command_audit_summarizes_ready_and_blocked_commands() {
        let list = vec![
            json!({"name":"a","ready":true,"missing":[]}),
            json!({"name":"b","ready":false,"missing":["Token"]}),
            json!({"name":"c","ready":false,"missing":["Endpoint","Token"]})
        ];
        let summary = audit_summarize(&list);
        assert_eq!(summary["total"], 3);
        assert_eq!(summary["ready"], 1);
        assert_eq!(summary["blocked"], 2);
        assert_eq!(summary["blockedList"][0], json!({"name":"b","missing":["Token"]}));
    }

    #[test]
    fn parses_command_and_arguments_like_legacy_pipeline() {
        let parsed = parse_command_inner("/SCL   Sơn Tùng --format=aac", "/");
        assert!(parsed.matched);
        assert_eq!(parsed.command, "scl");
        assert_eq!(parsed.args, vec!["Sơn", "Tùng", "--format=aac"]);
    }

    #[test]
    fn supports_bom_and_unicode_whitespace() {
        let parsed = parse_command_inner("/\u{FEFF}MENU\u{00A0}xin chào", "/");
        assert!(parsed.matched);
        assert_eq!(parsed.command, "menu");
        assert_eq!(parsed.args, vec!["xin", "chào"]);
    }

    #[test]
    fn prefix_only_message_has_no_command() {
        let parsed = parse_command_inner("/ \t\n", "/");
        assert!(parsed.matched);
        assert!(parsed.command.is_empty());
        assert!(parsed.args.is_empty());
    }

    #[test]
    fn rejects_messages_without_a_nonempty_prefix() {
        assert!(!parse_command_inner("hello", "/").matched);
        assert!(!parse_command_inner("/menu", "").matched);
    }

    #[test]
    fn does_not_split_on_next_line_character_that_javascript_s_does_not_treat_as_whitespace() {
        let parsed = parse_command_inner("/menu arg\u{0085}tail", "/");
        assert_eq!(parsed.command, "menu");
        assert_eq!(parsed.args, vec!["arg\u{0085}tail"]);
    }

    #[test]
    fn lowercases_vietnamese_command_names() {
        let parsed = parse_command_inner("/ĐĂNG nhập", "/");
        assert_eq!(parsed.command, "đăng");
    }
}
