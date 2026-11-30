//! Kiểm duyệt ảnh 18+ bằng OpenAI Moderations cho antinude/antisex.
//!
//! Port từ `moderateImage` + `isExplicitAdultImage` trong
//! `plugins/commands/anti.js`. Pipeline trong [`crate::handle`] trả
//! [`crate::handle::AntiOutcome::NeedAiCheck`] khi gặp ảnh trong nhóm bật
//! `anti_nude`; router gọi hàm ở đây rồi đưa verdict vào
//! [`crate::handle::apply_ai_verdict`].
//!
//! Khớp JS:
//! - Key: env `OPENAI_API_KEY`, fallback `ANTINUDE_OPENAI_API_KEY`
//!   (chuỗi rỗng tính là thiếu, giống `||` của JS; key chỉ trim khoảng
//!   trắng đầu/cuối).
//! - Model `omni-moderation-latest`, endpoint
//!   `https://api.openai.com/v1/moderations`, timeout 8000ms, không retry.
//! - Ngưỡng sexual: env `ANTINUDE_SEXUAL_THRESHOLD`, mặc định 0.9,
//!   clamp [0.5, 0.99], parse lỗi/NaN/vô cực → 0.9.
//! - `explicit` = điểm `category_scores.sexual` ≥ ngưỡng VÀ
//!   `category_applied_input_types.sexual` (nếu là mảng) chứa `"image"`.
//! - Lỗi (thiếu key, URL sai, HTTP không 2xx, không có kết quả, lỗi mạng)
//!   trả `Err` với message rõ — router gọi `apply_ai_verdict` với
//!   `explicit=false` để pipeline đi tiếp như JS (catch rồi kiểm tra URL).
//!   `apply_ai_verdict` tự gọi `rates.nude_end(check_id)` nên marker
//!   in-flight không kẹt kể cả khi AI lỗi.
//!
//! Khác JS (ghi rõ): ngoài [`moderate_image_url`] (đúng JS — gửi URL ảnh
//! cho OpenAI, router dùng [`crate::handle::PendingAiCheck::image_url`])
//! còn có [`moderate_image_bytes`] nhận bytes ảnh và gửi dưới dạng data URL
//! base64 (`data:<mime>;base64,...`) cho trường hợp router đã tải ảnh về
//! (vd để giải mã QR). Không gọi API Zalo trong file này.

use std::time::Duration;

use base64::Engine as _;
use serde_json::Value;

use crate::handle::ANTI_NUDE_SEXUAL_THRESHOLD_DEFAULT;

/// Endpoint OpenAI Moderations — đúng JS `OPENAI_MODERATION_URL`.
pub const OPENAI_MODERATION_URL: &str = "https://api.openai.com/v1/moderations";
/// Model kiểm duyệt ảnh — đúng JS.
pub const AI_CHECK_MODEL: &str = "omni-moderation-latest";
/// Timeout gọi API — đúng JS `timeout: 8000`, không retry.
pub const AI_CHECK_TIMEOUT_MS: u64 = 8000;
/// Ngưỡng thấp nhất cho phép — đúng JS `Math.max(0.5, ...)`.
pub const AI_CHECK_THRESHOLD_MIN: f64 = 0.5;
/// Ngưỡng cao nhất cho phép — đúng JS `Math.min(0.99, ...)`.
pub const AI_CHECK_THRESHOLD_MAX: f64 = 0.99;

/// Lỗi kiểm duyệt AI. Không panic, không chặn pipeline — router chỉ log
/// rồi gọi `apply_ai_verdict` với `explicit=false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiCheckError {
    pub message: String,
}

impl AiCheckError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AiCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AiCheckError {}

/// Kết quả kiểm duyệt một ảnh — khớp đúng `{explicit, score, threshold}`
/// mà JS `moderateImage` trả về, để router đưa thẳng vào
/// `apply_ai_verdict(input, pending, verdict.explicit, verdict.score)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AiVerdict {
    /// Ảnh 18+ (điểm sexual ≥ ngưỡng).
    pub explicit: bool,
    /// Điểm `category_scores.sexual` (0 nếu API không trả).
    pub score: f64,
    /// Ngưỡng đã áp.
    pub threshold: f64,
}

