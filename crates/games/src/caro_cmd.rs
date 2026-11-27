//! Lớp lệnh `/caro` — port từ `plugins/commands/caro.js` (998 dòng).
//!
//! Engine + service đã có sẵn trong [`crate::caro`] (port từ
//! `native/game-core-rs`): bàn 16×16, X đi trước, 5 quân thắng, lượt
//! 60 giây, phòng PvP tự hủy sau 5 phút. Module này là **lớp lệnh**:
//! parse `/caro ...` và tin nhắn thường (số ô, `join caro`, `lose` /
//! `leave` / `stop`, chọn chế độ `1`/`2`), menu/help, thống kê sao +
//! BXH, và hợp đồng nối dây cho router (`router`).
//!
//! # Hợp đồng nối dây cho router
//! - Router giữ một [`CaroHandler`] (state chọn chế độ đang chờ, TTL
//!   55 giây) và gọi [`CaroHandler::handle_command`] cho `/caro ...`,
//!   [`CaroHandler::handle_incoming`] cho tin nhắn thường KHÔNG có
//!   prefix. Dùng [`CaroHandler::is_caro_message`] để biết tin nhắn
//!   thường có liên quan tới Caro không trước khi gọi (tránh đánh thức
//!   handler cho mọi tin chat).
//! - Mỗi lần gọi trả [`CaroOutput`]: `replies` gửi theo thứ tự
//!   (xem [`CaroReply`]), rồi `effects` router phải thực hiện
//!   (`ScheduleTurn`/`ScheduleLobby`: fun.rs hẹn giờ nền rồi gọi
//!   [`CaroHandler::handle_turn_timeout`] /
//!   [`CaroHandler::handle_lobby_timeout`]; `SetGameEnabled`: ghi cờ
//!   `caro_enabled` vào ThreadData; `FinishGame`: hủy timer của thread
//!   rồi xóa session khỏi store).
//! - Điểm sao/BXH cần Users store: router implement trait
//!   [`CaroUserStats`] (load/save/all trên `data.caro` của user).
//!   Dữ liệu [`CaroUserData`] serialize đúng hình JSON của JS.
//! - Trước khi gọi `handle_command` với `solo`/`pvp`, router kiểm tra
//!   game Nối Từ/Ghép Chữ trong nhóm và set `CaroInput::other_game_busy`.
//! - Board gửi kèm Canvas: router gọi
//!   [`caro_canvas_spec`] lấy spec `type: "caro"` đưa cho `canvas`
//!   (renderer `caro` theo `core/canvas/caro.js` là việc của phase
//!   Canvas); khi render lỗi thì gửi
//!   [`CaroReply::fallback_text`] y hệt bản JS.
//! - Mọi câu trả lời giữ nguyên từng chữ như JS, kể cả tiền tố `!`
//!   viết cứng trong một số câu (`"Gõ !caro solo..."`,
//!   `"Chưa có phòng Caro. Gõ !caro pvp..."`).
//!
//! # Những gì KHÔNG làm ở đây
//! - Không chạm Zalo API / store thật (router làm qua trait + effect).
//! - Không vẽ Canvas (chỉ xuất spec JSON).
//! - Không ghi điểm sao thật vào ví (chỉ tính toán + trả dữ liệu mới).

use crate::caro::{CaroSession, CaroStore, LobbyTicket, Mode, PlayerKind, Status, TurnTicket};
use std::collections::HashMap;

// ── Metadata lệnh (y hệt `module.exports.config` của caro.js) ─────────────

/// Tên lệnh.
pub const CARO_NAME: &str = "caro";
/// Alias: bản JS không có alias.
pub const CARO_ALIASES: &[&str] = &[];
/// Role 0 — mọi người dùng được chơi.
pub const CARO_ROLE: u8 = 0;
/// Cooldown 0 giây (bản JS `cooldowns: 0`).
pub const CARO_COOLDOWN_SECS: u64 = 0;
/// Mô tả (bản JS `description`).
pub const CARO_DESCRIPTION: &str = "Cờ Caro 16x16: đấu AI hoặc PvP";
/// Nhóm lệnh (bản JS `category`).
pub const CARO_CATEGORY: &str = "Game";
/// Cách dùng (bản JS `usage`).
pub const CARO_USAGE: &str = "caro [solo|pvp|join|bxh|reset|on|off|help]";

/// Lựa chọn có hiệu lực trong 55 giây (như JS `PENDING_MODE_SELECTION_MS`).
pub const PENDING_MODE_SELECTION_MS: u64 = 55_000;

// ── Thống kê sao / BXH (port `normalizeCaro` / `updateCaroStats`) ──────────

/// Thống kê một chế độ (solo hoặc pvp) của một người chơi.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ModeStats {
    /// Điểm tích lũy của chế độ (thắng +2, thua −1, hòa 0).
    pub points: i32,
    pub wins: u32,
    pub losses: u32,
    pub draws: u32,
    pub games: u32,
}

/// Thống kê một tháng (`YYYY-MM`) — mỗi tháng có 2 chế độ.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MonthStats {
    pub solo: ModeStats,
    pub pvp: ModeStats,
}

/// Dữ liệu Caro của một user — đúng hình JSON `data.caro` của JS.
/// `#[serde(default)]` để JSON cũ thiếu field vẫn đọc được (như
/// `normalizeCaro` của JS: thiếu thì 0 / rỗng).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CaroUserData {
    pub name: String,
    /// Tổng sao (thắng +2, thua −1, không xuống dưới 0).
    pub stars: u32,
    pub solo: ModeStats,
    pub pvp: ModeStats,
    /// Key `"YYYY-MM"` (múi giờ +07 như JS).
    pub months: HashMap<String, MonthStats>,
}

/// Kết quả một ván cho một người chơi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameResult {
    Win,
    Loss,
    Draw,
}

/// Kết quả cộng/trừ sao sau khi áp dụng một ván.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreDelta {
    /// Delta sao thô (+2 / −1 / 0) trước khi kẹp ở 0.
    pub raw_delta: i32,
    /// Delta sao thực tế sau khi kẹp (thua khi đã 0 sao thì 0).
    pub actual_delta: i32,
    /// Tổng sao sau ván.
    pub stars: u32,
}

/// Tháng hiện tại dạng `"YYYY-MM"` (múi giờ +07 như JS:
/// `new Date(Date.now() + 7h).toISOString().slice(0, 7)`).
pub fn current_month_key(now_ms: u64) -> String {
    let secs = now_ms / 1_000 + 7 * 3_600;
    let days = (secs / 86_400) as i64;
    // Thuật toán civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}")
}

fn apply_mode_stats(stats: &mut ModeStats, result: GameResult, raw_delta: i32) {
    stats.games += 1;
    match result {
        GameResult::Win => stats.wins += 1,
        GameResult::Loss => stats.losses += 1,
        GameResult::Draw => stats.draws += 1,
    }
    stats.points += raw_delta;
}

/// Áp dụng kết quả một ván vào dữ liệu user (port `updateCaroStats`,
/// phần tính toán — không chạm store). Trả delta sao.
pub fn apply_game_result(data: &mut CaroUserData, mode: Mode, result: GameResult, now_ms: u64) -> ScoreDelta {
    let raw_delta = match result {
        GameResult::Win => 2,
        GameResult::Loss => -1,
        GameResult::Draw => 0,
    };
    let old_stars = data.stars;
    data.stars = (data.stars as i32 + raw_delta).max(0) as u32;
    let actual_delta = data.stars as i32 - old_stars as i32;

    let month_key = current_month_key(now_ms);
    let month = data.months.entry(month_key).or_default();
    match mode {
        Mode::Solo => {
            apply_mode_stats(&mut data.solo, result, raw_delta);
            apply_mode_stats(&mut month.solo, result, raw_delta);
        }
        Mode::Pvp => {
            apply_mode_stats(&mut data.pvp, result, raw_delta);
            apply_mode_stats(&mut month.pvp, result, raw_delta);
        }
    }
    ScoreDelta { raw_delta, actual_delta, stars: data.stars }
}

/// Đặt lại thống kê của một user (port `resetPlayer`).
/// `mode = None` → xóa toàn bộ Caro (về mặc định); `Some(Solo|Pvp)` →
/// reset riêng chế độ đó (cả tháng), giữ nguyên tổng sao.
pub fn reset_user_data(data: &mut CaroUserData, mode: Option<Mode>) {
    match mode {
        None => *data = CaroUserData::default(),
        Some(m) => {
            match m {
                Mode::Solo => data.solo = ModeStats::default(),
                Mode::Pvp => data.pvp = ModeStats::default(),
            }
            data.months.retain(|_, month| {
                match m {
                    Mode::Solo => month.solo = ModeStats::default(),
                    Mode::Pvp => month.pvp = ModeStats::default(),
                }
                !(month.solo == ModeStats::default() && month.pvp == ModeStats::default())
            });
        }
    }
}

/// Store thống kê Caro của user — router implement trên Users store
/// (`data.caro`). `load` trả mặc định khi user chưa có dữ liệu.
pub trait CaroUserStats {
    fn load(&mut self, uid: &str) -> CaroUserData;
    fn save(&mut self, uid: &str, data: &CaroUserData);
    /// Tất cả user có dữ liệu Caro — dùng cho BXH. Mặc định rỗng
    /// (khi đó `/caro bxh` báo chưa có dữ liệu như JS).
    fn all(&mut self) -> Vec<(String, CaroUserData)> {
        Vec::new()
    }
}

