//! Kiểm thử HTTP surface game web (§5/§6): page + asset + action + state.
//! Không cần Zalo thật: mint token trực tiếp, PanelState test, store JSON tạm.
//! Test `game_serve_cho_chromium` là `#[ignore]` — chạy tay để đo mượt (§7)
//! bằng Chromium headless: `cargo test -p panel --test game_web
//! game_serve_cho_chromium -- --ignored --nocapture`.

use std::sync::Arc;

use panel::routes::handle_game_request;
use panel::PanelState;
use serde_json::{json, Value};

fn state_for_test() -> Arc<PanelState> {
    let path = std::env::temp_dir().join(format!(
        "panel-game-web-test-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = Arc::new(store::Store::new_json(path.to_str().unwrap()));
    // Head cf927d86: `PanelState::new` trả `Arc<Self>` (không cần bọc thêm).
    PanelState::new(
        store,
        "".to_string(),
        "BOT".into(),
        "/".into(),
        0,
        0,
    )
}

/// Bật /tt + nhập môn cho 1 người chơi trong thread test (qua đúng engine).
fn seed_tt_player(thread_id: &str, uid: &str, name: &str) {
    let mut store = games::tutien_cmd::tutien_store()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let now = games::now_ms();
    store.handle(games::tutien_cmd::TuTienInput {
        thread_id,
        uid,
        name,
        args: vec!["on".to_string()],
        can_toggle: true,
        now_ms: now,
    });
    store.handle(games::tutien_cmd::TuTienInput {
        thread_id,
        uid,
        name,
        args: vec!["join".to_string()],
        can_toggle: false,
        now_ms: now,
    });
}

fn body_str(resp: &panel::routes::Response) -> String {
    String::from_utf8_lossy(&resp.body).into_owned()
}

#[tokio::test]
async fn game_page_200_voi_token_hop_le_401_khi_het_han() {
    let st = state_for_test();
    let thread = format!("t-web-page-{}", std::process::id());
    let token = games::game_token::mint("u1", &thread, "tt");
    let query = format!("t={token}");
    let resp = handle_game_request("GET", "/game/tt", &query, &[], &st)
        .await
        .expect("page tt phai co response");
    assert_eq!(resp.status, 200);
    let body = body_str(&resp);
    assert!(body.contains("game_tt.js"), "page phai nap game_tt.js");
    assert!(body.contains("game_shell.js"), "page phai nap game_shell.js");
    assert!(body.contains("game.css"), "page phai nap game.css");
    assert!(body.contains(&token), "page phai nhung token");
    // Không token → 401 trang hết hạn.
    let resp = handle_game_request("GET", "/game/tt", "", &[], &st)
        .await
        .expect("page het han phai co response");
    assert_eq!(resp.status, 401);
    assert!(body_str(&resp).contains("hết hạn"));
    // Token sai game → 401.
    let bad = games::game_token::mint("u1", &thread, "caro");
    let resp = handle_game_request("GET", "/game/tt", &format!("t={bad}"), &[], &st)
        .await
        .expect("token sai game phai co response");
    assert_eq!(resp.status, 401);
}

#[tokio::test]
async fn game_asset_khong_can_token_va_page_caro_200() {
    let st = state_for_test();
    let css = handle_game_request("GET", "/game.css", "", &[], &st)
        .await
        .expect("css phai co response");
    assert_eq!(css.status, 200);
    assert!(!css.body.is_empty());
    let js = handle_game_request("GET", "/game_tt.js", "", &[], &st)
        .await
        .expect("game_tt.js phai co response");
    assert_eq!(js.status, 200);
    assert!(!js.body.is_empty());
    // Cây gộp có đủ 5 game: trang caro với token đúng → 200.
    let thread = format!("t-web-caro-{}", std::process::id());
    let token = games::game_token::mint("u1", &thread, "caro");
    let resp = handle_game_request("GET", "/game/caro", &format!("t={token}"), &[], &st)
        .await
        .expect("page caro phai co response");
    assert_eq!(resp.status, 200);
    assert!(body_str(&resp).contains("game_caro.js"), "page caro phai nap game_caro.js");
    // Game không tồn tại → 404.
    let resp = handle_game_request("GET", "/game/xyz", "", &[], &st).await;
    assert!(resp.is_none() || resp.unwrap().status == 404);
}

#[tokio::test]
async fn game_action_tt_hoso_va_state() {
    let st = state_for_test();
    let thread = format!("t-web-act-{}", std::process::id());
    seed_tt_player(&thread, "u1", "Quang");
    let token = games::game_token::mint("u1", &thread, "tt");
    // Action hoso → ok + spec có kind.
    let req = serde_json::to_vec(&json!({"t": token, "action": "hoso", "args": []})).unwrap();
    let resp = handle_game_request("POST", "/game/api/tt/action", "", &req, &st)
        .await
        .expect("action phai co response");
    assert_eq!(resp.status, 200);
    let v: Value = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(v["ok"], true, "action hoso phai ok: {v}");
    assert!(v["spec"]["kind"].is_string(), "spec phai co kind: {v}");
    // Action sai token → 401.
    let req = serde_json::to_vec(&json!({"t": "00", "action": "hoso", "args": []})).unwrap();
    let resp = handle_game_request("POST", "/game/api/tt/action", "", &req, &st)
        .await
        .expect("action sai token phai co response");
    assert_eq!(resp.status, 401);
    // State → game_on + joined + players có u1.
    let resp = handle_game_request("GET", "/game/api/tt/state", &format!("t={token}"), &[], &st)
        .await
        .expect("state phai co response");
    assert_eq!(resp.status, 200);
    let v: Value = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["state"]["game_on"], true);
    assert_eq!(v["state"]["joined"], true);
    let players = v["state"]["players"].as_array().unwrap();
    assert!(players.iter().any(|p| p["uid"] == "u1"), "players phai co u1: {v}");
}

/// Harness đo mượt §7 (chạy tay, `#[ignore]`): mở HTTP server thật trên
/// 127.0.0.1:18080 rồi in URL — dùng Chromium headless đo load/scroll/nút.
/// Server sống 240s rồi tự tắt.
/// `flavor = "multi_thread"`: vòng accept đồng bộ + `tokio::spawn` xử lý
/// từng kết nối — runtime 1 luồng (mặc định của `#[tokio::test]`) sẽ
/// kẹt trong vòng lặp và không bao giờ poll task đã spawn (kết nối
/// được accept nhưng không bao giờ trả response).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn game_serve_cho_chromium() {
    use std::io::Write;
    use std::net::TcpListener;

    let st = state_for_test();
    let thread = "t-web-demo";
    seed_tt_player(thread, "u1", "Quang");
    let token = games::game_token::mint("u1", thread, "tt");
    let url = format!("http://127.0.0.1:18080/game/tt?t={token}");
    println!("GAME_URL={url}");
    println!("GAME_TOKEN={token}");
    let listener = TcpListener::bind("127.0.0.1:18080").expect("bind 18080");
    listener.set_nonblocking(false).unwrap();
    let start = std::time::Instant::now();
    for stream in listener.incoming() {
        if start.elapsed().as_secs() > 240 {
            break;
        }
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let st = st.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 8192];
            let n = match std::io::Read::read(&mut &stream, &mut buf) {
                Ok(n) => n,
                Err(_) => return,
            };
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let mut lines = req.lines();
            let first = lines.next().unwrap_or("");
            let mut parts = first.split_whitespace();
            let method = parts.next().unwrap_or("GET").to_string();
            let target = parts.next().unwrap_or("/").to_string();
            let (path, query) = match target.split_once('?') {
                Some((p, q)) => (p.to_string(), q.to_string()),
                None => (target.clone(), String::new()),
            };
            // Body sau dòng trống (chỉ cần cho POST action).
            let body: Vec<u8> = req.split("\r\n\r\n").nth(1).unwrap_or("").as_bytes().to_vec();
            let resp = handle_game_request(&method, &path, &query, &body, &st).await;
            let out = match resp {
                Some(r) => format!(
                    "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    r.status_line(),
                    r.content_type,
                    r.body.len()
                )
                .into_bytes()
                .into_iter()
                .chain(r.body)
                .collect::<Vec<u8>>(),
                None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            };
            let _ = stream.write_all(&out);
        });
    }
}
