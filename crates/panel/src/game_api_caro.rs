//! API web game Caro — DESIGN.md §5/§8.
//!
//! Gọi THẲNG engine hiện có (`games::caro::CaroStore` toàn cục theo
//! `thread_id`, y như khi chơi trong chat). Luật giữ nguyên: bàn 16×16,
//! X đi trước, 5 quân thắng, mỗi lượt 60 giây, phòng PvP tự hủy sau
//! 5 phút chờ. Điểm sao ghi qua `game_stats` bền file như đường chat
//! (`CaroHandler::settle` là private nên phần tính sao được mirror ở
//! đây bằng `apply_game_result` + `score_line` public).
//!
//! Hết giờ lượt/phòng: KHÔNG spawn timer nền như fun.rs — kiểm tra
//! lười (lazy) ở đầu mỗi lần state/action: deadline đã quá + ticket
//! còn hợp lệ (`validate_turn_timeout` / `expire_lobby`) thì xử thua
//! hết giờ / hủy phòng ngay lúc đó.
//!
//! Sự kiện gửi riêng (§2b): CHỈ ván kết thúc (thắng/thua/hòa, kể cả
//! đầu hàng/rời phòng/hết giờ) → đúng 1 tin card riêng vào nhóm.
//! Nước đi thường KHÔNG gửi.

use std::sync::Arc;

use serde_json::{json, Value};

use games::caro::{
    check_winner, CaroSession, CaroStore, LobbyTicket, Mode, MoveOutcome, PlayerKind, Status,
    TurnTicket, CELL_COUNT,
};
use games::caro_cmd::{
    apply_game_result, score_line, CaroUserStats, GameResult,
};
use std::hash::{Hash, Hasher};

use games::game_stats::persistent_game_stats;
use games::game_token::GameToken;
use games::{games, now_ms};

use crate::routes::Response;
use crate::PanelState;

/// Tên hiển thị của token (mint lúc gọi lệnh — xem `game_token`).
fn token_name(token: &GameToken) -> &str {
    if token.name.trim().is_empty() {
        "Người chơi"
    } else {
        token.name.trim()
    }
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Solo => "solo",
        Mode::Pvp => "pvp",
    }
}

fn status_str(status: Status) -> &'static str {
    match status {
        Status::Waiting => "waiting",
        Status::Active => "active",
        Status::Ended => "ended",
    }
}

fn player_json(session: &CaroSession, symbol: char) -> Value {
    match session.player(symbol) {
        Some(p) => json!({
            "symbol": symbol.to_string(),
            "name": p.name,
            "kind": if p.kind == PlayerKind::Bot { "bot" } else { "human" },
            "uid": p.uid,
        }),
        None => Value::Null,
    }
}

/// State JSON trả cho web (bàn 256 ô + lượt + người chơi).
fn session_json(session: &CaroSession, me_uid: &str) -> Value {
    let board: Vec<Value> = session
        .board
        .iter()
        .map(|c| match c {
            Some(v) => Value::String(v.to_string()),
            None => Value::Null,
        })
        .collect();
    let turn_name = session
        .turn_player()
        .map(|p| {
            if p.kind == PlayerKind::Bot {
                "Bot AI".to_string()
            } else {
                p.name.clone()
            }
        })
        .unwrap_or_default();
    let winner = if session.status == Status::Ended {
        winner_of(session)
    } else {
        None
    };
    json!({
        "status": status_str(session.status),
        "mode": mode_str(session.mode),
        "board": board,
        "turn": session.turn_symbol.to_string(),
        "turn_name": turn_name,
        "me": session.symbol_of(me_uid).map(|s| s.to_string()),
        "players": [player_json(session, 'X'), player_json(session, 'O')],
        "moves": session.moves,
        "winner": winner.map(|s| s.to_string()),
        "draw": session.status == Status::Ended && winner.is_none() && session.board.iter().all(|c| c.is_some()),
        "owner_id": session.owner_id,
    })
}

/// Tìm người thắng trên bàn đã kết thúc (quét lại 5 liên tiếp).
fn winner_of(session: &CaroSession) -> Option<char> {
    for (i, cell) in session.board.iter().enumerate() {
        if let Some(sym) = cell {
            if check_winner(&session.board, i, *sym) {
                return Some(*sym);
            }
        }
    }
    None
}

fn err(code: u16, msg: &str) -> Response {
    Response::json(code, json!({ "ok": false, "error": msg }))
}

fn ok_state(session: &CaroSession, me_uid: &str) -> Response {
    Response::json(200, json!({ "ok": true, "state": session_json(session, me_uid) }))
}

