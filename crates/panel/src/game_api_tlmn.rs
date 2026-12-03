//! API web Tiến Lên Miền Nam (DESIGN.md §5/§8) — gọi THẲNG engine
//! hiện có (`TlmnHandler::handle_command` / `handle_incoming` / các
//! hàm timer), KHÔNG viết lại luật.
//!
//! - `POST /game/api/tlmn/action` — body `{"t","action","args"}`.
//! - `GET /game/api/tlmn/state?t=...` — polling 2s cho multiplayer.
//!
//! Timer (đếm ngược 10s / lượt 60s / sảnh 60s) KHÔNG chạy bằng task
//! nền riêng: mỗi request (action/state) đều "quay" timer quá hạn
//! trước (`drive_timers`) — polling 2s của client là nhịp quay.
//! Ván kết thúc → đúng 1 tin card riêng vào nhóm (§2b) qua
//! `post_game_event`; lượt đánh thường KHÔNG gửi tin.
//!
//! Mọi action đều dùng `uid`/`thread_id`/`name` trong token, KHÔNG
//! tin `uid` client gửi. Tay bài chỉ trả cho đúng người (không lộ
//! bài người khác).

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};

use crate::game_api::{post_game_event_card, validate_game_token};
use crate::PanelState;
use games::cards::{Card, ComboKind};
use games::escrow::{
    pay_ledger, reconcile_pending, refund_room, settle_room, tlmn_reserve_per_player,
    EscrowPlayer,
};
use games::game_token::GameToken;
use games::room_persist::{tlmn_from_json, tlmn_to_json};
use games::tlmn::{RoomStatus, TlmnLobbyTicket, TlmnRoom};
use games::tlmn_cmd::{
    self, TlmnEffect, TlmnIncoming, TlmnInput, TlmnOutput, TlmnWallet, TlmnWalletData,
};
use games::{games, now_ms};

/// Khóa std Mutex, tự phục hồi khi poisoned (cùng mẫu `lock_recover`
/// trong fun.rs — một lần panic của holder trước không được kẹt ván).
fn lock_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn err(msg: &str) -> Value {
    json!({ "ok": false, "error": msg })
}

/// 1 lá bài thành JSON cho frontend.
fn card_json(card: &Card) -> Value {
    json!({
        "id": card.id(),
        "code": card.code(),
        "rank": card.rank,
        "suit": card.suit.code(),
        "label": card.label(),
        "red": matches!(card.suit, games::cards::Suit::Hearts | games::cards::Suit::Diamonds),
    })
}

fn combo_kind_label(kind: ComboKind) -> &'static str {
    match kind {
        ComboKind::Single => "Lẻ",
        ComboKind::Pair => "Đôi",
        ComboKind::Triple => "Sám cô",
        ComboKind::Straight => "Sảnh",
        ComboKind::PairRun => "Đôi thông",
        ComboKind::FourKind => "Tứ quý",
    }
}

fn status_str(status: RoomStatus) -> &'static str {
    match status {
        RoomStatus::Waiting => "waiting",
        RoomStatus::Playing => "playing",
        RoomStatus::Finished => "finished",
    }
}

fn secs_left(deadline_ms: Option<u64>) -> u64 {
    match deadline_ms {
        Some(d) => d.saturating_sub(now_ms()).div_ceil(1000),
        None => 0,
    }
}

