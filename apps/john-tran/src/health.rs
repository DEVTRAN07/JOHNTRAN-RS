// Health server tối thiểu cho Render/Koyeb: mở port ngay khi khởi động,
// trước cả login, để platform không kill container vì không mở port.
//   GET /health -> {"status":"ok","service":"john-tran","version":"1.2.0"}
//   GET /        -> trang trạng thái đơn giản
//   GET /qr     -> ảnh qr.png nếu có (để quét QR khi deploy cloud)
//   GET /panel  -> panel quản lý bot (crates/panel), kèm /panel/api/*
//   GET /paste  -> trạng thái kho paste riêng (JSON)
//   POST /paste -> lưu text, trả {"id","url"} (xem paste.rs)
//   GET /paste/{id} -> raw text đã lưu (chấp nhận hậu tố .txt)
// Không dùng axum để john-tran nhẹ; chỉ dùng tokio TcpListener.
// Panel gắn sau khi store đã tạo xong (main gọi set_panel); request
// /panel tới trước lúc đó trả 503.

use crate::paste::{decode_paste_body, PasteStore, PASTE_MAX_BYTES};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub struct HealthState {
    pub logged_in: AtomicBool,
    pub login_message: tokio::sync::RwLock<String>,
    pub qr_path: std::path::PathBuf,
    pub panel: tokio::sync::RwLock<Option<Arc<panel::PanelState>>>,
    /// Kho paste riêng (RAM-only) — dùng chung cho route /paste.
    pub paste: PasteStore,
}

impl HealthState {
    pub fn new(qr_path: std::path::PathBuf) -> Arc<Self> {
        Arc::new(Self {
            logged_in: AtomicBool::new(false),
            login_message: tokio::sync::RwLock::new("Đang khởi động...".to_string()),
            qr_path,
            panel: tokio::sync::RwLock::new(None),
            paste: PasteStore::new(),
        })
    }

    pub async fn set_panel(&self, panel: Arc<panel::PanelState>) {
        *self.panel.write().await = Some(panel);
    }
}

async fn write_response(
    socket: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = socket.write_all(resp.as_bytes()).await;
    let _ = socket.write_all(body).await;
}

/// Vị trí đầu tiên của `needle` trong `hay`, hoặc `None`.
fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `Content-Length` trong head request (không có → 0).
fn head_content_length(head: &[u8]) -> usize {
    let text = String::from_utf8_lossy(head);
    for line in text.lines().skip(1) {
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            return v.trim().parse().unwrap_or(0);
        }
    }
    0
}

/// Base URL để mint link paste: `[game] base_url` khi có (Funnel public,
/// giống link game web), mặc định `http://localhost:{port}`.
async fn paste_base_url(state: &Arc<HealthState>, port: u16) -> String {
    if let Some(ps) = state.panel.read().await.clone() {
        let base = ps.game_base_url();
        let base = base.trim().trim_end_matches('/');
        if !base.is_empty() {
            return base.to_string();
        }
    }
    format!("http://localhost:{port}")
}

