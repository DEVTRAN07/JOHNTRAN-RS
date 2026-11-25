//! Nhóm game: caro, noitu, sam, tlmn — 4 hàm lệnh mỏng gọi sang jt-games.
//!
//! Quy ước: mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`.
//! Router dựng CmdCtx rồi gọi hàm; nước đi bằng tin nhắn thường
//! (số ô Caro, cụm Nối Từ, mã lá bài...) cũng đi qua đây: router
//! truyền nội dung tin nhắn thường vào `args` (đã tách từ khóa lệnh).
//! Tên người chơi: CmdCtx hiện chỉ có `uid_from` nên tên hiển thị
//! tạm dùng uid (router bổ sung dName sau — xem báo cáo).
//!
//! CHƯA nối: canvas (gửi text thay cho card ảnh), ví xu (settlement
//! chỉ tính sổ, chưa trừ/cộng ví thật), BXH + điểm sao (cần Users
//! store), cờ bật/tắt game theo nhóm (cần thêm field vào ThreadData),
//! hẹn giờ hết lượt (jt-games chỉ giữ deadline + ticket; router hẹn
//! giờ rồi gọi `*_timeout_*`), tra nghĩa từ điển Nối Từ online,
//! Ghép Chữ (`nt gc`), `nt check/words`, `tlmn pay/nap`.

use crate::{CmdCtx, CmdReply};
use jt_games::caro;
use jt_games::noitu;
use jt_games::sam;
use jt_games::tlmn;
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

fn caro_help(prefix: &str) -> String {
    [
        "⚔️ GAME CỜ CARO 16×16",
        "",
        "🎮 CHẾ ĐỘ CHƠI",
        &format!("Gõ {prefix}caro để mở menu chọn nhanh:"),
        "• Gửi 1 / chọn 1 — Đấu Bot AI (Solo).",
        "• Gửi 2 / chọn 2 — Tạo phòng PvP.",
        &format!("{prefix}caro solo [x/o] [truoc/sau] — Đấu Bot AI"),
        &format!("{prefix}caro pvp [x/o] — Tạo phòng 2 người"),
        &format!("join caro hoặc {prefix}caro join — Tham gia phòng PvP"),
        "",
        "🎯 CÁCH ĐÁNH",
        "• Bàn cờ có 256 ô, đánh bằng cách gửi số ô đang hiển thị (001–256).",
        "• Năm quân liên tiếp theo hàng, cột hoặc đường chéo sẽ thắng.",
        "• Mỗi lượt có 60 giây; quá giờ sẽ bị xử thua.",
        "• Solo mặc định bạn cầm X và đi trước. truoc/sau chọn người đi trước; x/o chọn quân.",
        "",
        "⚙️ LỆNH TRONG VÁN",
        "lose — Đầu hàng • leave — Rời phòng • stop — Hủy ván",
        &format!("{prefix}caro board — Xem lại bàn cờ"),
        "",
        "🏆 XẾP HẠNG",
        &format!("{prefix}caro bxh [all/solo/pvp] [tháng hoặc YYYY-MM]"),
        &format!("{prefix}caro reset [solo/pvp] [all] — Admin đặt lại điểm"),
        "",
        "👑 ADMIN",
        &format!("{prefix}caro on | off — Bật/tắt Caro trong nhóm hiện tại"),
        "",
        &format!("👉 Gõ {prefix}caro solo hoặc {prefix}caro pvp để bắt đầu!"),
    ]
    .join("\n")
}

fn caro_mode_menu(prefix: &str) -> String {
    [
        "⚔️ CARO 16×16 · CHỌN CHẾ ĐỘ",
        "",
        "1️⃣ ĐẤU VỚI AI — Solo, đánh luân phiên với Bot.",
        "2️⃣ ĐẤU PvP — Tạo phòng để người khác tham gia.",
        "",
        "👉 Gửi 1 hoặc “chọn 1” để đấu AI.",
        "👉 Gửi 2 hoặc “chọn 2” để tạo phòng PvP.",
        "",
        &format!("Lệnh nhanh: {prefix}caro solo | {prefix}caro pvp"),
        "⏳ Lựa chọn có hiệu lực trong 55 giây.",
    ]
    .join("\n")
}

/// Kết quả ván Caro: tiêu đề + lý do + dòng điểm.
/// Điểm sao/BXH cần Users store — CHƯA nối nên chỉ báo thắng/thua/hòa.
fn caro_settle_text(session: &caro::CaroSession, winner_symbol: Option<char>, draw: bool, reason: &str) -> String {
    let title = if draw {
        "🤝 VÁN CARO HÒA!".to_string()
    } else if reason == "timeout" {
        format!("⏰ HẾT GIỜ — {} THẮNG!", session.player(winner_symbol.unwrap_or('X')).map(|p| p.name.clone()).unwrap_or_else(|| "Đối thủ".to_string()))
    } else {
        format!("🏆 {} THẮNG!", session.player(winner_symbol.unwrap_or('X')).map(|p| p.name.clone()).unwrap_or_else(|| "Người chơi".to_string()))
    };
    let reason_line = match reason {
        "timeout" => "Người chơi đến lượt đã quá 60 giây.",
        "resign" => "Đối phương đã đầu hàng.",
        "leave" => "Đối phương đã rời phòng.",
        _ => "",
    };
    let mut lines = vec![
        "⚔️ KẾT THÚC VÁN CARO".to_string(),
        title,
        reason_line.to_string(),
        "Điểm sao/BXH Caro chưa đồng bộ (cần Users store — xem báo cáo).".to_string(),
        "Gõ !caro solo hoặc !caro pvp để chơi ván mới.".to_string(),
    ];
    lines.retain(|l| !l.is_empty());
    lines.join("\n")
}

/// Sau mỗi nước đi: hẹn giờ lượt 60s (router kích hoạt khi hết giờ).
fn caro_arm_turn(thread_id: &str) {
    if let Ok(mut g) = games().lock() {
        g.caro.schedule_turn_timeout(thread_id);
    }
}

async fn caro_after_move(ctx: &CmdCtx<'_>, mut outcome: caro::MoveOutcome) -> CmdReply {
    // Solo: tới lượt Bot thì Bot đánh ngay (tối đa 1 nước Bot mỗi lượt người).
    loop {
        let session = outcome.session.clone();
        if outcome.finished {
            let winner = outcome.winner_symbol;
            let mut g = games().lock().expect("games lock");
            g.caro.finish(ctx.thread_id);
            drop(g);
            return text(format!(
                "{}\n{}",
                caro::board_message(&session, "⚔️ KẾT THÚC VÁN CARO"),
                caro_settle_text(&session, winner, outcome.draw, "")
            ));
        }
        if session.mode == caro::Mode::Solo
            && session.turn_player().is_some_and(|p| p.kind == caro::PlayerKind::Bot)
        {
            let bot_outcome = {
                let mut g = games().lock().expect("games lock");
                g.caro.bot_move(ctx.thread_id)
            };
            match bot_outcome {
                Ok(next) => {
                    outcome = next;
                    continue;
                }
                Err(_) => return text("⚠️ Bot AI không đánh được nước này.".to_string()),
            }
        }
        break;
    }
    caro_arm_turn(ctx.thread_id);
    let session = outcome.session.clone();
    text(caro::board_message(
        &games().lock().expect("games lock").caro.get(ctx.thread_id).unwrap_or(session),
        "⚔️ CẬP NHẬT BÀN CỜ CARO",
    ))
}