/// State đầy đủ cho frontend: phòng + bài của mình + ví.
/// `message`: thông báo của action vừa chạy (polling thì "").
fn tlmn_state_json(
    room: Option<&TlmnRoom>,
    uid: &str,
    wallet: &TlmnWalletData,
    message: &str,
) -> Value {
    let (tier_icon, tier_name) = tlmn_cmd::tlmn_tier(wallet.coins);
    let wallet_json = json!({
        "coins": wallet.coins,
        "games": wallet.games,
        "wins": wallet.wins,
        "losses": wallet.losses,
        "tier": tier_name,
        "tierIcon": tier_icon,
    });
    let Some(room) = room else {
        return json!({ "room": Value::Null, "wallet": wallet_json, "message": message });
    };
    let waiting = room.status == RoomStatus::Waiting;
    let players: Vec<Value> = room
        .players
        .iter()
        .map(|p| {
            let place = room
                .results
                .iter()
                .find(|r| r.0 == p.uid)
                .map(|r| r.2)
                .unwrap_or(0);
            json!({
                "uid": p.uid,
                "name": p.name,
                "handCount": if waiting { Value::Null } else { json!(room.hand_count(&p.uid)) },
                "place": place,
                "ai": p.ai,
            })
        })
        .collect();
    let my_hand: Vec<Value> = room
        .hands
        .get(uid)
        .map(|h| h.iter().map(card_json).collect())
        .unwrap_or_default();
    let last_play = room.last_play.as_ref().map(|combo| {
        json!({
            "name": room.player_name(&room.last_play_uid),
            "type": combo_kind_label(combo.kind),
            "cards": combo.cards.iter().map(card_json).collect::<Vec<_>>(),
        })
    });
    let winner = room
        .results
        .iter()
        .min_by_key(|r| r.2)
        .map(|r| (r.0.clone(), r.1.clone()));
    let loser = room
        .results
        .iter()
        .max_by_key(|r| r.2)
        .map(|r| (r.0.clone(), r.1.clone()));
    let settlement_text = room
        .settlement
        .as_ref()
        .map(|_| tlmn_cmd::tlmn_settlement_text(room, None));
    json!({
        "room": {
            "id": room.id,
            "status": status_str(room.status),
            "bet": room.bet,
            "practice": room.practice,
            "ownerId": room.owner_id,
            "ownerName": room.owner_name,
            "players": players,
            "turnUid": room.turn_uid,
            "turnName": room.player_name(&room.turn_uid),
            "turnSecsLeft": secs_left(room.turn_deadline_ms),
            "countdownSecs": room.countdown_remaining_secs(),
            "lobbySecsLeft": secs_left(room.lobby_deadline_ms),
            "lastPlay": last_play,
            "passed": room.passed.iter().cloned().collect::<Vec<_>>(),
            "myHand": my_hand,
            "isTurn": uid == room.turn_uid,
            "isPlayer": room.is_player(uid),
            "isOwner": uid == room.owner_id,
            "winnerUid": winner.as_ref().map(|w| w.0.clone()),
            "winnerName": winner.as_ref().map(|w| w.1.clone()),
            "loserUid": loser.as_ref().map(|w| w.0.clone()),
            "loserName": loser.as_ref().map(|w| w.1.clone()),
            "settlementText": settlement_text,
            "results": room.results.iter().map(|r| json!({
                "uid": r.0, "name": r.1, "place": r.2, "left": r.3,
            })).collect::<Vec<_>>(),
        },
        "wallet": wallet_json,
        "message": message,
    })
}

/// Ví của người chơi (đọc từ `data/tlmn_wallet.json` qua global).
fn load_wallet(uid: &str) -> TlmnWalletData {
    let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
    wallet.load(uid)
}

/// Áp effect của `TlmnOutput` trong bối cảnh web:
/// - `RemoveRoom`: xóa bàn khỏi RAM + xóa snapshot bền.
/// - `ScheduleTurn` / `ScheduleCountdown` / `ScheduleLobby` /
///   `CancelTurn`: BỎ — timer quay lười bằng `drive_timers`.
/// - `SendPrivate`: BỎ — bài hiện trên web, không DM.
/// - `SetGameEnabled`: không dùng trên web.
/// Trả `(phòng vừa kết thúc (nếu có), message)`. Phòng kết thúc được
/// chụp TRƯỚC khi xóa để còn dữ kiện gửi tin sự kiện (§2b).
async fn apply_output(ps: &Arc<PanelState>, thread_id: &str, out: TlmnOutput) -> (Option<TlmnRoom>, String) {
    let message = out.joined_text();
    let room_before = lock_recover(games()).tlmn.get(thread_id);
    let finished = room_before.as_ref().filter(|r| {
        r.status == RoomStatus::Finished && r.settlement.is_some()
    });
    let mut removed = false;
    for effect in &out.effects {
        if matches!(effect, TlmnEffect::RemoveRoom) {
            lock_recover(games()).tlmn.remove(thread_id);
            removed = true;
        }
    }
    if removed {
        ps.save_tlmn_room(thread_id, None).await;
    } else {
        // Bind owned trước: guard tạm của `lock_recover(games())`
        // trong scrutinee `if let` sẽ sống tới hết khối `if let`
        // (kể cả qua `.await`) làm future !Send — phải drop trước.
        let saved = lock_recover(games()).tlmn.get(thread_id);
        if let Some(room) = saved {
            ps.save_tlmn_room(thread_id, Some(tlmn_to_json(&room)))
                .await;
        }
    }
    (finished.cloned(), message)
}

