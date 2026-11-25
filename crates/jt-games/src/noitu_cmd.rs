//! Lớp lệnh `/noitu` (Nối Từ) — port từ `plugins/commands/noitu.js` (v1.0.0).
//!
//! Chủ sở hữu duy nhất của lớp lệnh Nối Từ trong jt-games. `crates/jt-commands/src/fun.rs`
//! chỉ còn adapter mỏng gọi sang đây (giữ nguyên signature `noitu(ctx)`).
//!
//! Các chế độ JS:
//! - `go` — Solo với Bot (thắng Bot +5⭐, sai 3 lần thua, mỗi lượt 60s).
//! - `classic` — Nối Từ theo lượt nhiều người trong nhóm.
//! - `q` — Nối Từ Tốc Độ 60s (đúng +1 điểm +1s, sai −5s).
//! - `room`/`join`/`start` — phòng PvP (mã 4 ký tự), tối đa 8 người.
//! - `gc` — Ghép Chữ, `check`/`words` — tra cứu từ điển.
//! - `bxh`/`rank` — bảng xếp hạng theo chế độ + tháng (UTC+7).
//! - `on`/`off` — bật/tắt game trong nhóm (Admin bot).
//! - `reset` — reset điểm BXH theo chế độ (Admin bot).
//!
//! Luật chơi và state machine nằm trong `crate::noitu` (`lib.rs`) — file này chỉ là
//! lớp lệnh: parse subcommand, gọi engine, xếp câu trả lời y hệt JS, trả về hiệu ứng
//! cho router/adapter (timer, gửi riêng, ghi cờ nhóm).
//!
//! Giới hạn honest (ghi như caro — không giấu):
//! - `gc` (Ghép Chữ) CHƯA port: engine `NoituStore`/`QuickStore`/`NoituRoomStore`
//!   không có store Ghép Chữ; lệnh trả stub rõ ràng, không giả vờ chơi.
//! - `check`/`words` CHƯA port: cần API từ điển online (`lookupVietnameseTerm`,
//!   `ghepChu.refreshApiWordPool`) — chưa có client HTTP từ điển trong Rust.
//! - Solo với Bot dùng kho cụm offline `SOLO_BOT_PHRASES` (~150 cụm) thay cho
//!   `noituBotAI.chooseReplyWithMeaning` — Bot không tra nghĩa online, nên các
//!   dòng "📖 Ý nghĩa: ..." của JS không có trong bản Rust.
//! - BXH/điểm dùng trait `NoituUserStats` (port logic từ
//!   `native/game-core-rs/src/noitu_ranking.rs`): adapter dùng `MemNoituStats`
//!   (trong bộ nhớ, restart mất); router sau này cài trait lên Users store thật
//!   (Supabase/JSON) thì BXH mới bền.
//! - Card hướng dẫn `renderCanvas("noitu-guide")` của JS chưa có renderer trong
//!   jt-canvas → lệnh help trả text như JS fallback.
//! - State ván chỉ trong bộ nhớ (`Games`); restart bot mất ván. Chưa có cờ
//!   `noitu_enabled` trong `ThreadData` — adapter tạm coi game luôn BẬT
//!   (khớp mặc định JS `noitu_enabled !== false`); router ghi cờ khi store có.
//! - Timer lượt solo (60s) / hết giờ quick (60s) là hiệu ứng `ScheduleSoloTurn` /
//!   `ScheduleQuickExpiry`: router phải hẹn giờ rồi gọi `handle_solo_timeout` /
//!   `handle_quick_timeout`. Adapter trong fun.rs chưa có timer thật nên chỉ ghi
//!   deadline vào store (giống caro).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::caro_cmd::current_month_key;
use crate::noitu::{
    NoituMode, NoituSession, NoituStatus, QuickSession, RoomStatus, SoloOutcome,
};
use crate::{clean_name, Games};

/// Tên lệnh JS.
pub const NOITU_NAME: &str = "noitu";
/// Alias JS.
pub const NOITU_ALIASES: &[&str] = &["nt"];
/// Role JS (0 = mọi người).
pub const NOITU_ROLE: u8 = 0;
/// Cooldown JS (giây).
pub const NOITU_COOLDOWN_SECS: u64 = 0;
/// Mô tả JS.
pub const NOITU_DESCRIPTION: &str = "Game nối từ theo lượt trong nhóm";
/// Nhóm JS.
pub const NOITU_CATEGORY: &str = "Game";
/// Cách dùng JS.
pub const NOITU_USAGE: &str = "nt [go|classic|gc|q|room|bxh|check|words|on|off|reset]";

/// Các chế độ BXH hợp lệ của JS (`nt bxh` / `nt reset`).
pub const NOITU_MODES: &[&str] = &["solo", "classic", "gc", "q", "room", "all"];

/// Thời gian mỗi lượt solo (ms) — khớp `SOLO_TURN_MS` của engine/JS.
pub const NOITU_SOLO_TURN_MS: u64 = 60_000;
/// Số lần sai tối đa trong ván solo — khớp `SOLO_MAX_WRONG` của engine/JS.
pub const NOITU_SOLO_MAX_WRONG: u32 = 3;
/// Thời gian ván tốc độ (ms) — khớp `QUICK_DURATION_MS` của engine/JS.
pub const NOITU_QUICK_DURATION_MS: u64 = 60_000;

/// Profile điểm Nối Từ của 1 người dùng — port từ
/// `native/game-core-rs/src/noitu_ranking.rs` (`data.noitu`).
///
/// JS lưu `points` (tổng), `moves`, `botWins`, `modes: {solo, classic, gc, q, room}`,
/// `months: { "YYYY-MM": {solo, classic, gc, q, room, all} }`, `name`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NoituUserData {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub points: f64,
    #[serde(default)]
    pub moves: f64,
    #[serde(default)]
    pub bot_wins: f64,
    #[serde(default)]
    pub modes: HashMap<String, f64>,
    #[serde(default)]
    pub months: HashMap<String, HashMap<String, f64>>,
}

/// Cộng điểm vào profile — port `add_score` của native/game-core-rs.
///
/// `points` được kẹp >= 0; tổng += delta; `moves` += 1 nếu `add_move`;
/// `botWins` += 1 nếu `add_bot_win`; nếu mode khác rỗng và != "all" thì cộng
/// vào `modes[mode]` và `months[month][mode]` + `months[month]["all"]`.
/// Luôn trả `true` (đã thay đổi) như JS.
pub fn add_score_to_profile(
    data: &mut NoituUserData,
    points: f64,
    mode: &str,
    month: &str,
    add_move: bool,
    add_bot_win: bool,
) -> bool {
    let delta = if points > 0.0 { points } else { 0.0 };
    data.points += delta;
    if add_move {
        data.moves += 1.0;
    }
    if add_bot_win {
        data.bot_wins += 1.0;
    }
    if !mode.is_empty() && mode != "all" {
        *data.modes.entry(mode.to_string()).or_insert(0.0) += delta;
        let row = data.months.entry(month.to_string()).or_default();
        *row.entry(mode.to_string()).or_insert(0.0) += delta;
        *row.entry("all".to_string()).or_insert(0.0) += delta;
    }
    true
}

/// Reset điểm của 1 chế độ — port `reset_profile` của native/game-core-rs.
///
/// mode "all" → xóa toàn bộ profile (`points`/`modes`/`months` về 0);
/// ngược lại `modes[mode]` → 0, `points` trừ đi phần đã xóa (kẹp 0),
/// từng tháng trừ tương ứng, mode "solo" còn reset `botWins` về 0.
/// Trả `false` khi profile trống (không có gì để reset).
pub fn reset_profile(data: &mut NoituUserData, mode: &str) -> bool {
    if mode == "all" {
        let had = data.points > 0.0 || !data.modes.is_empty() || !data.months.is_empty();
        data.points = 0.0;
        data.moves = 0.0;
        data.bot_wins = 0.0;
        data.modes.clear();
        data.months.clear();
        return had;
    }
    let removed = data.modes.get(mode).copied().unwrap_or(0.0);
    if removed <= 0.0 && data.points <= 0.0 {
        return false;
    }
    data.modes.insert(mode.to_string(), 0.0);
    data.points = (data.points - removed).max(0.0);
    for row in data.months.values_mut() {
        let m = row.get(mode).copied().unwrap_or(0.0);
        row.insert(mode.to_string(), 0.0);
        let all = row.get("all").copied().unwrap_or(0.0);
        row.insert("all".to_string(), (all - m).max(0.0));
    }
    if mode == "solo" {
        data.bot_wins = 0.0;
    }
    true
}

/// Một hàng BXH Nối Từ — port `leaderboard` của native/game-core-rs.
#[derive(Debug, Clone, PartialEq)]
pub struct NoituLeaderboardRow {
    pub uid: String,
    pub name: String,
    pub points: f64,
    pub moves: f64,
    pub bot_wins: f64,
}

/// Điểm dùng để xếp hạng theo chế độ/tháng — port `selected_points` của
/// native/game-core-rs.
fn selected_points(data: &NoituUserData, mode: &str, month: Option<&str>) -> f64 {
    match month {
        Some(m) => {
            let row = data.months.get(m);
            match row {
                Some(r) => {
                    if mode == "all" {
                        r.get("all").copied().unwrap_or(0.0)
                    } else {
                        r.get(mode).copied().unwrap_or(0.0)
                    }
                }
                None => 0.0,
            }
        }
        None => {
            if mode == "all" {
                data.points
            } else {
                data.modes.get(mode).copied().unwrap_or(0.0)
            }
        }
    }
}

