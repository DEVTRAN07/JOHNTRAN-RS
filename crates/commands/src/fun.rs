//! Nhóm game: caro, noitu, sam, tlmn — 4 hàm lệnh mỏng gọi sang games.
//!
//! Quy ước: mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`.
//! Router dựng CmdCtx rồi gọi hàm; nước đi bằng tin nhắn thường
//! (số ô Caro, cụm Nối Từ, mã lá bài...) cũng đi qua đây: router
//! truyền nội dung tin nhắn thường vào `args` (đã tách từ khóa lệnh).
//! Tên người chơi: lấy từ `CmdCtx::sender_name` (dName — router điền
//! từ `requester_profile`; chưa điền thì fallback về UID, xem
//! `CmdCtx::sender_display_name`).
//!
//! ĐÃ nối: card bàn Sâm/Tiến Lên (`sam_canvas_spec`/`tlmn_canvas_spec`
//! trong games + render ở adapter dưới đây), card bài riêng DM, tag
//! người đến lượt trên caption Tiến Lên (JS `buildTurnMentionCaption`).
//! ĐÃ nối: Ghép Chữ (`nt gc` — state machine `games::ghepchu`, thẻ Canvas
//! `ghepchu`, câu đố từ từ điển local qua `crate::dict` rồi rơi
//! về kho dự phòng 30 từ), tra nghĩa từ điển Nối Từ local (`nt check`
//! tra local trước rồi handler tra offline; `nt words` nạp pool nền),
//! lượt bot solo bí thì tra từ điển local (`find_dynamic_reply`).
//! Điểm Nối Từ + sao Caro bền qua restart (`PersistentGameStats`,
//! file `data/game_stats.json`, migrate 1 lần từ `data/store.json`).
//! CHƯA nối: canvas (các game khác vẫn gửi text thay cho card ảnh), ví xu Users thật
//! (settlement tính sổ vào `MemTlmnWallet` — đã bền qua restart nhờ file
//! JSON `data/tlmn_wallet.json`, nhưng chưa trừ/cộng ví Users Supabase),
//! BXH Sâm (JS cũng không có lệnh bxh cho Sâm).
//! ĐÃ nối: cờ bật/tắt game theo nhóm (`caro_enabled` / `noitu_enabled` /
//! `tlmn_enabled` trong `ThreadData`, mặc định bật như JS `!== false`;
//! Sâm không có on/off nên không có cờ); hẹn giờ hết lượt — effect
//! Schedule* spawn timer nền trong fun.rs (xem `spawn_caro_turn_timer`...),
//! timeout tự giải phóng ván;
//! thông báo timeout gửi kèm lệnh/tin game tiếp theo trong nhóm (xem
//! `PENDING_NOTICES` — timer không cầm được `&ZaloBot` để gửi ngay).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use crate::sent_registry;
use crate::{CmdCtx, CmdReply};
use games::caro;
use games::caro_cmd;
use games::clock::{
    lobby_clock_face, start_clock_face, CLOCK_LOBBY_TICK_MS, CLOCK_MAX_TICKS,
    CLOCK_START_TICK_MS,
};
use games::escrow::{
    pay_ledger, reconcile_pending, reconcile_pending_transfers, refund_room, settle_room,
    EscrowPlayer,
};
use games::game_stats;
use games::ghepchu;
use games::noitu_cmd;
use games::room_persist::{sam_from_json, sam_to_json, tlmn_from_json, tlmn_to_json};
use games::sam::{
    LOBBY_TIMEOUT_MS as SAM_LOBBY_TIMEOUT_MS, START_COUNTDOWN_MS as SAM_START_COUNTDOWN_MS,
};
use games::sam_cmd;
use games::tlmn::{
    LOBBY_TIMEOUT_MS as TLMN_LOBBY_TIMEOUT_MS, START_COUNTDOWN_MS as TLMN_START_COUNTDOWN_MS,
};
use games::tlmn_cmd;
use games::tutien_cmd;
use games::wallet_migrate::ensure_wallet_migrated_once;
use games::{games, now_ms};

fn is_admin(ctx: &CmdCtx<'_>) -> bool {
    ctx.config.admin_bot.iter().any(|u| u == ctx.uid_from)
}

fn text(msg: String) -> CmdReply {
    CmdReply::Text(msg)
}

/// Entry web của game (DESIGN.md §2/§2c): ủy quyền cho
/// `crate::game_entry::entry_reply` (nền sam-b: mint token có tên +
/// render card entry KHÔNG chứa link + tin link Funnel riêng; game tắt
/// → trả đúng câu báo tắt của engine thay vì link web).
async fn game_entry_reply(ctx: &CmdCtx<'_>, game: &str) -> CmdReply {
    crate::game_entry::entry_reply(ctx, game).await
}
/// Lệnh game nào thì ở lại chat thay vì đi entry web: bật/tắt admin,
/// chuyển xu, BXH, tra cứu — không phải gameplay. Gameplay còn lại
/// (mở/vào bàn, đánh bài, xem trạng thái...) → entry web.
fn game_stays_in_chat(game: &str, args: &[String]) -> bool {
    let first = args.first().map(|a| a.to_lowercase());
    let first = first.as_deref().unwrap_or("");
    match game {
        "tlmn" => matches!(first, "on" | "off" | "pay" | "nap" | "bxh" | "rank"),
        "caro" => matches!(first, "on" | "off"),
        "noitu" => matches!(
            first,
            "on" | "off" | "reset" | "check" | "words" | "gc" | "bxh" | "rank"
        ),
        // Sâm: KHÔNG có cờ bật/tắt trong ThreadData và engine cũng không
        // có action on/off (JS cũng không có) — nhưng "on"/"off" vẫn ở
        // lại chat để chạy engine như cũ (quyết định coordinator:
        // on/off giữ trong chat cho TẤT CẢ game, không vào entry web).
        // Cần toggle Sâm thật thì phải thêm ThreadData.sam_enabled +
        // SamEffect::SetGameEnabled — ngoài phạm vi cây này.
        "sam" => matches!(first, "on" | "off"),
        _ => false,
    }
}

/// Cờ bật/tắt game theo nhóm trong `ThreadData` (JS mặc định BẬT).
#[derive(Clone, Copy, PartialEq, Eq)]
enum GameFlag {
    Caro,
    Noitu,
    Tlmn,
    /// Sâm không có cờ bật/tắt trong ThreadData (JS cũng không có on/off
    /// cho Sâm) — biến thể này chỉ để `persist_game_room` /
    /// `restore_game_room` chọn đúng bàn.
    Sam,
}

fn game_flag_of(data: &store::ThreadData, game: GameFlag) -> Option<bool> {
    match game {
        GameFlag::Caro => data.caro_enabled,
        GameFlag::Noitu => data.noitu_enabled,
        GameFlag::Tlmn => data.tlmn_enabled,
        GameFlag::Sam => None,
    }
}

/// Đọc cờ bật/tắt game của nhóm: `None` (dữ liệu cũ) = BẬT, khớp JS
/// `!== false`. Đọc store lỗi thì coi như bật — cờ tắt chỉ có hiệu
/// lực khi đã lưu được `Some(false)`, không chặn lệnh vì lỗi đọc.
async fn game_flag_enabled(ctx: &CmdCtx<'_>, game: GameFlag) -> bool {
    match ctx.thread_store.get_data(ctx.thread_id).await {
        Ok(data) => game_flag_of(&data, game).unwrap_or(true),
        Err(_) => true,
    }
}

/// Ghi cờ bật/tắt game của nhóm vào `ThreadData`. Trả `false` khi
/// không lưu được — adapter báo thêm vào câu trả lời thay vì im lặng
/// nhận "Đã bật/tắt" trong khi cờ chưa lưu.
async fn save_game_flag(ctx: &CmdCtx<'_>, game: GameFlag, enabled: bool) -> bool {
    let mut data = ctx
        .thread_store
        .get_data(ctx.thread_id)
        .await
        .unwrap_or_default();
    match game {
        GameFlag::Caro => data.caro_enabled = Some(enabled),
        GameFlag::Noitu => data.noitu_enabled = Some(enabled),
        GameFlag::Tlmn => data.tlmn_enabled = Some(enabled),
        // Sâm không có cờ bật/tắt — không bao giờ gọi save_game_flag(Sam).
        GameFlag::Sam => {}
    }
    ctx.thread_store.set_data(ctx.thread_id, &data).await.is_ok()
}

/// Lưu bàn Sâm/TLMN hiện tại vào ThreadData (port JS `persistRoom`).
/// Không có bàn -> xóa key (bàn đã kết thúc/hủy). Lỗi lưu -> false
/// (adapter báo thêm vào câu trả lời như `save_game_flag`).
async fn persist_game_room(ctx: &CmdCtx<'_>, game: GameFlag) -> bool {
    let value = match game {
        GameFlag::Sam => lock_recover(games()).sam.get(ctx.thread_id).map(|r| sam_to_json(&r)),
        GameFlag::Tlmn => lock_recover(games()).tlmn.get(ctx.thread_id).map(|r| tlmn_to_json(&r)),
        _ => return true,
    };
    let mut data = ctx
        .thread_store
        .get_data(ctx.thread_id)
        .await
        .unwrap_or_default();
    match game {
        GameFlag::Sam => data.sam_room = value,
        GameFlag::Tlmn => data.tlmn_room = value,
        _ => {}
    }
    ctx.thread_store.set_data(ctx.thread_id, &data).await.is_ok()
}

/// Xóa key bàn đã lưu (bàn đã dọn xong, không còn gì để khôi phục).
async fn clear_game_room(ctx: &CmdCtx<'_>, game: GameFlag) {
    let mut data = ctx
        .thread_store
        .get_data(ctx.thread_id)
        .await
        .unwrap_or_default();
    match game {
        GameFlag::Sam => data.sam_room = None,
        GameFlag::Tlmn => data.tlmn_room = None,
        _ => return,
    }
    let _ = ctx.thread_store.set_data(ctx.thread_id, &data).await;
}

/// Khôi phục bàn đã lưu bền khi lệnh game đầu tiên sau restart chạy
/// (port JS `onLoad` — chạy lười, không phải lúc boot, vì adapter chỉ
/// nhận lệnh trong nhóm; bot chỉ nhận lệnh trong nhóm nên lệnh đầu tiên
/// sau restart là lúc thích hợp). Text khôi phục xếp vào
/// `PENDING_NOTICES` để lệnh hiện tại gửi kèm.
async fn restore_game_room(ctx: &CmdCtx<'_>, game: GameFlag) {
    match game {
        GameFlag::Sam => restore_sam_room(ctx).await,
        GameFlag::Tlmn => restore_tlmn_room(ctx).await,
        _ => {}
    }
}

/// Kết quả quyết định khôi phục bàn (tính trong khối khóa ví/sổ — KHÔNG
/// await khi đang giữ khóa, để future khôi phục vẫn `Send` cho router
/// spawn trong `JoinSet`).
struct RestoreOutcome {
    /// true = xóa key bàn đã lưu; false = persist lại snapshot (bàn đã
    /// đưa về RAM).
    clear_saved: bool,
    /// Hẹn lại timer đếm ngược (deadline ms).
    countdown_timer: Option<u64>,
    /// Hẹn lại timer lượt (deadline ms, turn uid).
    turn_timer: Option<(u64, String)>,
    notice: Option<String>,
}

impl RestoreOutcome {
    fn clear(notice: Option<String>) -> Self {
        Self { clear_saved: true, countdown_timer: None, turn_timer: None, notice }
    }
    fn persist(notice: Option<String>) -> Self {
        Self { clear_saved: false, countdown_timer: None, turn_timer: None, notice }
    }
}

async fn restore_sam_room(ctx: &CmdCtx<'_>) {
    let thread_id = ctx.thread_id.to_string();
    if lock_recover(games()).sam.get(&thread_id).is_some() {
        return; // RAM đã có bàn — không cần khôi phục.
    }
    let saved = match ctx.thread_store.get_data(&thread_id).await {
        Ok(d) => d.sam_room.clone(),
        Err(_) => return,
    };
    let Some(saved) = saved else { return };
    let Some(mut room) = sam_from_json(&saved) else {
        // Dữ liệu hỏng/không đúng phiên bản: GIỮ bản lưu để đối soát tay,
        // không mở bàn mới đè lên.
        eprintln!("[game] sam_room lưu bền không đọc được, giữ nguyên để đối soát");
        return;
    };
    // Mọi thao tác ví/sổ chạy trong khối này; khóa được thả khi khối kết
    // thúc, TRƯỚC mọi `.await` (persist/clear) bên dưới.
    let outcome = {
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        reconcile_pending(&mut room.escrow, &ledger);
        match room.status {
            games::sam::RoomStatus::Waiting => {
                if let Some(deadline) = room.start_countdown_at_ms {
                    // Đếm ngược đang chạy dở: chỉ hẹn lại khi ký quỹ đủ
                    // người + đủ mức giữ và hạn chưa qua (đúng JS `onLoad`).
                    let reserve = games::escrow::sam_reserve_per_player(room.stake);
                    let locked_ok = room.escrow.locked.len() == room.players.len()
                        && room
                            .players
                            .iter()
                            .all(|p| room.escrow.locked.get(&p.uid).copied().unwrap_or(0) >= reserve)
                        && deadline > now_ms();
                    if locked_ok {
                        lock_recover(games()).sam.restore(room);
                        let mut out = RestoreOutcome::persist(Some(
                            "🔄 Bot đã khôi phục bàn Sâm đang đếm ngược.".to_string(),
                        ));
                        out.countdown_timer = Some(deadline);
                        out
                    } else if refund_room(&mut *wallet, &mut *ledger, &mut room.escrow, &room.id) {
                        // Ký quỹ không khớp → hủy đếm ngược + hoàn xu (JS onLoad).
                        RestoreOutcome::clear(Some(
                            "🔄 Bot đã khôi phục bàn Sâm: đếm ngược không khớp nên đã hủy và hoàn xu ký quỹ.".to_string(),
                        ))
                    } else {
                        lock_recover(games()).sam.restore(room);
                        RestoreOutcome::persist(Some(
                            "⚠️ Bàn Sâm khôi phục sau restart chưa hoàn được khoản cược đang chờ; bàn vẫn được giữ để đối soát.".to_string(),
                        ))
                    }
                } else if refund_room(&mut *wallet, &mut *ledger, &mut room.escrow, &room.id) {
                    // Bàn chờ không đếm ngược: hoàn cược rồi dọn (JS scheduleLobbyCleanup).
                    RestoreOutcome::clear(Some(
                        "🔄 Bot đã khôi phục bàn Sâm chờ, đã hoàn cược và dọn sảnh chờ.".to_string(),
                    ))
                } else {
                    lock_recover(games()).sam.restore(room);
                    RestoreOutcome::persist(Some(
                        "⚠️ Bàn Sâm khôi phục sau restart chưa hoàn được khoản cược đang chờ; bàn vẫn được giữ để đối soát.".to_string(),
                    ))
                }
            }
            games::sam::RoomStatus::Playing => {
                let deadline = room.turn_deadline_ms;
                let turn_uid = room.turn_uid.clone();
                lock_recover(games()).sam.restore(room);
                let mut out = RestoreOutcome::persist(Some(
                    "🔄 Bot đã khôi phục ván Sâm sau khi khởi động lại.".to_string(),
                ));
                out.turn_timer = deadline.map(|d| (d, turn_uid));
                out
            }
            games::sam::RoomStatus::Finished => {
                // Ván đã kết thúc mà chưa quyết toán: chốt lại (idempotent)
                // rồi dọn bàn; đã settle rồi thì chỉ xóa key.
                if !room.escrow.settled && room.settlement.is_some() && !room.escrow.locked.is_empty()
                {
                    let players: Vec<EscrowPlayer> = room
                        .players
                        .iter()
                        .map(|p| EscrowPlayer { uid: p.uid.clone(), name: p.name.clone() })
                        .collect();
                    let token = if room.game_token.is_empty() {
                        room.id.clone()
                    } else {
                        room.game_token.clone()
                    };
                    let net = room.settlement.as_ref().map(|s| s.net.clone()).unwrap_or_default();
                    let mut escrow = room.escrow.clone();
                    match settle_room(
                        &mut *wallet,
                        &mut *ledger,
                        &mut escrow,
                        &token,
                        &players,
                        &net,
                        &room.winner_uid,
                        "sam-settle",
                        None,
                    ) {
                        Ok(_) => RestoreOutcome::clear(Some(
                            "🔄 Bot đã khôi phục ván Sâm đã kết thúc và chốt xu xong.".to_string(),
                        )),
                        Err(_) => {
                            room.escrow = escrow;
                            lock_recover(games()).sam.restore(room);
                            RestoreOutcome::persist(Some(
                                "⚠️ Ván Sâm khôi phục sau restart chưa chốt được xu; bàn vẫn được giữ để đối soát.".to_string(),
                            ))
                        }
                    }
                } else {
                    RestoreOutcome::clear(None)
                }
            }
        }
    };
    if let Some(deadline) = outcome.countdown_timer {
        spawn_sam_countdown_timer(thread_id.clone(), deadline);
    }
    if let Some((deadline, turn_uid)) = outcome.turn_timer {
        spawn_sam_turn_timer(thread_id.clone(), deadline, turn_uid);
    }
    if outcome.clear_saved {
        clear_game_room(ctx, GameFlag::Sam).await;
    } else {
        let _ = persist_game_room(ctx, GameFlag::Sam).await;
    }
    if let Some(notice) = outcome.notice {
        queue_notice(&thread_id, notice);
    }
}

async fn restore_tlmn_room(ctx: &CmdCtx<'_>) {
    let thread_id = ctx.thread_id.to_string();
    if lock_recover(games()).tlmn.get(&thread_id).is_some() {
        return;
    }
    let saved = match ctx.thread_store.get_data(&thread_id).await {
        Ok(d) => d.tlmn_room.clone(),
        Err(_) => return,
    };
    let Some(saved) = saved else { return };
    let Some(mut room) = tlmn_from_json(&saved) else {
        eprintln!("[game] tlmn_room lưu bền không đọc được, giữ nguyên để đối soát");
        return;
    };
    // Mọi thao tác ví/sổ chạy trong khối này; khóa được thả khi khối kết
    // thúc, TRƯỚC mọi `.await` (persist/clear) bên dưới.
    let outcome = {
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        reconcile_pending(&mut room.escrow, &ledger);
        match room.status {
            games::tlmn::RoomStatus::Waiting => {
                if let Some(deadline) = room.start_countdown_at_ms {
                    let reserve =
                        games::escrow::tlmn_reserve_per_player(room.bet, room.practice);
                    let locked_ok = room.practice
                        || (room.escrow.locked.len() == room.players.len()
                            && room.players.iter().all(|p| {
                                room.escrow.locked.get(&p.uid).copied().unwrap_or(0) >= reserve
                            })
                            && deadline > now_ms());
                    if locked_ok {
                        lock_recover(games()).tlmn.restore(room);
                        let mut out = RestoreOutcome::persist(Some(
                            "🔄 Bot đã khôi phục bàn Tiến Lên đang đếm ngược.".to_string(),
                        ));
                        out.countdown_timer = Some(deadline);
                        out
                    } else if refund_room(&mut *wallet, &mut *ledger, &mut room.escrow, &room.id) {
                        RestoreOutcome::clear(Some(
                            "🔄 Bot đã khôi phục bàn Tiến Lên: đếm ngược không khớp nên đã hủy và hoàn xu ký quỹ.".to_string(),
                        ))
                    } else {
                        lock_recover(games()).tlmn.restore(room);
                        RestoreOutcome::persist(Some(
                            "⚠️ Bàn Tiến Lên khôi phục sau restart chưa hoàn được khoản cược đang chờ; bàn vẫn được giữ để đối soát.".to_string(),
                        ))
                    }
                } else if refund_room(&mut *wallet, &mut *ledger, &mut room.escrow, &room.id) {
                    RestoreOutcome::clear(Some(
                        "🔄 Bot đã khôi phục bàn Tiến Lên chờ, đã hoàn cược và dọn sảnh chờ.".to_string(),
                    ))
                } else {
                    lock_recover(games()).tlmn.restore(room);
                    RestoreOutcome::persist(Some(
                        "⚠️ Bàn Tiến Lên khôi phục sau restart chưa hoàn được khoản cược đang chờ; bàn vẫn được giữ để đối soát.".to_string(),
                    ))
                }
            }
            games::tlmn::RoomStatus::Playing => {
                let deadline = room.turn_deadline_ms;
                let turn_uid = room.turn_uid.clone();
                lock_recover(games()).tlmn.restore(room);
                let mut out = RestoreOutcome::persist(Some(
                    "🔄 Bot đã khôi phục ván Tiến Lên sau khi khởi động lại.".to_string(),
                ));
                out.turn_timer = deadline.map(|d| (d, turn_uid));
                out
            }
            games::tlmn::RoomStatus::Finished => {
                if !room.escrow.settled && room.settlement.is_some() && !room.escrow.locked.is_empty()
                {
                    let players: Vec<EscrowPlayer> = room
                        .players
                        .iter()
                        .map(|p| EscrowPlayer { uid: p.uid.clone(), name: p.name.clone() })
                        .collect();
                    let token = if room.game_token.is_empty() {
                        room.id.clone()
                    } else {
                        room.game_token.clone()
                    };
                    let net = room.settlement.as_ref().map(|s| s.net.clone()).unwrap_or_default();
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
                        Ok(_) => RestoreOutcome::clear(Some(
                            "🔄 Bot đã khôi phục ván Tiến Lên đã kết thúc và chốt xu xong.".to_string(),
                        )),
                        Err(_) => {
                            room.escrow = escrow;
                            lock_recover(games()).tlmn.restore(room);
                            RestoreOutcome::persist(Some(
                                "⚠️ Ván Tiến Lên khôi phục sau restart chưa chốt được xu; bàn vẫn được giữ để đối soát.".to_string(),
                            ))
                        }
                    }
                } else {
                    RestoreOutcome::clear(None)
                }
            }
        }
    };
    if let Some(deadline) = outcome.countdown_timer {
        spawn_tlmn_countdown_timer(thread_id.clone(), deadline);
    }
    if let Some((deadline, turn_uid)) = outcome.turn_timer {
        spawn_tlmn_turn_timer(thread_id.clone(), deadline, turn_uid);
    }
    if outcome.clear_saved {
        clear_game_room(ctx, GameFlag::Tlmn).await;
    } else {
        let _ = persist_game_room(ctx, GameFlag::Tlmn).await;
    }
    if let Some(notice) = outcome.notice {
        queue_notice(&thread_id, notice);
    }
}