/// Store thống kê Caro trong bộ nhớ cho đường `fun::caro` (router sau
/// này implement `CaroUserStats` trên Users store thật — xem hợp đồng ở
/// đầu file). Điểm sao chỉ tồn tại trong process: restart bot là mất,
/// giống state ván Caro trong bộ nhớ.
#[derive(Default)]
pub struct MemUserStats {
    map: HashMap<String, CaroUserData>,
}

impl CaroUserStats for MemUserStats {
    fn load(&mut self, uid: &str) -> CaroUserData {
        self.map.get(uid).cloned().unwrap_or_default()
    }
    fn save(&mut self, uid: &str, data: &CaroUserData) {
        self.map.insert(uid.to_string(), data.clone());
    }
    fn all(&mut self) -> Vec<(String, CaroUserData)> {
        self.map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}

/// Store thống kê Caro toàn cục (một instance duy nhất cho cả process),
/// dùng cho đường `fun::caro` — xem [`MemUserStats`].
pub fn mem_user_stats() -> &'static std::sync::Mutex<MemUserStats> {
    static STATS: std::sync::OnceLock<std::sync::Mutex<MemUserStats>> =
        std::sync::OnceLock::new();
    STATS.get_or_init(|| std::sync::Mutex::new(MemUserStats::default()))
}

/// Một dòng trong câu thông báo điểm sau ván — y hệt `settleGame`.
pub fn score_line(name: &str, result: GameResult, applied: Option<&ScoreDelta>) -> String {
    match (result, applied) {
        (GameResult::Draw, Some(_)) => format!("• {name}: hòa, không đổi sao."),
        (GameResult::Draw, None) => format!("• {name}: hòa; chưa lưu được thống kê."),
        (GameResult::Win, Some(d)) => format!("• {name}: +2⭐ (hiện có {}⭐).", d.stars),
        (GameResult::Win, None) => format!("• {name}: thắng ván này nhưng chưa lưu được sao."),
        (GameResult::Loss, Some(d)) => {
            let penalty = if d.actual_delta == 0 { "0⭐ (đã ở mức 0⭐)" } else { "-1⭐" };
            format!("• {name}: {penalty} (hiện có {}⭐).", d.stars)
        }
        (GameResult::Loss, None) => format!("• {name}: thua ván này nhưng chưa lưu được thống kê."),
    }
}

/// Một hàng dữ liệu BXH (router map từ Users store qua).
#[derive(Debug, Clone)]
pub struct LeaderboardRow {
    pub uid: String,
    pub name: String,
    pub data: CaroUserData,
}

/// Một hàng BXH đã xếp hạng (kết quả của [`rank_leaderboard`]).
#[derive(Debug, Clone)]
pub struct RankedRow {
    pub name: String,
    pub ranking_points: i32,
    pub wins: u32,
    pub losses: u32,
    pub draws: u32,
}

/// Tính top 10 BXH (port `leaderboard`): lọc người có ván chơi, xếp
/// theo điểm xếp hạng giảm dần, thắng giảm dần, thua tăng dần.
pub fn rank_leaderboard(rows: &[LeaderboardRow], mode: Option<Mode>, month: Option<&str>) -> Vec<RankedRow> {
    let mut ranked: Vec<RankedRow> = Vec::new();
    for row in rows {
        let data = &row.data;
        let (stats, ranking_points) = match (mode, month) {
            (Some(m), Some(month_key)) => {
                let empty = MonthStats::default();
                let ms = data.months.get(month_key).unwrap_or(&empty);
                let s = match m {
                    Mode::Solo => &ms.solo,
                    Mode::Pvp => &ms.pvp,
                };
                (s.clone(), s.points)
            }
            (None, Some(month_key)) => {
                let empty = MonthStats::default();
                let ms = data.months.get(month_key).unwrap_or(&empty);
                let s = ModeStats {
                    points: ms.solo.points + ms.pvp.points,
                    wins: ms.solo.wins + ms.pvp.wins,
                    losses: ms.solo.losses + ms.pvp.losses,
                    draws: ms.solo.draws + ms.pvp.draws,
                    games: ms.solo.games + ms.pvp.games,
                };
                (s.clone(), s.points)
            }
            (Some(m), None) => {
                let s = match m {
                    Mode::Solo => &data.solo,
                    Mode::Pvp => &data.pvp,
                };
                (s.clone(), s.points)
            }
            (None, None) => {
                let s = ModeStats {
                    points: data.stars as i32,
                    wins: data.solo.wins + data.pvp.wins,
                    losses: data.solo.losses + data.pvp.losses,
                    draws: data.solo.draws + data.pvp.draws,
                    games: data.solo.games + data.pvp.games,
                };
                (s.clone(), data.stars as i32)
            }
        };
        if row.uid.is_empty() || stats.games == 0 {
            continue;
        }
        ranked.push(RankedRow {
            name: if row.data.name.is_empty() { row.uid.clone() } else { row.data.name.clone() },
            ranking_points,
            wins: stats.wins,
            losses: stats.losses,
            draws: stats.draws,
        });
    }
    ranked.sort_by(|a, b| {
        b.ranking_points
            .cmp(&a.ranking_points)
            .then(b.wins.cmp(&a.wins))
            .then(a.losses.cmp(&b.losses))
    });
    ranked.truncate(10);
    ranked
}

/// Câu BXH đầy đủ cho `/caro bxh` (port nhánh `bxh` trong `runCommand`).
pub fn leaderboard_text(rows: &[LeaderboardRow], mode: Option<Mode>, month: Option<&str>) -> String {
    let mode_label = match mode {
        Some(Mode::Solo) => "SOLO",
        Some(Mode::Pvp) => "PVP",
        None => "ALL",
    };
    let month_suffix = month.map(|m| format!(" tháng {m}")).unwrap_or_default();
    let ranked = rank_leaderboard(rows, mode, month);
    if ranked.is_empty() {
        return format!("🏆 Chưa có dữ liệu BXH Caro {mode_label}{month_suffix}.");
    }
    let metric = if mode.is_none() && month.is_none() { "sao" } else { "điểm" };
    let mut lines = vec![format!(
        "🏆 BẢNG XẾP HẠNG CARO {mode_label}{}",
        month.map(|m| format!(" • {m}")).unwrap_or_default()
    )];
    lines.push(String::new());
    for (i, row) in ranked.iter().enumerate() {
        let sign = if row.ranking_points >= 0 { "+" } else { "" };
        lines.push(format!(
            "{}. {} — {}{} {} | {} thắng • {} thua • {} hòa",
            i + 1,
            row.name,
            sign,
            row.ranking_points,
            metric,
            row.wins,
            row.losses,
            row.draws
        ));
    }
    lines.push(String::new());
    lines.push("⭐ Thắng +2 sao, thua -1 sao (số sao không xuống dưới 0).".to_string());
    lines.join("\n")
}

/// Đặt lại điểm (port `resetScores`): trả số người đã reset.
/// `all_users` = true → reset mọi user trong store, false → chỉ người gọi.
pub fn reset_scores(users: &mut dyn CaroUserStats, mode: Option<Mode>, all_users: bool, requester_uid: &str) -> usize {
    if all_users {
        let all = users.all();
        let count = all.len();
        for (uid, mut data) in all {
            reset_user_data(&mut data, mode);
            users.save(&uid, &data);
        }
        count
    } else {
        let mut data = users.load(requester_uid);
        reset_user_data(&mut data, mode);
        users.save(requester_uid, &data);
        1
    }
}

// ── Text help / menu / parse (y hệt caro.js) ─────────────────────────────────