pub async fn caro(ctx: &CmdCtx<'_>) -> CmdReply {
    let prefix = ctx.config.prefix.clone();
    let args: Vec<String> = ctx.args.iter().map(|a| a.to_lowercase()).collect();
    let action = args.first().cloned().unwrap_or_default();
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };

    // Tin nhắn thường "1"/"2"/"chọn 1" mở chế độ (router truyền vào args).
    let mode_choice = match action.as_str() {
        "1" | "chọn 1" | "chon 1" => Some("solo"),
        "2" | "chọn 2" | "chon 2" => Some("pvp"),
        _ => None,
    };
    // Tin nhắn thường "1"/"2"/"chọn 1" mở chế độ khi chưa có ván;
    // khi ván đang chạy thì "1".."256" là số ô.
    let active_now = games().lock().expect("games lock").caro.get(ctx.thread_id)
        .is_some_and(|s| s.status != caro::Status::Ended);
    if !active_now {
        if let Some(mode) = mode_choice {
            // Rơi xuống nhánh solo/pvp bên dưới.
            let mut args2 = vec![mode.to_string()];
            args2.extend(rest.iter().cloned());
            return caro_mode_start(ctx, &args2).await;
        }
    }
    // Số ô 001–256 trong lúc ván đang chạy → đánh luôn.
    if let Ok(cell) = action.parse::<u32>() {
        if (1..=256).contains(&cell) {
            let result = {
                let mut g = games().lock().expect("games lock");
                g.caro.play_move(ctx.thread_id, ctx.uid_from, cell)
            };
            return match result {
                Ok(outcome) => caro_after_move(ctx, outcome).await,
                Err(code) => text(match code {
                    "NOT_TURN" => "⏳ Chưa đến lượt bạn.".to_string(),
                    "OUT_OF_RANGE" => "⚠️ Ô không hợp lệ. Hãy nhập số từ 001 đến 256.".to_string(),
                    "OCCUPIED" => "♻️ Ô này đã có quân. Hãy chọn ô khác.".to_string(),
                    "NOT_PLAYER" => "⚠️ Bạn không tham gia ván Caro này.".to_string(),
                    _ => "⚠️ Ván Caro đã kết thúc.".to_string(),
                }),
            };
        }
    }

    if args.is_empty() {
        let current = games().lock().expect("games lock").caro.get(ctx.thread_id);
        if let Some(session) = current.filter(|s| s.status != caro::Status::Ended) {
            return text(caro::board_message(&session, "⚔️ BÀN CỜ CARO HIỆN TẠI"));
        }
        return text(caro_mode_menu(&prefix));
    }

    if action == "help" {
        return text(caro_help(&prefix));
    }
    if action == "board" || action == "status" {
        return match games().lock().expect("games lock").caro.get(ctx.thread_id) {
            Some(session) => text(caro::board_message(&session, "⚔️ BÀN CỜ CARO HIỆN TẠI")),
            None => text("⚠️ Nhóm hiện không có ván Caro.".to_string()),
        };
    }
    if action == "join" || action == "join caro" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.caro.join(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match result {
            Ok((session, player)) => {
                caro_arm_turn(ctx.thread_id);
                text(format!(
                    "{}\n✅ {} đã vào phòng và cầm quân {}.",
                    caro::board_message(&session, "⚔️ BẮT ĐẦU VÁN CARO PvP"),
                    player.name,
                    if session.players[0].as_ref().is_some_and(|p| p.uid == player.uid) { "X" } else { "O" }
                ))
            }
            Err(code) => text(match code {
                "NO_GAME" => "⚠️ Chưa có phòng Caro. Gõ !caro pvp để tạo phòng.".to_string(),
                "NOT_WAITING" => "⚠️ Phòng Caro không còn chờ người tham gia.".to_string(),
                "OWNER_CANNOT_JOIN" => "⚠️ Bạn là chủ phòng; hãy chờ người chơi khác tham gia.".to_string(),
                "FULL" => "⚠️ Phòng Caro đã đủ 2 người.".to_string(),
                _ => "⚠️ Không thể tham gia phòng Caro.".to_string(),
            }),
        };
    }
    if action == "lose" || action == "leave" || action == "stop" {
        if action == "stop" {
            let session = games().lock().expect("games lock").caro.get(ctx.thread_id);
            let Some(session) = session else {
                return text("⚠️ Không có ván Caro đang chạy.".to_string());
            };
            if session.owner_id != ctx.uid_from && !is_admin(ctx) {
                return text("⛔ Chỉ chủ phòng hoặc Admin mới được hủy ván.".to_string());
            }
            let mut g = games().lock().expect("games lock");
            let stopped = g.caro.stop(ctx.thread_id);
            g.caro.finish(ctx.thread_id);
            return match stopped {
                Some(s) => text(format!("{}\n🛑 Chủ phòng/Admin đã hủy ván.\nKhông cộng/trừ sao.", caro::board_message(&s, "⚔️ CARO ĐÃ HỦY"))),
                None => text("⚠️ Không có ván Caro đang chạy.".to_string()),
            };
        }
        if action == "lose" {
            let result = {
                let mut g = games().lock().expect("games lock");
                g.caro.resign(ctx.thread_id, ctx.uid_from)
            };
            return match result {
                Ok(end) => {
                    let mut g = games().lock().expect("games lock");
                    g.caro.finish(ctx.thread_id);
                    drop(g);
                    text(format!(
                        "{}\n{}",
                        caro::board_message(&end.session, "⚔️ KẾT THÚC VÁN CARO"),
                        caro_settle_text(&end.session, Some(end.winner_symbol), false, "resign")
                    ))
                }
                Err(_) => text("⚠️ Không có ván Caro đang chạy.".to_string()),
            };
        }
        // leave
        let result = {
            let mut g = games().lock().expect("games lock");
            g.caro.leave(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                if outcome.cancelled {
                    let mut g = games().lock().expect("games lock");
                    g.caro.finish(ctx.thread_id);
                    text(format!(
                        "{}\n👋 Chủ phòng đã rời phòng chờ.\nVán đã hủy, không cộng/trừ sao.",
                        caro::board_message(&outcome.session, "⚔️ PHÒNG CARO ĐÃ HỦY")
                    ))
                } else if let Some(end) = outcome.end {
                    let mut g = games().lock().expect("games lock");
                    g.caro.finish(ctx.thread_id);
                    drop(g);
                    text(format!(
                        "{}\n{}",
                        caro::board_message(&end.session, "⚔️ KẾT THÚC VÁN CARO"),
                        caro_settle_text(&end.session, Some(end.winner_symbol), false, "leave")
                    ))
                } else {
                    text("⚠️ Bạn không ở trong phòng Caro này.".to_string())
                }
            }
            Err(_) => text("⚠️ Bạn không ở trong phòng Caro này.".to_string()),
        };
    }
    if action == "on" || action == "off" {
        if !is_admin(ctx) {
            return text("⛔ Chỉ Admin bot mới được bật/tắt Game Caro.".to_string());
        }
        return text("⚠️ Chưa lưu được cài đặt Caro: ThreadData chưa có cờ caro_enabled (cần thêm field — xem báo cáo).".to_string());
    }
    if action == "bxh" || action == "rank" {
        return text("🏆 BXH Caro chưa khả dụng: cần Users store để đọc điểm (xem báo cáo).".to_string());
    }
    if action == "reset" {
        if !is_admin(ctx) {
            return text("⛔ Chỉ Admin bot mới được reset BXH Caro.".to_string());
        }
        return text("⚠️ Reset BXH Caro chưa khả dụng: cần Users store (xem báo cáo).".to_string());
    }

    let mode = mode_choice.or(match action.as_str() {
        "solo" | "pvp" => Some(action.as_str()),
        _ => None,
    });
    if let Some(mode) = mode {
        let mut args2 = vec![mode.to_string()];
        args2.extend(rest.iter().cloned());
        return caro_mode_start(ctx, &args2).await;
    }

    text(caro_help(&prefix))
}

/// Mở ván Caro solo/pvp. `args[0]` = "solo"|"pvp", còn lại là x/o, truoc/sau.
async fn caro_mode_start(ctx: &CmdCtx<'_>, args: &[String]) -> CmdReply {
    let mode = args.first().map(|s| s.as_str()).unwrap_or("");
    let rest = &args[1..];
    {
        if mode == "solo" {
            let symbol = if rest.contains(&"o".to_string()) { 'O' } else { 'X' };
            let order = if rest.contains(&"sau".to_string()) {
                Some(false)
            } else if rest.iter().any(|r| r == "truoc" || r == "trước") {
                Some(true)
            } else {
                None
            };
            let human_first = order.unwrap_or(symbol == 'X');
            let result = {
                let mut g = games().lock().expect("games lock");
                g.caro.start_solo(ctx.thread_id, ctx.uid_from, ctx.uid_from, symbol, human_first)
            };
            return match result {
                Ok(session) => {
                    let opening = format!("✅ Bạn cầm quân {symbol}; {}.", if human_first { "bạn đi trước" } else { "Bot AI đi trước" });
                    if !human_first {
                        let bot_outcome = {
                            let mut g = games().lock().expect("games lock");
                            g.caro.bot_move(ctx.thread_id)
                        };
                        match bot_outcome {
                            Ok(bot_outcome) => {
                                let cell = bot_outcome.cell;
                                let mut reply = caro_after_move(ctx, bot_outcome).await;
                                if let CmdReply::Text(t) = &mut reply {
                                    *t = format!("🤖 Bot AI đã đánh ô {cell}.\n{t}");
                                }
                                return reply;
                            }
                            Err(_) => return text("⚠️ Bot AI không đánh được nước mở đầu.".to_string()),
                        }
                    }
                    caro_arm_turn(ctx.thread_id);
                    text(format!(
                        "{}\n{opening}",
                        caro::board_message(&session, "⚔️ BẮT ĐẦU CARO SOLO")
                    ))
                }
                Err(_) => text("⚠️ Nhóm đang có ván Caro. Gõ board để xem hoặc stop để hủy.".to_string()),
            };
        }
        // pvp
        let symbol = if rest.contains(&"o".to_string()) { 'O' } else { 'X' };
        let result = {
            let mut g = games().lock().expect("games lock");
            g.caro.start_pvp(ctx.thread_id, ctx.uid_from, ctx.uid_from, symbol)
        };
        return match result {
            Ok(session) => {
                {
                    let mut g = games().lock().expect("games lock");
                    g.caro.schedule_lobby_timeout(ctx.thread_id);
                }
                let guest = if symbol == 'X' { 'O' } else { 'X' };
                text(format!(
                    "{}\n👤 {}: quân {symbol}\n🕹️ Đang chờ người chơi thứ hai (quân {guest}).\n👉 Người khác gõ join caro hoặc !caro join để tham gia.\n⏳ Phòng tự hủy sau 5 phút nếu không có người tham gia.",
                    caro::board_message(&session, "⚔️ ĐÃ TẠO PHÒNG CARO PvP"),
                    ctx.uid_from
                ))
            }
            Err(_) => text("⚠️ Nhóm đang có ván Caro. Gõ board để xem hoặc stop để hủy.".to_string()),
        }
    }
    text("⚠️ Chế độ Caro không hợp lệ.".to_string())
}

// ── Nối Từ ──────────────────────────────────────────────────

fn noitu_help(prefix: &str) -> String {
    [
        "📖 NỐI TỪ TIẾNG VIỆT - ĐẠI CHIẾN TỪ VỰNG",
        "",
        "🕹️ Chế độ chơi:",
        &format!("➜ {prefix}nt go : Đấu Solo với Bot (thắng bot +5⭐)"),
        &format!("➜ {prefix}nt classic : Nối Từ theo lượt nhiều người"),
        &format!("➜ {prefix}nt q : Nối từ tốc độ 60s (đúng +1s, sai -5s)"),
        &format!("➜ {prefix}nt room : Mở phòng đấu nhóm nhiều người (PVP)"),
        "",
        "👥 Phòng đấu nhóm:",
        &format!("➜ {prefix}nt join <mã> : Vào phòng chờ (Ví dụ: {prefix}nt join A1B2)"),
        &format!("➜ {prefix}nt start : Chủ phòng bắt đầu ván (từ 2 người)"),
        &format!("➜ {prefix}nt leave / stop : Rời phòng hoặc hủy ván"),
        "",
        "🏆 Xếp hạng & tiện ích:",
        &format!("➜ {prefix}nt bxh [solo | classic | q | room | all] [YYYY-MM] : Bảng vàng cao thủ"),
        "",
        "🖥️ Quản trị:",
        &format!("➜ {prefix}nt on / off : Bật hoặc Tắt game"),
        &format!("➜ {prefix}nt reset [solo | classic | q | room | all] : Reset BXH theo chế độ"),
        "",
        &format!("👉 Gõ {prefix}nt go hoặc {prefix}nt classic để chơi ngay!"),
    ]
    .join("\n")
}

fn noitu_current_line(session: &noitu::NoituSession) -> String {
    match session.current_player() {
        Some(p) => format!("🎯 Lượt tiếp theo: {}.", p.name),
        None => String::new(),
    }
}