/// Lấy session đang chơi, hoặc bàn cũ đã kết thúc của nhóm.
fn current_or_last(store: &CaroStore, thread_id: &str) -> Option<CaroSession> {
    store
        .get(thread_id)
        .or_else(|| store.last_board(thread_id))
}

/// Tính sao + dựng spec sự kiện kết thúc ván (mirror
/// `CaroHandler::settle` — phần tính sao; `store.finish` do caller gọi
/// sau khi đã lấy xong dữ liệu session).
#[allow(clippy::too_many_arguments)]
fn settle_scores(
    users: &mut dyn CaroUserStats,
    session: &CaroSession,
    winner: Option<char>,
    loser: Option<char>,
    draw: bool,
    reason: Option<&str>,
    now: u64,
) -> Value {
    let mut score_lines: Vec<String> = Vec::new();
    if draw {
        for symbol in ['X', 'O'] {
            if let Some(player) = session.player(symbol) {
                if player.kind == PlayerKind::Human {
                    let mut data = users.load(&player.uid);
                    data.name = player.name.clone();
                    let delta =
                        apply_game_result(&mut data, session.mode, GameResult::Draw, now);
                    users.save(&player.uid, &data);
                    score_lines.push(score_line(&player.name, GameResult::Draw, Some(&delta)));
                }
            }
        }
    } else if let Some(winner_symbol) = winner {
        let loser_symbol = loser.unwrap_or_else(|| {
            if winner_symbol == 'X' {
                'O'
            } else {
                'X'
            }
        });
        if let Some(w) = session.player(winner_symbol) {
            if w.kind == PlayerKind::Human {
                let mut data = users.load(&w.uid);
                data.name = w.name.clone();
                let delta = apply_game_result(&mut data, session.mode, GameResult::Win, now);
                users.save(&w.uid, &data);
                score_lines.push(score_line(&w.name, GameResult::Win, Some(&delta)));
            }
        }
        if let Some(l) = session.player(loser_symbol) {
            if l.kind == PlayerKind::Human {
                let mut data = users.load(&l.uid);
                data.name = l.name.clone();
                let delta = apply_game_result(&mut data, session.mode, GameResult::Loss, now);
                users.save(&l.uid, &data);
                score_lines.push(score_line(&l.name, GameResult::Loss, Some(&delta)));
            }
        }
    }
    let winner_name = winner
        .and_then(|s| session.player(s))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Người chơi".to_string());
    let (subtitle, reason_line) = if draw {
        ("🤝 VÁN CARO HÒA!".to_string(), String::new())
    } else {
        let mut t = format!("🏆 {winner_name} THẮNG!");
        let mut r = String::new();
        match reason {
            Some("timeout") => {
                t = format!("⏰ HẾT GIỜ — {winner_name} THẮNG!");
                r = "Người chơi đến lượt đã quá 60 giây.".to_string();
            }
            Some("resign") => r = "Đối phương đã đầu hàng.".to_string(),
            Some("leave") => r = "Đối phương đã rời phòng.".to_string(),
            _ => {}
        }
        (t, r)
    };
    // Mention: người thắng (hòa thì người vừa đánh — lấy lượt đi cuối
    // là đối thủ của lượt hiện tại; đơn giản: người chơi X).
    let (mention_uid, mention_name) = if draw {
        let p = session.player('X');
        (
            p.map(|p| p.uid.clone()).unwrap_or_default(),
            p.map(|p| p.name.clone()).unwrap_or_else(|| "Người chơi".to_string()),
        )
    } else {
        let p = winner.and_then(|s| session.player(s));
        (
            p.map(|p| p.uid.clone()).unwrap_or_default(),
            winner_name.clone(),
        )
    };
    let mut lines: Vec<String> = Vec::new();
    if !reason_line.is_empty() {
        lines.push(reason_line);
    }
    lines.extend(score_lines);
    lines.push("Gõ /caro để chơi ván mới.".to_string());
    let caption = format!("@{mention_name}\nJOHNTRAN\n{subtitle}");
    json!({
        "title": "CARO — KẾT THÚC VÁN",
        "subtitle": subtitle,
        "rows": [
            { "label": "Chế độ", "value": if session.mode == Mode::Solo { "Solo đấu AI" } else { "PvP" } },
            { "label": "Nước đi", "value": session.moves.to_string() },
        ],
        "lines": lines,
        "caption": caption,
        "mention_uid": mention_uid,
        "mention_name": mention_name,
    })
}