/// Xếp hạng top 10 — port `leaderboard` của native/game-core-rs.
///
/// Lọc uid rỗng, điểm <= 0; tên = profile.name, rồi `data.name`, rồi uid;
/// sắp xếp điểm giảm dần, rồi moves giảm dần, giữ nguyên thứ tự DB khi hòa.
pub fn rank_leaderboard(
    rows: &[(String, NoituUserData)],
    mode: &str,
    month: Option<&str>,
) -> Vec<NoituLeaderboardRow> {
    let mut out: Vec<NoituLeaderboardRow> = rows
        .iter()
        .filter(|(uid, _)| !uid.is_empty())
        .map(|(uid, data)| NoituLeaderboardRow {
            uid: uid.clone(),
            name: if data.name.is_empty() {
                uid.clone()
            } else {
                data.name.clone()
            },
            points: selected_points(data, mode, month),
            moves: if data.moves >= 0.0 { data.moves } else { 0.0 },
            bot_wins: if data.bot_wins >= 0.0 { data.bot_wins } else { 0.0 },
        })
        .filter(|r| r.points > 0.0)
        .collect();
    // Sort ổn định: điểm giảm dần, rồi moves giảm dần.
    out.sort_by(|a, b| {
        b.points
            .partial_cmp(&a.points)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.moves
                    .partial_cmp(&a.moves)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    out.truncate(10);
    out
}

/// Định dạng điểm như JS (số nguyên thì in nguyên, không in `.0`).
pub fn format_noitu_points(points: f64) -> String {
    if points == points.trunc() {
        format!("{}", points as i64)
    } else {
        format!("{points}")
    }
}

/// Text BXH — khớp JS `run` nhánh bxh/rank (kể cả khi rỗng).
pub fn leaderboard_text(
    rows: &[NoituLeaderboardRow],
    mode: &str,
    month: Option<&str>,
) -> String {
    let mode_label = mode.to_uppercase();
    let month_suffix = month.map(|m| format!(" tháng {m}")).unwrap_or_default();
    if rows.is_empty() {
        return format!("🏆 Chưa có dữ liệu BXH Nối Từ {mode_label}{month_suffix}.");
    }
    let mut lines = vec![format!(
        "🏆 BẢNG XẾP HẠNG NỐI TỪ {mode_label}{}",
        month.map(|m| format!(" • {m}")).unwrap_or_default()
    )];
    lines.push(String::new());
    for (i, row) in rows.iter().enumerate() {
        let mut line = format!(
            "{}. {} — {} điểm",
            i + 1,
            row.name,
            format_noitu_points(row.points)
        );
        if mode == "all" && row.bot_wins > 0.0 {
            line.push_str(&format!(
                " · {} lần thắng AI",
                format_noitu_points(row.bot_wins)
            ));
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// Store điểm người dùng cho Nối Từ — router cài lên Users store thật
/// (Supabase/JSON) để BXH bền qua restart. Adapter dùng `MemNoituStats`.
pub trait NoituUserStats {
    /// Tải profile của 1 uid (trả profile rỗng nếu chưa có).
    fn load(&mut self, uid: &str) -> NoituUserData;
    /// Lưu profile; trả `false` khi không lưu được (điểm chưa đồng bộ).
    fn save(&mut self, uid: &str, data: &NoituUserData) -> bool;
    /// Tất cả profile (cho BXH). Mặc định rỗng.
    fn all(&mut self) -> Vec<(String, NoituUserData)> {
        Vec::new()
    }
}

/// Store điểm trong bộ nhớ — dùng cho adapter (khớp mẫu `MemUserStats` của caro).
/// Restart bot mất điểm (giống state ván); router thay bằng Users store thật.
#[derive(Debug, Default)]
pub struct MemNoituStats {
    map: HashMap<String, NoituUserData>,
}

impl NoituUserStats for MemNoituStats {
    fn load(&mut self, uid: &str) -> NoituUserData {
        self.map.get(uid).cloned().unwrap_or_default()
    }
    fn save(&mut self, uid: &str, data: &NoituUserData) -> bool {
        self.map.insert(uid.to_string(), data.clone());
        true
    }
    fn all(&mut self) -> Vec<(String, NoituUserData)> {
        self.map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// Store điểm Nối Từ toàn cục trong bộ nhớ (adapter dùng).
pub fn mem_noitu_stats() -> &'static Mutex<MemNoituStats> {
    static STATS: std::sync::OnceLock<std::sync::Mutex<MemNoituStats>> =
        std::sync::OnceLock::new();
    STATS.get_or_init(|| Mutex::new(MemNoituStats::default()))
}

/// Text help — y hệt JS `help(prefix, enabled)`.
pub fn help_text(prefix: &str, enabled: bool) -> String {
    let status = if enabled { "🟢 BẬT" } else { "🔴 TẮT" };
    [
        "📖 NỐI TỪ TIẾNG VIỆT - ĐẠI CHIẾN TỪ VỰNG".to_string(),
        format!("💤 Trạng thái: {status}"),
        String::new(),
        "🕹️ Chế độ chơi:".to_string(),
        format!("➜ {prefix}nt go : Đấu Solo với Bot (thắng bot +5⭐)"),
        format!("➜ {prefix}nt classic : Nối Từ theo lượt nhiều người"),
        format!("➜ {prefix}nt q : Nối từ tốc độ 60s (đúng +1s, sai -5s)"),
        format!("➜ {prefix}nt gc : Ghép Chữ vui nhộn"),
        format!("➜ {prefix}nt room : Mở phòng đấu nhóm nhiều người (PVP)"),
        String::new(),
        "👥 Phòng đấu nhóm:".to_string(),
        format!("➜ {prefix}nt join <mã> : Vào phòng chờ (Ví dụ: {prefix}nt join A1B2)"),
        format!("➜ {prefix}nt start : Chủ phòng bắt đầu ván (từ 2 người)"),
        format!("➜ {prefix}nt leave / stop : Rời phòng hoặc hủy ván"),
        "➜ skip : Bỏ qua câu đố ghép chữ (-5s)".to_string(),
        String::new(),
        "🏆 Xếp hạng & tiện ích:".to_string(),
        format!("➜ {prefix}nt bxh [solo | classic | gc | q | room | all] [YYYY-MM] : Bảng vàng cao thủ"),
        format!("➜ {prefix}nt check <từ> : Tra cứu ý nghĩa từ vựng"),
        format!("➜ {prefix}nt words : Xem số từ đang được nạp trong kho"),
        String::new(),
        "🖥️ Quản trị:".to_string(),
        format!("➜ {prefix}nt on / off : Bật hoặc Tắt game"),
        format!("➜ {prefix}nt reset [solo | classic | gc | q | room | all] : Reset BXH theo chế độ"),
        String::new(),
        format!("👉 Gõ {prefix}nt go hoặc {prefix}nt gc để chơi ngay!"),
    ]
    .join("\n")
}

/// Dòng "lượt tiếp theo" — y hệt JS `currentPlayerLine`.
fn current_player_line(session: &NoituSession) -> String {
    match session.current_player() {
        Some(p) => format!("🎯 Lượt tiếp theo: {}.", p.name),
        None => String::new(),
    }
}

/// Đầu vào của lệnh `/noitu` (đã qua prefix + alias).
pub struct NoituInput {
    pub thread_id: String,
    pub uid: String,
    pub name: String,
    /// Các token sau tên lệnh, giữ nguyên thứ tự (không lowercase).
    pub args: Vec<String>,
    pub prefix: String,
    /// Người gửi có phải admin bot không (JS `isAdmin`).
    pub is_admin: bool,
    /// Game có đang bật trong nhóm không (JS `isNoituEnabled`, mặc định BẬT).
    /// Adapter tạm truyền `true` vì `ThreadData` chưa có cờ `noitu_enabled`.
    pub game_enabled: bool,
    /// Nhóm đang có ván Ghép Chữ không (engine chưa có store này → adapter `false`).
    pub ghepchu_busy: bool,
    pub now_ms: u64,
}

/// Tin nhắn thường (không phải lệnh) có thể là nước đi Nối Từ.
pub struct NoituIncoming {
    pub thread_id: String,
    pub uid: String,
    pub name: String,
    /// Nội dung tin nhắn gốc (giữ nguyên, không lowercase).
    pub text: String,
    pub is_admin: bool,
    pub now_ms: u64,
}

/// Một câu trả lời của lớp lệnh Nối Từ.
#[derive(Debug, Clone)]
pub enum NoituReply {
    /// Text gửi vào nhóm.
    Text(String),
}

impl NoituReply {
    pub fn text(s: impl Into<String>) -> Self {
        NoituReply::Text(s.into())
    }
}

/// Hiệu ứng router/adapter phải thực thi sau khi handler trả về.
#[derive(Debug, Clone)]
pub enum NoituEffect {
    /// Hẹn giờ lượt solo: tới hạn gọi `handle_solo_timeout`.
    ScheduleSoloTurn { deadline_ms: u64 },
    /// Hủy timer lượt solo đang chờ (ván đã kết thúc sớm).
    CancelSoloTurn,
    /// Hẹn giờ hết 60s ván tốc độ: tới hạn gọi `handle_quick_timeout`.
    ScheduleQuickExpiry { deadline_ms: u64 },
    /// Hủy timer ván tốc độ đang chờ.
    CancelQuickExpiry,
    /// Ghi cờ `noitu_enabled` vào ThreadData (router viết store).
    SetGameEnabled(bool),
}

/// Kết quả của 1 lần xử lý (lệnh hoặc tin nhắn thường).
#[derive(Debug, Default)]
pub struct NoituOutput {
    pub replies: Vec<NoituReply>,
    pub effects: Vec<NoituEffect>,
}

impl NoituOutput {
    pub fn text(s: impl Into<String>) -> Self {
        NoituOutput {
            replies: vec![NoituReply::text(s)],
            effects: Vec::new(),
        }
    }
    pub fn empty() -> Self {
        NoituOutput::default()
    }
    pub fn with_effect(mut self, effect: NoituEffect) -> Self {
        self.effects.push(effect);
        self
    }
    /// Ghép các reply text thành 1 chuỗi (adapter fun.rs gửi 1 tin).
    pub fn joined_text(&self) -> String {
        let mut parts = Vec::new();
        for r in &self.replies {
            let NoituReply::Text(t) = r;
            parts.push(t.clone());
        }
        parts.join("\n")
    }
}

/// Handler lớp lệnh Nối Từ.
///
/// Giữ duy nhất 1 state: tập thread đã nhận cảnh báo "cụm không hợp lệ"
/// 1 lần (JS chỉ báo 1 lần mỗi ván — `invalidPhraseNoticeSent`).
/// Các ván đang chạy nằm trong `Games` (truyền vào từng lần gọi).
#[derive(Debug, Default)]
pub struct NoituHandler {
    invalid_notice_sent: HashSet<String>,
}

impl NoituHandler {
    pub fn new() -> Self {
        NoituHandler::default()
    }

    /// Tin nhắn thường này có phải nước đi / điều khiển của ván Nối Từ không?
    ///
    /// Khớp JS `handleActiveGameText`: phòng PvP đang chơi + người trong phòng,
    /// ván tốc độ + người mở ván, ván classic/solo đang chạy + người chơi
    /// → mọi tin nhắn của họ đều là input của game (kể cả chat thường).
    /// Không có ván → false (router để tin nhắn đi tiếp bình thường).
    pub fn is_noitu_message(&self, games: &Games, thread_id: &str, uid: &str) -> bool {
        if let Some(room) = games.noitu_rooms.get(thread_id) {
            if room.status == RoomStatus::Active {
                return room.players.iter().any(|p| p.uid == uid);
            }
        }
        if let Some(q) = games.noitu_quick.get(thread_id) {
            if q.status == crate::noitu::QuickStatus::Active && q.player_id == uid {
                return true;
            }
        }
        if let Some(s) = games.noitu.get(thread_id) {
            if s.status == NoituStatus::Active && s.is_player(uid) {
                return true;
            }
        }
        false
    }

    /// Ghi điểm 1 nước đi đúng vào BXH. Trả `false` khi không lưu được
    /// (router/adapter in thêm cảnh báo "điểm chưa đồng bộ" như JS).
    fn record_score(
        &self,
        users: &mut dyn NoituUserStats,
        uid: &str,
        name: &str,
        points: f64,
        mode: &str,
        add_move: bool,
        add_bot_win: bool,
        now_ms: u64,
    ) -> bool {
        let month = current_month_key(now_ms);
        let mut data = users.load(uid);
        if data.name.is_empty() {
            data.name = clean_name(name, uid);
        }
        add_score_to_profile(&mut data, points, mode, &month, add_move, add_bot_win);
        users.save(uid, &data)
    }

    /// Text kết thúc ván tốc độ — y hệt JS `finishQuickNoitu`.
    fn quick_finish_text(session: &QuickSession, caption: &str) -> String {
        [
            caption.to_string(),
            "🏁 KẾT THÚC NỐI TỪ TỐC ĐỘ".to_string(),
            format!("👤 {}", session.player_name),
            format!("⭐ Điểm: {}", session.score),
            format!("✅ Đúng: {} · ❌ Sai: {}", session.correct, session.wrong),
        ]
        .join("\n")
    }

    /// Kết thúc ván solo: dừng timer, trả text theo outcome — y hệt JS
    /// `finishSoloTimeout` / `finishSoloLoss` / các nhánh `finishSolo`.
    ///
    /// `loss_reason` chỉ dùng cho outcome `Loss` (lý do thua, JS in trước
    /// dòng kết thúc). `reward` = true khi người thắng Bot (+5⭐ đã ghi trước).
    fn finish_solo_text(
        &self,
        games: &mut Games,
        users: &mut dyn NoituUserStats,
        thread_id: &str,
        outcome: SoloOutcome,
        loss_reason: Option<&str>,
        now_ms: u64,
    ) -> NoituOutput {
        let Some(finished) = games.noitu.finish_solo(thread_id, outcome) else {
            return NoituOutput::text("⚠️ Ván Solo đã kết thúc hoặc không còn hợp lệ.");
        };
        let score = finished.score;
        let mut out = NoituOutput::empty();
        out.effects.push(NoituEffect::CancelSoloTurn);
        match outcome {
            SoloOutcome::Timeout => {
                out.replies.push(NoituReply::text(format!(
                    "⏱️ Hết giờ! **-0⭐** phạt.\n🏁 Ván Nối Từ Solo đã kết thúc.\n⭐ Ván này bạn được **{score}⭐**."
                )));
            }
            SoloOutcome::Loss => {
                let reason = loss_reason.unwrap_or("Bạn đã thua ván Nối Từ Solo.");
                out.replies.push(NoituReply::text(format!(
                    "❌ {reason}\n🏁 Bạn đã thua ván Nối Từ Solo.\n⭐ Ván này bạn được **{score}⭐**."
                )));
            }
            SoloOutcome::Forfeit => {
                out.replies.push(NoituReply::text(format!(
                    "❌ 🏳️ Bạn đã chủ động chịu thua.\n🏁 Bạn đã thua ván Nối Từ Solo.\n⭐ Ván này bạn được **{score}⭐**."
                )));
            }
            SoloOutcome::AiWin => {
                let human_uid = finished.session.human_uid.clone();
                let human_name = finished
                    .session
                    .players
                    .iter()
                    .find(|p| p.uid == human_uid)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                let saved = if !human_uid.is_empty() {
                    self.record_score(
                        users, &human_uid, &human_name, 5.0, "solo", false, true, now_ms,
                    )
                } else {
                    false
                };
                let reward = if saved {
                    "🎁 Đã cộng 5⭐ vào bảng điểm Nối Từ của bạn."
                } else {
                    "⚠️ Bạn thắng, nhưng chưa lưu được điểm. Hãy kiểm tra database rồi thử lại với Admin."
                };
                out.replies.push(NoituReply::text(format!(
                    "🏆 BẠN ĐÃ THẮNG JOHNTRAN AI!\n🤖 AI không tìm được cụm từ có nghĩa bắt đầu bằng tiếng **{}**.\n⭐ Ván này bạn được **{score}⭐**.\n{reward}",
                    finished.session.current.last
                )));
            }
            SoloOutcome::AiError => {
                let human_uid = finished.session.human_uid.clone();
                let human_name = finished
                    .session
                    .players
                    .iter()
                    .find(|p| p.uid == human_uid)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                if !human_uid.is_empty() {
                    self.record_score(users, &human_uid, &human_name, 5.0, "solo", false, true, now_ms);
                }
                out.replies.push(NoituReply::text(
                    "🏆 AI gặp lỗi nối từ. Bạn thắng ván này và được +5⭐!",
                ));
            }
            SoloOutcome::Stopped => {
                out.replies.push(NoituReply::text(
                    "🛑 Đã dừng ván Nối Từ Solo. Không cộng thêm điểm thưởng.",
                ));
            }
        }
        out
    }

    /// Bot solo trả lời sau nước đúng của người chơi — port JS `playSoloBotTurn`.
    ///
    /// Không có cụm trả lời → người thắng Bot (+5⭐). Bot đánh lỗi → `ai_error`.
    /// Thành công → text lượt Bot + hẹn giờ lượt solo mới.
    fn solo_bot_turn(
        &mut self,
        games: &mut Games,
        users: &mut dyn NoituUserStats,
        thread_id: &str,
        now_ms: u64,
    ) -> NoituOutput {
        let Some(session) = games.noitu.get(thread_id) else {
            return NoituOutput::text("⚠️ Ván Solo đã kết thúc.");
        };
        if session.mode != NoituMode::SoloBot || session.status != NoituStatus::Active {
            return NoituOutput::text("⚠️ Ván Solo đã kết thúc.");
        }
        let Some(reply) = crate::noitu::NoituStore::bot_reply(&session) else {
            return self.finish_solo_text(games, users, thread_id, SoloOutcome::AiWin, None, now_ms);
        };
        match games.noitu.bot_play(thread_id, &reply) {
            Ok(result) => {
                let deadline = games
                    .noitu
                    .begin_solo_turn(thread_id, now_ms)
                    .map(|(d, _)| d);
                let mut out = NoituOutput::text(format!(
                    "🤖 JOHNTRAN AI: **{}**\n\n👉 Đến lượt bạn, hãy nối từ bắt đầu bằng **{}**.\n⏱️ Còn **60 giây**.\n✅ Đúng **+1⭐** | ❌ Sai **3 lần thì thua**. Gõ **lose** để chịu thua.",
                    result.phrase.display, result.phrase.last
                ));
                if let Some(d) = deadline {
                    out.effects.push(NoituEffect::ScheduleSoloTurn { deadline_ms: d });
                }
                out
            }
            Err(_) => {
                self.finish_solo_text(games, users, thread_id, SoloOutcome::AiError, None, now_ms)
            }
        }
    }

    /// Xử lý lệnh `/noitu ...` — port JS `run`.
    ///
    /// Thứ tự nhánh y hệt JS: help → on/off → check → words → reset →
    /// cổng tắt game → gc → q → room → skip → start → go → classic →
    /// join → leave → pass → stop → bxh/rank → help.
    ///
    /// Lưu ý: `lose`/`thua` KHÔNG có trong JS `run` (chúng là tin nhắn thường
    /// trong `handleSoloBotText`) nên không có nhánh ở đây — adapter chuyển
    /// chúng sang `handle_incoming`.
    pub fn handle_command(
        &mut self,
        games: &mut Games,
        users: &mut dyn NoituUserStats,
        input: NoituInput,
    ) -> NoituOutput {
        let prefix = input.prefix.clone();
        let action = input
            .args
            .first()
            .map(|a| a.to_lowercase())
            .unwrap_or_else(|| "help".to_string());
        let rest: Vec<String> = input.args.iter().skip(1).cloned().collect();

        // help / không có action → guide (text; Canvas "noitu-guide" chưa có).
        if action == "help" || input.args.is_empty() {
            return NoituOutput::text(help_text(&prefix, input.game_enabled));
        }

        // on / off — Admin bot.
        if action == "on" || action == "off" {
            if !input.is_admin {
                return NoituOutput::text("⛔ Chỉ Admin bot mới được bật/tắt Nối Từ.");
            }
            if action == "on" {
                return NoituOutput::text("✅ Đã bật Nối Từ trong nhóm hiện tại.")
                    .with_effect(NoituEffect::SetGameEnabled(true));
            }
            // off: dừng mọi ván đang chạy rồi tắt.
            games.noitu.stop(&input.thread_id);
            games.noitu_quick.remove(&input.thread_id);
            games.noitu_rooms.finish(&input.thread_id);
            let mut out = NoituOutput::text(
                "🚫 Đã tắt Nối Từ trong nhóm hiện tại. Các ván đang chạy đã được hủy.",
            );
            out.effects.push(NoituEffect::SetGameEnabled(false));
            out.effects.push(NoituEffect::CancelSoloTurn);
            out.effects.push(NoituEffect::CancelQuickExpiry);
            return out;
        }

        // check <từ> — cần API từ điển online (chưa port).
        if action == "check" {
            let term = rest.join(" ").trim().to_string();
            if term.is_empty() {
                return NoituOutput::text(format!(
                    "📖 Cách dùng: {prefix}nt check <từ hoặc cụm từ>"
                ));
            }
            if term.chars().count() > 80 {
                return NoituOutput::text("⚠️ Từ cần tra cứu quá dài.");
            }
            return NoituOutput::text(
                "⚠️ Tra cứu từ điển (nt check) cần API từ điển online, chưa được port (xem báo cáo).",
            );
        }

        // words — cần API từ điển online (chưa port).
        if action == "words" {
            return NoituOutput::text(
                "⚠️ Kho từ vựng (nt words) cần API từ điển online, chưa được port (xem báo cáo).",
            );
        }

        // reset [mode] — Admin bot.
        if action == "reset" {
            if !input.is_admin {
                return NoituOutput::text("⛔ Chỉ Admin bot mới được reset BXH Nối Từ.");
            }
            let mode = rest
                .first()
                .map(|m| m.to_lowercase())
                .unwrap_or_else(|| "all".to_string());
            if !NOITU_MODES.contains(&mode.as_str()) {
                return NoituOutput::text(format!(
                    "⚠️ Cách dùng: {prefix}nt reset [solo|classic|gc|q|room|all]"
                ));
            }
            let mut count = 0usize;
            for (uid, mut data) in users.all() {
                if reset_profile(&mut data, &mode) {
                    if users.save(&uid, &data) {
                        count += 1;
                    }
                }
            }
            return NoituOutput::text(format!(
                "✅ Đã reset điểm Nối Từ chế độ {} của {count} người dùng.",
                mode.to_uppercase()
            ));
        }

        // Cổng tắt game (JS chỉ chặn các action mở ván).
        if !input.game_enabled
            && matches!(
                action.as_str(),
                "gc" | "q" | "room" | "go" | "classic" | "start" | "join"
            )
        {
            return NoituOutput::text(format!(
                "🚫 Game Nối Từ đang tắt trong nhóm này. Admin dùng {prefix}nt on để bật lại."
            ));
        }

        // gc — Ghép Chữ chưa port.
        if action == "gc" {
            return NoituOutput::text(
                "⚠️ Ghép Chữ (nt gc) chưa được port trong đợt này (xem báo cáo).",
            );
        }

        // q — Nối Từ Tốc Độ.
        if action == "q" {
            if games.noitu.is_active(&input.thread_id)
                || games.noitu_rooms.get(&input.thread_id).is_some()
                || input.ghepchu_busy
                || games.caro.is_busy(&input.thread_id)
            {
                return NoituOutput::text(
                    "⚠️ Nhóm đang có game khác. Hãy kết thúc game hiện tại trước khi mở Nối Từ Tốc Độ.",
                );
            }
            return match games
                .noitu_quick
                .start(&input.thread_id, &input.uid, &input.name)
            {
                Err(_) => NoituOutput::text("⚠️ Nhóm đang có ván Nối Từ Tốc Độ."),
                Ok(session) => {
                    let mut out = NoituOutput::text(format!(
                        "⚡ NỐI TỪ TỐC ĐỘ — 60 GIÂY\n🧩 Từ mở màn: {}\n👉 Trả lời trực tiếp bằng cụm 2–4 tiếng, bắt đầu bằng tiếng cuối của cụm hiện tại.\n✅ Đúng: +1 điểm, +1 giây · ❌ Sai: -5 giây.\n🛑 Gõ stop để kết thúc. Chỉ người mở ván được trả lời.",
                        session.current.display
                    ));
                    out.effects.push(NoituEffect::ScheduleQuickExpiry {
                        deadline_ms: session.deadline_ms,
                    });
                    out
                }
            };
        }

        // room — tạo phòng PvP.
        if action == "room" {
            if games.noitu.is_active(&input.thread_id)
                || games.noitu_quick.is_active(&input.thread_id)
                || input.ghepchu_busy
                || games.caro.is_busy(&input.thread_id)
            {
                return NoituOutput::text(
                    "⚠️ Nhóm đang có game khác. Hãy kết thúc game hiện tại trước khi mở phòng Nối Từ.",
                );
            }
            return match games
                .noitu_rooms
                .create(&input.thread_id, &input.uid, &input.name)
            {
                Err("ROOM_EXISTS") => {
                    let room = games.noitu_rooms.get(&input.thread_id);
                    match room {
                        Some(r) => NoituOutput::text(format!(
                            "⚠️ Phòng đã tồn tại: {} · {}/{} người. Gõ /nt join {} để tham gia.",
                            r.code,
                            r.players.len(),
                            crate::noitu::ROOM_MAX_PLAYERS,
                            r.code
                        )),
                        None => NoituOutput::text("⚠️ Không thể tạo phòng Nối Từ."),
                    }
                }
                Err(_) => NoituOutput::text("⚠️ Không thể tạo phòng Nối Từ."),
                Ok(room) => NoituOutput::text(format!(
                    "🏠 PHÒNG NỐI TỪ PvP ĐÃ TẠO\n🔑 Mã phòng: {}\n👑 Chủ phòng: {}\n👥 Người chơi: 1/{}\n\n👉 Thành viên nhập /nt join {} để tham gia.\n▶️ Chủ phòng nhập /nt start khi có ít nhất 2 người.",
                    room.code,
                    room.owner_name,
                    crate::noitu::ROOM_MAX_PLAYERS,
                    room.code
                )),
            };
        }

        // skip — chỉ dùng trong Ghép Chữ (chưa port).
        if action == "skip" {
            return NoituOutput::text(
                "⚠️ Ghép Chữ (nt gc) chưa được port trong đợt này (xem báo cáo).",
            );
        }

        // start — bắt đầu phòng PvP đang chờ.
        if action == "start" {
            if games.noitu_rooms.get(&input.thread_id).is_none() {
                return NoituOutput::text(format!(
                    "⚠️ Chưa có phòng PvP đang chờ. Gõ {prefix}nt room để tạo phòng, hoặc {prefix}nt classic để chơi Nối Từ theo lượt."
                ));
            }
            return match games.noitu_rooms.start(&input.thread_id, &input.uid) {
                Err("NO_ROOM") => NoituOutput::text("⚠️ Chưa có phòng Nối Từ đang chờ."),
                Err("NOT_OWNER") => {
                    NoituOutput::text("⛔ Chỉ chủ phòng mới được bắt đầu.")
                }
                Err("NEED_TWO_PLAYERS") => {
                    NoituOutput::text("⚠️ Cần ít nhất 2 người chơi.")
                }
                Err(_) => NoituOutput::text("⚠️ Không thể bắt đầu phòng Nối Từ."),
                Ok(room) => {
                    let Some(session) = room.game.clone() else {
                        return NoituOutput::text("⚠️ Không thể bắt đầu phòng Nối Từ.");
                    };
                    let names: Vec<String> = session
                        .players
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("{}. {}", i + 1, p.name))
                        .collect();
                    NoituOutput::text(format!(
                        "⚔️ NỐI TỪ PvP — BẮT ĐẦU!\n🔑 Phòng: {}\n👥 Người chơi:\n{}\n\n🧩 Từ mở màn: {}\n👉 Trả lời trực tiếp theo lượt, mỗi cụm gồm 2–4 tiếng.\n{}",
                        room.code,
                        names.join("\n"),
                        session.current.display,
                        current_player_line(&session)
                    ))
                }
            };
        }

        // go — Solo với Bot.
        if action == "go" {
            if games.noitu_quick.is_active(&input.thread_id) {
                return NoituOutput::text("⚠️ Nhóm đang có ván Nối Từ Tốc Độ…");
            }
            if games.noitu_rooms.get(&input.thread_id).is_some() {
                return NoituOutput::text("⚠️ Nhóm đang có phòng Nối Từ…");
            }
            if input.ghepchu_busy {
                return NoituOutput::text("⚠️ Nhóm đang có ván Ghép Chữ…");
            }
            if games.caro.is_busy(&input.thread_id) {
                return NoituOutput::text("⚠️ Nhóm đang có ván Caro…");
            }
            return match games
                .noitu
                .create_solo(&input.thread_id, &input.uid, &input.name)
            {
                Err(_) => {
                    NoituOutput::text("⚠️ Nhóm đang có ván Nối Từ. Hãy kết thúc ván hiện tại trước.")
                }
                Ok(session) => {
                    let deadline = games
                        .noitu
                        .begin_solo_turn(&input.thread_id, input.now_ms)
                        .map(|(d, _)| d);
                    let mut out = NoituOutput::text(format!(
                        "🎮 VÁN MỚI NỐI TỪ CÙNG BOT!\n\n🔤 Từ khởi đầu: **{}**\n\n👉 Bạn ghép tiếp từ bắt đầu bằng **{}** nhé!\n⏱️ Bạn có **60 giây** cho mỗi lượt.\n✅ Đúng **+1⭐** | ❌ Sai **3 lần thì thua**.\n🏳️ Gõ **lose** để chịu thua bất cứ lúc nào.",
                        session.current.display, session.current.last
                    ));
                    if let Some(d) = deadline {
                        out.effects.push(NoituEffect::ScheduleSoloTurn { deadline_ms: d });
                    }
                    out
                }
            };
        }

        // classic — ván theo lượt trong nhóm.
        if action == "classic" {
            if games.noitu_quick.is_active(&input.thread_id) {
                return NoituOutput::text("⚠️ Nhóm đang có ván Nối Từ Tốc Độ…");
            }
            if games.noitu_rooms.get(&input.thread_id).is_some() {
                return NoituOutput::text("⚠️ Nhóm đang có phòng Nối Từ…");
            }
            if input.ghepchu_busy {
                return NoituOutput::text("⚠️ Nhóm đang có ván Ghép Chữ…");
            }
            if games.caro.is_busy(&input.thread_id) {
                return NoituOutput::text("⚠️ Nhóm đang có ván Caro…");
            }
            return match games
                .noitu
                .start(&input.thread_id, &input.uid, &input.name)
            {
                Err(_) => {
                    NoituOutput::text("⚠️ Nhóm đang có ván Nối Từ. Gõ join để vào lượt.")
                }
                Ok(session) => NoituOutput::text(format!(
                    "🔗 ĐÃ BẮT ĐẦU GAME NỐI TỪ\n\n🧩 Từ mở màn: {}\n👥 Người chơi: 1\n👉 Chủ ván nhập cụm từ bắt đầu bằng tiếng cuối của từ mở màn.\n📌 Gõ {prefix}nt join để những người khác tham gia.",
                    session.current.display
                )),
            };
        }

        // join — vào phòng PvP theo mã, hoặc vào ván classic.
        if action == "join" {
            if let Some(code) = rest.first() {
                let code = code.to_uppercase();
                return match games
                    .noitu_rooms
                    .join(&input.thread_id, &code, &input.uid, &input.name)
                {
                    Err("ROOM_NOT_FOUND") => {
                        NoituOutput::text(format!("⚠️ Không tìm thấy phòng {code}."))
                    }
                    Err("WRONG_GROUP") => {
                        NoituOutput::text(format!("⚠️ Phòng {code} không thuộc nhóm này."))
                    }
                    Err("NOT_WAITING") => NoituOutput::text(format!(
                        "⚠️ Phòng {code} đã bắt đầu hoặc đã kết thúc."
                    )),
                    Err("ALREADY_JOINED") => {
                        NoituOutput::text(format!("⚠️ Bạn đã ở trong phòng {code}."))
                    }
                    Err("FULL") => NoituOutput::text(format!("⚠️ Phòng {code} đã đầy.")),
                    Err(_) => {
                        NoituOutput::text(format!("⚠️ Không thể tham gia phòng {code}."))
                    }
                    Ok((room, _player)) => NoituOutput::text(format!(
                        "✅ {} đã tham gia phòng {} ({}/{}).\n👑 Chủ phòng: {}. Gõ /nt start khi đủ người.",
                        clean_name(&input.name, &input.uid),
                        room.code,
                        room.players.len(),
                        crate::noitu::ROOM_MAX_PLAYERS,
                        room.owner_name
                    )),
                };
            }
            // Không có mã → vào ván classic.
            if let Some(session) = games.noitu.get(&input.thread_id) {
                if session.mode == NoituMode::SoloBot {
                    return NoituOutput::text(
                        "⚠️ Đây là ván Solo với AI, không nhận thêm người chơi.",
                    );
                }
            }
            return match games
                .noitu
                .join(&input.thread_id, &input.uid, &input.name)
            {
                Err("NO_GAME") => NoituOutput::text(format!(
                    "⚠️ Chưa có ván. Gõ {prefix}nt go để tạo ván."
                )),
                Err("ALREADY_JOINED") => NoituOutput::text("Bạn đã ở trong ván."),
                Err(_) => NoituOutput::text("⚠️ Không thể tham gia ván."),
                Ok((session, _player)) => NoituOutput::text(format!(
                    "✅ {} đã tham gia. Hiện có {} người chơi.\n{}",
                    clean_name(&input.name, &input.uid),
                    session.players.len(),
                    current_player_line(&session)
                )),
            };
        }

        // leave — rời phòng / rời ván (text theo JS `run`).
        if action == "leave" {
            if games.noitu_rooms.get(&input.thread_id).is_some() {
                return match games.noitu_rooms.leave(&input.thread_id, &input.uid) {
                    Err(_) => NoituOutput::text("⚠️ Bạn không ở trong phòng Nối Từ."),
                    Ok((_room, _player, game_over)) => {
                        if game_over {
                            NoituOutput::text(
                                "🏁 Phòng Nối Từ kết thúc vì không còn đủ người chơi.",
                            )
                        } else {
                            NoituOutput::text("👋 Đã rời phòng Nối Từ.")
                        }
                    }
                };
            }
            if let Some(session) = games.noitu.get(&input.thread_id) {
                if session.mode == NoituMode::SoloBot {
                    return match games
                        .noitu
                        .finish_solo(&input.thread_id, SoloOutcome::Stopped)
                    {
                        Some(_) => NoituOutput::text(
                            "👋 Đã kết thúc ván Solo với AI. Không cộng hoặc trừ điểm.",
                        )
                        .with_effect(NoituEffect::CancelSoloTurn),
                        None => NoituOutput::text(
                            "⚠️ Ván Solo đã kết thúc hoặc không còn hợp lệ.",
                        ),
                    };
                }
            }
            return match games.noitu.leave(&input.thread_id, &input.uid) {
                Err("NO_GAME") => NoituOutput::text("⚠️ Chưa có ván đang chạy."),
                Err(_) => NoituOutput::text("⚠️ Bạn chưa tham gia ván."),
                Ok(result) => {
                    if result.empty {
                        NoituOutput::text(
                            "👋 Bạn đã rời ván. Ván chơi đã kết thúc vì không còn người chơi.",
                        )
                    } else {
                        NoituOutput::text(format!(
                            "👋 Đã rời ván.\n{}",
                            current_player_line(&result.session)
                        ))
                    }
                }
            };
        }

        // pass — bỏ lượt (text theo JS `run`).
        if action == "pass" {
            if let Some(room) = games.noitu_rooms.get(&input.thread_id) {
                if room.status == RoomStatus::Active {
                    return match games.noitu_rooms.pass(&input.thread_id, &input.uid) {
                        Err("NOT_TURN") => NoituOutput::text("⏳ Chưa đến lượt bạn."),
                        Err(_) => NoituOutput::text("⚠️ Không thể bỏ lượt lúc này."),
                        Ok(result) => NoituOutput::text(format!(
                            "⏭️ Đã bỏ lượt. {}",
                            current_player_line(&result.session)
                        )),
                    };
                }
            }
            return match games.noitu.pass(&input.thread_id, &input.uid) {
                Err("NOT_TURN") => NoituOutput::text("⏳ Chưa đến lượt bạn."),
                Err(_) => NoituOutput::text("⚠️ Bạn chưa tham gia ván."),
                Ok(result) => {
                    if result.session.mode == NoituMode::SoloBot
                        && result.session.turn_uid == result.session.bot_uid
                    {
                        return self.solo_bot_turn(games, users, &input.thread_id, input.now_ms);
                    }
                    NoituOutput::text(format!(
                        "⏭️ Đã bỏ lượt.\n{}",
                        current_player_line(&result.session)
                    ))
                }
            };
        }

        // stop — dừng ván (text theo JS `run`).
        if action == "stop" {
            if let Some(room) = games.noitu_rooms.get(&input.thread_id) {
                if room.owner_id != input.uid && !input.is_admin {
                    return NoituOutput::text(
                        "⛔ Chỉ chủ phòng hoặc Admin mới được hủy phòng.",
                    );
                }
                // Engine `stop` chỉ cho chủ phòng; admin dùng `finish` (cùng kết quả).
                if room.owner_id == input.uid {
                    return match games.noitu_rooms.stop(&input.thread_id, &input.uid) {
                        Err(_) => NoituOutput::text("⚠️ Không có phòng Nối Từ đang chờ."),
                        Ok(_) => NoituOutput::text("🛑 Đã hủy phòng Nối Từ."),
                    };
                }
                return match games.noitu_rooms.finish(&input.thread_id) {
                    Some(_) => NoituOutput::text("🛑 Đã hủy phòng Nối Từ."),
                    None => NoituOutput::text("⚠️ Không có phòng Nối Từ đang chờ."),
                };
            }
            if games.noitu_quick.get(&input.thread_id).is_some() {
                return match games
                    .noitu_quick
                    .stop(&input.thread_id, &input.uid)
                {
                    Some(session) => {
                        let mut out = NoituOutput::text(Self::quick_finish_text(
                            &session,
                            "🛑 Bạn đã kết thúc lượt chơi.",
                        ));
                        out.effects.push(NoituEffect::CancelQuickExpiry);
                        out
                    }
                    None => NoituOutput::text("⚠️ Chỉ người mở ván mới được dừng."),
                };
            }
            let Some(session) = games.noitu.get(&input.thread_id) else {
                return NoituOutput::text("⚠️ Không có ván nào đang chạy.");
            };
            if session.owner_id != input.uid && !input.is_admin {
                return NoituOutput::text("⛔ Chỉ chủ ván hoặc Admin mới được dừng game.");
            }
            if session.mode == NoituMode::SoloBot {
                games.noitu.finish_solo(&input.thread_id, SoloOutcome::Stopped);
                return NoituOutput::text("🛑 Đã dừng game Nối Từ.")
                    .with_effect(NoituEffect::CancelSoloTurn);
            }
            games.noitu.stop(&input.thread_id);
            NoituOutput::text("🛑 Đã dừng game Nối Từ.")
        } else if action == "bxh" || action == "rank" {
            // bxh / rank — bảng xếp hạng.
            let mode = rest
                .first()
                .map(|m| m.to_lowercase())
                .filter(|m| NOITU_MODES.contains(&m.as_str()))
                .unwrap_or_else(|| "all".to_string());
            let month = rest.get(1).and_then(|t| {
                if t.len() == 7
                    && t.chars().nth(4) == Some('-')
                    && t[..4].chars().all(|c| c.is_ascii_digit())
                    && t[5..].chars().all(|c| c.is_ascii_digit())
                {
                    Some(t.clone())
                } else if matches!(t.to_lowercase().as_str(), "thang" | "tháng" | "month") {
                    Some(current_month_key(input.now_ms))
                } else {
                    None
                }
            });
            let rows = rank_leaderboard(&users.all(), &mode, month.as_deref());
            NoituOutput::text(leaderboard_text(&rows, &mode, month.as_deref()))
        } else {
            // Không khớp nhánh nào → guide như JS.
            NoituOutput::text(help_text(&prefix, input.game_enabled))
        }
    }

    /// Ghi 1 lỗi sai trong ván solo — port JS `registerSoloMistake`.
    ///
    /// Chưa đủ 3 lần → "❌ {lý do} Sai **{n}/3** lần."; đủ 3 lần → kết thúc
    /// ván với lý do "{lý do} Đã đủ 3 lần sai.".
    fn solo_mistake(
        &mut self,
        games: &mut Games,
        users: &mut dyn NoituUserStats,
        thread_id: &str,
        reason: &str,
        now_ms: u64,
    ) -> NoituOutput {
        let Some((wrong, lost)) = games.noitu.register_solo_mistake(thread_id) else {
            return NoituOutput::empty();
        };
        if lost {
            let loss_reason = format!("{reason} Đã đủ 3 lần sai.");
            return self.finish_solo_text(
                games,
                users,
                thread_id,
                SoloOutcome::Loss,
                Some(&loss_reason),
                now_ms,
            );
        }
        NoituOutput::text(format!(
            "❌ {reason} Sai **{wrong}/{NOITU_SOLO_MAX_WRONG}** lần."
        ))
    }

    /// Xử lý tin nhắn thường trong nhóm đang có ván Nối Từ — port JS
    /// `handleActiveGameText` (thứ tự: phòng PvP → tốc độ → solo/classic).
    ///
    /// Router chỉ gọi khi `is_noitu_message` trả true. Trả output rỗng khi
    /// tin nhắn không thuộc ván nào (phòng hờ).
    pub fn handle_incoming(
        &mut self,
        games: &mut Games,
        users: &mut dyn NoituUserStats,
        incoming: NoituIncoming,
    ) -> NoituOutput {
        let text = incoming.text.trim().to_string();
        let lower = text.to_lowercase();
        let thread_id = incoming.thread_id.clone();
        let uid = incoming.uid.clone();
        let name = incoming.name.clone();
        let now = incoming.now_ms;

        // --- Phòng PvP đang chơi ---
        if let Some(room) = games.noitu_rooms.get(&thread_id) {
            if room.status == RoomStatus::Active
                && room.players.iter().any(|p| p.uid == uid)
            {
                let current_name = room
                    .game
                    .as_ref()
                    .and_then(|g| g.current_player().map(|p| p.name.clone()))
                    .unwrap_or_else(|| "Người chơi".to_string());
                let expected = room
                    .game
                    .as_ref()
                    .map(|g| g.current.last.clone())
                    .unwrap_or_default();
                if matches!(lower.as_str(), "stop" | "cancel" | "thua" | "lose") {
                    if room.owner_id != uid && !incoming.is_admin {
                        return NoituOutput::text(
                            "⛔ Chỉ chủ phòng hoặc Admin mới được hủy ván.",
                        );
                    }
                    if room.owner_id == uid {
                        let _ = games.noitu_rooms.stop(&thread_id, &uid);
                    } else {
                        games.noitu_rooms.finish(&thread_id);
                    }
                    return NoituOutput::text(
                        "🛑 Đã hủy phòng Nối Từ. Không cộng/trừ điểm.",
                    );
                }
                if matches!(lower.as_str(), "leave" | "out" | "quit") {
                    return match games.noitu_rooms.leave(&thread_id, &uid) {
                        Err(_) => NoituOutput::text("⚠️ Bạn không ở trong phòng Nối Từ."),
                        Ok((_room, player, game_over)) => {
                            if game_over {
                                NoituOutput::text(
                                    "🏁 Ván Nối Từ kết thúc vì số người chơi còn lại dưới 2.",
                                )
                            } else {
                                let line = games
                                    .noitu_rooms
                                    .get(&thread_id)
                                    .and_then(|r| r.game.clone())
                                    .map(|g| current_player_line(&g))
                                    .unwrap_or_default();
                                NoituOutput::text(format!(
                                    "👋 {} đã rời phòng. {}",
                                    player.name, line
                                ))
                            }
                        }
                    };
                }
                if matches!(lower.as_str(), "pass" | "skip") {
                    return match games.noitu_rooms.pass(&thread_id, &uid) {
                        Err("NOT_TURN") => NoituOutput::text("⏳ Chưa đến lượt bạn."),
                        Err(_) => NoituOutput::text("⚠️ Không thể bỏ lượt lúc này."),
                        Ok(result) => NoituOutput::text(format!(
                            "⏭️ Đã bỏ lượt. {}",
                            current_player_line(&result.session)
                        )),
                    };
                }
                return match games.noitu_rooms.play(&thread_id, &uid, &text) {
                    Err("NOT_TURN") => NoituOutput::text(format!(
                        "⏳ Đang đến lượt {current_name}."
                    )),
                    Err("WRONG_LINK") => NoituOutput::text(format!(
                        "❌ Cụm tiếp theo phải bắt đầu bằng tiếng {expected}."
                    )),
                    Err("DUPLICATE") => {
                        NoituOutput::text("🔁 Cụm từ này đã được dùng rồi.")
                    }
                    Err("INVALID_PHRASE") => NoituOutput::text(
                        "💬 Hãy nhập cụm từ tiếng Việt gồm 2–4 tiếng.",
                    ),
                    Err(_) => NoituOutput::text("⚠️ Ván Nối Từ đã kết thúc."),
                    Ok(result) => {
                        let next = result
                            .next_player
                            .as_ref()
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| {
                                current_player_line(&result.session)
                                    .trim_start_matches("🎯 Lượt tiếp theo: ")
                                    .trim_end_matches('.')
                                    .to_string()
                            });
                        let saved =
                            self.record_score(users, &uid, &name, 1.0, "room", true, false, now);
                        let mut msg = format!(
                            "✅ {} · +1 điểm.\n🎯 Đến lượt {}.",
                            result.phrase.display, next
                        );
                        if !saved {
                            msg.push_str(
                                "\n⚠️ Nước đi vẫn hợp lệ nhưng điểm chưa đồng bộ lên BXH.",
                            );
                        }
                        NoituOutput::text(msg)
                    }
                };
            }
        }

        // --- Ván tốc độ (chỉ người mở ván) ---
        if let Some(q) = games.noitu_quick.get(&thread_id) {
            if q.status == crate::noitu::QuickStatus::Active && q.player_id == uid {
                if matches!(lower.as_str(), "stop" | "cancel" | "thua" | "lose") {
                    return match games.noitu_quick.stop(&thread_id, &uid) {
                        Some(session) => {
                            let mut out = NoituOutput::text(Self::quick_finish_text(
                                &session,
                                "🛑 Bạn đã kết thúc lượt chơi.",
                            ));
                            out.effects.push(NoituEffect::CancelQuickExpiry);
                            out
                        }
                        None => NoituOutput::text("⚠️ Chỉ người mở ván mới được dừng."),
                    };
                }
                // skip → nộp lại cụm hiện tại (JS); sai thì bị trừ 5s như thường.
                let answer = if lower == "skip" {
                    q.current.display.clone()
                } else {
                    text.clone()
                };
                return match games.noitu_quick.submit(&thread_id, &uid, &answer, now) {
                    Err(_) => NoituOutput::empty(),
                    Ok(submit) => {
                        if !submit.ok && submit.code == "TIME_UP" {
                            let mut out = NoituOutput::text(Self::quick_finish_text(
                                &submit.session,
                                "⌛ Hết giờ!",
                            ));
                            out.effects.push(NoituEffect::CancelQuickExpiry);
                            return out;
                        }
                        if submit.ok {
                            let saved = self.record_score(
                                users, &uid, &name, 1.0, "q", true, false, now,
                            );
                            let mut msg = format!(
                                "✅ {} · +{} điểm · +1s\n🧩 Từ tiếp theo phải bắt đầu bằng: {}\n⏱️ Còn {} giây.",
                                submit.phrase.as_ref().map(|p| p.display.clone()).unwrap_or_default(),
                                submit.score,
                                submit.phrase.as_ref().map(|p| p.last.clone()).unwrap_or_default(),
                                (submit.remaining_ms + 999) / 1000
                            );
                            if !saved {
                                msg.push_str("\n⚠️ Điểm chưa đồng bộ được lên BXH.");
                            }
                            return NoituOutput::text(msg);
                        }
                        // Sai → trừ 5s; nếu hết giờ thì kết thúc.
                        if submit.code == "TIME_UP" {
                            let mut out = NoituOutput::text(Self::quick_finish_text(
                                &submit.session,
                                "⌛ Hết giờ!",
                            ));
                            out.effects.push(NoituEffect::CancelQuickExpiry);
                            return out;
                        }
                        let fail_msg = match submit.code {
                            "WRONG_LINK" => format!(
                                "❌ Sai tiếng nối (cần bắt đầu bằng: {}).",
                                submit.expected
                            ),
                            "DUPLICATE" => "🔁 Cụm từ đã dùng rồi.".to_string(),
                            _ => "💬 Hãy nhập cụm từ tiếng Việt gồm 2–4 tiếng.".to_string(),
                        };
                        NoituOutput::text(format!(
                            "{fail_msg} Trừ 5 giây · Còn {} giây.",
                            (submit.remaining_ms + 999) / 1000
                        ))
                    }
                };
            }
        }

        // --- Ván solo / classic ---
        let Some(session) = games.noitu.get(&thread_id) else {
            return NoituOutput::empty();
        };
        if session.status != NoituStatus::Active || !session.is_player(&uid) {
            return NoituOutput::empty();
        }
        let is_solo = session.mode == NoituMode::SoloBot;

        if is_solo {
            if matches!(lower.as_str(), "lose" | "thua") {
                return self.finish_solo_text(
                    games, users, &thread_id, SoloOutcome::Forfeit, None, now,
                );
            }
            if matches!(lower.as_str(), "stop" | "cancel") {
                return self.finish_solo_text(
                    games, users, &thread_id, SoloOutcome::Stopped, None, now,
                );
            }
            if matches!(lower.as_str(), "leave" | "out" | "quit") {
                if games
                    .noitu
                    .finish_solo(&thread_id, SoloOutcome::Stopped)
                    .is_some()
                {
                    let mut out = NoituOutput::text(
                        "👋 Bạn đã rời ván Solo. Không cộng hoặc trừ điểm.",
                    );
                    out.effects.push(NoituEffect::CancelSoloTurn);
                    return out;
                }
                return NoituOutput::text("⚠️ Ván Solo đã kết thúc hoặc không còn hợp lệ.");
            }
            if session.turn_uid == session.bot_uid {
                return NoituOutput::text(
                    "🤖 Đang đến lượt JOHNTRAN AI. Chờ bot nối từ nhé!",
                );
            }
            if games.noitu.solo_turn_expired(&thread_id, now) {
                return self.finish_solo_text(
                    games, users, &thread_id, SoloOutcome::Timeout, None, now,
                );
            }
            let expected = session.current.last.clone();
            return match games.noitu.play(&thread_id, &uid, &text) {
                Ok(_) => {
                    self.record_score(users, &uid, &name, 1.0, "solo", true, false, now);
                    self.solo_bot_turn(games, users, &thread_id, now)
                }
                Err("WRONG_LINK") => self.solo_mistake(
                    games,
                    users,
                    &thread_id,
                    &format!("Cụm tiếp theo phải bắt đầu bằng tiếng {expected}."),
                    now,
                ),
                Err("DUPLICATE") => {
                    self.solo_mistake(games, users, &thread_id, "Cụm từ này đã được dùng rồi.", now)
                }
                Err("INVALID_PHRASE") => {
                    if self.invalid_notice_sent.contains(&thread_id) {
                        NoituOutput::empty()
                    } else {
                        self.invalid_notice_sent.insert(thread_id.clone());
                        NoituOutput::text(
                            "💬 Hãy trả lời bằng một cụm từ tiếng Việt gồm 2–4 tiếng.",
                        )
                    }
                }
                Err(_) => NoituOutput::empty(),
            };
        }

        // Classic.
        if matches!(lower.as_str(), "stop" | "cancel" | "thua" | "lose") {
            if session.owner_id != uid && !incoming.is_admin {
                return NoituOutput::text("⛔ Chỉ chủ ván hoặc Admin mới được dừng game.");
            }
            games.noitu.stop(&thread_id);
            return NoituOutput::text(
                "🛑 Đã dừng game Nối Từ. Mọi tin nhắn sau đó sẽ được xử lý bình thường.",
            );
        }
        if matches!(lower.as_str(), "leave" | "out" | "quit") {
            return match games.noitu.leave(&thread_id, &uid) {
                Err(_) => NoituOutput::text("⚠️ Bạn chưa tham gia ván."),
                Ok(result) => {
                    if result.empty {
                        NoituOutput::text(
                            "👋 Ván Nối Từ đã kết thúc vì không còn người chơi.",
                        )
                    } else {
                        NoituOutput::text(format!(
                            "👋 Bạn đã rời ván. {}",
                            current_player_line(&result.session)
                        ))
                    }
                }
            };
        }
        if matches!(lower.as_str(), "pass" | "skip") {
            return match games.noitu.pass(&thread_id, &uid) {
                Err("NOT_TURN") => NoituOutput::text("⏳ Chưa đến lượt bạn."),
                Err(_) => NoituOutput::text("⚠️ Không thể bỏ lượt."),
                Ok(result) => NoituOutput::text(format!(
                    "⏭️ Đã bỏ lượt. {}",
                    current_player_line(&result.session)
                )),
            };
        }
        let expected = session.current.last.clone();
        let current_name = session
            .current_player()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Người chơi".to_string());
        match games.noitu.play(&thread_id, &uid, &text) {
            Err("NOT_TURN") => NoituOutput::text(format!(
                "⏳ Đang đến lượt {current_name}. Chờ chút nhé!"
            )),
            Err("WRONG_LINK") => NoituOutput::text(format!(
                "❌ Chưa nối đúng. Cụm từ cần bắt đầu bằng: {expected}."
            )),
            Err("DUPLICATE") => {
                NoituOutput::text("🔁 Cụm từ này đã được dùng rồi. Nghĩ cụm khác nhé!")
            }
            Err("INVALID_PHRASE") => {
                if self.invalid_notice_sent.contains(&thread_id) {
                    NoituOutput::empty()
                } else {
                    self.invalid_notice_sent.insert(thread_id.clone());
                    NoituOutput::text(
                        "💬 Hãy trả lời bằng một cụm từ tiếng Việt gồm 2–4 tiếng.",
                    )
                }
            }
            Err(_) => NoituOutput::empty(),
            Ok(result) => {
                let next = result
                    .next_player
                    .as_ref()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| {
                        current_player_line(&result.session)
                            .trim_start_matches("🎯 Lượt tiếp theo: ")
                            .trim_end_matches('.')
                            .to_string()
                    });
                let saved =
                    self.record_score(users, &uid, &name, 1.0, "classic", true, false, now);
                let mut msg = format!(
                    "✅ {} · +1 điểm. Đến lượt {}!",
                    result.phrase.display, next
                );
                if !saved {
                    msg.push_str("\n⚠️ Điểm chưa đồng bộ được lên BXH.");
                }
                NoituOutput::text(msg)
            }
        }
    }

    /// Router gọi khi tới deadline lượt solo (hiệu ứng `ScheduleSoloTurn`).
    pub fn handle_solo_timeout(
        &mut self,
        games: &mut Games,
        users: &mut dyn NoituUserStats,
        thread_id: &str,
        now_ms: u64,
    ) -> NoituOutput {
        if games.noitu.solo_turn_expired(thread_id, now_ms) {
            self.finish_solo_text(games, users, thread_id, SoloOutcome::Timeout, None, now_ms)
        } else {
            NoituOutput::empty()
        }
    }

    /// Router gọi khi tới deadline ván tốc độ (hiệu ứng `ScheduleQuickExpiry`).
    pub fn handle_quick_timeout(
        &mut self,
        games: &mut Games,
        thread_id: &str,
        now_ms: u64,
    ) -> NoituOutput {
        match games.noitu_quick.expire(thread_id, now_ms) {
            Some(session) => {
                let mut out =
                    NoituOutput::text(Self::quick_finish_text(&session, "⌛ Hết 60 giây!"));
                out.effects.push(NoituEffect::CancelQuickExpiry);
                out
            }
            None => NoituOutput::empty(),
        }
    }
}

/// Handler Nối Từ toàn cục trong bộ nhớ (adapter dùng).
pub fn noitu_handler() -> &'static Mutex<NoituHandler> {
    static HANDLER: std::sync::OnceLock<std::sync::Mutex<NoituHandler>> =
        std::sync::OnceLock::new();
    HANDLER.get_or_init(|| Mutex::new(NoituHandler::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(thread: &str, uid: &str, args: &[&str]) -> NoituInput {
        NoituInput {
            thread_id: thread.to_string(),
            uid: uid.to_string(),
            name: format!("Người {uid}"),
            args: args.iter().map(|a| a.to_string()).collect(),
            prefix: "/".to_string(),
            is_admin: false,
            game_enabled: true,
            ghepchu_busy: false,
            now_ms: 1_700_000_000_000,
        }
    }

    fn admin_input(thread: &str, uid: &str, args: &[&str]) -> NoituInput {
        let mut i = input(thread, uid, args);
        i.is_admin = true;
        i
    }

    #[test]
    fn help_co_day_du_dong_js() {
        let text = help_text("/", true);
        assert!(text.contains("💤 Trạng thái: 🟢 BẬT"));
        assert!(text.contains("➜ /nt gc : Ghép Chữ vui nhộn"));
        assert!(text.contains("➜ /nt check <từ> : Tra cứu ý nghĩa từ vựng"));
        assert!(text.contains("➜ /nt words : Xem số từ đang được nạp trong kho"));
        assert!(text.contains("👉 Gõ /nt go hoặc /nt gc để chơi ngay!"));
        assert!(help_text("/", false).contains("🔴 TẮT"));
    }

    #[test]
    fn ranking_add_rank_reset() {
        let mut data = NoituUserData::default();
        add_score_to_profile(&mut data, 2.0, "solo", "2026-11", true, false);
        add_score_to_profile(&mut data, 3.0, "classic", "2026-11", true, false);
        assert_eq!(data.points, 5.0);
        assert_eq!(data.modes["solo"], 2.0);
        assert_eq!(data.months["2026-11"]["all"], 5.0);
        let mut other = NoituUserData::default();
        other.name = "B".to_string();
        add_score_to_profile(&mut other, 10.0, "solo", "2026-11", true, true);
        let rows = rank_leaderboard(
            &[
                ("u1".to_string(), data.clone()),
                ("u2".to_string(), other.clone()),
            ],
            "solo",
            None,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].uid, "u2");
        assert_eq!(rows[0].points, 10.0);
        let text = leaderboard_text(&rows, "solo", None);
        assert!(text.contains("BẢNG XẾP HẠNG NỐI TỪ SOLO"));
        // Reset solo: chỉ trừ phần solo, classic còn nguyên.
        assert!(reset_profile(&mut data, "solo"));
        assert_eq!(data.points, 3.0);
        assert_eq!(data.modes["solo"], 0.0);
        assert_eq!(data.months["2026-11"]["all"], 3.0);
        // Reset all: sạch.
        assert!(reset_profile(&mut data, "all"));
        assert_eq!(data.points, 0.0);
        assert!(leaderboard_text(&[], "all", None).contains("Chưa có dữ liệu"));
    }

    #[test]
    fn command_go_tao_solo_va_hen_gio() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let mut h = NoituHandler::new();
        let out = h.handle_command(&mut games, &mut users, input("t1", "u1", &["go"]));
        let text = out.joined_text();
        assert!(text.contains("VÁN MỚI NỐI TỪ CÙNG BOT"), "{text}");
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, NoituEffect::ScheduleSoloTurn { .. })));
        assert!(games.noitu.is_active("t1"));
    }

    #[test]
    fn command_classic_join_va_choi_sai_3_lan_thua() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let mut h = NoituHandler::new();
        // Solo: chơi sai 3 lần → thua.
        let out = h.handle_command(&mut games, &mut users, input("t2", "u1", &["go"]));
        assert!(out.joined_text().contains("VÁN MỚI"));
        for i in 1..=3 {
            let inc = NoituIncoming {
                thread_id: "t2".to_string(),
                uid: "u1".to_string(),
                name: "Người u1".to_string(),
                text: "zzz qqq".to_string(),
                is_admin: false,
                now_ms: 1_700_000_000_000,
            };
            let out = h.handle_incoming(&mut games, &mut users, inc);
            let text = out.joined_text();
            if i < 3 {
                assert!(text.contains(&format!("Sai **{i}/3** lần")), "{text}");
            } else {
                assert!(text.contains("Đã đủ 3 lần sai"), "{text}");
                assert!(text.contains("Bạn đã thua ván Nối Từ Solo"), "{text}");
            }
        }
        assert!(!games.noitu.is_active("t2"));
    }

    #[test]
    fn command_q_va_tra_loi_dung() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let mut h = NoituHandler::new();
        let out = h.handle_command(&mut games, &mut users, input("t3", "u1", &["q"]));
        assert!(out.joined_text().contains("NỐI TỪ TỐC ĐỘ"), "{}", out.joined_text());
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, NoituEffect::ScheduleQuickExpiry { .. })));
        let last = games.noitu_quick.get("t3").unwrap().current.last.clone();
        let inc = NoituIncoming {
            thread_id: "t3".to_string(),
            uid: "u1".to_string(),
            name: "Người u1".to_string(),
            text: format!("{last} đẹp"),
            is_admin: false,
            now_ms: 1_700_000_000_000,
        };
        let out = h.handle_incoming(&mut games, &mut users, inc);
        let text = out.joined_text();
        assert!(text.contains("✅"), "{text}");
        assert!(text.contains("+1 điểm"), "{text}");
        // Điểm đã ghi vào BXH mode q.
        assert_eq!(users.load("u1").modes["q"], 1.0);
    }

    #[test]
    fn command_room_tao_join_start() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let mut h = NoituHandler::new();
        let out = h.handle_command(&mut games, &mut users, input("t4", "u1", &["room"]));
        let text = out.joined_text();
        assert!(text.contains("PHÒNG NỐI TỪ PvP ĐÃ TẠO"), "{text}");
        let code = games.noitu_rooms.get("t4").unwrap().code.clone();
        let out = h.handle_command(
            &mut games,
            &mut users,
            input("t4", "u2", &["join", &code]),
        );
        assert!(out.joined_text().contains("đã tham gia phòng"), "{}", out.joined_text());
        let out = h.handle_command(&mut games, &mut users, input("t4", "u1", &["start"]));
        assert!(out.joined_text().contains("NỐI TỪ PvP — BẮT ĐẦU"), "{}", out.joined_text());
    }

    #[test]
    fn command_on_off_check_words_gc_stub() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let mut h = NoituHandler::new();
        // on/off cần admin.
        let out = h.handle_command(&mut games, &mut users, input("t5", "u1", &["off"]));
        assert!(out.joined_text().contains("Chỉ Admin bot"));
        let out = h.handle_command(&mut games, &mut users, admin_input("t5", "a1", &["off"]));
        assert!(out.joined_text().contains("Đã tắt Nối Từ"));
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, NoituEffect::SetGameEnabled(false))));
        // gc / check / words là stub rõ ràng.
        let out = h.handle_command(&mut games, &mut users, input("t5", "u1", &["gc"]));
        assert!(out.joined_text().contains("chưa được port"));
        let out = h.handle_command(&mut games, &mut users, input("t5", "u1", &["check"]));
        assert!(out.joined_text().contains("Cách dùng"));
        let out = h.handle_command(
            &mut games,
            &mut users,
            input("t5", "u1", &["check", "từ", "điển"]),
        );
        assert!(out.joined_text().contains("chưa được port"));
        let out = h.handle_command(&mut games, &mut users, input("t5", "u1", &["words"]));
        assert!(out.joined_text().contains("chưa được port"));
        // bxh rỗng.
        let out = h.handle_command(&mut games, &mut users, input("t5", "u1", &["bxh"]));
        assert!(out.joined_text().contains("Chưa có dữ liệu BXH"));
    }

    #[test]
    fn solo_timeout_het_gio() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let mut h = NoituHandler::new();
        h.handle_command(&mut games, &mut users, input("t6", "u1", &["go"]));
        // Chưa hết hạn → không làm gì.
        let out = h.handle_solo_timeout(&mut games, &mut users, "t6", 1_700_000_000_000);
        assert!(out.replies.is_empty());
        // Quá 60s → timeout.
        let out = h.handle_solo_timeout(&mut games, &mut users, "t6", 1_700_000_061_000);
        assert!(out.joined_text().contains("Hết giờ!"), "{}", out.joined_text());
        assert!(!games.noitu.is_active("t6"));
    }

    #[test]
    fn is_noitu_message_chi_nhan_nguoi_choi() {
        let mut games = Games::default();
        let mut users = MemNoituStats::default();
        let h = NoituHandler::new();
        assert!(!h.is_noitu_message(&games, "t7", "u1"));
        let mut h2 = NoituHandler::new();
        h2.handle_command(&mut games, &mut users, input("t7", "u1", &["go"]));
        assert!(h.is_noitu_message(&games, "t7", "u1"));
        assert!(!h.is_noitu_message(&games, "t7", "u2"));
    }
}
