//! Dispatch game web — platform chung (DESIGN.md §5/§6).
//!
//! Bản gộp 5 game: nền noitu-a (handle_game_request + GameEvent đầy đủ
//! nhất) + dispatch caro/sam/tlmn/tt + `post_game_event_card` (key dedup,
//! nền tlmn-a) + `validate_game_token`/`game_title` (tt-a).
//!
//! - `GET /game/<name>?t=<token>` → trang HTML (token sai → 401 HTML đẹp).
//! - `GET /game.css`, `/game_shell.js`, `/game_<name>.js` → asset tĩnh,
//!   KHÔNG cần token (theo mẫu `/panel.css` công khai trong `health.rs`).
//! - `POST /game/api/<name>/action` + `GET /game/api/<name>/state?t=...`
//!   → JSON.
//! CHỈ dispatch + helper chung (`validate_token`, `post_game_event`,
//! `game_base_url`); logic từng game nằm ở `game_api_<name>.rs`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

use crate::game_api_caro;
use crate::game_api_noitu;
use crate::game_api_sam;
use crate::game_api_tlmn;
use crate::game_api_tt;
use crate::game_assets;
use crate::game_pages;
use crate::routes::Response;
use crate::PanelState;

/// Tên game hợp lệ trên web (DESIGN.md §5).
pub const GAME_NAMES: [&str; 5] = ["tt", "caro", "tlmn", "noitu", "sam"];

/// Nhãn tiếng Việt của game (dùng cho tiêu đề trang + card sự kiện).
pub fn game_label(name: &str) -> &'static str {
    match name {
        "tt" => "Tu Tiên",
        "caro" => "Caro",
        "tlmn" => "Tiến Lên",
        "noitu" => "Nối Từ",
        "sam" => "Sâm Lốc",
        _ => "",
    }
}

/// Kiểm tra token: tra map + còn hạn + đúng game (xem `games::game_token`).
pub fn validate_token(t: &str, game: &str) -> Option<games::game_token::GameToken> {
    games::game_token::validate_game_token(t, game)
}

/// Alias của `validate_token` (tên tt-a/tlmn-a dùng).
pub fn validate_game_token(t: &str, game: &str) -> Option<games::game_token::GameToken> {
    validate_token(t, game)
}

/// Game đã đăng ký trên bot (kể cả khi chưa có handler web).
pub fn is_known_game(game: &str) -> bool {
    GAME_NAMES.contains(&game)
}

/// Tiêu đề trang game (dùng cho `game_page`).
pub fn game_title(game: &str) -> &'static str {
    match game {
        "tt" => "PHI THĂNG TIÊN GIỚI",
        "caro" => "CỜ CARO",
        "tlmn" => "TIẾN LÊN MIỀN NAM",
        "noitu" => "NỐI TỪ",
        "sam" => "SÂM LỐC",
        _ => "GAME",
    }
}

/// JSON lỗi chuẩn cho handler game web (`{"ok":false,"error":...}`).
pub fn api_err(status: u16, msg: &str) -> Response {
    Response::json(status, json!({ "ok": false, "error": msg }))
}

/// Key các sự kiện đã gửi (chống gửi trùng khi 1 action được xử lý
/// lại — vd timer + action cùng kết thúc 1 ván).
fn posted_events() -> &'static Mutex<HashSet<String>> {
    static POSTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    POSTED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Đánh dấu key sự kiện đã gửi; trả false khi key này đã gửi rồi.
pub fn mark_event_posted(key: &str) -> bool {
    let mut set = posted_events().lock().unwrap_or_else(|e| e.into_inner());
    if set.contains(key) {
        return false;
    }
    if set.len() > 4096 {
        set.clear();
    }
    set.insert(key.to_string());
    true
}

/// Gửi 1 tin sự kiện game RIÊNG vào nhóm (§2b): card Canvas + caption
/// (tag người chơi liên quan + JOHNTRAN do caller soạn).
/// Spawn task nền — HTTP response vẫn trả ngay; lỗi gửi chỉ log ở
/// `PanelState::notify_group` (nhóm OFF thì im lặng, không retry).
/// Key dedup: 1 key chỉ gửi 1 lần (chống trùng khi timer + action
/// cùng kết thúc 1 ván). Caller tự build key ổn định theo ván/sự kiện.
pub fn post_game_event_card(
    ps: &Arc<PanelState>,
    key: &str,
    thread_id: &str,
    spec: Value,
    caption: String,
    mentions: Vec<zalo::SendMention>,
) {
    if !mark_event_posted(key) {
        return;
    }
    let ps = ps.clone();
    let thread_id = thread_id.to_string();
    tokio::spawn(async move {
        ps.notify_group(&thread_id, &spec, &caption, &mentions)
            .await;
    });
}