/// Text hướng dẫn `/caro help` — y hệt `help(prefix)` của JS.
pub fn help_text(prefix: &str) -> String {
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

/// Text menu chọn chế độ khi gõ `/caro` không có tham số.
pub fn mode_menu_text(prefix: &str) -> String {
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

/// Bỏ tiền tố `chọn`/`chon` + khoảng trắng ở đầu (JS: /^(?:ch[oọ]n\s*)?/u).
fn strip_choose_prefix(text: &str) -> &str {
    let lower = text;
    for prefix in ["chọn", "chon"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return rest.trim_start();
        }
    }
    lower
}

/// Parse lựa chọn chế độ: `"1"` / `"chọn 1"` → Solo, `"2"` / `"chọn 2"` → PvP.
/// Khác JS ở chỗ: JS lowercase vi-VN trước; hàm này nhận text bất kỳ
/// và tự lowercase.
pub fn parse_mode_choice(text: &str) -> Option<Mode> {
    let lower = text.trim().to_lowercase();
    let rest = strip_choose_prefix(&lower);
    match rest {
        "1" => Some(Mode::Solo),
        "2" => Some(Mode::Pvp),
        _ => None,
    }
}

/// Parse lựa chọn ô cờ: `"125"` / `"chọn 125"` → 125 (0–999).
/// Trả `Some(0)` cho `"000"` để engine trả đúng câu OUT_OF_RANGE như JS.
pub fn parse_cell_choice(text: &str) -> Option<u32> {
    let lower = text.trim().to_lowercase();
    let rest = strip_choose_prefix(&lower);
    if rest.is_empty() || rest.len() > 3 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let cell: u32 = rest.parse().ok()?;
    if cell <= 999 {
        Some(cell)
    } else {
        None
    }
}

/// `"chọn 1"` / `"chọn 2"` viết tường minh (JS: explicitChoice).
fn is_explicit_mode_choice(text: &str) -> bool {
    let lower = text.trim().to_lowercase();
    lower == "chọn 1" || lower == "chọn 2" || lower == "chon 1" || lower == "chon 2"
}

// ── Spec Canvas (cho canvas, port input của `core/canvas/caro.js`) ───────

/// Spec JSON cho renderer Canvas `"caro"` (phase Canvas).
/// Hình dạng y hệt `{ session }` mà JS đưa cho `workerRender.renderCanvas`:
/// board 256 ô `"X"`/`"O"`/`null`, players theo quân, mode/status/turn/moves.
pub fn caro_canvas_spec(session: &CaroSession) -> serde_json::Value {
    let board: Vec<serde_json::Value> = session
        .board
        .iter()
        .map(|c| match c {
            Some(v) => serde_json::Value::String(v.to_string()),
            None => serde_json::Value::Null,
        })
        .collect();
    let player_json = |symbol: char| -> serde_json::Value {
        match session.player(symbol) {
            Some(p) => serde_json::json!({
                "name": p.name,
                "kind": if p.kind == PlayerKind::Bot { "bot" } else { "human" },
            }),
            None => serde_json::Value::Null,
        }
    };
    serde_json::json!({
        "type": "caro",
        "session": {
            "board": board,
            "players": {
                "X": player_json('X'),
                "O": player_json('O'),
            },
            "mode": if session.mode == Mode::Solo { "solo" } else { "pvp" },
            "status": match session.status {
                Status::Waiting => "waiting",
                Status::Active => "active",
                Status::Ended => "ended",
            },
            "turnSymbol": session.turn_symbol.to_string(),
            "moves": session.moves,
        },
    })
}

// ── Hợp đồng lệnh ────────────────────────────────────────────────────────────

/// Dữ liệu đầu vào cho một lần gọi lệnh `/caro ...`.
#[derive(Debug, Clone)]
pub struct CaroInput<'a> {
    pub thread_id: &'a str,
    pub uid: &'a str,
    /// Tên hiển thị của người gọi (dName) — dùng khi tạo ván.
    pub name: &'a str,
    /// Tham số sau `/caro` (đã tách từ, chưa lowercase).
    pub args: Vec<String>,
    /// Prefix lệnh (thường `/`).
    pub prefix: &'a str,
    /// Người gọi có phải Admin bot không (cho `on`/`off`/`reset`/`stop`).
    pub is_admin: bool,
    /// Cờ `caro_enabled` của nhóm (mặc định true).
    pub game_enabled: bool,
    /// Nhóm đang có game Nối Từ/Ghép Chữ (router kiểm tra trước).
    pub other_game_busy: bool,
    /// Thời gian hiện tại (ms epoch) — dùng cho TTL chọn chế độ + tháng BXH.
    pub now_ms: u64,
}

/// Dữ liệu đầu vào cho một tin nhắn thường (không có prefix).
#[derive(Debug, Clone)]
pub struct CaroIncoming<'a> {
    pub thread_id: &'a str,
    pub uid: &'a str,
    pub name: &'a str,
    /// Nội dung tin nhắn gốc (chưa lowercase).
    pub text: &'a str,
    pub is_admin: bool,
    pub game_enabled: bool,
    pub now_ms: u64,
}

/// Một câu trả lời gửi cho nhóm.
#[derive(Debug, Clone)]
pub enum CaroReply {
    /// Tin nhắn text thường.
    Text(String),
    /// Bàn cờ: router vẽ Canvas từ [`caro_canvas_spec`] rồi gửi kèm
    /// caption; nếu render lỗi thì gửi [`CaroReply::fallback_text`].
    Board {
        session: CaroSession,
        heading: &'static str,
        extra: Vec<String>,
    },
}

impl CaroReply {
    /// Caption bàn cờ (heading + chế độ/nước đi/lượt + extra) — y hệt
    /// `boardCaption` của JS (đã port trong engine).
    pub fn caption_text(&self) -> String {
        match self {
            CaroReply::Text(t) => t.clone(),
            CaroReply::Board { session, heading, extra } => {
                crate::caro::board_caption(session, heading, extra)
            }
        }
    }

    /// Text fallback khi render Canvas lỗi — y hệt `sendBoard` của JS:
    /// caption + bàn cờ text. Caption phải gồm cả `extra` (vd tên
    /// người vào phòng, lý do hủy ván khi `/caro off`): `board_message`
    /// không nhận extra nên dựng lại từ `board_caption` + `render_board`
    /// thay vì gọi nó (trước đây fallback làm rơi toàn bộ extra).
    pub fn fallback_text(&self) -> String {
        match self {
            CaroReply::Text(t) => t.clone(),
            CaroReply::Board { session, heading, extra } => {
                let caption = crate::caro::board_caption(session, heading, extra);
                let grid = crate::caro::render_board(&session.board);
                [caption, grid]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    }
}

/// Việc router phải làm sau khi gửi `replies` (theo thứ tự).
#[derive(Debug, Clone)]
pub enum CaroEffect {
    /// Hẹn 60 giây cho lượt hiện tại; hết giờ timer trong fun.rs gọi
    /// [`CaroHandler::handle_turn_timeout`] với ticket này.
    ScheduleTurn(TurnTicket),
    /// Hẹn 5 phút hủy phòng PvP; hết giờ timer trong fun.rs gọi
    /// [`CaroHandler::handle_lobby_timeout`] với ticket này.
    ScheduleLobby(LobbyTicket),
    /// Hủy timer phòng chờ đang chạy (khi có người join phòng PvP).
    CancelLobby,
    /// Ghi cờ `caro_enabled` vào ThreadData của nhóm.
    SetGameEnabled(bool),
    /// Hủy mọi timer Caro của thread rồi xóa session khỏi store.
    FinishGame,
}

/// Kết quả một lần xử lý lệnh: câu trả lời + việc router phải làm.
#[derive(Debug, Default)]
pub struct CaroOutput {
    pub replies: Vec<CaroReply>,
    pub effects: Vec<CaroEffect>,
}

impl CaroOutput {
    fn text(msg: impl Into<String>) -> Self {
        CaroOutput { replies: vec![CaroReply::Text(msg.into())], effects: vec![] }
    }

    fn board(session: CaroSession, heading: &'static str, extra: Vec<String>) -> Self {
        CaroOutput { replies: vec![CaroReply::Board { session, heading, extra }], effects: vec![] }
    }

    fn board_with(session: CaroSession, heading: &'static str, extra: Vec<String>, effects: Vec<CaroEffect>) -> Self {
        CaroOutput { replies: vec![CaroReply::Board { session, heading, extra }], effects }
    }
}

/// Kết quả kết thúc ván (để `settle` dùng chung cho thắng/hòa/đầu hàng/
 /// rời phòng/hết giờ).
struct SettleOutcome {
    draw: bool,
    winner_symbol: Option<char>,
    loser_symbol: Option<char>,
    /// "timeout" | "resign" | "leave" | None (thắng bằng nước đi).
    reason: Option<&'static str>,
}

/// Handler lệnh Caro — giữ lựa chọn chế độ đang chờ (TTL 55 giây).
/// Router giữ một instance (hoặc dùng [`caro_handler()`] toàn cục).
#[derive(Default)]
pub struct CaroHandler {
    /// key `"thread_id:uid"` → hạn chót (ms epoch).
    pending_mode: HashMap<String, u64>,
}

/// Handler toàn cục (một instance duy nhất cho cả process).
pub fn caro_handler() -> &'static std::sync::Mutex<CaroHandler> {
    static HANDLER: std::sync::OnceLock<std::sync::Mutex<CaroHandler>> = std::sync::OnceLock::new();
    HANDLER.get_or_init(|| std::sync::Mutex::new(CaroHandler::default()))
}

impl CaroHandler {
    pub fn new() -> Self {
        CaroHandler::default()
    }

    fn selection_key(thread_id: &str, uid: &str) -> String {
        format!("{thread_id}:{uid}")
    }

    /// Ghi nhớ lựa chọn chế độ đang chờ (y hệt `rememberModeSelection`).
    fn remember_mode_selection(&mut self, thread_id: &str, uid: &str, now: u64) {
        if thread_id.is_empty() || uid.is_empty() {
            return;
        }
        let key = Self::selection_key(thread_id, uid);
        self.pending_mode.insert(key, now + PENDING_MODE_SELECTION_MS);
        if self.pending_mode.len() > 500 {
            self.pending_mode.retain(|_, expires_at| *expires_at > now);
            if self.pending_mode.len() > 350 {
                // Vẫn quá tải: bỏ các mục hết hạn sớm nhất (xấp xỉ theo
                // thứ tự chèn — HashMap không đảm bảo thứ tự, nhưng việc
                // này chỉ là dọn rác, không ảnh hưởng đúng/sai).
                let mut keys: Vec<(String, u64)> =
                    self.pending_mode.iter().map(|(k, v)| (k.clone(), *v)).collect();
                keys.sort_by_key(|(_, exp)| *exp);
                for (k, _) in keys.into_iter().take(self.pending_mode.len() - 350) {
                    self.pending_mode.remove(&k);
                }
            }
        }
    }