/// Bot solo trả lời sau nước đúng của người chơi.
async fn noitu_solo_bot_turn(ctx: &CmdCtx<'_>) -> CmdReply {
    let session = games().lock().expect("games lock").noitu.get(ctx.thread_id);
    let Some(session) = session else {
        return text("⚠️ Ván Solo đã kết thúc.".to_string());
    };
    if session.mode != noitu::NoituMode::SoloBot || session.status != noitu::NoituStatus::Active {
        return text("⚠️ Ván Solo đã kết thúc.".to_string());
    }
    let Some(reply) = noitu::NoituStore::bot_reply(&session) else {
        let finished = {
            let mut g = games().lock().expect("games lock");
            g.noitu.finish_solo(ctx.thread_id, noitu::SoloOutcome::AiWin)
        };
        return match finished {
            Some(f) => text(format!(
                "🏆 BẠN ĐÃ THẮNG JOHNTRAN AI!\n🤖 AI không tìm được cụm từ có nghĩa bắt đầu bằng tiếng **{}**.\n⭐ Thưởng: +5⭐ (điểm sẽ đồng bộ khi Users store được nối).\n⭐ Ván này bạn được **{}⭐**.",
                session.current.last, f.score
            )),
            None => text("⚠️ Ván Solo đã kết thúc.".to_string()),
        };
    };
    let played = {
        let mut g = games().lock().expect("games lock");
        g.noitu.bot_play(ctx.thread_id, &reply)
    };
    match played {
        Ok(result) => {
            {
                let mut g = games().lock().expect("games lock");
                g.noitu.begin_solo_turn(ctx.thread_id, now_ms());
            }
            text(format!(
                "🤖 JOHNTRAN AI: **{}**\n\n👉 Đến lượt bạn, hãy nối từ bắt đầu bằng **{}**.\n⏱️ Còn **60 giây**.\n✅ Đúng **+1⭐** | ❌ Sai **3 lần thì thua**. Gõ **lose** để chịu thua.",
                result.phrase.display, result.phrase.last
            ))
        }
        Err(_) => text("🏆 AI gặp lỗi nối từ. Bạn thắng ván này và được +5⭐!".to_string()),
    }
}

/// Kiểm tra hết giờ lượt solo trước khi xử lý nước đi.
fn noitu_solo_timeout_check(ctx: &CmdCtx<'_>) -> Option<CmdReply> {
    let expired = games().lock().expect("games lock").noitu.solo_turn_expired(ctx.thread_id, now_ms());
    if !expired {
        return None;
    }
    let finished = {
        let mut g = games().lock().expect("games lock");
        g.noitu.finish_solo(ctx.thread_id, noitu::SoloOutcome::Timeout)
    };
    finished.map(|f| {
        text(format!(
            "⏱️ Hết giờ! **-0⭐** phạt.\n🏁 Ván Nối Từ Solo đã kết thúc.\n⭐ Ván này bạn được **{}⭐**.",
            f.score
        ))
    })
}

