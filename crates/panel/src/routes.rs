//! Điều phối HTTP cho panel — health server gọi `handle_request` với
//! method/path/query/header/body đã tách sẵn, nhận lại `Response` để ghi.
//! Trả `None` khi path không thuộc panel (health server tự xử route khác).

use std::sync::Arc;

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
            400 => "400 Bad Request",
            401 => "401 Unauthorized",
            404 => "404 Not Found",
            500 => "500 Internal Server Error",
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
        Self::json(status, json!({ "error": msg }))
    }

    pub fn html(status: u16, body: String) -> Self {
        Self {
            status,
            content_type: "text/html; charset=utf-8",
            body: body.into_bytes(),
        }
    }
}

/// Lấy giá trị 1 tham số query (?a=1&b=2). Không giải mã % — token
/// panel là chuỗi đơn giản, không chứa ký tự đặc biệt.
fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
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
        if path == "/panel" {
            return Some(Response::html(401, page::token_page().to_string()));
        }
        return Some(Response::json_err(
            401,
            "Cần token panel — đặt trong config.yml (panel.token) rồi mở /panel?token=...",
        ));
    }

    let rest = path.strip_prefix("/panel").unwrap_or("");
    match (method, rest) {
        ("GET", "") | ("GET", "/") => Some(Response::html(200, page::PAGE.to_string())),
        ("GET", "/api/status") => Some(Response::json(200, state.status_json().await)),
        ("GET", "/api/commands") => Some(Response::json(200, state.commands_json())),
        ("GET", "/api/groups") => Some(Response::json(200, state.groups_json().await)),
        ("GET", "/api/profile") => Some(Response::json(200, state.profile_json().await)),
        ("GET", "/api/system") => Some(Response::json(200, state.system_json())),
        ("GET", "/api/logs") => {
            let lines = query_param(query, "lines")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(100)
                .clamp(1, 300);
            Some(Response::json(200, state.logs_json(lines)))
        }
        // Feed tin nhắn gần đây từ tất cả nhóm (mới nhất trước) — trang
        // chính hiển thị mỗi tin là 1 khung chi tiết riêng.
        ("GET", "/api/recent") => {
            let limit = query_param(query, "limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(30)
                .clamp(1, 100);
            Some(Response::json(200, state.recent_feed_json(limit).await))
        }
        ("GET", r) if r.starts_with("/api/groups/") => {
            let id = r.trim_start_matches("/api/groups/");
            if id.contains('/') || id.is_empty() {
                return Some(Response::json_err(404, "Không có route panel này"));
            }
            match state.group_detail_json(id).await {
                Some(v) => Some(Response::json(200, v)),
                None => Some(Response::json_err(500, "Không đọc được dữ liệu nhóm")),
            }
        }
        ("POST", r) if r.starts_with("/api/groups/") && r.ends_with("/anti") => {
            let id = r
                .trim_start_matches("/api/groups/")
                .trim_end_matches("/anti")
                .trim_end_matches('/');
            let parsed: Value = match serde_json::from_slice(body) {
                Ok(v) => v,
                Err(_) => return Some(Response::json_err(400, "Body phải là JSON")),
            };
            let key = parsed.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let enabled = parsed.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            if id.is_empty() || key.is_empty() {
                return Some(Response::json_err(400, "Thiếu thread_id hoặc key"));
            }
            match state.set_anti(id, key, enabled).await {
                Ok(v) => Some(Response::json(200, v)),
                Err(e) => Some(Response::json_err(400, &e)),
            }
        }
        ("POST", r) if r.starts_with("/api/groups/") && r.ends_with("/bot") => {
            let id = r
                .trim_start_matches("/api/groups/")
                .trim_end_matches("/bot")
                .trim_end_matches('/');
            let parsed: Value = match serde_json::from_slice(body) {
                Ok(v) => v,
                Err(_) => return Some(Response::json_err(400, "Body phải là JSON")),
            };
            let enabled = parsed.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            if id.is_empty() {
                return Some(Response::json_err(400, "Thiếu thread_id"));
            }
            match state.set_bot_enabled(id, enabled).await {
                Ok(v) => Some(Response::json(200, v)),
                Err(e) => Some(Response::json_err(400, &e)),
            }
        }
        ("GET", r) if r.starts_with("/api/threads/") && r.ends_with("/messages") => {
            let id = r
                .trim_start_matches("/api/threads/")
                .trim_end_matches("/messages")
                .trim_end_matches('/');
            let limit = query_param(query, "limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(80)
                .clamp(1, 100);
            if id.is_empty() {
                return Some(Response::json_err(400, "Thiếu thread_id"));
            }
            Some(Response::json(
                200,
                state.thread_messages_json(id, limit).await,
            ))
        }
        ("POST", r) if r.starts_with("/api/threads/") && r.ends_with("/send") => {
            let id = r
                .trim_start_matches("/api/threads/")
                .trim_end_matches("/send")
                .trim_end_matches('/');
            let parsed: Value = match serde_json::from_slice(body) {
                Ok(v) => v,
                Err(_) => return Some(Response::json_err(400, "Body phải là JSON")),
            };
            let msg = parsed.get("msg").and_then(|v| v.as_str()).unwrap_or("").trim();
            let is_group = parsed
                .get("is_group")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if id.is_empty() || msg.is_empty() {
                return Some(Response::json_err(400, "Thiếu thread_id hoặc nội dung tin"));
            }
            match state.send_message(id, is_group, msg).await {
                Ok(v) => Some(Response::json(200, v)),
                Err(e) => Some(Response::json_err(400, &e)),
            }
        }
        _ => Some(Response::json_err(404, "Không có route panel này")),
    }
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
        let st = PanelState::new(store, token.to_string(), "BOT".into(), "/".into(), 1, 0);
        st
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
    async fn trang_chu_tra_html_va_status_tra_json() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("JOHNTRAN"));
        assert!(html.contains("/panel/api/status"));

        let r = handle_request("GET", "/panel/api/status", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["version"], "4.0.0");
        assert_eq!(v["logged_in"], false);
    }

    #[tokio::test]
    async fn trang_chat_co_khung_rieng_tung_nguoi() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        let html = String::from_utf8(r.body).unwrap();
        // Mỗi tin là 1 khung riêng: bot lệch phải nền Aurora, người khác lệch trái.
        assert!(html.contains("msg-self"), "thiếu khung tin của bot");
        assert!(html.contains("msg-other"), "thiếu khung tin của người khác");
        assert!(html.contains("msg-head"), "thiếu đầu khung (tên + giờ)");
    }

    #[tokio::test]
    async fn trang_chinh_co_feed_tin_nhan_tung_khung() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        let html = String::from_utf8(r.body).unwrap();
        // Trang chính: mỗi tin là 1 khung chi tiết riêng.
        assert!(html.contains("msg-card"), "thiếu khung tin chi tiết trang chính");
        assert!(html.contains("feedList"), "thiếu danh sách feed tin nhắn");
        assert!(html.contains("/panel/api/recent"), "trang chính chưa gọi API feed");
    }

    #[tokio::test]
    async fn api_recent_tra_feed_tung_tin_1_khung() {
        let st = state_for_test("");
        st.note_recent("123456", true, "999", "/menu");
        st.note_recent("123456", true, "111", "hello");
        st.note_command_for_message("123456", "999", "/menu", "menu", 12.34);
        let r = handle_request("GET", "/panel/api/recent", "limit=10", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        // Mới nhất trước.
        assert_eq!(msgs[0]["text"], "hello");
        assert_eq!(msgs[0]["kind"], "text");
        assert_eq!(msgs[1]["text"], "/menu");
        assert_eq!(msgs[1]["kind"], "command");
        assert_eq!(msgs[1]["command"], "menu");
        assert_eq!(msgs[1]["latency_ms"], 12.3);
        // Chưa tra được tên nhóm (không có bot login) → null, frontend
        // hiện group ID thay thế.
        assert!(msgs[1]["group_name"].is_null());
    }

    #[tokio::test]
    async fn api_lenh_tra_du_64() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/api/commands", "", None, &[], &st)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["total"], 64);
    }

    #[tokio::test]
    async fn token_bat_buoc_thi_chan_khong_token() {
        let st = state_for_test("secret123");
        // Không token → 401 cả HTML lẫn API.
        let r = handle_request("GET", "/panel", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        let r = handle_request("GET", "/panel/api/status", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        // Token đúng qua query → 200.
        let r = handle_request("GET", "/panel/api/status", "token=secret123", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        // Token đúng qua header → 200.
        let r = handle_request(
            "GET",
            "/panel/api/status",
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
    async fn toggle_anti_qua_api() {
        let st = state_for_test("");
        let body = br#"{"key":"anti_link","enabled":true}"#;
        let r = handle_request(
            "POST",
            "/panel/api/groups/123456/anti",
            "",
            None,
            body,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["enabled"], true);
        // Key lạ → 400.
        let body = br#"{"key":"khong_co","enabled":true}"#;
        let r = handle_request(
            "POST",
            "/panel/api/groups/123456/anti",
            "",
            None,
            body,
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
        // Body không phải JSON → 400.
        let r = handle_request(
            "POST",
            "/panel/api/groups/123456/anti",
            "",
            None,
            b"khong-phai-json",
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
    }

    #[tokio::test]
    async fn route_khong_co_tra_404() {
        let st = state_for_test("");
        let r = handle_request("GET", "/panel/api/khong-co", "", None, &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
    }
}