    fn has_pending_mode_selection(&mut self, thread_id: &str, uid: &str, now: u64) -> bool {
        let key = Self::selection_key(thread_id, uid);
        match self.pending_mode.get(&key) {
            None => false,
            Some(&expires_at) => {
                if expires_at <= now {
                    self.pending_mode.remove(&key);
                    false
                } else {
                    true
                }
            }
        }
    }

    fn clear_mode_selection(&mut self, thread_id: &str, uid: &str) {
        self.pending_mode.remove(&Self::selection_key(thread_id, uid));
    }

    /// Tin nhắn thường có liên quan tới Caro không (port
    /// `shouldQueueIncoming`, trừ phần kiểm tra self/prefix do router làm).
    pub fn is_caro_message(&mut self, thread_id: &str, uid: &str, text: &str, now_ms: u64) -> bool {
        if thread_id.is_empty() || uid.is_empty() {
            return false;
        }
        let lower = text.trim().to_lowercase();
        if lower.is_empty() {
            return false;
        }
        if lower == "join caro" || ["lose", "leave", "stop"].contains(&lower.as_str()) {
            return true;
        }
        if parse_cell_choice(&lower).is_some() {
            return true;
        }
        let mode = parse_mode_choice(&lower);
        let explicit = is_explicit_mode_choice(&lower);
        mode.is_some() && (self.has_pending_mode_selection(thread_id, uid, now_ms) || explicit)
    }
}

// ── Xử lý lệnh ───────────────────────────────────────────────────────────────

impl CaroHandler {
    /// Kết thúc ván: tính sao, dựng câu thông báo, trả board kết thúc.
    /// `users` là store thống kê (router implement [`CaroUserStats`]).
    fn settle(
        &mut self,
        _store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        session: CaroSession,
        outcome: SettleOutcome,
        now_ms: u64,
    ) -> CaroOutput {
        let mut score_lines: Vec<String> = Vec::new();
        if outcome.draw {
            for symbol in ['X', 'O'] {
                if let Some(player) = session.player(symbol) {
                    if player.kind == PlayerKind::Human {
                        let mut data = users.load(&player.uid);
                        data.name = player.name.clone();
                        let delta = apply_game_result(&mut data, session.mode, GameResult::Draw, now_ms);
                        users.save(&player.uid, &data);
                        score_lines.push(score_line(&player.name, GameResult::Draw, Some(&delta)));
                    }
                }
            }
        } else if let Some(winner_symbol) = outcome.winner_symbol {
            let loser_symbol = outcome.loser_symbol.unwrap_or_else(|| if winner_symbol == 'X' { 'O' } else { 'X' });
            if let Some(winner) = session.player(winner_symbol) {
                if winner.kind == PlayerKind::Human {
                    let mut data = users.load(&winner.uid);
                    data.name = winner.name.clone();
                    let delta = apply_game_result(&mut data, session.mode, GameResult::Win, now_ms);
                    users.save(&winner.uid, &data);
                    score_lines.push(score_line(&winner.name, GameResult::Win, Some(&delta)));
                }
            }
            if let Some(loser) = session.player(loser_symbol) {
                if loser.kind == PlayerKind::Human {
                    let mut data = users.load(&loser.uid);
                    data.name = loser.name.clone();
                    let delta = apply_game_result(&mut data, session.mode, GameResult::Loss, now_ms);
                    users.save(&loser.uid, &data);
                    score_lines.push(score_line(&loser.name, GameResult::Loss, Some(&delta)));
                }
            }
        }

        let winner_name = outcome
            .winner_symbol
            .and_then(|s| session.player(s))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Người chơi".to_string());
        let mut title = if outcome.draw {
            "🤝 VÁN CARO HÒA!".to_string()
        } else {
            format!("🏆 {winner_name} THẮNG!")
        };
        let mut reason_line = String::new();
        match outcome.reason {
            Some("timeout") => {
                title = format!("⏰ HẾT GIỜ — {winner_name} THẮNG!");
                reason_line = "Người chơi đến lượt đã quá 60 giây.".to_string();
            }
            Some("resign") => reason_line = "Đối phương đã đầu hàng.".to_string(),
            Some("leave") => reason_line = "Đối phương đã rời phòng.".to_string(),
            _ => {}
        }
        let mut extra = vec![title];
        if !reason_line.is_empty() {
            extra.push(reason_line);
        }
        extra.extend(score_lines);
        extra.push("Gõ !caro solo hoặc !caro pvp để chơi ván mới.".to_string());
        CaroOutput::board_with(session, "⚔️ KẾT THÚC VÁN CARO", extra, vec![CaroEffect::FinishGame])
    }

    /// Sau một nước đi hợp lệ: Bot đánh tiếp nếu tới lượt Bot (solo);
    /// nếu ván kết thúc thì settle, không thì gửi board cập nhật + hẹn giờ.
    fn after_accepted_move(
        &mut self,
        store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        outcome: crate::caro::MoveOutcome,
        now_ms: u64,
    ) -> CaroOutput {
        if outcome.finished {
            return self.settle(
                store,
                users,
                outcome.session,
                SettleOutcome {
                    draw: outcome.draw,
                    winner_symbol: outcome.winner_symbol,
                    loser_symbol: None,
                    reason: None,
                },
                now_ms,
            );
        }
        let mut session = outcome.session;
        if session.mode == Mode::Solo {
            if let Some(current) = session.turn_player() {
                if current.kind == PlayerKind::Bot {
                    match store.bot_move(&session.thread_id) {
                        Ok(bot_outcome) => {
                            if bot_outcome.finished {
                                return self.settle(
                                    store,
                                    users,
                                    bot_outcome.session,
                                    SettleOutcome {
                                        draw: bot_outcome.draw,
                                        winner_symbol: bot_outcome.winner_symbol,
                                        loser_symbol: None,
                                        reason: None,
                                    },
                                    now_ms,
                                );
                            }
                            session = bot_outcome.session;
                        }
                        Err(_) => {
                            // Bot không đánh được (bàn đầy) — coi như hòa
                            // nếu bàn đã đầy, còn không thì giữ nguyên ván.
                            if session.board.iter().all(|c| c.is_some()) {
                                return self.settle(
                                    store,
                                    users,
                                    session,
                                    SettleOutcome { draw: true, winner_symbol: None, loser_symbol: None, reason: None },
                                    now_ms,
                                );
                            }
                        }
                    }
                }
            }
        }
        let latest = store.get(&session.thread_id).unwrap_or(session);
        let mut out = CaroOutput::board(latest.clone(), "⚔️ CẬP NHẬT BÀN CỜ CARO", vec!["✅ Đã ghi nhận nước đi.".to_string()]);
        if let Some(ticket) = store.schedule_turn_timeout(&latest.thread_id) {
            out.effects.push(CaroEffect::ScheduleTurn(ticket));
        }
        out
    }

    /// Hẹn giờ lượt cho session đang active (port `scheduleTurn`).
    fn schedule_turn_for(&mut self, store: &mut CaroStore, session: &CaroSession, out: &mut CaroOutput) {
        if session.status != Status::Active {
            return;
        }
        if let Some(ticket) = store.schedule_turn_timeout(&session.thread_id) {
            out.effects.push(CaroEffect::ScheduleTurn(ticket));
        }
    }

    /// Đánh một ô (port `handleMove`). Trả `None` khi tin nhắn này
    /// không phải nước đi hợp lệ cần xử lý (không phải người chơi /
    /// không có ván active) — router bỏ qua như JS (`return false`).
    fn handle_move(
        &mut self,
        store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        thread_id: &str,
        uid: &str,
        cell: u32,
        now_ms: u64,
    ) -> Option<CaroOutput> {
        let session = store.get(thread_id)?;
        if session.status != Status::Active {
            return None;
        }
        if !session.is_player(uid) {
            return None;
        }
        match store.play_move(thread_id, uid, cell) {
            Ok(outcome) => Some(self.after_accepted_move(store, users, outcome, now_ms)),
            Err(code) => {
                let msg = match code {
                    "NOT_TURN" => "⏳ Chưa đến lượt bạn.",
                    "OUT_OF_RANGE" => "⚠️ Ô không hợp lệ. Hãy nhập số từ 001 đến 256.",
                    "OCCUPIED" => "♻️ Ô này đã có quân. Hãy chọn ô khác.",
                    "NO_GAME" => "⚠️ Ván Caro đã kết thúc.",
                    "NOT_PLAYER" => "⚠️ Bạn không tham gia ván Caro này.",
                    _ => "⚠️ Không thể đánh ô này.",
                };
                Some(CaroOutput::text(msg))
            }
        }
    }

