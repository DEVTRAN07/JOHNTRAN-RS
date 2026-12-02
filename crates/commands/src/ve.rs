//! /vẽ — vẽ tranh theo mô tả bằng AI (OpenAI Images API).
//!
//! | Quy tắc | Cách làm |
//! |---|---|
//! | CHỈ 1 lệnh `/ve <mô tả>` (alias `vẽ`, hiển thị menu `vẽ`), mọi người trong nhóm đã bật bot đều dùng được | role 0 |
//! | Vẽ bằng key đã có trong .env, không thêm key mới vào config.toml | `OPENAI_API_KEY` qua `config::AiConfig` (loader đọc env thật rồi .env), model `dall-e-3` qua `{openai_base_url}/images/generations` |
//! | Chưa có key thì báo rõ 1 dòng, không bịa ảnh | [`ve_precheck`] / [`ve_run`] trả text hướng dẫn thêm key vào .env |
//! | Ảnh phải ORIGINAL (do API tạo) | chỉ dùng URL ảnh API trả về rồi tải bytes về, không lấy ảnh có sẵn |
//! | Tạo ảnh có thể mất 10–60s+, vượt COMMAND_TIMEOUT 25s | router chạy [`ve_run`] trong task nền (mẫu `run_scl_pick`), không await tại chỗ |
//! | Bot thuần card Canvas (thẻ Aurora) | trả spec `"media-card"` (renderer có sẵn, ảnh qua `imagePath` local) |
//!
//! dall-e-3 trả URL ảnh (PNG) trong `data[0].url`; bot tải bytes về
//! file tạm rồi mới vẽ thẻ — renderer Canvas chỉ đọc file local, không
//! tải HTTP. Lỗi HTTP/API được cắt ngắn để không lộ key hay tràn tin nhắn.

use std::time::Duration;

use serde_json::{json, Value};

/// Cú pháp /vẽ (hiện trong thẻ + tin hướng dẫn).
pub const VE_USAGE: &str = "Dùng: /vẽ <mô tả> — vd: /vẽ một con mèo phi hành gia trên mặt trăng";
/// Role /vẽ: 0 — mọi người trong nhóm đã bật bot đều dùng được.
pub const VE_ROLE: u8 = 0;
/// Alias có dấu của /ve (quy ước repo: tên chính ASCII không dấu,
/// alias giữ dấu tiếng Việt — vd `hon`/`hôn`, `noi`/`tts`).
pub const VE_ALIASES: &[&str] = &["vẽ"];
/// Model tạo ảnh OpenAI — dall-e-3 trả URL ảnh PNG, không cần decode base64.
pub const VE_IMAGE_MODEL: &str = "dall-e-3";
/// Khổ ảnh vuông 1024x1024 (dall-e-3: 1024x1024 | 1792x1024 | 1024x1792).
pub const VE_IMAGE_SIZE: &str = "1024x1024";
/// Timeout gọi API tạo ảnh: dall-e-3 thường mất 10–60s nên không dùng
/// timeout chat 20s của /ask; task nền không bị COMMAND_TIMEOUT 25s.
pub const VE_IMAGE_TIMEOUT_SECS: u64 = 120;
/// Timeout tải ảnh đã tạo về (URL Azure/OpenAI, thường < 5s).
pub const VE_DOWNLOAD_TIMEOUT_SECS: u64 = 30;
/// Mô tả dài quá mức này thì báo rút ngắn thay vì cắt lặng (API nhận
/// tối đa 4000 ký tự nhưng thẻ Canvas chỉ hiển thị được mô tả ngắn).
pub const VE_MAX_PROMPT_CHARS: usize = 1000;

/// Kết quả /vẽ: text ngắn (lỗi/hướng dẫn) hoặc ảnh đã tạo (bytes gốc).
#[derive(Debug, Clone)]
pub enum VeOutcome {
    Text(String),
    Image {
        /// Bytes ảnh gốc do API tạo (PNG/JPEG/WebP/GIF).
        bytes: Vec<u8>,
        /// Mô tả người dùng đã gửi (đã trim).
        prompt: String,
        /// Model đã vẽ (vd "dall-e-3").
        model: String,
    },
}