pub async fn noitu(ctx: &CmdCtx<'_>) -> CmdReply {
    let prefix = ctx.config.prefix.clone();
    let args: Vec<String> = ctx.args.iter().map(|a| a.to_lowercase()).collect();
    let action = args.first().cloned().unwrap_or_default();

    if args.is_empty() || action == "help" {
        return text(noitu_help(&prefix));
    }
    if action == "gc" {
        return text("⚠️ Ghép Chữ (nt gc) chưa được port trong đợt này (xem báo cáo).".to_string());
    }
    if action == "check" || action == "words" {
        return text("⚠️ Tra cứu từ điển (nt check/words) cần API từ điển online, chưa được port (xem báo cáo).".to_string());
    }
    if action == "bxh" || action == "rank" {
        return text("🏆 BXH Nối Từ chưa khả dụng: cần Users store để đọc điểm (xem báo cáo).".to_string());
    }
    if action == "reset" {
        if !is_admin(ctx) {
            return text("⛔ Chỉ Admin bot mới được reset BXH Nối Từ.".to_string());
        }
        return text("⚠️ Reset BXH Nối Từ chưa khả dụng: cần Users store (xem báo cáo).".to_string());
    }
    if action == "on" || action == "off" {
        if !is_admin(ctx) {
            return text("⛔ Chỉ Admin bot mới được bật/tắt Nối Từ.".to_string());
        }
        return text("⚠️ Chưa lưu được trạng thái Nối Từ: ThreadData chưa có cờ noitu_enabled (cần thêm field — xem báo cáo).".to_string());
    }

    // Solo với Bot.
    if action == "go" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu.create_solo(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match result {
            Ok(session) => {
                {
                    let mut g = games().lock().expect("games lock");
                    g.noitu.begin_solo_turn(ctx.thread_id, now_ms());
                }
                text(format!(
                    "🎮 VÁN MỚI NỐI TỪ CÙNG BOT!\n\n🔤 Từ khởi đầu: **{}**\n\n👉 Bạn ghép tiếp từ bắt đầu bằng **{}** nhé!\n⏱️ Bạn có **60 giây** cho mỗi lượt.\n✅ Đúng **+1⭐** | ❌ Sai **3 lần thì thua**.\n🏳️ Gõ **lose** để chịu thua bất cứ lúc nào.",
                    session.current.display, session.current.last
                ))
            }
            Err(_) => text("⚠️ Nhóm đang có ván Nối Từ. Hãy kết thúc ván hiện tại trước.".to_string()),
        };
    }
    if action == "classic" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu.start(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match result {
            Ok(session) => text(format!(
                "🔗 ĐÃ BẮT ĐẦU GAME NỐI TỪ\n\n🧩 Từ mở màn: {}\n👥 Người chơi: 1\n👉 Chủ ván nhập cụm từ bắt đầu bằng tiếng cuối của từ mở màn.\n📌 Gõ {prefix}nt join để những người khác tham gia.",
                session.current.display
            )),
            Err(_) => text("⚠️ Nhóm đang có ván Nối Từ. Gõ join để vào lượt.".to_string()),
        };
    }
    // Tốc độ 60s.
    if action == "q" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu_quick.start(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match result {
            Ok(session) => text(format!(
                "⚡ NỐI TỪ TỐC ĐỘ — 60 GIÂY\n🧩 Từ mở màn: {}\n👉 Trả lời trực tiếp bằng cụm 2–4 tiếng, bắt đầu bằng tiếng cuối của cụm hiện tại.\n✅ Đúng: +1 điểm, +1 giây · ❌ Sai: -5 giây.\n🛑 Gõ stop để kết thúc. Chỉ người mở ván được trả lời.",
                session.current.display
            )),
            Err(_) => text("⚠️ Nhóm đang có ván Nối Từ Tốc Độ.".to_string()),
        };
    }
    // Phòng PvP.
    if action == "room" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu_rooms.create(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match result {
            Ok(room) => text(format!(
                "🏠 PHÒNG NỐI TỪ PvP ĐÃ TẠO\n🔑 Mã phòng: {}\n👑 Chủ phòng: {}\n👥 Người chơi: 1/{}\n\n👉 Thành viên nhập /nt join {} để tham gia.\n▶️ Chủ phòng nhập /nt start khi có ít nhất 2 người.",
                room.code, room.owner_name, noitu::ROOM_MAX_PLAYERS, room.code
            )),
            Err(code) => {
                if code == "ROOM_EXISTS" {
                    let room = games().lock().expect("games lock").noitu_rooms.get(ctx.thread_id);
                    if let Some(room) = room {
                        return text(format!(
                            "⚠️ Phòng đã tồn tại: {} · {}/{} người. Gõ /nt join {} để tham gia.",
                            room.code,
                            room.players.len(),
                            noitu::ROOM_MAX_PLAYERS,
                            room.code
                        ));
                    }
                }
                text("⚠️ Không thể tạo phòng Nối Từ.".to_string())
            }
        };
    }
    if action == "start" {
        let room = games().lock().expect("games lock").noitu_rooms.get(ctx.thread_id);
        if room.as_ref().is_some_and(|r| r.status == noitu::RoomStatus::Waiting) {
            let result = {
                let mut g = games().lock().expect("games lock");
                g.noitu_rooms.start(ctx.thread_id, ctx.uid_from)
            };
            return match result {
                Ok(room) => {
                    let game = room.game.clone().unwrap_or_else(|| unreachable!());
                    let names = game
                        .players
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("{}. {}", i + 1, p.name))
                        .collect::<Vec<_>>()
                        .join("\n");
                    text(format!(
                        "⚔️ NỐI TỪ PvP — BẮT ĐẦU!\n🔑 Phòng: {}\n👥 Người chơi:\n{}\n\n🧩 Từ mở màn: {}\n👉 Trả lời trực tiếp theo lượt, mỗi cụm gồm 2–4 tiếng.\n{}",
                        room.code,
                        names,
                        game.current.display,
                        noitu_current_line(&game)
                    ))
                }
                Err(code) => text(match code {
                    "NO_ROOM" => "⚠️ Chưa có phòng. Gõ /nt room để tạo phòng.".to_string(),
                    "NOT_OWNER" => "⛔ Chỉ chủ phòng mới được bắt đầu.".to_string(),
                    "NEED_TWO_PLAYERS" => "👥 Cần ít nhất 2 người chơi mới bắt đầu được.".to_string(),
                    _ => "⚠️ Phòng không thể bắt đầu.".to_string(),
                }),
            };
        }
        return text(format!(
            "⚠️ Chưa có phòng PvP đang chờ. Gõ {prefix}nt room để tạo phòng, hoặc {prefix}nt classic để chơi Nối Từ theo lượt."
        ));
    }
    if action == "join" {
        if let Some(code) = args.get(1) {
            let result = {
                let mut g = games().lock().expect("games lock");
                g.noitu_rooms.join(ctx.thread_id, code, ctx.uid_from, ctx.uid_from)
            };
            return match result {
                Ok((room, player)) => text(format!(
                    "✅ {} đã tham gia phòng {} ({}/{}).\n👑 Chủ phòng: {}. Gõ /nt start khi đủ người.",
                    player.name,
                    room.code,
                    room.players.len(),
                    noitu::ROOM_MAX_PLAYERS,
                    room.owner_name
                )),
                Err(code) => text(match code {
                    "ROOM_NOT_FOUND" => "⚠️ Không tìm thấy mã phòng.".to_string(),
                    "WRONG_GROUP" => "⚠️ Mã phòng này thuộc nhóm khác.".to_string(),
                    "NOT_WAITING" => "⚠️ Phòng đã bắt đầu hoặc đã đóng.".to_string(),
                    "ALREADY_JOINED" => "Bạn đã ở trong phòng.".to_string(),
                    "FULL" => "⚠️ Phòng đã đủ 8 người.".to_string(),
                    _ => "⚠️ Không thể tham gia phòng.".to_string(),
                }),
            };
        }
        let session = games().lock().expect("games lock").noitu.get(ctx.thread_id);
        if session.as_ref().is_some_and(|s| s.mode == noitu::NoituMode::SoloBot) {
            return text("⚠️ Đây là ván Solo với AI, không nhận thêm người chơi.".to_string());
        }
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu.join(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match result {
            Ok((session, player)) => text(format!(
                "✅ {} đã tham gia. Hiện có {} người chơi.\n{}",
                player.name,
                session.players.len(),
                noitu_current_line(&session)
            )),
            Err(code) => text(match code {
                "NO_GAME" => format!("⚠️ Chưa có ván. Gõ {prefix}nt go để tạo ván."),
                "ALREADY_JOINED" => "Bạn đã ở trong ván.".to_string(),
                _ => "⚠️ Không thể tham gia ván.".to_string(),
            }),
        };
    }
    if action == "leave" {
        // Rời phòng PvP trước.
        if games().lock().expect("games lock").noitu_rooms.get(ctx.thread_id).is_some() {
            let result = {
                let mut g = games().lock().expect("games lock");
                g.noitu_rooms.leave(ctx.thread_id, ctx.uid_from)
            };
            return match result {
                Ok((_, _, game_over)) => {
                    if game_over {
                        text("🏁 Phòng Nối Từ kết thúc vì không còn đủ người chơi.".to_string())
                    } else {
                        text("👋 Đã rời phòng Nối Từ.".to_string())
                    }
                }
                Err(_) => text("⚠️ Bạn không ở trong phòng Nối Từ.".to_string()),
            };
        }
        let session = games().lock().expect("games lock").noitu.get(ctx.thread_id);
        if session.as_ref().is_some_and(|s| s.mode == noitu::NoituMode::SoloBot) {
            let finished = {
                let mut g = games().lock().expect("games lock");
                g.noitu.finish_solo(ctx.thread_id, noitu::SoloOutcome::Stopped)
            };
            return match finished {
                Some(_) => text("👋 Đã kết thúc ván Solo với AI. Không cộng hoặc trừ điểm.".to_string()),
                None => text("⚠️ Ván Solo đã kết thúc hoặc không còn hợp lệ.".to_string()),
            };
        }
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu.leave(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                if outcome.empty {
                    text("👋 Bạn đã rời ván. Ván chơi đã kết thúc vì không còn người chơi.".to_string())
                } else {
                    text(format!("👋 Đã rời ván.\n{}", noitu_current_line(&outcome.session)))
                }
            }
            Err(code) => text(if code == "NO_GAME" {
                "⚠️ Chưa có ván đang chạy.".to_string()
            } else {
                "⚠️ Bạn chưa tham gia ván.".to_string()
            }),
        };
    }
    if action == "pass" || action == "skip" {
        // Phòng PvP trước.
        if games().lock().expect("games lock").noitu_rooms.get(ctx.thread_id).is_some_and(|r| r.status == noitu::RoomStatus::Active) {
            let result = {
                let mut g = games().lock().expect("games lock");
                g.noitu_rooms.pass(ctx.thread_id, ctx.uid_from)
            };
            return match result {
                Ok(outcome) => text(format!("⏭️ Đã bỏ lượt. {}", noitu_current_line(&outcome.session))),
                Err(code) => text(if code == "NOT_TURN" {
                    "⏳ Chưa đến lượt bạn.".to_string()
                } else {
                    "⚠️ Không thể bỏ lượt lúc này.".to_string()
                }),
            };
        }
        let session = games().lock().expect("games lock").noitu.get(ctx.thread_id);
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu.pass(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                if session.as_ref().is_some_and(|s| s.mode == noitu::NoituMode::SoloBot)
                    && outcome.next_player.as_ref().is_some_and(|p| p.uid == "BOT")
                {
                    return noitu_solo_bot_turn(ctx).await;
                }
                text(format!("⏭️ Đã bỏ lượt. {}", noitu_current_line(&outcome.session)))
            }
            Err(code) => text(if code == "NOT_TURN" {
                "⏳ Chưa đến lượt bạn.".to_string()
            } else {
                "⚠️ Bạn chưa tham gia ván.".to_string()
            }),
        };
    }
    if action == "stop" || action == "lose" || action == "thua" {
        // Phòng PvP.
        if let Some(room) = games().lock().expect("games lock").noitu_rooms.get(ctx.thread_id) {
            if room.owner_id != ctx.uid_from && !is_admin(ctx) {
                return text("⛔ Chỉ chủ phòng hoặc Admin mới được hủy phòng.".to_string());
            }
            {
                let mut g = games().lock().expect("games lock");
                g.noitu_rooms.finish(ctx.thread_id);
            }
            return text("🛑 Đã hủy phòng Nối Từ.".to_string());
        }
        // Tốc độ.
        if games().lock().expect("games lock").noitu_quick.is_active(ctx.thread_id) {
            let stopped = {
                let mut g = games().lock().expect("games lock");
                g.noitu_quick.stop(ctx.thread_id, ctx.uid_from)
            };
            return match stopped {
                Some(session) => text(format!(
                    "🛑 Bạn đã kết thúc lượt chơi.\n🏁 KẾT THÚC NỐI TỪ TỐC ĐỘ\n👤 {}\n⭐ Điểm: {}\n✅ Đúng: {} · ❌ Sai: {}",
                    session.player_name, session.score, session.correct, session.wrong
                )),
                None => text("⚠️ Chỉ người mở ván mới được dừng.".to_string()),
            };
        }
        // Solo / classic.
        let session = games().lock().expect("games lock").noitu.get(ctx.thread_id);
        let Some(session) = session else {
            return text("⚠️ Không có ván nào đang chạy.".to_string());
        };
        if action == "lose" || action == "thua" {
            if session.mode == noitu::NoituMode::SoloBot {
                let finished = {
                    let mut g = games().lock().expect("games lock");
                    g.noitu.finish_solo(ctx.thread_id, noitu::SoloOutcome::Forfeit)
                };
                return match finished {
                    Some(f) => text(format!(
                        "❌ 🏳️ Bạn đã chủ động chịu thua.\n🏁 Bạn đã thua ván Nối Từ Solo.\n⭐ Ván này bạn được **{}⭐**.",
                        f.score
                    )),
                    None => text("⚠️ Ván Solo đã kết thúc hoặc không còn hợp lệ.".to_string()),
                };
            }
            return text("⚠️ Chỉ dùng lose trong ván Solo. Dùng stop để dừng ván classic (chủ ván/Admin).".to_string());
        }
        if session.owner_id != ctx.uid_from && !is_admin(ctx) {
            return text("⛔ Chỉ chủ ván hoặc Admin mới được dừng game.".to_string());
        }
        if session.mode == noitu::NoituMode::SoloBot {
            let mut g = games().lock().expect("games lock");
            g.noitu.finish_solo(ctx.thread_id, noitu::SoloOutcome::Stopped);
            return text("🛑 Đã dừng ván Nối Từ Solo. Không cộng thêm điểm thưởng.".to_string());
        }
        {
            let mut g = games().lock().expect("games lock");
            g.noitu.stop(ctx.thread_id);
        }
        return text("🛑 Đã dừng game Nối Từ. Mọi tin nhắn sau đó sẽ được xử lý bình thường.".to_string());
    }

    // ── Nước đi bằng tin nhắn thường (router truyền text vào args) ──
    let input = ctx.args.join(" ");
    if input.is_empty() {
        return text(noitu_help(&prefix));
    }
    // Ván tốc độ.
    if games().lock().expect("games lock").noitu_quick.is_active(ctx.thread_id) {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu_quick.submit(ctx.thread_id, ctx.uid_from, &input, now_ms())
        };
        return match result {
            Ok(submit) => {
                if submit.code == "TIME_UP" {
                    let s = &submit.session;
                    return text(format!(
                        "⌛ Hết giờ!\n🏁 KẾT THÚC NỐI TỪ TỐC ĐỘ\n👤 {}\n⭐ Điểm: {}\n✅ Đúng: {} · ❌ Sai: {}",
                        s.player_name, s.score, s.correct, s.wrong
                    ));
                }
                if submit.ok {
                    let phrase = submit.phrase.clone().unwrap_or_else(|| unreachable!());
                    text(format!(
                        "✅ {} · +{} điểm · +1s\n🧩 Từ tiếp theo phải bắt đầu bằng: {}\n⏱️ Còn {} giây.",
                        phrase.display,
                        submit.score,
                        phrase.last,
                        submit.remaining_ms / 1000
                    ))
                } else {
                    let msg = match submit.code {
                        "WRONG_LINK" => format!("❌ Sai tiếng nối (cần bắt đầu bằng: {}).", submit.expected),
                        "DUPLICATE" => "🔁 Cụm từ đã dùng rồi.".to_string(),
                        _ => "💬 Hãy nhập cụm từ tiếng Việt gồm 2–4 tiếng.".to_string(),
                    };
                    text(format!("{msg} Trừ 5 giây · Còn {} giây.", submit.remaining_ms / 1000))
                }
            }
            Err(_) => text(noitu_help(&prefix)),
        };
    }
    // Phòng PvP.
    if games().lock().expect("games lock").noitu_rooms.get(ctx.thread_id).is_some_and(|r| r.status == noitu::RoomStatus::Active) {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.noitu_rooms.play(ctx.thread_id, ctx.uid_from, &input)
        };
        return match result {
            Ok(outcome) => text(format!(
                "✅ {} · +1 điểm.\n🎯 Đến lượt {}.",
                outcome.phrase.display,
                outcome.next_player.map(|p| p.name).unwrap_or_else(|| "người chơi tiếp theo".to_string())
            )),
            Err(code) => text(match code {
                "NOT_TURN" => "⏳ Chưa đến lượt bạn.".to_string(),
                "WRONG_LINK" => {
                    let expected = games()
                        .lock()
                        .expect("games lock")
                        .noitu_rooms
                        .get(ctx.thread_id)
                        .and_then(|r| r.game.map(|g| g.current.last))
                        .unwrap_or_default();
                    format!("❌ Cụm tiếp theo phải bắt đầu bằng tiếng {expected}.")
                }
                "DUPLICATE" => "🔁 Cụm từ này đã được dùng rồi.".to_string(),
                _ => "💬 Hãy nhập cụm từ tiếng Việt gồm 2–4 tiếng.".to_string(),
            }),
        };
    }
    // Classic / Solo.
    let session = games().lock().expect("games lock").noitu.get(ctx.thread_id);
    let Some(session) = session.filter(|s| s.status == noitu::NoituStatus::Active) else {
        return text(noitu_help(&prefix));
    };
    if !session.is_player(ctx.uid_from) {
        return text(noitu_help(&prefix));
    }
    if session.mode == noitu::NoituMode::SoloBot {
        if session.turn_uid != ctx.uid_from {
            return text("🤖 Đang đến lượt JOHNTRAN AI. Chờ bot nối từ nhé!".to_string());
        }
        if let Some(reply) = noitu_solo_timeout_check(ctx) {
            return reply;
        }
        let prepared = {
            let mut g = games().lock().expect("games lock");
            g.noitu.play(ctx.thread_id, ctx.uid_from, &input)
        };
        return match prepared {
            Ok(outcome) => {
                let _ = outcome;
                noitu_solo_bot_turn(ctx).await
            }
            Err(code) => {
                // Sai → tính 1 lần sai; đủ 3 lần thì thua.
                let mistake = {
                    let mut g = games().lock().expect("games lock");
                    g.noitu.register_solo_mistake(ctx.thread_id)
                };
                let (wrong, lost) = mistake.unwrap_or((0, false));
                if lost {
                    let finished = {
                        let mut g = games().lock().expect("games lock");
                        g.noitu.finish_solo(ctx.thread_id, noitu::SoloOutcome::Loss)
                    };
                    let score = finished.map(|f| f.score).unwrap_or(0);
                    return text(format!(
                        "❌ {} Đã đủ 3 lần sai.\n🏁 Bạn đã thua ván Nối Từ Solo.\n⭐ Ván này bạn được **{score}⭐**.",
                        match code {
                            "WRONG_LINK" => "Cụm từ phải bắt đầu bằng tiếng cuối của cụm trước.",
                            "DUPLICATE" => "Cụm từ này đã được dùng rồi.",
                            _ => "Hãy trả lời bằng một cụm từ tiếng Việt gồm 2–4 tiếng.",
                        }
                    ));
                }
                text(match code {
                    "WRONG_LINK" => {
                        let expected = session.current.last.clone();
                        format!("❌ Cụm từ phải bắt đầu bằng tiếng **{expected}**. Sai **{wrong}/3** lần.")
                    }
                    "DUPLICATE" => format!("❌ Cụm từ này đã được dùng rồi. Sai **{wrong}/3** lần."),
                    _ => format!("💬 Hãy trả lời bằng một cụm từ tiếng Việt gồm 2–4 tiếng. Các cụm từ phải có nghĩa. Sai **{wrong}/3** lần."),
                })
            }
        };
    }
    // Classic.
    let result = {
        let mut g = games().lock().expect("games lock");
        g.noitu.play(ctx.thread_id, ctx.uid_from, &input)
    };
    match result {
        Ok(outcome) => text(format!(
            "✅ {} · +1 điểm. Đến lượt {}!",
            outcome.phrase.display,
            outcome.next_player.map(|p| p.name).unwrap_or_else(|| "người chơi tiếp theo".to_string())
        )),
        Err(code) => text(match code {
            "NOT_TURN" => "⏳ Đang đến lượt người chơi khác. Chờ chút nhé!".to_string(),
            "WRONG_LINK" => format!("❌ Chưa nối đúng. Cụm từ cần bắt đầu bằng: {}.", session.current.last),
            "DUPLICATE" => "🔁 Cụm từ này đã được dùng rồi. Nghĩ cụm khác nhé!".to_string(),
            _ => "💬 Hãy trả lời bằng một cụm từ tiếng Việt gồm 2–4 tiếng.".to_string(),
        }),
    }
}