/// Khóa std Mutex, tự phục hồi khi đã poisoned (lỗi 2): một lần panic
/// của holder trước (vd dữ liệu ván hỏng trong handler game) không được
/// làm chết vĩnh viễn mọi lệnh game sau đó — theo mẫu
/// `router::active_game_for_message` (`.lock().ok()?`).
fn lock_recover<'a, T>(m: &'a Mutex<T>) -> MutexGuard<'a, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Thời gian còn lại tới deadline (0 khi đã quá hạn).
fn ms_until(deadline_ms: u64) -> Duration {
    Duration::from_millis(deadline_ms.saturating_sub(now_ms()))
}

/// Thông báo timeout chờ gửi vào nhóm (lỗi 1).
///
/// Timer chạy trên thread nền, không cầm được `&ZaloBot` của CmdCtx để
/// gửi tin trực tiếp (bot thuộc về router dưới dạng `Arc<ZaloBot>`,
/// adapter chỉ nhận `&ZaloBot` mượn theo lệnh — không chuyển được vào
/// task `'static`). Vì vậy timer chỉ áp timeout vào state (giải phóng
/// ván/bàn, đó mới là lỗi kẹt ván) rồi xếp thông báo vào đây; lệnh/tin
/// game tiếp theo trong nhóm sẽ gửi kèm thông báo đó lên đầu câu trả
/// lời. Tối đa 3 thông báo/nhóm, cũ nhất bị bỏ khi đầy. Muốn gửi ngay
/// khi hết giờ thì router phải là bên giữ timer (nó có `Arc<ZaloBot>`).
static PENDING_NOTICES: LazyLock<Mutex<HashMap<String, Vec<String>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
const MAX_PENDING_NOTICES: usize = 3;

/// Test-only override: ép một thread game dùng queue notice kể cả khi
/// test khác đã đăng ký GAME_SENDER toàn cục. Tránh race giữa các test
/// chạy song song; production không có nhánh này.
#[cfg(test)]
static FORCE_QUEUE_NOTICE_THREADS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

#[cfg(test)]
struct ForceQueueNoticeGuard(String);

#[cfg(test)]
impl Drop for ForceQueueNoticeGuard {
    fn drop(&mut self) {
        lock_recover(&FORCE_QUEUE_NOTICE_THREADS).remove(&self.0);
    }
}

#[cfg(test)]
fn force_queue_notice_for_test(thread_id: &str) -> ForceQueueNoticeGuard {
    lock_recover(&FORCE_QUEUE_NOTICE_THREADS).insert(thread_id.to_string());
    ForceQueueNoticeGuard(thread_id.to_string())
}

fn queue_notice(thread_id: &str, text: String) {
    if text.trim().is_empty() {
        return;
    }
    let mut pending = lock_recover(&PENDING_NOTICES);
    let list = pending.entry(thread_id.to_string()).or_default();
    if list.len() >= MAX_PENDING_NOTICES {
        list.remove(0);
    }
    list.push(text);
}

fn take_notices(thread_id: &str) -> Vec<String> {
    lock_recover(&PENDING_NOTICES)
        .remove(thread_id)
        .unwrap_or_default()
}

/// Ghép thông báo timeout đang chờ lên đầu câu trả lời (nếu có).
pub(crate) fn with_pending_notices(thread_id: &str, msg: String) -> String {
    let notices = take_notices(thread_id);
    if notices.is_empty() {
        return msg;
    }
    let mut out = notices.join("\n");
    if !msg.is_empty() {
        out.push('\n');
        out.push_str(&msg);
    }
    out
}

// ── Gửi ngay cho timer (lỗi 5) ────────────────────────────────────────────
//
// Timer chạy trên thread nền, trước đây không cầm được `&ZaloBot` nên chỉ
// xếp text vào `PENDING_NOTICES` (tối đa 3/nhóm, cũ nhất bị bỏ — nhóm im
// lặng sau hết giờ thì không ai biết ván đã kết thúc) và vứt luôn DM nhắc
// lượt. Router đăng ký bot 1 lần qua `register_game_bot` (gọi từ
// `Router::set_bot` sau khi login) kèm runtime handle lúc đó; timer đọc
// tay gửi này và `spawn` task gửi ngay trên runtime (không block thread
// timer chờ mạng). Chưa đăng ký bot (vd test) thì giữ hành vi cũ: xếp
// hàng đợi + ghi log DM bị bỏ.

/// Tay gửi của timer: runtime handle + bot đã login (đăng ký 1 lần).
#[derive(Clone, Default)]
struct TimerSender {
    rt: Option<tokio::runtime::Handle>,
    bot: Option<Arc<zalo::ZaloBot>>,
}

static GAME_SENDER: Mutex<Option<TimerSender>> = Mutex::new(None);

/// Router gọi 1 lần sau khi login xong (từ `Router::set_bot`).
pub fn register_game_bot(bot: Arc<zalo::ZaloBot>) {
    let sender = TimerSender {
        rt: tokio::runtime::Handle::try_current().ok(),
        bot: Some(bot),
    };
    *lock_recover(&GAME_SENDER) = Some(sender);
}

fn game_sender() -> TimerSender {
    lock_recover(&GAME_SENDER).clone().unwrap_or_default()
}

/// Danh sách admin bot cho timer nền: đường timer không có `CmdCtx`
/// nên không đọc được `config.admin_bot`; adapter `/tlmn` làm mới danh
/// sách này mỗi lần gọi (danh sách đổi chỉ khi đổi config + restart).
/// Dùng để bật biến thể "BÀI HOÀNG GIA CỦA ADMIN" cho DM bài timeout
/// (JS `sendPrivateHand`: `isAdmin(item.uid)`).
static GAME_ADMINS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn register_game_admins(admins: Vec<String>) {
    *lock_recover(&GAME_ADMINS) = admins;
}

fn game_is_admin(uid: &str) -> bool {
    lock_recover(&GAME_ADMINS).iter().any(|u| u == uid)
}

/// Biến thể "BÀI HOÀNG GIA CỦA ADMIN" cho DM bài Tiến Lên
/// (JS `sendPrivateHand`): caption đổi dòng đầu; spec render với
/// `isAdmin` do caller truyền. Không phải admin thì giữ nguyên text.
fn tlmn_royal_hand_dm(text: &str, is_admin: bool) -> String {
    if is_admin {
        text.replacen(
            "🃏 BÀI TRÊN TAY CỦA BẠN",
            "👑 BÀI HOÀNG GIA CỦA ADMIN",
            1,
        )
    } else {
        text.to_string()
    }
}

/// Đích DM cho 1 người chơi (như `send_private_hand`: acc bot thì gửi
/// vào Cloud của tôi / My Documents).
fn private_target(bot: &zalo::ZaloBot, uid: &str) -> String {
    let is_bot = uid == "0" || uid.is_empty() || uid == bot.uid;
    if is_bot {
        bot.send2me_id().unwrap_or_else(|| bot.uid.clone())
    } else {
        uid.to_string()
    }
}

/// Render spec Canvas thành file PNG tạm, trả đường dẫn (caller xóa sau
/// khi gửi). Dùng chung cho adapter (qua `spawn_blocking`) và timer
/// (đã chạy trên thread nền riêng).
fn render_spec_to_temp(spec: &serde_json::Value, prefix: &str) -> Option<std::path::PathBuf> {
    let jpg = canvas::render_jpeg(spec).ok()?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("{prefix}-{ts}.jpg"));
    std::fs::write(&path, &jpg).ok()?;
    Some(path)
}

/// Text DM này có phải bài trên tay không (để kèm card ảnh thay vì chỉ
/// text)? Nhận diện bằng dòng đầu của `sam::hand_text` / `tlmn::hand_text`
/// (kể cả biến thể "BÀI HOÀNG GIA CỦA ADMIN"). Gợi ý/goiy/auto gửi DM
/// text riêng — không phải bài — nên không kèm card.
fn is_hand_dm_text(text: &str) -> bool {
    text.starts_with("🃏 BÀI SÂM LỐC CỦA BẠN")
        || text.starts_with("🃏 BÀI TRÊN TAY CỦA BẠN")
        || text.starts_with("👑 BÀI HOÀNG GIA CỦA ADMIN")
}

/// Dòng tag người đến lượt kiểu JS `buildTurnMentionCaption` (tlmn.js:773):
/// caption + "\n\n🎯 @Tên — tới lượt bạn, hãy đánh bài!", pos/len tính
/// theo đơn vị UTF-16 như JS `String.length`. Chỉ gọi khi ván đang chơi
/// và người đến lượt là người thật (không phải AI).
fn tlmn_turn_mention(
    caption: &str,
    turn_uid: &str,
    turn_name: &str,
) -> (String, Vec<zalo::SendMention>) {
    let clean = turn_name
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\t'))
        .collect::<String>();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = if clean.is_empty() {
        "Người chơi".to_string()
    } else {
        clean
    };
    let tag = format!("@{clean}");
    let line = format!("\n\n🎯 {tag} — tới lượt bạn, hãy đánh bài!");
    let tag_byte = line.find(&tag).unwrap_or(0);
    let pos = caption.encode_utf16().count() as i64
        + line[..tag_byte].encode_utf16().count() as i64;
    let mentions = vec![zalo::SendMention {
        uid: turn_uid.to_string(),
        pos,
        len: tag.encode_utf16().count() as i64,
    }];
    (format!("{caption}{line}"), mentions)
}

/// Một DM gửi khi hết giờ: (uid, text, spec card bài nếu có).
type TimeoutDm = (String, String, Option<serde_json::Value>);

/// Gửi thông báo hết giờ NGAY qua bot (chạy trên runtime qua `spawn`):
/// nhóm nhận card bàn (nếu có spec) kèm caption, lỗi render → text;
/// từng DM nhận card bài riêng (nếu có spec), lỗi → text.
async fn deliver_timeout_now(
    bot: Arc<zalo::ZaloBot>,
    thread_id: String,
    group_text: String,
    group_spec: Option<serde_json::Value>,
    group_mentions: Vec<zalo::SendMention>,
    dms: Vec<TimeoutDm>,
) {
    if !group_text.trim().is_empty() {
        // Text (mention thật) gửi TRƯỚC, card bàn gửi sau qua ORIGINAL.
        // Chỉ fallback text khi text chưa đi (card lỗi mà text đã tới
        // thì không gửi lại).
        let text_sent = bot
            .send_message_with_mentions(&thread_id, &group_text, &group_mentions, true)
            .await
            .is_ok();
        let sent_card = match &group_spec {
            Some(spec) => match render_spec_to_temp(spec, "game-table") {
                Some(path) => {
                    let r = bot
                        .send_file_original(&thread_id, &path.to_string_lossy(), true)
                        .await;
                    let _ = std::fs::remove_file(&path);
                    r.is_ok()
                }
                None => false,
            },
            None => false,
        };
        if !sent_card && !text_sent {
            if let Err(e) = bot.send_message(&thread_id, &group_text, true).await {
                eprintln!("[game] gui thong bao het gio nhom {thread_id} loi: {e}");
            }
        }
    }
    for (uid, text, spec) in dms {
        let target = private_target(&bot, &uid);
        // Text gửi TRƯỚC, card bài gửi sau qua ORIGINAL.
        let text_sent = bot
            .send_message(&target, &text, false)
            .await
            .is_ok();
        let sent_card = match &spec {
            Some(spec) => match render_spec_to_temp(spec, "game-hand") {
                Some(path) => {
                    let r = bot
                        .send_file_original(&target, &path.to_string_lossy(), false)
                        .await;
                    let _ = std::fs::remove_file(&path);
                    r.is_ok()
                }
                None => false,
            },
            None => false,
        };
        if !sent_card && !text_sent {
            if let Err(e) = bot.send_message(&target, &text, false).await {
                eprintln!("[game] gui DM het gio uid={uid} loi: {e}");
            }
        }
    }
}

/// Gửi ngay nếu đã đăng ký bot, không thì xếp hàng đợi cũ (giữ hành vi
/// cũ khi bot chưa đăng ký — vd test không có bot). DM chỉ xếp được khi
/// có bot nên khi chưa có bot thì ghi log để không mất dấu lặng lẽ.
fn deliver_or_queue(
    thread_id: &str,
    group_text: String,
    group_spec: Option<serde_json::Value>,
    group_mentions: Vec<zalo::SendMention>,
    dms: Vec<TimeoutDm>,
) {
    #[cfg(test)]
    if lock_recover(&FORCE_QUEUE_NOTICE_THREADS).contains(thread_id) {
        queue_notice(thread_id, group_text);
        for (uid, _, _) in dms {
            eprintln!("[game] timeout: chua co bot, bo DM cho {uid}");
        }
        return;
    }
    let sender = game_sender();
    match (sender.rt, sender.bot) {
        (Some(rt), Some(bot)) => {
            rt.spawn(deliver_timeout_now(
                bot,
                thread_id.to_string(),
                group_text,
                group_spec,
                group_mentions,
                dms,
            ));
        }
        _ => {
            queue_notice(thread_id, group_text);
            for (uid, _, _) in dms {
                eprintln!("[game] timeout: chua co bot, bo DM cho {uid}");
            }
        }
    }
}

// ── Reaction đồng hồ đếm ngược game ────────────────────────────────────
//
// User chốt 2026-11-27 ~18:59 (cuộc gọi thoại): reaction đồng hồ KHÔNG
// đứng yên — bot gửi 10 reaction đồng hồ, cứ mỗi 10s xóa 1 cái
// (10 → 9 → 8...), đến hết 60s thì tự thu hồi tin nhắn.
//
// Trước đây Rust KHÔNG gửi reaction nào cả: code đếm ngược (commit
// 0adfff07) chỉ hiện đồng hồ trong caption card ("Trận đấu bắt đầu sau
// X giây...") — tlmn_cmd.rs/sam_cmd.rs ghi rõ tick reaction của JS
// chưa port được vì "chưa có API gửi reaction". API đó giờ đã có
// (`ZaloClient::add_reaction`, dùng cho /noitu + /stk) — phần này nối
// nó vào đếm ngược game.
//
// Cách tìm tin để react/thu hồi (xem sent_registry): `send_*_track`
// trả cli_msg_id = 0 vì upstream chưa trả clientId, nên không react
// được tin vừa gửi từ kết quả gửi. Thay vào đó listen.rs ghi lại echo
// tin của chính bot (đủ msgId + cliMsgId thật) vào registry; ticker
// lấy tin bot gửi đầu tiên sau lúc hiệu ứng được áp (chính là card bàn
// / tin đếm ngược vừa gửi).
//
// Zalo chỉ cho 1 reaction / 1 tài khoản / 1 tin: mỗi tick gửi icon mới
// sẽ THAY mặt cũ (mặt cũ biến mất = "xóa 1 cái", mặt mới hiện ra).
// Reaction/thu hồi là best-effort: lỗi mạng/upstream chỉ ghi log,
// không bao giờ làm hỏng ván.

/// Bàn nào đang đếm ngược (để ticker kiểm tra còn đúng bàn không).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClockGame {
    Sam,
    Tlmn,
}

/// Loại đồng hồ: Start đếm ngược 10s (tick 1s như JS), Lobby sảnh chờ
/// (tick 10s đúng spec user).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClockKind {
    Start,
    Lobby,
}

impl ClockKind {
    fn tick_ms(self) -> u64 {
        match self {
            ClockKind::Start => CLOCK_START_TICK_MS,
            ClockKind::Lobby => CLOCK_LOBBY_TICK_MS,
        }
    }
}

/// Tin đếm ngược / card bàn của nhóm: tin bot gửi đầu tiên từ `after_ms`
/// trở đi (xem sent_registry). None khi echo chưa về kịp.
fn clock_target(thread_id: &str, after_ms: u64) -> Option<(String, String)> {
    sent_registry::first_own_sent_after(thread_id, after_ms).map(|m| (m.msg_id, m.cli_msg_id))
}

/// Gửi 1 reaction lên tin (best-effort, không bao giờ làm hỏng game).
fn fire_clock_reaction(thread_id: &str, msg_id: &str, cli_msg_id: &str, icon: &str) {
    let sender = game_sender();
    let (Some(rt), Some(bot)) = (sender.rt, sender.bot) else {
        return;
    };
    let thread_id = thread_id.to_string();
    let msg_id = msg_id.to_string();
    let cli_msg_id = cli_msg_id.to_string();
    let icon = icon.to_string();
    rt.spawn(async move {
        if let Err(e) = bot
            .add_reaction(&icon, &msg_id, &cli_msg_id, &thread_id, true)
            .await
        {
            eprintln!("[game] dong ho: react {icon} tin {msg_id} loi: {e}");
        }
    });
}

/// Gửi kèm GIF độ kiếp sau thẻ `/tt dk` thành công — best-effort, KHÔNG
/// chặn thẻ chính (thẻ trả về ngay, GIF gửi sau qua task nền riêng).
/// GIF đi endpoint `gif?` riêng (`ZaloBot::send_gif`) mới động — gửi qua
/// đường ảnh thường bị Zalo flatten thành tĩnh (như autosend GIF đã fix).
/// Chưa đăng ký bot (vd test) thì bỏ qua im lặng. File tạm xóa sau khi gửi.
fn fire_tutien_gif(thread_id: &str, is_group: bool) {
    let Some(bytes) = canvas::tutien_assets::do_kiep_gif_bytes() else {
        return;
    };
    let sender = game_sender();
    let (Some(rt), Some(bot)) = (sender.rt, sender.bot) else {
        return;
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("tutien-dokiep-{ts}.gif"));
    if std::fs::write(&path, &bytes).is_err() {
        return;
    }
    let thread_id = thread_id.to_string();
    let path_str = path.to_string_lossy().to_string();
    rt.spawn(async move {
        if let Err(e) = bot.send_gif(&thread_id, &path_str, "", is_group).await {
            eprintln!("[tutien] gui GIF do-kiep loi: {e}");
        }
        let _ = std::fs::remove_file(&path);
    });
}

/// Thu hồi (undo) tin đếm ngược / card bàn — best-effort như trên.
fn recall_clock_target(thread_id: &str, msg_id: &str, cli_msg_id: &str) {
    let sender = game_sender();
    let (Some(rt), Some(bot)) = (sender.rt, sender.bot) else {
        return;
    };
    let thread_id = thread_id.to_string();
    let msg_id = msg_id.to_string();
    let cli_msg_id = cli_msg_id.to_string();
    rt.spawn(async move {
        if let Err(e) = bot
            .undo_message(&thread_id, &cli_msg_id, &msg_id, true)
            .await
        {
            eprintln!("[game] dong ho: thu hoi tin {msg_id} loi: {e}");
        }
    });
}

/// Bàn còn đúng trạng thái cho ticker không (bàn khác / đã hủy / đã
/// sang ván thì dừng — cùng mẫu chống timer cũ của các timer game).
fn clock_stale(
    thread_id: &str,
    game: ClockGame,
    kind: ClockKind,
    deadline_ms: u64,
    room_id: &str,
) -> bool {
    let g = lock_recover(games());
    match game {
        ClockGame::Sam => match g.sam.get(thread_id) {
            Some(room) => {
                room.id != room_id
                    || match kind {
                        ClockKind::Start => room.start_countdown_at_ms != Some(deadline_ms),
                        ClockKind::Lobby => room.status != games::sam::RoomStatus::Waiting,
                    }
            }
            None => true,
        },
        ClockGame::Tlmn => match g.tlmn.get(thread_id) {
            Some(room) => {
                room.id != room_id
                    || match kind {
                        ClockKind::Start => room.start_countdown_at_ms != Some(deadline_ms),
                        ClockKind::Lobby => room.status != games::tlmn::RoomStatus::Waiting,
                    }
            }
            None => true,
        },
    }
}

