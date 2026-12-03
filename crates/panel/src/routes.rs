//! Điều phối HTTP cho panel — health server gọi `handle_request` với
//! method/path/query/header/body đã tách sẵn, nhận lại `Response` để ghi.
//! Trả `None` khi path không thuộc panel (health server tự xử route khác).
//!
//! Route theo đúng panel cũ của JS (`docs/panel.*` tại `c3e94d38^`):
//! trang tĩnh + `/panel/api/*` (bots, metrics, stats, master, commands,
//! database/health, recovery, errors, chat threads/messages/send/action,
//! group-commands, group-status, storage-status). Bot Rust chỉ chạy 1
//! tài khoản (`main`): tạo/xóa bot con và đổi auto-restart trả lỗi thành
//! thật, không giả vờ thành công.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::page;
use crate::PanelState;

/// Response HTTP tối giản cho health server ghi ra socket.
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Response {
    pub fn status_line(&self) -> &'static str {
        match self.status {
            200 => "200 OK",
            201 => "201 Created",
            400 => "400 Bad Request",
            401 => "401 Unauthorized",
            404 => "404 Not Found",
            405 => "405 Method Not Allowed",
            409 => "409 Conflict",
            410 => "410 Gone",
            413 => "413 Payload Too Large",
            500 => "500 Internal Server Error",
            502 => "502 Bad Gateway",
            503 => "503 Service Unavailable",
            _ => "200 OK",
        }
    }

    pub fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: value.to_string().into_bytes(),
        }
    }

    pub fn json_err(status: u16, msg: &str) -> Self {
        Self::json(status, json!({ "ok": false, "error": msg }))
    }

    pub fn html(status: u16, body: String) -> Self {
        Self {
            status,
            content_type: "text/html; charset=utf-8",
            body: body.into_bytes(),
        }
    }

    pub fn css(status: u16, body: &'static str) -> Self {
        Self {
            status,
            content_type: "text/css; charset=utf-8",
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn js(status: u16, body: &'static str) -> Self {
        Self {
            status,
            content_type: "text/javascript; charset=utf-8",
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn png(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: "image/png",
            body,
        }
    }
}

/// Lấy giá trị 1 tham số query (?a=1&b=2). Không giải mã % — token
/// panel là chuỗi đơn giản, không chứa ký tự đặc biệt.
pub(crate) fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

/// Bot Rust chỉ có 1 tài khoản, tên `main`. Tên khác → 404 như panel cũ
/// báo "Bot không tồn tại" (không giả vờ có bot con).
fn bot_exists(name: &str) -> bool {
    name == "main"
}

/// Đọc body JSON; sai định dạng → 400. Body >64KB → 413 (như server cũ).
fn parse_body(body: &[u8]) -> Result<Value, Response> {
    if body.len() > 64 * 1024 {
        return Err(Response::json_err(413, "Payload quá lớn"));
    }
    serde_json::from_slice(body).map_err(|_| Response::json_err(400, "JSON không hợp lệ"))
}

/// Thoát tiến trình sau 1s để supervisor kịp trả response: exit 2 =
/// supervisor restart bot, exit 0 = dừng hẳn.
fn exit_delayed(code: i32) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        std::process::exit(code);
    });
}