// ── Sâm Lốc ─────────────────────────────────────────────────

fn sam_help(prefix: &str) -> String {
    [
        "🃏 LỆNH SÂM LỐC",
        &format!("{prefix}sam go — mở bàn • join <mã> — vào bàn"),
        &format!("{prefix}sam cuoc <số> — đặt cược • start — bắt đầu"),
        &format!("{prefix}sam baosam — báo Sâm • pass/bo — bỏ lượt"),
        &format!("{prefix}sam info • leave • stop"),
        "Trong lượt: chon 1,2 • 3b • doi 7 • sam 9 • tuquy 5 • sanh 345",
        "Hướng dẫn luật chi tiết được Bot gửi riêng một lần khi bạn nhận bài lần đầu.",
    ]
    .join("\n")
}

fn sam_settlement_text(room: &sam::SamRoom) -> String {
    let Some(settlement) = &room.settlement else {
        return String::new();
    };
    let mut lines = vec![
        format!("🏁 KẾT QUẢ SÂM LỐC #{}", room.id),
        String::new(),
        format!("💰 MỨC CƯỢC: {} xu", room.stake),
    ];
    for row in &room.results {
        lines.push(if row.2 == 1 {
            format!("👑 THẮNG • {} — còn {} lá", row.1, row.3)
        } else {
            format!("❌ THUA • {} — còn {} lá", row.1, row.3)
        });
    }
    lines.push(String::new());
    for (uid, net) in &settlement.net {
        let name = room.player_name(uid);
        lines.push(format!(
            "{} {} xu • {name}",
            if *net >= 0 { "🟢 +" } else { "🔴 -" },
            net.abs()
        ));
    }
    lines.push(String::new());
    lines.push("Xu ảo sẽ được cộng/trừ khi ví được nối (xem báo cáo).".to_string());
    lines.push("👉 Gõ !sam go để mở bàn Sâm mới.".to_string());
    lines.join("\n")
}

/// Gửi bài riêng cho mọi người trong bàn (sau khi chia / đổi lượt).
async fn sam_deal_hands(ctx: &CmdCtx<'_>, room: &sam::SamRoom) -> Vec<String> {
    let mut failed = Vec::new();
    for p in &room.players {
        let msg = sam::hand_text(room, &p.uid, p.uid == room.turn_uid);
        if !send_private_hand(ctx, &p.uid, &msg).await {
            failed.push(p.name.clone());
        }
    }
    failed
}

async fn sam_finish_reply(ctx: &CmdCtx<'_>, room: sam::SamRoom, notice: &str) -> CmdReply {
    let mut lines = vec![sam::room_caption(&room, notice)];
    if !room.winner_uid.is_empty() {
        let winner = room.player_name(&room.winner_uid);
        let outcome = if room.white_hand.is_some() {
            format!("✨ ĂN TRẮNG: {winner} — {}.", room.white_hand.as_ref().map(|(_, k)| sam::white_hand_label(k)).unwrap_or("Tới trắng"))
        } else if room.sam_status == sam::SamStatus::Success {
            format!("🔥 BÁO SÂM THÀNH CÔNG: {winner} đã về nhất.")
        } else if room.sam_status == sam::SamStatus::Failed {
            format!("💥 LỦNG SÂM: người báo Sâm bị {} chặn. Ván kết thúc.", room.player_name(&room.sam_blocked_by_uid))
        } else {
            format!("🏆 {winner} đã đánh hết 10 lá và về nhất.")
        };
        lines.push(outcome);
    }
    lines.push(sam_settlement_text(&room));
    {
        let mut g = games().lock().expect("games lock");
        g.sam.remove(ctx.thread_id);
    }
    text(lines.join("\n"))
}

