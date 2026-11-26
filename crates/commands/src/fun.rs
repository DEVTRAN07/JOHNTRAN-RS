//! Nhóm game: caro, noitu, sam, tlmn — 4 hàm lệnh mỏng gọi sang games.
//!
//! Quy ước: mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`.
//! Router dựng CmdCtx rồi gọi hàm; nước đi bằng tin nhắn thường
//! (số ô Caro, cụm Nối Từ, mã lá bài...) cũng đi qua đây: router
//! truyền nội dung tin nhắn thường vào `args` (đã tách từ khóa lệnh).
//! Tên người chơi: CmdCtx hiện chỉ có `uid_from` nên tên hiển thị
//! tạm dùng uid (router bổ sung dName sau — xem báo cáo).
//!
//! CHƯA nối: canvas (gửi text thay cho card ảnh), ví xu Users thật
//! (settlement tính sổ vào `MemTlmnWallet` — đã bền qua restart nhờ file
//! JSON `data/tlmn_wallet.json`, nhưng chưa trừ/cộng ví Users Supabase),
//! BXH Sâm (JS cũng không có lệnh bxh cho Sâm), cờ bật/tắt game theo nhóm
//! (cần thêm field vào ThreadData), tra nghĩa từ điển Nối Từ online,
//! Ghép Chữ (`nt gc`), `nt check/words` (handler trả câu báo chưa port —
//! xem các nhánh của nó).
//! ĐÃ nối: hẹn giờ hết lượt — effect Schedule* spawn timer nền trong
//! fun.rs (xem `spawn_caro_turn_timer`...), timeout tự giải phóng ván;
//! thông báo timeout gửi kèm lệnh/tin game tiếp theo trong nhóm (xem
//! `PENDING_NOTICES` — timer không cầm được `&ZaloBot` để gửi ngay).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use crate::{CmdCtx, CmdReply};
use games::caro;
use games::caro_cmd;
use games::noitu_cmd;
use games::sam_cmd;
use games::tlmn_cmd;
use games::{games, now_ms};

fn is_admin(ctx: &CmdCtx<'_>) -> bool {
    ctx.config.admin_bot.iter().any(|u| u == ctx.uid_from)
}

fn text(msg: String) -> CmdReply {
    CmdReply::Text(msg)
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
fn with_pending_notices(thread_id: &str, msg: String) -> String {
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
        let mut stats = lock_recover(caro_cmd::mem_user_stats());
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
        queue_notice(&thread_id, text);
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
        queue_notice(&thread_id, text);
    });
}

/// Hết giờ lượt solo Nối Từ 60 giây (kiểm tra lười `solo_turn_expired`
/// trong handler đã chặn timer cũ — chỉ hết giờ đúng lượt người mới thua).
fn spawn_noitu_solo_timer(thread_id: String, deadline_ms: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(ms_until(deadline_ms));
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut stats = lock_recover(noitu_cmd::mem_noitu_stats());
        let mut g = lock_recover(games());
        let out = handler.handle_solo_timeout(&mut g, &mut *stats, &thread_id, now_ms());
        noitu_apply_effects(&out.effects, &thread_id);
        queue_notice(&thread_id, out.joined_text());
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
        queue_notice(&thread_id, out.joined_text());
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
        let mut g = lock_recover(games());
        let out = handler.handle_turn_timeout(&mut g, &mut *wallet, &thread_id, &uid);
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
                // SendPrivate: bài trên tay không đổi khi hết giờ (chỉ
                // đổi lượt/bàn), người chơi đã có bài từ lần chia/đánh
                // trước nên bỏ qua DM nhắc lại — không gửi bài riêng
                // vào nhóm (lộ bài).
                sam_cmd::SamEffect::SendPrivate { .. }
                | sam_cmd::SamEffect::CancelTurn => {}
            }
        }
        queue_notice(&thread_id, out.joined_text());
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
        let mut g = lock_recover(games());
        let out = handler.handle_turn_timeout(&mut g, &mut *wallet, &thread_id, &uid);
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
                // SendPrivate: như Sâm — bài không đổi khi hết giờ, bỏ
                // qua DM nhắc lại (không lộ bài vào nhóm).
                tlmn_cmd::TlmnEffect::SendPrivate { .. }
                | tlmn_cmd::TlmnEffect::CancelTurn
                | tlmn_cmd::TlmnEffect::SetGameEnabled(_) => {}
            }
        }
        queue_notice(&thread_id, out.joined_text());
    });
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
// - Cờ `caro_enabled` theo nhóm (ThreadData chưa có field):
//   `/caro on|off` vẫn trả câu báo như trước, không giả vờ bật/tắt.
// - Hẹn giờ thật: effect ScheduleTurn/ScheduleLobby spawn timer nền
//   trong fun.rs (`spawn_caro_turn_timer` / `spawn_caro_lobby_timer`)
//   với ticket trong effect; hết giờ gọi `handle_turn_timeout` /
//   `handle_lobby_timeout`, timer cũ tự vô hiệu qua ticket.
// - Tên hiển thị người chơi tạm dùng uid (CmdCtx chưa có dName).