    /// Tham gia phòng PvP (port `joinRoom`).
    fn join_room(
        &mut self,
        store: &mut CaroStore,
        thread_id: &str,
        uid: &str,
        name: &str,
        game_enabled: bool,
    ) -> CaroOutput {
        if !game_enabled {
            return CaroOutput::text("🚫 Game Caro đã được Admin tắt trong nhóm này.");
        }
        match store.join(thread_id, uid, name) {
            Ok((session, _player)) => {
                let guest_symbol = if session.host_symbol == 'X' { 'O' } else { 'X' };
                let mut out = CaroOutput::board(
                    session.clone(),
                    "⚔️ BẮT ĐẦU VÁN CARO PvP",
                    vec![
                        format!("✅ {name} đã vào phòng và cầm quân {guest_symbol}."),
                        "X luôn đi trước, O đi sau.".to_string(),
                    ],
                );
                out.effects.push(CaroEffect::CancelLobby);
                self.schedule_turn_for(store, &session, &mut out);
                out
            }
            Err(code) => {
                let msg = match code {
                    "NO_GAME" => "⚠️ Chưa có phòng Caro. Gõ !caro pvp để tạo phòng.",
                    "NOT_WAITING" => "⚠️ Phòng Caro không còn chờ người tham gia.",
                    "OWNER_CANNOT_JOIN" => "⚠️ Bạn là chủ phòng; hãy chờ người chơi khác tham gia.",
                    "FULL" => "⚠️ Phòng Caro đã đủ 2 người.",
                    _ => "⚠️ Không thể tham gia phòng Caro.",
                };
                CaroOutput::text(msg)
            }
        }
    }

    /// `lose` / `leave` / `stop` (port `handleSpecial`).
    /// Trả `None` khi tin nhắn này không phải hành động cần xử lý
    /// (không có ván / không phải người chơi) — router bỏ qua.
    fn handle_special(
        &mut self,
        store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        thread_id: &str,
        uid: &str,
        action: &str,
        is_admin: bool,
        now_ms: u64,
    ) -> Option<CaroOutput> {
        let session = store.get(thread_id)?;
        match action {
            "lose" => match store.resign(thread_id, uid) {
                Ok(end) => Some(self.settle(
                    store,
                    users,
                    end.session,
                    SettleOutcome {
                        draw: false,
                        winner_symbol: Some(end.winner_symbol),
                        loser_symbol: Some(end.loser_symbol),
                        reason: Some("resign"),
                    },
                    now_ms,
                )),
                Err("NOT_PLAYER") => None,
                Err(_) => Some(CaroOutput::text("⚠️ Không có ván Caro đang chạy.")),
            },
            "leave" => match store.leave(thread_id, uid) {
                Ok(leave_outcome) => {
                    if leave_outcome.cancelled {
                        let mut out = CaroOutput::board(
                            leave_outcome.session,
                            "⚔️ PHÒNG CARO ĐÃ HỦY",
                            vec![
                                "👋 Chủ phòng đã rời phòng chờ.".to_string(),
                                "Ván đã hủy, không cộng/trừ sao.".to_string(),
                            ],
                        );
                        out.effects.push(CaroEffect::FinishGame);
                        Some(out)
                    } else if let Some(end) = leave_outcome.end {
                        Some(self.settle(
                            store,
                            users,
                            end.session,
                            SettleOutcome {
                                draw: false,
                                winner_symbol: Some(end.winner_symbol),
                                loser_symbol: Some(end.loser_symbol),
                                reason: Some("leave"),
                            },
                            now_ms,
                        ))
                    } else {
                        None
                    }
                }
                Err("NOT_PLAYER") => None,
                Err(_) => Some(CaroOutput::text("⚠️ Bạn không ở trong phòng Caro này.")),
            },
            "stop" => {
                if session.owner_id != uid && !is_admin {
                    return Some(CaroOutput::text("⛔ Chỉ chủ phòng hoặc Admin mới được hủy ván."));
                }
                let stopped = store.stop(thread_id).unwrap_or(session);
                let mut out = CaroOutput::board(
                    stopped,
                    "⚔️ CARO ĐÃ HỦY",
                    vec![
                        "🛑 Chủ phòng/Admin đã hủy ván.".to_string(),
                        "Không cộng/trừ sao.".to_string(),
                    ],
                );
                out.effects.push(CaroEffect::FinishGame);
                Some(out)
            }
            _ => None,
        }
    }

    /// Mở menu chọn chế độ (port `openModeMenu`): nếu đang có ván thì
    /// hiện bàn hiện tại, không thì ghi nhớ lựa chọn rồi gửi menu text.
    fn open_mode_menu(&mut self, store: &mut CaroStore, thread_id: &str, uid: &str, prefix: &str, now_ms: u64) -> CaroOutput {
        if let Some(current) = store.get(thread_id) {
            if current.status != Status::Ended {
                return CaroOutput::board(current, "⚔️ BÀN CỜ CARO HIỆN TẠI", vec![]);
            }
        }
        self.remember_mode_selection(thread_id, uid, now_ms);
        CaroOutput::text(mode_menu_text(prefix))
    }
}

// ── Lệnh `/caro ...` và tin nhắn thường ──────────────────────────────────────

impl CaroHandler {
    /// Xử lý `/caro ...` — port `runCommand` (giữ nguyên thứ tự nhánh).
    /// Trả `CaroOutput` rỗng khi lệnh không làm gì (vd `/caro lose`
    /// lúc không có ván — JS `return false`).
    pub fn handle_command(
        &mut self,
        store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        input: CaroInput<'_>,
    ) -> CaroOutput {
        let CaroInput { thread_id, uid, name, args, prefix, is_admin, game_enabled, other_game_busy, now_ms } = input;
        let prefix = if prefix.is_empty() { "/" } else { prefix };

        if args.is_empty() {
            return self.open_mode_menu(store, thread_id, uid, prefix, now_ms);
        }

        let action_text = args.join(" ").trim().to_string();
        let mut action = args[0].to_lowercase();
        let rest: Vec<String> = args[1..].iter().map(|a| a.to_lowercase()).collect();

        // Ván đang chạy + nhập số ô → đánh ô đó.
        let active_session = store.get(thread_id);
        if let Some(cmd_cell) = parse_cell_choice(&action_text) {
            if active_session.as_ref().is_some_and(|s| s.status == Status::Active) {
                return self
                    .handle_move(store, users, thread_id, uid, cmd_cell, now_ms)
                    .unwrap_or_default();
            }
        }

        // Lựa chọn chế độ "1"/"2"/"chọn 1"/"chọn 2".
        if let Some(mode) = parse_mode_choice(&action_text) {
            self.clear_mode_selection(thread_id, uid);
            action = match mode {
                Mode::Solo => "solo".to_string(),
                Mode::Pvp => "pvp".to_string(),
            };
        }

        if action == "help" {
            return CaroOutput::text(help_text(prefix));
        }

        if action == "on" || action == "off" {
            if !is_admin {
                return CaroOutput::text("⛔ Chỉ Admin bot mới được bật/tắt Game Caro.");
            }
            let enabled = action == "on";
            if !enabled {
                if let Some(stopped) = store.get(thread_id) {
                    store.stop(thread_id);
                    let mut out = CaroOutput::board(
                        stopped,
                        "⚔️ CARO ĐÃ HỦY",
                        vec![
                            "🚫 Admin đã tắt Game Caro trong nhóm.".to_string(),
                            "Ván đã hủy, không cộng/trừ sao.".to_string(),
                        ],
                    );
                    out.effects.push(CaroEffect::SetGameEnabled(false));
                    out.effects.push(CaroEffect::FinishGame);
                    return out;
                }
            }
            let mut out = CaroOutput::text(if enabled {
                "✅ Đã bật Game Caro trong nhóm hiện tại."
            } else {
                "🚫 Đã tắt Game Caro trong nhóm hiện tại."
            });
            out.effects.push(CaroEffect::SetGameEnabled(enabled));
            return out;
        }

        if action == "bxh" || action == "rank" {
            let mode = if rest.iter().any(|a| a == "solo") {
                Some(Mode::Solo)
            } else if rest.iter().any(|a| a == "pvp") {
                Some(Mode::Pvp)
            } else {
                None
            };
            let month_token = rest.iter().find(|a| {
                is_month_token(a) || ["thang", "tháng", "month"].contains(&a.as_str())
            });
            let month: Option<String> = month_token.map(|t| {
                if is_month_token(t) {
                    t.clone()
                } else {
                    current_month_key(now_ms)
                }
            });
            let rows: Vec<LeaderboardRow> = users
                .all()
                .into_iter()
                .map(|(uid, data)| {
                    let name = if data.name.is_empty() { uid.clone() } else { data.name.clone() };
                    LeaderboardRow { uid, name, data }
                })
                .collect();
            return CaroOutput::text(leaderboard_text(&rows, mode, month.as_deref()));
        }

        if action == "reset" {
            if !is_admin {
                return CaroOutput::text("⛔ Chỉ Admin bot mới được reset BXH Caro.");
            }
            let mode = if rest.iter().any(|a| a == "solo") {
                Some(Mode::Solo)
            } else if rest.iter().any(|a| a == "pvp") {
                Some(Mode::Pvp)
            } else {
                None
            };
            let all_users = rest.iter().any(|a| a == "all");
            let count = reset_scores(users, mode, all_users, uid);
            let scope = match mode {
                None => "toàn bộ".to_string(),
                Some(Mode::Solo) => "SOLO".to_string(),
                Some(Mode::Pvp) => "PVP".to_string(),
            };
            let keep = if mode.is_some() { " Số sao tổng vẫn được giữ nguyên." } else { "" };
            return CaroOutput::text(format!("✅ Đã reset {scope} Caro của {count} người dùng.{keep}"));
        }

        if action == "join" {
            return self.join_room(store, thread_id, uid, name, game_enabled);
        }

        if action == "board" || action == "status" {
            // Không còn ván đang chạy thì hiện BÀN CŨ đã nhớ (người chơi
            // quay lại nhóm sau khi rời vẫn xem lại được bàn vừa chơi —
            // JS nhớ bàn theo nhóm qua `boardCards`; Rust trước đây xóa
            // hẳn trong `finish()` nên chỉ còn câu báo không có ván).
            return match store
                .get(thread_id)
                .or_else(|| store.last_board(thread_id))
            {
                None => CaroOutput::text("⚠️ Nhóm hiện không có ván Caro."),
                Some(session) => CaroOutput::board(session, "⚔️ BÀN CỜ CARO HIỆN TẠI", vec![]),
            };
        }

        if action == "lose" || action == "leave" || action == "stop" {
            return self
                .handle_special(store, users, thread_id, uid, &action, is_admin, now_ms)
                .unwrap_or_default();
        }

        if !game_enabled {
            return CaroOutput::text("🚫 Game Caro đã được Admin tắt trong nhóm này.");
        }

        if action == "solo" || action == "pvp" {
            if other_game_busy {
                return CaroOutput::text(
                    "⚠️ Nhóm đang có game Nối Từ/Ghép Chữ. Hãy kết thúc game hiện tại trước khi mở Caro.",
                );
            }
        }

        if action == "solo" {
            let symbol = if rest.iter().any(|a| a == "o") { 'O' } else { 'X' };
            let order = if rest.iter().any(|a| a == "sau") {
                Some("sau")
            } else if rest.iter().any(|a| a == "truoc" || a == "trước") {
                Some("truoc")
            } else {
                None
            };
            let human_first = match order {
                Some(o) => o == "truoc",
                None => symbol == 'X',
            };
            return match store.start_solo(thread_id, uid, name, symbol, human_first) {
                Err(_) => CaroOutput::text("⚠️ Nhóm đang có ván Caro. Gõ board để xem hoặc stop để hủy."),
                Ok(mut session) => {
                    let mut opening = format!(
                        "✅ Bạn cầm quân {symbol}; {}.",
                        if human_first { "bạn đi trước" } else { "Bot AI đi trước" }
                    );
                    if !human_first {
                        match store.bot_move(thread_id) {
                            Ok(bot_outcome) => {
                                if bot_outcome.finished {
                                    return self.settle(
                                        store,
                                        users,
                                        bot_outcome.session,
                                        SettleOutcome {
                                            draw: bot_outcome.draw,
                                            winner_symbol: bot_outcome.winner_symbol,
                                            loser_symbol: None,
                                            reason: None,
                                        },
                                        now_ms,
                                    );
                                }
                                session = store.get(thread_id).unwrap_or(bot_outcome.session);
                                opening.push_str(&format!("\n🤖 Bot AI đã đánh ô {}.", bot_outcome.cell));
                            }
                            Err(_) => {}
                        }
                    }
                    let mut out = CaroOutput::board(session.clone(), "⚔️ BẮT ĐẦU CARO SOLO", vec![opening]);
                    self.schedule_turn_for(store, &session, &mut out);
                    out
                }
            };
        }

        if action == "pvp" {
            let symbol = if rest.iter().any(|a| a == "o") { 'O' } else { 'X' };
            return match store.start_pvp(thread_id, uid, name, symbol) {
                Err(_) => CaroOutput::text("⚠️ Nhóm đang có ván Caro. Gõ board để xem hoặc stop để hủy."),
                Ok(session) => {
                    let guest_symbol = if symbol == 'X' { 'O' } else { 'X' };
                    let mut out = CaroOutput::board(
                        session.clone(),
                        "⚔️ ĐÃ TẠO PHÒNG CARO PvP",
                        vec![
                            format!("👤 {}: quân {symbol}", session.player(symbol).map(|p| p.name.as_str()).unwrap_or(name)),
                            format!("🕹️ Đang chờ người chơi thứ hai (quân {guest_symbol})."),
                            "👉 Người khác gõ join caro hoặc !caro join để tham gia.".to_string(),
                            "⏳ Phòng tự hủy sau 5 phút nếu không có người tham gia.".to_string(),
                        ],
                    );
                    if let Some(ticket) = store.schedule_lobby_timeout(thread_id) {
                        out.effects.push(CaroEffect::ScheduleLobby(ticket));
                    }
                    out
                }
            };
        }

        CaroOutput::text(help_text(prefix))
    }