pub async fn sam(ctx: &CmdCtx<'_>) -> CmdReply {
    let prefix = ctx.config.prefix.clone();
    let args: Vec<String> = ctx.args.iter().map(|a| a.to_lowercase()).collect();
    let action = args.first().cloned().unwrap_or_default();
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };

    if action == "help" || args.is_empty() && games().lock().expect("games lock").sam.get(ctx.thread_id).is_none() {
        return text(sam_help(&prefix));
    }
    if !ctx.is_group && matches!(action.as_str(), "go" | "join" | "start") {
        return text("⚠️ Sâm Lốc chỉ chơi trong nhóm.".to_string());
    }
    if action == "go" || action == "open" || action == "create" {
        let current = games().lock().expect("games lock").sam.get(ctx.thread_id);
        if let Some(room) = current {
            if room.status == sam::RoomStatus::Waiting {
                let joined = {
                    let mut g = games().lock().expect("games lock");
                    g.sam.join_waiting(ctx.thread_id, ctx.uid_from, ctx.uid_from)
                };
                return match joined {
                    Ok((room, already)) => text(format!(
                        "{}\n{}",
                        sam::room_caption(&room, ""),
                        if already { "✅ Bạn đã có trong bàn.".to_string() } else { format!("✅ {} đã tham gia.", ctx.uid_from) }
                    )),
                    Err(_) => text("⚠️ Không thể vào bàn Sâm.".to_string()),
                };
            }
            if room.status == sam::RoomStatus::Playing {
                return text("⚠️ Nhóm đang có ván Sâm Lốc. Hãy chờ ván hiện tại kết thúc.".to_string());
            }
        }
        let created = {
            let mut g = games().lock().expect("games lock");
            g.sam.create(ctx.thread_id, ctx.uid_from, ctx.uid_from, "")
        };
        return match created {
            Ok(room) => text(format!(
                "{}\n💡 Gõ !sam go để tham gia hoặc !sam start khi đủ người.",
                sam::room_caption(&room, "")
            )),
            Err(_) => text("⚠️ Nhóm đã có bàn Sâm hoạt động.".to_string()),
        };
    }
    if action == "join" {
        let code = rest.first().cloned().unwrap_or_default();
        if code.len() != 5 || !code.chars().all(|c| c.is_ascii_digit()) {
            return text("⚠️ Mã bàn Sâm phải có 5 chữ số.".to_string());
        }
        let joined = {
            let mut g = games().lock().expect("games lock");
            g.sam.join(ctx.thread_id, &code, ctx.uid_from, ctx.uid_from)
        };
        return match joined {
            Ok((room, already)) => text(format!(
                "{}\n{}",
                sam::room_caption(&room, ""),
                if already { "✅ Bạn đã ở trong bàn.".to_string() } else { format!("✅ {} đã vào bàn.", ctx.uid_from) }
            )),
            Err(code) => text(match code {
                "ROOM_NOT_FOUND" => "⚠️ Không tìm thấy bàn Sâm.".to_string(),
                "WRONG_GROUP" => "⚠️ Mã bàn này thuộc nhóm khác.".to_string(),
                "NOT_WAITING" => "⚠️ Bàn đã bắt đầu hoặc đã đóng.".to_string(),
                "FULL" => "⚠️ Bàn Sâm đã đủ 4 người.".to_string(),
                _ => "⚠️ Không thể tham gia bàn Sâm.".to_string(),
            }),
        };
    }
    if action == "start" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.sam.start(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok((room, finished)) => {
                if finished {
                    return sam_finish_reply(ctx, room, "").await;
                }
                let failed = sam_deal_hands(ctx, &room).await;
                let notice = if failed.is_empty() {
                    "🎮 Đã chia đúng 10 lá cho mỗi người.".to_string()
                } else {
                    format!("⚠️ Không gửi được bài riêng cho {}. Bài in ở đây thay thế (xem báo cáo).", failed.join(", "))
                };
                text(format!("{}\n{notice}", sam::room_caption(&room, "")))
            }
            Err(code) => text(match code {
                "NO_GAME" => "⚠️ Không có bàn Sâm đang chờ.".to_string(),
                "NOT_OWNER" => "⛔ Chỉ chủ bàn mới được bắt đầu.".to_string(),
                "NEED_TWO_PLAYERS" => "⚠️ Cần ít nhất 2 người chơi.".to_string(),
                _ => "⚠️ Không thể bắt đầu bàn Sâm.".to_string(),
            }),
        };
    }
    if action == "cuoc" || action == "bet" {
        let raw = rest.first().cloned().unwrap_or_default().replace(['$', ',', ' '], "");
        let amount = {
            let (num, mult) = if let Some(n) = raw.strip_suffix('m') {
                (n, 1_000_000i64)
            } else if let Some(n) = raw.strip_suffix('k') {
                (n, 1_000i64)
            } else {
                (raw.as_str(), 1i64)
            };
            num.parse::<f64>().ok().map(|v| (v * mult as f64) as i64)
        };
        let Some(amount) = amount else {
            return text("⚠️ Cược Sâm từ 100 đến 1M xu. Ví dụ: !sam cuoc 500.".to_string());
        };
        let result = {
            let mut g = games().lock().expect("games lock");
            g.sam.set_bet(ctx.thread_id, ctx.uid_from, amount)
        };
        return match result {
            Ok(room) => text(format!(
                "{}\n💰 Đã đặt cược Sâm: {} xu/người.",
                sam::room_caption(&room, ""),
                amount
            )),
            Err(code) => text(match code {
                "NOT_OWNER" => "⛔ Chỉ chủ bàn được đổi cược.".to_string(),
                "INVALID_BET" => "⚠️ Cược Sâm từ 100 đến 1M xu. Ví dụ: !sam cuoc 500.".to_string(),
                _ => "⚠️ Chỉ đổi cược khi bàn đang chờ.".to_string(),
            }),
        };
    }
    if action == "baosam" || action == "bao" || action == "xinlang" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.sam.call_sam(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(room) => {
                let player = room.player_name(ctx.uid_from);
                let hand = room.hands.get(ctx.uid_from).cloned().unwrap_or_default();
                let _ = send_private_hand(ctx, ctx.uid_from, &sam::hand_text(&room, ctx.uid_from, room.turn_uid == ctx.uid_from)).await;
                let _ = hand;
                text(format!(
                    "{}\n🔥 {player} đã BÁO SÂM và giành lượt mở đầu! Đánh hết 10 lá mà không bị chặn để thắng.",
                    sam::room_caption(&room, "")
                ))
            }
            Err(code) => text(match code {
                "TOO_LATE" => "⚠️ Chỉ được báo Sâm trước khi có nước bài đầu tiên.".to_string(),
                "NOT_PLAYER" => "⚠️ Bạn không ở trong bàn Sâm.".to_string(),
                _ => "⚠️ Không thể báo Sâm lúc này.".to_string(),
            }),
        };
    }
    if action == "pass" || action == "bo" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.sam.pass(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                let notice = if outcome.round_cleared {
                    "🔄 Vòng đã hết người chặn. Người vừa đánh được quyền ra bộ mới."
                } else {
                    "⏭️ Người chơi đã bỏ lượt."
                };
                text(sam::room_caption(&outcome.room, notice))
            }
            Err(code) => text(match code {
                "NOT_PLAYER" => "⚠️ Bạn không ở trong bàn Sâm.".to_string(),
                "NOT_TURN" => "⏳ Chưa đến lượt bạn.".to_string(),
                "CANNOT_PASS_ON_LEAD" => "⛔ Bạn đang cầm cái, không thể bỏ lượt.".to_string(),
                "MUST_PLAY_HIGHEST_CARD" => "🚨 Có người đang Báo 1 lá. Lá lớn nhất của bạn có thể chặn nên bạn không được bỏ lượt; hãy đánh lá có số lớn nhất trên tay.".to_string(),
                _ => "⚠️ Không thể bỏ lượt.".to_string(),
            }),
        };
    }
    if action == "leave" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.sam.leave(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                if outcome.cancelled {
                    text(format!("🛑 Đã hủy bàn Sâm #{}.", outcome.room.id))
                } else if outcome.finished {
                    sam_finish_reply(ctx, outcome.room, "Người chơi đã rời bàn.").await
                } else {
                    text(format!("{}\n👋 Người chơi đã rời bàn.", sam::room_caption(&outcome.room, "")))
                }
            }
            Err(_) => text("⚠️ Bạn không có trong bàn Sâm.".to_string()),
        };
    }
    if action == "stop" {
        let room = games().lock().expect("games lock").sam.get(ctx.thread_id);
        let Some(room) = room else {
            return text("⚠️ Không có bàn Sâm.".to_string());
        };
        if room.owner_id != ctx.uid_from {
            return text("⛔ Chỉ chủ bàn mới được hủy.".to_string());
        }
        if room.status == sam::RoomStatus::Finished {
            let mut g = games().lock().expect("games lock");
            g.sam.remove(ctx.thread_id);
            return text("ℹ️ Ván Sâm đã được quyết toán, không cần hủy.".to_string());
        }
        {
            let mut g = games().lock().expect("games lock");
            g.sam.stop(ctx.thread_id, ctx.uid_from).ok();
        }
        return text(format!("🛑 Đã hủy bàn Sâm #{}. Cược đã được hoàn (nếu có).", room.id));
    }
    if action == "info" || action == "status" {
        return match games().lock().expect("games lock").sam.get(ctx.thread_id) {
            Some(room) => text(sam::room_caption(&room, "")),
            None => text("⚠️ Nhóm chưa có bàn Sâm.".to_string()),
        };
    }
    // Nước đánh bằng tin nhắn thường (mã lá / chon / doi / sam / sanh...).
    let input = ctx.args.join(" ");
    if input.is_empty() {
        return text(sam_help(&prefix));
    }
    let room = games().lock().expect("games lock").sam.get(ctx.thread_id);
    let Some(room) = room.filter(|r| r.status == sam::RoomStatus::Playing) else {
        return text(sam_help(&prefix));
    };
    if !room.is_player(ctx.uid_from) {
        return text(sam_help(&prefix));
    }
    let result = {
        let mut g = games().lock().expect("games lock");
        g.sam.play(ctx.thread_id, ctx.uid_from, &input)
    };
    match result {
        Ok(outcome) => {
            if outcome.finished {
                return sam_finish_reply(ctx, outcome.room, "").await;
            }
            let room = outcome.room.clone();
            let notice = if outcome.sam_lung {
                format!(
                    "💥 {} BỊ LỦNG SÂM! {} đã chặn.",
                    room.player_name(&room.sam_caller_uid),
                    ctx.uid_from
                )
            } else {
                format!("{} đánh {}.", ctx.uid_from, jt_games::cards::format_cards(&outcome.combo.cards))
            };
            // Gửi lại bài riêng cho người vừa đánh + người tới lượt.
            let actor_hand = sam::hand_text(&room, ctx.uid_from, false);
            let _ = send_private_hand(ctx, ctx.uid_from, &actor_hand).await;
            let next = room.turn_uid.clone();
            if next != ctx.uid_from {
                let next_hand = sam::hand_text(&room, &next, true);
                let _ = send_private_hand(ctx, &next, &next_hand).await;
            }
            text(sam::room_caption(&room, &notice))
        }
        Err(code) => text(match code {
            "NOT_PLAYER" => "⚠️ Bạn không ở trong bàn Sâm.".to_string(),
            "NOT_TURN" => "⏳ Chưa đến lượt bạn.".to_string(),
            "ALREADY_PASSED" => "⛔ Bạn đã bỏ lượt trong vòng này, hãy chờ vòng mới.".to_string(),
            "CANNOT_LEAVE_TWO_LAST" => "⚠️ Không được để lá 2 làm lá cuối. Hãy đánh 2 sớm hơn hoặc chọn bộ khác.".to_string(),
            "CANNOT_FINISH_WITH_TWO" => "⚠️ Không thể kết thúc ván bằng lá 2.".to_string(),
            "CANNOT_BEAT" => "⛔ Bộ bài không chặn được bộ đang nằm trên bàn.".to_string(),
            "INVALID_COMBINATION" => "⚠️ Bộ bài không hợp lệ. Dùng lẻ, đôi, sám, tứ quý hoặc sảnh.".to_string(),
            "INVALID_SELECTION" => "⚠️ Số lá chọn không hợp lệ.".to_string(),
            "CARD_NOT_IN_HAND" => "⚠️ Bạn không có lá bài này.".to_string(),
            "NOT_ENOUGH_CARDS" => "⚠️ Bạn không đủ lá cho bộ này.".to_string(),
            "INVALID_STRAIGHT" => "⚠️ Sảnh không hợp lệ.".to_string(),
            _ => "⚠️ Không thể đánh bộ bài này.".to_string(),
        }),
    }
}

