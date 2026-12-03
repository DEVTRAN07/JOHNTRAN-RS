//! API web cho Sâm Lốc (§5/§8 DESIGN.md) — gọi thẳng engine hiện có
//! (`games::sam_cmd::SamHandler`), KHÔNG viết lại luật.
//!
//! Web dùng lazy deadline processing: mỗi request state/action kiểm tra
//! `turn_deadline_ms` / `start_countdown_at_ms` / `lobby_deadline_ms`
//! rồi gọi `handle_turn_timeout` / `handle_countdown_complete` /
//! `handle_lobby_timeout` (không spawn timer chat cho ván web — timer
//! chat gửi card bàn + DM vào nhóm khi timeout, vi phạm §2b).
//! Nếu không ai poll thì ván đứng yên.
//!
//! Effect engine: `RemoveRoom`/`Schedule*`/`SendPrivate` đều BỎ QUA —
//! bàn Finished giữ trong RAM + persist snapshot để frontend còn hiện
//! kết quả/quyết toán; bài xem trên web qua state API; deadline do
//! polling lười xử lý. Ván kết thúc → đúng 1 tin card riêng (§2b).
//!
//! Thứ tự khóa cố định như adapter: handler → wallet → ledger → games
//! (khóa std Mutex, KHÔNG giữ qua `.await`).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use games::escrow::{pay_ledger, SettleRow};
use games::game_token::GameToken;
use games::room_persist::sam_to_json;
use games::sam::{RoomStatus, SamLobbyTicket, SamRoom, SamStatus};
use games::sam_cmd::{sam_canvas_spec, sam_handler, sam_settlement_text, SamInput, SamOutput};
use games::tlmn_cmd::{mem_tlmn_wallet, TlmnWallet};
use games::games;
use serde_json::{json, Value};

use crate::game_api::{api_err, post_game_event_card};
use crate::routes::Response;
use crate::PanelState;

/// Khóa Mutex, tự phục hồi khi poisoned (cùng mẫu adapter).
fn lock_recover<'a, T>(m: &'a Mutex<T>) -> MutexGuard<'a, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Tên hiển thị web: body `name` (tùy chọn, chỉ để hiển thị) — 1 dòng,
/// tối đa 40 ký tự, bỏ ký tự điều khiển; rỗng → dùng uid.
fn clean_web_name(name: &str, uid: &str) -> String {
    let first = name.lines().next().unwrap_or("").trim();
    let clean: String = first
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect();
    let clean = clean.trim().to_string();
    if clean.is_empty() {
        uid.to_string()
    } else {
        clean
    }
}

/// Text chat-ism trong engine ra web: "Gõ !sam go…" → "Gõ /sam go…".
fn web_text(text: &str) -> String {
    text.replace("!sam", "/sam")
}

/// Gọi 1 lệnh engine với uid trong token (KHÔNG tin uid client gửi).
fn run_command(thread_id: &str, uid: &str, name: &str, args: &[String]) -> SamOutput {
    let mut handler = lock_recover(sam_handler());
    let mut wallet = lock_recover(mem_tlmn_wallet());
    let mut ledger = lock_recover(pay_ledger());
    let mut g = lock_recover(games());
    handler.handle_command(
        &mut g,
        &mut *wallet,
        &mut *ledger,
        SamInput {
            thread_id: thread_id.to_string(),
            uid: uid.to_string(),
            name: name.to_string(),
            args: args.to_vec(),
            prefix: "/".to_string(),
            is_group: true,
            now_ms: now_ms(),
        },
    )
}

/// Sự kiện ván kết thúc (§2b): card bàn + caption kết quả, tag người thắng.
/// Trả `None` khi bàn chưa kết thúc. Key dedup ổn định theo bàn
/// (thread + mã bàn 5 số) — 1 ván chỉ 1 tin riêng.
struct SamFinishedEvent {
    key: String,
    spec: Value,
    caption: String,
    mentions: Vec<zalo::SendMention>,
}

