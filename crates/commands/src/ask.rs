//! /ask — chat với AI (GPT + Gemini đua song song, model nhanh nhất thắng).
//!
//! | Quy tắc (user chốt 2026-11-27) | Cách làm |
//! |---|---|
//! | CHỈ 1 lệnh `/ask <câu hỏi>`, mọi người trong nhóm đã bật bot đều dùng được | role 0, không chia `/ask gpt` / `/ask gemini` |
//! | Gửi song song cho mọi provider đã có key; bên nhanh nhất thắng, hủy bên còn lại; bên nhanh lỗi thì dùng bên còn lại | [`ask_race`] dùng `tokio::task::JoinSet`, lấy `Ok` đầu tiên |
//! | Provider đợt đầu: OpenAI GPT (mặc định, model GPT-4o-mini) + Google Gemini (model Flash hiện hành) | [`AskProvider`] + [`AskRequestConfig::from_ai`] |
//! | Provider chuẩn OpenAI (DeepSeek, Grok, Ollama...) thêm CHỈ bằng cấu hình | `config.ai.extra_providers` (`ASK_PROVIDER_<N>_*` trong .env) — xem README |
//! | Provider chuẩn khác (Claude...) thêm 1 module nhỏ | thêm 1 variant [`AskProviderKind`] + 1 hàm gọi + 1 hàm parse theo mẫu Gemini dưới đây |
//! | Key trong file .env, KHÔNG vào config.toml | key chỉ đọc qua `config::AiConfig` (loader đọc env thật rồi .env) |
//! | Dạy bằng system prompt, KHÔNG fine-tune | `config.ai.system_prompt` (mặc định [`config::ASK_SYSTEM_PROMPT_DEFAULT`]) |
//! | Lời chào theo vai trò do CODE gắn, không để AI nghĩ | router gắn `requester_greeting` vào caption + đầu thẻ (xem [`ask_card_spec`]) |
//! | Bot thuần card Canvas (thẻ Aurora) | trả [`AskOutcome::Card`] với spec `"ask-card"` (renderer ở `canvas`) |
//!
//! Provider nào chưa có key thì không được gọi — [`ask_run`] báo 1 dòng
//! ngắn hướng dẫn set key rồi restart bot, không crash. Lỗi HTTP/API
//! được cắt ngắn để không lộ key hay tràn tin nhắn.

use std::time::Duration;

use serde_json::{json, Value};

/// Cú pháp /ask (hiện trong thẻ + tin hướng dẫn).
pub const ASK_USAGE: &str = "Dùng: /ask <câu hỏi> — vd: /ask thủ đô của Pháp là gì?";
/// Role /ask: 0 — mọi người trong nhóm đã bật bot đều dùng được.
pub const ASK_ROLE: u8 = 0;
/// /ask không có alias (user chốt CHỈ 1 lệnh, không chia provider).
pub const ASK_ALIASES: &[&str] = &[];
/// Số token tối đa lấy từ AI mỗi câu trả lời — đủ cho câu trả lời
/// ngắn/sâu vừa phải, đồng thời giữ thẻ Canvas đọc được (renderer cắt
/// tối đa dòng, xem `canvas::render_ask_card`).
pub const ASK_MAX_TOKENS: u32 = 1024;
/// Cắt câu trả lời ở mức ký tự để không tràn thẻ / tin nhắn khi model
/// trả dài bất thường (1024 token tiếng Việt ≈ dưới mức này).
pub const ASK_MAX_ANSWER_CHARS: usize = 6000;

/// Dạng provider chat — OpenAI-compat dùng Chat Completions, Gemini
/// dùng native generateContent (endpoint + cách parse khác nhau).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskProviderKind {
    /// Chuẩn OpenAI: POST `{base_url}/chat/completions`
    /// (OpenAI, DeepSeek, Grok, Ollama...).
    OpenAiCompat,
    /// Gemini native: POST `{base_url}/models/{model}:generateContent`
    /// với header `x-goog-api-key`.
    Gemini,
}

/// Một provider chat đã có đủ thông tin để gọi.
#[derive(Debug, Clone)]
pub struct AskProvider {
    /// Tên hiển thị trên thẻ (vd "GPT", "Gemini", "DeepSeek").
    pub name: String,
    pub kind: AskProviderKind,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
    pub timeout: Duration,
}

