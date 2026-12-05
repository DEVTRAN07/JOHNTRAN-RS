//! jt-api — service API riêng của JOHNTRAN-RS (Tier 2).
//!
//! Chạy 1 cổng riêng (mặc định 8001), mọi máy bot chỉ cần trỏ `base_url`
//! về nó, không cài gì thêm trên từng máy bot. Server HTTP raw bằng
//! tokio TcpListener, theo mẫu `apps/john-tran/src/health.rs` (không
//! framework HTTP lạ, chỉ tokio + serde_json + reqwest đã có sẵn).
//!
//! Endpoints:
//! - `GET /` — trang giới thiệu + danh sách endpoint.
//! - `GET /health` — `{"ok":true}` (hợp đồng cho /checkapi, nhóm H).
//! - `GET /v1/models` + `POST /v1/chat/completions` — OpenAI-compat,
//!   proxy sang Ollama trên máy chủ này.
//! - `GET /dict?word=...` — từ điển Việt bundle kèm (Vi–Vi + Vi–Anh).
//! - `POST /tts` — giọng `say` macOS; không có `say` thì 501.
//! - `POST /paste` + `GET /p/:id` — paste RAM-only, id khó đoán, TTL.
//! - `GET /lyrics?track=...&artist=...` — LRCLIB (+ fallback lyrics.ovh)
//!   kèm cache local.
//! - `GET /files/...` — file tĩnh từ `JT_API_FILES_DIR` (chống traversal).
//!
//! Auth: nếu đặt `JT_API_KEY` thì các route ghi/AI (`/v1/*`, `POST /tts`,
//! `POST /paste`) yêu cầu header `Authorization: Bearer <key>`; các route
//! đọc công khai (`/health`, `/dict`, `/lyrics`, `/p/*`, `/files/*`) mở.

pub mod ai;
pub mod dict;
pub mod files;
pub mod lyrics;
pub mod paste;
pub mod tts;

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub host: String,
    pub api_key: String,
    pub ollama_url: String,
    pub model: String,
    pub public_url: String,
    pub files_dir: PathBuf,
    pub lyrics_cache_dir: PathBuf,
    pub paste_max_bytes: usize,
    pub paste_default_ttl_secs: u64,
    pub paste_max_ttl_secs: u64,
    pub paste_max_entries: usize,
}

impl Config {
    pub fn from_env() -> Self {
        let port = std::env::var("JT_API_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(8001);
        let paste_max_bytes = std::env::var("JT_API_PASTE_MAX_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1_048_576);
        Self {
            port,
            host: std::env::var("JT_API_HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
            api_key: std::env::var("JT_API_KEY").unwrap_or_default(),
            ollama_url: std::env::var("JT_API_OLLAMA_URL")
                .unwrap_or_else(|_| "http://localhost:11434".to_string()),
            model: std::env::var("JT_API_MODEL")
                .unwrap_or_else(|_| "qwen2.5:7b".to_string()),
            public_url: std::env::var("JT_API_PUBLIC_URL").unwrap_or_default(),
            files_dir: std::env::var("JT_API_FILES_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("data/jt-api-files")),
            lyrics_cache_dir: std::env::var("JT_API_LYRICS_CACHE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("data/jt-api-lyrics-cache")),
            paste_max_bytes,
            paste_default_ttl_secs: 86_400,
            paste_max_ttl_secs: 7 * 86_400,
            paste_max_entries: 1000,
        }
    }
}

pub struct AppState {
    pub cfg: Config,
    pub dict: dict::Dict,
    pub pastes: paste::PasteStore,
    pub http: reqwest::Client,
}

impl AppState {
    pub fn new(cfg: Config) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&cfg.files_dir);
        let _ = std::fs::create_dir_all(&cfg.lyrics_cache_dir);
        Arc::new(Self {
            pastes: paste::PasteStore::new(
                cfg.paste_max_entries,
                cfg.paste_default_ttl_secs,
                cfg.paste_max_ttl_secs,
            ),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(100))
                .build()
                .expect("reqwest client"),
            dict: dict::Dict::bundled(),
            cfg,
        })
    }
}

/// Request đã parse từ socket (server lo phần đọc socket, route() thuần).
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(|s| s.as_str())
    }
    pub fn query(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(|s| s.as_str())
    }
    pub fn json_body(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

pub struct Response {
    pub status: &'static str,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(status: &'static str, v: Value) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            body: serde_json::to_vec(&v).unwrap_or_default(),
        }
    }
    pub fn text(status: &'static str, s: &str) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8".to_string(),
            body: s.as_bytes().to_vec(),
        }
    }
    fn err(status: &'static str, error: &str, detail: &str) -> Self {
        Self::json(
            status,
            json!({"error": {"message": detail, "type": error}}),
        )
    }
}