/// Kiểm tra lười hết giờ lượt/phòng. Trả event kết thúc (nếu có) để
/// caller spawn `post_game_event`. Gọi khi đã giữ khóa store + stats.
fn check_timeouts(
    store: &mut CaroStore,
    users: &mut dyn CaroUserStats,
    thread_id: &str,
    now: u64,
) -> Option<Value> {
    let session = store.get(thread_id)?;
    if session.status == Status::Waiting {
        let deadline = session.lobby_deadline_ms?;
        if now < deadline {
            return None;
        }
        let ticket = LobbyTicket {
            deadline_ms: deadline,
            token: session.lobby_token,
            generation: session.generation,
        };
        if store.expire_lobby(thread_id, ticket, now).is_some() {
            store.finish(thread_id);
        }
        return None;
    }
    if session.status != Status::Active {
        return None;
    }
    let deadline = session.turn_deadline_ms?;
    if now < deadline {
        return None;
    }
    let ticket = TurnTicket {
        deadline_ms: deadline,
        token: session.turn_token,
        generation: session.generation,
        moves: session.moves,
        symbol: session.turn_symbol,
    };
    let session = store.validate_turn_timeout(thread_id, ticket, now)?;
    let player = session.turn_player()?.clone();
    if player.kind != PlayerKind::Human {
        return None;
    }
    let end = store
        .resign_reason(thread_id, &player.uid, "timeout")
        .ok()?;
    let event = settle_scores(
        users,
        &end.session,
        Some(end.winner_symbol),
        Some(end.loser_symbol),
        false,
        Some("timeout"),
        now,
    );
    store.finish(thread_id);
    Some(event)
}

/// Hẹn giờ lượt cho session đang active (chỉ ghi deadline vào store;
/// việc xử hết giờ do `check_timeouts` làm lười ở lần gọi sau).
fn schedule_turn(store: &mut CaroStore, thread_id: &str) {
    let _ = store.schedule_turn_timeout(thread_id);
}

/// Sau 1 nước đi hợp lệ: Bot đánh tiếp nếu tới lượt Bot (solo); ván
/// kết thúc thì tính sao + event; không thì hẹn giờ lượt tiếp theo.
/// Mirror `CaroHandler::after_accepted_move`.
fn after_accepted_move(
    store: &mut CaroStore,
    users: &mut dyn CaroUserStats,
    outcome: MoveOutcome,
    now: u64,
) -> (CaroSession, Option<Value>) {
    if outcome.finished {
        let event = settle_scores(
            users,
            &outcome.session,
            outcome.winner_symbol,
            None,
            outcome.draw,
            None,
            now,
        );
        let session = outcome.session.clone();
        store.finish(&session.thread_id);
        return (session, Some(event));
    }
    let mut session = outcome.session;
    if session.mode == Mode::Solo {
        if let Some(current) = session.turn_player() {
            if current.kind == PlayerKind::Bot {
                match store.bot_move(&session.thread_id) {
                    Ok(bot_outcome) => {
                        if bot_outcome.finished {
                            let event = settle_scores(
                                users,
                                &bot_outcome.session,
                                bot_outcome.winner_symbol,
                                None,
                                bot_outcome.draw,
                                None,
                                now,
                            );
                            let session = bot_outcome.session.clone();
                            store.finish(&session.thread_id);
                            return (session, Some(event));
                        }
                        session = bot_outcome.session;
                    }
                    Err(_) => {
                        if session.board.iter().all(|c| c.is_some()) {
                            let event = settle_scores(users, &session, None, None, true, None, now);
                            let session = session.clone();
                            store.finish(&session.thread_id);
                            return (session, Some(event));
                        }
                    }
                }
            }
        }
    }
    schedule_turn(store, &session.thread_id);
    let latest = store.get(&session.thread_id).unwrap_or(session);
    (latest, None)
}