/// Sự kiện ván kết thúc (§2b): card bàn + caption kết quả, tag người thắng.
/// Trả `None` khi bàn chưa kết thúc.
fn finished_event(room: &SamRoom) -> Option<SamFinishedEvent> {
    if room.status != RoomStatus::Finished {
        return None;
    }
    let winner_uid = room.winner_uid.clone();
    let winner_name = room.player_name(&winner_uid);
    // Hàng quyết toán từ settlement + số dư ví hiện tại (đã trừ/cộng xong).
    let rows: Vec<SettleRow> = {
        let mut wallet = lock_recover(mem_tlmn_wallet());
        room.players
            .iter()
            .map(|p| {
                let change = room
                    .settlement
                    .as_ref()
                    .and_then(|s| s.net.get(&p.uid).copied())
                    .unwrap_or(0);
                let coins = wallet.load(&p.uid).coins;
                SettleRow {
                    uid: p.uid.clone(),
                    name: p.name.clone(),
                    change,
                    coins,
                }
            })
            .collect()
    };
    let text = web_text(&sam_settlement_text(room, Some(&rows)));
    let spec = sam_canvas_spec(room, "table", "");
    let caption = format!("@{winner_name}\nJOHNTRAN\n{text}");
    let tag = format!("@{winner_name}");
    Some(SamFinishedEvent {
        key: format!("sam-finished:{}:{}", room.thread_id, room.id),
        spec,
        caption,
        mentions: vec![zalo::SendMention {
            uid: winner_uid,
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        }],
    })
}