/// Mô tả từ args (nối bằng dấu cách, trim).
pub fn prompt_from_args(args: &[String]) -> String {
    args.join(" ").trim().to_string()
}

/// Kiểm tra nhanh TRƯỚC khi spawn task nền (router gọi ở arm đồng bộ):
/// - Không có mô tả → câu hướng dẫn.
/// - Chưa có `OPENAI_API_KEY` → 1 dòng hướng dẫn thêm key vào .env.
/// - Mô tả quá dài → 1 dòng báo rút ngắn.
/// - `None` → đủ điều kiện, gọi API được.
pub fn ve_precheck(ai: &config::AiConfig, args: &[String]) -> Option<String> {
    let prompt = prompt_from_args(args);
    if prompt.is_empty() {
        return Some(VE_USAGE.to_string());
    }
    if prompt.chars().count() > VE_MAX_PROMPT_CHARS {
        return Some(format!(
            "❌ Mô tả dài quá {VE_MAX_PROMPT_CHARS} ký tự, rút ngắn rồi thử lại."
        ));
    }
    if ai.openai_api_key.trim().is_empty() {
        return Some(
            "❌ Chưa có key AI. Thêm OPENAI_API_KEY vào file .env rồi restart bot.".to_string(),
        );
    }
    None
}

/// Body OpenAI Images — `POST /v1/images/generations`
/// (`{base_url}/images/generations`, chuẩn OpenAI).
pub fn openai_images_body(model: &str, prompt: &str, size: &str) -> Value {
    json!({
        "model": model,
        "prompt": prompt,
        "n": 1,
        "size": size
    })
}

/// Đọc URL ảnh từ JSON Images: `data[0].url` — chuỗi không rỗng.
/// dall-e-3 trả URL; model chỉ trả `b64_json` (vd gpt-image-1) thì
/// báo rõ thay vì bịa ảnh.
pub fn parse_image_url(body: &Value) -> Result<String, String> {
    let url = body
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|d| d.first())
        .and_then(|d| d.get("url"))
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        return Err("API không trả về URL ảnh".to_string());
    }
    Ok(url)
}

/// Trích message lỗi ngắn từ body lỗi của API (OpenAI `error.message`)
/// để báo gọn, không lộ key.
fn api_error_message(body: &Value) -> Option<String> {
    body.get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(|m| truncate(m, 160))
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Đuôi file theo magic bytes đầu ảnh (PNG/JPEG/WebP/GIF) — để ghi
/// file tạm đúng đuôi cho renderer Canvas đọc. Không nhận diện được →
/// None (gọi API khác trả định dạng lạ thì báo lỗi, không đoán).
pub fn image_ext_from_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else if bytes.len() >= 3 && &bytes[..3] == b"\xff\xd8\xff" {
        Some("jpg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some("gif")
    } else {
        None
    }
}

/// Gọi OpenAI Images 1 lần, trả URL ảnh đã tạo. Lỗi: HTTP không 2xx,
/// JSON lỗi, không có URL ảnh.
pub async fn generate_image_url(
    http: &reqwest::Client,
    api_key: &str,
    base_url: &str,
    prompt: &str,
) -> Result<String, String> {
    let url = format!("{}/images/generations", base_url.trim_end_matches('/'));
    let resp = http
        .post(&url)
        .timeout(Duration::from_secs(VE_IMAGE_TIMEOUT_SECS))
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&openai_images_body(VE_IMAGE_MODEL, prompt, VE_IMAGE_SIZE))
        .send()
        .await
        .map_err(|e| format!("Không gọi được OpenAI Images: {}", truncate(&e.to_string(), 160)))?;
    let status = resp.status();
    let body: Value = resp.json().await.map_err(|e| {
        format!(
            "Không đọc được phản hồi OpenAI Images: {}",
            truncate(&e.to_string(), 120)
        )
    })?;
    if !status.is_success() {
        let detail = api_error_message(&body).unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        let full = api_error_message(&body).unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        tracing::warn!("OpenAI Images tra loi HTTP {}: {}", status.as_u16(), full);
        return Err(format!("OpenAI Images trả lỗi: {detail}"));
    }
    parse_image_url(&body).map_err(|e| format!("OpenAI Images: {e}"))
}