/// base_url game (config `game.base_url`; rỗng → `http://localhost:8000`).
pub fn game_base_url(state: &PanelState) -> String {
    let raw = state.game_base_url();
    if raw.trim().is_empty() {
        "http://localhost:8000".to_string()
    } else {
        raw.trim().trim_end_matches('/').to_string()
    }
}

/// Lấy giá trị 1 tham số query (?a=1&b=2). Không giải mã % — token game
/// là base64url, không chứa ký tự đặc biệt (cùng mẫu `routes::query_param`).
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

/// Một sự kiện game cần báo riêng về nhóm (§2b).
pub struct GameEvent {
    /// Game sinh sự kiện ("noitu" | "tt" | ...).
    pub game: &'static str,
    /// UID người chơi liên quan (để tag thật trong caption).
    pub uid: String,
    /// Tên hiển thị người chơi liên quan.
    pub display_name: String,
    /// Nội dung sự kiện (1-2 dòng, không chứa link).
    pub text: String,
}

/// Gửi 1 sự kiện game về nhóm Zalo dưới dạng 1 tin riêng (card Canvas
/// Aurora + caption `@Tên\nJOHNTRAN\n<nội dung>`) — DESIGN.md §2b.
/// Không chặn caller: spawn task nền, response web trả ngay.
/// Nhóm OFF thì im lặng. Lỗi gửi log stderr, retry tối đa 1 lần.
/// Card render trên thread blocking (render đồng bộ chặn thread async).
pub fn post_game_event(ps: &Arc<PanelState>, thread_id: &str, event: GameEvent) {
    let ps = Arc::clone(ps);
    let thread_id = thread_id.to_string();
    tokio::spawn(async move {
        if !ps.bot_enabled(&thread_id).await {
            return; // Nhóm OFF → im lặng (§2b).
        }
        let name = if event.display_name.trim().is_empty() {
            event.uid.clone()
        } else {
            event.display_name.clone()
        };
        let caption = format!("@{name}\nJOHNTRAN\n{}", event.text);
        let tag_len = format!("@{name}").encode_utf16().count() as i64;
        let mention = || zalo::SendMention {
            uid: event.uid.clone(),
            pos: 0,
            len: tag_len,
        };
        let spec = json!({
            "type": "card",
            "title": game_label(event.game),
            "subtitle": "Kết quả game",
            "sections": [{ "title": "Sự kiện", "lines": [event.text] }],
        });
        let spec_for_render = spec.clone();
        let rendered =
            tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec_for_render)).await;
        let jpg = match rendered {
            Ok(Ok(jpg)) => jpg,
            _ => {
                eprintln!("[game] render card su kien {} loi", event.game);
                return;
            }
        };
        let path = std::env::temp_dir().join(format!(
            "game-event-{}-{}.jpg",
            event.game,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ));
        if std::fs::write(&path, &jpg).is_err() {
            eprintln!("[game] ghi card su kien {} loi", event.game);
            return;
        }
        // Gửi card; lỗi thì retry tối đa 1 lần (§2b), vẫn log stderr.
        // Giả định game chơi trong nhóm (is_group=true); ván solo DM
        // vẫn hiện state trên web, chỉ tin sự kiện có thể gửi lỗi.
        let mut ok = ps
            .send_attachment_caption(&thread_id, &path, &caption, &[mention()], true)
            .await
            .is_ok();
        if !ok {
            eprintln!("[game] gui su kien {} loi, retry 1 lan", event.game);
            ok = ps
                .send_attachment_caption(&thread_id, &path, &caption, &[mention()], true)
                .await
                .is_ok();
        }
        if !ok {
            eprintln!("[game] gui su kien {} that bai sau retry", event.game);
        }
        let _ = std::fs::remove_file(&path);
    });
}