/// Gửi tin sự kiện ván kết thúc (§2b): đúng 1 tin card riêng
/// (ai thắng, ai về bét). Chống trùng bằng key phòng + giờ tạo.
fn post_finished_event(ps: &Arc<PanelState>, room: &TlmnRoom) {
    if room.settlement.is_none() || room.winner_uid.is_empty() {
        return;
    }
    let winner_name = room.player_name(&room.winner_uid);
    let loser_name = room
        .results
        .iter()
        .max_by_key(|r| r.2)
        .map(|r| r.1.clone())
        .unwrap_or_else(|| "—".to_string());
    let settle_lines: Vec<String> = tlmn_cmd::tlmn_settlement_text(room, None)
        .lines()
        .map(|l| l.to_string())
        .collect();
    let mut lines = vec![
        format!("🏆 {} thắng ván", winner_name),
        format!("💸 {} về bét", loser_name),
    ];
    for l in settle_lines.iter().skip(1).take(4) {
        if !l.trim().is_empty() {
            lines.push(l.clone());
        }
    }
    let spec = json!({
        "type": "card",
        "title": "TIẾN LÊN MIỀN NAM",
        "subtitle": format!("Ván #{} — kết thúc", room.id),
        "chip": "JOHNTRAN",
        "brand": "GAME WEB",
        "sections": [{ "title": "KẾT QUẢ", "lines": lines }],
    });
    let caption = format!(
        "@{winner_name}\nJOHNTRAN\n🏆 {winner_name} thắng ván Tiến Lên #{} — {loser_name} về bét.",
        room.id
    );
    let mentions = vec![zalo::SendMention {
        uid: room.winner_uid.clone(),
        pos: 0,
        len: format!("@{winner_name}").encode_utf16().count() as i64,
    }];
    let key = format!(
        "tlmn-finished:{}:{}:{}",
        room.thread_id, room.id, room.created_at_ms
    );
    post_game_event_card(ps, &key, &room.thread_id, spec, caption, mentions);
}

