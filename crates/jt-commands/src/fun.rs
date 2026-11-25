//! Nhóm game: caro, noitu, sam, tlmn — 4 hàm lệnh mỏng gọi sang jt-games.
//!
//! Quy ước: mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`.
//! Router dựng CmdCtx rồi gọi hàm; nước đi bằng tin nhắn thường
//! (số ô Caro, cụm Nối Từ, mã lá bài...) cũng đi qua đây: router
//! truyền nội dung tin nhắn thường vào `args` (đã tách từ khóa lệnh).
//! Tên người chơi: CmdCtx hiện chỉ có `uid_from` nên tên hiển thị
//! tạm dùng uid (router bổ sung dName sau — xem báo cáo).
//!
//! CHƯA nối: canvas (gửi text thay cho card ảnh), ví xu thật (settlement
//! tính sổ vào ví trong bộ nhớ `MemTlmnWallet`, chưa trừ/cộng ví Users thật),
//! BXH Sâm (JS cũng không có lệnh bxh cho Sâm), cờ bật/tắt game theo nhóm
//! (cần thêm field vào ThreadData), hẹn giờ hết lượt (jt-games chỉ giữ
//! deadline; router hẹn giờ rồi gọi `*_timeout_*`), tra nghĩa từ điển
//! Nối Từ online, Ghép Chữ (`nt gc`), `nt check/words` (handler trả câu
//! báo chưa port — xem các nhánh của nó).

use crate::{CmdCtx, CmdReply};
use jt_games::caro;
use jt_games::caro_cmd;
use jt_games::noitu_cmd;
use jt_games::sam_cmd;
use jt_games::tlmn_cmd;
use jt_games::{games, now_ms};

fn is_admin(ctx: &CmdCtx<'_>) -> bool {
    ctx.config.admin_bot.iter().any(|u| u == ctx.uid_from)
}

fn text(msg: String) -> CmdReply {
    CmdReply::Text(msg)
}

/// Gửi bài riêng cho 1 người chơi (Zalo DM). Trả false khi không gửi được.
async fn send_private_hand(ctx: &CmdCtx<'_>, uid: &str, msg: &str) -> bool {
    let Some(bot) = ctx.bot else { return false };
    bot.send_message(uid, msg, false).await.is_ok()
}

// ── Caro ────────────────────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/caro` là
// `jt-games::caro_cmd::CaroHandler` (port từ plugins/commands/caro.js:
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
// - Hẹn giờ thật: effect ScheduleTurn/ScheduleLobby chỉ ghi deadline
//   vào store (như `caro_arm_turn` trước đây); router hẹn giờ rồi gọi
//   timeout sau.
// - Tên hiển thị người chơi tạm dùng uid (CmdCtx chưa có dName).