pub fn url_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_query(q: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(url_decode(k), url_decode(v));
    }
    map
}

fn check_auth(state: &AppState, req: &Request) -> bool {
    if state.cfg.api_key.is_empty() {
        return true;
    }
    match req.header("authorization") {
        Some(h) => h.trim() == format!("Bearer {}", state.cfg.api_key),
        None => false,
    }
}

fn public_base(state: &AppState, req: &Request) -> String {
    if !state.cfg.public_url.is_empty() {
        return state.cfg.public_url.trim_end_matches('/').to_string();
    }
    match req.header("host") {
        Some(h) => format!("http://{h}"),
        None => format!("http://127.0.0.1:{}", state.cfg.port),
    }
}

const INDEX_HTML: &str = r#"<!DOCTYPE html><html lang="vi"><head><meta charset="utf-8"><title>jt-api</title></head><body>
<h1>jt-api — service API riêng của JOHNTRAN-RS</h1>
<ul>
<li>GET /health → {"ok":true}</li>
<li>GET /v1/models · POST /v1/chat/completions (OpenAI-compat → Ollama)</li>
<li>GET /dict?word=... (từ điển Việt–Việt + Việt–Anh)</li>
<li>POST /tts {"text": "..."} (say macOS; không có say → 501)</li>
<li>POST /paste {"text": "..."} · GET /p/:id</li>
<li>GET /lyrics?track=...&amp;artist=... [&amp;album=] [&amp;duration=]</li>
<li>GET /files/... (file tĩnh, chống path traversal)</li>
</ul>
<p>Xem apps/jt-api/README.md để biết env + cách trỏ bot vào.</p>
</body></html>"#;

