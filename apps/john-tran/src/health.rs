// Health server tối thiểu cho Render/Koyeb: mở port ngay khi khởi động,
// trước cả login, để platform không kill container vì không mở port.
//   GET /health -> {"status":"ok","service":"john-tran","version":"1.2.0"}
//   GET /        -> trang trạng thái đơn giản
//   GET /qr     -> ảnh qr.png nếu có (để quét QR khi deploy cloud)
//   GET /panel  -> panel quản lý bot (crates/panel), kèm /panel/api/*
// Không dùng axum để john-tran nhẹ; chỉ dùng tokio TcpListener.
// Panel gắn sau khi store đã tạo xong (main gọi set_panel); request
// /panel tới trước lúc đó trả 503.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub struct HealthState {
    pub logged_in: AtomicBool,
    pub login_message: tokio::sync::RwLock<String>,
    pub qr_path: std::path::PathBuf,
    pub panel: tokio::sync::RwLock<Option<Arc<panel::PanelState>>>,
}

impl HealthState {
    pub fn new(qr_path: std::path::PathBuf) -> Arc<Self> {
        Arc::new(Self {
            logged_in: AtomicBool::new(false),
            login_message: tokio::sync::RwLock::new("Đang khởi động...".to_string()),
            qr_path,
            panel: tokio::sync::RwLock::new(None),
        })
    }

    pub async fn set_panel(&self, panel: Arc<panel::PanelState>) {
        *self.panel.write().await = Some(panel);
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
            let mut buf = [0u8; 8192];
            let n = match socket.read(&mut buf).await {
                Ok(n) => n,
                Err(_) => return,
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            // Tách head/body; head chứa request line + header.
            let (head, body) = match req.split_once("\r\n\r\n") {
                Some((h, b)) => (h, b.as_bytes()),
                None => (req.as_ref(), &[][..]),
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

            // /panel (không slash cuối) -> redirect 301 sang /panel/ để các
            // tham chiếu asset tương đối trong HTML phân giải đúng (RFC 3986:
            // từ /panel thì "panel.css" thành /panel.css ở root, health server
            // trả nhầm trang trạng thái text/html -> panel chỉ còn khung tĩnh,
            // CSS bị bỏ qua + JS lỗi cú pháp). Giữ query (?token=...) khi có.
            if path == "/panel" {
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