/// Gửi sự kiện kết thúc ván về nhóm (§2b): card Canvas + caption,
/// dedup theo hash nội dung ván (1 ván chỉ 1 tin riêng).
fn spawn_event(ps: &Arc<PanelState>, thread_id: &str, event: Value) {
    let caption = event
        .get("caption")
        .and_then(|v| v.as_str())
        .unwrap_or("Caro")
        .to_string();
    let mentions = match (
        event.get("mention_uid").and_then(|v| v.as_str()),
        event.get("mention_name").and_then(|v| v.as_str()),
    ) {
        (Some(uid), Some(name)) if !uid.is_empty() => vec![zalo::SendMention {
            uid: uid.to_string(),
            pos: 0,
            len: format!("@{name}").encode_utf16().count() as i64,
        }],
        _ => vec![],
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    event.to_string().hash(&mut hasher);
    let key = format!("caro-event:{thread_id}:{:x}", hasher.finish());
    crate::game_api::post_game_event_card(ps, &key, thread_id, event, caption, mentions);
}

/// GET /game/api/caro/state?t=... — polling 2s của web.
pub async fn state(ps: &Arc<PanelState>, token: &GameToken) -> Response {
    if !ps.game_enabled(&token.thread_id, "caro").await {
        return err(403, "Caro đang tắt trong nhóm này.");
    }
    let now = now_ms();
    let event = {
        let mut stats = persistent_game_stats().lock().unwrap_or_else(|e| e.into_inner());
        let mut g = games().lock().unwrap_or_else(|e| e.into_inner());
        check_timeouts(&mut g.caro, &mut *stats, &token.thread_id, now)
    };
    if let Some(event) = event {
        spawn_event(ps, &token.thread_id, event);
    }
    let g = games().lock().unwrap_or_else(|e| e.into_inner());
    match current_or_last(&g.caro, &token.thread_id) {
        Some(session) => ok_state(&session, &token.uid),
        None => {
            let board: Vec<Value> = vec![Value::Null; CELL_COUNT];
            Response::json(
                200,
                json!({ "ok": true, "state": { "status": "none", "mode": "solo", "board": board, "turn": "X", "turn_name": "", "me": Value::Null, "players": [Value::Null, Value::Null], "moves": 0, "winner": Value::Null, "draw": false, "owner_id": "" } }),
            )
        }
    }
}

/// POST /game/api/caro/action — {"t","action","args":[]}.
pub async fn action(
    ps: &Arc<PanelState>,
    token: &GameToken,
    action: &str,
    args: &[String],
) -> Response {
    if !ps.game_enabled(&token.thread_id, "caro").await {
        return err(403, "Caro đang tắt trong nhóm này.");
    }
    let thread_id = token.thread_id.clone();
    let uid = token.uid.clone();
    let name = token_name(token).to_string();
    let now = now_ms();
    // Hết giờ lười trước khi xử action mới (ván có thể đã kết thúc
    // vì hết giờ trong lúc người chơi đang mở web).
    let timeout_event = {
        let mut stats = persistent_game_stats().lock().unwrap_or_else(|e| e.into_inner());
        let mut g = games().lock().unwrap_or_else(|e| e.into_inner());
        check_timeouts(&mut g.caro, &mut *stats, &thread_id, now)
    };
    if let Some(event) = timeout_event {
        spawn_event(ps, &thread_id, event);
    }
    let mut stats = persistent_game_stats().lock().unwrap_or_else(|e| e.into_inner());
    let mut g = games().lock().unwrap_or_else(|e| e.into_inner());
    // Chặn mở Caro khi nhóm đang có Nối Từ/Ghép Chữ (như chat) —
    // tính TRƯỚC khi mượn `&mut g.caro` (tránh lỗi borrow).
    let other_busy = g.noitu.is_active(&thread_id)
        || g.noitu_quick.is_active(&thread_id)
        || g.noitu_rooms.get(&thread_id).is_some()
        || g.ghepchu.is_busy(&thread_id, now as i64);
    let store = &mut g.caro;
    let users = &mut *stats;
    match action {
        "new_solo" => {
            let symbol = if args.first().map(|s| s.as_str()) == Some("O") {
                'O'
            } else {
                'X'
            };
            let order = args.get(1).map(|s| s.as_str());
            let human_first = match order {
                Some("sau") => false,
                Some("truoc") => true,
                _ => symbol == 'X',
            };
            if other_busy {
                return err(
                    409,
                    "Nhóm đang có game Nối Từ/Ghép Chữ. Hãy kết thúc game hiện tại trước khi mở Caro.",
                );
            }
            match store.start_solo(&thread_id, &uid, &name, symbol, human_first) {
                Err(_) => err(409, "Nhóm đang có ván Caro. Hủy ván cũ rồi tạo ván mới."),
                Ok(mut session) => {
                    if !human_first {
                        if let Ok(bot_outcome) = store.bot_move(&thread_id) {
                            if bot_outcome.finished {
                                let event = settle_scores(
                                    users,
                                    &bot_outcome.session,
                                    bot_outcome.winner_symbol,
                                    None,
                                    bot_outcome.draw,
                                    None,
                                    now,
                                );
                                let session = bot_outcome.session.clone();
                                store.finish(&session.thread_id);
                                spawn_event(ps, &thread_id, event);
                                return ok_state(&session, &uid);
                            }
                            session = store.get(&thread_id).unwrap_or(bot_outcome.session);
                        }
                    }
                    schedule_turn(store, &thread_id);
                    let session = store.get(&thread_id).unwrap_or(session);
                    ok_state(&session, &uid)
                }
            }
        }
        "new_pvp" => {
            let symbol = if args.first().map(|s| s.as_str()) == Some("O") {
                'O'
            } else {
                'X'
            };
            if other_busy {
                return err(
                    409,
                    "Nhóm đang có game Nối Từ/Ghép Chữ. Hãy kết thúc game hiện tại trước khi mở Caro.",
                );
            }
            match store.start_pvp(&thread_id, &uid, &name, symbol) {
                Err(_) => err(409, "Nhóm đang có ván Caro. Hủy ván cũ rồi tạo ván mới."),
                Ok(session) => {
                    let _ = store.schedule_lobby_timeout(&thread_id);
                    let session = store.get(&thread_id).unwrap_or(session);
                    ok_state(&session, &uid)
                }
            }
        }
        "join" => match store.join(&thread_id, &uid, &name) {
            Ok((session, _)) => {
                schedule_turn(store, &thread_id);
                let session = store.get(&thread_id).unwrap_or(session);
                ok_state(&session, &uid)
            }
            Err(code) => {
                let msg = match code {
                    "NO_GAME" => "Chưa có phòng Caro. Tạo phòng PvP trước.",
                    "NOT_WAITING" => "Phòng Caro không còn chờ người tham gia.",
                    "OWNER_CANNOT_JOIN" => "Bạn là chủ phòng; hãy chờ người chơi khác tham gia.",
                    "FULL" => "Phòng Caro đã đủ 2 người.",
                    _ => "Không thể tham gia phòng Caro.",
                };
                err(409, msg)
            }
        },
        "move" => {
            let cell: u32 = match args.first().and_then(|s| s.parse::<u32>().ok()) {
                Some(c) => c,
                None => return err(400, "Ô không hợp lệ. Chọn ô 1–256."),
            };
            match store.play_move(&thread_id, &uid, cell) {
                Ok(outcome) => {
                    let (session, event) = after_accepted_move(store, users, outcome, now);
                    if let Some(event) = event {
                        spawn_event(ps, &thread_id, event);
                    }
                    ok_state(&session, &uid)
                }
                Err(code) => {
                    let msg = match code {
                        "NOT_TURN" => "Chưa đến lượt bạn.",
                        "OUT_OF_RANGE" => "Ô không hợp lệ. Hãy chọn ô 1–256.",
                        "OCCUPIED" => "Ô này đã có quân. Hãy chọn ô khác.",
                        "NO_GAME" => "Ván Caro đã kết thúc.",
                        "NOT_PLAYER" => "Bạn không tham gia ván Caro này.",
                        _ => "Không thể đánh ô này.",
                    };
                    err(409, msg)
                }
            }
        }
        "resign" => match store.resign(&thread_id, &uid) {
            Ok(end) => {
                let event = settle_scores(
                    users,
                    &end.session,
                    Some(end.winner_symbol),
                    Some(end.loser_symbol),
                    false,
                    Some("resign"),
                    now,
                );
                let session = end.session.clone();
                store.finish(&thread_id);
                spawn_event(ps, &thread_id, event);
                ok_state(&session, &uid)
            }
            Err(_) => err(409, "Không có ván Caro đang chạy."),
        },
        "leave" => match store.leave(&thread_id, &uid) {
            Ok(out) => {
                if out.cancelled {
                    let session = out.session.clone();
                    store.finish(&thread_id);
                    ok_state(&session, &uid)
                } else if let Some(end) = out.end {
                    let event = settle_scores(
                        users,
                        &end.session,
                        Some(end.winner_symbol),
                        Some(end.loser_symbol),
                        false,
                        Some("leave"),
                        now,
                    );
                    let session = end.session.clone();
                    store.finish(&thread_id);
                    spawn_event(ps, &thread_id, event);
                    ok_state(&session, &uid)
                } else {
                    err(409, "Không thể rời phòng.")
                }
            }
            Err(_) => err(409, "Bạn không ở trong phòng Caro này."),
        },
        "stop" => {
            let session = match store.get(&thread_id) {
                Some(s) => s,
                None => return err(409, "Không có ván Caro đang chạy."),
            };
            if session.owner_id != uid && !ps.is_admin_uid(&uid) {
                return err(403, "Chỉ chủ phòng hoặc Admin mới được hủy ván.");
            }
            let stopped = store.stop(&thread_id).unwrap_or(session);
            store.finish(&thread_id);
            ok_state(&stopped, &uid)
        }
        _ => err(400, "Action không hỗ trợ."),
    }
}