/// Lazy deadline processing: countdown → lượt → sảnh chờ. Trả event
/// ván kết thúc nếu 1 deadline vừa kết thúc ván (chỉ 1 event/1 lần).
fn process_deadlines(thread_id: &str) -> Option<SamFinishedEvent> {
    let now = now_ms();
    // 1. Hết 10s đếm ngược → chia bài (hoặc tới trắng kết thúc ngay).
    let countdown = {
        let g = lock_recover(games());
        g.sam
            .get(thread_id)
            .and_then(|r| r.start_countdown_at_ms)
            .filter(|d| *d <= now)
    };
    if let Some(deadline) = countdown {
        let was_finished = {
            let g = lock_recover(games());
            g.sam
                .get(thread_id)
                .map(|r| r.status == RoomStatus::Finished)
                .unwrap_or(true)
        };
        {
            let mut handler = lock_recover(sam_handler());
            let mut wallet = lock_recover(mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            let _ = handler.handle_countdown_complete(&mut g, &mut *wallet, &mut *ledger, thread_id, deadline);
        }
        if !was_finished {
            // Lấy clone rồi THẢ khóa games trước khi finished_event
            // khóa ví (thứ tự khóa: ví trước, games sau — giữ khóa
            // games rồi khóa ví là ngược thứ tự, dễ deadlock).
            let room = {
                let g = lock_recover(games());
                g.sam.get(thread_id)
            };
            if let Some(room) = room {
                if let Some(ev) = finished_event(&room) {
                    return Some(ev);
                }
            }
        }
    }
    // 2. Hết 60s lượt → bot tự đánh/bỏ lượt (hoặc kết thúc ván).
    let turn = {
        let g = lock_recover(games());
        g.sam.get(thread_id).and_then(|r| {
            if r.status == RoomStatus::Playing {
                match r.turn_deadline_ms {
                    Some(d) if d <= now => Some(r.turn_uid.clone()),
                    _ => None,
                }
            } else {
                None
            }
        })
    };
    if let Some(uid) = turn {
        let was_finished = {
            let g = lock_recover(games());
            g.sam
                .get(thread_id)
                .map(|r| r.status == RoomStatus::Finished)
                .unwrap_or(true)
        };
        {
            let mut handler = lock_recover(sam_handler());
            let mut wallet = lock_recover(mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            let _ = handler.handle_turn_timeout(&mut g, &mut *wallet, &mut *ledger, thread_id, &uid);
        }
        if !was_finished {
            let room = {
                let g = lock_recover(games());
                g.sam.get(thread_id)
            };
            if let Some(room) = room {
                if let Some(ev) = finished_event(&room) {
                    return Some(ev);
                }
            }
        }
    }
    // 3. Hết 5 phút sảnh chờ → hủy bàn (không có sự kiện kết thúc ván).
    let lobby = {
        let g = lock_recover(games());
        g.sam.get(thread_id).and_then(|r| {
            if r.status == RoomStatus::Waiting {
                match (r.lobby_deadline_ms, r.lobby_token) {
                    // lobby_token: u64, 0 = chưa hề hẹn (tăng 1 mỗi lần
                    // schedule cùng lúc với deadline; expire_lobby còn
                    // tự stale-check vé nên vé cũ cũng an toàn).
                    (Some(d), t) if d <= now && t != 0 => Some(SamLobbyTicket {
                        deadline_ms: d,
                        token: t,
                    }),
                    _ => None,
                }
            } else {
                None
            }
        })
    };
    if let Some(ticket) = lobby {
        let mut handler = lock_recover(sam_handler());
        let mut wallet = lock_recover(mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let _ = handler.handle_lobby_timeout(&mut g, &mut *wallet, &mut *ledger, thread_id, ticket, now);
    }
    None
}

/// Lưu snapshot bàn vào ThreadData sau mỗi lần đổi (bền qua restart).
/// Bàn không còn → xóa key. Chạy sau khi đã thả khóa games.
async fn persist_room(ps: &Arc<PanelState>, thread_id: &str) {
    let value = {
        let g = lock_recover(games());
        g.sam.get(thread_id).map(|r| sam_to_json(&r))
    };
    let mut data = match store::threads::get_data(&ps.store, thread_id).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[game/sam] khong doc duoc ThreadData {thread_id}: {e}");
            return;
        }
    };
    data.sam_room = value;
    if let Err(e) = store::threads::set_data(&ps.store, thread_id, &data).await {
        eprintln!("[game/sam] khong luu duoc snapshot {thread_id}: {e}");
    }
}

/// State JSON cho frontend — KHÔNG bao giờ đưa bài của người khác.
/// `message`: text từ action vừa chạy (None khi chỉ poll state).
/// Nhận room đã clone (caller thả khóa games trước) — hàm này khóa ví
/// để đọc xu nên không được gọi trong lúc đang giữ khóa games.
fn state_json(room: Option<SamRoom>, uid: &str, message: Option<String>) -> Value {
    let coins = {
        let mut wallet = lock_recover(mem_tlmn_wallet());
        wallet.load(uid).coins
    };
    let Some(room) = room else {
        return json!({
            "room": null, "my_hand": [], "coins": coins,
            "me": uid, "is_player": false, "is_owner": false, "is_turn": false,
            "message": message,
        });
    };
    let is_player = room.is_player(uid);
    let is_owner = room.owner_id == uid;
    let is_turn = room.status == RoomStatus::Playing && room.turn_uid == uid;
    let my_hand: Vec<Value> = if is_player {
        let hand = room.hands.get(uid).cloned().unwrap_or_default();
        games::cards::sort_hand_sam(hand)
            .into_iter()
            .map(|c| {
                json!({
                    "rank": c.rank,
                    "suit": c.suit.code(),
                    "code": c.code(),
                    "label": c.label(),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let players: Vec<Value> = room
        .players
        .iter()
        .map(|p| {
            json!({
                "uid": p.uid,
                "name": p.name,
                "handCount": room.hand_count(&p.uid),
                "place": p.place,
                "isTurn": room.status == RoomStatus::Playing && room.turn_uid == p.uid,
            })
        })
        .collect();
    let last_play = room.last_play.as_ref().map(|c| {
        json!({
            "name": room.player_name(&room.last_play_uid),
            "kind": c.kind.label(),
            "cards": c.cards.iter().map(|card| json!({
                "rank": card.rank, "suit": card.suit.code(),
                "code": card.code(), "label": card.label(),
            })).collect::<Vec<_>>(),
        })
    });
    let sam_caller = if room.sam_caller_uid.is_empty() {
        Value::Null
    } else {
        json!({ "uid": room.sam_caller_uid, "name": room.player_name(&room.sam_caller_uid) })
    };
    let white_hand = room.white_hand.as_ref().map(|(uid, kind)| {
        json!({ "uid": uid, "name": room.player_name(uid), "kind": games::sam::white_hand_label(kind) })
    });
    let results: Vec<Value> = room
        .results
        .iter()
        .map(|(uid, name, place, left)| {
            json!({ "uid": uid, "name": name, "place": place, "left": left })
        })
        .collect();
    let settlement = room.settlement.as_ref().map(|s| {
        let net: Vec<Value> = room
            .players
            .iter()
            .map(|p| {
                json!({
                    "uid": p.uid,
                    "name": p.name,
                    "amount": s.net.get(&p.uid).copied().unwrap_or(0),
                })
            })
            .collect();
        json!({ "stake": s.stake, "net": net })
    });
    let status = match room.status {
        RoomStatus::Waiting => "waiting",
        RoomStatus::Playing => "playing",
        RoomStatus::Finished => "finished",
    };
    let sam_status = match room.sam_status {
        SamStatus::None => "none",
        SamStatus::Called => "called",
        SamStatus::Success => "success",
        SamStatus::Failed => "failed",
    };
    json!({
        "room": {
            "id": room.id,
            "status": status,
            "stake": room.stake,
            "owner_id": room.owner_id,
            "owner_name": room.owner_name,
            "players": players,
            "turn_uid": room.turn_uid,
            "turn_name": room.player_name(&room.turn_uid),
            "turn_deadline_ms": room.turn_deadline_ms,
            "countdown_secs": room.countdown_remaining_secs(),
            "last_play": last_play,
            "passed": room.passed.iter().cloned().collect::<Vec<_>>(),
            "sam_status": sam_status,
            "sam_caller": sam_caller,
            "white_hand": white_hand,
            "results": results,
            "settlement": settlement,
            "played_count": room.played_count,
        },
        "my_hand": my_hand,
        "coins": coins,
        "me": uid,
        "is_player": is_player,
        "is_owner": is_owner,
        "is_turn": is_turn,
        "message": message,
    })
}

/// POST /game/api/sam/action — map action web → `SamInput.args`,
/// gọi engine, persist snapshot, trả `{"ok":true,"state":{...}}`.
/// Ván vừa kết thúc → spawn `post_game_event` (1 tin riêng, §2b).
pub async fn handle_action(
    ps: &Arc<PanelState>,
    tok: &GameToken,
    action: &str,
    args: &[String],
    name: &str,
) -> Response {
    let thread_id = tok.thread_id.clone();
    let uid = tok.uid.clone();
    // Deadline lười trước action (ván có thể đã hết giờ từ poll trước).
    let mut pending_event = process_deadlines(&thread_id);
    let display_name = clean_web_name(name, &uid);
    // Action web → args engine. "play" nhận mã lá: ["3b","10ch"].
    let engine_args: Vec<String> = match action {
        "go" => vec!["go".to_string()],
        "join" => {
            let code = args.first().cloned().unwrap_or_default();
            vec!["join".to_string(), code]
        }
        "start" => vec!["start".to_string()],
        "baosam" => vec!["baosam".to_string()],
        "pass" => vec!["pass".to_string()],
        "leave" => vec!["leave".to_string()],
        "stop" => vec!["stop".to_string()],
        "cuoc" => {
            let amount = args.first().cloned().unwrap_or_default();
            vec!["cuoc".to_string(), amount]
        }
        "info" => vec!["info".to_string()],
        "help" => vec!["help".to_string()],
        "play" => args.to_vec(),
        _ => return api_err(400, "Không có thao tác này"),
    };
    let was_finished = {
        let g = lock_recover(games());
        g.sam
            .get(&thread_id)
            .map(|r| r.status == RoomStatus::Finished)
            .unwrap_or(false)
    };
    let out = run_command(&thread_id, &uid, &display_name, &engine_args);
    // Effect engine bỏ qua hết (xem đầu file): RemoveRoom/Schedule*/
    // SendPrivate không áp dụng cho ván web.
    let _ = &out.effects;
    let text = web_text(&out.joined_text());
    let message = if text.trim().is_empty() {
        None
    } else {
        Some(text)
    };
    // Ván vừa kết thúc trong action này → 1 tin riêng (§2b).
    if !was_finished && pending_event.is_none() {
        let room = {
            let g = lock_recover(games());
            g.sam.get(&thread_id)
        };
        if let Some(room) = room {
            pending_event = finished_event(&room);
        }
    }
    persist_room(ps, &thread_id).await;
    if let Some(ev) = pending_event {
        let SamFinishedEvent { key, spec, caption, mentions } = ev;
        post_game_event_card(ps, &key, &thread_id, spec, caption, mentions);
    }
    let room = {
        let g = lock_recover(games());
        g.sam.get(&thread_id)
    };
    let state = state_json(room, &uid, message);
    Response::json(200, json!({ "ok": true, "state": state }))
}

/// GET /game/api/sam/state?t=... — polling: xử lý deadline lười rồi
/// trả state hiện tại. Không gửi sự kiện lại khi poll — event chỉ phát
/// khi 1 deadline/action vừa kết thúc ván.
pub async fn state_response(ps: &Arc<PanelState>, tok: &GameToken) -> Response {
    let thread_id = tok.thread_id.clone();
    let uid = tok.uid.clone();
    if let Some(ev) = process_deadlines(&thread_id) {
        persist_room(ps, &thread_id).await;
        let SamFinishedEvent { key, spec, caption, mentions } = ev;
        post_game_event_card(ps, &key, &thread_id, spec, caption, mentions);
    }
    let room = {
        let g = lock_recover(games());
        g.sam.get(&thread_id)
    };
    let state = state_json(room, &uid, None);
    Response::json(200, json!({ "ok": true, "state": state }))
}