/// Áp dụng effect của `CaroOutput` vào store toàn cục (đường adapter).
/// - ScheduleTurn/ScheduleLobby: hẹn giờ thật bằng ticket trong effect
///   (deadline đã ghi trong store khi handler tạo ticket — không gọi
///   `schedule_*_timeout` lần nữa, ticket tạo lại sẽ bị mồ côi).
/// - CancelLobby: không cần làm gì — `join` đã chuyển phòng sang
///   Active nên ticket lobby cũ tự vô hiệu (`expire_lobby` chỉ nhận
///   phòng Waiting).
/// - FinishGame: xóa session khỏi store.
/// - SetGameEnabled: không áp dụng được (ThreadData chưa có cờ).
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
            caro_cmd::CaroEffect::SetGameEnabled(_) => {
                // Chưa lưu được cờ caro_enabled — xem ghi chú ở `caro`.
            }
        }
    }
}

pub async fn caro(ctx: &CmdCtx<'_>) -> CmdReply {
    let args: Vec<String> = ctx.args.clone();
    // on/off: chặn trước khi delegate — handler sẽ trả "Đã bật/tắt"
    // nhưng cờ không lưu được vào đâu (ThreadData chưa có field), nên
    // giữ câu báo honest như trước.
    if let Some(first) = args.first().map(|a| a.to_lowercase()) {
        if first == "on" || first == "off" {
            if !is_admin(ctx) {
                return text("⛔ Chỉ Admin bot mới được bật/tắt Game Caro.".to_string());
            }
            return text("⚠️ Chưa lưu được cài đặt Caro: ThreadData chưa có cờ caro_enabled (cần thêm field — xem báo cáo).".to_string());
        }
    }
    let input = caro_cmd::CaroInput {
        thread_id: ctx.thread_id,
        uid: ctx.uid_from,
        name: ctx.uid_from,
        args,
        prefix: &ctx.config.prefix,
        is_admin: is_admin(ctx),
        game_enabled: true, // cờ caro_enabled chưa có trong ThreadData
        other_game_busy: false, // router kiểm tra Nối Từ/Ghép Chữ sau
        now_ms: now_ms(),
    };
    // Thứ tự khóa cố định: handler → stats → games (tránh deadlock;
    // handler không tự khóa lại các mutex này trong lúc xử lý).
    // Khóa tự phục hồi khi poisoned (lỗi 2) — xem `lock_recover`.
    let mut handler = lock_recover(caro_cmd::caro_handler());
    let mut stats = lock_recover(caro_cmd::mem_user_stats());
    let mut g = lock_recover(games());
    let out = handler.handle_command(&mut g.caro, &mut *stats, input);
    caro_apply_effects(&mut g.caro, &out.effects, ctx.thread_id);
    if out.replies.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    let board_reply = out.replies.iter().find_map(|r| match r {
        caro_cmd::CaroReply::Board { session, .. } => {
            let spec = caro_cmd::caro_canvas_spec(session);
            let caption = r.caption_text();
            Some((spec, caption))
        }
        _ => None,
    });
    if let Some((spec, caption)) = board_reply {
        if let Ok(png) = canvas::render_png(&spec) {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!("jt-caro-{}-{ts}.png", ctx.thread_id));
            if std::fs::write(&path, &png).is_ok() {
                return CmdReply::Attachment {
                    text: caption,
                    file: path,
                };
            }
        }
    }
    let joined = out
        .replies
        .iter()
        .map(|r| r.fallback_text())
        .collect::<Vec<_>>()
        .join("\n");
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
// hiện tại, trong classic nó bỏ lượt (xem `handle_incoming`); ngoài ván thì
// rơi về `handle_command` và nhận câu Ghép Chữ chưa port (đúng nhánh `skip`
// của handler — skip thuộc về Ghép Chữ, chưa port).
//
// CHƯA nối ở đường adapter này:
// - Cờ `noitu_enabled` theo nhóm (ThreadData chưa có field):
//   `/nt on|off` vẫn trả câu báo như trước, không giả vờ bật/tắt.
// - Hẹn giờ thật: effect ScheduleSoloTurn/ScheduleQuickExpiry spawn
//   timer nền trong fun.rs (`spawn_noitu_solo_timer` /
//   `spawn_noitu_quick_timer`); deadline đã được handler ghi vào store
//   (`begin_solo_turn` / `QuickStore::start`).
// - Tên hiển thị người chơi tạm dùng uid (CmdCtx chưa có dName).
// - Ghép Chữ (`nt gc`) và tra từ điển (`nt check`/`words`): handler trả câu
//   báo chưa port (xem các nhánh của nó).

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
/// - CancelSoloTurn/CancelQuickExpiry: không có timer thật ở đường này.
/// - SetGameEnabled: không áp dụng được (ThreadData chưa có cờ).
fn noitu_apply_effects(effects: &[noitu_cmd::NoituEffect], thread_id: &str) {
    for effect in effects {
        match effect {
            noitu_cmd::NoituEffect::ScheduleSoloTurn { deadline_ms } => {
                spawn_noitu_solo_timer(thread_id.to_string(), *deadline_ms);
            }
            noitu_cmd::NoituEffect::ScheduleQuickExpiry { deadline_ms } => {
                spawn_noitu_quick_timer(thread_id.to_string(), *deadline_ms);
            }
            noitu_cmd::NoituEffect::CancelSoloTurn
            | noitu_cmd::NoituEffect::CancelQuickExpiry => {}
            noitu_cmd::NoituEffect::SetGameEnabled(_) => {
                // Chưa lưu được cờ noitu_enabled — xem ghi chú ở `noitu`.
            }
        }
    }
}