/// Xử lý route paste riêng (xem `paste.rs`).
/// Trả (status line, content-type, body).
async fn handle_paste(
    state: &Arc<HealthState>,
    port: u16,
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
) -> (&'static str, &'static str, Vec<u8>) {
    const NOT_FOUND: &[u8] = b"Paste khong ton tai hoac da het han";
    if path == "/paste" {
        match method {
            "GET" => {
                let json = serde_json::json!({
                    "status": "ok",
                    "service": "paste",
                    "count": state.paste.len(),
                });
                ("200 OK", "application/json", json.to_string().into_bytes())
            }
            "POST" => match decode_paste_body(content_type, body) {
                Some(text) if !text.is_empty() => match state.paste.store(text) {
                    Ok(id) => {
                        let base = paste_base_url(state, port).await;
                        let json = serde_json::json!({
                            "id": id,
                            "url": format!("{base}/paste/{id}"),
                        });
                        ("200 OK", "application/json", json.to_string().into_bytes())
                    }
                    Err(e) => (
                        "413 Content Too Large",
                        "application/json",
                        format!("{{\"error\":\"too_large\",\"message\":\"{}\"}}", e.message())
                            .into_bytes(),
                    ),
                },
                _ => (
                    "400 Bad Request",
                    "application/json",
                    b"{\"error\":\"empty\"}".to_vec(),
                ),
            },
            _ => (
                "405 Method Not Allowed",
                "application/json",
                b"{\"error\":\"method\"}".to_vec(),
            ),
        }
    } else {
        if method != "GET" {
            return (
                "405 Method Not Allowed",
                "application/json",
                b"{\"error\":\"method\"}".to_vec(),
            );
        }
        let id = path.strip_prefix("/paste/").unwrap_or("");
        let id = id.strip_suffix(".txt").unwrap_or(id);
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return ("404 Not Found", "text/plain", NOT_FOUND.to_vec());
        }
        match state.paste.get(id) {
            Some(text) => ("200 OK", "text/plain; charset=utf-8", text.into_bytes()),
            None => ("404 Not Found", "text/plain", NOT_FOUND.to_vec()),
        }
    }
}

