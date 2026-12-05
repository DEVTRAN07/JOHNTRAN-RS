//! AI: proxy OpenAI-compat (`POST /v1/chat/completions`, `GET /v1/models`)
//! sang Ollama chạy CHỈ trên máy chủ (`JT_API_OLLAMA_URL`, mặc định
//! `http://localhost:11434`). Bot trỏ /ask vào đây qua
//! `ASK_PROVIDER_1_BASE_URL=<service>/v1` — không cần đổi code bot.
//!
//! Không stream (trả 501 nếu `stream: true`); Ollama không tới được thì
//! 502 JSON rõ ràng, không crash.

use serde_json::{json, Value};

/// Build body gửi Ollama `/api/chat` từ body OpenAI của client.
/// Trả Err(message) nếu body sai shape (để route trả 400).
pub fn build_ollama_chat_request(body: &Value, default_model: &str) -> Result<Value, String> {
    let model = body
        .get("model")
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
        .unwrap_or(default_model);
    let messages = body
        .get("messages")
        .and_then(|m| m.as_array())
        .ok_or_else(|| "messages: array is required".to_string())?;
    if messages.is_empty() {
        return Err("messages: must not be empty".to_string());
    }
    let mut out_msgs = Vec::with_capacity(messages.len());
    for m in messages {
        let role = m
            .get("role")
            .and_then(|r| r.as_str())
            .ok_or_else(|| "messages[].role is required".to_string())?;
        // Ollama /api/chat chỉ nhận content string; content dạng parts
        // (OpenAI vision) thì nối các part text lại.
        let content = match m.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return Err("messages[].content: string is required".to_string()),
        };
        out_msgs.push(json!({"role": role, "content": content}));
    }
    Ok(json!({
        "model": model,
        "messages": out_msgs,
        "stream": false,
    }))
}

/// Đổi response Ollama `/api/chat` về shape OpenAI `chat.completion`.
/// `id` ngẫu nhiên ngắn (không cần dep rand: nanos + counter).
pub fn openai_response_from_ollama(ollama: &Value, requested_model: &str) -> Value {
    let message = ollama
        .get("message")
        .cloned()
        .unwrap_or_else(|| json!({"role": "assistant", "content": ""}));
    let content = message
        .get("content")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let model = ollama
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or(requested_model)
        .to_string();
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    json!({
        "id": format!("chatcmpl-jt-{:x}", created),
        "object": "chat.completion",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "finish_reason": ollama.get("done_reason")
                .and_then(|r| r.as_str()).unwrap_or("stop"),
        }],
        "usage": {
            "prompt_tokens": ollama.get("prompt_eval_count").and_then(|n| n.as_u64()).unwrap_or(0),
            "completion_tokens": ollama.get("eval_count").and_then(|n| n.as_u64()).unwrap_or(0),
            "total_tokens": ollama.get("prompt_eval_count").and_then(|n| n.as_u64()).unwrap_or(0)
                + ollama.get("eval_count").and_then(|n| n.as_u64()).unwrap_or(0),
        },
    })
}

pub fn models_list(model: &str) -> Value {
    json!({
        "object": "list",
        "data": [{
            "id": model,
            "object": "model",
            "created": 0,
            "owned_by": "jt-api",
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_params_mac_dinh_va_ghi_de() {
        let body = json!({
            "model": "qwen2.5:7b",
            "messages": [
                {"role": "system", "content": "Bạn là trợ lý."},
                {"role": "user", "content": "Xin chào"},
            ],
        });
        let req = build_ollama_chat_request(&body, "qwen2.5:3b").unwrap();
        assert_eq!(req["model"], "qwen2.5:7b");
        assert_eq!(req["stream"], false);
        assert_eq!(req["messages"][1]["content"], "Xin chào");

        // Không ghi model -> dùng model mặc định của service.
        let body2 = json!({"messages": [{"role": "user", "content": "hi"}]});
        let req2 = build_ollama_chat_request(&body2, "qwen2.5:3b").unwrap();
        assert_eq!(req2["model"], "qwen2.5:3b");

        // Thiếu messages -> lỗi 400 (không panic).
        assert!(build_ollama_chat_request(&json!({}), "m").is_err());
        assert!(build_ollama_chat_request(&json!({"messages": []}), "m").is_err());
        // Content parts -> nối text.
        let body3 = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "a"}, {"type": "text", "text": "b"}]}]});
        assert_eq!(
            build_ollama_chat_request(&body3, "m").unwrap()["messages"][0]["content"],
            "a\nb"
        );
    }

    #[test]
    fn openai_shape_tu_ollama() {
        let ollama = json!({
            "model": "qwen2.5:7b",
            "message": {"role": "assistant", "content": "Chào bạn"},
            "done_reason": "stop",
            "prompt_eval_count": 10,
            "eval_count": 5,
        });
        let resp = openai_response_from_ollama(&ollama, "qwen2.5:7b");
        assert_eq!(resp["object"], "chat.completion");
        assert_eq!(resp["choices"][0]["message"]["content"], "Chào bạn");
        assert_eq!(resp["usage"]["total_tokens"], 15);
    }
}