/// Router thuần (không chạm socket) — test gọi trực tiếp hàm này.
pub async fn route(state: &AppState, req: Request) -> Response {
    let method = req.method.as_str();
    let path = req.path.as_str();

    // Route ghi/AI: cần Bearer nếu JT_API_KEY được đặt.
    let protected = path.starts_with("/v1/")
        || (method == "POST" && (path == "/tts" || path == "/paste"));
    if protected && !check_auth(state, &req) {
        return Response::err(
            "401 Unauthorized",
            "unauthorized",
            "thiếu hoặc sai Authorization: Bearer <JT_API_KEY>",
        );
    }

    match (method, path) {
        ("GET", "/") => Response {
            status: "200 OK",
            content_type: "text/html; charset=utf-8".to_string(),
            body: INDEX_HTML.as_bytes().to_vec(),
        },
        ("GET", "/health") => Response::json("200 OK", json!({"ok": true})),
        ("GET", "/v1/models") => Response::json("200 OK", ai::models_list(&state.cfg.model)),
        ("POST", "/v1/chat/completions") => handle_chat(state, &req).await,
        ("GET", "/dict") => {
            let Some(word) = req.query("word") else {
                return Response::err(
                    "400 Bad Request",
                    "invalid_request",
                    "thiếu ?word=... (vd: /dict?word=yêu)",
                );
            };
            match state.dict.lookup(word) {
                Some((w, vi, en)) => {
                    let mut v = json!({"word": w});
                    if let Some(d) = vi {
                        v["vi"] = json!(d);
                    }
                    if let Some(d) = en {
                        v["en"] = json!(d);
                    }
                    Response::json("200 OK", v)
                }
                None => Response::json(
                    "404 Not Found",
                    json!({
                        "error": "not_found",
                        "word": word,
                        "suggestions": state.dict.suggest(word, 5),
                    }),
                ),
            }
        }
        ("POST", "/tts") => {
            let Some(body) = req.json_body() else {
                return Response::err(
                    "400 Bad Request",
                    "invalid_request",
                    "body phải là JSON {\"text\": \"...\"}",
                );
            };
            let Some(text) = body.get("text").and_then(|t| t.as_str()) else {
                return Response::err(
                    "400 Bad Request",
                    "invalid_request",
                    "thiếu trường text",
                );
            };
            if text.trim().is_empty() {
                return Response::err("400 Bad Request", "invalid_request", "text rỗng");
            }
            let voice = body.get("voice").and_then(|v| v.as_str());
            let rate = body.get("rate").and_then(|v| v.as_u64()).map(|v| v as u32);
            match tts::synthesize(text, voice, rate).await {
                Ok(bytes) => Response {
                    status: "200 OK",
                    content_type: "audio/aiff".to_string(),
                    body: bytes,
                },
                Err(e) if e.starts_with("tts_unavailable:") => Response::json(
                    "501 Not Implemented",
                    json!({"error": "tts_unavailable", "detail": e}),
                ),
                Err(e) => Response::err("500 Internal Server Error", "tts_error", &e),
            }
        }
        ("POST", "/paste") => {
            if req.body.len() > state.cfg.paste_max_bytes {
                return Response::err(
                    "413 Payload Too Large",
                    "too_large",
                    &format!("paste tối đa {} bytes", state.cfg.paste_max_bytes),
                );
            }
            let text = match req.json_body() {
                Some(v) => v
                    .get("text")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string()),
                None => Some(String::from_utf8_lossy(&req.body).into_owned()),
            };
            let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
                return Response::err(
                    "400 Bad Request",
                    "invalid_request",
                    "body rỗng — gửi JSON {\"text\": \"...\"} hoặc text thường",
                );
            };
            let ttl = req
                .json_body()
                .and_then(|v| v.get("ttl_seconds").and_then(|t| t.as_u64()));
            let (id, expires_at) = state.pastes.save(text, ttl);
            let base = public_base(state, &req);
            Response::json(
                "200 OK",
                json!({"id": id, "url": format!("{base}/p/{id}"), "expires_at": expires_at}),
            )
        }
        ("GET", "/lyrics") => {
            let (Some(track), Some(artist)) = (req.query("track"), req.query("artist")) else {
                return Response::err(
                    "400 Bad Request",
                    "invalid_request",
                    "thiếu ?track=...&artist=... (vd: /lyrics?track=Yellow&artist=Coldplay)",
                );
            };
            let album = req.query("album").unwrap_or("");
            let duration = req.query("duration").unwrap_or("");
            match lyrics::fetch_lyrics(&state.cfg.lyrics_cache_dir, track, artist, album, duration)
                .await
            {
                Ok(Some(v)) => Response::json("200 OK", v),
                Ok(None) => Response::json(
                    "404 Not Found",
                    json!({"error": "not_found", "track": track, "artist": artist,
                           "detail": "không tìm thấy lời trên LRCLIB lẫn lyrics.ovh"}),
                ),
                Err(e) => Response::err("502 Bad Gateway", "upstream_error", &e),
            }
        }
        _ if method == "GET" && path.starts_with("/p/") => {
            let id = &path[3..];
            if id.is_empty() || id.contains('/') {
                return Response::text("404 Not Found", "paste khong ton tai");
            }
            match state.pastes.get(id) {
                Some(text) => Response::text("200 OK", &text),
                None => Response::text("404 Not Found", "paste khong ton tai hoac da het han"),
            }
        }
        _ if method == "GET" && path.starts_with("/files/") => {
            let rel = &path["/files/".len()..];
            match files::resolve(&state.cfg.files_dir, rel) {
                Some(p) => match tokio::fs::read(&p).await {
                    Ok(bytes) => Response {
                        status: "200 OK",
                        content_type: files::content_type_for(&p).to_string(),
                        body: bytes,
                    },
                    Err(_) => Response::text("404 Not Found", "file khong ton tai"),
                },
                None => Response::text("404 Not Found", "file khong ton tai"),
            }
        }
        _ => Response::text("404 Not Found", "khong co route nay"),
    }
}