/// Trang game: `GET /game/<name>?t=<token>`.
async fn game_page(name: &str, query: &str) -> Response {
    if !GAME_NAMES.contains(&name) {
        return Response::html(
            404,
            game_pages::error_page(
                "Không có game này",
                "Gõ lại lệnh game trong nhóm để lấy link mới.",
            ),
        );
    }
    let token = query_param(query, "t").unwrap_or("");
    match validate_token(token, name) {
        Some(_) => Response::html(200, game_pages::game_page(name, token)),
        None => Response::html(401, game_pages::expired_page(name)),
    }
}

/// `POST /game/api/<name>/action` — body `{"t","action","args":[...]}`.
async fn game_action(state: &Arc<PanelState>, name: &str, body: &[u8]) -> Response {
    if body.len() > 7 * 1024 {
        return Response::json_err(413, "Body quá lớn");
    }
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return Response::json_err(400, "JSON không hợp lệ"),
    };
    let token = parsed.get("t").and_then(|v| v.as_str()).unwrap_or("");
    // tlmn/tt tự validate trong handler; caro/sam/noitu validate ở dưới.
    let tok = match name {
        "tlmn" | "tt" => None,
        _ => match validate_token(token, name) {
            Some(tok) => Some(tok),
            None => {
                return Response::json_err(
                    401,
                    "Link hết hạn — gõ lại lệnh game trong nhóm để lấy link mới",
                );
            }
        },
    };
    let action = parsed
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let args: Vec<String> = parsed
        .get("args")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    // caro/sam/noitu validate token trước ở đây (token sai → 401);
    // tlmn/tt tự validate trong handler của chúng (giữ đúng status
    // đã verify: tlmn action token sai → 400, tt → 401).
    match name {
        "caro" => game_api_caro::action(state, tok.as_ref().unwrap(), &action, &args).await,
        "sam" => {
            let name = parsed
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(tok.as_ref().unwrap().name.as_str());
            game_api_sam::handle_action(state, tok.as_ref().unwrap(), &action, &args, name).await
        }
        "noitu" => game_api_noitu::handle_action(state, tok.as_ref().unwrap(), &action, &args).await,
        "tlmn" => {
            let v = game_api_tlmn::handle_action(state, &parsed).await;
            let status = if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
                200
            } else {
                400
            };
            Response::json(status, v)
        }
        "tt" => game_api_tt::handle_action(body, state).await,
        _ => Response::json_err(404, "Không có game này"),
    }
}

/// `GET /game/api/<name>/state?t=...` — polling state (mục 7).
async fn game_state(state: &Arc<PanelState>, name: &str, query: &str) -> Response {
    let token = query_param(query, "t").unwrap_or("");
    // tlmn/tt tự validate trong handler (tlmn state token sai → 401,
    // tt → 401); caro/sam/noitu validate ở đây.
    if !matches!(name, "tlmn" | "tt") {
        let Some(tok) = validate_token(token, name) else {
            return Response::json_err(
                401,
                "Link hết hạn — gõ lại lệnh game trong nhóm để lấy link mới",
            );
        };
        return match name {
            "caro" => game_api_caro::state(state, &tok).await,
            "sam" => game_api_sam::state_response(state, &tok).await,
            "noitu" => game_api_noitu::handle_state(state, &tok).await,
            _ => Response::json_err(404, "Không có game này"),
        };
    }
    match name {
        "tlmn" => {
            let v = game_api_tlmn::handle_state(state, token).await;
            let status = if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
                200
            } else {
                401
            };
            Response::json(status, v)
        }
        "tt" => game_api_tt::handle_state(query, state).await,
        _ => Response::json_err(404, "Không có game này"),
    }
}