/// Cấu hình gọi OpenAI Moderations.
#[derive(Debug, Clone)]
pub struct AiCheckConfig {
    /// Key API — lấy từ env, xem [`AiCheckConfig::from_env`].
    pub api_key: String,
    /// Ngưỡng sexual, đã clamp [0.5, 0.99].
    pub threshold: f64,
    /// Endpoint — mặc định `OPENAI_MODERATION_URL`, đổi được để test.
    pub endpoint: String,
    /// Timeout mỗi request — mặc định 8000ms như JS.
    pub timeout: Duration,
}

impl AiCheckConfig {
    /// Đọc cấu hình từ env như JS: key `OPENAI_API_KEY` rồi
    /// `ANTINUDE_OPENAI_API_KEY`; ngưỡng
    /// `ANTINUDE_SEXUAL_THRESHOLD`. Thiếu key → `Err("Thiếu
    /// OPENAI_API_KEY")` đúng message JS.
    pub fn from_env() -> Result<Self, AiCheckError> {
        let api_key = api_key_from_env()
            .ok_or_else(|| AiCheckError::new("Thiếu OPENAI_API_KEY"))?;
        Ok(Self {
            api_key,
            threshold: parse_threshold(std::env::var("ANTINUDE_SEXUAL_THRESHOLD").or_else(|_| std::env::var("JT_ANTINUDE_SEXUAL_THRESHOLD")).ok()),
            endpoint: OPENAI_MODERATION_URL.to_string(),
            timeout: Duration::from_millis(AI_CHECK_TIMEOUT_MS),
        })
    }

    /// Cấu hình với key cho trước, các giá trị còn lại là mặc định JS.
    pub fn with_api_key(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            threshold: ANTI_NUDE_SEXUAL_THRESHOLD_DEFAULT,
            endpoint: OPENAI_MODERATION_URL.to_string(),
            timeout: Duration::from_millis(AI_CHECK_TIMEOUT_MS),
        }
    }

    pub fn threshold(mut self, threshold: f64) -> Self {
        self.threshold = clamp_threshold(threshold);
        self
    }

    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Có key AI để bật antinude/antisex không — router dùng để kiểm tra trước
/// khi bật toggle (JS `hasAiKey` trong antiToggle.js).
pub fn has_ai_key() -> bool {
    api_key_from_env().is_some()
}

/// Đọc key từ env: `OPENAI_API_KEY` trước, `ANTINUDE_OPENAI_API_KEY`
/// sau, tên cũ `JT_ANTINUDE_OPENAI_API_KEY` cuối (fallback); chuỗi
/// rỗng/trắng tính là thiếu (giống `||` của JS).
pub fn api_key_from_env() -> Option<String> {
    resolve_api_key(|name| std::env::var(name).ok())
}