/// Xử lý 1 request panel. Trả None nếu path không bắt đầu bằng `/panel`.
pub async fn handle_request(
    method: &str,
    path: &str,
    query: &str,
    auth_header: Option<&str>,
    body: &[u8],
    state: &Arc<PanelState>,
) -> Option<Response> {
    if path != "/panel" && !path.starts_with("/panel/") {
        return None;
    }
    // Token (nếu có cấu hình) áp cho cả trang HTML lẫn API.
    if !state.check_token(query_param(query, "token"), auth_header) {
        if path == "/panel" || path == "/panel/" {
            return Some(Response::html(401, page::token_page().to_string()));
        }
        return Some(Response::json_err(
            401,
            "Cần token panel — đặt trong config.toml (panel.token) rồi mở /panel?token=...",
        ));
    }

    let rest = path.strip_prefix("/panel").unwrap_or("");
    match (method, rest) {
        // Trang tĩnh panel cũ.
        ("GET", "") | ("GET", "/") => Some(Response::html(200, page::PAGE.to_string())),
        ("GET", "/panel.css") => Some(Response::css(200, page::CSS)),
        ("GET", "/panel.v4.css") => Some(Response::css(200, page::V4_CSS)),
        ("GET", "/panel.js") => Some(Response::js(200, page::JS)),
        // Hệ thống (panel cũ).
        ("GET", "/api/bots") => Some(Response::json(200, state.bots_json().await)),
        ("POST", "/api/bots") => {
            let parsed = match parse_body(body) {
                Ok(v) => v,
                Err(r) => return Some(r),
            };
            let name = parsed.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let valid = !name.is_empty()
                && name.len() <= 32
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid {
                return Some(Response::json_err(
                    400,
                    "Tên bot chỉ được chứa chữ, số, gạch ngang, gạch dưới (tối đa 32 ký tự)",
                ));
            }
            Some(Response::json_err(
                400,
                "Bot Rust chỉ chạy 1 tài khoản — không tạo thêm bot con.",
            ))
        }
        ("GET", "/api/metrics") => Some(Response::json(200, state.metrics_json())),
        ("GET", "/api/stats") => Some(Response::json(200, state.stats_json().await)),
        ("GET", "/api/master") => Some(Response::json(200, state.master_json())),
        ("GET", "/api/commands") => Some(Response::json(200, state.commands_old_json())),
        ("GET", "/api/commands/status") => {
            Some(Response::json(200, state.commands_status_json()))
        }
        ("GET", "/api/database/health") => {
            Some(Response::json(200, state.database_status_json()))
        }
        ("GET", "/api/recovery") => Some(Response::json(200, state.recovery_json())),
        ("GET", "/api/errors") => Some(Response::json(200, state.errors_json())),
        // API cũ đã ngừng (panel cũ trả 410, giữ nguyên).
        ("GET", r) if r.starts_with("/api/groups/") && r.ends_with("/commands") => {
            Some(Response::json_err(
                410,
                "API cũ đã ngừng. Hãy dùng /api/chat/main/group-commands?gid=<id nhóm>",
            ))
        }
        // /api/bots/:name[/logs|qr|session] và action start/stop/restart.
        ("GET", r) if r.starts_with("/api/bots/") => {
            let segs: Vec<&str> = r
                .trim_start_matches("/api/bots/")
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            let Some(name) = segs.first().copied() else {
                return Some(Response::json_err(404, "Không có route panel này"));
            };
            if !bot_exists(name) {
                return Some(Response::json_err(
                    404,
                    &format!("Bot '{name}' không tồn tại"),
                ));
            }
            match segs.get(1).copied() {
                None => Some(Response::json(
                    200,
                    json!({ "bot": state.bot_enriched_json().await }),
                )),
                Some("logs") => {
                    let lines = query_param(query, "lines")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(240)
                        .clamp(1, 300);
                    Some(Response::json(200, state.bot_logs_json(lines)))
                }
                Some("qr") => match state.bot_qr_bytes() {
                    Some(bytes) => Some(Response::png(200, bytes)),
                    None => Some(Response::json_err(404, "Bot đã đăng nhập")),
                },
                Some("session") => Some(Response::json(200, state.bot_session_json())),
                Some(_) => Some(Response::json_err(404, "Không có route panel này")),
            }
        }
        ("POST", r) if r.starts_with("/api/bots/") => {
            let segs: Vec<&str> = r
                .trim_start_matches("/api/bots/")
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            let Some(name) = segs.first().copied() else {
                return Some(Response::json_err(404, "Không có route panel này"));
            };
            if !bot_exists(name) {
                return Some(Response::json_err(
                    404,
                    &format!("Bot '{name}' không tồn tại"),
                ));
            }
            match segs.get(1).copied() {
                Some("start") => Some(Response::json(200, json!({ "ok": true }))),
                Some("stop") => {
                    exit_delayed(0);
                    Some(Response::json(200, json!({ "ok": true })))
                }
                Some("restart") => {
                    exit_delayed(2);
                    Some(Response::json(200, json!({ "ok": true })))
                }
                _ => Some(Response::json_err(404, "Không có route panel này")),
            }
        }
        ("PATCH", r) | ("PUT", r) if r.starts_with("/api/bots/") => {
            let _ = r;
            Some(Response::json_err(
                405,
                "Không hỗ trợ đổi auto-restart qua panel trong bản Rust (supervisor tự restart khi bot thoát với mã 2).",
            ))
        }
        ("DELETE", r) if r.starts_with("/api/bots/") => {
            let _ = r;
            Some(Response::json_err(
                405,
                "Không thể xóa bot chính — bot Rust chỉ chạy 1 tài khoản.",
            ))
        }
        // /api/chat/:bot/* — proxy cũ gộp vào trong tiến trình bot đơn.
        ("GET", r) if r.starts_with("/api/chat/") => {
            let segs: Vec<&str> = r
                .trim_start_matches("/api/chat/")
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            let Some(name) = segs.first().copied() else {
                return Some(Response::json_err(400, "Thiếu tên bot"));
            };
            if !bot_exists(name) {
                return Some(Response::json_err(
                    404,
                    &format!("Bot '{name}' không tồn tại"),
                ));
            }
            match segs.get(1).copied() {
                Some("threads") => Some(Response::json(200, state.chat_threads_json().await)),
                Some("messages") => {
                    let Some(thread_id) = query_param(query, "threadId") else {
                        return Some(Response::json_err(400, "Thiếu threadId"));
                    };
                    let is_group = query_param(query, "type")
                        .and_then(|v| v.parse::<u8>().ok())
                        .unwrap_or(0)
                        == 1;
                    let _ = is_group; // tin gần đây không phân biệt loại thread.
                    let limit = query_param(query, "limit")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(60)
                        .clamp(1, 100);
                    Some(Response::json(
                        200,
                        state.chat_messages_old_json(thread_id, limit).await,
                    ))
                }
                Some("group-commands") => {
                    let Some(gid) = query_param(query, "gid") else {
                        return Some(Response::json_err(400, "Thiếu Group ID"));
                    };
                    match state.chat_group_commands_json(gid).await {
                        Ok(v) => Some(Response::json(200, v)),
                        Err(e) => Some(Response::json_err(500, &e)),
                    }
                }
                Some("group-status") => {
                    Some(Response::json(200, state.chat_group_status_json().await))
                }
                Some("storage-status") => {
                    Some(Response::json(200, state.chat_storage_status_json()))
                }
                Some("thread-info") => {
                    let Some(thread_id) = query_param(query, "threadId") else {
                        return Some(Response::json_err(400, "Thiếu threadId"));
                    };
                    let is_group = query_param(query, "type")
                        .and_then(|v| v.parse::<u8>().ok())
                        .unwrap_or(0)
                        == 1;
                    match state.chat_thread_info_json(thread_id, is_group).await {
                        Ok(v) => Some(Response::json(200, v)),
                        Err(e) => Some(Response::json_err(500, &e)),
                    }
                }
                Some("user-info") => {
                    let Some(uid) = query_param(query, "uid") else {
                        return Some(Response::json_err(400, "Thiếu uid"));
                    };
                    match state.chat_user_info_json(uid).await {
                        Ok(v) => Some(Response::json(200, v)),
                        Err(e) => Some(Response::json_err(500, &e)),
                    }
                }
                Some("admin-groups") => {
                    Some(Response::json(200, json!({ "groups": state.admin_groups().await })))
                }
                _ => Some(Response::json_err(404, "Không có route panel này")),
            }
        }
        ("POST", r) if r.starts_with("/api/chat/") => {
            let segs: Vec<&str> = r
                .trim_start_matches("/api/chat/")
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            let Some(name) = segs.first().copied() else {
                return Some(Response::json_err(400, "Thiếu tên bot"));
            };
            if !bot_exists(name) {
                return Some(Response::json_err(
                    404,
                    &format!("Bot '{name}' không tồn tại"),
                ));
            }
            match segs.get(1).copied() {
                Some("send") => {
                    let parsed = match parse_body(body) {
                        Ok(v) => v,
                        Err(r) => return Some(r),
                    };
                    let thread_id =
                        parsed.get("threadId").and_then(|v| v.as_str()).unwrap_or("");
                    let msg = parsed.get("msg").and_then(|v| v.as_str()).unwrap_or("");
                    if thread_id.is_empty() || msg.trim().is_empty() {
                        return Some(Response::json_err(400, "Thiếu threadId hoặc msg"));
                    }
                    let is_group = parsed
                        .get("type")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0)
                        == 1;
                    match state
                        .chat_send_styled(thread_id, is_group, msg.trim(), parsed.get("styles"))
                        .await
                    {
                        Ok(v) => Some(Response::json(200, v)),
                        Err(e) => Some(Response::json_err(500, &e)),
                    }
                }
                Some("toggle-admin-group") => {
                    let parsed = match parse_body(body) {
                        Ok(v) => v,
                        Err(r) => return Some(r),
                    };
                    let gid = parsed.get("gid").and_then(|v| v.as_str()).unwrap_or("");
                    if gid.is_empty() {
                        return Some(Response::json_err(400, "Thiếu gid"));
                    }
                    Some(Response::json(200, state.toggle_admin_group(gid).await))
                }
                Some("action") => {
                    let parsed = match parse_body(body) {
                        Ok(v) => v,
                        Err(r) => return Some(r),
                    };
                    let action = parsed.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    if action.is_empty() {
                        return Some(Response::json_err(400, "Thiếu action"));
                    }
                    let thread_id = parsed
                        .get("threadId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let uid = parsed.get("uid").and_then(|v| v.as_str());
                    let value = parsed.get("value").and_then(|v| v.as_str());
                    match state.chat_action(action, thread_id, uid, value).await {
                        Ok(v) => Some(Response::json(200, v)),
                        Err(e) => Some(Response::json_err(400, &e)),
                    }
                }
                Some("group-commands") => {
                    let Some(gid) = query_param(query, "gid") else {
                        return Some(Response::json_err(400, "Thiếu Group ID"));
                    };
                    let parsed = match parse_body(body) {
                        Ok(v) => v,
                        Err(r) => return Some(r),
                    };
                    let (status, v) = state.chat_group_commands_post(gid, &parsed).await;
                    Some(Response::json(status, v))
                }
                _ => Some(Response::json_err(404, "Không có route panel này")),
            }
        }
        _ => Some(Response::json_err(404, "Không có route panel này")),
    }
}