/// Xử lý 1 request game web (`/game/*`) — `routes::handle_game_request`
/// gọi vào đây. Trả None khi path không thuộc game web.
pub async fn handle_game_request(
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Arc<PanelState>,
) -> Option<Response> {
    // Asset tĩnh ở root, không cần token (§5).
    match (method, path) {
        ("GET", "/game.css") => return Some(Response::css(200, game_assets::GAME_CSS)),
        ("GET", "/game_shell.js") => {
            return Some(Response::js(200, game_assets::GAME_SHELL_JS));
        }
        ("GET", "/game_noitu.js") => {
            return Some(Response::js(200, game_assets::GAME_NOITU_JS));
        }
        ("GET", "/game_caro.js") => {
            return Some(Response::js(200, game_assets::GAME_CARO_JS));
        }
        ("GET", "/game_sam.js") => {
            return Some(Response::js(200, game_assets::GAME_SAM_JS));
        }
        ("GET", "/game_tlmn.js") => {
            return Some(Response::js(200, game_assets::GAME_TLMN_JS));
        }
        ("GET", "/game_tt.js") => {
            return Some(Response::js(200, game_assets::GAME_TT_JS));
        }
        ("GET", p) if p.starts_with("/game_") && p.ends_with(".js") => {
            return Some(Response::json_err(404, "Không có asset game này"));
        }
        _ => {}
    }
    // Trang game: /game/<name>?t=<token> — KHÔNG chặn /game/api/*
    // (state GET đi qua đây trước nhánh API nếu không loại trừ).
    if method == "GET" && !path.starts_with("/game/api/") {
        if let Some(name) = path.strip_prefix("/game/") {
            if !name.contains('/') {
                return Some(game_page(name, query).await);
            }
            return Some(Response::json_err(404, "Không có route game này"));
        }
        if path == "/game" {
            return Some(Response::json_err(404, "Thiếu tên game"));
        }
    }
    // API: /game/api/<name>/action (POST) và /game/api/<name>/state (GET).
    if let Some(rest) = path.strip_prefix("/game/api/") {
        let mut segs = rest.split('/');
        let name = segs.next().unwrap_or("");
        let kind = segs.next().unwrap_or("");
        if segs.next().is_some() || name.is_empty() || kind.is_empty() {
            return Some(Response::json_err(404, "Không có route game này"));
        }
        return Some(match (method, kind) {
            ("POST", "action") => game_action(state, name, body).await,
            ("GET", "state") => game_state(state, name, query).await,
            _ => Response::json_err(404, "Không có route game này"),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn state_for_test() -> Arc<PanelState> {
        let path = std::env::temp_dir().join(format!(
            "panel-game-test-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(store::Store::new_json(path.to_str().unwrap()));
        PanelState::new(store, String::new(), "BOT".into(), "/".into(), 1, 0)
    }

    fn thread_tag(tag: &str) -> String {
        format!(
            "t-game-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    }

    #[tokio::test]
    async fn asset_game_khong_can_token() {
        let st = state_for_test();
        for (path, want) in [
            ("/game.css", "text/css; charset=utf-8"),
            ("/game_shell.js", "text/javascript; charset=utf-8"),
            ("/game_noitu.js", "text/javascript; charset=utf-8"),
            ("/game_caro.js", "text/javascript; charset=utf-8"),
            ("/game_sam.js", "text/javascript; charset=utf-8"),
            ("/game_tlmn.js", "text/javascript; charset=utf-8"),
            ("/game_tt.js", "text/javascript; charset=utf-8"),
        ] {
            let r = handle_game_request("GET", path, "", &[], &st)
                .await
                .unwrap();
            assert_eq!(r.status, 200, "{path} phải 200");
            assert_eq!(r.content_type, want, "{path} sai loại");
            assert!(!r.body.is_empty(), "{path} rỗng");
        }
        // Asset game lạ → 404.
        let r = handle_game_request("GET", "/game_xyz.js", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
    }

    #[tokio::test]
    async fn trang_game_sai_token_tra_401_html() {
        let st = state_for_test();
        // Không token → 401 HTML đẹp, hướng dẫn gõ lại lệnh.
        let r = handle_game_request("GET", "/game/noitu", "", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("Link hết hạn"), "thiếu câu hướng dẫn: {html}");
        assert!(html.contains("/noitu"), "thiếu lệnh lấy link mới");
        // Token sai game / token lạ → 401.
        let r = handle_game_request("GET", "/game/noitu", "t=khong_co", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        // Game không tồn tại → 404.
        let r = handle_game_request("GET", "/game/xyz", "t=khong_co", &[], &st)
            .await
            .unwrap();
        assert_eq!(r.status, 404);
        // Route không thuộc game → None.
        assert!(handle_game_request("GET", "/health", "", &[], &st)
            .await
            .is_none());
    }

    #[tokio::test]
    async fn trang_game_token_dung_tra_html_choi_duoc() {
        let st = state_for_test();
        let thread = thread_tag("page");
        let token = games::game_token::mint_game_token("u1", &thread, "noitu");
        let r = handle_game_request(
            "GET",
            "/game/noitu",
            &format!("t={token}"),
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        let html = String::from_utf8(r.body).unwrap();
        assert!(html.contains("Nối Từ"), "thiếu tiêu đề game");
        assert!(html.contains("/game.css"), "thiếu ref css");
        assert!(html.contains("/game_shell.js"), "thiếu ref shell js");
        assert!(html.contains("/game_noitu.js"), "thiếu ref js game");
        // Token game khác không mở được noitu.
        let wrong = games::game_token::mint_game_token("u1", &thread, "caro");
        let r = handle_game_request(
            "GET",
            "/game/noitu",
            &format!("t={wrong}"),
            &[],
            &st,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 401);
    }

    #[tokio::test]
    async fn action_sai_token_tra_401() {
        let st = state_for_test();
        let body = br#"{"t":"khong_co","action":"start_solo","args":[]}"#;
        let r = handle_game_request("POST", "/game/api/noitu/action", "", body, &st)
            .await
            .unwrap();
        assert_eq!(r.status, 401);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("Link hết hạn"));
    }

    /// Gọi 1 action qua API web, trả JSON đã parse (owned `Value`).
    /// Dùng async fn riêng thay vì closure: closure trả async block
    /// khiến rustc suy luận lifetime của `Value` từ tham số `args`
    /// (`from_slice` + `Deserialize<'de>`) và báo lỗi E0597.
    async fn call_action(st: &Arc<PanelState>, token: &str, action: &str, args: &[&str]) -> Value {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let body = serde_json::json!({ "t": token, "action": action, "args": args })
            .to_string()
            .into_bytes();
        let r = handle_game_request("POST", "/game/api/noitu/action", "", &body, st)
            .await
            .unwrap();
        assert_eq!(r.status, 200, "action {action} phải 200");
        serde_json::from_slice::<Value>(&r.body).unwrap()
    }

    #[tokio::test]
    async fn choi_solo_qua_api_web() {
        let st = state_for_test();
        let thread = thread_tag("solo");
        let token = games::game_token::mint_game_token("u1", &thread, "noitu");
        // Chưa có ván → state none.
        let r = handle_game_request(
            "GET",
            "/game/api/noitu/state",
            &format!("t={token}"),
            &[],
            &st,
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["state"]["kind"], "none");
        // Mở ván solo → state solo, có từ mở màn.
        let v = call_action(&st, &token, "start_solo", &[]).await;
        assert_eq!(v["ok"], true);
        assert_eq!(v["state"]["kind"], "solo");
        assert!(!v["state"]["current"].as_str().unwrap_or("").is_empty());
        // Chơi 1 nước (đúng/sai đều trả ok:true + state solo; sai thì
        // text báo lỗi, đúng thì bot đáp lại trong cùng lượt).
        let v = call_action(&st, &token, "play", &["hoa hồng"]).await;
        assert_eq!(v["ok"], true);
        assert_eq!(v["state"]["kind"], "solo");
        assert!(!v["text"].as_str().unwrap_or("").is_empty());
        // BXH qua web → ok, có text.
        let v = call_action(&st, &token, "bxh", &[]).await;
        assert_eq!(v["ok"], true);
        assert!(!v["text"].as_str().unwrap_or("").is_empty());
        // Dừng ván → state none.
        let v = call_action(&st, &token, "stop", &[]).await;
        assert_eq!(v["ok"], true);
        assert_eq!(v["state"]["kind"], "none");
    }

    #[tokio::test]
    async fn game_tat_chan_gameplay_tru_on_off() {
        let st = state_for_test();
        let thread = thread_tag("off");
        let token = games::game_token::mint_game_token("u1", &thread, "noitu");
        // Tắt game qua store (như /nt off trong chat).
        st.set_game_enabled(&thread, "noitu", false).await.unwrap();
        let body = serde_json::json!({ "t": token, "action": "start_solo", "args": [] })
            .to_string()
            .into_bytes();
        let r = handle_game_request("POST", "/game/api/noitu/action", "", &body, &st)
            .await
            .unwrap();
        assert_eq!(r.status, 403, "game tắt phải chặn mở ván");
        // on/off không bị chặn ở cổng này (quyền admin do engine kiểm tra).
        let body = serde_json::json!({ "t": token, "action": "on", "args": [] })
            .to_string()
            .into_bytes();
        let r = handle_game_request("POST", "/game/api/noitu/action", "", &body, &st)
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["ok"], true);
        assert!(v["text"].as_str().unwrap().contains("Admin"));
    }
}