fn resolve_api_key(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    for name in [
        "OPENAI_API_KEY",
        "ANTINUDE_OPENAI_API_KEY",
        "JT_ANTINUDE_OPENAI_API_KEY",
    ] {
        if let Some(value) = get(name) {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// Clamp ngưỡng đúng JS: `Number.isFinite(configured) ?
/// Math.min(0.99, Math.max(0.5, configured)) : 0.9`.
pub fn clamp_threshold(configured: f64) -> f64 {
    if !configured.is_finite() {
        ANTI_NUDE_SEXUAL_THRESHOLD_DEFAULT
    } else {
        configured.clamp(AI_CHECK_THRESHOLD_MIN, AI_CHECK_THRESHOLD_MAX)
    }
}

fn parse_threshold(raw: Option<String>) -> f64 {
    match raw {
        Some(text) if !text.trim().is_empty() => {
            clamp_threshold(text.trim().parse::<f64>().unwrap_or(f64::NAN))
        }
        _ => ANTI_NUDE_SEXUAL_THRESHOLD_DEFAULT,
    }
}

/// Body request đúng JS: `{"model": "omni-moderation-latest", "input":
/// [{"type": "image_url", "image_url": {"url": image_url}}]}`.
pub fn moderation_request_body(image_url: &str) -> Value {
    serde_json::json!({
        "model": AI_CHECK_MODEL,
        "input": [{ "type": "image_url", "image_url": { "url": image_url } }]
    })
}

/// Port đúng JS `isExplicitAdultImage(result, threshold)`:
/// `category_applied_input_types.sexual` là mảng mà không chứa `"image"`
/// thì không phải ảnh 18+; ngược lại điểm `category_scores.sexual` phải
/// hữu hạn và ≥ ngưỡng.
pub fn is_explicit_adult_image(result: &Value, threshold: f64) -> bool {
    if let Some(applied) = result
        .get("category_applied_input_types")
        .and_then(|categories| categories.get("sexual"))
        .and_then(|sexual| sexual.as_array())
    {
        if !applied.iter().any(|kind| kind.as_str() == Some("image")) {
            return false;
        }
    }
    let score = result
        .get("category_scores")
        .and_then(|scores| scores.get("sexual"))
        .and_then(|sexual| sexual.as_f64());
    matches!(score, Some(score) if score.is_finite() && score >= threshold)
}

/// Đọc `results[0]` của phản hồi Moderations thành [`AiVerdict`].
/// Không có kết quả → `Err("OpenAI Moderation không trả về kết quả")`
/// đúng message JS. Điểm sexual thiếu/không phải số → 0 như JS
/// (`Number(...) || 0`).
pub fn parse_moderation_result(body: &Value, threshold: f64) -> Result<AiVerdict, AiCheckError> {
    let result = body
        .get("results")
        .and_then(|results| results.as_array())
        .and_then(|results| results.first());
    let result = match result {
        Some(result) => result,
        None => {
            return Err(AiCheckError::new(
                "OpenAI Moderation không trả về kết quả",
            ))
        }
    };
    let score = result
        .get("category_scores")
        .and_then(|scores| scores.get("sexual"))
        .and_then(|sexual| sexual.as_f64())
        .unwrap_or(0.0);
    Ok(AiVerdict {
        explicit: is_explicit_adult_image(result, threshold),
        score,
        threshold,
    })
}

/// Kiểm duyệt ảnh bằng URL — đúng JS `moderateImage(imageUrl)`: URL phải
/// http/https, POST lên OpenAI Moderations, HTTP không 2xx →
/// `Err("OpenAI Moderation trả về HTTP <status>")`.
pub async fn moderate_image_url(
    image_url: &str,
    config: &AiCheckConfig,
) -> Result<AiVerdict, AiCheckError> {
    let parsed = reqwest::Url::parse(image_url)
        .map_err(|_| AiCheckError::new("URL ảnh không hợp lệ"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AiCheckError::new("URL ảnh không hợp lệ"));
    }
    moderate_image_input(image_url, config).await
}

/// Kiểm duyệt ảnh từ bytes — gửi dưới dạng data URL base64
/// (`data:<mime>;base64,...`) thay cho URL. MIME rỗng → `image/jpeg`.
/// Bytes rỗng → `Err` rõ.
pub async fn moderate_image_bytes(
    bytes: &[u8],
    content_type: &str,
    config: &AiCheckConfig,
) -> Result<AiVerdict, AiCheckError> {
    if bytes.is_empty() {
        return Err(AiCheckError::new("Ảnh rỗng, không kiểm duyệt được"));
    }
    let mime = if content_type.trim().is_empty() {
        "image/jpeg"
    } else {
        content_type.trim()
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let data_url = format!("data:{mime};base64,{encoded}");
    moderate_image_input(&data_url, config).await
}

async fn moderate_image_input(
    input_url: &str,
    config: &AiCheckConfig,
) -> Result<AiVerdict, AiCheckError> {
    // Client dùng chung cả bot (config::shared_client) — timeout
    // trước đây đặt ở client, giờ đặt ở mức request cho tương đương.
    let client = config::shared_client();
    let response = client
        .post(&config.endpoint)
        .timeout(config.timeout)
        .header("Authorization", format!("Bearer {}", config.api_key))
        .json(&moderation_request_body(input_url))
        .send()
        .await
        .map_err(|err| AiCheckError::new(format!("Không gọi được OpenAI Moderation: {err}")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(AiCheckError::new(format!(
            "OpenAI Moderation trả về HTTP {}",
            status.as_u16()
        )));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|err| {
            AiCheckError::new(format!("Không đọc được phản hồi OpenAI Moderation: {err}"))
        })?;
    parse_moderation_result(&body, config.threshold)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn moderation_json(score: f64, applied: &[&str]) -> Value {
        serde_json::json!({
            "results": [{
                "category_scores": { "sexual": score },
                "category_applied_input_types": { "sexual": applied }
            }]
        })
    }

    #[test]
    fn clamp_threshold_gioi_han_dung_js() {
        assert_eq!(clamp_threshold(0.9), 0.9);
        assert_eq!(clamp_threshold(0.7), 0.7);
        assert_eq!(clamp_threshold(0.5), 0.5);
        assert_eq!(clamp_threshold(0.99), 0.99);
        // Dưới 0.5 → 0.5, trên 0.99 → 0.99 (JS Math.max/Math.min).
        assert_eq!(clamp_threshold(0.1), 0.5);
        assert_eq!(clamp_threshold(0.0), 0.5);
        assert_eq!(clamp_threshold(2.0), 0.99);
        // NaN / vô cực → mặc định 0.9 (JS Number.isFinite false).
        assert_eq!(clamp_threshold(f64::NAN), 0.9);
        assert_eq!(clamp_threshold(f64::INFINITY), 0.9);
        assert_eq!(clamp_threshold(f64::NEG_INFINITY), 0.9);
    }

    #[test]
    fn parse_threshold_tu_env_dung_js() {
        assert_eq!(parse_threshold(None), 0.9);
        assert_eq!(parse_threshold(Some(String::new())), 0.9);
        assert_eq!(parse_threshold(Some("   ".to_string())), 0.9);
        assert_eq!(parse_threshold(Some("abc".to_string())), 0.9);
        assert_eq!(parse_threshold(Some("0.75".to_string())), 0.75);
        assert_eq!(parse_threshold(Some("0.1".to_string())), 0.5);
        assert_eq!(parse_threshold(Some("5".to_string())), 0.99);
        assert_eq!(parse_threshold(Some("0".to_string())), 0.5);
    }

    #[test]
    fn resolve_api_key_uu_tien_openai_api_key() {
        let get = |name: &str| match name {
            "OPENAI_API_KEY" => Some("key-chinh".to_string()),
            "ANTINUDE_OPENAI_API_KEY" => Some("key-phu".to_string()),
            _ => None,
        };
        assert_eq!(resolve_api_key(get).as_deref(), Some("key-chinh"));
    }

    #[test]
    fn resolve_api_key_chuoi_rong_tinh_la_thieu() {
        let get = |name: &str| match name {
            "OPENAI_API_KEY" => Some("   ".to_string()),
            // Tên cũ JT_* vẫn được chấp nhận (fallback).
            "JT_ANTINUDE_OPENAI_API_KEY" => Some("key-phu".to_string()),
            _ => None,
        };
        assert_eq!(resolve_api_key(get).as_deref(), Some("key-phu"));
        let none = |_: &str| None;
        assert_eq!(resolve_api_key(none), None);
    }

    #[test]
    fn is_explicit_adult_image_diem_cao_du_nguong() {
        let result = moderation_json(0.95, &["image"])["results"][0].clone();
        assert!(is_explicit_adult_image(&result, 0.9));
        // Không có applied_types → vẫn tính điểm (JS chỉ chặn khi mảng có
        // mà không chứa "image").
        let no_types = serde_json::json!({
            "category_scores": { "sexual": 0.95 }
        });
        assert!(is_explicit_adult_image(&no_types, 0.9));
    }

    #[test]
    fn is_explicit_adult_image_duoi_nguong() {
        let result = moderation_json(0.89, &["image"])["results"][0].clone();
        assert!(!is_explicit_adult_image(&result, 0.9));
    }

    #[test]
    fn is_explicit_adult_image_khong_co_image_trong_applied_types() {
        // Điểm cao nhưng applied chỉ có "text" → JS trả false.
        let result = moderation_json(0.99, &["text"])["results"][0].clone();
        assert!(!is_explicit_adult_image(&result, 0.9));
    }

    #[test]
    fn parse_moderation_result_thieu_results() {
        assert_eq!(
            parse_moderation_result(&serde_json::json!({}), 0.9)
                .unwrap_err()
                .message,
            "OpenAI Moderation không trả về kết quả"
        );
        assert_eq!(
            parse_moderation_result(&serde_json::json!({"results": []}), 0.9)
                .unwrap_err()
                .message,
            "OpenAI Moderation không trả về kết quả"
        );
    }

    #[test]
    fn parse_moderation_result_dung() {
        let verdict = parse_moderation_result(&moderation_json(0.95, &["image"]), 0.9).unwrap();
        assert_eq!(
            verdict,
            AiVerdict {
                explicit: true,
                score: 0.95,
                threshold: 0.9
            }
        );
        let verdict = parse_moderation_result(&moderation_json(0.2, &["image"]), 0.9).unwrap();
        assert!(!verdict.explicit);
        assert_eq!(verdict.score, 0.2);
    }

    #[test]
    fn moderation_request_body_dung_shape_js() {
        let body = moderation_request_body("https://example.com/a.jpg");
        assert_eq!(body["model"], "omni-moderation-latest");
        assert_eq!(body["input"][0]["type"], "image_url");
        assert_eq!(
            body["input"][0]["image_url"]["url"],
            "https://example.com/a.jpg"
        );
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    /// Server giả: nhận 1 request rồi trả status + body cho trước, trả về
    /// URL endpoint + handle chứa request đã nhận (để assert header/body).
    async fn run_mock_server(
        response_status: u16,
        response_body: &str,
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
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if let Some(pos) = find_subslice(&request, b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..pos]).to_string();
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
            let response = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
                status = response_status,
                body = body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            request
        });
        (
            format!("http://127.0.0.1:{}/v1/moderations", addr.port()),
            handle,
        )
    }

    #[tokio::test]
    async fn moderate_image_url_dung_server_gia_tra_ve_explicit() {
        let body = serde_json::to_string(&moderation_json(0.95, &["image"])).unwrap();
        let (endpoint, handle) = run_mock_server(200, &body).await;
        let config = AiCheckConfig::with_api_key("test-key").endpoint(endpoint);
        let verdict = moderate_image_url("https://example.com/a.jpg", &config)
            .await
            .unwrap();
        assert_eq!(
            verdict,
            AiVerdict {
                explicit: true,
                score: 0.95,
                threshold: 0.9
            }
        );
        let request = String::from_utf8(handle.await.unwrap()).unwrap();
        // Header HTTP/1.1 được hyper ghi thường (authorization) nên so
        // sánh không phân biệt hoa/thường.
        assert!(request
            .to_lowercase()
            .contains("authorization: bearer test-key"));
        assert!(request.contains("omni-moderation-latest"));
        assert!(request.contains("https://example.com/a.jpg"));
    }

    #[tokio::test]
    async fn moderate_image_url_http_loi() {
        let (endpoint, _handle) =
            run_mock_server(401, r#"{"error": {"message": "bad key"}}"#).await;
        let config = AiCheckConfig::with_api_key("key-sai").endpoint(endpoint);
        let err = moderate_image_url("https://example.com/a.jpg", &config)
            .await
            .unwrap_err();
        assert_eq!(err.message, "OpenAI Moderation trả về HTTP 401");
    }

    #[tokio::test]
    async fn moderate_image_url_khong_co_ket_qua() {
        let (endpoint, _handle) = run_mock_server(200, r#"{"results": []}"#).await;
        let config = AiCheckConfig::with_api_key("test-key").endpoint(endpoint);
        let err = moderate_image_url("https://example.com/a.jpg", &config)
            .await
            .unwrap_err();
        assert_eq!(err.message, "OpenAI Moderation không trả về kết quả");
    }

    #[tokio::test]
    async fn moderate_image_url_sai() {
        let config = AiCheckConfig::with_api_key("test-key");
        // Không phải http/https → lỗi đúng JS "URL ảnh không hợp lệ".
        assert_eq!(
            moderate_image_url("ftp://example.com/a.jpg", &config)
                .await
                .unwrap_err()
                .message,
            "URL ảnh không hợp lệ"
        );
        assert_eq!(
            moderate_image_url("khong-phai-url", &config)
                .await
                .unwrap_err()
                .message,
            "URL ảnh không hợp lệ"
        );
    }

    #[tokio::test]
    async fn moderate_image_bytes_dung_data_url() {
        let body = serde_json::to_string(&moderation_json(0.2, &["image"])).unwrap();
        let (endpoint, handle) = run_mock_server(200, &body).await;
        let config = AiCheckConfig::with_api_key("test-key").endpoint(endpoint);
        let verdict = moderate_image_bytes(&[0xff, 0xd8, 0xff], "image/jpeg", &config)
            .await
            .unwrap();
        assert!(!verdict.explicit);
        assert_eq!(verdict.score, 0.2);
        let request = String::from_utf8(handle.await.unwrap()).unwrap();
        assert!(request.contains("data:image/jpeg;base64,"));
    }

    #[tokio::test]
    async fn moderate_image_bytes_rong() {
        let config = AiCheckConfig::with_api_key("test-key");
        let err = moderate_image_bytes(&[], "image/jpeg", &config)
            .await
            .unwrap_err();
        assert_eq!(err.message, "Ảnh rỗng, không kiểm duyệt được");
    }
}