/// Spawn ticker reaction đồng hồ cho 1 lần đếm ngược / sảnh chờ.
/// - `started_at_ms`: lúc hiệu ứng được áp (trước khi tin đếm ngược
///   được gửi đi — ticker chờ echo của tin đó về registry rồi mới tick).
/// - `deadline_ms`: lúc hết giờ (ticker dừng trước đó).
/// - `room_id`: mã bàn lúc spawn (bàn khác thay vào thì dừng).
/// Ticker chỉ react — thu hồi do timer hết giờ (countdown/lobby) làm.
fn spawn_clock_ticker(
    thread_id: String,
    game: ClockGame,
    kind: ClockKind,
    room_id: String,
    started_at_ms: u64,
    deadline_ms: u64,
) {
    std::thread::spawn(move || {
        // Chờ echo tin đếm ngược về registry (tối đa 5s): tin gửi xong
        // mới có msgId/cliMsgId thật để react.
        let mut target: Option<(String, String)> = None;
        for _ in 0..10 {
            if let Some(t) = clock_target(&thread_id, started_at_ms) {
                target = Some(t);
                break;
            }
            if now_ms() >= deadline_ms {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let Some((msg_id, cli_msg_id)) = target else {
            return;
        };
        let interval = kind.tick_ms();
        let mut tick: u64 = 0;
        loop {
            if tick >= CLOCK_MAX_TICKS {
                return;
            }
            let now = now_ms();
            if now >= deadline_ms {
                return;
            }
            if clock_stale(&thread_id, game, kind, deadline_ms, &room_id) {
                return;
            }
            let icon = match kind {
                ClockKind::Start => start_clock_face(deadline_ms.saturating_sub(now)),
                ClockKind::Lobby => lobby_clock_face(tick as usize),
            };
            fire_clock_reaction(&thread_id, &msg_id, &cli_msg_id, icon);
            tick += 1;
            if tick >= CLOCK_MAX_TICKS {
                return;
            }
            let remaining = deadline_ms.saturating_sub(now_ms());
            if remaining == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(interval.min(remaining)));
        }
    });
}

// ── Hẹn giờ game (lỗi 1) ────────────────────────────────────────────
//
// Mỗi timer là 1 thread nền (`std::thread`, không cần feature
// `tokio/time`): ngủ tới deadline rồi gọi handler timeout tương ứng.
// Handler tự từ chối timer cũ (ván đã kết thúc / đã sang lượt mới /
// ticket sai) nên timer thừa vô hiệu, không bắn nhầm. Timer không giữ
// khóa trong lúc ngủ nên không chặn lệnh khác.

/// Hết giờ lượt Caro 60 giây: người tới lượt bị xử thua (timeout).
fn spawn_caro_turn_timer(thread_id: String, ticket: caro::TurnTicket) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(ticket.deadline_ms));
        let mut handler = lock_recover(caro_cmd::caro_handler());
        let mut stats = lock_recover(game_stats::persistent_game_stats());
        let mut g = lock_recover(games());
        let Some(out) =
            handler.handle_turn_timeout(&mut g.caro, &mut *stats, &thread_id, ticket, now_ms())
        else {
            return;
        };
        let text = out
            .replies
            .iter()
            .map(|r| r.fallback_text())
            .collect::<Vec<_>>()
            .join("\n");
        caro_apply_effects(&mut g.caro, &out.effects, &thread_id);
        deliver_or_queue(&thread_id, text, None, Vec::new(), Vec::new());
    });
}

/// Hết hạn phòng chờ Caro PvP 5 phút: phòng tự hủy.
fn spawn_caro_lobby_timer(thread_id: String, ticket: caro::LobbyTicket) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(ticket.deadline_ms));
        let mut handler = lock_recover(caro_cmd::caro_handler());
        let mut g = lock_recover(games());
        let Some(out) = handler.handle_lobby_timeout(&mut g.caro, &thread_id, ticket, now_ms())
        else {
            return;
        };
        let text = out
            .replies
            .iter()
            .map(|r| r.fallback_text())
            .collect::<Vec<_>>()
            .join("\n");
        caro_apply_effects(&mut g.caro, &out.effects, &thread_id);
        deliver_or_queue(&thread_id, text, None, Vec::new(), Vec::new());
    });
}

/// Hết giờ lượt solo Nối Từ 60 giây (kiểm tra lười `solo_turn_expired`
/// trong handler đã chặn timer cũ — chỉ hết giờ đúng lượt người mới thua).
fn spawn_noitu_solo_timer(thread_id: String, deadline_ms: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut stats = lock_recover(game_stats::persistent_game_stats());
        let mut g = lock_recover(games());
        let out = handler.handle_solo_timeout(&mut g, &mut *stats, &thread_id, now_ms());
        noitu_apply_effects(&out.effects, &thread_id);
        deliver_or_queue(&thread_id, out.joined_text(), None, Vec::new(), Vec::new());
    });
}

/// Hết 60 giây ván tốc độ Nối Từ.
fn spawn_noitu_quick_timer(thread_id: String, deadline_ms: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut g = lock_recover(games());
        let out = handler.handle_quick_timeout(&mut g, &thread_id, now_ms());
        noitu_apply_effects(&out.effects, &thread_id);
        deliver_or_queue(&thread_id, out.joined_text(), None, Vec::new(), Vec::new());
    });
}

/// Hết 90 giây ván Ghép Chữ: handler trả thẻ kết quả cuối; gửi thẻ
/// ngay nếu bot đã đăng ký (`deliver_or_queue` kèm spec), không thì
/// xếp text (caption + fallback) vào hàng đợi như các game khác.
fn spawn_ghepchu_expiry_timer(thread_id: String, deadline_ms: u64, token: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut g = lock_recover(games());
        let out = handler.handle_ghepchu_timeout(&mut g, &thread_id, deadline_ms, token, now_ms());
        if out.replies.is_empty() {
            return;
        }
        let card = out.replies.iter().find_map(|r| match r {
            noitu_cmd::NoituReply::GhepchuCard { spec, caption, .. } => {
                Some((spec.clone(), caption.clone()))
            }
            _ => None,
        });
        match card {
            Some((spec, caption)) => {
                let sender = game_sender();
                if sender.rt.is_some() && sender.bot.is_some() {
                    deliver_or_queue(&thread_id, caption, Some(spec), Vec::new(), Vec::new());
                } else {
                    queue_notice(&thread_id, out.joined_text());
                }
            }
            None => deliver_or_queue(&thread_id, out.joined_text(), None, Vec::new(), Vec::new()),
        }
    });
}

/// Hết giờ lượt Sâm 60 giây: engine tự đánh/bỏ lượt cho người tới lượt.
/// Engine chỉ kiểm tra `turn_uid` (không kiểm tra deadline) nên timer
/// tự kiểm tra trước: deadline lượt hiện tại phải đúng deadline đã hẹn
/// (không thì đây là lượt mới của cùng người chơi sau 1 vòng — bỏ qua).
fn spawn_sam_turn_timer(thread_id: String, deadline_ms: u64, uid: String) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        {
            let g = lock_recover(games());
            let stale = match g.sam.get(&thread_id) {
                Some(room) => {
                    room.turn_uid != uid || room.turn_deadline_ms != Some(deadline_ms)
                }
                None => true,
            };
            if stale {
                return;
            }
        }
        let mut handler = lock_recover(sam_cmd::sam_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out =
            handler.handle_turn_timeout(&mut g, &mut *wallet, &mut *ledger, &thread_id, &uid);
        // Snapshot bàn TRƯỚC khi áp RemoveRoom (ván kết thúc vẫn cần
        // card bàn cuối + bài riêng cập nhật để render).
        let room = g.sam.get(&thread_id);
        // DM nhắc lượt / bài mới KHÔNG được vứt (lỗi S5): handler phát
        // SendPrivate cho người bị đánh hộ + người kế; timer gom lại để
        // gửi ngay (kèm card bài riêng), không gửi bài vào nhóm.
        let mut dms: Vec<TimeoutDm> = Vec::new();
        for effect in &out.effects {
            match effect {
                sam_cmd::SamEffect::RemoveRoom => {
                    g.sam.remove(&thread_id);
                }
                sam_cmd::SamEffect::ScheduleTurn {
                    deadline_ms: next_deadline,
                    uid: next_uid,
                } => {
                    spawn_sam_turn_timer(
                        thread_id.clone(),
                        *next_deadline,
                        next_uid.clone(),
                    );
                }
                sam_cmd::SamEffect::SendPrivate { uid: dm_uid, text } => {
                    let spec = room.as_ref().and_then(|r| {
                        is_hand_dm_text(text)
                            .then(|| sam_cmd::sam_canvas_spec(r, "hand", dm_uid))
                    });
                    dms.push((dm_uid.clone(), text.clone(), spec));
                }
                sam_cmd::SamEffect::CancelTurn
                | sam_cmd::SamEffect::ScheduleCountdown { .. }
                | sam_cmd::SamEffect::ScheduleLobby(_) => {}
            }
        }
        // Card bàn (JS gửi card "sam" view "table" khi hết giờ) — chỉ khi
        // output này là cập nhật bàn; lỗi/hết ván không còn bàn thì text.
        let group_spec = match (&room, out.show_table) {
            (Some(r), true) => Some(sam_cmd::sam_canvas_spec(r, "table", "")),
            _ => None,
        };
        deliver_or_queue(
            &thread_id,
            out.joined_text(),
            group_spec,
            Vec::new(),
            dms,
        );
    });
}

/// Hết 10s đếm ngược Sâm: chia bài + gửi card bàn + DM bài riêng cho
/// cả bàn (JS `completeStartCountdown`). Timer tự kiểm tra deadline
/// trước (bàn đã hủy / đếm ngược khác thì im — như timer lượt).
fn spawn_sam_countdown_timer(thread_id: String, deadline_ms: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        {
            let g = lock_recover(games());
            let stale = match g.sam.get(&thread_id) {
                Some(room) => room.start_countdown_at_ms != Some(deadline_ms),
                None => true,
            };
            if stale {
                return;
            }
        }
        let mut handler = lock_recover(sam_cmd::sam_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out = handler.handle_countdown_complete(
            &mut g,
            &mut *wallet,
            &mut *ledger,
            &thread_id,
            deadline_ms,
        );
        if out.replies.is_empty() && out.effects.is_empty() {
            return;
        }
        // Snapshot bàn TRƯỚC khi áp RemoveRoom (tới trắng kết thúc ngay
        // vẫn cần card bàn cuối + bài riêng để render).
        let room = g.sam.get(&thread_id);
        let mut dms: Vec<TimeoutDm> = Vec::new();
        for effect in &out.effects {
            match effect {
                sam_cmd::SamEffect::RemoveRoom => {
                    g.sam.remove(&thread_id);
                }
                sam_cmd::SamEffect::ScheduleTurn {
                    deadline_ms: next_deadline,
                    uid: next_uid,
                } => {
                    spawn_sam_turn_timer(
                        thread_id.clone(),
                        *next_deadline,
                        next_uid.clone(),
                    );
                }
                sam_cmd::SamEffect::SendPrivate { uid: dm_uid, text } => {
                    let spec = room.as_ref().and_then(|r| {
                        is_hand_dm_text(text).then(|| sam_cmd::sam_canvas_spec(r, "hand", dm_uid))
                    });
                    dms.push((dm_uid.clone(), text.clone(), spec));
                }
                sam_cmd::SamEffect::CancelTurn
                | sam_cmd::SamEffect::ScheduleCountdown { .. }
                | sam_cmd::SamEffect::ScheduleLobby(_) => {}
            }
        }
        // Card bàn (JS gửi card "sam" view "table" khi chia bài xong).
        let group_spec = match (&room, out.show_table) {
            (Some(r), true) => Some(sam_cmd::sam_canvas_spec(r, "table", "")),
            _ => None,
        };
                // Hết đếm ngược: thu hồi tin start (user chốt: hết giờ tự thu hồi).
        if let Some((msg_id, cli_msg_id)) = clock_target(
            &thread_id,
            deadline_ms.saturating_sub(SAM_START_COUNTDOWN_MS),
        ) {
            recall_clock_target(&thread_id, &msg_id, &cli_msg_id);
        }
deliver_or_queue(&thread_id, out.joined_text(), group_spec, Vec::new(), dms);
    });
}

/// Hết 5 phút sảnh chờ Sâm: hủy bàn + báo vào nhóm (JS
/// `scheduleLobbyCleanup`). Vé sai thì handler trả rỗng → im.
fn spawn_sam_lobby_timer(thread_id: String, ticket: games::sam::SamLobbyTicket) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(ticket.deadline_ms));
        let mut handler = lock_recover(sam_cmd::sam_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out =
            handler.handle_lobby_timeout(&mut g, &mut *wallet, &mut *ledger, &thread_id, ticket, now_ms());
        if out.replies.is_empty() {
            return;
        }
                // Hết sảnh chờ: thu hồi card bàn trước khi báo (JS `recallRoomCards`).
        if let Some((msg_id, cli_msg_id)) = clock_target(
            &thread_id,
            ticket.deadline_ms.saturating_sub(SAM_LOBBY_TIMEOUT_MS),
        ) {
            recall_clock_target(&thread_id, &msg_id, &cli_msg_id);
        }
deliver_or_queue(&thread_id, out.joined_text(), None, Vec::new(), Vec::new());
    });
}

/// Hết giờ lượt Tiến Lên 60 giây (cùng cơ chế chống timer cũ như Sâm).
fn spawn_tlmn_turn_timer(thread_id: String, deadline_ms: u64, uid: String) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        {
            let g = lock_recover(games());
            let stale = match g.tlmn.get(&thread_id) {
                Some(room) => {
                    room.turn_uid != uid || room.turn_deadline_ms != Some(deadline_ms)
                }
                None => true,
            };
            if stale {
                return;
            }
        }
        let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out =
            handler.handle_turn_timeout(&mut g, &mut *wallet, &mut *ledger, &thread_id, &uid);
        // Snapshot bàn TRƯỚC khi áp RemoveRoom (như timer Sâm).
        let room = g.tlmn.get(&thread_id);
        // DM bài cập nhật KHÔNG được vứt (lỗi T6): handler phát
        // `deal_hands` cho MỌI người trong bàn; timer gom lại để gửi
        // ngay (kèm card bài riêng từng người).
        let mut dms: Vec<TimeoutDm> = Vec::new();
        for effect in &out.effects {
            match effect {
                tlmn_cmd::TlmnEffect::RemoveRoom => {
                    g.tlmn.remove(&thread_id);
                }
                tlmn_cmd::TlmnEffect::ScheduleTurn {
                    deadline_ms: next_deadline,
                    uid: next_uid,
                } => {
                    spawn_tlmn_turn_timer(
                        thread_id.clone(),
                        *next_deadline,
                        next_uid.clone(),
                    );
                }
                tlmn_cmd::TlmnEffect::SendPrivate { uid: dm_uid, text } => {
                    // Biến thể "BÀI HOÀNG GIA CỦA ADMIN" cũng áp cho DM
                    // timeout (JS `sendPrivateHand`): caption đổi dòng
                    // đầu + spec render với `isAdmin` thật, không cứng
                    // `false` như trước.
                    let is_admin = game_is_admin(dm_uid);
                    let text = tlmn_royal_hand_dm(text, is_admin);
                    let spec = room.as_ref().and_then(|r| {
                        is_hand_dm_text(&text).then(|| {
                            tlmn_cmd::tlmn_canvas_spec(r, "hand", dm_uid, is_admin)
                        })
                    });
                    dms.push((dm_uid.clone(), text, spec));
                }
                tlmn_cmd::TlmnEffect::CancelTurn
                | tlmn_cmd::TlmnEffect::SetGameEnabled(_)
                | tlmn_cmd::TlmnEffect::ScheduleCountdown { .. }
                | tlmn_cmd::TlmnEffect::ScheduleLobby(_) => {}
            }
        }
        // Card bàn + tag người đến lượt (JS `sendGroupRoom` khi hết giờ).
        let mut group_text = out.joined_text();
        let mut group_mentions = Vec::new();
        let group_spec = match (&room, out.show_table) {
            (Some(r), true) => {
                if r.status == games::tlmn::RoomStatus::Playing {
                    let turn = r.players.iter().find(|pl| pl.uid == r.turn_uid);
                    if let Some(pl) = turn {
                        if !pl.ai && !games::tlmn::is_ai_uid(&pl.uid) {
                            let (t, m) =
                                tlmn_turn_mention(&group_text, &pl.uid, &pl.name);
                            group_text = t;
                            group_mentions = m;
                        }
                    }
                }
                Some(tlmn_cmd::tlmn_canvas_spec(r, "table", "", false))
            }
            _ => None,
        };
        deliver_or_queue(&thread_id, group_text, group_spec, group_mentions, dms);
    });
}

/// Hết 10s đếm ngược Tiến Lên: chia bài + gửi card bàn + DM bài riêng
/// cho cả bàn (JS `completeStartCountdown`). Timer tự kiểm tra deadline
/// trước (bàn đã hủy / đếm ngược khác thì im — như timer lượt).
fn spawn_tlmn_countdown_timer(thread_id: String, deadline_ms: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        {
            let g = lock_recover(games());
            let stale = match g.tlmn.get(&thread_id) {
                Some(room) => room.start_countdown_at_ms != Some(deadline_ms),
                None => true,
            };
            if stale {
                return;
            }
        }
        let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out = handler.handle_countdown_complete(
            &mut g,
            &mut *wallet,
            &mut *ledger,
            &thread_id,
            deadline_ms,
        );
        if out.replies.is_empty() && out.effects.is_empty() {
            return;
        }
        // Snapshot bàn TRƯỚC khi áp RemoveRoom (như timer lượt).
        let room = g.tlmn.get(&thread_id);
        let mut dms: Vec<TimeoutDm> = Vec::new();
        for effect in &out.effects {
            match effect {
                tlmn_cmd::TlmnEffect::RemoveRoom => {
                    g.tlmn.remove(&thread_id);
                }
                tlmn_cmd::TlmnEffect::ScheduleTurn {
                    deadline_ms: next_deadline,
                    uid: next_uid,
                } => {
                    spawn_tlmn_turn_timer(
                        thread_id.clone(),
                        *next_deadline,
                        next_uid.clone(),
                    );
                }
                tlmn_cmd::TlmnEffect::SendPrivate { uid: dm_uid, text } => {
                    let is_admin = game_is_admin(dm_uid);
                    let text = tlmn_royal_hand_dm(text, is_admin);
                    let spec = room.as_ref().and_then(|r| {
                        is_hand_dm_text(&text).then(|| {
                            tlmn_cmd::tlmn_canvas_spec(r, "hand", dm_uid, is_admin)
                        })
                    });
                    dms.push((dm_uid.clone(), text, spec));
                }
                tlmn_cmd::TlmnEffect::CancelTurn
                | tlmn_cmd::TlmnEffect::SetGameEnabled(_)
                | tlmn_cmd::TlmnEffect::ScheduleCountdown { .. }
                | tlmn_cmd::TlmnEffect::ScheduleLobby(_) => {}
            }
        }
        // Card bàn + tag người đến lượt (JS `sendGroupRoom` khi chia bài).
        let mut group_text = out.joined_text();
        let mut group_mentions = Vec::new();
        let group_spec = match (&room, out.show_table) {
            (Some(r), true) => {
                if r.status == games::tlmn::RoomStatus::Playing {
                    let turn = r.players.iter().find(|pl| pl.uid == r.turn_uid);
                    if let Some(pl) = turn {
                        if !pl.ai && !games::tlmn::is_ai_uid(&pl.uid) {
                            let (t, m) =
                                tlmn_turn_mention(&group_text, &pl.uid, &pl.name);
                            group_text = t;
                            group_mentions = m;
                        }
                    }
                }
                Some(tlmn_cmd::tlmn_canvas_spec(r, "table", "", false))
            }
            _ => None,
        };
                // Hết đếm ngược: thu hồi tin start (user chốt: hết giờ tự thu hồi).
        if let Some((msg_id, cli_msg_id)) = clock_target(
            &thread_id,
            deadline_ms.saturating_sub(TLMN_START_COUNTDOWN_MS),
        ) {
            recall_clock_target(&thread_id, &msg_id, &cli_msg_id);
        }
deliver_or_queue(&thread_id, group_text, group_spec, group_mentions, dms);
    });
}

/// Hết 60 giây sảnh chờ Tiến Lên: hủy bàn + báo vào nhóm (JS
/// `scheduleLobbyCleanup`). Vé sai thì handler trả rỗng → im.
fn spawn_tlmn_lobby_timer(thread_id: String, ticket: games::tlmn::TlmnLobbyTicket) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(ticket.deadline_ms));
        let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out =
            handler.handle_lobby_timeout(&mut g, &mut *wallet, &mut *ledger, &thread_id, ticket, now_ms());
        if out.replies.is_empty() {
            return;
        }
                // Hết sảnh chờ: thu hồi card bàn trước khi báo (JS `recallRoomCards`).
        if let Some((msg_id, cli_msg_id)) = clock_target(
            &thread_id,
            ticket.deadline_ms.saturating_sub(TLMN_LOBBY_TIMEOUT_MS),
        ) {
            recall_clock_target(&thread_id, &msg_id, &cli_msg_id);
        }
deliver_or_queue(&thread_id, out.joined_text(), None, Vec::new(), Vec::new());
    });
}

/// Gửi bài riêng kèm card ảnh khi có spec (JS gửi card `"sam"`/`"tlmn"`
/// view `"hand"` qua DM, text làm caption); render/lỗi gửi thì rớt về
/// text DM như cũ. File PNG tạm xóa ngay sau khi gửi xong.
async fn send_private_hand_card(
    ctx: &CmdCtx<'_>,
    uid: &str,
    msg: &str,
    spec: Option<serde_json::Value>,
) -> bool {
    let Some(spec) = spec else {
        return send_private_hand(ctx, uid, msg).await;
    };
    let Some(bot) = ctx.bot else {
        return false;
    };
    let path = match tokio::task::spawn_blocking(move || render_spec_to_temp(&spec, "jt-game-hand")).await {
        Ok(Some(path)) => path,
        _ => return send_private_hand(ctx, uid, msg).await,
    };
    let target = private_target(bot, uid);
    // Text gửi TRƯỚC, card bài gửi sau qua ORIGINAL. Trả true nếu
    // text hoặc file tới nơi.
    let text_sent = send_private_hand(ctx, uid, msg).await;
    let r = bot
        .send_file_original(&target, &path.to_string_lossy(), false)
        .await;
    let _ = std::fs::remove_file(&path);
    r.is_ok() || text_sent
}