async fn handle_chat(state: &AppState, req: &Request) -> Response {
    let Some(body) = req.json_body() else {
        return Response::err(
            "400 Bad Request",
            "invalid_request",
            "body phải là JSON OpenAI chat.completions",
        );
    };
    if body.get("stream").and_then(|s| s.as_bool()).unwrap_or(false) {
        return Response::err(
            "501 Not Implemented",
            "streaming_unsupported",
            "jt-api chưa hỗ trợ stream:true — gửi stream:false",
        );
    }
    let ollama_req = match ai::build_ollama_chat_request(&body, &state.cfg.model) {
        Ok(r) => r,
        Err(e) => return Response::err("400 Bad Request", "invalid_request", &e),
    };
    let model = ollama_req
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or(&state.cfg.model)
        .to_string();
    let url = format!("{}/api/chat", state.cfg.ollama_url.trim_end_matches('/'));
    let resp = state.http.post(&url).json(&ollama_req).send().await;
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            return Response::err(
                "502 Bad Gateway",
                "ollama_unavailable",
                &format!(
                    "không tới được Ollama tại {}: {e} — Ollama chỉ chạy trên MÁY CHỦ, \
                     kiểm tra `ollama serve` + `ollama pull {}` trên server",
                    state.cfg.ollama_url, model
                ),
            );
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let detail = resp.text().await.unwrap_or_default();
        if status.as_u16() == 404 {
            return Response::err(
                "502 Bad Gateway",
                "ollama_model_missing",
                &format!(
                    "Ollama chưa có model {model} — chạy trên SERVER: `ollama pull {model}`. Chi tiết: {detail}"
                ),
            );
        }
        return Response::err(
            "502 Bad Gateway",
            "ollama_error",
            &format!("Ollama trả {status}: {detail}"),
        );
    }
    match resp.json::<Value>().await {
        Ok(v) => Response::json("200 OK", ai::openai_response_from_ollama(&v, &model)),
        Err(e) => Response::err(
            "502 Bad Gateway",
            "ollama_error",
            &format!("Ollama trả JSON lỗi: {e}"),
        ),
    }
}

/// Server HTTP raw (theo mẫu health.rs): đọc request line + header +
/// body theo Content-Length, route, trả response rồi đóng kết nối.
pub async fn serve(state: Arc<AppState>) -> std::io::Result<()> {
    use tokio::net::TcpListener;

    let addr = format!("{}:{}", state.cfg.host, state.cfg.port);
    let listener = TcpListener::bind(&addr).await?;
    println!("[jt-api] listening on {addr} (model: {})", state.cfg.model);
    loop {
        let (socket, _) = listener.accept().await?;
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_conn(state, socket).await {
                eprintln!("[jt-api] conn error: {e}");
            }
        });
    }
}

async fn handle_conn(
    state: Arc<AppState>,
    mut socket: tokio::net::TcpStream,
) -> std::io::Result<()> {
    use tokio::io::AsyncReadExt;
    // Đọc tới hết header (giới hạn 64 KiB), rồi đọc tiếp body theo
    // Content-Length (giới hạn 4 MiB).
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 65_536 {
            return Ok(());
        }
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut body = buf[header_end + 4..].to_vec();
    let mut content_length = 0usize;
    let mut headers = HashMap::new();
    let mut lines = head.lines();
    let first_line = lines.next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if content_length > 4 * 1024 * 1024 {
        let resp = Response::err("413 Payload Too Large", "too_large", "body tối đa 4 MiB");
        write_response(&mut socket, &resp).await?;
        return Ok(());
    }
    while body.len() < content_length {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() > content_length + 8192 {
            break;
        }
    }
    body.truncate(content_length);
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), parse_query(q)),
        None => (target, HashMap::new()),
    };
    let req = Request { method, path, query, headers, body };
    let resp = route(&state, req).await;
    write_response(&mut socket, &resp).await?;
    Ok(())
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

