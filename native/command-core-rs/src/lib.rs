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


fn command_js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().map(|number| number != 0.0).unwrap_or(true),
        Some(Value::String(value)) => !value.is_empty(),
        Some(_) => true,
    }
}

fn command_is_http_url(value: &str) -> bool {
    value.get(..7).map(|prefix| prefix.eq_ignore_ascii_case("http://")).unwrap_or(false)
        || value.get(..8).map(|prefix| prefix.eq_ignore_ascii_case("https://")).unwrap_or(false)
}

fn command_pick_url(value: &Value, keys: &[&str], depth: usize) -> Option<String> {
    if depth > 64 { return None; }
    let object = value.as_object()?;
    for key in keys {
        let Some(candidate) = object.get(*key) else { continue; };
        if let Some(text) = candidate.as_str() {
            if command_is_http_url(text) { return Some(text.to_string()); }
        } else if candidate.is_object() {
            if let Some(found) = command_pick_url(candidate, keys, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

fn command_js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        Value::String(value) => {
            let value = value.trim();
            if value.is_empty() { Some(0.0) } else { value.parse::<f64>().ok() }
        }
        Value::Array(values) if values.is_empty() => Some(0.0),
        Value::Array(values) if values.len() == 1 => {
            command_js_number(&Value::String(command_js_string(&values[0])))
        }
        _ => None,
    }
}

fn command_js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => values.iter().map(|value| {
            if value.is_null() { String::new() } else { command_js_string(value) }
        }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn command_pick_num(value: &Value, keys: &[&str]) -> Option<f64> {
    let object = value.as_object()?;
    for key in keys {
        let Some(candidate) = object.get(*key) else { continue; };
        if candidate.is_null() || candidate.as_str() == Some("") { continue; }
        return command_js_number(candidate);
    }
    None
}

fn command_merge_quote_payload(payload: &Value) -> Option<Value> {
    let quote = payload.get("quote")?;
    if !command_js_truthy(Some(quote)) { return None; }

    let mut merged = serde_json::Map::new();
    if let Some(attach) = quote.get("attach") {
        let parsed_attach = match attach {
            Value::String(raw) => serde_json::from_str::<Value>(raw).ok(),
            Value::Object(_) => Some(attach.clone()),
            _ => None,
        };
        if let Some(Value::Object(values)) = parsed_attach {
            merged.extend(values);
        }
    }
    if let Some(Value::Object(content)) = quote.get("content") {
        for (key, value) in content {
            merged.insert(key.clone(), value.clone());
        }
    }
    Some(Value::Object(merged))
}

fn media_reply_parse_inner(payload: &Value) -> Value {
    let Some(merged) = command_merge_quote_payload(payload) else {
        return Value::Null;
    };

    let video = command_pick_url(&merged, &["playUrl", "videoUrl", "videoUrlV2", "mp4Url", "src", "url", "href"], 0);
    let image = command_pick_url(&merged, &["photoUrl", "imageUrl", "normalUrl", "oriUrl", "hdUrl", "thumbUrl", "thumb", "url", "href"], 0);
    let file = command_pick_url(&merged, &["fileUrl", "normalUrl", "file", "href", "url"], 0);
    let thumb = command_pick_url(&merged, &["thumbUrl", "thumbnailUrl", "thumb", "previewUrl"], 0);

    let mut webp_url = None;
    if let Some(webp) = merged.get("webp") {
        match webp {
            Value::String(raw) if !raw.trim().is_empty() => {
                let trimmed = raw.trim();
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    let candidate = if let Some(text) = parsed.as_str() {
                        Some(text.to_string())
                    } else {
                        parsed.get("url").and_then(Value::as_str).map(str::to_string)
                    };
                    if let Some(candidate) = candidate.filter(|candidate| command_is_http_url(candidate)) {
                        webp_url = Some(candidate);
                    }
                } else if command_is_http_url(trimmed) {
                    webp_url = Some(trimmed.to_string());
                }
            }
            Value::Object(object) => {
                if let Some(candidate) = object.get("url").and_then(Value::as_str) {
                    if command_is_http_url(candidate) {
                        webp_url = Some(candidate.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let sticker_id = command_pick_num(&merged, &["stickerId", "id", "sId"]);
    let category_id = command_pick_num(&merged, &["cateId", "cate", "catId"]);
    let sticker_type = command_pick_num(&merged, &["stickerType", "stype", "type"]).unwrap_or(0.0);
    let has_sticker = sticker_id.is_some() && category_id.map(|value| value > 0.0).unwrap_or(false);

    let content = payload.get("quote").and_then(|quote| quote.get("content"));
    let quote = payload.get("quote");
    let text_value = quote.and_then(|value| value.get("msg"))
        .filter(|value| command_js_truthy(Some(value)))
        .or_else(|| content.and_then(|value| value.get("title")).filter(|value| command_js_truthy(Some(value))))
        .or_else(|| quote.and_then(|value| value.get("fromD")).filter(|value| command_js_truthy(Some(value))));
    let text_value = text_value.map(command_js_string).unwrap_or_default().trim().to_string();

    let ext = command_pick_url(&merged, &["ext", "fileExt", "extension"], 0);
    let gif_from_ext = ext.as_deref().map(|value| value.to_ascii_lowercase().contains("gif")).unwrap_or(false);
    let gif_from_media = [&video, &image, &file].iter().any(|value| {
        value.as_deref().map(|url| {
            let path = url.split('?').next().unwrap_or(url);
            path.to_ascii_lowercase().ends_with(".gif")
        }).unwrap_or(false)
    });

    let sticker = if has_sticker {
        json!({
            "id": sticker_id.unwrap_or(0.0),
            "cateId": category_id.unwrap_or(0.0),
            "type": sticker_type
        })
    } else {
        Value::Null
    };

    json!({
        "video": video,
        "image": image,
        "file": file,
        "thumb": thumb,
        "webpUrl": webp_url,
        "sticker": sticker,
        "isSticker": has_sticker,
        "isGif": gif_from_ext || gif_from_media,
        "text": text_value,
        "ext": ext
    })
}

fn getlink_command_plan(input: &Value) -> Value {
    let media = input.get("media");
    if !media.map(|value| !value.is_null()).unwrap_or(false) {
        return json!({
            "action": "error",
            "message": "❌ Hãy reply tin nhắn cần lấy link rồi gõ /getlink"
        });
    }

    let video = media.and_then(|value| value.get("video")).and_then(Value::as_str);
    let image = media.and_then(|value| value.get("image")).and_then(Value::as_str);
    let file = media.and_then(|value| value.get("file")).and_then(Value::as_str);
    let selected = video.or(image).or(file);
    let Some(url) = selected else {
        return json!({
            "action": "error",
            "message": "❌ Tin được reply không chứa file.\nHãy reply đúng tin ảnh/video/GIF/sticker rồi gõ lại lệnh."
        });
    };

    let kind = if video.is_some() { "🎬 Video" } else if image.is_some() { "🖼️ Ảnh" } else { "📎 File" };
    let note = if input.get("linkAlive").and_then(Value::as_bool).unwrap_or(false) { "✅ Link sống" } else { "" };
    json!({
        "action": "send",
        "url": url,
        "kind": kind,
        "message": format!("🔗 {kind}\n━━━━━━━━━━\n{url}\n━━━━━━━━━━\n{note}")
    })
}

fn id_command_plan(input: &Value) -> Value {
    let mode = input.get("mode").and_then(Value::as_str).unwrap_or("default");
    let thread_id = input.get("threadId").map(command_js_string).unwrap_or_default();
    match mode {
        "box" => {
            if input.get("isGroup").and_then(Value::as_bool) != Some(true) {
                return json!({"action":"error","message":"Lệnh này chỉ sử dụng trong nhóm."});
            }
            let name = input.get("groupName").and_then(Value::as_str)
                .filter(|value| !value.is_empty()).unwrap_or("Nhóm hiện tại");
            json!({"action":"text","message":format!("🆔 THÔNG TIN NHÓM\nTên: {name}\nID nhóm: {thread_id}")})
        }
        "mentions" => {
            let mut rows = Vec::new();
            if let Some(mentions) = input.get("mentions").and_then(Value::as_array) {
                for mention in mentions {
                    let uid = mention.get("uid").or_else(|| mention.get("userId"))
                        .filter(|value| command_js_truthy(Some(value)))
                        .map(command_js_string).unwrap_or_default();
                    if uid.is_empty() { continue; }
                    let name = ["displayName", "name", "dName"].iter()
                        .find_map(|key| mention.get(*key).filter(|value| command_js_truthy(Some(value))).map(command_js_string))
                        .unwrap_or_default();
                    rows.push(if name.is_empty() { format!("👤 {uid}") } else { format!("👤 {name} — {uid}") });
                }
            }
            if !rows.is_empty() {
                let mut lines = vec!["🆔 DANH SÁCH ID".to_string()];
                lines.extend(rows);
                return json!({"action":"text","message":lines.join("\n")});
            }
            json!({"action":"continue"})
        }
        "default" => {
            let args = input.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
            if args.is_empty() {
                let sender_id = input.get("senderId").and_then(Value::as_str).unwrap_or("");
                let name = input.get("senderName").and_then(Value::as_str).filter(|value| !value.is_empty()).unwrap_or("Người dùng");
                return json!({
                    "action":"text",
                    "message":format!("🆔 THÔNG TIN TÀI KHOẢN\nTên: {name}\nID: {}", if sender_id.is_empty() { "Không xác định" } else { sender_id })
                });
            }
            let phone = args.first().map(command_js_string).unwrap_or_default();
            json!({"action":"lookup_phone","phoneNumber":phone})
        }
        "phone_result" => {
            let phone = input.get("phoneNumber").and_then(Value::as_str).unwrap_or("");
            let user_id = input.get("userId").and_then(Value::as_str).unwrap_or("");
            if user_id.is_empty() {
                return json!({"action":"error","message":format!("Không tìm thấy người dùng với số điện thoại \"{phone}\".")});
            }
            json!({
                "action":"send_card",
                "userId":user_id,
                "phoneNumber":phone,
                "message":format!("Đã tìm thấy người dùng\nSĐT: {phone}\nID: {user_id}")
            })
        }
        _ => json!({"action":"error","message":"Không xác định được thao tác lệnh ID."})
    }
}


fn anti_toggle_command_plan(input: &Value) -> Value {
    let feature_name = input.get("featureName").and_then(Value::as_str).unwrap_or("anti");
    let feature = input.get("feature").unwrap_or(&Value::Null);
    let key = feature.get("key").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return json!({"action":"error","message":"Anti feature không hợp lệ"});
    }

    let thread_id = input.get("threadId").and_then(Value::as_str).unwrap_or("");
    if thread_id.is_empty() || input.get("isGroup").and_then(Value::as_bool) != Some(true) {
        return json!({"action":"send","message":"⚠️ Lệnh này chỉ sử dụng được trong nhóm Zalo."});
    }
    if input.get("isGroupAdmin").and_then(Value::as_bool) != Some(true) {
        return json!({"action":"send","message":"🚫 Chỉ trưởng nhóm hoặc phó nhóm (QTV BOX) mới được bật/tắt chế độ này."});
    }

    let mode = input.get("mode").and_then(Value::as_str).unwrap_or("");
    let prefix = input.get("prefix").and_then(Value::as_str).filter(|value| !value.is_empty()).unwrap_or("/");
    let label = feature.get("label").and_then(Value::as_str).unwrap_or("Anti");
    let card_label = feature.get("cardLabel").and_then(Value::as_str).unwrap_or(label);
    let detail = feature.get("detail").and_then(Value::as_str).unwrap_or("Thiết lập đã được lưu thành công cho nhóm.");
    let usage = feature.get("usage").and_then(Value::as_str).unwrap_or(feature_name);

    let keys: Vec<String> = feature.get("flags").and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .filter(|values: &Vec<String>| !values.is_empty())
        .unwrap_or_else(|| vec![key.to_string()]);
    let mut data = input.get("data").and_then(Value::as_object).cloned().unwrap_or_default();
    let enabled_before = keys.iter().all(|key| data.get(key).and_then(Value::as_bool) == Some(true));
    let bot_role = input.get("botRole").and_then(Value::as_str).unwrap_or("not_checked");
    let has_qtv = bot_role == "owner" || bot_role == "deputy";

    if mode.is_empty() {
        if enabled_before && bot_role == "not_checked" {
            return json!({"action":"requires_bot_role"});
        }
        let runtime_warning = if enabled_before && !has_qtv {
            format!(
                "\n⚠️ Cấu hình vẫn đang BẬT nhưng tài khoản bot hiện không có QTV (role={bot_role}). Anti đang tạm ngừng xử lý; hãy cấp bot làm phó nhóm rồi kiểm tra lại."
            )
        } else {
            String::new()
        };
        return json!({
            "action":"send",
            "message":format!(
                "👑 QTV BOX — {label}\nTrạng thái: {}\nCách dùng: {prefix}{usage}{runtime_warning}",
                if enabled_before { "ĐANG BẬT ✅" } else { "ĐANG TẮT ⛔" }
            )
        });
    }

    if mode != "on" && mode != "off" {
        return json!({"action":"send","message":format!("⚠️ Cách dùng: {prefix}{usage}")});
    }

    if mode == "on" && bot_role == "not_checked" {
        return json!({"action":"requires_bot_role"});
    }
    if mode == "on" && !has_qtv {
        return json!({
            "action":"send",
            "message":format!(
                "⛔ Không thể bật {card_label}: tài khoản bot chưa có quyền QTV trong nhóm. Hãy thêm bot làm phó nhóm (QTV), sau đó bật lại lệnh."
            )
        });
    }

    let ai_key_available = input.get("hasAiKey").and_then(Value::as_bool).unwrap_or(false);
    if (feature_name == "antinude" || feature_name == "antisex") && mode == "on" && !ai_key_available {
        return json!({
            "action":"send",
            "message":"⚠️ Chưa cấu hình OPENAI_API_KEY nên chưa thể bật AI quét ảnh.\nHãy thêm OPENAI_API_KEY vào Environment Variables rồi khởi động lại bot."
        });
    }

    let enabled = mode == "on";
    for key in &keys {
        data.insert(key.clone(), Value::Bool(enabled));
    }

    json!({
        "action":"save",
        "data":Value::Object(data),
        "notice":{
            "label":card_label,
            "enabled":enabled,
            "detail":detail
        }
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
        "media_reply_parse_quote" => media_reply_parse_inner(&input),
        "getlink_command_plan" => getlink_command_plan(&input),
        "id_command_plan" => id_command_plan(&input),
        "anti_toggle_command_plan" => anti_toggle_command_plan(&input),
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
    fn media_reply_parser_extracts_urls_and_webp_sticker_payload() {
        let url = "https://files.zdn.vn/stickers/direct.webp?token=abc";
        let payload = json!({
            "quote": {
                "attach": json!({"webp": url, "videoUrl": "https://cdn.example/video.mp4"}).to_string(),
                "content": {"title":"sticker reply"},
                "msg":"quoted sticker"
            }
        });
        let parsed = media_reply_parse_inner(&payload);
        assert_eq!(parsed["webpUrl"], url);
        assert_eq!(parsed["video"], "https://cdn.example/video.mp4");
        assert_eq!(parsed["text"], "quoted sticker");
        assert_eq!(parsed["isSticker"], false);
    }

    #[test]
    fn media_reply_parser_accepts_nested_webp_json_and_ignores_invalid_webp() {
        let url = "https://files.zdn.vn/stickers/object.webp";
        let payload = json!({
            "quote": {
                "attach": {
                    "webp": json!({"url":url}).to_string(),
                    "photoUrl": "https://cdn.example/photo.png"
                }
            }
        });
        let parsed = media_reply_parse_inner(&payload);
        assert_eq!(parsed["webpUrl"], url);
        assert_eq!(parsed["image"], "https://cdn.example/photo.png");

        let invalid = json!({
            "quote": {
                "attach": {"webp":"not-json-or-url","photoUrl":"https://cdn.example/fallback.png"}
            }
        });
        let parsed_invalid = media_reply_parse_inner(&invalid);
        assert!(parsed_invalid["webpUrl"].is_null());
        assert_eq!(parsed_invalid["image"], "https://cdn.example/fallback.png");
    }

    #[test]
    fn getlink_plan_prefers_video_then_image_then_file() {
        let plan = getlink_command_plan(&json!({
            "media": {
                "video":"https://cdn.example/video.mp4",
                "image":"https://cdn.example/photo.png",
                "file":"https://cdn.example/file.zip"
            },
            "linkAlive":true
        }));
        assert_eq!(plan["action"], "send");
        assert_eq!(plan["kind"], "🎬 Video");
        assert_eq!(plan["url"], "https://cdn.example/video.mp4");
        assert!(plan["message"].as_str().unwrap_or_default().contains("✅ Link sống"));
    }

    #[test]
    fn id_command_plan_handles_mentions_and_phone_lookup_results() {
        let mentions = id_command_plan(&json!({
            "mode":"mentions",
            "mentions":[
                {"uid":"u1","displayName":"Quang"},
                {"userId":"u2","name":"Lan"},
                {"name":"No UID"}
            ]
        }));
        assert_eq!(mentions["action"], "text");
        assert_eq!(mentions["message"], "🆔 DANH SÁCH ID\n👤 Quang — u1\n👤 Lan — u2");

        let phone = id_command_plan(&json!({
            "mode":"phone_result","phoneNumber":"0900000000","userId":"123456"
        }));
        assert_eq!(phone["action"], "send_card");
        assert_eq!(phone["userId"], "123456");
    }

    #[test]
    fn anti_toggle_planner_validates_admin_bot_role_and_ai_key() {
        let feature = json!({
            "key":"anti_link",
            "label":"chặn liên kết mạng",
            "cardLabel":"Anti-Link",
            "detail":"Chặn mọi URL.",
            "usage":"antilink [on/off]"
        });
        let base = json!({
            "featureName":"antilink",
            "feature":feature.clone(),
            "threadId":"g1",
            "isGroup":true,
            "isGroupAdmin":true,
            "mode":"on",
            "prefix":"/",
            "data":{"anti_link":false},
            "botRole":"owner"
        });
        let enabled = anti_toggle_command_plan(&base);
        assert_eq!(enabled["action"], "save");
        assert_eq!(enabled["data"]["anti_link"], true);
        assert_eq!(enabled["notice"]["label"], "Anti-Link");

        let denied = anti_toggle_command_plan(&json!({
            "featureName":"antilink",
            "feature":feature,
            "threadId":"g1","isGroup":true,"isGroupAdmin":true,
            "mode":"on","botRole":"member"
        }));
        assert_eq!(denied["action"], "send");
        assert!(denied["message"].as_str().unwrap_or_default().contains("chưa có quyền QTV"));

        let no_ai = anti_toggle_command_plan(&json!({
            "featureName":"antinude",
            "feature":{"key":"anti_nude","label":"AI","cardLabel":"Anti-Nude","usage":"antinude [on/off]"},
            "threadId":"g1","isGroup":true,"isGroupAdmin":true,
            "mode":"on","botRole":"owner","hasAiKey":false
        }));
        assert!(no_ai["message"].as_str().unwrap_or_default().contains("OPENAI_API_KEY"));
    }

    #[test]
    fn anti_toggle_planner_preserves_status_and_shared_feature_flags() {
        let status = anti_toggle_command_plan(&json!({
            "featureName":"antinude",
            "feature":{"key":"anti_nude","flags":["anti_nude","anti_sex"],"label":"AI","usage":"antinude [on/off]"},
            "threadId":"g1","isGroup":true,"isGroupAdmin":true,
            "mode":"","data":{"anti_nude":true,"anti_sex":true},"botRole":"member"
        }));
        assert_eq!(status["action"], "send");
        assert!(status["message"].as_str().unwrap_or_default().contains("ĐANG BẬT"));
        assert!(status["message"].as_str().unwrap_or_default().contains("tạm ngừng xử lý"));

        let requires_role = anti_toggle_command_plan(&json!({
            "featureName":"antilink",
            "feature":{"key":"anti_link","label":"Link"},
            "threadId":"g1","isGroup":true,"isGroupAdmin":true,
            "mode":"on","data":{"anti_link":false}
        }));
        assert_eq!(requires_role["action"], "requires_bot_role");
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
        "media_reply_parse_quote" => media_reply_parse_inner(&input),
        "getlink_command_plan" => getlink_command_plan(&input),
        "id_command_plan" => id_command_plan(&input),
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
    fn media_reply_parser_extracts_urls_and_webp_sticker_payload() {
        let url = "https://files.zdn.vn/stickers/direct.webp?token=abc";
        let payload = json!({
            "quote": {
                "attach": json!({"webp": url, "videoUrl": "https://cdn.example/video.mp4"}).to_string(),
                "content": {"title":"sticker reply"},
                "msg":"quoted sticker"
            }
        });
        let parsed = media_reply_parse_inner(&payload);
        assert_eq!(parsed["webpUrl"], url);
        assert_eq!(parsed["video"], "https://cdn.example/video.mp4");
        assert_eq!(parsed["text"], "quoted sticker");
        assert_eq!(parsed["isSticker"], false);
    }

    #[test]
    fn media_reply_parser_accepts_nested_webp_json_and_ignores_invalid_webp() {
        let url = "https://files.zdn.vn/stickers/object.webp";
        let payload = json!({
            "quote": {
                "attach": {
                    "webp": json!({"url":url}).to_string(),
                    "photoUrl": "https://cdn.example/photo.png"
                }
            }
        });
        let parsed = media_reply_parse_inner(&payload);
        assert_eq!(parsed["webpUrl"], url);
        assert_eq!(parsed["image"], "https://cdn.example/photo.png");

        let invalid = json!({
            "quote": {
                "attach": {"webp":"not-json-or-url","photoUrl":"https://cdn.example/fallback.png"}
            }
        });
        let parsed_invalid = media_reply_parse_inner(&invalid);
        assert!(parsed_invalid["webpUrl"].is_null());
        assert_eq!(parsed_invalid["image"], "https://cdn.example/fallback.png");
    }

    #[test]
    fn getlink_plan_prefers_video_then_image_then_file() {
        let plan = getlink_command_plan(&json!({
            "media": {
                "video":"https://cdn.example/video.mp4",
                "image":"https://cdn.example/photo.png",
                "file":"https://cdn.example/file.zip"
            },
            "linkAlive":true
        }));
        assert_eq!(plan["action"], "send");
        assert_eq!(plan["kind"], "🎬 Video");
        assert_eq!(plan["url"], "https://cdn.example/video.mp4");
        assert!(plan["message"].as_str().unwrap_or_default().contains("✅ Link sống"));
    }

    #[test]
    fn id_command_plan_handles_mentions_and_phone_lookup_results() {
        let mentions = id_command_plan(&json!({
            "mode":"mentions",
            "mentions":[
                {"uid":"u1","displayName":"Quang"},
                {"userId":"u2","name":"Lan"},
                {"name":"No UID"}
            ]
        }));
        assert_eq!(mentions["action"], "text");
        assert_eq!(mentions["message"], "🆔 DANH SÁCH ID\n👤 Quang — u1\n👤 Lan — u2");

        let phone = id_command_plan(&json!({
            "mode":"phone_result","phoneNumber":"0900000000","userId":"123456"
        }));
        assert_eq!(phone["action"], "send_card");
        assert_eq!(phone["userId"], "123456");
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