/// Gửi bài riêng cho 1 người chơi (Zalo DM; nếu là tài khoản bot thì gửi vào Cloud của tôi / My Document).
async fn send_private_hand(ctx: &CmdCtx<'_>, uid: &str, msg: &str) -> bool {
    let Some(bot) = ctx.bot else { return false };
    let is_bot = uid == "0" || uid.is_empty() || uid == bot.uid;
    let target = if is_bot {
        bot.send2me_id().unwrap_or_else(|| bot.uid.clone())
    } else {
        uid.to_string()
    };
    match bot.send_message(&target, msg, false).await {
        Ok(_) => true,
        Err(e) => {
            eprintln!("[game] send_private_hand uid={target} lỗi: {e}");
            false
        }
    }
}

// ── Caro ────────────────────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/caro` là
// `games::caro_cmd::CaroHandler` (port từ plugins/commands/caro.js:
// menu/help, solo/pvp, BXH/sao, on/off, timeout). Hàm `caro` dưới đây
// chỉ là adapter mỏng: dựng `CaroInput` từ `CmdCtx`, gọi handler trên
// store toàn cục, chuyển `CaroOutput` về `CmdReply::Text` (Board →
// fallback text vì Canvas chưa nối ở đường này) và áp dụng các effect
// hẹn giờ/hủy ván. Router sau này sẽ gọi thẳng `CaroHandler` (giữ
// `CaroHandler` riêng + implement `CaroUserStats` trên Users store) và
// dùng `handle_incoming` cho tin nhắn thường — xem hợp đồng trong
// `caro_cmd.rs`.
//
// CHƯA nối ở đường adapter này:
// - Hẹn giờ thật: effect ScheduleTurn/ScheduleLobby spawn timer nền
//   trong fun.rs (`spawn_caro_turn_timer` / `spawn_caro_lobby_timer`)
//   với ticket trong effect; hết giờ gọi `handle_turn_timeout` /
//   `handle_lobby_timeout`, timer cũ tự vô hiệu qua ticket.
// - Cờ `caro_enabled` ĐÃ nối: `/caro on|off` delegate cho handler
//   (kiểm tra admin bot, off hủy ván + trả lại bàn cờ "⚔️ CARO ĐÃ HỦY"
//   như JS) và adapter lưu cờ thật vào `ThreadData` qua effect
//   `SetGameEnabled` (xem `caro` + `save_game_flag`); lần gọi sau đọc
//   lại cờ từ store. Timer hết giờ không bao giờ phát effect này nên
//   `caro_apply_effects` cứ bỏ qua nó.
// - Tên hiển thị ĐÃ nối: `CaroInput.name` lấy từ
//   `ctx.sender_display_name()` (router điền dName; chưa điền thì UID).

/// Áp dụng effect của `CaroOutput` vào store toàn cục (đường adapter).
/// - ScheduleTurn/ScheduleLobby: hẹn giờ thật bằng ticket trong effect
///   (deadline đã ghi trong store khi handler tạo ticket — không gọi
///   `schedule_*_timeout` lần nữa, ticket tạo lại sẽ bị mồ côi).
/// - CancelLobby: không cần làm gì — `join` đã chuyển phòng sang
///   Active nên ticket lobby cũ tự vô hiệu (`expire_lobby` chỉ nhận
///   phòng Waiting).
/// - FinishGame: xóa session khỏi store.
/// - SetGameEnabled: không áp dụng ở đây — adapter lưu cờ vào
///   ThreadData ở đường lệnh (`caro`, qua `save_game_flag`); timer
///   hết giờ không phát effect này nên cứ bỏ qua.
fn caro_apply_effects(store: &mut caro::CaroStore, effects: &[caro_cmd::CaroEffect], thread_id: &str) {
    for effect in effects {
        match effect {
            caro_cmd::CaroEffect::ScheduleTurn(ticket) => {
                spawn_caro_turn_timer(thread_id.to_string(), *ticket);
            }
            caro_cmd::CaroEffect::ScheduleLobby(ticket) => {
                spawn_caro_lobby_timer(thread_id.to_string(), *ticket);
            }
            caro_cmd::CaroEffect::CancelLobby => {}
            caro_cmd::CaroEffect::FinishGame => {
                store.finish(thread_id);
            }
            caro_cmd::CaroEffect::SetGameEnabled(_) => {}
        }
    }
}

pub async fn caro(ctx: &CmdCtx<'_>) -> CmdReply {
    // Game đã lên web (§2): nước đi bằng tin nhắn thường im lặng;
    // lệnh gameplay trong nhóm → entry card + tin link riêng (§2c).
    // on/off ở lại chat (điều khiển admin, cần chạy cả khi web sập).
    if ctx.plain_game_move {
        return CmdReply::None;
    }
    // Game đang tắt trong nhóm → KHÔNG đưa link web, để engine trả câu
    // "đã tắt" trong chat như cũ (test caro_on_off_... bắt hành vi này).
    let enabled = game_flag_enabled(ctx, GameFlag::Caro).await;
    if ctx.is_group && !game_stays_in_chat("caro", &ctx.args) && enabled {
        return game_entry_reply(ctx, "caro").await;
    }
    let args: Vec<String> = ctx.args.clone();
    // on/off: delegate thẳng cho handler — nó kiểm tra admin bot, off
    // hủy ván đang chạy (trả lại bàn cờ "⚔️ CARO ĐÃ HỦY") và trả đúng
    // câu báo JS ("✅ Đã bật..." / "🚫 Đã tắt..."); adapter chỉ lưu cờ
    // thật vào ThreadData qua effect SetGameEnabled (xem dưới).
    // other_game_busy thật (JS chặn mở Caro khi nhóm đang có Nối Từ /
    // Ghép Chữ): đọc state game thật, không hardcode.
    let other_game_busy = {
        let g = lock_recover(games());
        let now = now_ms() as i64;
        g.noitu.is_active(ctx.thread_id)
            || g.noitu_quick.is_active(ctx.thread_id)
            || g.noitu_rooms.get(ctx.thread_id).is_some()
            || g.ghepchu.is_busy(ctx.thread_id, now)
    };
    let input = caro_cmd::CaroInput {
        thread_id: ctx.thread_id,
        uid: ctx.uid_from,
        name: ctx.sender_display_name(),
        args,
        prefix: &ctx.config.prefix,
        is_admin: is_admin(ctx),
        game_enabled: enabled,
        other_game_busy,
        now_ms: now_ms(),
    };
    // Thứ tự khóa cố định: handler → stats → games (tránh deadlock;
    // handler không tự khóa lại các mutex này trong lúc xử lý).
    // Khóa tự phục hồi khi poisoned (lỗi 2) — xem `lock_recover`.
    // Lock chỉ giữ trong block này: thả hết trước khi render bàn cờ —
    // render là việc CPU nặng, giữ lock game xuyên suốt sẽ chặn mọi
    // lệnh game khác toàn bot trong lúc render.
    // Khóa nằm trong block: guard chết ở cuối block, TRƯỚC mọi `.await`
    // phía dưới (giữ std Mutex qua await thì future thành !Send và
    // `tokio::spawn` trong listen.rs không biên dịch được — cùng mẫu
    // block như `noitu`/`sam`/`tlmn`).
    let out = {
        let mut handler = lock_recover(caro_cmd::caro_handler());
        let mut stats = lock_recover(game_stats::persistent_game_stats());
        let mut g = lock_recover(games());
        handler.handle_command(&mut g.caro, &mut *stats, input)
    };
    // Lưu cờ bật/tắt thật (effect chỉ xuất hiện ở nhánh on/off).
    let mut persist_failed = false;
    if let Some(flag) = out.effects.iter().find_map(|e| match e {
        caro_cmd::CaroEffect::SetGameEnabled(v) => Some(*v),
        _ => None,
    }) {
        persist_failed = !save_game_flag(ctx, GameFlag::Caro, flag).await;
    }
    {
        let mut g = lock_recover(games());
        caro_apply_effects(&mut g.caro, &out.effects, ctx.thread_id);
    }
    if out.replies.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    let board_reply = out.replies.iter().find_map(|r| match r {
        caro_cmd::CaroReply::Board { session, .. } => {
            let spec = caro_cmd::caro_canvas_spec(session);
            // Thông báo timeout đang chờ cũng ghép vào caption card
            // (trước đây đường card bỏ qua hàng đợi — lỗi C3).
            let caption = with_pending_notices(ctx.thread_id, r.caption_text());
            Some((spec, caption))
        }
        _ => None,
    });
    if let Some((spec, caption)) = board_reply {
        // Render bàn cờ trên thread blocking: render đồng bộ chặn
        // thread async, làm chậm mọi lệnh khác đang chờ.
        // perf3: JPEG thay PNG Best — bàn cờ 750x972 tổng encode+upload
        // thắng ở cả 2 mức upload đã đo (841ms vs 1459ms @4.7ms/KB,
        // 2324ms vs 3540ms @13.3ms/KB), cùng q88 như mọi thẻ khác.
        if let Ok(Ok(jpg)) =
            tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec)).await
        {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!("caro-{}-{ts}.jpg", ctx.thread_id));
            if std::fs::write(&path, &jpg).is_ok() {
                return CmdReply::Attachment {
                    text: caption,
                    file: path,
                };
            }
        }
    }
    let mut joined = out
        .replies
        .iter()
        .map(|r| r.fallback_text())
        .collect::<Vec<_>>()
        .join("\n");
    if persist_failed {
        joined.push_str(
            "\n⚠️ Đã bật/tắt Caro nhưng chưa lưu được cài đặt vào nhóm, thử lại sau.",
        );
    }
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    let joined = with_pending_notices(ctx.thread_id, joined);
    if joined.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    text(joined)
}


// ── Nối Từ ──────────────────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/nt` là
// `games::noitu_cmd::NoituHandler` (port từ plugins/commands/noitu.js:
// go/classic/q/room, BXH/sao, on/off, timeout). Hàm `noitu` dưới đây chỉ
// là adapter mỏng, đúng mẫu `caro`: dựng `NoituInput`/`NoituIncoming` từ
// `CmdCtx`, gọi handler trên store toàn cục + stats trong bộ nhớ, chuyển
// `NoituOutput` về `CmdReply::Text` và áp dụng các effect còn lại.
//
// Định tuyến trong adapter (router truyền cả lệnh lẫn tin nhắn thường vào
// đây, nội dung nằm trong `args`):
// - args[0] là 1 action lệnh đã biết → `handle_command`.
// - còn lại, nếu `is_noitu_message` (đang có ván + người chơi) → `handle_incoming`.
// - còn lại → `handle_command` (trả help cho action lạ / không có args).
// "lose"/"thua" KHÔNG phải action lệnh trong handler (chúng là tin nhắn
// thường — xem noitu_cmd.rs:667) nên đi qua `handle_incoming` khi đang có ván.
// "skip" cũng không đưa vào action lệnh: trong ván tốc độ nó nộp lại cụm
// hiện tại, trong classic nó bỏ lượt (xem `handle_incoming`); trong ván
// Ghép Chữ nó bỏ qua câu đố (xem nhánh `skip` của handler); ngoài ván thì
// rơi về `handle_command` và nhận help (đúng JS).
//
// CHƯA nối ở đường adapter này:
// - Hẹn giờ thật: effect ScheduleSoloTurn/ScheduleQuickExpiry spawn
//   timer nền trong fun.rs (`spawn_noitu_solo_timer` /
//   `spawn_noitu_quick_timer`); deadline đã được handler ghi vào store
//   (`begin_solo_turn` / `QuickStore::start`).
// - Cờ `noitu_enabled` ĐÃ nối: `/nt on|off` delegate cho handler
//   (kiểm tra admin bot, off hủy mọi ván đang chạy) và adapter lưu cờ
//   thật vào `ThreadData` qua effect `SetGameEnabled` (xem `noitu` +
//   `save_game_flag`); lần gọi sau đọc lại cờ từ store.
// - Tên hiển thị ĐÃ nối: `NoituInput`/`NoituIncoming.name` lấy từ
//   `ctx.sender_display_name()` (router điền dName; chưa điền thì UID).
// - Ghép Chữ (`nt gc`) và tra từ điển (`nt check`/`words`) ĐÃ nối:
//   `nt gc` giữ chỗ rồi adapter chuẩn bị câu đố qua effect
//   `GhepchuNeedsPuzzle` (API trước, kho dự phòng sau); `nt check` tra
//   API trước rồi handler tra offline; `nt words` nạp pool nền rồi báo
//   số từ; hết 90s thì timer nền gửi thẻ kết quả (`ScheduleGhepchuExpiry`).
//   Lượt bot solo bí trong kho curated thì adapter tra từ điển local
//   (`SoloBotNeedsDynamicReply` → `complete_solo_bot_reply`).

/// Action lệnh mà `NoituHandler::handle_command` xử lý (xem các nhánh của nó).
/// "lose"/"thua"/"skip" cố tình vắng mặt — xem ghi chú định tuyến ở trên.
const NOITU_COMMAND_ACTIONS: &[&str] = &[
    "help", "gc", "check", "words", "bxh", "rank", "reset", "on", "off", "go", "classic",
    "q", "room", "start", "join", "leave", "pass", "stop",
];

/// Áp dụng effect của `NoituOutput` (đường adapter).
/// - ScheduleSoloTurn/ScheduleQuickExpiry: hẹn giờ thật (timer nền gọi
///   `handle_solo_timeout` / `handle_quick_timeout` khi tới deadline;
///   deadline đã được handler ghi vào store qua `begin_solo_turn` /
///   `QuickStore::start`).
/// - ScheduleGhepchuExpiry: hẹn hết 90s ván Ghép Chữ (timer nền gọi
///   `handle_ghepchu_timeout` rồi gửi thẻ kết quả).
/// - CancelSoloTurn/CancelQuickExpiry/CancelGhepchuExpiry: không có
///   timer thật ở đường này (timer tự vô hiệu khi ván đã kết thúc).
/// - GhepchuNeedsPuzzle/SoloBotNeedsDynamicReply: không áp dụng ở đây —
///   adapter xử lý trực tiếp trong `noitu` (chuẩn bị câu đố / tra local
///   động) trước khi trả `CmdReply`.
/// - SetGameEnabled: không áp dụng ở đây — adapter lưu cờ vào
///   ThreadData ở đường lệnh (`noitu`, qua `save_game_flag`); timer
///   hết giờ không phát effect này nên cứ bỏ qua.
fn noitu_apply_effects(effects: &[noitu_cmd::NoituEffect], thread_id: &str) {
    for effect in effects {
        match effect {
            noitu_cmd::NoituEffect::ScheduleSoloTurn { deadline_ms } => {
                spawn_noitu_solo_timer(thread_id.to_string(), *deadline_ms);
            }
            noitu_cmd::NoituEffect::ScheduleQuickExpiry { deadline_ms } => {
                spawn_noitu_quick_timer(thread_id.to_string(), *deadline_ms);
            }
            noitu_cmd::NoituEffect::ScheduleGhepchuExpiry { deadline_ms, token } => {
                spawn_ghepchu_expiry_timer(thread_id.to_string(), *deadline_ms, *token);
            }
            noitu_cmd::NoituEffect::CancelSoloTurn
            | noitu_cmd::NoituEffect::CancelQuickExpiry
            | noitu_cmd::NoituEffect::CancelGhepchuExpiry => {}
            noitu_cmd::NoituEffect::GhepchuNeedsPuzzle { .. }
            | noitu_cmd::NoituEffect::SoloBotNeedsDynamicReply { .. } => {}
            noitu_cmd::NoituEffect::SetGameEnabled(_) => {}
        }
    }
}

pub async fn noitu(ctx: &CmdCtx<'_>) -> CmdReply {
    noitu_impl(ctx, ctx.args.clone(), false).await
}

/// `/ghepchu` — Ghép Chữ: JS chỉ có mode `gc` của `/noitu`
/// (`plugins/commands/noitu.js`: `nt gc`), chưa từng có lệnh riêng.
/// Đăng ký lệnh riêng vì user gõ `/ghepchu` (live 2026-12-05:
/// "⚠️ Lệnh không tồn tại!"). Chạy đúng flow `gc` trong chat, không
/// lên web (chưa có `/game/ghepchu`): bare → hướng dẫn; `choi`/`gc`/
/// `start` → bắt đầu ván; còn lại chuyển thẳng sang handler noitu
/// (`skip`/`stop`/`bxh`/`check`/... y như `/nt <args>`).
pub async fn ghepchu(ctx: &CmdCtx<'_>) -> CmdReply {
    let first = ctx
        .args
        .first()
        .map(|a| a.to_lowercase())
        .unwrap_or_default();
    match first.as_str() {
        "" | "hd" | "help" | "guide" => {
            let enabled = game_flag_enabled(ctx, GameFlag::Noitu).await;
            text(ghepchu_guide_text(&ctx.config.prefix, enabled))
        }
        "gc" | "choi" | "start" => noitu_impl(ctx, vec!["gc".to_string()], true).await,
        _ => noitu_impl(ctx, ctx.args.clone(), true).await,
    }
}

/// Hướng dẫn Ghép Chữ — luật y hệt JS `startGhepChu` + engine
/// (`ROUND_SECONDS` 90s, `CORRECT_POINTS` +10, `SKIP_PENALTY` −5s).
fn ghepchu_guide_text(prefix: &str, enabled: bool) -> String {
    let status = if enabled { "🟢 BẬT" } else { "🔴 TẮT" };
    [
        "🎮 GHÉP CHỮ — XẾP CHỮ THÀNH TỪ".to_string(),
        format!("💤 Trạng thái: {status}"),
        String::new(),
        "🔤 Xếp các chữ cái xáo trộn thành từ tiếng Việt có nghĩa.".to_string(),
        "⏱️ Mỗi ván 90 giây · ✅ Đúng +10 điểm.".to_string(),
        "⏭️ Gõ skip để bỏ qua (−5 giây) · 🛑 Gõ stop để dừng ván.".to_string(),
        "💡 Chữ cái VIẾT HOA là chữ cái đầu tiên của từ cần tìm!".to_string(),
        "👉 Gõ đáp án trực tiếp vào chat.".to_string(),
        String::new(),
        format!("▶️ Gõ {prefix}ghepchu choi để bắt đầu (hoặc {prefix}nt gc)."),
        "📚 Từ điển local: vntk/dictionary (MIT)".to_string(),
    ]
    .join("\n")
}