// ── Tiến Lên Miền Nam ──────────────────────────────────────

fn tlmn_help(prefix: &str) -> String {
    [
        "🃏 LỆNH TIẾN LÊN MIỀN NAM",
        &format!("{prefix}tlmn go — mở bàn • ai — luyện tập với AI"),
        &format!("{prefix}tlmn join <mã> — vào bàn • cuoc <số> — đặt cược"),
        &format!("{prefix}tlmn start • leave • stop • info • bxh"),
        "Trong lượt: chon 1,2 • pass/bo • goiy • auto • 3dt • 4dt",
        "Hướng dẫn luật chi tiết được Bot gửi riêng một lần khi bạn nhận bài lần đầu.",
    ]
    .join("\n")
}

fn tlmn_settlement_text(room: &tlmn::TlmnRoom) -> String {
    let Some(settlement) = &room.settlement else {
        return String::new();
    };
    let mut lines = vec![
        format!("🏁 KẾT QUẢ TIẾN LÊN #{}", room.id),
        String::new(),
    ];
    if let Some((_, kind)) = &settlement.white_hand {
        lines.push(format!("✨ TỚI TRẮNG: {} — {}.", room.player_name(&settlement.winner_uid), tlmn::white_hand_label(kind)));
    } else if settlement.ket_three_spades {
        lines.push(format!("♠ KẾT 3 BÍCH: {} thắng bằng 3♠ cuối cùng!", room.player_name(&settlement.winner_uid)));
    } else {
        lines.push(format!("🏆 {} đã đánh hết 13 lá và về nhất.", room.player_name(&settlement.winner_uid)));
    }
    for row in &room.results {
        lines.push(if row.2 == 1 {
            format!("👑 THẮNG • {} — còn {} lá", row.1, row.3)
        } else {
            format!("❌ THUA • {} — còn {} lá", row.1, row.3)
        });
    }
    lines.push(String::new());
    lines.push(format!("💰 MỨC CƯỢC: {}", tlmn::format_money(room.bet)));
    for (uid, net) in &settlement.net {
        lines.push(format!(
            "{} {} xu • {}",
            if *net >= 0 { "🟢 +" } else { "🔴 -" },
            net.abs(),
            room.player_name(uid)
        ));
    }
    lines.push(String::new());
    lines.push("Xu ảo sẽ được cộng/trừ khi ví được nối (xem báo cáo).".to_string());
    lines.push("👉 Gõ !tlmn go để mở bàn mới.".to_string());
    lines.join("\n")
}

async fn tlmn_deal_hands(ctx: &CmdCtx<'_>, room: &tlmn::TlmnRoom) -> Vec<String> {
    let mut failed = Vec::new();
    for p in &room.players {
        if p.ai {
            continue;
        }
        let msg = tlmn::hand_text(room, &p.uid, p.uid == room.turn_uid);
        if !send_private_hand(ctx, &p.uid, &msg).await {
            failed.push(p.name.clone());
        }
    }
    failed
}

/// Chạy các lượt AI luyện tập cho tới khi tới lượt người / hết ván.
async fn tlmn_advance_ai(ctx: &CmdCtx<'_>, mut room: tlmn::TlmnRoom) -> tlmn::TlmnRoom {
    for _ in 0..12 {
        if room.status != tlmn::RoomStatus::Playing || !tlmn::is_ai_uid(&room.turn_uid) {
            break;
        }
        let outcome = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.ai_take_turn(ctx.thread_id)
        };
        let Some(outcome) = outcome else { break };
        room = outcome.room;
        if outcome.finished {
            break;
        }
    }
    room
}

async fn tlmn_finish_reply(ctx: &CmdCtx<'_>, room: tlmn::TlmnRoom) -> CmdReply {
    let caption = tlmn::table_caption(&room, "");
    let settlement = tlmn_settlement_text(&room);
    {
        let mut g = games().lock().expect("games lock");
        g.tlmn.remove(ctx.thread_id);
    }
    text(format!("{caption}\n{settlement}"))
}

