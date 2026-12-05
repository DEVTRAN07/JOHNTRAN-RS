//! Handler action/state web cho /noitu (DESIGN.md §5/§8).
//!
//! Gọi thẳng engine `games::noitu_cmd::NoituHandler` (không viết lại luật):
//! - action web map thành args lệnh cũ (`start_solo` → `["go"]`, ...) hoặc
//!   tin nhắn thường (`play` → `handle_incoming`).
//! - Điểm dùng `PersistentGameStats` (bền qua restart, file
//!   `data/game_stats.json`) — KHÔNG dùng `mem_noitu_stats()`.
//! - Solo bot bí → `commands::dict::find_dynamic_reply` rồi
//!   `complete_solo_bot_reply` (như fun.rs).
//! - `check` thử `commands::dict::lookup_term` trước (local) rồi handler offline.
//! - Lazy expiry khi poll/action: solo `solo_turn_expired` →
//!   `handle_solo_timeout`; quick `expire` → `handle_quick_timeout`
//!   (cả 2 idempotent vì status → Ended); cộng thêm spawn timer nền kiểu
//!   fun.rs cho trường hợp đóng tab.
//! - KHÔNG hỗ trợ Ghép Chữ trên web: gc session active trong thread thì
//!   play trả lỗi.
//! - Sự kiện (§2b): ván vừa kết thúc (Active→Ended) → đúng 1 tin riêng;
//!   solo Timeout/Loss/Forfeit/AiWin đều post, riêng `stop`/`off` (Stopped
//!   hoặc admin hủy) thì KHÔNG post. Engine KHÔNG có stat kỷ lục chuỗi
//!   nên sự kiện "phá kỷ lục chuỗi" không làm được.
//! - Thứ tự khóa: handler → stats → games.

use std::sync::Arc;
use std::time::Duration;

use games::game_stats::persistent_game_stats;
use games::noitu_cmd::{self, NoituEffect, NoituIncoming, NoituInput, NoituOutput};
use games::{games, now_ms};
use serde_json::{json, Value};

use crate::game_api::{post_game_event, GameEvent};
use crate::routes::Response;
use crate::PanelState;

/// Khóa Mutex, tự phục hồi khi poisoned (cùng mẫu `lock_recover` ở fun.rs).
fn lock_recover<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Nhóm đang có ván Ghép Chữ chạy trong chat không (web không hỗ trợ gc).
fn ghepchu_busy(thread_id: &str) -> bool {
    let g = lock_recover(games());
    g.ghepchu
        .get(thread_id)
        .is_some_and(|gc| matches!(
            gc.status,
            games::ghepchu::GhepchuStatus::Active | games::ghepchu::GhepchuStatus::Starting
        ))
}

/// Ván nào đang Active trong thread (chụp trước action để phát hiện kết thúc).
#[derive(Default)]
struct ActiveSnap {
    session: bool,
    quick: bool,
    room_game: bool,
}

fn snapshot_active(thread_id: &str) -> ActiveSnap {
    let g = lock_recover(games());
    ActiveSnap {
        session: g.noitu.is_active(thread_id),
        quick: g.noitu_quick.is_active(thread_id),
        room_game: g
            .noitu_rooms
            .get(thread_id)
            .is_some_and(|r| r.game.is_some()),
    }
}

fn ended_after(before: &ActiveSnap, thread_id: &str) -> bool {
    let after = snapshot_active(thread_id);
    (before.session && !after.session)
        || (before.quick && !after.quick)
        || (before.room_game && !after.room_game)
}

/// Ngủ tới deadline rồi gọi handler timeout; hết giờ thật thì post 1
/// sự kiện (§2b). Idempotent: ván đã kết thúc thì output rỗng, không post.
fn spawn_solo_timer(ps: &Arc<PanelState>, thread_id: &str, deadline_ms: u64, human_uid: &str) {
    let ps = Arc::clone(ps);
    let thread_id = thread_id.to_string();
    let human_uid = human_uid.to_string();
    tokio::spawn(async move {
        let wait = deadline_ms.saturating_sub(now_ms());
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let out = {
            let mut handler = lock_recover(noitu_cmd::noitu_handler());
            let mut stats = lock_recover(persistent_game_stats());
            let mut g = lock_recover(games());
            handler.handle_solo_timeout(&mut g, &mut *stats, &thread_id, now_ms())
        };
        let text = out.joined_text();
        if text.is_empty() {
            return;
        }
        let name = ps.display_name(&human_uid).await;
        post_game_event(
            &ps,
            &thread_id,
            GameEvent {
                game: "noitu",
                uid: human_uid,
                display_name: name,
                text,
            },
        );
    });
}