/// Khôi phục bàn từ snapshot bền khi RAM chưa có (sau restart) —
/// port rút gọn `restore_tlmn_room` trong fun.rs (không spawn timer,
/// không queue notice: `drive_timers` quay tiếp deadline).
/// Trả true khi đã khôi phục/xử lý xong snapshot.
async fn restore_tlmn_room(ps: &Arc<PanelState>, thread_id: &str) -> bool {
    if lock_recover(games()).tlmn.get(thread_id).is_some() {
        return false;
    }
    let Some(saved) = ps.tlmn_room_snapshot(thread_id).await else {
        return false;
    };
    let Some(mut room) = tlmn_from_json(&saved) else {
        eprintln!("[game] tlmn_room luu ben khong doc duoc, giu nguyen de doi soat");
        return false;
    };
    let outcome = {
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        reconcile_pending(&mut room.escrow, &ledger);
        match room.status {
            RoomStatus::Waiting => {
                if let Some(deadline) = room.start_countdown_at_ms {
                    let reserve =
                        tlmn_reserve_per_player(room.bet, room.practice);
                    let locked_ok = room.practice
                        || (room.escrow.locked.len() == room.players.len()
                            && room.players.iter().all(|p| {
                                room.escrow.locked.get(&p.uid).copied().unwrap_or(0) >= reserve
                            })
                            && deadline > now_ms());
                    if locked_ok {
                        lock_recover(games()).tlmn.restore(room);
                        RestoreAction::Keep
                    } else if refund_room(&mut *wallet, &mut *ledger, &mut room.escrow, &room.id) {
                        RestoreAction::Clear
                    } else {
                        lock_recover(games()).tlmn.restore(room);
                        RestoreAction::Keep
                    }
                } else if refund_room(&mut *wallet, &mut *ledger, &mut room.escrow, &room.id) {
                    RestoreAction::Clear
                } else {
                    lock_recover(games()).tlmn.restore(room);
                    RestoreAction::Keep
                }
            }
            RoomStatus::Playing => {
                lock_recover(games()).tlmn.restore(room);
                RestoreAction::Keep
            }
            RoomStatus::Finished => {
                if !room.escrow.settled
                    && room.settlement.is_some()
                    && !room.escrow.locked.is_empty()
                {
                    let players: Vec<EscrowPlayer> = room
                        .players
                        .iter()
                        .map(|p| EscrowPlayer {
                            uid: p.uid.clone(),
                            name: p.name.clone(),
                        })
                        .collect();
                    let token = if room.game_token.is_empty() {
                        room.id.clone()
                    } else {
                        room.game_token.clone()
                    };
                    let net = room
                        .settlement
                        .as_ref()
                        .map(|s| s.net.clone())
                        .unwrap_or_default();
                    let mut escrow = room.escrow.clone();
                    match settle_room(
                        &mut *wallet,
                        &mut *ledger,
                        &mut escrow,
                        &token,
                        &players,
                        &net,
                        &room.winner_uid,
                        "tlmn-settle-rules-v2",
                        Some("tlmn-settlement-topup"),
                    ) {
                        Ok(_) => RestoreAction::Clear,
                        Err(_) => {
                            room.escrow = escrow;
                            lock_recover(games()).tlmn.restore(room);
                            RestoreAction::Keep
                        }
                    }
                } else {
                    RestoreAction::Clear
                }
            }
        }
    };
    match outcome {
        RestoreAction::Clear => {
            ps.save_tlmn_room(thread_id, None).await;
        }
        RestoreAction::Keep => {
            // Như apply_output: bind owned trước, tránh guard tạm
            // của `lock_recover(games())` sống qua `.await` (!Send).
            let saved = lock_recover(games()).tlmn.get(thread_id);
            if let Some(room) = saved {
                ps.save_tlmn_room(thread_id, Some(tlmn_to_json(&room)))
                    .await;
            }
        }
    }
    true
}

enum RestoreAction {
    Keep,
    Clear,
}

/// Quay các timer quá hạn (đếm ngược 10s / lượt 60s / sảnh 60s).
/// Trả phòng vừa kết thúc do timer (nếu có) để gửi tin sự kiện.
async fn drive_timers(ps: &Arc<PanelState>, tok: &GameToken) -> Option<TlmnRoom> {
    let mut finished: Option<TlmnRoom> = None;
    for _ in 0..4 {
        let now = now_ms();
        let room = lock_recover(games()).tlmn.get(&tok.thread_id);
        let Some(room) = room else { break };
        let out = {
            let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
            let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            if let Some(deadline) = room.start_countdown_at_ms {
                if now >= deadline {
                    Some(handler.handle_countdown_complete(&mut g, &mut *wallet, &mut *ledger, &tok.thread_id, deadline))
                } else {
                    None
                }
            } else if let Some(deadline) = room.lobby_deadline_ms {
                if now >= deadline {
                    let ticket = TlmnLobbyTicket {
                        deadline_ms: deadline,
                        token: room.lobby_token,
                    };
                    Some(handler.handle_lobby_timeout(&mut g, &mut *wallet, &mut *ledger, &tok.thread_id, ticket, now))
                } else {
                    None
                }
            } else if room.status == RoomStatus::Playing {
                match room.turn_deadline_ms {
                    Some(deadline) if now >= deadline => Some(
                        handler.handle_turn_timeout(&mut g, &mut *wallet, &mut *ledger, &tok.thread_id, &room.turn_uid.clone()),
                    ),
                    _ => None,
                }
            } else {
                None
            }
        };
        let Some(out) = out else { break };
        let (f, _) = apply_output(ps, &tok.thread_id, out).await;
        if f.is_some() {
            finished = f;
            break;
        }
    }
    finished
}