/// Tải bytes ảnh từ URL API trả về. Kiểm tra HTTP 2xx, body không rỗng
/// và đúng magic bytes ảnh (tránh lưu nhầm trang lỗi HTML về làm ảnh).
pub async fn download_image(http: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let resp = http
        .get(url)
        .timeout(Duration::from_secs(VE_DOWNLOAD_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| format!("Không tải được ảnh đã vẽ: {}", truncate(&e.to_string(), 160)))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Không tải được ảnh đã vẽ: HTTP {}", status.as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| {
        format!(
            "Không đọc được ảnh đã vẽ: {}",
            truncate(&e.to_string(), 120)
        )
    })?;
    let bytes = bytes.to_vec();
    if bytes.is_empty() {
        return Err("Ảnh đã vẽ rỗng".to_string());
    }
    if image_ext_from_magic(&bytes).is_none() {
        return Err("Ảnh đã vẽ không đúng định dạng ảnh (PNG/JPEG/WebP/GIF)".to_string());
    }
    Ok(bytes)
}

/// Spec thẻ `"media-card"` cho renderer Canvas (theme Aurora): ảnh đã
/// vẽ làm ảnh chính + mô tả làm phụ đề + model làm nguồn. `image_path`
/// là đường dẫn file local đã tải về (renderer không tải HTTP).
pub fn ve_card_spec(prompt: &str, model: &str, image_path: &str) -> Value {
    let subtitle: String = prompt.chars().take(120).collect();
    json!({
        "type": "media-card",
        "title": "🎨 VẼ TRANH AI",
        "subtitle": subtitle,
        "imagePath": image_path,
        "source": model,
        "footer": "Gõ /vẽ <mô tả> để vẽ tiếp",
    })
}