fn spawn_quick_timer(ps: &Arc<PanelState>, thread_id: &str, deadline_ms: u64, player_uid: &str) {
    let ps = Arc::clone(ps);
    let thread_id = thread_id.to_string();
    let player_uid = player_uid.to_string();
    tokio::spawn(async move {
        let wait = deadline_ms.saturating_sub(now_ms());
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let out = {
            let mut handler = lock_recover(noitu_cmd::noitu_handler());
            let mut g = lock_recover(games());
            handler.handle_quick_timeout(&mut g, &thread_id, now_ms())
        };
        let text = out.joined_text();
        if text.is_empty() {
            return;
        }
        let name = ps.display_name(&player_uid).await;
        post_game_event(
            &ps,
            &thread_id,
            GameEvent {
                game: "noitu",
                uid: player_uid,
                display_name: name,
                text,
            },
        );
    });
}

/// Hẹn timer nền cho lượt solo / ván tốc độ (đóng tab vẫn hết giờ).
/// Cancel effect không cần xử lý: timer nổ muộn thì handler trả rỗng
/// (ván đã Ended / ván mới có deadline khác) nên không post trùng.
fn spawn_timers(ps: &Arc<PanelState>, thread_id: &str, effects: &[NoituEffect]) {
    let (solo_uid, quick_uid) = {
        let g = lock_recover(games());
        let solo = g
            .noitu
            .get(thread_id)
            .filter(|s| s.mode == games::noitu::NoituMode::SoloBot)
            .map(|s| s.human_uid.clone());
        let quick = g
            .noitu_quick
            .get(thread_id)
            .map(|s| s.player_id.clone());
        (solo, quick)
    };
    for e in effects {
        match e {
            NoituEffect::ScheduleSoloTurn { deadline_ms } => {
                if let Some(uid) = &solo_uid {
                    spawn_solo_timer(ps, thread_id, *deadline_ms, uid);
                }
            }
            NoituEffect::ScheduleQuickExpiry { deadline_ms } => {
                if let Some(uid) = &quick_uid {
                    spawn_quick_timer(ps, thread_id, *deadline_ms, uid);
                }
            }
            _ => {}
        }
    }
}

/// Lazy expiry khi poll/action: solo hết lượt / quick hết 60s thì kết
/// thúc ngay (idempotent). Có kết thúc thật thì post 1 sự kiện (§2b).
async fn lazy_expire(ps: &Arc<PanelState>, thread_id: &str) {
    let (solo_uid, quick_uid) = {
        let g = lock_recover(games());
        let solo = g
            .noitu
            .get(thread_id)
            .filter(|s| {
                s.mode == games::noitu::NoituMode::SoloBot
                    && s.status == games::noitu::NoituStatus::Active
            })
            .map(|s| s.human_uid.clone());
        let quick = g
            .noitu_quick
            .get(thread_id)
            .filter(|s| s.status == games::noitu::QuickStatus::Active)
            .map(|s| s.player_id.clone());
        (solo, quick)
    };
    let solo_out = {
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut stats = lock_recover(persistent_game_stats());
        let mut g = lock_recover(games());
        handler.handle_solo_timeout(&mut g, &mut *stats, thread_id, now_ms())
    };
    let solo_text = solo_out.joined_text();
    if !solo_text.is_empty() {
        if let Some(uid) = solo_uid {
            let name = ps.display_name(&uid).await;
            post_game_event(
                ps,
                thread_id,
                GameEvent {
                    game: "noitu",
                    uid,
                    display_name: name,
                    text: solo_text,
                },
            );
        }
    }
    let quick_out = {
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut g = lock_recover(games());
        handler.handle_quick_timeout(&mut g, thread_id, now_ms())
    };
    let quick_text = quick_out.joined_text();
    if !quick_text.is_empty() {
        if let Some(uid) = quick_uid {
            let name = ps.display_name(&uid).await;
            post_game_event(
                ps,
                thread_id,
                GameEvent {
                    game: "noitu",
                    uid,
                    display_name: name,
                    text: quick_text,
                },
            );
        }
    }
}