async fn noitu_impl(ctx: &CmdCtx<'_>, args: Vec<String>, is_ghepchu: bool) -> CmdReply {
    // Ghép Chữ chưa lên web (không có `/game/ghepchu`): đáp án gõ
    // trực tiếp trong chat vẫn phải chạy (JS `handleGhepChuText`) —
    // các game đã lên web thì nước đi bằng tin nhắn thường im lặng.
    let ghepchu_active = {
        let g = lock_recover(games());
        g.ghepchu.is_busy(ctx.thread_id, now_ms() as i64)
    };
    if ctx.plain_game_move && !ghepchu_active {
        return CmdReply::None;
    }
    // Game đang tắt trong nhóm → KHÔNG đưa link web, để engine trả câu
    // "đang tắt" trong chat như cũ (test noitu_on_off_... bắt hành vi này).
    // Ghép Chữ không có web entry; đáp án gc trong chat cũng không.
    let enabled = game_flag_enabled(ctx, GameFlag::Noitu).await;
    if ctx.is_group
        && !is_ghepchu
        && !(ctx.plain_game_move && ghepchu_active)
        && !game_stays_in_chat("noitu", &args)
        && enabled
    {
        return game_entry_reply(ctx, "noitu").await;
    }
    // Game đã lên web (§2): lệnh gameplay trong nhóm → entry card +
    // tin link riêng (§2c). on/off/reset/tra cứu/gc/bxh ở lại chat.
    // on/off: delegate thẳng cho handler — nó kiểm tra admin bot, off
    // hủy mọi ván đang chạy và trả đúng câu báo JS ("✅ Đã bật..." /
    // "🚫 Đã tắt..."); adapter chỉ lưu cờ thật vào ThreadData qua
    // effect SetGameEnabled (xem dưới).
    let raw = args.join(" ");
    let action = args
        .first()
        .map(|a| a.to_lowercase())
        .unwrap_or_default();
    let is_command = args.is_empty()
        || NOITU_COMMAND_ACTIONS.contains(&action.as_str());
    // Tính trước khi `args` bị move vào `NoituInput` (dùng ở cuối hàm).
    let is_help = args.is_empty()
        || args
            .first()
            .map(|a| a.as_str())
            .is_some_and(|a| a == "help" || a == "guide");
    // `nt check`: tra từ điển local trước (JS `checkNoituWord`); có nghĩa
    // thì trả thẳng, không có / lỗi mạng thì rơi xuống handler tra offline
    // (kho nghĩa curated + kho dự phòng + pool đã nạp).
    if action == "check" {
        let term = args[1..].join(" ").trim().to_string();
        if !term.is_empty() && term.chars().count() <= 80 {
            if let Some(entry) = crate::dict::lookup_term(&term).await {
                return text(format!(
                    "📖 TRA CỨU TỪ VỰNG\n🔤 {}\n💡 {}\n📚 Nguồn: {}",
                    entry.answer, entry.definition, entry.dictionary_source
                ));
            }
        }
    }
    // `nt words`: nạp thêm pool local ở chế độ nền rồi báo số từ (JS
    // `refreshApiWordPool` chạy nền trước khi trả stats).
    if action == "words" {
        tokio::spawn(crate::dict::refresh_api_pool());
    }
    // Ghép Chữ đang chạy không — đọc state thật (cờ này chỉ dùng cho
    // nhánh help; ván gc chặn nhau bằng store trong handler).
    let ghepchu_busy = {
        let g = lock_recover(games());
        g.ghepchu.is_busy(ctx.thread_id, now_ms() as i64)
    };
    let mut out = {
        // Thứ tự khóa cố định: handler → stats → games (tránh deadlock;
        // handler không tự khóa lại các mutex này trong lúc xử lý).
        // Khóa tự phục hồi khi poisoned (lỗi 2) — xem `lock_recover`.
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut stats = lock_recover(game_stats::persistent_game_stats());
        let mut g = lock_recover(games());
        let via_incoming = (!is_command || (ctx.plain_game_move && ghepchu_active))
            && handler.is_noitu_message(&g, ctx.thread_id, ctx.uid_from);
        if via_incoming {
            handler.handle_incoming(
                &mut g,
                &mut *stats,
                noitu_cmd::NoituIncoming {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.sender_display_name().to_string(),
                    text: raw,
                    is_admin: is_admin(ctx),
                    now_ms: now_ms(),
                },
            )
        } else {
            handler.handle_command(
                &mut g,
                &mut *stats,
                noitu_cmd::NoituInput {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.sender_display_name().to_string(),
                    args,
                    prefix: ctx.config.prefix.clone(),
                    is_admin: is_admin(ctx),
                    game_enabled: enabled,
                    ghepchu_busy,
                    now_ms: now_ms(),
                },
            )
        }
    };
    // Ghép Chữ cần câu đố (mở ván / trả lời đúng / bỏ qua): chuẩn bị
    // câu đố đồng bộ (pool local → kho dự phòng) rồi đưa vào ván; token
    // phải khớp phiên hiện tại, không thì ván đã bị thay — giữ nguyên
    // output cũ (handler đã trả text chờ, không gửi thẻ sai ván).
    if let Some((token, caption)) = out.effects.iter().find_map(|e| match e {
        noitu_cmd::NoituEffect::GhepchuNeedsPuzzle { token, caption } => {
            Some((*token, caption.clone()))
        }
        _ => None,
    }) {
        let (token_ok, puzzle) = {
            let g = lock_recover(games());
            let session = g.ghepchu.get(ctx.thread_id);
            let token_ok = session
                .as_ref()
                .map(|s| s.session_token == token)
                .unwrap_or(false);
            let used = session
                .map(|s| s.used_answers.clone())
                .unwrap_or_default();
            let puzzle = ghepchu::prepare_puzzle(&used, &mut rand::thread_rng());
            (token_ok, puzzle)
        };
        if token_ok {
            let completed = {
                let mut handler = lock_recover(noitu_cmd::noitu_handler());
                let mut g = lock_recover(games());
                handler.complete_ghepchu_puzzle(
                    &mut g,
                    ctx.thread_id,
                    puzzle,
                    &caption,
                    now_ms(),
                )
            };
            out = completed;
        }
    }
    // Lượt bot solo bí trong kho curated: tra từ điển local (JS
    // `findDynamicReply` + `getPhraseMeaning`, 700ms); có cụm có nghĩa
    // thì đánh nước đó, không thì người thắng Bot (+5⭐).
    if let Some(need) = out.effects.iter().find_map(|e| match e {
        noitu_cmd::NoituEffect::SoloBotNeedsDynamicReply { need } => Some(need.clone()),
        _ => None,
    }) {
        let used = {
            let g = lock_recover(games());
            g.noitu
                .get(ctx.thread_id)
                .map(|s| s.used.iter().cloned().collect::<Vec<_>>())
                .unwrap_or_default()
        };
        let entry = crate::dict::find_dynamic_reply(&need, &used).await;
        let completed = {
            let mut handler = lock_recover(noitu_cmd::noitu_handler());
            let mut stats = lock_recover(game_stats::persistent_game_stats());
            let mut g = lock_recover(games());
            match &entry {
                Some(entry) => handler.complete_solo_bot_reply(
                    &mut g,
                    &mut *stats,
                    ctx.thread_id,
                    &entry.answer,
                    Some(&entry.definition),
                    now_ms(),
                ),
                None => handler.complete_solo_bot_reply(
                    &mut g,
                    &mut *stats,
                    ctx.thread_id,
                    "",
                    None,
                    now_ms(),
                ),
            }
        };
        out = completed;
    }
    // Lưu cờ bật/tắt thật (effect chỉ xuất hiện ở nhánh on/off).
    let mut persist_failed = false;
    if let Some(flag) = out.effects.iter().find_map(|e| match e {
        noitu_cmd::NoituEffect::SetGameEnabled(v) => Some(*v),
        _ => None,
    }) {
        persist_failed = !save_game_flag(ctx, GameFlag::Noitu, flag).await;
    }
    noitu_apply_effects(&out.effects, ctx.thread_id);
    // Thẻ Canvas Ghép Chữ (JS `sendGhepChuCard`): render spec → ảnh
    // đính kèm + caption; render lỗi thì gửi text (caption + fallback).
    if let Some((spec, caption)) = out.replies.iter().find_map(|r| match r {
        noitu_cmd::NoituReply::GhepchuCard { spec, caption, .. } => {
            Some((spec.clone(), caption.clone()))
        }
        _ => None,
    }) {
        let caption = with_pending_notices(ctx.thread_id, caption);
        if let Ok(Ok(jpg)) =
            tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec)).await
        {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!("ghepchu-{ts}.jpg"));
            if std::fs::write(&path, &jpg).is_ok() {
                return CmdReply::Attachment {
                    text: caption,
                    file: path,
                };
            }
        }
    }
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    let mut msg = with_pending_notices(ctx.thread_id, out.joined_text());
    if persist_failed {
        msg.push_str(
            "\n⚠️ Đã bật/tắt Nối Từ nhưng chưa lưu được cài đặt vào nhóm, thử lại sau.",
        );
    }
    if msg.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    if is_help {
        let spec = serde_json::json!({
            "type": "noitu-guide",
            "theme": "Aurora Cyber",
        });
        // Render thẻ hướng dẫn trên thread blocking: render đồng bộ
        // chặn thread async, làm chậm mọi lệnh khác đang chờ.
        if let Ok(Ok(jpg)) =
            tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec)).await
        {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!("noitu-guide-{ts}.jpg"));
            if std::fs::write(&path, &jpg).is_ok() {
                return CmdReply::Attachment {
                    text: msg.clone(),
                    file: path,
                };
            }
        }
    }
    text(msg)
}

// ── Sâm Lốc ─────────────────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/sam` là
// `games::sam_cmd::SamHandler` (port từ plugins/commands/sam.js).
// Hàm `sam` dưới đây chỉ là adapter mỏng, đúng mẫu `caro`/`noitu`:
// dựng `SamInput`/`SamIncoming` từ `CmdCtx`, gọi handler trên store toàn
// cục + ví trong bộ nhớ (`MemTlmnWallet` — Sâm dùng chung ví với Tiến Lên),
// chuyển `SamOutput` về `CmdReply::Text` và áp dụng các effect còn lại.
//
// Định tuyến như `noitu` (action lệnh đã biết → `handle_command`; còn lại,
// nếu `is_sam_message` → `handle_incoming`; còn lại → `handle_command`).
// Sâm không có on/off (xem `SAM_USAGE`) nên adapter không chặn gì thêm.
// Tin nhắn thường 2 từ ("xin lang", "roi ban", "huy ban", "bo luot") đi
// qua `is_sam_message` vì args[0] của chúng không phải action lệnh.
//
// CHƯA nối ở đường adapter này:
// - Hẹn giờ thật: effect ScheduleTurn spawn timer nền trong fun.rs
//   (`spawn_sam_turn_timer`); deadline đã nằm trong room (engine đã
//   ghi khi chia/đánh bài). Effect ScheduleCountdown hẹn đếm ngược
//   10s (`spawn_sam_countdown_timer` → chia bài khi hết giờ) và
//   ScheduleLobby hẹn hủy sảnh chờ 5 phút (`spawn_sam_lobby_timer`).
// - Ví xu Users thật: settlement tính sổ vào ví `MemTlmnWallet` (đã bền
//   qua restart nhờ file JSON, chưa trừ/cộng ví Users Supabase);
//   BXH Sâm chưa có (JS cũng không có lệnh bxh cho Sâm).
// - Tên hiển thị người chơi lấy từ `ctx.sender_display_name()`
//   (router điền dName; chưa điền thì fallback UID). Sâm không có
//   on/off (JS cũng không có) nên không có cờ bật/tắt.

/// Action lệnh mà `SamHandler::handle_command` xử lý (xem các nhánh của nó).
const SAM_COMMAND_ACTIONS: &[&str] = &[
    "help", "go", "open", "create", "join", "start", "baosam", "bao", "xinlang", "pass",
    "bo", "leave", "stop", "cuoc", "bet", "info", "status",
];

/// Áp dụng effect của `SamOutput` (đường adapter). Trả danh sách uid mà
/// gửi bài riêng thất bại để adapter báo vào tin nhóm (xem `sam`).
/// - SendPrivate: gửi qua DM kèm card bài riêng (render từ `room`
///   snapshot trước khi xóa bàn); lỗi thì ghi lại, không làm hỏng lệnh.
/// - RemoveRoom: xóa bàn khỏi store (ván đã kết thúc/quyết toán).
/// - ScheduleTurn: hẹn giờ thật (timer nền gọi `handle_turn_timeout`
///   khi tới deadline; deadline đã nằm trong room).
/// - CancelTurn: không có timer thật ở đường này.
async fn sam_apply_effects(
    ctx: &CmdCtx<'_>,
    effects: &[sam_cmd::SamEffect],
    room: Option<&games::sam::SamRoom>,
) -> Vec<String> {
    let mut failed_dm = Vec::new();
    for effect in effects {
        match effect {
            sam_cmd::SamEffect::SendPrivate { uid, text } => {
                let spec = room.and_then(|r| {
                    is_hand_dm_text(text).then(|| sam_cmd::sam_canvas_spec(r, "hand", uid))
                });
                if !send_private_hand_card(ctx, uid, text, spec).await {
                    failed_dm.push(uid.clone());
                }
            }
            sam_cmd::SamEffect::RemoveRoom => {
                lock_recover(games()).sam.remove(ctx.thread_id);
            }
            sam_cmd::SamEffect::ScheduleTurn { deadline_ms, uid } => {
                spawn_sam_turn_timer(ctx.thread_id.to_string(), *deadline_ms, uid.clone());
            }
            sam_cmd::SamEffect::ScheduleCountdown { deadline_ms } => {
                spawn_sam_countdown_timer(ctx.thread_id.to_string(), *deadline_ms);
                // Reaction đồng hồ đếm ngược start (user chốt 2026-11-27
                // ~18:59): tick 1s như JS, hết 10s timer thu hồi tin start.
                spawn_clock_ticker(
                    ctx.thread_id.to_string(),
                    ClockGame::Sam,
                    ClockKind::Start,
                    room.map(|r| r.id.clone()).unwrap_or_default(),
                    now_ms(),
                    *deadline_ms,
                );
            }
            sam_cmd::SamEffect::ScheduleLobby(ticket) => {
                spawn_sam_lobby_timer(ctx.thread_id.to_string(), *ticket);
                // Reaction đồng hồ sảnh chờ: tick 10s đúng spec user,
                // hết 5 phút timer thu hồi card bàn.
                spawn_clock_ticker(
                    ctx.thread_id.to_string(),
                    ClockGame::Sam,
                    ClockKind::Lobby,
                    room.map(|r| r.id.clone()).unwrap_or_default(),
                    now_ms(),
                    ticket.deadline_ms,
                );
            }
            sam_cmd::SamEffect::CancelTurn => {}
        }
    }
    failed_dm
}