/// Cấu hình 1 lần hỏi: danh sách provider + system prompt + giới hạn.
#[derive(Debug, Clone)]
pub struct AskRequestConfig {
    /// Chỉ provider ĐÃ CÓ key (provider thiếu key không vào đây).
    pub providers: Vec<AskProvider>,
    pub system_prompt: String,
    pub max_tokens: u32,
}

impl AskRequestConfig {
    /// Dựng từ `config::AiConfig` (đã nạp key từ env/.env):
    /// GPT trước, Gemini sau, rồi các provider thêm — thứ tự này chỉ
    /// là thứ tự spawn, bên nào trả trước thì thắng (không phải ưu tiên).
    pub fn from_ai(ai: &config::AiConfig) -> Self {
        let timeout = Duration::from_millis(ai.timeout_ms.max(1000));
        let mut providers = Vec::new();
        if !ai.openai_api_key.trim().is_empty() {
            providers.push(AskProvider {
                name: "GPT".to_string(),
                kind: AskProviderKind::OpenAiCompat,
                api_key: ai.openai_api_key.clone(),
                model: ai.openai_model.clone(),
                base_url: ai.openai_base_url.clone(),
                timeout,
            });
        }
        if !ai.gemini_api_key.trim().is_empty() {
            providers.push(AskProvider {
                name: "Gemini".to_string(),
                kind: AskProviderKind::Gemini,
                api_key: ai.gemini_api_key.clone(),
                model: ai.gemini_model.clone(),
                base_url: config::ASK_DEFAULT_GEMINI_BASE_URL.to_string(),
                timeout,
            });
        }
        for extra in &ai.extra_providers {
            if extra.api_key.trim().is_empty() || extra.model.trim().is_empty() {
                continue;
            }
            providers.push(AskProvider {
                name: extra.name.clone(),
                kind: AskProviderKind::OpenAiCompat,
                api_key: extra.api_key.clone(),
                model: extra.model.clone(),
                base_url: extra.base_url.clone(),
                timeout,
            });
        }
        Self {
            providers,
            system_prompt: ai.system_prompt.clone(),
            max_tokens: ASK_MAX_TOKENS,
        }
    }

    /// Tên các provider chưa có key (để báo hướng dẫn 1 dòng).
    pub fn missing_key_names(ai: &config::AiConfig) -> Vec<&'static str> {
        let mut out = Vec::new();
        if ai.openai_api_key.trim().is_empty() {
            out.push("OPENAI_API_KEY");
        }
        if ai.gemini_api_key.trim().is_empty() {
            out.push("GEMINI_API_KEY");
        }
        out
    }
}

/// Câu trả lời thắng trong cuộc đua.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskAnswer {
    /// Tên provider thắng (vd "GPT").
    pub provider: String,
    /// Model đã trả lời (vd "gpt-4o-mini").
    pub model: String,
    /// Nội dung trả lời (đã trim, cắt tối đa ASK_MAX_ANSWER_CHARS).
    pub text: String,
}

/// Kết quả /ask: text ngắn (lỗi/hướng dẫn) hoặc thẻ Canvas + caption
/// (caption = lời chào theo vai trò — router gắn tag + JOHNTRAN lên
/// đầu qua `tag_caller_reply`).
#[derive(Debug, Clone)]
pub enum AskOutcome {
    Text(String),
    Card { spec: Value, caption: String },
}

/// Body Chat Completions chuẩn OpenAI — đúng shape
/// `POST /v1/chat/completions` (cũng là shape DeepSeek/Grok/Ollama
/// nhận vì tương thích OpenAI).
pub fn openai_chat_body(model: &str, system_prompt: &str, question: &str, max_tokens: u32) -> Value {
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": question }
        ],
        "max_tokens": max_tokens,
        "temperature": 0.7
    })
}