/// Lượt bot solo bí trong kho curated: tra từ điển local rồi hoàn tất lượt
/// bot (như fun.rs). Không có cụm thì người thắng Bot (+5⭐).
async fn complete_dynamic_reply_if_needed(
    out: NoituOutput,
    thread_id: &str,
) -> NoituOutput {
    let Some(need) = out.effects.iter().find_map(|e| match e {
        NoituEffect::SoloBotNeedsDynamicReply { need } => Some(need.clone()),
        _ => None,
    }) else {
        return out;
    };
    let used = {
        let g = lock_recover(games());
        g.noitu
            .get(thread_id)
            .map(|s| s.used.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let entry = commands::dict::find_dynamic_reply(&need, &used).await;
    let mut handler = lock_recover(noitu_cmd::noitu_handler());
    let mut stats = lock_recover(persistent_game_stats());
    let mut g = lock_recover(games());
    match &entry {
        Some(entry) => handler.complete_solo_bot_reply(
            &mut g,
            &mut *stats,
            thread_id,
            &entry.answer,
            Some(&entry.definition),
            now_ms(),
        ),
        None => handler.complete_solo_bot_reply(&mut g, &mut *stats, thread_id, "", None, now_ms()),
    }
}

/// Map action web → lệnh/tin nhắn cũ, rồi gọi thẳng engine.
fn run_action(
    action: &str,
    args: &[String],
    thread_id: &str,
    uid: &str,
    name: &str,
    is_admin: bool,
    enabled: bool,
) -> Result<NoituOutput, String> {
    let now = now_ms();
    if action == "play" {
        let phrase = args.first().map(|s| s.trim().to_string()).unwrap_or_default();
        if phrase.is_empty() {
            return Err("Thiếu từ cần nối".to_string());
        }
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut stats = lock_recover(persistent_game_stats());
        let mut g = lock_recover(games());
        return Ok(handler.handle_incoming(
            &mut g,
            &mut *stats,
            NoituIncoming {
                thread_id: thread_id.to_string(),
                uid: uid.to_string(),
                name: name.to_string(),
                text: phrase,
                is_admin,
                now_ms: now,
            },
        ));
    }
    let cmd_args: Vec<String> = match action {
        "start_solo" => vec!["go".to_string()],
        "start_classic" => vec!["classic".to_string()],
        "start_quick" => vec!["q".to_string()],
        "create_room" => vec!["room".to_string()],
        "join_room" => {
            let code = args.first().cloned().unwrap_or_default();
            if code.is_empty() {
                return Err("Thiếu mã phòng".to_string());
            }
            vec!["join".to_string(), code]
        }
        "join_classic" => vec!["join".to_string()],
        "start_room" => vec!["start".to_string()],
        "pass" => vec!["pass".to_string()],
        "leave" => vec!["leave".to_string()],
        "stop" => vec!["stop".to_string()],
        "bxh" => vec!["bxh".to_string()],
        "words" => vec!["words".to_string()],
        "check" => {
            let mut v = vec!["check".to_string()];
            v.extend(args.iter().cloned());
            v
        }
        "on" => vec!["on".to_string()],
        "off" => vec!["off".to_string()],
        "reset" => {
            let mut v = vec!["reset".to_string()];
            v.extend(args.iter().cloned());
            v
        }
        "help" => vec!["help".to_string()],
        _ => return Err(format!("Action không hỗ trợ: {action}")),
    };
    let mut handler = lock_recover(noitu_cmd::noitu_handler());
    let mut stats = lock_recover(persistent_game_stats());
    let mut g = lock_recover(games());
    Ok(handler.handle_command(
        &mut g,
        &mut *stats,
        NoituInput {
            thread_id: thread_id.to_string(),
            uid: uid.to_string(),
            name: name.to_string(),
            args: cmd_args,
            prefix: "/".to_string(),
            is_admin,
            game_enabled: enabled,
            ghepchu_busy: false,
            now_ms: now,
        },
    ))
}

/// State JSON cho frontend (§5): `kind` = none|solo|classic|quick|
/// room_waiting|room_active|ghepchu_busy, kèm lượt, đếm ngược, điểm.
fn state_json(thread_id: &str, uid: &str) -> Value {
    let now = now_ms();
    let g = lock_recover(games());
    // Ghép Chữ đang chạy: dùng thẳng khóa `g` đang giữ (không gọi
    // `ghepchu_busy()` ở đây — nó khóa lại cùng Mutex sẽ deadlock).
    if g.ghepchu
        .get(thread_id)
        .is_some_and(|gc| matches!(
            gc.status,
            games::ghepchu::GhepchuStatus::Active | games::ghepchu::GhepchuStatus::Starting
        ))
    {
        return json!({ "kind": "ghepchu_busy" });
    }
    if let Some(room) = g.noitu_rooms.get(thread_id) {
        let players: Vec<Value> = room
            .players
            .iter()
            .map(|p| json!({ "uid": p.uid, "name": p.name, "points": p.points }))
            .collect();
        let mut v = json!({
            "kind": if room.game.is_some() { "room_active" } else { "room_waiting" },
            "room_code": room.code,
            "owner_id": room.owner_id,
            "owner_name": room.owner_name,
            "players": players,
            "is_my_turn": false,
            "ended": false,
        });
        if let Some(game) = &room.game {
            v["current"] = json!(game.current.display);
            v["last"] = json!(game.current.last);
            v["history"] = json!(game.history);
            v["moves"] = json!(game.moves);
            v["turn_uid"] = json!(game.turn_uid);
            v["turn_name"] = json!(game
                .current_player()
                .map(|p| p.name.clone())
                .unwrap_or_default());
            v["is_my_turn"] = json!(game.turn_uid == uid);
            v["my_points"] = json!(game
                .players
                .iter()
                .find(|p| p.uid == uid)
                .map(|p| p.points)
                .unwrap_or(0));
            v["ended"] = json!(game.status == games::noitu::NoituStatus::Ended);
        }
        return v;
    }
    // Quick đã kết thúc: `QuickStore` giữ session Ended trong map
    // (như `finish_solo`) — web coi như không có ván, về menu; sự
    // kiện kết thúc đã đi tin riêng (§2b) + text của action vừa rồi.
    if let Some(q) = g.noitu_quick.get(thread_id).filter(|q| {
        q.status != games::noitu::QuickStatus::Ended
    }) {
        return json!({
            "kind": "quick",
            "current": q.current.display,
            "last": q.current.last,
            "history": [],
            "moves": q.correct,
            "players": [{ "uid": q.player_id, "name": q.player_name, "points": q.score }],
            "turn_uid": q.player_id,
            "turn_name": q.player_name,
            "is_my_turn": q.player_id == uid,
            "owner_id": q.player_id,
            "deadline_ms": q.deadline_ms,
            "remaining_ms": q.remaining_ms(now),
            "score": q.score,
            "wrong": q.wrong,
            "my_points": q.score,
            "ended": false,
        });
    }
    // Solo/classic đã kết thúc: `finish_solo` giữ session Ended
    // trong map — web coi như không có ván, về menu (nhất quán với
    // `snapshot_active` dùng `is_active`, xem `ended_after`).
    if let Some(s) = g.noitu.get(thread_id).filter(|s| {
        s.status != games::noitu::NoituStatus::Ended
    }) {
        let players: Vec<Value> = s
            .players
            .iter()
            .map(|p| json!({ "uid": p.uid, "name": p.name, "points": p.points }))
            .collect();
        let kind = if s.mode == games::noitu::NoituMode::SoloBot {
            "solo"
        } else {
            "classic"
        };
        return json!({
            "kind": kind,
            "current": s.current.display,
            "last": s.current.last,
            "history": s.history,
            "moves": s.moves,
            "players": players,
            "turn_uid": s.turn_uid,
            "turn_name": s.current_player().map(|p| p.name.clone()).unwrap_or_default(),
            "is_my_turn": s.turn_uid == uid,
            "owner_id": s.owner_id,
            "deadline_ms": s.turn_deadline_ms,
            "remaining_ms": s.turn_deadline_ms.map(|d| d.saturating_sub(now)),
            "wrong": s.wrong_attempts,
            "score": s.score,
            "my_points": s.players.iter().find(|p| p.uid == uid).map(|p| p.points).unwrap_or(0),
            "ended": false,
        });
    }
    json!({ "kind": "none" })
}

/// `POST /game/api/noitu/action` (đã validate token ở `game_api`).
pub async fn handle_action(
    ps: &Arc<PanelState>,
    tok: &games::game_token::GameToken,
    action: &str,
    args: &[String],
) -> Response {
    let thread_id = tok.thread_id.clone();
    let uid = tok.uid.clone();
    // Ghép Chữ đang chạy trong chat → web không chơi được.
    if ghepchu_busy(&thread_id) {
        return Response::json_err(
            409,
            "Ghép Chữ đang chạy trong nhóm — kết thúc ván đó trong chat rồi chơi lại.",
        );
    }
    // Game tắt → chặn gameplay, trừ on/off (admin mở lại).
    if !matches!(action, "on" | "off") && !ps.game_enabled(&thread_id, "noitu").await {
        return Response::json_err(
            403,
            "Nối Từ đang tắt trong nhóm này. Admin dùng /nt on trong chat để bật lại.",
        );
    }
    // check: thử từ điển local trước (như fun.rs), rồi handler offline.
    if action == "check" {
        let term = args.join(" ");
        if term.trim().is_empty() {
            return Response::json_err(400, "Thiếu từ cần tra");
        }
        if let Some(entry) = commands::dict::lookup_term(&term).await {
            let text = format!(
                "📖 TRA CỨU TỪ VỰNG\n🔤 {}\n💡 {}\n📚 Nguồn: {}",
                entry.answer, entry.definition, entry.dictionary_source
            );
            return Response::json(
                200,
                json!({ "ok": true, "state": state_json(&thread_id, &uid), "text": text }),
            );
        }
    }
    let name = ps.display_name(&uid).await;
    let is_admin = ps.is_admin(&uid);
    let enabled = ps.game_enabled(&thread_id, "noitu").await;
    // Lazy expiry trước khi áp action (solo/quick có thể đã hết giờ).
    lazy_expire(ps, &thread_id).await;
    let before = snapshot_active(&thread_id);
    let out = match run_action(action, args, &thread_id, &uid, &name, is_admin, enabled) {
        Ok(out) => out,
        Err(e) => return Response::json_err(400, &e),
    };
    let out = complete_dynamic_reply_if_needed(out, &thread_id).await;
    // SetGameEnabled → ghi store thật (on/off).
    let mut persist_failed = false;
    if let Some(flag) = out.effects.iter().find_map(|e| match e {
        NoituEffect::SetGameEnabled(v) => Some(*v),
        _ => None,
    }) {
        if ps.set_game_enabled(&thread_id, "noitu", flag).await.is_err() {
            persist_failed = true;
        }
    }
    // Timer nền cho lượt solo / ván tốc độ (đóng tab vẫn hết giờ).
    spawn_timers(ps, &thread_id, &out.effects);
    // Sự kiện: ván vừa kết thúc (Active→Ended) → đúng 1 tin riêng (§2b).
    // `stop`/`off` không post (Stopped / admin hủy).
    if !matches!(action, "stop" | "off") && ended_after(&before, &thread_id) {
        let text = out.joined_text();
        if !text.is_empty() {
            post_game_event(
                ps,
                &thread_id,
                GameEvent {
                    game: "noitu",
                    uid: uid.clone(),
                    display_name: name.clone(),
                    text,
                },
            );
        }
    }
    let mut text = out.joined_text();
    if persist_failed {
        text.push_str("\n⚠️ Đã bật/tắt Nối Từ nhưng chưa lưu được cài đặt vào nhóm, thử lại sau.");
    }
    Response::json(
        200,
        json!({ "ok": true, "state": state_json(&thread_id, &uid), "text": text }),
    )
}

/// `GET /game/api/noitu/state?t=...` (đã validate token ở `game_api`).
pub async fn handle_state(ps: &Arc<PanelState>, tok: &games::game_token::GameToken) -> Response {
    let thread_id = tok.thread_id.clone();
    let uid = tok.uid.clone();
    // Lazy expiry khi poll (solo/quick có thể đã hết giờ).
    lazy_expire(ps, &thread_id).await;
    Response::json(
        200,
        json!({ "ok": true, "state": state_json(&thread_id, &uid) }),
    )
}