/// Áp dụng effect của `CaroOutput` vào store toàn cục (đường adapter).
/// - ScheduleTurn/ScheduleLobby: chỉ ghi deadline vào store.
/// - CancelLobby: không cần làm gì — `join` đã chuyển phòng sang
///   Active nên ticket lobby cũ tự vô hiệu (`expire_lobby` chỉ nhận
///   phòng Waiting).
/// - FinishGame: xóa session khỏi store.
/// - SetGameEnabled: không áp dụng được (ThreadData chưa có cờ).
fn caro_apply_effects(store: &mut caro::CaroStore, effects: &[caro_cmd::CaroEffect], thread_id: &str) {
    for effect in effects {
        match effect {
            caro_cmd::CaroEffect::ScheduleTurn(_) => {
                store.schedule_turn_timeout(thread_id);
            }
            caro_cmd::CaroEffect::ScheduleLobby(_) => {
                store.schedule_lobby_timeout(thread_id);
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
    let mut handler = caro_cmd::caro_handler().lock().expect("caro handler lock");
    let mut stats = caro_cmd::mem_user_stats().lock().expect("caro stats lock");
    let mut g = games().lock().expect("games lock");
    let out = handler.handle_command(&mut g.caro, &mut *stats, input);
    caro_apply_effects(&mut g.caro, &out.effects, ctx.thread_id);
    if out.replies.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    let joined = out
        .replies
        .iter()
        .map(|r| r.fallback_text())
        .collect::<Vec<_>>()
        .join("\n");
    text(joined)
}


// ── Nối Từ ──────────────────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/nt` là
// `jt-games::noitu_cmd::NoituHandler` (port từ plugins/commands/noitu.js:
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
// - Hẹn giờ thật: effect ScheduleSoloTurn/ScheduleQuickExpiry chỉ ghi
//   deadline vào store (handler đã gọi `begin_solo_turn` / `QuickStore::start`
//   nên deadline đã có sẵn trong store); router hẹn giờ rồi gọi
//   `handle_solo_timeout` / `handle_quick_timeout` sau.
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
/// - ScheduleSoloTurn/ScheduleQuickExpiry: deadline đã được handler ghi vào
///   store (`begin_solo_turn` / `QuickStore::start` + `submit`) nên không cần
///   làm gì thêm — router hẹn giờ rồi gọi timeout sau.
/// - CancelSoloTurn/CancelQuickExpiry: không có timer thật ở đường này.
/// - SetGameEnabled: không áp dụng được (ThreadData chưa có cờ).
fn noitu_apply_effects(effects: &[noitu_cmd::NoituEffect]) {
    for effect in effects {
        match effect {
            noitu_cmd::NoituEffect::ScheduleSoloTurn { .. }
            | noitu_cmd::NoituEffect::ScheduleQuickExpiry { .. }
            | noitu_cmd::NoituEffect::CancelSoloTurn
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
        let mut handler = noitu_cmd::noitu_handler().lock().expect("noitu handler lock");
        let mut stats = noitu_cmd::mem_noitu_stats().lock().expect("noitu stats lock");
        let mut g = games().lock().expect("games lock");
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
    noitu_apply_effects(&out.effects);
    if out.replies.is_empty() {
        // JS `return false` — lệnh không làm gì thì không gửi gì.
        return CmdReply::None;
    }
    text(out.joined_text())
}

// ── Sâm Lốc ─────────────────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/sam` là
// `jt-games::sam_cmd::SamHandler` (port từ plugins/commands/sam.js).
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
// - Hẹn giờ thật: effect ScheduleTurn chỉ ghi deadline vào room (engine đã
//   ghi khi chia/đánh bài); router hẹn giờ rồi gọi `handle_turn_timeout` sau.
// - Ví xu thật: settlement tính sổ vào ví trong bộ nhớ, chưa trừ/cộng ví
//   Users thật; BXH Sâm chưa có (JS cũng không có lệnh bxh cho Sâm).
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
/// - ScheduleTurn/CancelTurn: deadline đã nằm trong room; router hẹn giờ sau.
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
                games().lock().expect("games lock").sam.remove(ctx.thread_id);
            }
            sam_cmd::SamEffect::ScheduleTurn { .. } | sam_cmd::SamEffect::CancelTurn => {}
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
        let mut handler = sam_cmd::sam_handler().lock().expect("sam handler lock");
        let mut wallet = tlmn_cmd::mem_tlmn_wallet().lock().expect("sam wallet lock");
        let mut g = games().lock().expect("games lock");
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
    if msg.is_empty() {
        return CmdReply::None;
    }
    text(msg)
}

// ── Tiến Lên Miền Nam ───────────────────────────────────────
//
// Chủ sở hữu duy nhất của logic `/tlmn` là
// `jt-games::tlmn_cmd::TlmnHandler` (port từ plugins/commands/tlmn.js).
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
// - Hẹn giờ thật: effect ScheduleTurn chỉ ghi deadline vào room (engine đã
//   ghi khi chia/đánh bài); router hẹn giờ rồi gọi `handle_turn_timeout` sau.
// - Ví xu thật: pay/nap/bxh/cược tính sổ vào ví trong bộ nhớ, chưa trừ/cộng
//   ví Users thật.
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
/// - ScheduleTurn/CancelTurn: deadline đã nằm trong room; router hẹn giờ sau.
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
                games().lock().expect("games lock").tlmn.remove(ctx.thread_id);
            }
            tlmn_cmd::TlmnEffect::ScheduleTurn { .. } | tlmn_cmd::TlmnEffect::CancelTurn => {}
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
        let mut handler = tlmn_cmd::tlmn_handler().lock().expect("tlmn handler lock");
        let mut wallet = tlmn_cmd::mem_tlmn_wallet().lock().expect("tlmn wallet lock");
        let mut g = games().lock().expect("games lock");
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
        let mut config = jt_config::Config::default();
        if admin {
            config.admin_bot = vec![uid.to_string()];
        }
        let config = Box::leak(Box::new(config));
        let thread_store = Box::leak(Box::new(jt_store::ThreadStore {
            store: jt_store::Store::new_json("/tmp/jt-fun-test-store.json"),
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
        let t = reply_text(noitu(&ctx).await);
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
}