    /// Xử lý tin nhắn thường (không có prefix) — port `handleIncoming`.
    /// Trả `None` khi tin nhắn không liên quan tới Caro (router bỏ qua).
    pub fn handle_incoming(
        &mut self,
        store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        input: CaroIncoming<'_>,
    ) -> Option<CaroOutput> {
        let CaroIncoming { thread_id, uid, name, text, is_admin, game_enabled, now_ms } = input;
        if thread_id.is_empty() || uid.is_empty() {
            return None;
        }
        let lower = text.trim().to_lowercase();
        if lower.is_empty() {
            return None;
        }

        if lower == "join caro" {
            return Some(self.join_room(store, thread_id, uid, name, game_enabled));
        }
        if ["lose", "leave", "stop"].contains(&lower.as_str()) {
            return self.handle_special(store, users, thread_id, uid, &lower, is_admin, now_ms);
        }

        if let Some(cell) = parse_cell_choice(&lower) {
            if let Some(session) = store.get(thread_id) {
                if session.status == Status::Active {
                    if !game_enabled {
                        return Some(CaroOutput::text("🚫 Game Caro đã được Admin tắt trong nhóm này."));
                    }
                    return self.handle_move(store, users, thread_id, uid, cell, now_ms);
                }
            }
        }

        if let Some(mode) = parse_mode_choice(&lower) {
            let explicit = is_explicit_mode_choice(&lower);
            if self.has_pending_mode_selection(thread_id, uid, now_ms) || explicit {
                self.clear_mode_selection(thread_id, uid);
                let mode_arg = match mode {
                    Mode::Solo => "solo",
                    Mode::Pvp => "pvp",
                };
                return Some(self.handle_command(
                    store,
                    users,
                    CaroInput {
                        thread_id,
                        uid,
                        name,
                        args: vec![mode_arg.to_string()],
                        prefix: "/",
                        is_admin,
                        game_enabled,
                        other_game_busy: false,
                        now_ms,
                    },
                ));
            }
        }

        None
    }

    /// Hết giờ lượt 60 giây (timer trong fun.rs gọi khi `ScheduleTurn` nổ).
    /// Trả `None` khi ticket đã cũ (ván đã đánh nước khác) — bỏ qua.
    pub fn handle_turn_timeout(
        &mut self,
        store: &mut CaroStore,
        users: &mut dyn CaroUserStats,
        thread_id: &str,
        ticket: TurnTicket,
        now_ms: u64,
    ) -> Option<CaroOutput> {
        let session = store.validate_turn_timeout(thread_id, ticket, now_ms)?;
        let player = session.turn_player()?.clone();
        if player.kind != PlayerKind::Human {
            return None;
        }
        let end = store.resign_reason(thread_id, &player.uid, "timeout").ok()?;
        Some(self.settle(
            store,
            users,
            end.session,
            SettleOutcome {
                draw: false,
                winner_symbol: Some(end.winner_symbol),
                loser_symbol: Some(end.loser_symbol),
                reason: Some("timeout"),
            },
            now_ms,
        ))
    }