/// Body Gemini native generateContent — `systemInstruction` tách riêng
/// (không nhét vào `contents` như chat), `generationConfig` giới hạn
/// token đầu ra.
pub fn gemini_generate_body(system_prompt: &str, question: &str, max_tokens: u32) -> Value {
    json!({
        "systemInstruction": { "parts": [{ "text": system_prompt }] },
        "contents": [{ "parts": [{ "text": question }] }],
        "generationConfig": {
            "maxOutputTokens": max_tokens,
            "temperature": 0.7
        }
    })
}

/// Đọc nội dung trả lời từ JSON Chat Completions:
/// `choices[0].message.content` — chuỗi, hoặc mảng part `{type:
/// "text", text}` (model reasoning...). Trống → Err.
pub fn parse_openai_answer(body: &Value) -> Result<String, String> {
    let content = body
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"));
    let text = match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("AI không trả về nội dung".to_string());
    }
    Ok(text)
}

/// Đọc nội dung trả lời từ JSON Gemini generateContent:
/// `candidates[0].content.parts[].text` nối lại. Không có candidate →
/// Err kèm lý do chặn (nếu có, vd `SAFETY`) để user biết vì sao.
pub fn parse_gemini_answer(body: &Value) -> Result<String, String> {
    let candidate = body
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|c| c.first());
    let Some(candidate) = candidate else {
        let reason = body
            .get("promptFeedback")
            .and_then(|f| f.get("blockReason"))
            .and_then(|r| r.as_str())
            .unwrap_or("không rõ lý do");
        return Err(format!("Gemini không trả về nội dung ({reason})"));
    };
    let text: String = candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("Gemini không trả về nội dung".to_string());
    }
    Ok(text)
}

/// Trích message lỗi ngắn từ body lỗi của API (OpenAI
/// `error.message`, Gemini `error.message`) để báo gọn, không lộ key.
fn api_error_message(body: &Value) -> Option<String> {
    body.get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(|m| truncate(m, 160))
}