pub async fn noitu(ctx: &CmdCtx<'_>) -> CmdReply {
    let args: Vec<String> = ctx.args.clone();
    // on/off: chặn trước khi delegate — handler sẽ trả "Đã bật/tắt"
    // nhưng cờ không lưu được vào đâu (ThreadData chưa có field), nên
    // giữ câu báo honest như trước.
    if let Some(first) = args.first().map(|a| a.to_lowercase()) {
        if first == "on" || first == "off" {
            if !is_admin(ctx) {
                return text("⛔ Chỉ Admin bot mới được bật/tắt Nối Từ.".to_string());
            }
            return text("⚠️ Chưa lưu được trạng thái Nối Từ: ThreadData chưa có cờ noitu_enabled (cần thêm field — xem báo cáo).".to_string());
        }
    }
    let raw = args.join(" ");
    let is_command = args.is_empty()
        || args
            .first()
            .map(|a| a.to_lowercase())
            .is_some_and(|a| NOITU_COMMAND_ACTIONS.contains(&a.as_str()));
    let out = {
        // Thứ tự khóa cố định: handler → stats → games (tránh deadlock;
        // handler không tự khóa lại các mutex này trong lúc xử lý).
        // Khóa tự phục hồi khi poisoned (lỗi 2) — xem `lock_recover`.
        let mut handler = lock_recover(noitu_cmd::noitu_handler());
        let mut stats = lock_recover(noitu_cmd::mem_noitu_stats());
        let mut g = lock_recover(games());
        let via_incoming =
            !is_command && handler.is_noitu_message(&g, ctx.thread_id, ctx.uid_from);
        if via_incoming {
            handler.handle_incoming(
                &mut g,
                &mut *stats,
                noitu_cmd::NoituIncoming {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.uid_from.to_string(),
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
                    name: ctx.uid_from.to_string(),
                    args,
                    prefix: ctx.config.prefix.clone(),
                    is_admin: is_admin(ctx),
                    game_enabled: true, // cờ noitu_enabled chưa có trong ThreadData
                    ghepchu_busy: false, // engine chưa có store Ghép Chữ
                    now_ms: now_ms(),
                },
            )
        }
    };
    noitu_apply_effects(&out.effects, ctx.thread_id);
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    let msg = with_pending_notices(ctx.thread_id, out.joined_text());
    if msg.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    let is_help = ctx.args.is_empty()
        || ctx
            .args
            .first()
            .map(|a| a.as_str())
            .is_some_and(|a| a == "help" || a == "guide");
    if is_help {
        let spec = serde_json::json!({
            "type": "noitu-guide",
            "theme": "Aurora Cyber",
        });
        if let Ok(png) = canvas::render_png(&spec) {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!("jt-noitu-guide-{ts}.png"));
            if std::fs::write(&path, &png).is_ok() {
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
//   ghi khi chia/đánh bài).
// - Ví xu Users thật: settlement tính sổ vào ví `MemTlmnWallet` (đã bền
//   qua restart nhờ file JSON, chưa trừ/cộng ví Users Supabase);
//   BXH Sâm chưa có (JS cũng không có lệnh bxh cho Sâm).
// - Tên hiển thị người chơi tạm dùng uid (CmdCtx chưa có dName).

/// Action lệnh mà `SamHandler::handle_command` xử lý (xem các nhánh của nó).
const SAM_COMMAND_ACTIONS: &[&str] = &[
    "help", "go", "open", "create", "join", "start", "baosam", "bao", "xinlang", "pass",
    "bo", "leave", "stop", "cuoc", "bet", "info", "status",
];

/// Áp dụng effect của `SamOutput` (đường adapter). Trả danh sách uid mà
/// gửi bài riêng thất bại để adapter báo vào tin nhóm (xem `sam`).
/// - SendPrivate: gửi qua DM; lỗi thì ghi lại, không làm hỏng lệnh.
/// - RemoveRoom: xóa bàn khỏi store (ván đã kết thúc/quyết toán).
/// - ScheduleTurn: hẹn giờ thật (timer nền gọi `handle_turn_timeout`
///   khi tới deadline; deadline đã nằm trong room).
/// - CancelTurn: không có timer thật ở đường này.
async fn sam_apply_effects(
    ctx: &CmdCtx<'_>,
    effects: &[sam_cmd::SamEffect],
) -> Vec<String> {
    let mut failed_dm = Vec::new();
    for effect in effects {
        match effect {
            sam_cmd::SamEffect::SendPrivate { uid, text } => {
                if !send_private_hand(ctx, uid, text).await {
                    failed_dm.push(uid.clone());
                }
            }
            sam_cmd::SamEffect::RemoveRoom => {
                lock_recover(games()).sam.remove(ctx.thread_id);
            }
            sam_cmd::SamEffect::ScheduleTurn { deadline_ms, uid } => {
                spawn_sam_turn_timer(ctx.thread_id.to_string(), *deadline_ms, uid.clone());
            }
            sam_cmd::SamEffect::CancelTurn => {}
        }
    }
    failed_dm
}

pub async fn sam(ctx: &CmdCtx<'_>) -> CmdReply {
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
        let mut g = lock_recover(games());
        let via_incoming =
            !is_command && handler.is_sam_message(&g, ctx.thread_id, ctx.uid_from, &raw);
        if via_incoming {
            handler.handle_incoming(
                &mut g,
                &mut *wallet,
                sam_cmd::SamIncoming {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.uid_from.to_string(),
                    text: raw,
                    is_group: ctx.is_group,
                    now_ms: now_ms(),
                },
            )
        } else {
            handler.handle_command(
                &mut g,
                &mut *wallet,
                sam_cmd::SamInput {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.uid_from.to_string(),
                    args,
                    prefix: ctx.config.prefix.clone(),
                    is_group: ctx.is_group,
                    now_ms: now_ms(),
                },
            )
        }
    };
    // Áp dụng effect SAU khi đã thả khóa games (gửi DM là I/O, không được
    // giữ std Mutex qua await — future sẽ thành !Send).
    let failed_dm = sam_apply_effects(ctx, &out.effects).await;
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
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    msg = with_pending_notices(ctx.thread_id, msg);
    if msg.is_empty() {
        return CmdReply::None;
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
// - Cờ `tlmn_enabled` theo nhóm (ThreadData chưa có field):
//   `/tlmn on|off` vẫn trả câu báo như trước, không giả vờ bật/tắt.
// - Hẹn giờ thật: effect ScheduleTurn spawn timer nền trong fun.rs
//   (`spawn_tlmn_turn_timer`); deadline đã nằm trong room (engine đã
//   ghi khi chia/đánh bài).
// - Ví xu Users thật: pay/nap/bxh/cược tính sổ vào ví `MemTlmnWallet`
//   (đã bền qua restart nhờ file JSON, chưa trừ/cộng ví Users Supabase).
// - Tên hiển thị người chơi tạm dùng uid (CmdCtx chưa có dName).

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
/// - SetGameEnabled: không áp dụng được (ThreadData chưa có cờ).
async fn tlmn_apply_effects(
    ctx: &CmdCtx<'_>,
    effects: &[tlmn_cmd::TlmnEffect],
) -> Vec<String> {
    let mut failed_dm = Vec::new();
    for effect in effects {
        match effect {
            tlmn_cmd::TlmnEffect::SendPrivate { uid, text } => {
                if !send_private_hand(ctx, uid, text).await {
                    failed_dm.push(uid.clone());
                }
            }
            tlmn_cmd::TlmnEffect::RemoveRoom => {
                lock_recover(games()).tlmn.remove(ctx.thread_id);
            }
            tlmn_cmd::TlmnEffect::ScheduleTurn { deadline_ms, uid } => {
                spawn_tlmn_turn_timer(ctx.thread_id.to_string(), *deadline_ms, uid.clone());
            }
            tlmn_cmd::TlmnEffect::CancelTurn => {}
            tlmn_cmd::TlmnEffect::SetGameEnabled(_) => {
                // Chưa lưu được cờ tlmn_enabled — xem ghi chú ở `tlmn`.
            }
        }
    }
    failed_dm
}

pub async fn tlmn(ctx: &CmdCtx<'_>) -> CmdReply {
    let args: Vec<String> = ctx.args.clone();
    // on/off: chặn trước khi delegate — handler sẽ trả "Đã bật/tắt"
    // nhưng cờ không lưu được vào đâu (ThreadData chưa có field), nên
    // giữ câu báo honest như trước.
    if let Some(first) = args.first().map(|a| a.to_lowercase()) {
        if first == "on" || first == "off" {
            if !is_admin(ctx) {
                return text("⛔ Chỉ Admin bot mới được bật/tắt Tiến Lên.".to_string());
            }
            return text("⚠️ Chưa lưu được trạng thái Tiến Lên: ThreadData chưa có cờ tlmn_enabled (cần thêm field — xem báo cáo).".to_string());
        }
    }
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
        let mut g = lock_recover(games());
        let via_incoming = !is_command
            && handler.is_tlmn_message(&g, ctx.thread_id, ctx.uid_from, &raw, true);
        if via_incoming {
            handler.handle_incoming(
                &mut g,
                &mut *wallet,
                tlmn_cmd::TlmnIncoming {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.uid_from.to_string(),
                    text: raw,
                    is_admin: is_admin(ctx),
                    is_group: ctx.is_group,
                    game_enabled: true, // cờ tlmn_enabled chưa có trong ThreadData
                    now_ms: now_ms(),
                },
            )
        } else {
            handler.handle_command(
                &mut g,
                &mut *wallet,
                tlmn_cmd::TlmnInput {
                    thread_id: ctx.thread_id.to_string(),
                    uid: ctx.uid_from.to_string(),
                    name: ctx.uid_from.to_string(),
                    args,
                    prefix: ctx.config.prefix.clone(),
                    is_admin: is_admin(ctx),
                    is_group: ctx.is_group,
                    game_enabled: true, // cờ tlmn_enabled chưa có trong ThreadData
                    mentions,
                    now_ms: now_ms(),
                },
            )
        }
    };
    // Áp dụng effect SAU khi đã thả khóa games (gửi DM là I/O, không được
    // giữ std Mutex qua await — future sẽ thành !Send).
    let failed_dm = tlmn_apply_effects(ctx, &out.effects).await;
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
    // Thông báo timeout đang chờ (nếu timer nổ từ lệnh trước) gửi kèm.
    msg = with_pending_notices(ctx.thread_id, msg);
    if msg.is_empty() {
        return CmdReply::None;
    }
    text(msg)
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
        let mut config = config::Config::default();
        if admin {
            config.admin_bot = vec![uid.to_string()];
        }
        let config = Box::leak(Box::new(config));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/jt-fun-test-store.json"),
        }));
        CmdCtx {
            thread_id,
            is_group: true,
            uid_from: uid,
            args,
            config,
            thread_store,
            bot: None,
            started_at: std::time::Instant::now(),
            mentions: vec![],
            quoted: None,
            quoted_uid: None,
        }
    }

    fn reply_text(reply: CmdReply) -> String {
        match reply {
            CmdReply::Text(t) => t,
            CmdReply::None => panic!("mong đợi Text, nhận None"),
            CmdReply::Attachment { .. } => panic!("mong đợi Text, nhận Attachment"),
            CmdReply::Voice { .. } => panic!("mong đợi Text, nhận Voice"),
        }
    }

    // ── Nối Từ ──

    #[tokio::test]
    async fn noitu_help_khi_khong_co_args() {
        let ctx = ctx_for_test("t-nt-help", "u1", vec![], false);
        // Help nối từ trả kèm thẻ hướng dẫn (canvas) — nội dung help
        // nằm ở caption của ảnh, giữ nguyên tiêu đề NỐI TỪ.
        let t = match noitu(&ctx).await {
            CmdReply::Text(t) => t,
            CmdReply::Attachment { text, .. } => text,
            CmdReply::None => panic!("mong đợi help, nhận None"),
            CmdReply::Voice { .. } => panic!("mong đợi help, nhận Voice"),
        };
        assert!(t.contains("NỐI TỪ"), "help phải có tiêu đề Nối Từ: {t}");
    }

    #[tokio::test]
    async fn noitu_cum_la_khong_co_van_tra_help() {
        // Không có ván → tin nhắn thường rơi về handle_command → help.
        let ctx = ctx_for_test(
            "t-nt-no-game",
            "u1",
            vec!["hoa".to_string(), "hồng".to_string()],
            false,
        );
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("NỐI TỪ"), "không có ván phải trả help: {t}");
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
    async fn noitu_on_off_bao_chua_luu_khi_admin() {
        let ctx = ctx_for_test("t-nt-onoff-admin", "u1", vec!["on".to_string()], true);
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("Chưa lưu được trạng thái Nối Từ"), "{t}");
    }

    #[tokio::test]
    async fn noitu_go_roi_lose_qua_tin_nhan_thuong() {
        let thread = "t-nt-go-lose";
        let ctx = ctx_for_test(thread, "u1", vec!["go".to_string()], false);
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("VÁN MỚI NỐI TỪ"), "go phải mở ván solo: {t}");
        // "lose" không phải action lệnh → đi qua handle_incoming → chịu thua.
        let ctx = ctx_for_test(thread, "u1", vec!["lose".to_string()], false);
        let t = reply_text(noitu(&ctx).await);
        assert!(t.contains("chủ động chịu thua"), "lose phải chịu thua solo: {t}");
    }

    // ── Sâm ──

    #[tokio::test]
    async fn sam_go_roi_start_roi_stop() {
        let thread = "t-sam-go-stop";
        let ctx = ctx_for_test(thread, "u1", vec!["go".to_string()], false);
        let t = reply_text(sam(&ctx).await);
        assert!(t.contains("SÂM"), "go phải mở bàn Sâm: {t}");
        // Tin nhắn thường "start" → handle_incoming → bắt đầu; 1 người
        // thì báo cần thêm người (chứng tỏ đã route đúng, không phải help).
        let ctx = ctx_for_test(thread, "u1", vec!["start".to_string()], false);
        let t = reply_text(sam(&ctx).await);
        assert!(t.contains("Cần ít nhất 2 người chơi"), "{t}");
        let ctx = ctx_for_test(thread, "u1", vec!["stop".to_string()], false);
        let t = reply_text(sam(&ctx).await);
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
        let ctx = ctx_for_test(thread, "u1", vec!["go".to_string()], false);
        let t = reply_text(tlmn(&ctx).await);
        assert!(t.contains("TIẾN LÊN"), "go phải mở bàn Tiến Lên: {t}");
        // Tin nhắn thường "start" → handle_incoming → bắt đầu; 1 người
        // thì báo cần thêm người (chứng tỏ đã route đúng, không phải help).
        let ctx = ctx_for_test(thread, "u1", vec!["start".to_string()], false);
        let t = reply_text(tlmn(&ctx).await);
        assert!(
            t.contains("Cần ít nhất 2 người chơi mới bắt đầu được"),
            "{t}"
        );
        let ctx = ctx_for_test(thread, "u1", vec!["stop".to_string()], false);
        let t = reply_text(tlmn(&ctx).await);
        assert!(t.contains("Đã hủy bàn"), "{t}");
    }

    #[tokio::test]
    async fn tlmn_on_off_chan_khi_khong_admin() {
        let ctx = ctx_for_test("t-tlmn-onoff", "u1", vec!["off".to_string()], false);
        let t = reply_text(tlmn(&ctx).await);
        assert!(
            t.contains("Chỉ Admin bot mới được bật/tắt Tiến Lên"),
            "{t}"
        );
    }

    #[tokio::test]
    async fn tlmn_on_off_bao_chua_luu_khi_admin() {
        let ctx = ctx_for_test("t-tlmn-onoff-admin", "u1", vec!["off".to_string()], true);
        let t = reply_text(tlmn(&ctx).await);
        assert!(t.contains("Chưa lưu được trạng thái Tiến Lên"), "{t}");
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
}