/// Chạy /vẽ: kiểm tra nhanh → gọi API tạo ảnh → tải ảnh về.
/// - Không có mô tả / thiếu key / mô tả quá dài → text hướng dẫn.
/// - Tạo/tải ảnh lỗi → text lỗi ngắn.
/// - Được → bytes ảnh + mô tả + model (router ghi file tạm, vẽ thẻ
///   Canvas `media-card` rồi gửi — xem `Router::run_ve`).
pub async fn ve_run(http: &reqwest::Client, ai: &config::AiConfig, args: &[String]) -> VeOutcome {
    if let Some(text) = ve_precheck(ai, args) {
        return VeOutcome::Text(text);
    }
    let prompt = prompt_from_args(args);
    let url = match generate_image_url(
        http,
        ai.openai_api_key.trim(),
        ai.openai_base_url.trim(),
        &prompt,
    )
    .await
    {
        Ok(url) => url,
        Err(e) => return VeOutcome::Text(format!("❌ Không vẽ được lúc này: {}", truncate(&e, 600))),
    };
    match download_image(http, &url).await {
        Ok(bytes) => VeOutcome::Image {
            bytes,
            prompt,
            model: VE_IMAGE_MODEL.to_string(),
        },
        Err(e) => VeOutcome::Text(format!("❌ Không vẽ được lúc này: {}", truncate(&e, 600))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn ai_with_key(openai: &str) -> config::AiConfig {
        let mut ai = config::AiConfig::default();
        ai.openai_api_key = openai.to_string();
        ai
    }

    #[test]
    fn openai_images_body_dung_shape() {
        let body = openai_images_body("dall-e-3", "mèo phi hành gia", "1024x1024");
        assert_eq!(body["model"], "dall-e-3");
        assert_eq!(body["prompt"], "mèo phi hành gia");
        assert_eq!(body["n"], 1);
        assert_eq!(body["size"], "1024x1024");
    }

    #[test]
    fn parse_image_url_lay_data_dau_tien() {
        let v = json!({"data": [{"url": "https://example.com/a.png"}]});
        assert_eq!(parse_image_url(&v).unwrap(), "https://example.com/a.png");
        assert!(parse_image_url(&json!({"data": []})).is_err());
        assert!(parse_image_url(&json!({"data": [{"url": "   "}]})).is_err());
        // Model chỉ trả b64_json thì báo rõ, không bịa URL.
        assert!(parse_image_url(&json!({"data": [{"b64_json": "iVBOR..."}]})).is_err());
    }

    #[test]
    fn image_ext_from_magic_nhan_dung_dinh_dang() {
        assert_eq!(
            image_ext_from_magic(b"\x89PNG\r\n\x1a\nxxxx"),
            Some("png")
        );
        assert_eq!(image_ext_from_magic(b"\xff\xd8\xff\xe0xxxx"), Some("jpg"));
        assert_eq!(
            image_ext_from_magic(b"RIFFxxxxWEBPxxxx"),
            Some("webp")
        );
        assert_eq!(image_ext_from_magic(b"GIF89aXXXXXX"), Some("gif"));
        assert_eq!(image_ext_from_magic(b"<html>loi</html>"), None);
        assert_eq!(image_ext_from_magic(b""), None);
    }

    #[test]
    fn ve_card_spec_du_truong() {
        let spec = ve_card_spec("mèo phi hành gia", "dall-e-3", "/tmp/ve-1.png");
        assert_eq!(spec["type"], "media-card");
        assert_eq!(spec["title"], "🎨 VẼ TRANH AI");
        assert_eq!(spec["subtitle"], "mèo phi hành gia");
        assert_eq!(spec["imagePath"], "/tmp/ve-1.png");
        assert_eq!(spec["source"], "dall-e-3");
        assert_eq!(spec["footer"], "Gõ /vẽ <mô tả> để vẽ tiếp");
    }

    #[test]
    fn ve_precheck_thieu_mo_ta_thieu_key_qua_dai() {
        // Không có mô tả → hướng dẫn, không gọi mạng.
        assert_eq!(
            ve_precheck(&ai_with_key("sk-x"), &[]),
            Some(VE_USAGE.to_string())
        );
        // Chưa có key → 1 dòng nêu key + .env + restart.
        let t = ve_precheck(&ai_with_key(""), &["mèo".to_string()]).unwrap();
        assert!(t.contains("OPENAI_API_KEY"), "phải nêu key: {t}");
        assert!(t.contains(".env"), "phải nêu file .env: {t}");
        assert!(t.contains("restart"), "phải nêu restart bot: {t}");
        // Mô tả quá dài → báo rút ngắn.
        let long = "a".repeat(VE_MAX_PROMPT_CHARS + 1);
        let t = ve_precheck(&ai_with_key("sk-x"), &[long]).unwrap();
        assert!(t.contains("1000"), "phải nêu giới hạn: {t}");
        // Đủ điều kiện → None.
        assert_eq!(
            ve_precheck(&ai_with_key("sk-x"), &["mèo".to_string()]),
            None
        );
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|window| window == needle)
    }

    /// Server giả cho Images API: body JSON là template chứa `{port}`
    /// (thay bằng port thật của server khi trả POST, để URL ảnh trỏ về
    /// chính server này tại `/img.png`); chấp nhận request cho tới khi
    /// idle 500ms rồi dừng, trả về các request đã nhận.
    async fn run_mock_image_server(
        response_status: u16,
        response_body_template: &str,
    ) -> (String, tokio::task::JoinHandle<Vec<Vec<u8>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let template = response_body_template.to_string();
        let handle = tokio::spawn(async move {
            let mut requests = Vec::new();
            loop {
                let accepted = tokio::time::timeout(
                    Duration::from_millis(500),
                    listener.accept(),
                )
                .await;
                let Ok(Ok((mut socket, _))) = accepted else {
                    break;
                };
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
                let req_text = String::from_utf8_lossy(&request).to_string();
                // POST tạo ảnh → JSON (URL trỏ về /img.png của server
                // này); GET ảnh → bytes PNG giả (đủ magic header).
                let (resp_body, content_type): (Vec<u8>, &str) =
                    if req_text.contains("images/generations") {
                        let body = template
                            .replace("{port}", &addr.port().to_string());
                        (body.into_bytes(), "application/json")
                    } else {
                        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
                        png.extend_from_slice(b"fake-png-data");
                        (png, "image/png")
                    };
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len(),
                    status = response_status,
                );
                let mut full = response.into_bytes();
                full.extend_from_slice(&resp_body);
                let _ = socket.write_all(&full).await;
                let _ = socket.flush().await;
                requests.push(request);
            }
            requests
        });
        (
            format!("http://127.0.0.1:{}/v1", addr.port()),
            handle,
        )
    }

    #[tokio::test]
    async fn generate_image_url_gui_dung_header_va_body() {
        let img_url = "http://127.0.0.1:9/img.png";
        let (base, handle) = run_mock_image_server(
            200,
            &format!(r#"{{"data": [{{"url": "{img_url}"}}]}}"#),
        )
        .await;
        let http = reqwest::Client::new();
        let url = generate_image_url(&http, "test-key", &base, "mèo phi hành gia")
            .await
            .unwrap();
        assert_eq!(url, img_url);
        let requests = handle.await.unwrap();
        assert_eq!(requests.len(), 1);
        let request = String::from_utf8(requests[0].clone()).unwrap();
        assert!(request
            .to_lowercase()
            .contains("authorization: bearer test-key"));
        assert!(request.contains("dall-e-3"));
        assert!(request.contains("mèo phi hành gia"));
        assert!(request.contains("/images/generations"));
    }

    #[tokio::test]
    async fn generate_image_url_http_loi_bao_ro() {
        let (base, _handle) = run_mock_image_server(
            401,
            r#"{"error": {"message": "bad key"}}"#,
        )
        .await;
        let http = reqwest::Client::new();
        let err = generate_image_url(&http, "key-sai", &base, "mèo")
            .await
            .unwrap_err();
        assert!(err.contains("bad key"), "lỗi phải kèm message API: {err}");
    }

    #[tokio::test]
    async fn download_image_nhan_png() {
        // Server trả PNG giả cho mọi GET (mock images trả PNG khi
        // không phải POST generations) — dùng thẳng làm server ảnh.
        let (base, _handle) = run_mock_image_server(200, "{}").await;
        let http = reqwest::Client::new();
        let bytes = download_image(&http, &format!("{base}/img.png"))
            .await
            .unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[tokio::test]
    async fn ve_run_thieu_mo_ta_va_thieu_key_khong_goi_mang() {
        let http = reqwest::Client::new();
        // Không có mô tả → hướng dẫn, không gọi mạng.
        let out = ve_run(&http, &ai_with_key("sk-x"), &[]).await;
        assert!(matches!(out, VeOutcome::Text(t) if t.contains("Dùng: /vẽ")));
        // Không có key → 1 dòng hướng dẫn set key + restart.
        let out = ve_run(&http, &ai_with_key(""), &["mèo".to_string()]).await;
        match out {
            VeOutcome::Text(t) => {
                assert!(t.contains("OPENAI_API_KEY"), "phải nêu key: {t}");
                assert!(t.contains(".env"), "phải nêu file .env: {t}");
                assert!(t.contains("restart"), "phải nêu restart bot: {t}");
            }
            other => panic!("sai outcome khi thiếu key: {other:?}"),
        }
    }

    #[tokio::test]
    async fn ve_run_co_key_tra_anh() {
        // URL ảnh trong JSON trỏ về chính mock server (/img.png, port
        // thay qua template `{port}`) nên ve_run tải được bytes PNG
        // giả về làm ảnh.
        let (base, handle) = run_mock_image_server(
            200,
            r#"{"data": [{"url": "http://127.0.0.1:{port}/img.png"}]}"#,
        )
        .await;
        let mut ai = ai_with_key("sk-x");
        ai.openai_base_url = base;
        let http = reqwest::Client::new();
        let out = ve_run(&http, &ai, &["mèo phi hành gia".to_string()]).await;
        match out {
            VeOutcome::Image { bytes, prompt, model } => {
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                assert_eq!(prompt, "mèo phi hành gia");
                assert_eq!(model, "dall-e-3");
            }
            VeOutcome::Text(t) => panic!("phải ra ảnh, nhận text: {t}"),
        }
        let requests = handle.await.unwrap();
        assert_eq!(requests.len(), 2, "phải gọi tạo ảnh rồi tải ảnh");
        let post = String::from_utf8(requests[0].clone()).unwrap();
        assert!(post.contains("/images/generations"));
        let get = String::from_utf8(requests[1].clone()).unwrap();
        assert!(get.contains("GET /img.png"));
    }
}