/// Toàn bộ message lỗi (không cắt) — CHỈ log phía server để đọc được
/// lỗi thật khi debug; không bao giờ đưa nguyên văn lên chat (key
/// không nằm trong body lỗi, nhưng message có thể rất dài).
fn api_error_message_full(body: &Value) -> Option<String> {
    body.get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(|m| m.to_string())
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Gọi 1 provider chat, trả câu trả lời (text). Lỗi: thiếu key (không
/// xảy ra khi đi qua [`ask_race`] vì provider thiếu key đã bị lọc),
/// HTTP không 2xx, JSON lỗi, không có nội dung.
pub async fn chat_one(
    http: &reqwest::Client,
    provider: &AskProvider,
    system_prompt: &str,
    question: &str,
    max_tokens: u32,
) -> Result<String, String> {
    match provider.kind {
        AskProviderKind::OpenAiCompat => {
            let url = format!(
                "{}/chat/completions",
                provider.base_url.trim_end_matches('/')
            );
            let resp = http
                .post(&url)
                .timeout(provider.timeout)
                .header("Authorization", format!("Bearer {}", provider.api_key))
                .json(&openai_chat_body(
                    &provider.model,
                    system_prompt,
                    question,
                    max_tokens,
                ))
                .send()
                .await
                .map_err(|e| format!("Không gọi được {}: {}", provider.name, truncate(&e.to_string(), 160)))?;
            let status = resp.status();
            let body: Value = resp.json().await.map_err(|e| {
                format!("Không đọc được phản hồi {}: {}", provider.name, truncate(&e.to_string(), 120))
            })?;
            if !status.is_success() {
                let detail = api_error_message(&body)
                    .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                // Log FULL lỗi phía server để lần sau đọc được lỗi thật
                // (bản cắt 160 ký tự từng làm mất nửa lỗi GPT).
                let full = api_error_message_full(&body)
                    .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                tracing::warn!("{} tra loi HTTP {}: {}", provider.name, status.as_u16(), full);
                return Err(format!("{} trả lỗi: {}", provider.name, detail));
            }
            parse_openai_answer(&body).map_err(|e| format!("{}: {e}", provider.name))
        }
        AskProviderKind::Gemini => {
            let url = format!(
                "{}/models/{}:generateContent",
                provider.base_url.trim_end_matches('/'),
                provider.model
            );
            let resp = http
                .post(&url)
                .timeout(provider.timeout)
                .header("x-goog-api-key", &provider.api_key)
                .json(&gemini_generate_body(system_prompt, question, max_tokens))
                .send()
                .await
                .map_err(|e| format!("Không gọi được {}: {}", provider.name, truncate(&e.to_string(), 160)))?;
            let status = resp.status();
            let body: Value = resp.json().await.map_err(|e| {
                format!("Không đọc được phản hồi {}: {}", provider.name, truncate(&e.to_string(), 120))
            })?;
            if !status.is_success() {
                let detail = api_error_message(&body)
                    .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                // Log FULL lỗi phía server để lần sau đọc được lỗi thật
                // (bản cắt 160 ký tự từng làm mất nửa lỗi GPT).
                let full = api_error_message_full(&body)
                    .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                tracing::warn!("{} tra loi HTTP {}: {}", provider.name, status.as_u16(), full);
                return Err(format!("{} trả lỗi: {}", provider.name, detail));
            }
            parse_gemini_answer(&body).map_err(|e| format!("{}: {e}", provider.name))
        }
    }
}

/// Đua song song mọi provider đã có key: bên nào trả `Ok` trước thì
/// thắng, hủy các bên còn lại; bên nhanh nhất lỗi thì chờ bên còn lại
/// (không trả lỗi vội). Tất cả đều lỗi → `Err` gộp lỗi từng bên.
pub async fn ask_race(
    http: &reqwest::Client,
    cfg: &AskRequestConfig,
    question: &str,
) -> Result<AskAnswer, String> {
    if cfg.providers.is_empty() {
        return Err("Chưa cấu hình provider AI nào".to_string());
    }
    let mut set = tokio::task::JoinSet::new();
    for provider in &cfg.providers {
        let http = http.clone();
        let provider = provider.clone();
        let system_prompt = cfg.system_prompt.clone();
        let question = question.to_string();
        let max_tokens = cfg.max_tokens;
        set.spawn(async move {
            let r = chat_one(&http, &provider, &system_prompt, &question, max_tokens).await;
            (provider, r)
        });
    }
    let mut errors: Vec<String> = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((provider, Ok(text))) => {
                set.abort_all();
                let text: String = text.chars().take(ASK_MAX_ANSWER_CHARS).collect();
                return Ok(AskAnswer {
                    provider: provider.name,
                    model: provider.model,
                    text: text.trim().to_string(),
                });
            }
            Ok((_, Err(e))) => errors.push(e),
            Err(e) => errors.push(format!("Task AI lỗi: {e}")),
        }
    }
    Err(errors.join(" | "))
}

/// Spec thẻ `"ask-card"` cho renderer Canvas (theme Aurora):
/// câu hỏi + lời chào (đầu thẻ, trước câu trả lời) + câu trả lời AI +
/// tên provider/model thắng.
pub fn ask_card_spec(question: &str, greeting: &str, answer: &AskAnswer) -> Value {
    json!({
        "type": "ask-card",
        "question": question,
        "greeting": greeting,
        "answer": answer.text,
        "provider": format!("{} · {}", answer.provider, answer.model),
        "footer": "Gõ /ask <câu hỏi> để hỏi tiếp",
    })
}