async fn write_response(
    socket: &mut tokio::net::TcpStream,
    resp: &Response,
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.content_type,
        resp.body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(&resp.body).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn test_state() -> Arc<AppState> {
        let dir = std::env::temp_dir().join(format!(
            "jt-api-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut cfg = Config::from_env();
        cfg.files_dir = dir.join("files");
        cfg.lyrics_cache_dir = dir.join("lyrics");
        cfg.api_key = String::new();
        AppState::new(cfg)
    }

    fn get(path: &str) -> Request {
        let (p, q) = match path.split_once('?') {
            Some((p, q)) => (p, q),
            None => (path, ""),
        };
        Request {
            method: "GET".to_string(),
            path: p.to_string(),
            query: parse_query(q),
            headers: HashMap::new(),
            body: Vec::new(),
        }
    }

    #[tokio::test]
    async fn health_tra_ok_true() {
        let st = test_state();
        let r = route(&st, get("/health")).await;
        assert_eq!(r.status, "200 OK");
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v, json!({"ok": true}));
    }

    #[tokio::test]
    async fn dict_endpoint() {
        let st = test_state();
        let r = route(&st, get("/dict?word=y%C3%AAu")).await;
        assert_eq!(r.status, "200 OK");
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["word"], "yêu");
        assert!(v["vi"].as_str().unwrap().contains("tình cảm"));
        let r404 = route(&st, get("/dict?word=xyzabc-khong-co")).await;
        assert_eq!(r404.status, "404 Not Found");
        let r400 = route(&st, get("/dict")).await;
        assert_eq!(r400.status, "400 Bad Request");
    }

    #[tokio::test]
    async fn paste_luu_va_doc_lai() {
        let st = test_state();
        let mut h = HashMap::new();
        h.insert("host".to_string(), "127.0.0.1:8001".to_string());
        let req = Request {
            method: "POST".to_string(),
            path: "/paste".to_string(),
            query: HashMap::new(),
            headers: h,
            body: br#"{"text": "hello paste test"}"#.to_vec(),
        };
        let r = route(&st, req).await;
        assert_eq!(r.status, "200 OK");
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        let id = v["id"].as_str().unwrap().to_string();
        assert!(v["url"].as_str().unwrap().contains(&format!("/p/{id}")));
        let r2 = route(&st, get(&format!("/p/{id}"))).await;
        assert_eq!(r2.status, "200 OK");
        assert_eq!(String::from_utf8_lossy(&r2.body), "hello paste test");
        let r3 = route(&st, get("/p/000000000000000000000000")).await;
        assert_eq!(r3.status, "404 Not Found");
    }

    #[tokio::test]
    async fn auth_bat_khi_co_key() {
        let mut cfg = Config::from_env();
        cfg.api_key = "secret-key".to_string();
        let st = AppState::new(cfg);
        // /health mở, /v1/models không key -> 401, có key -> 200.
        assert_eq!(route(&st, get("/health")).await.status, "200 OK");
        assert_eq!(route(&st, get("/v1/models")).await.status, "401 Unauthorized");
        let mut req = get("/v1/models");
        req.headers.insert(
            "authorization".to_string(),
            "Bearer secret-key".to_string(),
        );
        assert_eq!(route(&st, req).await.status, "200 OK");
    }

    #[tokio::test]
    async fn chat_ollama_down_tra_502() {
        // Không có Ollama ở 127.0.0.1:9 -> phải 502 JSON, không crash.
        let mut cfg = Config::from_env();
        cfg.ollama_url = "http://127.0.0.1:9".to_string();
        let st = AppState::new(cfg);
        let req = Request {
            method: "POST".to_string(),
            path: "/v1/chat/completions".to_string(),
            query: HashMap::new(),
            headers: HashMap::new(),
            body: br#"{"messages":[{"role":"user","content":"hi"}]}"#.to_vec(),
        };
        let r = route(&st, req).await;
        assert_eq!(r.status, "502 Bad Gateway");
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["error"]["type"], "ollama_unavailable");
    }

    #[tokio::test]
    async fn server_socket_health_va_paste() {
        let st = test_state();
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut cfg = st.cfg.clone();
        cfg.port = port;
        cfg.host = "127.0.0.1".to_string();
        let st2 = AppState::new(cfg);
        let srv = tokio::spawn(serve(st2));
        // Đợi server nghe.
        let mut raw = String::new();
        for _ in 0..100 {
            if let Ok(mut s) =
                tokio::net::TcpStream::connect(("127.0.0.1", port)).await
            {
                s.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                s.read_to_string(&mut raw).await.unwrap();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(raw.contains("200 OK"), "health qua socket: {raw}");
        assert!(raw.contains(r#"{"ok":true}"#), "body: {raw}");
        srv.abort();
    }
}