pub async fn sam(ctx: &CmdCtx<'_>) -> CmdReply {
    // Game đã lên web (§2): nước đi bằng tin nhắn thường im lặng;
    // mọi lệnh trong nhóm → entry card + tin link riêng (§2c).
    // Riêng "on"/"off" ở lại chat (quyết định coordinator) để chạy
    // engine như cũ — Sâm không có toggle thật (không cờ ThreadData).
    if ctx.plain_game_move {
        return CmdReply::None;
    }
    if ctx.is_group && !game_stays_in_chat("sam", &ctx.args) {
        return game_entry_reply(ctx, "sam").await;
    }
    // Đợt 3: migrate ví JS cũ 1 lần/process + khôi phục bàn đã lưu bền
    // (lệnh đầu tiên sau restart) trước khi xử lý lệnh này.
    ensure_wallet_migrated_once();
    restore_game_room(ctx, GameFlag::Sam).await;
    let args: Vec<String> = ctx.args.clone();
    let raw = args.join(" ");
    let is_command = args.is_empty()
        || args
            .first()
            .map(|a| a.to_lowercase())
            .is_some_and(|a| SAM_COMMAND_ACTIONS.contains(&a.as_str()));
    let out = {
        // Thứ tự khóa cố định: handler → wallet → games (tránh deadlock).
        // Khóa tự phục hồi khi poisoned (lỗi 2) — xem `lock_recover`.
        let mut handler = lock_recover(sam_cmd::sam_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let via_incoming =
            !is_command && handler.is_sam_message(&g, ctx.thread_id, ctx.uid_from, &raw);
        if via_incoming {
            handler.handle_incoming(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                sam_cmd::SamIncoming {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.sender_display_name().to_string(),
                    text: raw,
                    is_group: ctx.is_group,
                    now_ms: now_ms(),
                },
            )
        } else {
            handler.handle_command(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                sam_cmd::SamInput {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.sender_display_name().to_string(),
                    args,
                    prefix: ctx.config.prefix.clone(),
                    is_group: ctx.is_group,
                    now_ms: now_ms(),
                },
            )
        }
    };
    // Snapshot bàn TRƯỚC khi áp effect (RemoveRoom xóa bàn khỏi store;
    // vẫn cần bàn để render card bàn cuối + bài riêng cập nhật).
    let room = lock_recover(games()).sam.get(ctx.thread_id);
    // Áp dụng effect SAU khi đã thả khóa games (gửi DM là I/O, không được
    // giữ std Mutex qua await — future sẽ thành !Send).
    let failed_dm = sam_apply_effects(ctx, &out.effects, room.as_ref()).await;
    let mut msg = out.joined_text();
    if !failed_dm.is_empty() {
        if !msg.is_empty() {
            msg.push('\n');
        }
        msg.push_str(&format!(
            "⚠️ Không gửi được bài riêng cho {}.",
            failed_dm.join(", ")
        ));
    }
    // Lưu bền bàn sau mỗi lệnh (port JS `persistRoom`): bàn đã kết thúc/
    // hủy thì xóa key. Chỉ báo khi lệnh vừa đổi ví/bàn mà lưu không được.
    if !persist_game_room(ctx, GameFlag::Sam).await
        && (out.show_table || msg.contains("KẾT QUẢ"))
    {
        if !msg.is_empty() {
            msg.push('\n');
        }
        msg.push_str("⚠️ Database chưa xác nhận trạng thái bàn. Bot chưa chạm vào ví; dữ liệu được giữ để thử lại.");
    }
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    msg = with_pending_notices(ctx.thread_id, msg);
    if msg.is_empty() {
        return CmdReply::None;
    }
    // Cập nhật bàn → card bàn Canvas kèm caption (JS `sendGroupRoom`
    // gửi card "sam" view "table" mọi cập nhật bàn); render lỗi thì
    // rớt về text như cũ.
    if out.show_table {
        if let Some(r) = &room {
            let spec = sam_cmd::sam_canvas_spec(r, "table", "");
            let caption = msg.clone();
            if let Ok(Some(path)) = tokio::task::spawn_blocking(move || {
                render_spec_to_temp(&spec, "sam-table")
            })
            .await
            {
                return CmdReply::Attachment {
                    text: caption,
                    file: path,
                };
            }
        }
    }
    text(msg)
}

// ── Tiến Lên Miền Nam ───────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/tlmn` là
// `games::tlmn_cmd::TlmnHandler` (port từ plugins/commands/tlmn.js).
// Hàm `tlmn` dưới đây chỉ là adapter mỏng, đúng mẫu `sam`: dựng
// `TlmnInput`/`TlmnIncoming` từ `CmdCtx`, gọi handler trên store toàn cục
// + ví trong bộ nhớ (`MemTlmnWallet`), chuyển `TlmnOutput` về
// `CmdReply::Text` và áp dụng các effect còn lại.
//
// Định tuyến như `noitu`/`sam` (action lệnh đã biết → `handle_command`;
// còn lại, nếu `is_tlmn_message` → `handle_incoming`; còn lại → `handle_command`).
// Tin nhắn thường 2 từ ("goi y", "danh nhanh", "ra nhanh", "tu dong") đi
// qua `is_tlmn_message` vì args[0] của chúng không phải action lệnh.
//
// CHƯA nối ở đường adapter này:
// - Cờ `tlmn_enabled` ĐÃ nối: `/tlmn on|off` delegate cho handler
//   (kiểm tra admin bot, off xóa bàn đang chơi) và adapter lưu cờ thật
//   vào `ThreadData` qua effect `SetGameEnabled` (xem `tlmn` +
//   `save_game_flag`); lần gọi sau đọc lại cờ từ store.
// - Hẹn giờ thật: effect ScheduleTurn spawn timer nền trong fun.rs
//   (`spawn_tlmn_turn_timer`); deadline đã nằm trong room (engine đã
//   ghi khi chia/đánh bài). Effect ScheduleCountdown hẹn đếm ngược
//   10s (`spawn_tlmn_countdown_timer` → chia bài khi hết giờ) và
//   ScheduleLobby hẹn hủy sảnh chờ 60 giây (`spawn_tlmn_lobby_timer`).
// - Ví xu Users thật: pay/nap/bxh/cược tính sổ vào ví `MemTlmnWallet`
//   (đã bền qua restart nhờ file JSON, chưa trừ/cộng ví Users Supabase).
// - Tên hiển thị người chơi lấy từ `ctx.sender_display_name()`
//   (router điền dName; chưa điền thì fallback UID).

/// Action lệnh mà `TlmnHandler::handle_command` xử lý (xem các nhánh của nó).
const TLMN_COMMAND_ACTIONS: &[&str] = &[
    "help", "ai", "vsai", "bot", "go", "join", "start", "leave", "stop", "cuoc", "bet",
    "mode", "on", "off", "info", "status", "bxh", "rank", "pay", "nap", "goiy", "hint",
    "suggest", "auto", "pass", "bo",
];

/// Áp dụng effect của `TlmnOutput` (đường adapter). Trả danh sách uid mà
/// gửi bài riêng thất bại để adapter báo vào tin nhóm (xem `tlmn`).
/// - SendPrivate: gửi qua DM; lỗi thì ghi lại, không làm hỏng lệnh.
/// - RemoveRoom: xóa bàn khỏi store (ván đã kết thúc/quyết toán).
/// - ScheduleTurn: hẹn giờ thật (timer nền gọi `handle_turn_timeout`
///   khi tới deadline; deadline đã nằm trong room).
/// - CancelTurn: không có timer thật ở đường này.
/// - SetGameEnabled: adapter đã lưu cờ vào ThreadData ở đường lệnh
///   (`tlmn`, qua `save_game_flag`) trước khi gọi hàm này; timer hết
///   giờ không phát effect này nên cứ bỏ qua.
async fn tlmn_apply_effects(
    ctx: &CmdCtx<'_>,
    effects: &[tlmn_cmd::TlmnEffect],
    room: Option<&games::tlmn::TlmnRoom>,
) -> Vec<String> {
    let mut failed_dm = Vec::new();
    for effect in effects {
        match effect {
            tlmn_cmd::TlmnEffect::SendPrivate { uid, text } => {
                // Biến thể "BÀI HOÀNG GIA CỦA ADMIN" (JS `isAdmin(item.uid)`):
                // text caption đổi dòng đầu, card render với `isAdmin`.
                let is_admin = ctx.config.admin_bot.iter().any(|u| u == uid);
                let display = tlmn_royal_hand_dm(text, is_admin);
                let spec = room.and_then(|r| {
                    is_hand_dm_text(text)
                        .then(|| tlmn_cmd::tlmn_canvas_spec(r, "hand", uid, is_admin))
                });
                if !send_private_hand_card(ctx, uid, &display, spec).await {
                    failed_dm.push(uid.clone());
                }
            }
            tlmn_cmd::TlmnEffect::RemoveRoom => {
                lock_recover(games()).tlmn.remove(ctx.thread_id);
            }
            tlmn_cmd::TlmnEffect::ScheduleTurn { deadline_ms, uid } => {
                spawn_tlmn_turn_timer(ctx.thread_id.to_string(), *deadline_ms, uid.clone());
            }
            tlmn_cmd::TlmnEffect::ScheduleCountdown { deadline_ms } => {
                spawn_tlmn_countdown_timer(ctx.thread_id.to_string(), *deadline_ms);
                // Reaction đồng hồ đếm ngược start (user chốt 2026-11-27
                // ~18:59): tick 1s như JS, hết 10s timer thu hồi tin start.
                spawn_clock_ticker(
                    ctx.thread_id.to_string(),
                    ClockGame::Tlmn,
                    ClockKind::Start,
                    room.map(|r| r.id.clone()).unwrap_or_default(),
                    now_ms(),
                    *deadline_ms,
                );
            }
            tlmn_cmd::TlmnEffect::ScheduleLobby(ticket) => {
                spawn_tlmn_lobby_timer(ctx.thread_id.to_string(), *ticket);
                // Reaction đồng hồ sảnh chờ: tick 10s đúng spec user,
                // hết 60s timer thu hồi card bàn.
                spawn_clock_ticker(
                    ctx.thread_id.to_string(),
                    ClockGame::Tlmn,
                    ClockKind::Lobby,
                    room.map(|r| r.id.clone()).unwrap_or_default(),
                    now_ms(),
                    ticket.deadline_ms,
                );
            }
            tlmn_cmd::TlmnEffect::CancelTurn => {}
            // SetGameEnabled: adapter đã lưu cờ vào ThreadData ở đường
            // lệnh (`tlmn`, qua `save_game_flag`) trước khi gọi hàm này;
            // timer hết giờ không phát effect này nên cứ bỏ qua.
            tlmn_cmd::TlmnEffect::SetGameEnabled(_) => {}
        }
    }
    failed_dm
}

pub async fn tlmn(ctx: &CmdCtx<'_>) -> CmdReply {
    // Game đã lên web (§2): nước đi bằng tin nhắn thường im lặng;
    // lệnh gameplay trong nhóm → entry card + tin link riêng (§2c).
    // on/off/chuyển xu/bxh ở lại chat.
    if ctx.plain_game_move {
        return CmdReply::None;
    }
    // Game đang tắt trong nhóm → KHÔNG đưa link web, để engine trả câu
    // "đã tắt" trong chat như cũ (test tlmn_on_off_... bắt hành vi này).
    let enabled = game_flag_enabled(ctx, GameFlag::Tlmn).await;
    if ctx.is_group && !game_stays_in_chat("tlmn", &ctx.args) && enabled {
        return game_entry_reply(ctx, "tlmn").await;
    }
    // Đợt 3: migrate ví JS cũ 1 lần/process + khôi phục bàn đã lưu bền
    // (lệnh đầu tiên sau restart) trước khi xử lý lệnh này.
    ensure_wallet_migrated_once();
    restore_game_room(ctx, GameFlag::Tlmn).await;
    let args: Vec<String> = ctx.args.clone();
    // Làm mới danh sách admin cho timer nền (DM bài timeout cho admin
    // phải dùng biến thể hoàng gia — xem `register_game_admins`).
    register_game_admins(ctx.config.admin_bot.clone());
    // on/off: delegate thẳng cho handler — nó kiểm tra admin bot, off
    // xóa bàn đang chơi và trả đúng câu báo JS ("🟢 Đã bật..." /
    // "🔴 Đã tắt..."); adapter chỉ lưu cờ thật vào ThreadData qua
    // effect SetGameEnabled (xem dưới).
    let raw = args.join(" ");
    let is_command = args.is_empty()
        || args
            .first()
            .map(|a| a.to_lowercase())
            .is_some_and(|a| TLMN_COMMAND_ACTIONS.contains(&a.as_str()));
    let mentions: Vec<(String, String)> = ctx
        .mentions
        .iter()
        .map(|m| (m.uid.clone(), m.name.clone()))
        .collect();
    let out = {
        // Thứ tự khóa cố định: handler → wallet → games (tránh deadlock).
        // Khóa tự phục hồi khi poisoned (lỗi 2) — xem `lock_recover`.
        let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        // Đối soát các chuyển khoản `pay` còn pending (port JS
        // `reconcilePendingTransfers`): rẻ khi pending rỗng, có pending
        // thì hoàn tất + log.
        let recovered = reconcile_pending_transfers(&mut *wallet, &mut *ledger);
        if !recovered.is_empty() {
            eprintln!("[game] tlmn reconcile_pending_transfers: {recovered:?}");
        }
        let mut g = lock_recover(games());
        let via_incoming = !is_command
            && handler.is_tlmn_message(&g, ctx.thread_id, ctx.uid_from, &raw, true);
        if via_incoming {
            handler.handle_incoming(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                tlmn_cmd::TlmnIncoming {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.sender_display_name().to_string(),
                    text: raw,
                    is_admin: is_admin(ctx),
                    is_group: ctx.is_group,
                    game_enabled: enabled,
                    now_ms: now_ms(),
                },
            )
        } else {
            handler.handle_command(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                tlmn_cmd::TlmnInput {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.sender_display_name().to_string(),
                    args,
                    prefix: ctx.config.prefix.clone(),
                    is_admin: is_admin(ctx),
                    is_group: ctx.is_group,
                    game_enabled: enabled,
                    mentions,
                    msg_id: ctx.msg_id.clone().unwrap_or_default(),
                    now_ms: now_ms(),
                },
            )
        }
    };
    // Lưu cờ bật/tắt thật (effect chỉ xuất hiện ở nhánh on/off).
    let mut persist_failed = false;
    if let Some(flag) = out.effects.iter().find_map(|e| match e {
        tlmn_cmd::TlmnEffect::SetGameEnabled(v) => Some(*v),
        _ => None,
    }) {
        persist_failed = !save_game_flag(ctx, GameFlag::Tlmn, flag).await;
    }
    // Snapshot bàn TRƯỚC khi áp effect (như `sam`).
    let room = lock_recover(games()).tlmn.get(ctx.thread_id);
    // Áp dụng effect SAU khi đã thả khóa games (gửi DM là I/O, không được
    // giữ std Mutex qua await — future sẽ thành !Send).
    let failed_dm = tlmn_apply_effects(ctx, &out.effects, room.as_ref()).await;
    // Lưu bền bàn sau mỗi lệnh (port JS `persistRoom`): bàn đã kết thúc/
    // hủy thì xóa key. Chỉ báo khi lệnh vừa đổi ví/bàn mà lưu không được.
    let persist_ok = persist_game_room(ctx, GameFlag::Tlmn).await;
    let mut msg = out.joined_text();
    if !persist_ok && (out.show_table || msg.contains("KẾT QUẢ")) {
        if !msg.is_empty() {
            msg.push('\n');
        }
        msg.push_str("⚠️ Database chưa xác nhận trạng thái bàn. Bot chưa chạm vào ví; dữ liệu được giữ để thử lại.");
    }
    if persist_failed {
        if !msg.is_empty() {
            msg.push('\n');
        }
        msg.push_str(
            "⚠️ Đã bật/tắt Tiến Lên nhưng chưa lưu được cài đặt vào nhóm, thử lại sau.",
        );
    }
    if !failed_dm.is_empty() {
        if !msg.is_empty() {
            msg.push('\n');
        }
        msg.push_str(&format!(
            "⚠️ Không gửi được bài riêng cho {}.",
            failed_dm.join(", ")
        ));
    }
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    msg = with_pending_notices(ctx.thread_id, msg);
    if msg.is_empty() {
        return CmdReply::None;
    }
    // Cập nhật bàn → card bàn Canvas kèm caption + tag người đến lượt
    // (JS `sendGroupRoom` + `buildTurnMentionCaption`); render lỗi thì
    // rớt về text như cũ.
    if out.show_table {
        if let Some(r) = &room {
            let spec = tlmn_cmd::tlmn_canvas_spec(r, "table", "", false);
            let (caption, mentions) =
                if r.status == games::tlmn::RoomStatus::Playing {
                    match r.players.iter().find(|pl| pl.uid == r.turn_uid) {
                        Some(pl) if !pl.ai && !games::tlmn::is_ai_uid(&pl.uid) => {
                            tlmn_turn_mention(&msg, &pl.uid, &pl.name)
                        }
                        _ => (msg.clone(), Vec::new()),
                    }
                } else {
                    (msg.clone(), Vec::new())
                };
            if let Ok(Some(path)) = tokio::task::spawn_blocking(move || {
                render_spec_to_temp(&spec, "tlmn-table")
            })
            .await
            {
                if mentions.is_empty() {
                    return CmdReply::Attachment {
                        text: caption,
                        file: path,
                    };
                }
                return CmdReply::AttachmentWithMentions {
                    text: caption,
                    file: path,
                    mentions,
                };
            }
        }
    }
    text(msg)
}

// ── Tu Tiên — Phi Thăng Tiên Giới (`/tt`), GĐ1 ─────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/tt` là `games::tutien_cmd`
// (model theo nhóm, on/off, hoso/linhcan/daohieu/diemdanh, gõ ngắn;
// GĐ2: va/van/tinhtoa/dk; GĐ3: luyen/an/duc/ch/pet/pb/thap/sanboss/tm).
// Hàm `tutien` dưới đây chỉ là adapter mỏng, đúng mẫu `caro`:
// dựng `TuTienInput` từ `CmdCtx`, gọi `TuTienStore::handle` trên store
// toàn cục (ghi file `data/tutien.json` khi state đổi), chuyển
// `TuTienReply::Card` về `CmdReply::Attachment` (JPEG qua
// `render_spec_to_temp`, caption để listen/router gắn tag + JOHNTRAN),
// `TuTienReply::None` về `CmdReply::None` (im lặng khi game TẮT).
//
// Quyền bật/tắt (`can_toggle`): admin bot role 2 HOẶC QTV nhóm —
// QTV xác minh qua `get_group_info` + `is_group_admin_from_info`
// (cùng mẫu /mybank đổi mẫu nền ở router); chỉ gọi API khi args là
// on/off để lệnh thường không tốn 1 lượt API (đường <1s).

/// QTV nhóm? false khi chưa login / gọi API lỗi (fail-closed).
async fn is_group_admin(ctx: &CmdCtx<'_>) -> bool {
    let Some(bot) = ctx.bot else {
        return false;
    };
    let Ok(info) = bot.get_group_info(vec![ctx.thread_id.to_string()]).await else {
        return false;
    };
    crate::eventcmds::is_group_admin_from_info(&info, ctx.thread_id, ctx.uid_from)
}

/// Lệnh `/tt ...` nào cần xác minh quyền bật/tắt (admin bot role 2
/// hoặc QTV nhóm): on/off, reset, boss on/off, tm auto on/off.
/// Chỉ bật/tắt mới cần quyền — xem trạng thái (`/tt boss`, `/tt tm
/// auto` trần) không tốn 1 lượt API `get_group_info` (đường <1s).
pub fn needs_toggle_check(args: &[String]) -> bool {
    let first = args.first().map(|s| s.to_lowercase());
    let second = args.get(1).map(|s| s.to_lowercase());
    let third = args.get(2).map(|s| s.to_lowercase());
    match first.as_deref() {
        Some("on") | Some("off") | Some("reset") => true,
        Some("boss") => matches!(second.as_deref(), Some("on") | Some("off")),
        Some("tm") => {
            second.as_deref() == Some("auto")
                && matches!(third.as_deref(), Some("on") | Some("off"))
        }
        _ => false,
    }
}

pub async fn tutien(ctx: &CmdCtx<'_>) -> CmdReply {
    // Game đã lên web (§2): gõ ngắn bằng tin nhắn thường im lặng;
    // mọi subcommand gameplay trong nhóm → entry card + tin link
    // riêng (§2c). on/off/reset/boss/tm auto ở lại chat.
    if ctx.plain_game_move {
        return CmdReply::None;
    }
    if ctx.is_group && !needs_toggle_check(&ctx.args) {
        return game_entry_reply(ctx, "tt").await;
    }
    let args: Vec<String> = ctx.args.clone();
    // Chỉ xác minh quyền khi on/off/reset/boss on|off/tm auto (xem ghi
    // chú trên) — GĐ5 thêm reset + 2 cờ auto vào cùng mẫu.
    let can_toggle = if needs_toggle_check(&args) {
        is_admin(ctx) || is_group_admin(ctx).await
    } else {
        false
    };
    let input = tutien_cmd::TuTienInput {
        thread_id: ctx.thread_id,
        uid: ctx.uid_from,
        name: ctx.sender_display_name(),
        args,
        can_toggle,
        now_ms: now_ms(),
    };
    let out = {
        let mut store = lock_recover(tutien_cmd::tutien_store());
        store.handle(input)
    };
    let spec = match out.reply {
        tutien_cmd::TuTienReply::None => return CmdReply::None,
        tutien_cmd::TuTienReply::Card(spec) => spec,
    };
    // /style: nhóm chọn mẫu 7 "Aurora Flat" → nhét "flat": true vào spec;
    // renderer tutien chỉ đọc cờ này ở kind "hoso" (render_hoso_styled),
    // các kind khác bỏ qua field lạ nên không đổi hành vi.
    let spec = crate::stylecmd::with_flat_for_group(spec, ctx.thread_id);
    // Câu kèm thẻ: spec["caption"] (số thật theo từng lệnh) — tag +
    // JOHNTRAN do listen.rs gắn thêm, adapter chỉ trả nội dung.
    let caption = spec
        .get("caption")
        .and_then(|v| v.as_str())
        .map(|c| c.to_string())
        .unwrap_or_else(|| {
            let title = spec.get("title").and_then(|v| v.as_str()).unwrap_or("PHI THĂNG TIÊN GIỚI");
            let subtitle = spec.get("subtitle").and_then(|v| v.as_str()).unwrap_or("");
            if subtitle.is_empty() {
                title.to_string()
            } else {
                format!("{title} — {subtitle}")
            }
        });
    // Render trên blocking pool (JPEG nhẹ, upload Zalo <1s như các thẻ khác).
    // Clone spec cho closure: bản gốc còn dùng cho fallback text bên dưới.
    let spec_for_render = spec.clone();
    if let Ok(Some(path)) =
        tokio::task::spawn_blocking(move || render_spec_to_temp(&spec_for_render, "tutien")).await
    {
        // Độ kiếp thành công: gửi kèm GIF sét đánh qua đường GIF riêng
        // (task nền trong fire_tutien_gif — không chặn thẻ chính).
        if spec.get("gif").and_then(|v| v.as_str()) == Some("do-kiep") {
            fire_tutien_gif(ctx.thread_id, ctx.is_group);
        }
        return CmdReply::Attachment { text: caption, file: path };
    }
    // Render lỗi: text fallback từ spec (chỉ khi render hỏng — như caro).
    let mut fallback = caption;
    if let Some(rows) = spec.get("rows").and_then(|v| v.as_array()) {
        for r in rows {
            let label = r.get("label").and_then(|x| x.as_str()).unwrap_or("");
            let value = r.get("value").and_then(|x| x.as_str()).unwrap_or("");
            if !label.is_empty() {
                fallback.push_str(&format!("\n• {label}: {value}"));
            }
        }
    }
    if let Some(lines) = spec.get("lines").and_then(|v| v.as_array()) {
        for l in lines {
            if let Some(t) = l.as_str() {
                fallback.push_str(&format!("\n{t}"));
            }
        }
    }
    text(with_pending_notices(ctx.thread_id, fallback))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CmdCtx cho test adapter — store JSON tạm (không chạm đĩa khi khởi tạo),
    /// bot None (gửi DM luôn thất bại → adapter phải báo lỗi gửi riêng).
    fn ctx_for_test(
        thread_id: &'static str,
        uid: &'static str,
        args: Vec<String>,
        admin: bool,
    ) -> CmdCtx<'static> {
        // Store riêng theo process: persist/restore đợt 3 lưu bàn vào
        // ThreadData — file dùng chung giữa các lần chạy sẽ làm bàn cũ
        // (đang chơi dở) được restore lại ở lần chạy sau.
        let store_path: &'static str = Box::leak(
            format!("/tmp/fun-test-store-{}.json", std::process::id()).into_boxed_str(),
        );
        ctx_for_test_full(thread_id, uid, args, admin, store_path, "")
    }

    /// Nạp xu ví toàn cục cho test start (giữ 100×cược TLMN = 500k/người,
    /// 250×cược Sâm = 75k/người; ví mặc định 100k không đủ cho TLMN).
    fn fund_test_wallet(uids: &[&str]) {
        use games::tlmn_cmd::TlmnWallet;
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        for uid in uids {
            let mut d = wallet.load(uid);
            d.coins = 10_000_000;
            wallet.save(uid, &d);
        }
    }

    /// ctx_for_test với tên người gửi + file store riêng: test on/off
    /// ghi cờ vào store nên mỗi test dùng 1 file riêng để không ghi đè
    /// lẫn nhau khi chạy song song (JsonStore cache theo instance).
    fn ctx_for_test_full(
        thread_id: &'static str,
        uid: &'static str,
        args: Vec<String>,
        admin: bool,
        store_path: &'static str,
        sender_name: &'static str,
    ) -> CmdCtx<'static> {
        let mut config = config::Config::default();
        if admin {
            config.admin_bot = vec![uid.to_string()];
        }
        let config = Box::leak(Box::new(config));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json(store_path),
        }));
        CmdCtx {
            thread_id,
            is_group: true,
            uid_from: uid,
            sender_name: sender_name.to_string(),
            args,
            config,
            thread_store,
            bot: None,
            started_at: std::time::Instant::now(),
            mentions: vec![],
            quoted: None,
            quoted_uid: None,
            msg_id: None,
                cli_msg_id: None,
            plain_game_move: false,
        }
    }

    fn reply_text(reply: CmdReply) -> String {
        match reply {
            CmdReply::Text(t) => t,
            CmdReply::None => panic!("mong đợi Text, nhận None"),
            CmdReply::Attachment { .. } => panic!("mong đợi Text, nhận Attachment"),
            CmdReply::AttachmentWithMentions { .. } => {
                panic!("mong đợi Text, nhận AttachmentWithMentions")
            }
            CmdReply::AttachmentRecall { .. } => {
                panic!("mong đợi Text, nhận AttachmentRecall")
            }
            CmdReply::AttachmentWithFollowupText { .. } => {
                panic!("mong đợi Text, nhận AttachmentWithFollowupText")
            }
            CmdReply::Voice { .. } => panic!("mong đợi Text, nhận Voice"),
        }
    }

    /// Lấy caption từ text hoặc card; dùng cho game đã render Canvas.
    fn reply_caption(reply: CmdReply) -> String {
        match reply {
            CmdReply::Text(text)
            | CmdReply::Attachment { text, .. }
            | CmdReply::AttachmentWithMentions { text, .. }
            | CmdReply::AttachmentRecall { text, .. }
            | CmdReply::AttachmentWithFollowupText { text, .. }
            | CmdReply::Voice { text, .. } => text,
            CmdReply::None => panic!("mong đợi reply có caption, nhận None"),
        }
    }

    /// Tên loại reply để ghi vào panic (CmdReply không derive Debug).
    fn cmd_reply_kind(reply: &CmdReply) -> &'static str {
        match reply {
            CmdReply::Text(_) => "Text",
            CmdReply::Attachment { .. } => "Attachment",
            CmdReply::AttachmentWithMentions { .. } => "AttachmentWithMentions",
            CmdReply::AttachmentRecall { .. } => "AttachmentRecall",
            CmdReply::AttachmentWithFollowupText { .. } => "AttachmentWithFollowupText",
            CmdReply::Voice { .. } => "Voice",
            CmdReply::None => "None",
        }
    }

    /// Lấy (caption, file) từ reply card; panic khi không phải Attachment.
    fn reply_attachment(reply: CmdReply) -> (String, std::path::PathBuf) {
        match reply {
            CmdReply::Attachment { text, file } => (text, file),
            CmdReply::AttachmentWithMentions { text, file, .. } => (text, file),
            CmdReply::AttachmentRecall { text, file, .. } => (text, file),
            // Card entry game (§2c) cũng là card (caption + file).
            CmdReply::AttachmentWithFollowupText { text, file, .. } => (text, file),
            CmdReply::Text(t) => panic!("mong đợi Attachment, nhận Text: {t}"),
            CmdReply::None => panic!("mong đợi Attachment, nhận None"),
            CmdReply::Voice { .. } => panic!("mong đợi Attachment, nhận Voice"),
        }
    }


    /// ctx DM (is_group=false) cho test game: gameplay trong DM vẫn chạy
    /// engine chat cũ (chỉ nhóm mới đi entry web) — test mở bàn/timer
    /// dùng DM để tạo bàn thật rồi kiểm tra logic engine/timer.
    fn ctx_for_test_dm(
        thread_id: &'static str,
        uid: &'static str,
        args: Vec<String>,
        admin: bool,
    ) -> CmdCtx<'static> {
        let mut ctx = ctx_for_test(thread_id, uid, args, admin);
        ctx.is_group = false;
        ctx
    }

    /// Như `ctx_for_test_full` nhưng DM (có tên người gửi + store riêng).
    fn ctx_for_test_full_dm(
        thread_id: &'static str,
        uid: &'static str,
        args: Vec<String>,
        admin: bool,
        store_path: &'static str,
        sender_name: &'static str,
    ) -> CmdCtx<'static> {
        let mut ctx =
            ctx_for_test_full(thread_id, uid, args, admin, store_path, sender_name);
        ctx.is_group = false;
        ctx
    }

    /// Entry card web: trả (caption, file, followup-link). Panic khi không
    /// phải entry (gameplay trong nhóm phải đi web, không chơi chat).
    fn reply_entry(reply: CmdReply) -> (String, std::path::PathBuf, String) {
        match reply {
            CmdReply::AttachmentWithFollowupText { text, file, followup } => {
                (text, file, followup)
            }
            other => panic!("mong đợi entry card web, nhận {}", cmd_reply_kind(&other)),
        }
    }

    /// Chạy lệnh TLMN qua engine trực tiếp (như API web làm): trả text
    /// output. Dùng cho test vòng đời/timer — adapter chat trong nhóm giờ
    /// trả entry web, engine lại từ chối DM ("chỉ mở trong nhóm") nên
    /// không tạo bàn qua lệnh chat được nữa.
    fn tlmn_engine(thread: &str, uid: &str, args: &[&str]) -> String {
        let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out = handler.handle_command(
            &mut g,
            &mut *wallet,
            &mut *ledger,
            tlmn_cmd::TlmnInput {
                thread_id: thread.to_string(),
                uid: uid.to_string(),
                name: uid.to_string(),
                args: args.iter().map(|a| a.to_string()).collect(),
                prefix: "/".to_string(),
                is_admin: false,
                is_group: true,
                game_enabled: true,
                mentions: Vec::new(),
                msg_id: String::new(),
                now_ms: now_ms(),
            },
        );
        out.joined_text()
    }

    /// Như `tlmn_engine` cho Sâm.
    fn sam_engine(thread: &str, uid: &str, args: &[&str]) -> String {
        let mut handler = lock_recover(sam_cmd::sam_handler());
        let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
        let mut ledger = lock_recover(pay_ledger());
        let mut g = lock_recover(games());
        let out = handler.handle_command(
            &mut g,
            &mut *wallet,
            &mut *ledger,
            sam_cmd::SamInput {
                thread_id: thread.to_string(),
                uid: uid.to_string(),
                name: uid.to_string(),
                args: args.iter().map(|a| a.to_string()).collect(),
                prefix: "/".to_string(),
                is_group: true,
                now_ms: now_ms(),
            },
        );
        out.joined_text()
    }

    /// Đẩy hạn sảnh chờ ra xa (1 giờ) để timer lobby thật (60s TLMN /
    /// 5 phút Sâm) không nổ giữa chừng khi máy tải nặng render card
    /// chậm: timer thật tỉnh dậy thấy deadline lệch vé → stale → im.
    /// Gọi ngay sau `go` đầu tiên, trước các render card chậm sau đó.
    fn defuse_lobby_timer(thread: &str) {
        let mut g = lock_recover(games());
        let far = now_ms() + 3_600_000;
        let _ = g.sam.set_lobby_deadline(thread, far);
        let _ = g.tlmn.set_lobby_deadline(thread, far);
    }

    /// Chờ tối đa `timeout_ms` để thông báo chứa `needle` xuất hiện
    /// trong hàng đợi test (máy tải nặng, thread timer có thể bị đói
    /// CPU nên sleep cố định 2s không đủ — như test timer TLMN từng
    /// fail chỉ vì thread timer chưa kịp chạy). Gom mọi thông báo đã
    /// xếp trong lúc chờ (vì `take_notices` rút cạn hàng đợi).
    fn wait_notices_containing(thread: &str, needle: &str, timeout_ms: u64) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        let step = std::time::Duration::from_millis(200);
        let mut waited = 0;
        while waited <= timeout_ms {
            all.extend(take_notices(thread));
            if all.iter().any(|n| n.contains(needle)) {
                return all;
            }
            std::thread::sleep(step);
            waited += 200;
        }
        all.extend(take_notices(thread));
        all
    }

    // ── Điểm vào web (DESIGN §2/§2c, port từ tt-a) ──

    #[tokio::test]
    async fn game_entry_card_khong_link_followup_co_link() {
        // Cả 5 game: dispatcher trả 1 card (caption KHÔNG có URL) +
        // 1 tin link riêng (followup có URL /game/<name>?t=<32 base64url>).
        // Caption entry dùng nhãn Title Case (game_label), không phải
        // tiêu đề HOA trên ảnh card — xem `game_entry::entry_caption`.
        for (game, name, title) in [
            ("caro", "caro", "Caro"),
            ("noitu", "noitu", "Nối Từ"),
            ("sam", "sam", "Sâm Lốc"),
            ("tlmn", "tlmn", "Tiến Lên Miền Nam"),
            ("tt", "tutien", "Tu Tiên"),
        ] {
            let thread = format!("t-entry-{name}");
            let thread: &'static str = Box::leak(thread.into_boxed_str());
            // Tu Tiên mặc định TẮT với thread mới (guard trong entry):
            // bật trước để entry không bị chặn.
            if game == "tt" {
                let ctx_on = ctx_for_test(thread, "u1", vec!["on".to_string()], true);
                let _ = tutien(&ctx_on).await;
            }
            let ctx = ctx_for_test(thread, "u1", vec![], false);
            let (caption, file, followup) = match game {
                "caro" => reply_entry(caro(&ctx).await),
                "noitu" => reply_entry(noitu(&ctx).await),
                "sam" => reply_entry(sam(&ctx).await),
                "tlmn" => reply_entry(tlmn(&ctx).await),
                _ => reply_entry(tutien(&ctx).await),
            };
            assert!(caption.contains(title), "{game}: caption phải có tên game {title}: {caption}");
            assert!(!caption.contains("http"), "{game}: caption entry không được chứa URL: {caption}");
            assert!(file.is_file(), "{game}: file card phải tồn tại");
            let _ = std::fs::remove_file(&file);
            assert!(
                followup.contains(&format!("/game/{game}?t=")),
                "{game}: followup phải có link game: {followup}"
            );
            let token = followup.rsplit("?t=").next().unwrap_or("");
            assert_eq!(token.len(), 32, "{game}: token phải 32 ký tự base64url: {token}");
            assert!(token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
            // Tin link đúng mẫu §2c: tag + JOHNTRAN + 1 dòng + URL trần.
            assert!(followup.starts_with("@u1\nJOHNTRAN\n"), "{game}: followup phải tag + JOHNTRAN đầu tin: {followup}");
        }
    }

    #[tokio::test]
    async fn tutien_on_off_reset_giu_trong_chat() {
        // /tt on/off/reset (điều khiển admin) vẫn chạy trong chat,
        // không trả entry card.
        let thread = "t-tt-onoff-web";
        let store_path: &'static str =
            Box::leak(format!("/tmp/fun-tt-onoff-store-{}.json", std::process::id()).into_boxed_str());
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let t = reply_caption(tutien(&ctx).await);
        assert!(t.contains("BẬT") || t.contains("ĐANG BẬT"), "{t}");
        let ctx = ctx_for_test_full(thread, "u1", vec!["off".to_string()], true, store_path, "");
        let t = reply_caption(tutien(&ctx).await);
        assert!(t.contains("TẮT") || t.contains("ĐÃ TẮT"), "{t}");
        // Không có quyền thì báo không có quyền (không trả entry card).
        let ctx = ctx_for_test_full(thread, "u2", vec!["on".to_string()], false, store_path, "");
        let t = reply_caption(tutien(&ctx).await);
        assert!(t.contains("KHÔNG CÓ QUYỀN"), "{t}");
        // Bật lại để thread test sạch.
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let _ = reply_caption(tutien(&ctx).await);
    }

    // ── Caro ──

    #[tokio::test]
    async fn caro_on_off_luu_co_that_va_chan_game_khi_tat() {
        let thread = "t-110-caro-onoff";
        let store_path: &'static str =
            Box::leak(format!("/tmp/fun-110-caro-store-{}.json", std::process::id()).into_boxed_str());
        // Bật: câu báo JS + cờ lưu thật.
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let t = reply_text(caro(&ctx).await);
        assert!(t.contains("✅ Đã bật Game Caro"), "{t}");
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert_eq!(data.caro_enabled, Some(true));
        // Tắt: câu báo JS + cờ lưu thật + mở ván mới bị chặn.
        let ctx = ctx_for_test_full(thread, "u1", vec!["off".to_string()], true, store_path, "");
        let t = reply_text(caro(&ctx).await);
        assert!(t.contains("🚫 Đã tắt Game Caro"), "{t}");
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert_eq!(data.caro_enabled, Some(false));
        let ctx = ctx_for_test_full(thread, "u1", vec!["solo".to_string()], false, store_path, "");
        let t = reply_text(caro(&ctx).await);
        assert!(t.contains("Game Caro đã được Admin tắt"), "{t}");
        // Bật lại để thread test sạch cho lần chạy sau.
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let t = reply_text(caro(&ctx).await);
        assert!(t.contains("✅ Đã bật Game Caro"), "{t}");
    }

    #[tokio::test]
    async fn caro_off_huy_van_dang_chay() {
        let thread = "t-110-caro-off-huy";
        let store_path: &'static str =
            Box::leak(format!("/tmp/fun-110-caro-off-store-{}.json", std::process::id()).into_boxed_str());
        // Mở ván solo rồi tắt: phải trả lại bàn cờ "CARO ĐÃ HỦY".
        let ctx = ctx_for_test_full_dm(thread, "u1", vec!["solo".to_string()], false, store_path, "");
        let t = reply_caption(caro(&ctx).await);
        assert!(t.contains("BẮT ĐẦU CARO SOLO"), "{t}");
        let ctx = ctx_for_test_full(thread, "u1", vec!["off".to_string()], true, store_path, "");
        let t = reply_caption(caro(&ctx).await);
        assert!(t.contains("⚔️ CARO ĐÃ HỦY"), "{t}");
        assert!(t.contains("🚫 Admin đã tắt Game Caro"), "{t}");
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let _ = reply_text(caro(&ctx).await);
    }

    #[tokio::test]
    async fn caro_hien_ten_nguoi_choi_thay_uid() {
        let thread = "t-110-caro-ten";
        let store_path: &'static str =
            Box::leak(format!("/tmp/fun-110-caro-ten-store-{}.json", std::process::id()).into_boxed_str());
        // u1 (tên An) mở phòng pvp, u2 (tên Bình) join: câu báo phải
        // hiện tên Bình, không hiện UID u2.
        let ctx = ctx_for_test_full_dm(thread, "u1", vec!["pvp".to_string()], false, store_path, "An");
        let t = reply_caption(caro(&ctx).await);
        assert!(t.contains("An"), "chủ phòng phải hiện tên An: {t}");
        assert!(!t.contains("u1"), "không được hiện UID chủ phòng: {t}");
        let ctx = ctx_for_test_full_dm(thread, "u2", vec!["join".to_string()], false, store_path, "Bình");
        let t = reply_caption(caro(&ctx).await);
        assert!(t.contains("Bình"), "người join phải hiện tên Bình: {t}");
        assert!(!t.contains("u2"), "không được hiện UID người join: {t}");
    }

    // ── Nối Từ ──

    #[tokio::test]
    async fn noitu_help_khi_khong_co_args() {
        let ctx = ctx_for_test("t-nt-help", "u1", vec![], false);
        // Game đã lên web: lệnh không args trong nhóm → entry card web
        // (không còn help trong chat); caption có tên game, link ở tin riêng.
        let (t, _file, link) = reply_entry(noitu(&ctx).await);
        assert!(t.contains("Nối Từ"), "entry phải có tên game: {t}");
        assert!(!t.contains("http"), "caption entry không chứa link: {t}");
        assert!(
            link.contains("/game/noitu?t="),
            "tin riêng phải có link game: {link}"
        );
    }

    #[tokio::test]
    async fn noitu_cum_la_khong_co_van_tra_help() {
        // Không có ván → trước đây trả help; game lên web rồi nên lệnh
        // trong nhóm → entry card web.
        let ctx = ctx_for_test(
            "t-nt-no-game",
            "u1",
            vec!["hoa".to_string(), "hồng".to_string()],
            false,
        );
        let (t, _file, link) = reply_entry(noitu(&ctx).await);
        assert!(t.contains("Nối Từ"), "entry phải có tên game: {t}");
        assert!(
            link.contains("/game/noitu?t="),
            "tin riêng phải có link game: {link}"
        );
    }

    #[tokio::test]
    async fn noitu_on_off_chan_khi_khong_admin() {
        for action in ["on", "off"] {
            let ctx = ctx_for_test(
                "t-nt-onoff",
                "u1",
                vec![action.to_string()],
                false,
            );
            let t = reply_text(noitu(&ctx).await);
            assert!(
                t.contains("Chỉ Admin bot mới được bật/tắt Nối Từ"),
                "{action}: {t}"
            );
        }
    }

    #[tokio::test]
    async fn noitu_on_off_luu_co_that() {
        let thread = "t-110-nt-onoff";
        let store_path: &'static str =
            Box::leak(format!("/tmp/fun-110-nt-store-{}.json", std::process::id()).into_boxed_str());
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("✅ Đã bật Nối Từ"), "{t}");
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert_eq!(data.noitu_enabled, Some(true));
        let ctx = ctx_for_test_full(thread, "u1", vec!["off".to_string()], true, store_path, "");
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("🚫 Đã tắt Nối Từ"), "{t}");
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert_eq!(data.noitu_enabled, Some(false));
        // Tắt rồi thì mở ván mới bị chặn, bật lại thì mở được.
        let ctx = ctx_for_test_full(thread, "u1", vec!["go".to_string()], false, store_path, "");
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("Nối Từ đang tắt"), "{t}");
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let _ = reply_text(noitu(&ctx).await);
    }

    #[tokio::test]
    async fn noitu_go_roi_lose_qua_tin_nhan_thuong() {
        let thread = "t-nt-go-lose";
        let ctx = ctx_for_test_dm(thread, "u1", vec!["go".to_string()], false);
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("VÁN MỚI NỐI TỪ"), "go phải mở ván solo: {t}");
        // "lose" không phải action lệnh → đi qua handle_incoming → chịu thua.
        let ctx = ctx_for_test_dm(thread, "u1", vec!["lose".to_string()], false);
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("chủ động chịu thua"), "lose phải chịu thua solo: {t}");
    }

    // ── Ghép Chữ (/ghepchu) ──

    #[tokio::test]
    async fn ghepchu_bare_tra_huong_dan() {
        let ctx = ctx_for_test("t-gc-guide", "u1", vec![], false);
        let t = reply_text(ghepchu(&ctx).await);
        assert!(t.contains("GHÉP CHỮ"), "bare phải trả hướng dẫn: {t}");
        assert!(
            t.contains("/ghepchu choi"),
            "hướng dẫn phải chỉ cách bắt đầu: {t}"
        );
        // Không được "Lệnh không tồn tại!" (bug live 2026-12-05).
        assert!(!t.contains("không tồn tại"), "{t}");
    }

    #[tokio::test]
    async fn ghepchu_choi_mo_van_va_dap_an_thuong() {
        let thread = "t-gc-play";
        // Bắt đầu ván qua /ghepchu choi trong nhóm (không đi entry web).
        let ctx = ctx_for_test(thread, "u1", vec!["choi".to_string()], false);
        let (caption, _file) = reply_attachment(ghepchu(&ctx).await);
        assert!(caption.contains("Ghép Chữ"), "choi phải mở ván: {caption}");
        // Lấy đáp án từ session rồi gõ trực tiếp (tin nhắn thường).
        let answer = {
            let g = lock_recover(games());
            let s = g.ghepchu.get(thread).expect("phải có session gc");
            s.puzzle
                .as_ref()
                .expect("phải có câu đố")
                .answer
                .clone()
        };
        let mut ctx = ctx_for_test(
            thread,
            "u1",
            answer.split_whitespace().map(str::to_string).collect(),
            false,
        );
        ctx.plain_game_move = true;
        let reply = noitu(&ctx).await;
        assert!(
            !matches!(reply, CmdReply::None),
            "đáp án trong chat khi ván gc đang chạy không được im lặng"
        );
        let caption = reply_caption(reply);
        assert!(
            caption.contains("Chính xác") && caption.contains("+10 điểm"),
            "đáp án đúng phải được chấm +10: {caption}"
        );
    }

    // ── Sâm ──

    #[tokio::test]
    async fn sam_go_roi_start_roi_stop() {
        let thread = "t-sam-go-stop";
        // Lệnh trong nhóm → entry web (không tạo bàn trong chat nữa).
        let ctx = ctx_for_test(thread, "u1", vec!["go".to_string()], false);
        let (t, _file, link) = reply_entry(sam(&ctx).await);
        assert!(t.contains("Sâm"), "go phải trả entry Sâm: {t}");
        assert!(link.contains("/game/sam?t="), "tin riêng phải có link game: {link}");
        // Vòng đời bàn qua engine trực tiếp (như API web làm).
        let t = sam_engine(thread, "u1", &["go"]);
        assert!(t.contains("SÂM"), "go phải mở bàn Sâm: {t}");
        let t = sam_engine(thread, "u1", &["start"]);
        assert!(t.contains("Cần ít nhất 2 người chơi"), "{t}");
        let t = sam_engine(thread, "u1", &["stop"]);
        assert!(t.contains("Đã hủy bàn Sâm"), "{t}");
    }

    #[tokio::test]
    async fn sam_on_khong_phai_lenh_bat_tat() {
        // Sâm không có on/off (xem SAM_USAGE): "on" rơi về handle_command
        // → do_play không có bàn → help.
        let ctx = ctx_for_test("t-sam-on", "u1", vec!["on".to_string()], false);
        let t = reply_text(sam(&ctx).await);
        assert!(t.contains("SÂM"), "sam on phải trả help, không chặn on/off: {t}");
    }

    // ── Tiến Lên ──

    #[tokio::test]
    async fn tlmn_go_roi_start_roi_stop() {
        let thread = "t-tlmn-go-stop";
        // Lệnh trong nhóm → entry web (không tạo bàn trong chat nữa).
        let ctx = ctx_for_test(thread, "u1", vec!["go".to_string()], false);
        let (t, _file, link) = reply_entry(tlmn(&ctx).await);
        assert!(t.contains("Tiến Lên"), "go phải trả entry Tiến Lên: {t}");
        assert!(link.contains("/game/tlmn?t="), "tin riêng phải có link game: {link}");
        // Vòng đời bàn qua engine trực tiếp (như API web làm).
        let t = tlmn_engine(thread, "u1", &["go"]);
        assert!(t.contains("TIẾN LÊN"), "go phải mở bàn Tiến Lên: {t}");
        let t = tlmn_engine(thread, "u1", &["start"]);
        assert!(
            t.contains("Cần ít nhất 2 người chơi mới bắt đầu được"),
            "{t}"
        );
        let t = tlmn_engine(thread, "u1", &["stop"]);
        assert!(t.contains("Đã hủy bàn"), "{t}");
    }

    #[tokio::test]
    async fn tlmn_on_off_chan_khi_khong_admin() {
        let ctx = ctx_for_test("t-tlmn-onoff", "u1", vec!["off".to_string()], false);
        let t = reply_text(tlmn(&ctx).await);
        assert!(
            t.contains("Chỉ Spadmin/Admin bot mới được bật hoặc tắt game"),
            "{t}"
        );
    }

    #[tokio::test]
    async fn tlmn_on_off_luu_co_that() {
        let thread = "t-110-tlmn-onoff";
        let store_path: &'static str =
            Box::leak(format!("/tmp/fun-110-tlmn-store-{}.json", std::process::id()).into_boxed_str());
        let ctx = ctx_for_test_full(thread, "u1", vec!["off".to_string()], true, store_path, "");
        let t = reply_text(tlmn(&ctx).await);
        assert!(t.contains("🔴 Đã tắt Tiến Lên"), "{t}");
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert_eq!(data.tlmn_enabled, Some(false));
        // Tắt rồi thì lệnh gameplay trong nhóm → câu "đã tắt" trong
        // chat, KHÔNG đưa link web (lệnh trần không args trả help nên
        // dùng "go" để bắt đúng nhánh chặn game tắt).
        let ctx = ctx_for_test_full(thread, "u1", vec!["go".to_string()], true, store_path, "");
        let t = reply_text(tlmn(&ctx).await);
        assert!(t.contains("đã tắt"), "{t}");
        let ctx = ctx_for_test_full(thread, "u1", vec!["on".to_string()], true, store_path, "");
        let t = reply_text(tlmn(&ctx).await);
        assert!(t.contains("🟢 Đã bật Tiến Lên"), "{t}");
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert_eq!(data.tlmn_enabled, Some(true));
    }

    // ── Khóa poisoned + hẹn giờ (lỗi 1, 2) ──

    #[test]
    fn ms_until_qua_han_tra_0() {
        assert_eq!(ms_until(1), std::time::Duration::from_millis(0));
        // Deadline tương lai thì còn lại > 0 (không trừ âm gây panic).
        assert!(ms_until(now_ms() + 60_000) > std::time::Duration::from_millis(0));
    }

    #[test]
    fn lock_recover_phuc_hoi_mutex_poisoned() {
        let m = Mutex::new(42u32);
        // Panic trong lúc giữ khóa → mutex poisoned.
        let _ = std::panic::catch_unwind(|| {
            let _g = m.lock().unwrap();
            panic!("cố tình poison");
        });
        assert!(m.is_poisoned());
        // lock_recover phải lấy lại được giá trị thay vì panic tiếp.
        assert_eq!(*lock_recover(&m), 42);
        assert_eq!(*lock_recover(&m), 42, "phục hồi xong dùng lại được");
    }

    #[test]
    fn pending_notice_gui_kem_lenh_sau_va_gioi_han_3() {
        let thread = "t-pending-test";
        assert!(take_notices(thread).is_empty());
        queue_notice(thread, "⏰ Hết giờ 1".to_string());
        queue_notice(thread, "⏰ Hết giờ 2".to_string());
        let msg = with_pending_notices(thread, "hello".to_string());
        assert_eq!(msg, "⏰ Hết giờ 1\n⏰ Hết giờ 2\nhello", "{msg}");
        // Đã lấy thì hết (không gửi lặp).
        assert!(take_notices(thread).is_empty());
        // Quá 3 thông báo thì cũ nhất bị bỏ.
        for i in 1..=4 {
            queue_notice(thread, format!("n{i}"));
        }
        assert_eq!(take_notices(thread), vec!["n2", "n3", "n4"]);
    }

    #[test]
    fn caro_turn_timer_het_han_khong_co_van_thi_im_lang() {
        // Ticket quá hạn, không có ván: timer nổ ngay (sleep 0) nhưng
        // validate từ chối → không xếp thông báo, không panic.
        let thread = "t-timer-no-game";
        assert!(take_notices(thread).is_empty());
        let ticket = games::caro::TurnTicket {
            deadline_ms: 1,
            token: 0,
            generation: 0,
            moves: 0,
            symbol: 'X',
        };
        spawn_caro_turn_timer(thread.to_string(), ticket);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            take_notices(thread).is_empty(),
            "timer không có ván không được xếp thông báo"
        );
    }

    #[test]
    fn noitu_solo_timer_het_han_khong_co_van_thi_im_lang() {
        let thread = "t-timer-noitu-no-game";
        assert!(take_notices(thread).is_empty());
        spawn_noitu_solo_timer(thread.to_string(), 1);
        spawn_noitu_quick_timer(thread.to_string(), 1);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            take_notices(thread).is_empty(),
            "timer Nối Từ không có ván không được xếp thông báo"
        );
    }

    #[test]
    fn sam_tlmn_timer_het_han_khong_co_ban_thi_im_lang() {
        let thread = "t-timer-sam-tlmn-no-game";
        assert!(take_notices(thread).is_empty());
        spawn_sam_turn_timer(thread.to_string(), 1, "u1".to_string());
        spawn_tlmn_turn_timer(thread.to_string(), 1, "u1".to_string());
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            take_notices(thread).is_empty(),
            "timer Sâm/Tiến Lên không có bàn không được xếp thông báo"
        );
    }

    // ── Card Sâm/Tiến Lên + mention lượt + timer gửi ngay (đợt 1) ──

    #[test]
    fn is_hand_dm_text_chi_nhan_bai_tren_tay() {
        assert!(is_hand_dm_text("🃏 BÀI SÂM LỐC CỦA BẠN (10 lá)"));
        assert!(is_hand_dm_text("🃏 BÀI TRÊN TAY CỦA BẠN (13 lá):"));
        assert!(is_hand_dm_text("👑 BÀI HOÀNG GIA CỦA ADMIN (13 lá):"));
        assert!(!is_hand_dm_text("💡 Gợi ý: đánh 3b để chặn."));
        assert!(!is_hand_dm_text("🎯 ĐẾN LƯỢT BẠN — hãy đánh bài."));
    }

    #[test]
    fn tlmn_royal_hand_dm_chi_doi_dong_dau_khi_admin() {
        // DM bài timeout cho admin phải đổi đúng dòng đầu sang hoàng gia
        // (JS `sendPrivateHand`); người thường giữ nguyên.
        let text = "🃏 BÀI TRÊN TAY CỦA BẠN (13 lá):\n👉 3b  4c";
        assert_eq!(
            tlmn_royal_hand_dm(text, true),
            "👑 BÀI HOÀNG GIA CỦA ADMIN (13 lá):\n👉 3b  4c"
        );
        assert_eq!(tlmn_royal_hand_dm(text, false), text);
        // Gợi ý/goiy không phải bài — không đổi gì kể cả admin.
        assert_eq!(
            tlmn_royal_hand_dm("💡 Gợi ý: đánh 3b.", true),
            "💡 Gợi ý: đánh 3b."
        );
    }

    #[test]
    fn game_admins_dang_ky_tu_adapter_dung_cho_timer() {
        register_game_admins(vec!["u-admin".to_string()]);
        assert!(game_is_admin("u-admin"));
        assert!(!game_is_admin("u-thuong"));
        register_game_admins(Vec::new());
        assert!(!game_is_admin("u-admin"));
    }

    #[test]
    fn tlmn_turn_mention_tinh_pos_theo_utf16_nhu_js() {
        // caption "CAP" (3 đơn vị UTF-16) + dòng "\n\n🎯 @An — ..." :
        // tag @An bắt đầu sau "\n\n🎯 " = 2 + 2 + 1 = 5 đơn vị.
        let (caption, mentions) = tlmn_turn_mention("CAP", "u9", "An");
        assert_eq!(
            caption,
            "CAP\n\n🎯 @An — tới lượt bạn, hãy đánh bài!"
        );
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].uid, "u9");
        assert_eq!(mentions[0].pos, 8);
        assert_eq!(mentions[0].len, 3);
        // Tên có khoảng trắng thừa thì gọn lại như JS (replace \s+).
        let (_, mentions) = tlmn_turn_mention("", "u1", "  Quang   Trần  ");
        assert_eq!(mentions[0].len, "@Quang Trần".encode_utf16().count() as i64);
    }

    #[tokio::test]
    async fn tlmn_start_tra_card_dem_nguoc_roi_moi_tag_luot() {
        let thread = "t-tlmn-card-mention";
        // Card đếm ngược/tag lượt của adapter không còn đi qua lệnh chat
        // (nhóm → entry web, DM thì engine từ chối) nên test vòng đời
        // qua engine trực tiếp; logic tag lượt thuần đã có test riêng.
        let _ = tlmn_engine(thread, "u1", &["go"]);
        defuse_lobby_timer(thread);
        let _ = tlmn_engine(thread, "u2", &["go"]);
        fund_test_wallet(&["u1", "u2"]);
        // `start` chỉ đếm ngược 10s (JS `startRoom`): bàn đang chờ đếm
        // ngược, chưa chia bài nên chưa có lượt.
        let _ = tlmn_engine(thread, "u1", &["start"]);
        let countdown = {
            let g = lock_recover(games());
            let room = g
                .tlmn
                .get(thread)
                .expect("phải có bàn Tiến Lên sau start");
            assert_eq!(room.hand_count("u1"), 0, "đang đếm ngược thì chưa chia bài");
            room.start_countdown_at_ms
        };
        // Hết 10s đếm ngược → chia bài qua handler (như timer nền làm).
        if let Some(deadline) = countdown {
            let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
            let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            let out = handler.handle_countdown_complete(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                thread,
                deadline,
            );
            assert!(out.show_table, "hết đếm ngược phải chia bài: {}", out.joined_text());
        } else {
            let room = lock_recover(games())
                .tlmn
                .get(thread)
                .expect("phải có bàn Tiến Lên sau start");
            assert_eq!(room.hand_count("u1"), 13, "timer thật đã nổ thì bài phải chia rồi");
        }
        // Đã chia bài → có lượt (turn_uid là 1 trong 2 người chơi).
        let room = lock_recover(games())
            .tlmn
            .get(thread)
            .expect("phải có bàn Tiến Lên sau start");
        assert_eq!(room.hand_count("u1"), 13);
        assert!(
            room.turn_uid == "u1" || room.turn_uid == "u2",
            "phải có người đến lượt: {}",
            room.turn_uid
        );
    }

    #[tokio::test]
    async fn sam_timer_het_gio_xep_thong_bao_khi_chua_co_bot() {
        // Chưa đăng ký bot (test) → timer giữ hành vi cũ: xếp thông báo
        // nhóm để lệnh sau gửi kèm; DM trong fallback chỉ ghi log.
        let thread = "t-timer-sam-live";
        assert!(take_notices(thread).is_empty());
        let _ = sam_engine(thread, "u1", &["go"]);
        defuse_lobby_timer(thread);
        let _ = sam_engine(thread, "u2", &["go"]);
        fund_test_wallet(&["u1", "u2"]);
        let _ = sam_engine(thread, "u1", &["start"]);
        // `start` chỉ đếm ngược 10s — hoàn tất đếm ngược qua handler để
        // chia bài rồi mới hẹn giờ lượt (đợt 2). Nếu timer đếm ngược
        // thật đã nổ trước khi test đọc deadline (máy tải nặng, render
        // card chậm hơn 10s) thì bàn đã chia bài rồi, khỏi hoàn tất nữa.
        let countdown = {
            let g = lock_recover(games());
            g.sam
                .get(thread)
                .expect("phải có bàn Sâm sau start")
                .start_countdown_at_ms
        };
        if let Some(countdown) = countdown {
            let mut handler = lock_recover(sam_cmd::sam_handler());
            let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            let out = handler.handle_countdown_complete(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                thread,
                countdown,
            );
            assert!(
                out.show_table,
                "hết đếm ngược phải chia bài: {}",
                out.joined_text()
            );
        } else {
            let room = lock_recover(games())
                .sam
                .get(thread)
                .expect("phải có bàn Sâm sau start");
            assert_eq!(
                room.hand_count("u1"),
                10,
                "timer thật đã nổ thì bài phải chia rồi"
            );
        }
        // Dời deadline lượt hiện tại về 300ms tới rồi hẹn timer đúng
        // deadline đó: timer cũ hẹn deadline=1 luôn bị stale-check loại
        // (deadline thật của bàn là now+60s) nên test cũ chỉ pass nhờ
        // timer thật 60s nổ kịp trong lúc test chạy chậm — race.
        let (turn_uid, deadline) = {
            let mut g = lock_recover(games());
            let room = g.sam.get(thread).expect("phải có bàn Sâm sau start");
            let deadline = now_ms() + 300;
            assert!(
                g.sam.set_turn_deadline(thread, deadline),
                "phải dời được deadline lượt Sâm"
            );
            (room.turn_uid.clone(), deadline)
        };
        spawn_sam_turn_timer(thread.to_string(), deadline, turn_uid);
        let notices = wait_notices_containing(thread, "Hết 60 giây", 10_000);
        assert!(
            notices.iter().any(|n| n.contains("Hết 60 giây")),
            "timer Sâm phải xếp thông báo hết giờ: {notices:?}"
        );
    }

    #[tokio::test]
    async fn tlmn_timer_het_gio_xep_thong_bao_khi_chua_co_bot() {
        let thread = "t-timer-tlmn-live";
        let _queue_mode = force_queue_notice_for_test(thread);
        assert!(take_notices(thread).is_empty());
        let _ = tlmn_engine(thread, "u1", &["go"]);
        defuse_lobby_timer(thread);
        let _ = tlmn_engine(thread, "u2", &["go"]);
        fund_test_wallet(&["u1", "u2"]);
        let _ = tlmn_engine(thread, "u1", &["start"]);
        // `start` chỉ đếm ngược 10s — hoàn tất đếm ngược qua handler để
        // chia bài rồi mới hẹn giờ lượt (đợt 2). Timer thật đã nổ trước
        // thì bàn đã chia bài rồi (như test Sâm), khỏi hoàn tất nữa.
        let countdown = {
            let g = lock_recover(games());
            g.tlmn
                .get(thread)
                .expect("phải có bàn Tiến Lên sau start")
                .start_countdown_at_ms
        };
        if let Some(countdown) = countdown {
            let mut handler = lock_recover(tlmn_cmd::tlmn_handler());
            let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            let out = handler.handle_countdown_complete(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                thread,
                countdown,
            );
            assert!(
                out.show_table,
                "hết đếm ngược phải chia bài: {}",
                out.joined_text()
            );
        } else {
            let room = lock_recover(games())
                .tlmn
                .get(thread)
                .expect("phải có bàn Tiến Lên sau start");
            assert_eq!(
                room.hand_count("u1"),
                13,
                "timer thật đã nổ thì bài phải chia rồi"
            );
        }
        // Dời deadline lượt hiện tại về 300ms tới rồi hẹn timer đúng
        // deadline đó (như test Sâm): deadline=1 cũ luôn bị stale-check
        // loại nên test cũ chỉ pass nhờ timer thật 60s nổ kịp — race.
        let (turn_uid, deadline) = {
            let mut g = lock_recover(games());
            let room = g
                .tlmn
                .get(thread)
                .expect("phải có bàn Tiến Lên sau start");
            let deadline = now_ms() + 300;
            assert!(
                g.tlmn.set_turn_deadline(thread, deadline),
                "phải dời được deadline lượt Tiến Lên"
            );
            (room.turn_uid.clone(), deadline)
        };
        spawn_tlmn_turn_timer(thread.to_string(), deadline, turn_uid);
        let notices = wait_notices_containing(thread, "Hết 60 giây", 10_000);
        assert!(
            notices.iter().any(|n| n.contains("Hết 60 giây")),
            "timer Tiến Lên phải xếp thông báo hết giờ: {notices:?}"
        );
    }

    // ── Đếm ngược 10s + timeout sảnh chờ (đợt 2) — timer chạy thật ──

    #[tokio::test]
    async fn sam_countdown_timer_chia_bai_khi_het_10_giay() {
        // Dời hạn đếm ngược về 300ms tới để timer chạy thật mà không
        // chờ đủ 10 giây (mẫu `set_turn_deadline` của timer lượt).
        let thread = "t-timer-sam-countdown";
        assert!(take_notices(thread).is_empty());
        let _ = sam_engine(thread, "u1", &["go"]);
        defuse_lobby_timer(thread);
        let _ = sam_engine(thread, "u2", &["go"]);
        fund_test_wallet(&["u1", "u2"]);
        let _ = sam_engine(thread, "u1", &["start"]);
        let deadline = {
            let mut g = lock_recover(games());
            let deadline = now_ms() + 300;
            if !g.sam.set_countdown_deadline(thread, deadline) {
                // Timer đếm ngược thật đã nổ trong lúc render card
                // start (máy tải nặng): bàn đã chia bài rồi, cơ chế
                // đếm ngược đã được chứng minh, khỏi hẹn timer rút ngắn.
                let room = g.sam.get(thread).expect("phải có bàn Sâm sau start");
                assert_eq!(room.hand_count("u1"), 10);
                assert_eq!(room.hand_count("u2"), 10);
                return;
            }
            deadline
        };
        spawn_sam_countdown_timer(thread.to_string(), deadline);
        let notices = wait_notices_containing(thread, "Đã chia đúng 10 lá", 10_000);
        let room = lock_recover(games()).sam.get(thread);
        assert!(room.is_some(), "hết đếm ngược bàn Sâm vẫn phải còn");
        assert_eq!(room.as_ref().unwrap().hand_count("u1"), 10);
        assert_eq!(room.as_ref().unwrap().hand_count("u2"), 10);
        assert!(
            notices.iter().any(|n| n.contains("Đã chia đúng 10 lá")),
            "timer đếm ngược Sâm phải xếp thông báo chia bài: {notices:?}"
        );
    }

    #[tokio::test]
    async fn tlmn_countdown_timer_chia_bai_khi_het_10_giay() {
        let thread = "t-timer-tlmn-countdown";
        assert!(take_notices(thread).is_empty());
        let _ = tlmn_engine(thread, "u1", &["go"]);
        defuse_lobby_timer(thread);
        let _ = tlmn_engine(thread, "u2", &["go"]);
        fund_test_wallet(&["u1", "u2"]);
        let _ = tlmn_engine(thread, "u1", &["start"]);
        let deadline = {
            let mut g = lock_recover(games());
            let deadline = now_ms() + 300;
            if !g.tlmn.set_countdown_deadline(thread, deadline) {
                // Timer đếm ngược thật đã nổ trong lúc render card
                // start (máy tải nặng): bàn đã chia bài rồi.
                let room = g.tlmn.get(thread).expect("phải có bàn Tiến Lên sau start");
                assert_eq!(room.hand_count("u1"), 13);
                assert_eq!(room.hand_count("u2"), 13);
                return;
            }
            deadline
        };
        spawn_tlmn_countdown_timer(thread.to_string(), deadline);
        let notices = wait_notices_containing(thread, "Đã chia bài cho từng người", 10_000);
        let room = lock_recover(games()).tlmn.get(thread);
        assert!(room.is_some(), "hết đếm ngược bàn Tiến Lên vẫn phải còn");
        assert_eq!(room.as_ref().unwrap().hand_count("u1"), 13);
        assert_eq!(room.as_ref().unwrap().hand_count("u2"), 13);
        assert!(
            notices.iter().any(|n| n.contains("Đã chia bài cho từng người")),
            "timer đếm ngược Tiến Lên phải xếp thông báo chia bài: {notices:?}"
        );
    }

    #[tokio::test]
    async fn sam_lobby_timer_huy_ban_khi_het_5_phut() {
        // Dời hạn lobby về 300ms tới để timer chạy thật mà không chờ
        // đủ 5 phút (vé giữ nguyên token nên vẫn hợp lệ).
        let thread = "t-timer-sam-lobby";
        assert!(take_notices(thread).is_empty());
        let _ = sam_engine(thread, "u1", &["go"]);
        let ticket = {
            let mut g = lock_recover(games());
            let room = g.sam.get(thread).expect("phải có bàn Sâm sau go");
            let deadline = now_ms() + 300;
            assert!(
                g.sam.set_lobby_deadline(thread, deadline),
                "phải dời được hạn sảnh chờ Sâm"
            );
            games::sam::SamLobbyTicket {
                deadline_ms: deadline,
                token: room.lobby_token,
            }
        };
        spawn_sam_lobby_timer(thread.to_string(), ticket);
        let notices = wait_notices_containing(thread, "tự hủy do chờ quá lâu", 10_000);
        assert!(
            lock_recover(games()).sam.get(thread).is_none(),
            "hết hạn sảnh chờ bàn Sâm phải bị hủy"
        );
        assert!(
            notices.iter().any(|n| n.contains("tự hủy do chờ quá lâu")),
            "timer lobby Sâm phải xếp thông báo hủy bàn: {notices:?}"
        );
    }

    #[tokio::test]
    async fn tlmn_lobby_timer_huy_ban_khi_het_60_giay() {
        let thread = "t-timer-tlmn-lobby";
        assert!(take_notices(thread).is_empty());
        let _ = tlmn_engine(thread, "u1", &["go"]);
        let ticket = {
            let mut g = lock_recover(games());
            let room = g.tlmn.get(thread).expect("phải có bàn Tiến Lên sau go");
            let deadline = now_ms() + 300;
            assert!(
                g.tlmn.set_lobby_deadline(thread, deadline),
                "phải dời được hạn sảnh chờ Tiến Lên"
            );
            games::tlmn::TlmnLobbyTicket {
                deadline_ms: deadline,
                token: room.lobby_token,
            }
        };
        spawn_tlmn_lobby_timer(thread.to_string(), ticket);
        let notices = wait_notices_containing(thread, "tự hủy sau thời gian chờ", 10_000);
        assert!(
            lock_recover(games()).tlmn.get(thread).is_none(),
            "hết hạn sảnh chờ bàn Tiến Lên phải bị hủy"
        );
        assert!(
            notices.iter().any(|n| n.contains("tự hủy sau thời gian chờ")),
            "timer lobby Tiến Lên phải xếp thông báo hủy bàn: {notices:?}"
        );
    }

    #[test]
    fn sam_tlmn_countdown_lobby_timer_het_han_khong_co_ban_thi_im_lang() {
        // Vé đếm ngược/lobby quá hạn, không có bàn: timer nổ ngay
        // (sleep 0) nhưng validate từ chối → không xếp thông báo.
        let thread = "t-timer-sam-tlmn-cd-lb-no-game";
        assert!(take_notices(thread).is_empty());
        spawn_sam_countdown_timer(thread.to_string(), 1);
        spawn_tlmn_countdown_timer(thread.to_string(), 1);
        spawn_sam_lobby_timer(
            thread.to_string(),
            games::sam::SamLobbyTicket {
                deadline_ms: 1,
                token: 999,
            },
        );
        spawn_tlmn_lobby_timer(
            thread.to_string(),
            games::tlmn::TlmnLobbyTicket {
                deadline_ms: 1,
                token: 999,
            },
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            take_notices(thread).is_empty(),
            "timer đếm ngược/lobby không có bàn không được xếp thông báo"
        );
    }

    // ── Đợt 3 (B7): persist snapshot rồi restore ──

    #[tokio::test]
    async fn persist_snapshot_roi_restore_ban_playing() {
        use games::room_persist::{sam_from_json, sam_to_json};
        let thread = "t-persist-sam";
        let _ = sam_engine(thread, "u1", &["go"]);
        let _ = sam_engine(thread, "u2", &["go"]);
        fund_test_wallet(&["u1", "u2"]);
        let _ = sam_engine(thread, "u1", &["start"]);
        // Hoàn tất đếm ngược qua handler để chia bài.
        let countdown = {
            let g = lock_recover(games());
            g.sam.get(thread).expect("phải có bàn Sâm sau start").start_countdown_at_ms
        };
        if let Some(countdown) = countdown {
            let mut handler = lock_recover(sam_cmd::sam_handler());
            let mut wallet = lock_recover(tlmn_cmd::mem_tlmn_wallet());
            let mut ledger = lock_recover(pay_ledger());
            let mut g = lock_recover(games());
            let out = handler.handle_countdown_complete(
                &mut g,
                &mut *wallet,
                &mut *ledger,
                thread,
                countdown,
            );
            assert!(out.show_table, "hết đếm ngược phải chia bài: {}", out.joined_text());
        }
        // Persist snapshot rồi restore từ JSON: đủ bài + lượt + escrow.
        let room = lock_recover(games()).sam.get(thread).unwrap();
        assert_eq!(room.status, games::sam::RoomStatus::Playing);
        assert_eq!(room.hand_count("u1"), 10);
        assert!(!room.escrow.locked.is_empty(), "start phải giữ cược");
        let json = sam_to_json(&room);
        let restored = sam_from_json(&json).expect("snapshot phải đọc lại được");
        assert_eq!(restored.id, room.id);
        assert_eq!(restored.hands, room.hands);
        assert_eq!(restored.turn_uid, room.turn_uid);
        assert_eq!(restored.escrow.locked, room.escrow.locked);
        assert_eq!(restored.escrow.reserve_per_player, room.escrow.reserve_per_player);
        // Adapter đã lưu snapshot vào ThreadData sau mỗi lệnh — nhưng
        // lần chia bài vừa rồi gọi handler trực tiếp (không qua adapter)
        // nên snapshot trong store vẫn là bàn lúc `start` (chưa chia).
        // Lệnh chat trong nhóm giờ trả entry web nên không đi qua adapter
        // nữa: gọi thẳng persist_game_room để lưu bàn đã chia.
        let ctx = ctx_for_test_dm(thread, "u1", vec!["status".to_string()], false);
        assert!(
            persist_game_room(&ctx, GameFlag::Sam).await,
            "persist phải lưu được bàn vào ThreadData"
        );
        let data = ctx.thread_store.get_data(thread).await.unwrap();
        assert!(data.sam_room.is_some(), "adapter phải persist bàn vào ThreadData");
        let from_store = sam_from_json(data.sam_room.as_ref().unwrap()).unwrap();
        assert_eq!(from_store.id, room.id);
        assert_eq!(from_store.hand_count("u1"), 10);
    }
}
