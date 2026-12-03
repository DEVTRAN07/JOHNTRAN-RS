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
use tokio::net::{TcpListener, TcpStream};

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
        // Retry kết nối tới khi server nghe (start bind sau vài ms).
        let mut last_err = None;
        for _ in 0..100 {
            match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                Ok(mut s) => {
                    let req = format!(
                        "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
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