    /// Hết hạn phòng chờ 5 phút (timer trong fun.rs gọi khi `ScheduleLobby` nổ).
    /// Trả `None` khi ticket đã cũ (đã có người join) — bỏ qua.
    pub fn handle_lobby_timeout(
        &mut self,
        store: &mut CaroStore,
        thread_id: &str,
        ticket: LobbyTicket,
        now_ms: u64,
    ) -> Option<CaroOutput> {
        let session = store.expire_lobby(thread_id, ticket, now_ms)?;
        Some(CaroOutput::board_with(
            session,
            "⚔️ PHÒNG CARO HẾT HẠN",
            vec![
                "⌛ Phòng tự hủy vì 5 phút không có người tham gia.".to_string(),
                "Không cộng/trừ sao.".to_string(),
            ],
            vec![CaroEffect::FinishGame],
        ))
    }
}

/// Token tháng `"YYYY-MM"` (vd `2026-11`).
fn is_month_token(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 7
        && b[4] == b'-'
        && b[..4].iter().all(|c| c.is_ascii_digit())
        && b[5..].iter().all(|c| c.is_ascii_digit())
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caro::CaroStore;

    /// Store thống kê giả trong bộ nhớ (cho test).
    #[derive(Default)]
    struct FakeUsers {
        map: HashMap<String, CaroUserData>,
    }

    impl CaroUserStats for FakeUsers {
        fn load(&mut self, uid: &str) -> CaroUserData {
            self.map.get(uid).cloned().unwrap_or_default()
        }
        fn save(&mut self, uid: &str, data: &CaroUserData) {
            self.map.insert(uid.to_string(), data.clone());
        }
        fn all(&mut self) -> Vec<(String, CaroUserData)> {
            self.map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        }
    }

    fn input<'a>(thread_id: &'a str, uid: &'a str, name: &'a str, args: Vec<&'a str>) -> CaroInput<'a> {
        CaroInput {
            thread_id,
            uid,
            name,
            args: args.into_iter().map(|a| a.to_string()).collect(),
            prefix: "/",
            is_admin: false,
            game_enabled: true,
            other_game_busy: false,
            now_ms: 1_795_564_800_000,
        }
    }

    fn board_texts(out: &CaroOutput) -> Vec<String> {
        out.replies.iter().map(|r| r.caption_text()).collect()
    }

    #[test]
    fn parse_cell_choice_nhu_js() {
        assert_eq!(parse_cell_choice("125"), Some(125));
        assert_eq!(parse_cell_choice("001"), Some(1));
        assert_eq!(parse_cell_choice("chọn 125"), Some(125));
        assert_eq!(parse_cell_choice("chon 7"), Some(7));
        assert_eq!(parse_cell_choice("000"), Some(0));
        assert_eq!(parse_cell_choice("999"), Some(999));
        assert_eq!(parse_cell_choice("1000"), None);
        assert_eq!(parse_cell_choice("abc"), None);
        assert_eq!(parse_cell_choice("12a"), None);
        assert_eq!(parse_cell_choice(""), None);
        assert_eq!(parse_cell_choice("  42  "), Some(42));
    }

    #[test]
    fn parse_mode_choice_nhu_js() {
        assert_eq!(parse_mode_choice("1"), Some(Mode::Solo));
        assert_eq!(parse_mode_choice("2"), Some(Mode::Pvp));
        assert_eq!(parse_mode_choice("chọn 1"), Some(Mode::Solo));
        assert_eq!(parse_mode_choice("chon 2"), Some(Mode::Pvp));
        assert_eq!(parse_mode_choice("CHỌN 1"), Some(Mode::Solo));
        assert_eq!(parse_mode_choice("3"), None);
        assert_eq!(parse_mode_choice("12"), None);
        assert_eq!(parse_mode_choice("solo"), None);
    }

    #[test]
    fn thang_hien_tai_mui_gio_cong_7() {
        // 2026-11-25T00:00:00Z → 07:00+07 cùng ngày.
        assert_eq!(current_month_key(1_795_564_800_000), "2026-11");
        // 2026-11-30T17:00:00Z → 2026-12-01T00:00+07.
        assert_eq!(current_month_key(1_796_058_000_000), "2026-12");
        // 2026-11-30T16:59:59Z → vẫn 2026-11-30T23:59:59+07.
        assert_eq!(current_month_key(1_796_057_999_000), "2026-11");
    }

    #[test]
    fn diem_thang_thua_hoa_nhu_js() {
        let mut data = CaroUserData::default();
        let d = apply_game_result(&mut data, Mode::Solo, GameResult::Win, 1_795_564_800_000);
        assert_eq!((d.raw_delta, d.actual_delta, d.stars), (2, 2, 2));
        assert_eq!(data.solo.games, 1);
        assert_eq!(data.solo.wins, 1);
        assert_eq!(data.solo.points, 2);
        assert_eq!(data.months["2026-11"].solo.wins, 1);

        let d = apply_game_result(&mut data, Mode::Pvp, GameResult::Loss, 1_795_564_800_000);
        assert_eq!((d.raw_delta, d.actual_delta, d.stars), (-1, -1, 1));
        assert_eq!(data.pvp.losses, 1);

        // Thua khi đã 0 sao: không xuống dưới 0, delta thực tế = 0.
        let mut poor = CaroUserData::default();
        let d = apply_game_result(&mut poor, Mode::Solo, GameResult::Loss, 1_795_564_800_000);
        assert_eq!((d.raw_delta, d.actual_delta, d.stars), (-1, 0, 0));
        assert_eq!(score_line("An", GameResult::Loss, Some(&d)), "• An: 0⭐ (đã ở mức 0⭐) (hiện có 0⭐).");

        let mut data = CaroUserData::default();
        let d = apply_game_result(&mut data, Mode::Pvp, GameResult::Draw, 1_795_564_800_000);
        assert_eq!((d.raw_delta, d.actual_delta, d.stars), (0, 0, 0));
        assert_eq!(data.pvp.draws, 1);
        assert_eq!(score_line("Bình", GameResult::Draw, Some(&d)), "• Bình: hòa, không đổi sao.");
        assert_eq!(score_line("Bình", GameResult::Win, None), "• Bình: thắng ván này nhưng chưa lưu được sao.");
    }

    #[test]
    fn thang_5_quan_lien_tiep() {
        let mut store = CaroStore::default();
        store.start_pvp("t1", "u1", "An", 'X').unwrap();
        store.join("t1", "u2", "Bình").unwrap();
        // X: 1,2,3,4,5 (hàng đầu); O: 241,242,243,244.
        let moves = [
            ("u1", 1), ("u2", 241),
            ("u1", 2), ("u2", 242),
            ("u1", 3), ("u2", 243),
            ("u1", 4), ("u2", 244),
            ("u1", 5),
        ];
        let mut last = None;
        for (uid, cell) in moves {
            last = Some(store.play_move("t1", uid, cell).unwrap());
        }
        let outcome = last.unwrap();
        assert!(outcome.won, "X phải thắng với 5 quân hàng đầu");
        assert!(outcome.finished);
        assert!(!outcome.draw);
        assert_eq!(outcome.winner_symbol, Some('X'));
        assert_eq!(outcome.session.status, Status::Ended);
    }

    #[test]
    fn thang_cheo_va_doc() {
        // Thắng chéo: X ở (0,0),(1,1),(2,2),(3,3),(4,4) = ô 1,18,35,52,69.
        let mut store = CaroStore::default();
        store.start_pvp("t1", "u1", "An", 'X').unwrap();
        store.join("t1", "u2", "Bình").unwrap();
        let moves = [
            ("u1", 1), ("u2", 241),
            ("u1", 18), ("u2", 242),
            ("u1", 35), ("u2", 243),
            ("u1", 52), ("u2", 244),
            ("u1", 69),
        ];
        let mut last = None;
        for (uid, cell) in moves {
            last = Some(store.play_move("t1", uid, cell).unwrap());
        }
        assert!(last.unwrap().won);
    }

    #[test]
    fn hoa_khi_ban_day_ma_khong_ai_thang() {
        // Mẫu ô không có 5 quân liên tiếp theo bất kỳ hướng nào:
        // f(hàng, cột) = X nếu (hàng + 2*cột) % 4 < 2, còn lại O.
        // Đánh xen kẽ X/O để khớp lượt đi.
        let mut store = CaroStore::default();
        store.start_pvp("t1", "u1", "An", 'X').unwrap();
        store.join("t1", "u2", "Bình").unwrap();
        let mut x_cells = Vec::new();
        let mut o_cells = Vec::new();
        for row in 0..16usize {
            for col in 0..16usize {
                let cell = (row * 16 + col + 1) as u32;
                if (row + 2 * col) % 4 < 2 {
                    x_cells.push(cell);
                } else {
                    o_cells.push(cell);
                }
            }
        }
        assert_eq!((x_cells.len(), o_cells.len()), (128, 128));
        let mut last = None;
        for i in 0..128 {
            last = Some(store.play_move("t1", "u1", x_cells[i]).unwrap());
            assert!(!last.as_ref().unwrap().won, "không được thắng ở nước {}", i * 2 + 1);
            last = Some(store.play_move("t1", "u2", o_cells[i]).unwrap());
            assert!(!last.as_ref().unwrap().won, "không được thắng ở nước {}", i * 2 + 2);
        }
        let outcome = last.unwrap();
        assert!(outcome.draw, "bàn đầy mà không ai thắng thì hòa");
        assert!(outcome.finished);
        assert!(!outcome.won);
        assert_eq!(outcome.winner_symbol, None);
    }

    #[test]
    fn luat_luot_di_va_o_loi() {
        let mut store = CaroStore::default();
        store.start_pvp("t1", "u1", "An", 'X').unwrap();
        store.join("t1", "u2", "Bình").unwrap();
        // O đi trước → NOT_TURN.
        assert_eq!(store.play_move("t1", "u2", 100).unwrap_err(), "NOT_TURN");
        // Người ngoài → NOT_PLAYER.
        assert_eq!(store.play_move("t1", "u3", 100).unwrap_err(), "NOT_PLAYER");
        // Ô ngoài bàn → OUT_OF_RANGE.
        assert_eq!(store.play_move("t1", "u1", 0).unwrap_err(), "OUT_OF_RANGE");
        assert_eq!(store.play_move("t1", "u1", 257).unwrap_err(), "OUT_OF_RANGE");
        // Nước hợp lệ rồi đánh lại ô đó → OCCUPIED.
        store.play_move("t1", "u1", 100).unwrap();
        assert_eq!(store.play_move("t1", "u2", 100).unwrap_err(), "OCCUPIED");
        // Không có ván → NO_GAME.
        assert_eq!(store.play_move("t2", "u1", 1).unwrap_err(), "NO_GAME");
    }

    #[test]
    fn lenh_solo_va_bot_danh_truoc() {
        let mut h = CaroHandler::new();
        let mut store = CaroStore::default();
        let mut users = FakeUsers::default();
        // Không tham số → menu chọn chế độ.
        let out = h.handle_command(&mut store, &mut users, input("t1", "u1", "An", vec![]));
        assert_eq!(out.replies.len(), 1);
        assert!(board_texts(&out)[0].starts_with("⚔️ CARO 16×16 · CHỌN CHẾ ĐỘ"));
        // "1" sau khi mở menu → solo, X đi trước.
        let inc = CaroIncoming { thread_id: "t1", uid: "u1", name: "An", text: "1", is_admin: false, game_enabled: true, now_ms: 1_795_564_800_000 };
        let out = h.handle_incoming(&mut store, &mut users, inc).expect("chọn 1 phải mở solo");
        assert!(matches!(out.replies[0], CaroReply::Board { .. }));
        assert!(out.replies[0].caption_text().contains("BẮT ĐẦU CARO SOLO"));
        assert!(out.effects.iter().any(|e| matches!(e, CaroEffect::ScheduleTurn(_))));
        // Solo "sau": Bot đi trước, opening ghi nước Bot đã đánh.
        let mut h2 = CaroHandler::new();
        let mut store2 = CaroStore::default();
        let out = h2.handle_command(&mut store2, &mut users, input("t2", "u1", "An", vec!["solo", "sau"]));
        assert!(out.replies[0].caption_text().contains("Bot AI đi trước"));
        assert!(out.replies[0].caption_text().contains("Bot AI đã đánh ô"));
    }

    #[test]
    fn pvp_join_roi_dau_hang_tinh_sao() {
        let mut h = CaroHandler::new();
        let mut store = CaroStore::default();
        let mut users = FakeUsers::default();
        // Tạo phòng PvP.
        let out = h.handle_command(&mut store, &mut users, input("t1", "u1", "An", vec!["pvp"]));
        assert!(out.replies[0].caption_text().contains("ĐÃ TẠO PHÒNG CARO PvP"));
        assert!(out.effects.iter().any(|e| matches!(e, CaroEffect::ScheduleLobby(_))));
        // Người khác gõ "join caro".
        let inc = CaroIncoming { thread_id: "t1", uid: "u2", name: "Bình", text: "join caro", is_admin: false, game_enabled: true, now_ms: 1_795_564_800_000 };
        let out = h.handle_incoming(&mut store, &mut users, inc).expect("join caro phải vào phòng");
        assert!(out.replies[0].caption_text().contains("BẮT ĐẦU VÁN CARO PvP"));
        assert!(out.effects.iter().any(|e| matches!(e, CaroEffect::CancelLobby)));
        // Chủ phòng gõ "lose" → Bình thắng +2 sao, An thua −1 (đang 0 sao nên 0).
        let inc = CaroIncoming { thread_id: "t1", uid: "u1", name: "An", text: "lose", is_admin: false, game_enabled: true, now_ms: 1_795_564_800_000 };
        let out = h.handle_incoming(&mut store, &mut users, inc).expect("lose phải settle");
        let caption = out.replies[0].caption_text();
        assert!(caption.contains("🏆 Bình THẮNG!"), "caption: {caption}");
        assert!(caption.contains("Đối phương đã đầu hàng."), "caption: {caption}");
        assert!(caption.contains("• Bình: +2⭐ (hiện có 2⭐)."), "caption: {caption}");
        assert!(caption.contains("• An: 0⭐ (đã ở mức 0⭐) (hiện có 0⭐)."), "caption: {caption}");
        assert!(out.effects.iter().any(|e| matches!(e, CaroEffect::FinishGame)));
        // Sao đã lưu vào store giả.
        assert_eq!(users.map["u2"].stars, 2);
        assert_eq!(users.map["u1"].stars, 0);
        assert_eq!(users.map["u2"].pvp.wins, 1);
        assert_eq!(users.map["u1"].pvp.losses, 1);
    }

    #[test]
    fn help_va_bxh_text() {
        let text = help_text("/");
        assert!(text.starts_with("⚔️ GAME CỜ CARO 16×16"));
        assert!(text.contains("/caro solo [x/o] [truoc/sau] — Đấu Bot AI"));
        let rows = vec![
            LeaderboardRow { uid: "u1".into(), name: "An".into(), data: CaroUserData { name: "An".into(), stars: 5, solo: ModeStats { points: 5, wins: 3, losses: 1, draws: 0, games: 4 }, ..Default::default() } },
            LeaderboardRow { uid: "u2".into(), name: "Bình".into(), data: CaroUserData { name: "Bình".into(), stars: 9, solo: ModeStats { points: 2, wins: 1, losses: 0, draws: 0, games: 1 }, pvp: ModeStats { points: 7, wins: 4, losses: 0, draws: 0, games: 4 }, ..Default::default() } },
        ];
        let text = leaderboard_text(&rows, None, None);
        assert!(text.contains("🏆 BẢNG XẾP HẠNG CARO ALL"));
        // Xếp theo sao: Bình 9 sao trước An 5 sao.
        assert!(text.find("Bình").unwrap() < text.find("An").unwrap());
        assert!(text.contains("1. Bình — +9 sao | 5 thắng • 0 thua • 0 hòa"));
        assert_eq!(leaderboard_text(&[], None, None), "🏆 Chưa có dữ liệu BXH Caro ALL.");
    }

    #[test]
    fn spec_canvas_caro_dung_hinh_js() {
        let mut store = CaroStore::default();
        store.start_pvp("t1", "u1", "An", 'X').unwrap();
        store.join("t1", "u2", "Bình").unwrap();
        store.play_move("t1", "u1", 1).unwrap();
        let session = store.get("t1").unwrap();
        let spec = caro_canvas_spec(&session);
        assert_eq!(spec["type"], "caro");
        assert_eq!(spec["session"]["board"].as_array().unwrap().len(), 256);
        assert_eq!(spec["session"]["board"][0], "X");
        assert_eq!(spec["session"]["players"]["X"]["name"], "An");
        assert_eq!(spec["session"]["players"]["O"]["name"], "Bình");
        assert_eq!(spec["session"]["mode"], "pvp");
        assert_eq!(spec["session"]["status"], "active");
        assert_eq!(spec["session"]["turnSymbol"], "O");
        assert_eq!(spec["session"]["moves"], 1);
    }

    fn incoming(text: &str) -> CaroIncoming<'_> {
        CaroIncoming { thread_id: "t1", uid: "u1", name: "An", text, is_admin: false, game_enabled: true, now_ms: 1_795_564_800_000 }
    }
    #[test]
    fn tin_thuong_khong_phai_caro_duoc_bo_qua() {
        let mut h = CaroHandler::new();
        let mut store = CaroStore::default();
        let mut users = FakeUsers::default();
        assert!(!h.is_caro_message("t1", "u1", "xin chào mọi người", 1_795_564_800_000));
        assert!(h.is_caro_message("t1", "u1", "join caro", 1_795_564_800_000));
        assert!(h.is_caro_message("t1", "u1", "lose", 1_795_564_800_000));
        // Số ô luôn được coi là tin Caro (router sẽ bỏ qua nếu không có ván).
        assert!(h.is_caro_message("t1", "u1", "125", 1_795_564_800_000));
        // "1" cũng là số ô hợp lệ nên được coi là tin Caro; nhưng khi
        // không có ván và không chờ chọn chế độ thì handle_incoming bỏ qua.
        assert!(h.is_caro_message("t1", "u1", "1", 1_795_564_800_000));
        assert!(h.handle_incoming(&mut store, &mut users, incoming("1")).is_none());
        assert!(h.is_caro_message("t1", "u1", "chọn 1", 1_795_564_800_000));
        // Không có ván: "125" không làm gì.
        assert!(h.handle_incoming(&mut store, &mut users, incoming("125")).is_none());
        assert!(h.handle_incoming(&mut store, &mut users, incoming("lose")).is_none());
    }