pub async fn start(port: u16, state: Arc<HealthState>) {
    let addr = format!("0.0.0.0:{port}");
    let listener = match TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[health] không bind được {addr}: {e}");
            return;
        }
    };
    println!("[health] listening on {addr}");
    loop {
        let (mut socket, _) = match listener.accept().await {
            Ok(s) => s,
            Err(_) => continue,
        };
        let state = state.clone();
        tokio::spawn(async move {
            // Đọc đủ request: head tới "\r\n\r\n" + đủ Content-Length byte
            // body. (Đọc 1 lần 8 KiB như cũ sẽ cắt body POST /paste dài
            // tới 1 MiB.) Vượt giới hạn → 413, không xử lý tiếp.
            let mut raw: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 8192];
            let mut oversized = false;
            loop {
                let n = match socket.read(&mut chunk).await {
                    Ok(n) => n,
                    Err(_) => return,
                };
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() > PASTE_MAX_BYTES + 16 * 1024 {
                    oversized = true;
                    break;
                }
                if let Some(he) = find_subslice(&raw, b"\r\n\r\n") {
                    let head_end = he + 4;
                    if raw.len() - head_end >= head_content_length(&raw[..he]) {
                        break;
                    }
                }
            }
            if oversized {
                write_response(
                    &mut socket,
                    "413 Content Too Large",
                    "application/json",
                    b"{\"error\":\"too_large\"}",
                )
                .await;
                return;
            }
            // Tách head/body; head chứa request line + header.
            let (head, body): (String, &[u8]) =
                match find_subslice(&raw, b"\r\n\r\n").map(|i| i + 4) {
                    Some(he) => (
                        String::from_utf8_lossy(&raw[..he]).into_owned(),
                        &raw[he..],
                    ),
                    None => (String::from_utf8_lossy(&raw).into_owned(), &[][..]),
                };
            let first_line = head.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("GET");
            let target = parts.next().unwrap_or("/");
            let (path, query) = match target.split_once('?') {
                Some((p, q)) => (p, q),
                None => (target, ""),
            };
            let auth: Option<String> = head.lines().find_map(|l| {
                l.strip_prefix("Authorization:")
                    .or_else(|| l.strip_prefix("authorization:"))
                    .map(|v| v.trim().to_string())
            });
            let content_type: String = head
                .lines()
                .find_map(|l| {
                    if l.len() > 13 && l[..13].eq_ignore_ascii_case("content-type:") {
                        Some(l[13..].trim().to_string())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();

            // /panel (không slash cuối) -> redirect 301 sang /panel/ để các
            // tham chiếu asset tương đối trong HTML phân giải đúng (RFC 3986:
            // từ /panel thì "panel.css" thành /panel.css ở root, health server
            // trả nhầm trang trạng thái text/html -> panel chỉ còn khung tĩnh,
            // CSS bị bỏ qua + JS lỗi cú pháp). Giữ query (?token=...) khi có.
            // NGOẠI LỆ: khi panel có token mà request chưa kèm token hợp lệ
            // thì trả thẳng form nhập token (401 HTML) qua đúng handler panel
            // chung, khỏi bắt client theo redirect mới thấy form — cả /panel
            // lẫn /panel/ đều trả form. Form tự chứa CSS/JS inline nên không
            // cần redirect để phân giải asset. Khi đã có token hợp lệ thì
            // vẫn 301 như cũ (trang panel cần asset tương đối).
            if path == "/panel" {
                if method == "GET" {
                    if let Some(ps) = state.panel.read().await.clone() {
                        if let Some(r) = panel::routes::handle_request(
                            method,
                            path,
                            query,
                            auth.as_deref(),
                            body,
                            &ps,
                        )
                        .await
                        {
                            if r.status == 401 {
                                write_response(
                                    &mut socket,
                                    r.status_line(),
                                    r.content_type,
                                    &r.body,
                                )
                                .await;
                                return;
                            }
                        }
                    }
                }
                let location = if query.is_empty() {
                    "/panel/".to_string()
                } else {
                    format!("/panel/?{query}")
                };
                let resp = format!(
                    "HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                return;
            }

            // Panel: /panel và /panel/api/* (chung cổng với health).
            if path == "/panel" || path.starts_with("/panel/") {
                let panel_state = state.panel.read().await.clone();
                let (status, content_type, body): (&str, &str, Vec<u8>) = match panel_state {
                    Some(ps) => match panel::routes::handle_request(
                        method,
                        path,
                        query,
                        auth.as_deref(),
                        body,
                        &ps,
                    )
                    .await
                    {
                        Some(r) => (r.status_line(), r.content_type, r.body),
                        None => (
                            "404 Not Found",
                            "text/plain",
                            b"Khong co route panel nay".to_vec(),
                        ),
                    },
                    None => (
                        "503 Service Unavailable",
                        "text/plain",
                        b"Panel chua khoi dong xong".to_vec(),
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                return;
            }

            // Game web: /game/* (trang + asset + API, chung cổng health).
            // Asset tĩnh ở root (/game.css, /game_shell.js, /game_tt.js)
            // cũng đi qua đây (trình duyệt phân giải tương đối từ /game).
            // Cùng mẫu /panel: PanelState chưa có thì 503.
            if path == "/game"
                || path.starts_with("/game/")
                || path == "/game.css"
                || path == "/game_shell.js"
                || path.starts_with("/game_")
            {
                let panel_state = state.panel.read().await.clone();
                let (status, content_type, body): (&str, &str, Vec<u8>) = match panel_state {
                    Some(ps) => match panel::routes::handle_game_request(
                        method, path, query, body, &ps,
                    )
                    .await
                    {
                        Some(r) => (r.status_line(), r.content_type, r.body),
                        None => (
                            "404 Not Found",
                            "text/plain",
                            b"Khong co route game nay".to_vec(),
                        ),
                    },
                    None => (
                        "503 Service Unavailable",
                        "text/plain",
                        b"Panel chua khoi dong xong".to_vec(),
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                return;
            }

            // Paste riêng: POST /paste (lưu) + GET /paste (trạng thái) +
            // GET /paste/{id} (đọc raw). Chung cổng health, không cần panel
            // (kho paste sống trong HealthState từ lúc khởi động).
            if path == "/paste" || path.starts_with("/paste/") {
                let (status, content_type, out) =
                    handle_paste(&state, port, method, path, &content_type, body).await;
                write_response(&mut socket, status, content_type, &out).await;
                return;
            }

            let (status, content_type, body): (&str, &str, Vec<u8>) = match path {
                "/health" => {
                    let logged_in = state.logged_in.load(Ordering::SeqCst);
                    let msg = state.login_message.read().await.clone();
                    let json = serde_json::json!({
                        "status": if logged_in { "ok" } else { "starting" },
                        "service": "john-tran",
                        "version": "1.2.0",
                        "logged_in": logged_in,
                        "login_message": msg,
                    });
                    ("200 OK", "application/json", json.to_string().into_bytes())
                }
                "/qr" => match tokio::fs::read(&state.qr_path).await {
                    Ok(bytes) => ("200 OK", "image/png", bytes),
                    Err(_) => (
                        "404 Not Found",
                        "text/plain",
                        b"QR chua co - bot dang cho login hoac da login xong".to_vec(),
                    ),
                },
                // Asset panel ở root: trình duyệt mở /panel (không slash cuối)
                // phân giải ref tương đối thành /panel.css, /panel.js ở root
                // (RFC 3986). Phục vụ đúng file tĩnh thay vì rơi xuống trang
                // trạng thái text/html bên dưới. File tĩnh công khai, không
                // cần token panel.
                "/panel.css" => (
                    "200 OK",
                    "text/css; charset=utf-8",
                    panel::page::CSS.as_bytes().to_vec(),
                ),
                "/panel.v4.css" => (
                    "200 OK",
                    "text/css; charset=utf-8",
                    panel::page::V4_CSS.as_bytes().to_vec(),
                ),
                "/panel.js" => (
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    panel::page::JS.as_bytes().to_vec(),
                ),
                _ => {
                    let logged_in = state.logged_in.load(Ordering::SeqCst);
                    let msg = state.login_message.read().await.clone();
                    let html = format!(
                        "<html><body><h1>JOHN TRAN BOT v1.2.0 (Rust)</h1><p>logged_in: {logged_in}</p><p>{msg}</p><p><a href=\"/health\">/health</a> | <a href=\"/qr\">/qr</a> | <a href=\"/panel\">/panel</a></p></body></html>"
                    );
                    ("200 OK", "text/html", html.into_bytes())
                }
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.write_all(&body).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    fn temp_panel_state(token: &str) -> (Arc<panel::PanelState>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "panel-health-test-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(store::Store::new_json(path.to_str().unwrap()));
        let ps = panel::PanelState::new(store, token.to_string(), "BOT".into(), "/".into(), 1, 0);
        (ps, path)
    }

    async fn raw_get(port: u16, target: &str) -> String {
        raw_req(port, "GET", target, "", "").await
    }

    async fn raw_req(
        port: u16,
        method: &str,
        target: &str,
        content_type: &str,
        body: &str,
    ) -> String {
        // Retry kết nối tới khi server nghe (start bind sau vài ms).
        let mut last_err = None;
        for _ in 0..100 {
            match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                Ok(mut s) => {
                    let ct = if content_type.is_empty() {
                        String::new()
                    } else {
                        format!("Content-Type: {content_type}\r\n")
                    };
                    let req = format!(
                        "{method} {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n{ct}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    s.write_all(req.as_bytes()).await.unwrap();
                    let mut buf = Vec::new();
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        s.read_to_end(&mut buf),
                    )
                    .await;
                    return String::from_utf8_lossy(&buf).into_owned();
                }
                Err(e) => {
                    last_err = Some(e);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
        panic!("khong ket noi duoc toi health server: {last_err:?}");
    }

    #[tokio::test]
    async fn paste_luu_va_doc_lai_qua_http() {
        let port = free_port();
        let state = HealthState::new(std::path::PathBuf::from("/tmp/qr-khong-co.png"));
        let server = tokio::spawn(start(port, state));
        // GET /paste: trạng thái kho (để /checkapi probe liveness).
        let resp = raw_get(port, "/paste").await;
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "GET /paste phai 200, nhan: {}",
            &resp[..resp.len().min(120)]
        );
        assert!(
            resp.contains("\"status\":\"ok\""),
            "GET /paste phai tra JSON ok"
        );
        // POST /paste: lưu text, trả JSON có id + url.
        let body = "const a = 1;\n// code test";
        let resp = raw_req(port, "POST", "/paste", "text/plain", body).await;
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "POST /paste phai 200, nhan: {}",
            &resp[..resp.len().min(200)]
        );
        let json_part = resp.split("\r\n\r\n").nth(1).unwrap_or("");
        let v: serde_json::Value =
            serde_json::from_str(json_part).expect("POST /paste phai tra JSON");
        let id = v
            .get("id")
            .and_then(|u| u.as_str())
            .expect("JSON phai co id")
            .to_string();
        let url = v
            .get("url")
            .and_then(|u| u.as_str())
            .expect("JSON phai co url")
            .to_string();
        assert!(url.ends_with(&format!("/paste/{id}")), "url phai chua id");
        // GET /paste/{id}: đọc lại đúng nội dung.
        let resp = raw_get(port, &format!("/paste/{id}")).await;
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "GET paste phai 200, nhan: {}",
            &resp[..resp.len().min(120)]
        );
        assert!(resp.ends_with(body), "noi dung doc lai phai khop");
        // Hau to .txt cung doc duoc.
        let resp = raw_get(port, &format!("/paste/{id}.txt")).await;
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "GET paste .txt phai 200"
        );
        // Id lạ → 404.
        let resp = raw_get(port, "/paste/khong-co-id-nay").await;
        assert!(
            resp.starts_with("HTTP/1.1 404"),
            "id la phai 404, nhan: {}",
            &resp[..resp.len().min(120)]
        );
        // POST rỗng → 400.
        let resp = raw_req(port, "POST", "/paste", "text/plain", "").await;
        assert!(
            resp.starts_with("HTTP/1.1 400"),
            "POST rong phai 400, nhan: {}",
            &resp[..resp.len().min(120)]
        );
        server.abort();
    }

    #[tokio::test]
    async fn panel_va_panel_slash_deu_tra_form_khi_co_token() {
        let port = free_port();
        let (ps, path) = temp_panel_state("secret123");
        let state = HealthState::new(std::path::PathBuf::from("/tmp/qr-khong-co.png"));
        state.set_panel(ps).await;
        let server = tokio::spawn(start(port, state));
        // Không token: cả /panel lẫn /panel/ đều trả form nhập token (HTML 401),
        // không phải 301 hay JSON/text 401.
        for target in ["/panel", "/panel/"] {
            let resp = raw_get(port, target).await;
            assert!(
                resp.starts_with("HTTP/1.1 401"),
                "{target} phai 401, nhan: {}",
                &resp[..resp.len().min(120)]
            );
            assert!(
                resp.contains("Content-Type: text/html"),
                "{target} phai tra HTML"
            );
            assert!(
                resp.contains("Panel token"),
                "{target} phai tra form nhap token"
            );
        }
        // Token đúng qua query: /panel/ trả trang panel 200.
        let resp = raw_get(port, "/panel/?token=secret123").await;
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "token dung phai 200, nhan: {}",
            &resp[..resp.len().min(120)]
        );
        // /panel kèm token đúng vẫn 301 sang /panel/ (giữ asset tương đối).
        let resp = raw_get(port, "/panel?token=secret123").await;
        assert!(
            resp.starts_with("HTTP/1.1 301"),
            "/panel co token phai 301"
        );
        assert!(
            resp.contains("Location: /panel/?token=secret123"),
            "301 phai giu query token"
        );
        // API không token vẫn trả JSON 401 (không đổi).
        let resp = raw_get(port, "/panel/api/bots").await;
        assert!(
            resp.starts_with("HTTP/1.1 401"),
            "API khong token phai 401"
        );
        assert!(
            resp.contains("Content-Type: application/json"),
            "API phai tra JSON"
        );
        server.abort();
        let _ = std::fs::remove_file(&path);
    }
}