pub async fn tlmn(ctx: &CmdCtx<'_>) -> CmdReply {
    let prefix = ctx.config.prefix.clone();
    let args: Vec<String> = ctx.args.iter().map(|a| a.to_lowercase()).collect();
    let action = args.first().cloned().unwrap_or_default();
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };

    if action == "help" || args.is_empty() && games().lock().expect("games lock").tlmn.get(ctx.thread_id).is_none() {
        return text(tlmn_help(&prefix));
    }
    if action == "ai" || action == "vsai" || action == "bot" {
        let created = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.create_practice(ctx.thread_id, ctx.uid_from, ctx.uid_from)
        };
        return match created {
            Ok(_room) => {
                let started = {
                    let mut g = games().lock().expect("games lock");
                    g.tlmn.start(ctx.thread_id, ctx.uid_from)
                };
                match started {
                    Ok((room, finished)) => {
                        if finished {
                            return tlmn_finish_reply(ctx, room).await;
                        }
                        let _ = tlmn_deal_hands(ctx, &room).await;
                        let room = tlmn_advance_ai(ctx, room).await;
                        if room.status == tlmn::RoomStatus::Finished {
                            return tlmn_finish_reply(ctx, room).await;
                        }
                        text(tlmn::table_caption(&room, "🧠 Đã chia 13 lá. Luyện tập với 3 AI, không cược xu."))
                    }
                    Err(_) => text("⚠️ Không thể bắt đầu bàn luyện tập.".to_string()),
                }
            }
            Err(_) => text("⚠️ Nhóm đang có bàn Tiến Lên. Hãy chờ ván hiện tại kết thúc.".to_string()),
        };
    }
    if action == "go" || action == "open" || action == "create" {
        if !ctx.is_group {
            return text("⚠️ Tiến Lên chỉ chơi trong nhóm.".to_string());
        }
        let current = games().lock().expect("games lock").tlmn.get(ctx.thread_id);
        if let Some(room) = current {
            if room.status == tlmn::RoomStatus::Waiting {
                let joined = {
                    let mut g = games().lock().expect("games lock");
                    g.tlmn.join_waiting(ctx.thread_id, ctx.uid_from, ctx.uid_from)
                };
                return match joined {
                    Ok((room, already)) => text(format!(
                        "{}\n{}",
                        tlmn::table_caption(&room, ""),
                        if already { "✅ Bạn đã có trong bàn.".to_string() } else { format!("✅ {} đã tham gia.", ctx.uid_from) }
                    )),
                    Err(_) => text("⚠️ Không thể vào bàn Tiến Lên.".to_string()),
                };
            }
            if room.status == tlmn::RoomStatus::Playing {
                return text("⚠️ Nhóm đang có ván Tiến Lên. Hãy chờ ván hiện tại kết thúc.".to_string());
            }
        }
        let created = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.create(ctx.thread_id, ctx.uid_from, ctx.uid_from, "")
        };
        return match created {
            Ok(room) => text(format!(
                "{}\n💡 Gõ !tlmn go để tham gia hoặc !tlmn start khi đủ người.",
                tlmn::table_caption(&room, "")
            )),
            Err(_) => text("⚠️ Nhóm đã có bàn Tiến Lên hoạt động.".to_string()),
        };
    }
    if action == "join" {
        let code = rest.first().cloned().unwrap_or_default();
        if code.len() != 5 || !code.chars().all(|c| c.is_ascii_digit()) {
            return text("⚠️ Mã bàn Tiến Lên phải có 5 chữ số.".to_string());
        }
        let joined = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.join(ctx.thread_id, &code, ctx.uid_from, ctx.uid_from)
        };
        return match joined {
            Ok((room, already)) => text(format!(
                "{}\n{}",
                tlmn::table_caption(&room, ""),
                if already { "✅ Bạn đã ở trong bàn.".to_string() } else { format!("✅ {} đã vào bàn.", ctx.uid_from) }
            )),
            Err(code) => text(match code {
                "ROOM_NOT_FOUND" => "⚠️ Không tìm thấy bàn Tiến Lên.".to_string(),
                "WRONG_GROUP" => "⚠️ Mã bàn này thuộc nhóm khác.".to_string(),
                "NOT_WAITING" => "⚠️ Bàn đã bắt đầu hoặc đã đóng.".to_string(),
                "FULL" => "⚠️ Bàn Tiến Lên đã đủ 4 người.".to_string(),
                _ => "⚠️ Không thể tham gia bàn Tiến Lên.".to_string(),
            }),
        };
    }
    if action == "start" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.start(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok((room, finished)) => {
                if finished {
                    return tlmn_finish_reply(ctx, room).await;
                }
                let failed = tlmn_deal_hands(ctx, &room).await;
                let room = tlmn_advance_ai(ctx, room).await;
                if room.status == tlmn::RoomStatus::Finished {
                    return tlmn_finish_reply(ctx, room).await;
                }
                let notice = if failed.is_empty() {
                    "🎮 Đã chia đúng 13 lá cho mỗi người.".to_string()
                } else {
                    format!("⚠️ Không gửi được bài riêng cho {}.", failed.join(", "))
                };
                text(format!("{}\n{notice}", tlmn::table_caption(&room, "")))
            }
            Err(code) => text(match code {
                "NO_GAME" => "⚠️ Không có bàn Tiến Lên đang chờ.".to_string(),
                "NOT_OWNER" => "⛔ Chỉ chủ bàn mới được bắt đầu.".to_string(),
                "NEED_TWO_PLAYERS" => "⚠️ Cần ít nhất 2 người chơi.".to_string(),
                _ => "⚠️ Không thể bắt đầu bàn Tiến Lên.".to_string(),
            }),
        };
    }
    if action == "cuoc" || action == "bet" {
        let raw = rest.first().cloned().unwrap_or_default().replace(['$', ',', ' '], "");
        let amount = {
            let (num, mult) = if let Some(n) = raw.strip_suffix('m') {
                (n, 1_000_000i64)
            } else if let Some(n) = raw.strip_suffix('k') {
                (n, 1_000i64)
            } else if let Some(n) = raw.strip_suffix("tr") {
                (n, 1_000_000i64)
            } else {
                (raw.as_str(), 1i64)
            };
            num.parse::<f64>().ok().map(|v| (v * mult as f64) as i64)
        };
        let Some(amount) = amount else {
            return text("⚠️ Cược Tiến Lên từ 1K đến 10M xu. Ví dụ: !tlmn cuoc 5000.".to_string());
        };
        let result = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.set_bet(ctx.thread_id, ctx.uid_from, amount)
        };
        return match result {
            Ok(room) => text(format!(
                "{}\n💰 Đã đặt cược Tiến Lên: {}.",
                tlmn::table_caption(&room, ""),
                tlmn::format_money(amount)
            )),
            Err(code) => text(match code {
                "NOT_OWNER" => "⛔ Chỉ chủ bàn được đổi cược.".to_string(),
                "INVALID_BET" => "⚠️ Cược Tiến Lên từ 1K đến 10M xu.".to_string(),
                _ => "⚠️ Chỉ đổi cược khi bàn đang chờ.".to_string(),
            }),
        };
    }
    if action == "pass" || action == "bo" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.pass(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                let notice = if outcome.round_cleared {
                    "🔄 Vòng đã hết người chặn. Người vừa đánh được quyền ra bộ mới."
                } else {
                    "⏭️ Người chơi đã bỏ lượt."
                };
                let room = tlmn_advance_ai(ctx, outcome.room).await;
                if room.status == tlmn::RoomStatus::Finished {
                    return tlmn_finish_reply(ctx, room).await;
                }
                text(tlmn::table_caption(&room, notice))
            }
            Err(code) => text(match code {
                "NOT_PLAYER" => "⚠️ Bạn không ở trong bàn Tiến Lên.".to_string(),
                "NOT_TURN" => "⏳ Chưa đến lượt bạn.".to_string(),
                "CANNOT_PASS_ON_LEAD" => "⛔ Bạn đang cầm cái, không thể bỏ lượt.".to_string(),
                _ => "⚠️ Không thể bỏ lượt.".to_string(),
            }),
        };
    }
    if action == "leave" {
        let result = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.leave(ctx.thread_id, ctx.uid_from)
        };
        return match result {
            Ok(outcome) => {
                if outcome.cancelled {
                    text(format!("🛑 Đã hủy bàn Tiến Lên #{}.", outcome.room.id))
                } else if outcome.finished {
                    tlmn_finish_reply(ctx, outcome.room).await
                } else {
                    text(format!("{}\n👋 Người chơi đã rời bàn.", tlmn::table_caption(&outcome.room, "")))
                }
            }
            Err(_) => text("⚠️ Bạn không có trong bàn Tiến Lên.".to_string()),
        };
    }
    if action == "stop" {
        let room = games().lock().expect("games lock").tlmn.get(ctx.thread_id);
        let Some(room) = room else {
            return text("⚠️ Không có bàn Tiến Lên.".to_string());
        };
        if room.owner_id != ctx.uid_from {
            return text("⛔ Chỉ chủ bàn mới được hủy.".to_string());
        }
        {
            let mut g = games().lock().expect("games lock");
            g.tlmn.stop(ctx.thread_id, ctx.uid_from).ok();
        }
        return text(format!("🛑 Đã hủy bàn Tiến Lên #{}.", room.id));
    }
    if action == "info" || action == "status" {
        return match games().lock().expect("games lock").tlmn.get(ctx.thread_id) {
            Some(room) => text(tlmn::table_caption(&room, "")),
            None => text("⚠️ Nhóm chưa có bàn Tiến Lên.".to_string()),
        };
    }
    if action == "on" || action == "off" {
        if !is_admin(ctx) {
            return text("⛔ Chỉ Admin bot mới được bật/tắt Tiến Lên.".to_string());
        }
        return text("⚠️ Chưa lưu được trạng thái Tiến Lên: ThreadData chưa có cờ tlmn_enabled (cần thêm field — xem báo cáo).".to_string());
    }
    if action == "bxh" || action == "rank" {
        return text("🏆 BXH Tiến Lên chưa khả dụng: cần Users store để đọc điểm (xem báo cáo).".to_string());
    }
    if action == "pay" || action == "nap" {
        return text("⚠️ Chuyển/nạp xu (tlmn pay/nap) cần Users store, chưa được port trong đợt này (xem báo cáo).".to_string());
    }
    if action == "goiy" || action == "hint" || action == "suggest" {
        let room = games().lock().expect("games lock").tlmn.get(ctx.thread_id);
        let Some(room) = room.filter(|r| r.status == tlmn::RoomStatus::Playing) else {
            return text("⚠️ Không có ván Tiến Lên đang chơi.".to_string());
        };
        if room.turn_uid != ctx.uid_from {
            return text("⏳ Chưa đến lượt bạn.".to_string());
        }
        let hint = {
            let g = games().lock().expect("games lock");
            g.tlmn.hint_move(ctx.thread_id, ctx.uid_from)
        };
        return match hint {
            Some(combo) => {
                let input = combo.cards.iter().map(|c| c.code()).collect::<Vec<_>>().join(" ");
                text(format!(
                    "⚡ GỢI Ý NƯỚC ĐÁNH NHANH\nBộ: {}\nLá: {}\nLệnh: {input}\nCó thể gõ auto để bot đánh giúp hoặc tự chọn bằng chon 1,2.",
                    combo.kind.label(),
                    jt_games::cards::format_cards(&combo.cards)
                ))
            }
            None => text("⛔ Không có bộ hợp lệ để chặn. Bạn có thể gõ bo để bỏ lượt.".to_string()),
        };
    }
    if action == "auto" {
        let hint = {
            let g = games().lock().expect("games lock");
            g.tlmn.hint_move(ctx.thread_id, ctx.uid_from)
        };
        let Some(combo) = hint else {
            // Không có nước chặn → tự bỏ lượt.
            let result = {
                let mut g = games().lock().expect("games lock");
                g.tlmn.pass(ctx.thread_id, ctx.uid_from)
            };
            return match result {
                Ok(outcome) => {
                    let room = tlmn_advance_ai(ctx, outcome.room).await;
                    if room.status == tlmn::RoomStatus::Finished {
                        return tlmn_finish_reply(ctx, room).await;
                    }
                    text(tlmn::table_caption(&room, "🤖 Bot tự bỏ lượt giúp bạn."))
                }
                Err(_) => text("⛔ Không có bộ hợp lệ để chặn. Bạn có thể gõ bo để bỏ lượt.".to_string()),
            };
        };
        let input = combo.cards.iter().map(|c| c.code()).collect::<Vec<_>>().join(" ");
        let result = {
            let mut g = games().lock().expect("games lock");
            g.tlmn.play(ctx.thread_id, ctx.uid_from, &input)
        };
        return match result {
            Ok(outcome) => {
                if outcome.finished {
                    return tlmn_finish_reply(ctx, outcome.room).await;
                }
                let room = tlmn_advance_ai(ctx, outcome.room).await;
                if room.status == tlmn::RoomStatus::Finished {
                    return tlmn_finish_reply(ctx, room).await;
                }
                text(tlmn::table_caption(&room, &format!("🤖 Bot đã đánh giúp bạn: {}.", jt_games::cards::format_cards(&outcome.combo.cards))))
            }
            Err(_) => text("⚠️ Bot không đánh được nước gợi ý.".to_string()),
        };
    }
    // Nước đánh bằng tin nhắn thường.
    let input = ctx.args.join(" ");
    if input.is_empty() {
        return text(tlmn_help(&prefix));
    }
    let room = games().lock().expect("games lock").tlmn.get(ctx.thread_id);
    let Some(room) = room.filter(|r| r.status == tlmn::RoomStatus::Playing) else {
        return text(tlmn_help(&prefix));
    };
    if !room.is_player(ctx.uid_from) {
        return text(tlmn_help(&prefix));
    }
    let result = {
        let mut g = games().lock().expect("games lock");
        g.tlmn.play(ctx.thread_id, ctx.uid_from, &input)
    };
    match result {
        Ok(outcome) => {
            if outcome.finished {
                return tlmn_finish_reply(ctx, outcome.room).await;
            }
            let room = outcome.room.clone();
            let mut notice = format!("{} đánh {}.", ctx.uid_from, jt_games::cards::format_cards(&outcome.combo.cards));
            if let Some(chop) = &outcome.chop {
                notice.push_str(&format!(" ⚔️ Chặt {} xu!", chop.amount));
            }
            let actor_hand = tlmn::hand_text(&room, ctx.uid_from, false);
            let _ = send_private_hand(ctx, ctx.uid_from, &actor_hand).await;
            let next = room.turn_uid.clone();
            if next != ctx.uid_from && !tlmn::is_ai_uid(&next) {
                let next_hand = tlmn::hand_text(&room, &next, true);
                let _ = send_private_hand(ctx, &next, &next_hand).await;
            }
            let room = tlmn_advance_ai(ctx, room).await;
            if room.status == tlmn::RoomStatus::Finished {
                return tlmn_finish_reply(ctx, room).await;
            }
            text(tlmn::table_caption(&room, &notice))
        }
        Err(code) => text(match code {
            "NOT_PLAYER" => "⚠️ Bạn không ở trong bàn Tiến Lên.".to_string(),
            "NOT_TURN" => "⏳ Chưa đến lượt bạn.".to_string(),
            "ALREADY_PASSED" => "⛔ Bạn đã bỏ lượt trong vòng này, hãy chờ vòng mới.".to_string(),
            "MUST_PLAY_THREE_SPADES" => "♠ Ván đầu phải đánh 3♠.".to_string(),
            "CANNOT_BEAT" => "⛔ Bộ bài không chặn được bộ đang nằm trên bàn.".to_string(),
            "INVALID_COMBINATION" => "⚠️ Bộ bài không hợp lệ. Dùng lẻ, đôi, ba lá, sảnh, đôi thông hoặc tứ quý.".to_string(),
            "INVALID_SELECTION" => "⚠️ Số lá chọn không hợp lệ.".to_string(),
            "CARD_NOT_IN_HAND" => "⚠️ Bạn không có lá bài này.".to_string(),
            "NOT_ENOUGH_CARDS" => "⚠️ Bạn không đủ lá cho bộ này.".to_string(),
            "INVALID_STRAIGHT" => "⚠️ Sảnh/đôi thông không hợp lệ.".to_string(),
            _ => "⚠️ Không thể đánh bộ bài này.".to_string(),
        }),
    }
}