    #[test]
    fn ban_cu_duoc_nho_sau_khi_roi_va_xem_lai_duoc_bang_board() {
        let mut h = CaroHandler::new();
        let mut store = CaroStore::default();
        let mut users = FakeUsers::default();
        // Mở ván solo, đánh 1 nước rồi rời (hủy ván).
        let out = h.handle_command(
            &mut store,
            &mut users,
            input("t9", "u1", "An", vec!["solo"]),
        );
        assert!(!out.replies.is_empty());
        let moved = h
            .handle_command(&mut store, &mut users, input("t9", "u1", "An", vec!["1"]))
            .replies;
        assert!(!moved.is_empty());
        let leave = h.handle_command(
            &mut store,
            &mut users,
            input("t9", "u1", "An", vec!["leave"]),
        );
        assert!(leave
            .effects
            .iter()
            .any(|e| matches!(e, CaroEffect::FinishGame)));
        // Adapter áp FinishGame -> finish(): bàn rời khỏi bàn chơi...
        assert!(store.get("t9").is_none() || store.get("t9").unwrap().status == Status::Ended);
        store.finish("t9");
        assert!(store.get("t9").is_none());
        // ...nhưng vẫn nhớ bàn cũ: /caro board hiện lại bàn đó.
        let board = h.handle_command(
            &mut store,
            &mut users,
            input("t9", "u1", "An", vec!["board"]),
        );
        assert_eq!(board.replies.len(), 1);
        assert!(matches!(
            board.replies[0],
            CaroReply::Board { .. }
        ));
        // Ván mới mở ra thì bàn cũ bị thay thế.
        let _ = h.handle_command(
            &mut store,
            &mut users,
            input("t9", "u1", "An", vec!["solo"]),
        );
        assert!(store.last_board("t9").is_none());
    }
}