/// Chạy /ask: parse args → kiểm tra key → đua provider → thẻ Canvas.
/// - Không có câu hỏi → text hướng dẫn.
/// - Chưa có key nào → 1 dòng ngắn hướng dẫn set key rồi restart bot.
/// - Hỏi được → thẻ Canvas (caption = lời chào theo vai trò).
/// - Tất cả provider lỗi → text lỗi ngắn.
pub async fn ask_run(
    http: &reqwest::Client,
    ai: &config::AiConfig,
    args: &[String],
    greeting: &str,
) -> AskOutcome {
    let question = args.join(" ").trim().to_string();
    if question.is_empty() {
        return AskOutcome::Text(ASK_USAGE.to_string());
    }
    let cfg = AskRequestConfig::from_ai(ai);
    if cfg.providers.is_empty() {
        let missing = AskRequestConfig::missing_key_names(ai).join(" hoặc ");
        return AskOutcome::Text(format!(
            "❌ Chưa có key AI. Thêm {missing} vào file .env rồi restart bot."
        ));
    }
    match ask_race(http, &cfg, &question).await {
        Ok(answer) => {
            let spec = ask_card_spec(&question, greeting, &answer);
            AskOutcome::Card {
                spec,
                caption: greeting.to_string(),
            }
        }
        Err(e) => AskOutcome::Text(format!(
            "❌ Không hỏi được AI lúc này: {}",
            truncate(&e, 600)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn ai_with_keys(openai: &str, gemini: &str) -> config::AiConfig {
        let mut ai = config::AiConfig::default();
        ai.openai_api_key = openai.to_string();
        ai.gemini_api_key = gemini.to_string();
        ai
    }

    #[test]
    fn from_ai_chi_lay_provider_co_key() {
        let cfg = AskRequestConfig::from_ai(&ai_with_keys("sk-x", ""));
        assert_eq!(cfg.providers.len(), 1);
        assert_eq!(cfg.providers[0].name, "GPT");
        assert_eq!(cfg.providers[0].kind, AskProviderKind::OpenAiCompat);
        assert_eq!(cfg.providers[0].model, "gpt-4o-mini");
        assert_eq!(cfg.providers[0].base_url, "https://api.openai.com/v1");
        let cfg = AskRequestConfig::from_ai(&ai_with_keys("", "g-key"));
        assert_eq!(cfg.providers.len(), 1);
        assert_eq!(cfg.providers[0].name, "Gemini");
        assert_eq!(cfg.providers[0].kind, AskProviderKind::Gemini);
        assert_eq!(cfg.providers[0].model, "gemini-3-flash-preview");
        assert!(cfg.providers[0]
            .base_url
            .contains("generativelanguage.googleapis.com"));
        let cfg = AskRequestConfig::from_ai(&ai_with_keys("", ""));
        assert!(cfg.providers.is_empty());
    }

    #[test]
    fn from_ai_them_provider_chuan_openai_tu_config() {
        let mut ai = ai_with_keys("sk-x", "");
        ai.extra_providers = vec![config::AiProviderConfig {
            name: "DeepSeek".to_string(),
            api_key: "sk-deep".to_string(),
            model: "deepseek-chat".to_string(),
            base_url: "https://api.deepseek.com/v1".to_string(),
        }];
        let cfg = AskRequestConfig::from_ai(&ai);
        assert_eq!(cfg.providers.len(), 2);
        assert_eq!(cfg.providers[1].name, "DeepSeek");
        assert_eq!(cfg.providers[1].kind, AskProviderKind::OpenAiCompat);
        assert_eq!(cfg.providers[1].model, "deepseek-chat");
    }

    #[test]
    fn missing_key_names_bao_dung_ten() {
        assert_eq!(
            AskRequestConfig::missing_key_names(&ai_with_keys("", "")),
            vec!["OPENAI_API_KEY", "GEMINI_API_KEY"]
        );
        assert_eq!(
            AskRequestConfig::missing_key_names(&ai_with_keys("sk-x", "")),
            vec!["GEMINI_API_KEY"]
        );
        assert!(AskRequestConfig::missing_key_names(&ai_with_keys("sk-x", "g"))
            .is_empty());
    }

    #[test]
    fn openai_chat_body_dung_shape() {
        let body = openai_chat_body("gpt-4o-mini", "SYS", "hỏi gì?", 1024);
        assert_eq!(body["model"], "gpt-4o-mini");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "SYS");
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "hỏi gì?");
        assert_eq!(body["max_tokens"], 1024);
    }

    #[test]
    fn gemini_generate_body_dung_shape() {
        let body = gemini_generate_body("SYS", "hỏi gì?", 1024);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "SYS");
        assert_eq!(body["contents"][0]["parts"][0]["text"], "hỏi gì?");
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 1024);
    }

    #[test]
    fn parse_openai_answer_chuoi_va_mang_part() {
        let v = json!({"choices": [{"message": {"content": "Paris."}}]});
        assert_eq!(parse_openai_answer(&v).unwrap(), "Paris.");
        let v = json!({"choices": [{"message": {"content": [
            {"type": "text", "text": "Pa"},
            {"type": "text", "text": "ris."}
        ]}}]});
        assert_eq!(parse_openai_answer(&v).unwrap(), "Paris.");
        assert!(parse_openai_answer(&json!({"choices": []})).is_err());
        assert!(parse_openai_answer(&json!({"choices": [{"message": {"content": "   "}}]})).is_err());
    }

    #[test]
    fn parse_gemini_answer_noi_part_va_bao_ly_do_chan() {
        let v = json!({"candidates": [{"content": {"parts": [
            {"text": "Pa"}, {"text": "ris."}
        ]}}]});
        assert_eq!(parse_gemini_answer(&v).unwrap(), "Paris.");
        let err = parse_gemini_answer(
            &json!({"promptFeedback": {"blockReason": "SAFETY"}}),
        )
        .unwrap_err();
        assert!(err.contains("SAFETY"));
        assert!(parse_gemini_answer(&json!({"candidates": []})).is_err());
    }

    #[test]
    fn ask_card_spec_du_truong() {
        let answer = AskAnswer {
            provider: "GPT".to_string(),
            model: "gpt-4o-mini".to_string(),
            text: "Paris là thủ đô của Pháp.".to_string(),
        };
        let spec = ask_card_spec("thủ đô Pháp?", "🤖 Chào bạn!", &answer);
        assert_eq!(spec["type"], "ask-card");
        assert_eq!(spec["question"], "thủ đô Pháp?");
        assert_eq!(spec["greeting"], "🤖 Chào bạn!");
        assert_eq!(spec["answer"], "Paris là thủ đô của Pháp.");
        assert_eq!(spec["provider"], "GPT · gpt-4o-mini");
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    /// Server giả: nhận 1 request (đọc đủ Content-Length) rồi trả
    /// status + body cho trước; trả về URL endpoint + handle chứa
    /// request đã nhận. Lỗi ghi socket được bỏ qua (client đua có thể
    /// hủy request khi bên kia thắng trước).
    async fn run_mock_server(
        response_status: u16,
        response_body: &str,
        delay_ms: u64,
    ) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let body = response_body.to_string();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut request = Vec::new();
            loop {
                match socket.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buf[..n]);
                        if let Some(pos) = find_subslice(&request, b"\r\n\r\n") {
                            let headers =
                                String::from_utf8_lossy(&request[..pos]).to_string();
                            let len = headers.lines().find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                if key.trim().eq_ignore_ascii_case("content-length") {
                                    value.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            });
                            if let Some(len) = len {
                                if request.len() >= pos + 4 + len {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                        if request.len() > 1_000_000 {
                            break;
                        }
                    }
                }
            }
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let response = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
                status = response_status,
                body = body
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.flush().await;
            request
        });
        (
            format!("http://127.0.0.1:{}/v1", addr.port()),
            handle,
        )
    }

    fn mock_openai_ok() -> String {
        r#"{"choices": [{"message": {"content": "Paris là thủ đô của Pháp."}}]}"#.to_string()
    }

    fn mock_gemini_ok() -> String {
        r#"{"candidates": [{"content": {"parts": [{"text": "Paris là thủ đô của Pháp."}]}}]}"#.to_string()
    }

    #[tokio::test]
    async fn chat_one_openai_gui_dung_header_va_body() {
        let (base, handle) = run_mock_server(200, &mock_openai_ok(), 0).await;
        let http = reqwest::Client::new();
        let provider = AskProvider {
            name: "GPT".to_string(),
            kind: AskProviderKind::OpenAiCompat,
            api_key: "test-key".to_string(),
            model: "gpt-4o-mini".to_string(),
            base_url: base,
            timeout: Duration::from_secs(5),
        };
        let text = chat_one(&http, &provider, "SYS", "thủ đô Pháp?", 1024)
            .await
            .unwrap();
        assert_eq!(text, "Paris là thủ đô của Pháp.");
        let request = String::from_utf8(handle.await.unwrap()).unwrap();
        assert!(request
            .to_lowercase()
            .contains("authorization: bearer test-key"));
        assert!(request.contains("gpt-4o-mini"));
        assert!(request.contains("thủ đô Pháp?"));
        assert!(request.contains("/chat/completions"));
    }

    #[tokio::test]
    async fn chat_one_gemini_gui_key_va_model_dung() {
        let (base, handle) = run_mock_server(200, &mock_gemini_ok(), 0).await;
        let http = reqwest::Client::new();
        let provider = AskProvider {
            name: "Gemini".to_string(),
            kind: AskProviderKind::Gemini,
            api_key: "gem-key".to_string(),
            model: "gemini-3-flash-preview".to_string(),
            base_url: base,
            timeout: Duration::from_secs(5),
        };
        let text = chat_one(&http, &provider, "SYS", "thủ đô Pháp?", 1024)
            .await
            .unwrap();
        assert_eq!(text, "Paris là thủ đô của Pháp.");
        let request = String::from_utf8(handle.await.unwrap()).unwrap();
        assert!(request.to_lowercase().contains("x-goog-api-key: gem-key"));
        assert!(request.contains("gemini-3-flash-preview:generateContent"));
        assert!(request.contains("thủ đô Pháp?"));
    }

    #[tokio::test]
    async fn chat_one_http_loi_bao_ro() {
        let (base, _handle) =
            run_mock_server(401, r#"{"error": {"message": "bad key"}}"#, 0).await;
        let http = reqwest::Client::new();
        let provider = AskProvider {
            name: "GPT".to_string(),
            kind: AskProviderKind::OpenAiCompat,
            api_key: "key-sai".to_string(),
            model: "gpt-4o-mini".to_string(),
            base_url: base,
            timeout: Duration::from_secs(5),
        };
        let err = chat_one(&http, &provider, "SYS", "hỏi?", 1024)
            .await
            .unwrap_err();
        assert!(err.contains("bad key"), "lỗi phải kèm message API: {err}");
    }

    #[tokio::test]
    async fn ask_race_ben_nhanh_thang_ben_cham_bi_huy() {
        // Gemini trả ngay, GPT chậm 500ms rồi mới trả → Gemini thắng.
        let (gem_base, _gem) = run_mock_server(200, &mock_gemini_ok(), 0).await;
        let (gpt_base, _gpt) =
            run_mock_server(200, &mock_openai_ok(), 500).await;
        let http = reqwest::Client::new();
        let cfg = AskRequestConfig {
            providers: vec![
                AskProvider {
                    name: "GPT".to_string(),
                    kind: AskProviderKind::OpenAiCompat,
                    api_key: "k".to_string(),
                    model: "gpt-4o-mini".to_string(),
                    base_url: gpt_base,
                    timeout: Duration::from_secs(5),
                },
                AskProvider {
                    name: "Gemini".to_string(),
                    kind: AskProviderKind::Gemini,
                    api_key: "k".to_string(),
                    model: "gemini-3-flash-preview".to_string(),
                    base_url: gem_base,
                    timeout: Duration::from_secs(5),
                },
            ],
            system_prompt: "SYS".to_string(),
            max_tokens: 1024,
        };
        let answer = ask_race(&http, &cfg, "thủ đô Pháp?").await.unwrap();
        assert_eq!(answer.provider, "Gemini");
        assert_eq!(answer.model, "gemini-3-flash-preview");
        assert_eq!(answer.text, "Paris là thủ đô của Pháp.");
    }

    #[tokio::test]
    async fn ask_race_ben_nhanh_loi_thi_dung_ben_con_lai() {
        // GPT lỗi ngay (401), Gemini trả sau 100ms → vẫn có đáp án.
        let (gpt_base, _gpt) =
            run_mock_server(401, r#"{"error": {"message": "bad key"}}"#, 0).await;
        let (gem_base, _gem) = run_mock_server(200, &mock_gemini_ok(), 100).await;
        let http = reqwest::Client::new();
        let cfg = AskRequestConfig {
            providers: vec![
                AskProvider {
                    name: "GPT".to_string(),
                    kind: AskProviderKind::OpenAiCompat,
                    api_key: "k".to_string(),
                    model: "gpt-4o-mini".to_string(),
                    base_url: gpt_base,
                    timeout: Duration::from_secs(5),
                },
                AskProvider {
                    name: "Gemini".to_string(),
                    kind: AskProviderKind::Gemini,
                    api_key: "k".to_string(),
                    model: "gemini-3-flash-preview".to_string(),
                    base_url: gem_base,
                    timeout: Duration::from_secs(5),
                },
            ],
            system_prompt: "SYS".to_string(),
            max_tokens: 1024,
        };
        let answer = ask_race(&http, &cfg, "thủ đô Pháp?").await.unwrap();
        assert_eq!(answer.provider, "Gemini");
    }

    #[tokio::test]
    async fn ask_race_tat_ca_loi_tra_loi_gop() {
        let (gpt_base, _gpt) =
            run_mock_server(500, r#"{"error": {"message": "gpt down"}}"#, 0).await;
        let (gem_base, _gem) =
            run_mock_server(500, r#"{"error": {"message": "gem down"}}"#, 0).await;
        let http = reqwest::Client::new();
        let cfg = AskRequestConfig {
            providers: vec![
                AskProvider {
                    name: "GPT".to_string(),
                    kind: AskProviderKind::OpenAiCompat,
                    api_key: "k".to_string(),
                    model: "gpt-4o-mini".to_string(),
                    base_url: gpt_base,
                    timeout: Duration::from_secs(5),
                },
                AskProvider {
                    name: "Gemini".to_string(),
                    kind: AskProviderKind::Gemini,
                    api_key: "k".to_string(),
                    model: "gemini-3-flash-preview".to_string(),
                    base_url: gem_base,
                    timeout: Duration::from_secs(5),
                },
            ],
            system_prompt: "SYS".to_string(),
            max_tokens: 1024,
        };
        let err = ask_race(&http, &cfg, "hỏi?").await.unwrap_err();
        assert!(err.contains("gpt down"), "phải gộp lỗi GPT: {err}");
        assert!(err.contains("gem down"), "phải gộp lỗi Gemini: {err}");
    }

    #[tokio::test]
    async fn ask_run_thieu_cau_hoi_va_thieu_key() {
        let http = reqwest::Client::new();
        // Không có câu hỏi → hướng dẫn, không gọi mạng.
        let out = ask_run(&http, &ai_with_keys("sk-x", "g"), &[], "🤖 Chào bạn!").await;
        assert!(matches!(out, AskOutcome::Text(t) if t.contains("Dùng: /ask")));
        // Không có key nào → 1 dòng hướng dẫn set key + restart.
        let out = ask_run(
            &http,
            &ai_with_keys("", ""),
            &["thủ đô Pháp?".to_string()],
            "🤖 Chào bạn!",
        )
        .await;
        match out {
            AskOutcome::Text(t) => {
                assert!(t.contains("OPENAI_API_KEY"), "phải nêu key OpenAI: {t}");
                assert!(t.contains("GEMINI_API_KEY"), "phải nêu key Gemini: {t}");
                assert!(t.contains(".env"), "phải nêu file .env: {t}");
                assert!(t.contains("restart"), "phải nêu restart bot: {t}");
            }
            other => panic!("sai outcome khi thiếu key: {other:?}"),
        }
    }

    #[tokio::test]
    async fn ask_run_co_key_tra_the_canvas() {
        let (base, _handle) = run_mock_server(200, &mock_openai_ok(), 0).await;
        let mut ai = ai_with_keys("sk-x", "");
        ai.openai_base_url = base;
        let http = reqwest::Client::new();
        let out = ask_run(
            &http,
            &ai,
            &["thủ đô Pháp?".to_string()],
            "🤖 Chào chủ nhân!",
        )
        .await;
        match out {
            AskOutcome::Card { spec, caption } => {
                assert_eq!(spec["type"], "ask-card");
                assert_eq!(spec["question"], "thủ đô Pháp?");
                assert_eq!(spec["greeting"], "🤖 Chào chủ nhân!");
                assert_eq!(spec["answer"], "Paris là thủ đô của Pháp.");
                assert_eq!(spec["provider"], "GPT · gpt-4o-mini");
                // Caption = lời chào (router gắn tag + JOHNTRAN lên đầu).
                assert_eq!(caption, "🤖 Chào chủ nhân!");
            }
            AskOutcome::Text(t) => panic!("phải ra thẻ, nhận text: {t}"),
        }
    }
}