/// Xử lý 1 request game web (DESIGN.md §5): delegate sang
/// `game_api::handle_game_request` (trang + asset + API đủ 5 game).
/// Trả None khi path không thuộc game (health server tự xử route khác).
/// Auth bằng token game riêng (§4) — KHÔNG dùng token panel.
pub async fn handle_game_request(
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Arc<PanelState>,
) -> Option<Response> {
    crate::game_api::handle_game_request(method, path, query, body, state).await
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::PanelState;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn state_for_test(token: &str) -> Arc<PanelState> {
        let path = std::env::temp_dir().join(format!(
            "panel-routes-test-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(store::Store::new_json(path.to_str().unwrap()));
        PanelState::new(store, token.to_string(), "BOT".into(), "/".into(), 1, 0)
    }

    #[tokio::test]
    async fn route_la_tra_none() {
        let st = state_for_test("");
        assert!(handle_request("GET", "/health", "", None, &[], &st)
            .await
            .is_none());
        assert!(handle_request("GET", "/qr", "", None, &[], &st).await.is_none());
        assert!(handle_request("GET", "/", "", None, &[], &st).await.is_none());
    }

    #[tokio::test]
    async fn trang_chu_la_panel_cu() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("JOHNTRAN"));
        assert!(html.contains("Control Center"));
        // Bản thiết kế lại đã xóa: không còn khung tin chi tiết / feed.
        assert!(!html.contains("msg-card"), "còn sót khung tin bản mới");
        assert!(!html.contains("feedList"), "còn sót feed bản mới");
        assert!(!html.contains("/panel/api/recent"), "còn sót API feed bản mới");
        // Trang cũ gọi file tĩnh riêng + API cũ.
        assert!(html.contains("panel.js"));
        assert!(html.contains("panel.css"));
    }

    #[tokio::test]
    async fn file_tinh_tra_dung_loai() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/panel.css", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/css; charset=utf-8");
        let css = String::from_utf8(r.body).unwrap();
        assert!(css.contains("#d7b66a"), "thiếu accent vàng panel cũ");
        let r = handle_request("GET", "/panel/panel.v4.css", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.content_type, "text/css; charset=utf-8");
        let r = handle_request("GET", "/panel/panel.js", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/javascript; charset=utf-8");
        let js = String::from_utf8(r.body).unwrap();
        // JS cũ đã đấu về /panel: api base có /panel, vẫn gọi /api/bots.
        assert!(js.contains("/panel"), "JS chưa đấu về /panel");
        assert!(js.contains("/api/bots"), "JS thiếu gọi /api/bots");
        assert!(js.contains("jt_panel_url"));
        // Không còn nhắc Render env var.
        assert!(!js.contains("JT_PANEL__TOKEN"), "còn sót nhắc Render");
    }

    #[tokio::test]
    async fn asset_panel_phan_giai_dung_tu_slash_panel() {
        // Hồi quy lỗi panel chỉ hiện khung: trình duyệt mở /panel (không
        // slash cuối) phân giải ref tương đối theo RFC 3986 — "panel.css"
        // thành /panel.css ở root, health server trả nhầm trang trạng thái
        // text/html nên CSS bị bỏ qua + JS lỗi cú pháp, panel đứng yên ở
        // khung tĩnh "Đang tải dữ liệu". Test này mô phỏng đúng cách trình
        // duyệt phân giải: lấy HTML ở /panel, trích các ref asset .css/.js,
        // phân giải theo base /panel, rồi assert route phân giải được phục vụ
        // đúng loại (không phải None hay text/html).
        let st = state_for_test("");
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        let html = String::from_utf8(r.body).unwrap();
        // Ref trong HTML phải là tuyệt đối dưới /panel (không còn tương đối).
        assert!(html.contains("/panel/panel.css"), "thiếu ref tuyệt đối css");
        assert!(
            html.contains("/panel/panel.v4.css"),
            "thiếu ref tuyệt đối v4 css"
        );
        assert!(html.contains("/panel/panel.js"), "thiếu ref tuyệt đối js");
        assert!(!html.contains("href=\"panel.css\""), "còn ref tương đối css");
        assert!(
            !html.contains("href=\"panel.v4.css\""),
            "còn ref tương đối v4 css"
        );
        assert!(!html.contains("src=\"panel.js\""), "còn ref tương đối js");
        // Trích mọi href="/src=" rồi phân giải theo base "/panel".
        let mut refs: Vec<String> = Vec::new();
        for needle in ["href=\"", "src=\""] {
            let mut rest = html.as_str();
            while let Some(i) = rest.find(needle) {
                let after = &rest[i + needle.len()..];
                if let Some(end) = after.find('"') {
                    let v = &after[..end];
                    if v.ends_with(".css") || v.ends_with(".js") {
                        refs.push(v.to_string());
                    }
                    rest = &after[end + 1..];
                } else {
                    break;
                }
            }
        }
        assert!(!refs.is_empty(), "không trích được ref asset nào");
        for r in refs {
            // RFC 3986: base "/panel" không có slash cuối nên thư mục của nó
            // là "/", ref tương đối thành "/<ref>", ref tuyệt đối giữ nguyên.
            let resolved = if r.starts_with('/') {
                r.clone()
            } else {
                format!("/{r}")
            };
            let got = handle_request("GET", &resolved, "", None, &[], &st).await;
            assert!(
                got.is_some(),
                "asset {r} phân giải thành {resolved} nhưng không có route"
            );
            let got = got.unwrap();
            let want = if resolved.ends_with(".css") {
                "text/css; charset=utf-8"
            } else {
                "text/javascript; charset=utf-8"
            };
            assert_eq!(
                got.content_type, want,
                "asset {resolved} trả sai loại: {}",
                got.content_type
            );
        }
    }

    #[tokio::test]
    async fn api_bots_tra_1_bot() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/api/bots", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        let bots = v["bots"].as_array().unwrap();
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0]["name"], "main");
        assert_eq!(bots[0]["displayName"], "BOT");
        assert_eq!(bots[0]["status"], "waiting_login");
        assert_eq!(bots[0]["loginState"], "waiting_login");
        assert_eq!(v["master"]["botCount"], 1);
    }

    #[tokio::test]
    async fn api_metrics_tra_so_lieu_that() {
        let st = state_for_test("");
        st.note_command("menu", 12.0);
        st.note_command("menu", 8.0);
        let r = handle_request("GET", "/panel/api/metrics", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["today"]["commands"], 2);
        assert_eq!(v["today"]["errors"], 0);
        assert_eq!(v["topCommands"][0][0], "menu");
        assert_eq!(v["topCommands"][0][1], 2);
        assert_eq!(v["latency"]["count"], 2);
        assert_eq!(v["node"], "Rust");
        assert_eq!(v["database"]["driver"], "json");
    }

    #[tokio::test]
    async fn api_lenh_cu_tra_du() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/api/commands", "", None, &[], &st)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        // Kỳ vọng suy ra từ registry thật: panel liệt kê mọi lệnh trừ
        // "menu" (không thuộc nhóm nào). Không hardcode tổng — test cũ
        // assert 69 đã lệch khi registry thêm lệnh (add/get/mybank/tt).
        let expected = commands::admin::COMMAND_REGISTRY
            .iter()
            .filter(|m| m.name != "menu")
            .count() as u64;
        assert_eq!(v["total"], expected);
        let cmds = v["commands"].as_array().unwrap();
        assert_eq!(cmds.len(), expected as usize);
        // "menu" không thuộc nhóm nào nên không có trong danh sách.
        assert!(!cmds.iter().any(|c| c["name"] == "menu"));
        assert!(cmds.iter().any(|c| c["name"] == "gif"));
        assert!(!cmds[0]["category"].as_str().unwrap_or("").is_empty());
        assert!(v["folderCount"].as_u64().unwrap() > 0);
        // Mọi lệnh registry (trừ "menu") đều phải có mặt trong panel.
        for m in commands::admin::COMMAND_REGISTRY {
            if m.name == "menu" {
                continue;
            }
            assert!(
                cmds.iter().any(|c| c["name"] == m.name),
                "panel thieu lenh {}",
                m.name
            );
        }
        // Audit lệnh.
        let r = handle_request("GET", "/panel/api/commands/status", "", None, &[], &st)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["total"], expected);
        assert_eq!(
            v["ready"].as_u64().unwrap() + v["blocked"].as_u64().unwrap(),
            expected
        );
    }

    #[tokio::test]
    async fn token_bat_buoc_thi_chan_khong_token() {
        let st = state_for_test("secret123");
        // Không token → 401 cả HTML lẫn API.
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        let r = handle_request("GET", "/panel/api/bots", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        // Token đúng qua query → 200.
        let r = handle_request("GET", "/panel/api/bots", "token=secret123", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        // Token đúng qua header → 200.
        let r = handle_request(
            "GET",
            "/panel/api/bots",
            "",
            Some("Bearer secret123"),
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
    }

    #[tokio::test]
    async fn token_form_ca_panel_va_panel_slash() {
        let st = state_for_test("secret123");
        // Không token: cả /panel lẫn /panel/ đều trả form nhập token (HTML 401),
        // còn API vẫn trả JSON 401.
        for p in ["/panel", "/panel/"] {
            let r = handle_request("GET", p, "", None, &[], &st).await.unwrap();
            assert_eq!(r.status, 401, "{p} phai 401");
            assert_eq!(r.content_type, "text/html; charset=utf-8", "{p} phai tra HTML");
            let body = String::from_utf8_lossy(&r.body);
            assert!(body.contains("Panel token"), "{p} phai tra form nhap token");
        }
        let r = handle_request("GET", "/panel/api/bots", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(r.content_type, "application/json");
        assert!(serde_json::from_slice::<Value>(&r.body).is_ok());
    }

    #[tokio::test]
    async fn group_commands_du_21_anti_va_toggle() {
        let st = state_for_test("");
        let r = handle_request(
            "GET",
            "/panel/api/chat/main/group-commands",
            "gid=123456",
            None,
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["gid"], "123456");
        assert_eq!(v["botEnabled"], false);
        assert_eq!(v["antiFeatures"].as_object().unwrap().len(), 21);
        assert_eq!(v["antiFeatures"]["anti_link"], false);
        assert!(v["all"].as_array().unwrap().iter().any(|c| c == "menu"));
        // Bật bot cho nhóm.
        let r = handle_request(
            "POST",
            "/panel/api/chat/main/group-commands",
            "gid=123456",
            None,
            br#"{"botEnabled":true}"#,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["botEnabled"], true);
        // Bật 1 cờ anti.
        let r = handle_request(
            "POST",
            "/panel/api/chat/main/group-commands",
            "gid=123456",
            None,
            br#"{"antiFeature":"anti_link","enabled":true}"#,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["antiFeatures"]["anti_link"], true);
        // Tắt 1 lệnh.
        let r = handle_request(
            "POST",
            "/panel/api/chat/main/group-commands",
            "gid=123456",
            None,
            br#"{"command":"menu","enabled":false}"#,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert!(v["disabled"].as_array().unwrap().iter().any(|c| c == "menu"));
        // Lệnh không tồn tại → 404.
        let r = handle_request(
            "POST",
            "/panel/api/chat/main/group-commands",
            "gid=123456",
            None,
            br#"{"command":"khong_co","enabled":false}"#,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 404);
        // Thiếu gid → 400.
        let r = handle_request(
            "GET",
            "/panel/api/chat/main/group-commands",
            "",
            None,
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
    }

    #[tokio::test]
    async fn chat_threads_va_messages_theo_shape_cu() {
        let st = state_for_test("");
        // Tạo thread trong store trước (note_recent chỉ ghi bộ nhớ RAM).
        st.set_bot_enabled("123456", false).await.unwrap();
        st.note_recent("123456", true, "999", "hello");
        let r = handle_request("GET", "/panel/api/chat/main/threads", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["friends"]["total"], 0);
        assert_eq!(v["groups"]["total"], 1);
        assert_eq!(v["groups"]["list"][0]["gid"], "123456");
        assert_eq!(v["groups"]["list"][0]["botEnabled"], false);
        assert_eq!(v["groups"]["list"][0]["lastMessage"]["text"], "hello");
        assert!(v["adminGroups"].as_array().unwrap().is_empty());
        // Tin nhắn của thread.
        let r = handle_request(
            "GET",
            "/panel/api/chat/main/messages",
            "threadId=123456&type=1&limit=80",
            None,
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["text"], "hello");
        assert_eq!(msgs[0]["from"], "999");
        assert_eq!(msgs[0]["isSelf"], false);
        assert!(msgs[0]["ts"].as_u64().unwrap() > 0);
        assert_eq!(v["historyApi"], false);
        // Thiếu threadId → 400.
        let r = handle_request(
            "GET",
            "/panel/api/chat/main/messages",
            "",
            None,
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
    }

    #[tokio::test]
    async fn bot_khac_tra_404_va_tao_bot_bi_tu_choi() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/api/chat/khac/threads", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
        let r = handle_request("GET", "/panel/api/bots/khac", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
        let r = handle_request(
            "POST",
            "/panel/api/bots",
            "",
            None,
            br#"{"name":"phu"}"#,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
        // Xóa bot chính → 405.
        let r = handle_request("DELETE", "/panel/api/bots/main", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 405);
    }

    #[tokio::test]
    async fn api_he_thong_tra_shape_cu() {
        let st = state_for_test("");
        for (path, key) in [
            ("/panel/api/recovery", "status"),
            ("/panel/api/errors", "summary"),
            ("/panel/api/database/health", "driver"),
            ("/panel/api/master", "botCount"),
        ] {
            let r = handle_request("GET", path, "", None, &[], &st)
                .await
                .unwrap();
            assert_eq!(r.status, 200, "{path} phải 200");
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            assert!(!v[key].is_null(), "{path} thiếu {key}");
        }
        let r = handle_request(
            "GET",
            "/panel/api/chat/main/storage-status",
            "",
            None,
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["storage"]["driver"], "json");
        // API cũ đã ngừng → 410.
        let r = handle_request(
            "GET",
            "/panel/api/groups/123/commands",
            "",
            None,
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 410);
    }

    #[tokio::test]
    async fn route_khong_co_tra_404() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/api/khong-co", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
    }

    #[tokio::test]
    async fn game_tlmn_tat_thi_api_tu_choi() {
        // Tắt Tiến Lên trong store rồi mint token: action/state đều bị
        // từ chối với câu "đã tắt" (cùng luật với lệnh chat).
        let path = std::env::temp_dir().join(format!(
            "panel-tlmn-off-{}.json",
            std::process::id()
        ));
        let store = Arc::new(store::Store::new_json(path.to_str().unwrap()));
        let mut data = store::ThreadData::default();
        data.tlmn_enabled = Some(false);
        store::threads::set_data(&store, "t1", &data)
            .await
            .unwrap();
        let st = Arc::new(PanelState::new(store, "".to_string(), "BOT".into(), "/".into(), 1, 0));
        let token = games::game_token::mint_named("u1", "t1", "tlmn", "Quang");
        let body = serde_json::json!({"t": token, "action": "create", "args": []});
        let r = handle_game_request(
            "POST",
            "/game/api/tlmn/action",
            "",
            body.to_string().as_bytes(),
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert!(v["error"].as_str().unwrap_or("").contains("đã tắt"));
        // State lỗi trả 401 theo quy ước sẵn của route state (action lỗi trả 400).
        let r = handle_game_request(
            "GET",
            "/game/api/tlmn/state",
            &format!("t={token}"),
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 401);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert!(v["error"].as_str().unwrap_or("").contains("đã tắt"));
    }

    #[tokio::test]
    async fn game_khong_token_tra_401_co_huong_dan() {
        let st = state_for_test("");
        let r = handle_game_request("GET", "/game/tlmn", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("Link hết hạn"), "thieu huong dan lay link moi");
        assert!(html.contains("/tlmn"), "thieu lenh lay link moi");
        assert!(!html.contains("game_tlmn.js"), "trang loi khong can JS game");
        // Game không tồn tại → 404.
        let r = handle_game_request("GET", "/game/khong-co", "t=x", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
        // Không phải route game → None.
        assert!(handle_game_request("GET", "/health", "", &[], &st)
            .await
            .is_none());
    }

    #[tokio::test]
    async fn game_asset_tinh_tra_dung_loai_khong_can_token() {
        let st = state_for_test("");
        for (path, ctype, needle) in [
            ("/game.css", "text/css; charset=utf-8", "#0a0f1a"),
            ("/game_shell.js", "text/javascript; charset=utf-8", "GameShell"),
            ("/game_tlmn.js", "text/javascript; charset=utf-8", "myHand"),
        ] {
            let r = handle_game_request("GET", path, "", &[], &st)
                .await
                .unwrap();
            assert_eq!(r.status, 200, "{path} phai 200");
            assert_eq!(r.content_type, ctype, "{path} sai loai");
            assert!(
                String::from_utf8_lossy(&r.body).contains(needle),
                "{path} thieu {needle}"
            );
        }
        // Cây gộp có đủ 5 game: asset game khác cũng 200.
        let r = handle_game_request("GET", "/game_tt.js", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/javascript; charset=utf-8");
        assert!(!r.body.is_empty());
    }

    #[tokio::test]
    async fn game_tlmn_mo_ban_qua_api() {
        let st = state_for_test("");
        let token = games::game_token::mint_named("u1", "t1", "tlmn", "Quang");
        // Trang game với token đúng → 200 + shell đủ asset.
        let r = handle_game_request("GET", "/game/tlmn", &format!("t={token}"), &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("/game.css"));
        assert!(html.contains("/game_shell.js"));
        assert!(html.contains("/game_tlmn.js"));
        assert!(html.contains(&token));
        // Action không token → lỗi, không mở bàn.
        let body = serde_json::json!({"t": "sai", "action": "create", "args": []});
        let r = handle_game_request(
            "POST",
            "/game/api/tlmn/action",
            "",
            body.to_string().as_bytes(),
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
        // Action create → bàn chờ, chủ phòng là người mint token.
        let body = serde_json::json!({"t": token, "action": "create", "args": []});
        let r = handle_game_request(
            "POST",
            "/game/api/tlmn/action",
            "",
            body.to_string().as_bytes(),
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["state"]["room"]["status"], "waiting");
        assert_eq!(v["state"]["room"]["ownerId"], "u1");
        assert_eq!(v["state"]["room"]["players"][0]["name"], "Quang");
        // State polling → cùng bàn chờ.
        let r = handle_game_request(
            "GET",
            "/game/api/tlmn/state",
            &format!("t={token}"),
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["state"]["room"]["status"], "waiting");
        // Token game khác không mở được tlmn.
        let other = games::game_token::mint_named("u1", "t1", "caro", "Quang");
        let r = handle_game_request("GET", "/game/tlmn", &format!("t={other}"), &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
    }
    // ── Sâm Lốc (port từ sam-b, đã sửa cho cây gộp) ──

    fn sam_token(uid: &str, thread: &str) -> String {
        games::game_token::mint(uid, thread, "sam")
    }

    fn body_json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
    }

    #[tokio::test]
    async fn game_page_sam_token_dung_tra_html() {
        let st = state_for_test("");
        let thread = format!("t-game-page-{}", std::process::id());
        let tok = sam_token("u1", &thread);
        let r = handle_game_request("GET", "/game/sam", &format!("t={tok}"), &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("Sâm Lốc"), "{html}");
        assert!(html.contains("/game.css"), "{html}");
        assert!(html.contains("/game_sam.js"), "{html}");
        // Trang gộp NHÚNG token (tlmn/tt cần) — khác sam-b gốc (token chỉ
        // trong URL); trang chỉ phục vụ người cầm token hợp lệ.
        assert!(html.contains(&tok), "trang gộp phải nhúng token: {html}");
    }

    #[tokio::test]
    async fn game_page_token_sai_tra_401() {
        let st = state_for_test("");
        let r = handle_game_request("GET", "/game/sam", "t=sai", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("Link hết hạn"), "{html}");
        // Token đúng game khác vẫn sai cho /game/sam.
        let thread = format!("t-game-page-401-{}", std::process::id());
        let tok = games::game_token::mint("u1", &thread, "caro");
        let r = handle_game_request("GET", "/game/sam", &format!("t={tok}"), &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
    }

    #[tokio::test]
    async fn game_asset_khong_can_token_va_game_tt_200() {
        let st = state_for_test("");
        let r = handle_game_request("GET", "/game.css", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/css; charset=utf-8");
        assert!(r.body.len() < 60_000, "game.css phải <60KB");
        let r = handle_game_request("GET", "/game_shell.js", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let r = handle_game_request("GET", "/game_sam.js", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/javascript; charset=utf-8");
        // Cây gộp có đủ 5 game: asset tt cũng 200, trang tt token sai → 401.
        let r = handle_game_request("GET", "/game_tt.js", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let r = handle_game_request("GET", "/game/tt", "t=x", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
    }

    #[tokio::test]
    async fn game_api_sam_go_join_start_roi_state() {
        // Ví test riêng (file tạm) — không ghi data/tlmn_wallet.json thật.
        // Phải đặt trước lần dùng ví đầu tiên trong process test này.
        std::env::set_var(
            "TLMN_WALLET_FILE",
            std::env::temp_dir()
                .join(format!("panel-game-sam-wallet-{}.json", std::process::id()))
                .to_str()
                .unwrap()
                .to_string(),
        );
        let st = state_for_test("");
        let thread = format!("t-game-api-sam-{}", std::process::id());
        let tok1 = sam_token("u1", &thread);
        let tok2 = sam_token("u2", &thread);
        // go: mở bàn mới.
        let body = body_json(&format!(
            r#"{{"t":"{tok1}","action":"go","args":[],"name":"An"}}"#
        ));
        let r = handle_game_request("POST", "/game/api/sam/action", "", body.to_string().as_bytes(), &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["state"]["room"]["status"], "waiting", "{v}");
        assert_eq!(v["state"]["room"]["players"][0]["name"], "An", "{v}");
        assert_eq!(v["state"]["is_owner"], true, "{v}");
        let room_id = v["state"]["room"]["id"].as_str().unwrap().to_string();
        assert_eq!(room_id.len(), 5, "mã bàn 5 chữ số: {room_id}");
        // join: người thứ 2 vào đúng mã bàn.
        let body = body_json(&format!(
            r#"{{"t":"{tok2}","action":"join","args":["{room_id}"],"name":"Bình"}}"#
        ));
        let r = handle_game_request("POST", "/game/api/sam/action", "", body.to_string().as_bytes(), &st)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["state"]["room"]["players"].as_array().unwrap().len(), 2, "{v}");
        // state polling: thấy cùng bàn, không lộ bài người khác.
        let r = handle_game_request("GET", "/game/api/sam/state", &format!("t={tok1}"), &[], &st)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["state"]["room"]["id"], room_id, "{v}");
        assert_eq!(v["state"]["my_hand"].as_array().unwrap().len(), 0, "{v}");
        // start: đếm ngược 10s (ví mặc định 100.000 xu đủ cược).
        let body = body_json(&format!(r#"{{"t":"{tok1}","action":"start","args":[]}}"#));
        let r = handle_game_request("POST", "/game/api/sam/action", "", body.to_string().as_bytes(), &st)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert!(
            v["state"]["room"]["countdown_secs"].as_u64().unwrap_or(0) > 0,
            "start phải đếm ngược: {v}"
        );
        // action lạ → 400; token sai → 401.
        let body = body_json(&format!(r#"{{"t":"{tok1}","action":"danh-bai","args":[]}}"#));
        let r = handle_game_request("POST", "/game/api/sam/action", "", body.to_string().as_bytes(), &st)
            .await
            .unwrap();
        assert_eq!(r.status, 400);
        let body = body_json(r#"{"t":"sai","action":"go","args":[]}"#);
        let r = handle_game_request("POST", "/game/api/sam/action", "", body.to_string().as_bytes(), &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
    }
}