/// Chạy 1 action web qua engine chat (map action → args cũ).
fn run_tlmn_action(tok: &GameToken, action: &str, args: &[String], is_admin: bool) -> TlmnOutput {
    let input = |a: Vec<String>| TlmnInput {
        thread_id: tok.thread_id.clone(),
        uid: tok.uid.clone(),
        name: if tok.name.trim().is_empty() {
            tok.uid.clone()
        } else {
            tok.name.clone()
        },
        args: a,
        prefix: "/".to_string(),
        is_admin,
        is_group: true,
        game_enabled: true,
        mentions: Vec::new(),
        msg_id: String::new(),
        now_ms: now_ms(),
    };
    let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
    let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
    let mut ledger = lock_recover(pay_ledger());
    let mut g = lock_recover(games());
    match action {
        "create" | "go" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["go".into()])),
        "join" => {
            let mut a = vec!["join".to_string()];
            if let Some(code) = args.first() {
                a.push(code.clone());
            }
            handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(a))
        }
        "start" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["start".into()])),
        "leave" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["leave".into()])),
        "stop" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["stop".into()])),
        "bet" => {
            let amount = args.first().cloned().unwrap_or_default();
            handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["cuoc".into(), amount]))
        }
        "pass" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["pass".into()])),
        "hint" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["goiy".into()])),
        "auto" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["auto".into()])),
        "practice" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["ai".into()])),
        "info" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["info".into()])),
        "status" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["status".into()])),
        "bxh" => handler.handle_command(&mut g, &mut *wallet, &mut *ledger, input(vec!["bxh".into()])),
        "play" => handler.handle_incoming(
            &mut g,
            &mut *wallet,
            &mut *ledger,
            TlmnIncoming {
                thread_id: tok.thread_id.clone(),
                uid: tok.uid.clone(),
                name: if tok.name.trim().is_empty() {
                    tok.uid.clone()
                } else {
                    tok.name.clone()
                },
                text: args.join(" "),
                is_admin,
                is_group: true,
                game_enabled: true,
                now_ms: now_ms(),
            },
        ),
        _ => TlmnOutput::text("Không rõ thao tác, tải lại trang rồi thử lại."),
    }
}

/// `POST /game/api/tlmn/action` — body `{"t","action","args"}`.
pub async fn handle_action(ps: &Arc<PanelState>, body: &Value) -> Value {
    let token = body.get("t").and_then(|v| v.as_str()).unwrap_or("");
    let Some(tok) = validate_game_token(token, "tlmn") else {
        return err("Link hết hạn — gõ lại /tlmn trong nhóm để lấy link mới.");
    };
    if !ps.tlmn_game_enabled(&tok.thread_id).await {
        return err("🚫 Game Tiến Lên đã tắt trong nhóm này.");
    }
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let args: Vec<String> = body
        .get("args")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    restore_tlmn_room(ps, &tok.thread_id).await;
    if let Some(finished) = drive_timers(ps, &tok).await {
        post_finished_event(ps, &finished);
    }
    let is_admin = ps.is_game_admin(&tok.uid);
    let out = run_tlmn_action(&tok, action, &args, is_admin);
    let (finished, message) = apply_output(ps, &tok.thread_id, out).await;
    if let Some(finished) = finished {
        post_finished_event(ps, &finished);
    }
    let room = lock_recover(games()).tlmn.get(&tok.thread_id);
    let wallet = load_wallet(&tok.uid);
    let mut v = json!({ "ok": true, "state": tlmn_state_json(room.as_ref(), &tok.uid, &wallet, &message) });
    if message.is_empty() {
        v["state"]["message"] = Value::String(String::new());
    }
    v
}

/// `GET /game/api/tlmn/state?t=...` — polling 2s.
pub async fn handle_state(ps: &Arc<PanelState>, token: &str) -> Value {
    let Some(tok) = validate_game_token(token, "tlmn") else {
        return err("Link hết hạn — gõ lại /tlmn trong nhóm để lấy link mới.");
    };
    if !ps.tlmn_game_enabled(&tok.thread_id).await {
        return err("🚫 Game Tiến Lên đã tắt trong nhóm này.");
    }
    restore_tlmn_room(ps, &tok.thread_id).await;
    if let Some(finished) = drive_timers(ps, &tok).await {
        post_finished_event(ps, &finished);
    }
    let room = lock_recover(games()).tlmn.get(&tok.thread_id);
    let wallet = load_wallet(&tok.uid);
    json!({ "ok": true, "state": tlmn_state_json(room.as_ref(), &tok.uid, &wallet, "") })
}
