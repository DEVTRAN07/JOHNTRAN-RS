//! Lớp lệnh `/tlmn` (Tiến Lên Miền Nam) — port từ `plugins/commands/tlmn.js` (v1.0.0).
//!
//! Chủ sở hữu duy nhất của lớp lệnh Tiến Lên trong games. `crates/commands/src/fun.rs`
//! chỉ còn adapter mỏng gọi sang đây (giữ nguyên signature `tlmn(ctx)`).
//!
//! Luật chơi và state machine nằm trong `crate::tlmn` (`lib.rs`) — file này chỉ là
//! lớp lệnh: parse subcommand, gọi engine, xếp câu trả lời y hệt JS, trả về hiệu
//! ứng cho router/adapter (gửi bài riêng, hẹn giờ lượt, xóa bàn, cộng/trừ xu).
//!
//! Ví xu ảo (JS `data.tlmn {coins, games, wins, losses, transactions, pendingTransfers}`)
//! sống ở đây qua trait `TlmnWallet` — Sâm Lốc dùng CHUNG ví này (JS nói rõ
//! "Xu ảo dùng chung ví với Tiến Lên"). Adapter dùng `MemTlmnWallet` (bền qua
//! restart nhờ file JSON `data/tlmn_wallet.json`); router cài trait lên Users
//! store thật thì xu mới vào Supabase.
//!
//! Giới hạn honest (ghi như caro — không giấu):
//! - Đếm ngược 10s khi bấm start (JS `START_COUNTDOWN_MS`): `start`
//!   chỉ đặt `start_countdown_at_ms`, hết 10s timer nền mới gọi
//!   `handle_countdown_complete` để chia bài (cả bàn luyện tập AI).
//!   Trong lúc đếm ngược không vào/rời được bàn (trừ `stop` của chủ
//!   phòng). Tick reaction đồng hồ 🕙…⏰ của JS chưa port được: Rust
//!   chưa có API gửi reaction; đồng hồ hiện trong caption card bàn
//!   ("Trận đấu bắt đầu sau X giây...").
//! - Sảnh chờ tự hủy sau 60 giây (JS `LOBBY_TIMEOUT_MS`): mở bàn là
//!   hẹn vé `ScheduleLobby`; hết hạn mà vẫn đang chờ thì hủy bàn +
//!   báo "⌛ Bàn Tiến Lên #… tự hủy sau thời gian chờ…".
//! - Ký quỹ ví thật (`escrow::reserve_room`/`refund_room`/`settle_room`,
//!   port JS `reserveRoomWallets`/`refundRoomWallets`/`settleRoomWallets`):
//!   `start` giữ 100×cược/người trước khi đếm ngược (bàn luyện tập giữ 0);
//!   thắng/thua quyết toán từ tiền giữ, idempotent qua `TxLedger`;
//!   hủy bàn hoàn tiền giữ.
//! - Persist/restore bàn: snapshot bền qua `room_persist` + `ThreadData.tlmn_room`
//!   (adapter `fun.rs` lưu/khôi phục sau restart, port JS `persistRoom`/`onLoad`).
//! - `pay`/`nap` idempotent qua `TxLedger` (`escrow::begin_pay`/
//!   `complete_pay`/`nap` + `pendingTransfers` của JS): cùng `msg_id`
//!   gửi 2 lần chỉ trừ/cộng 1 lần; chuyển dở được đối soát lại.
//! - Tên AI luyện tập của engine là "AI An"/"AI Bình"/"AI Chi" (JS: "🤖 AI •
//!   Tân thủ"/"Chiến thuật"/"Cao thủ") — khác tên hiển thị, cùng vai trò.
//! - `info` của JS là THÔNG TIN VÍ (số dư/hạng), KHÔNG phải trạng thái bàn
//!   (fun.rs cũ làm sai điểm này — đã sửa theo JS).
//! - Gợi ý (`goiy`) và `auto` của JS gửi RIÊNG (DM); handler trả hiệu ứng
//!   `SendPrivate`, adapter gửi DM, gửi lỗi thì báo "⚠️ Chưa gửi được gợi ý
//!   vào bài riêng." như JS.
//! - Canvas bàn/bài: renderer `render_tlmn` đã có sẵn trong
//!   `crates/canvas` (cả 2 view `table` + `hand`, kể cả biến thể
//!   "BÀI HOÀNG GIA" khi `isAdmin`); builder spec `tlmn_canvas_spec`
//!   + nối render ở adapter `fun.rs` (xem dưới). Bài riêng gửi kèm
//!   card ảnh, text `tlmn::hand_text` làm caption.
//! - Hướng dẫn luật chi tiết (JS gửi riêng lần đầu nhận bài) chưa port text
//!   trong đợt này — adapter hiện không gửi guide (ghi chú để làm sau).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::cards::format_cards;
use crate::escrow::{
    begin_pay, complete_pay, nap, refund_room, reserve_room, settle_room, EscrowPlayer,
    PayBeginOutcome, PayCompleteError, ReserveOutcome, SettleError, SettleRow,
    TxLedger,
};
use crate::format_vi;
use crate::tlmn::{
    format_money, is_ai_uid, table_caption, white_hand_label, TlmnLobbyTicket, TlmnRoom,
};
use crate::{clean_name, Games};

/// Tên lệnh JS.
pub const TLMN_NAME: &str = "tlmn";
/// Alias JS.
pub const TLMN_ALIASES: &[&str] = &["tienlen", "tienlenmiennam"];
/// Role JS (0 = mọi người).
pub const TLMN_ROLE: u8 = 0;
/// Cooldown JS (giây).
pub const TLMN_COOLDOWN_SECS: u64 = 0;
/// Mô tả JS.
pub const TLMN_DESCRIPTION: &str = "Tiến Lên Miền Nam 2–4 người, bàn bài riêng và xu ảo";
/// Nhóm JS.
pub const TLMN_CATEGORY: &str = "Game";
/// Cách dùng JS.
pub const TLMN_USAGE: &str = "tlmn [go|join|leave|cuoc|info|bxh|pay|on|off|nap]";

/// Thời gian mỗi lượt (ms) — khớp `TURN_TIMEOUT_MS` của engine/JS.
pub const TLMN_TURN_MS: u64 = 60_000;
/// Số xu mặc định khi tạo ví mới — khớp JS `DEFAULT_COINS`.
pub const TLMN_DEFAULT_COINS: i64 = 100_000;
/// Mức cược tối thiểu/tối đa (xu) — khớp JS `runCommand` nhánh cuoc.
pub const TLMN_MIN_BET: i64 = 1_000;
pub const TLMN_MAX_BET: i64 = 10_000_000;

/// Ví xu ảo Tiến Lên của 1 người dùng — port JS `data.tlmn`.
///
/// JS còn `transactions` (2000 gần nhất) và `pendingTransfers` (50) — bản
/// Rust chỉ giữ số dư + thống kê ván (đủ cho info/bxh/pay/nap/quyết toán).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlmnWalletData {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_coins")]
    pub coins: i64,
    #[serde(default)]
    pub games: u32,
    #[serde(default)]
    pub wins: u32,
    #[serde(default)]
    pub losses: u32,
}

fn default_coins() -> i64 {
    TLMN_DEFAULT_COINS
}

impl Default for TlmnWalletData {
    fn default() -> Self {
        TlmnWalletData {
            name: String::new(),
            coins: TLMN_DEFAULT_COINS,
            games: 0,
            wins: 0,
            losses: 0,
        }
    }
}

/// Hạng VIP theo số xu — port JS `tierForCoins`.
pub fn tlmn_tier(coins: i64) -> (&'static str, &'static str) {
    if coins >= 10_000_000 {
        ("👑 VIP Hoàng Gia", "Đại Gia Hoàng Gia")
    } else if coins >= 3_000_000 {
        ("💎 VIP Kim Cương", "Tỷ Phú Sòng Bài")
    } else if coins >= 1_000_000 {
        ("🥇 VIP Vàng", "Đại Gia")
    } else if coins >= 300_000 {
        ("🥈 VIP Bạc", "Phú Hào")
    } else if coins >= 100_000 {
        ("🥉 VIP Đồng", "Tân Binh Giàu Có")
    } else {
        ("🎟️ Thành viên", "Tân Binh Sòng Bài")
    }
}

/// Store ví xu ảo — router cài lên Users store thật (Supabase/JSON) để xu bền
/// qua restart. Adapter dùng `MemTlmnWallet` (đã bền qua restart nhờ file
/// JSON — xem `MemTlmnWallet::persisted`).
pub trait TlmnWallet {
    /// Tải ví của 1 uid (trả ví mặc định 100.000 xu nếu chưa có).
    fn load(&mut self, uid: &str) -> TlmnWalletData;
    /// Lưu ví; trả `false` khi không lưu được.
    fn save(&mut self, uid: &str, data: &TlmnWalletData) -> bool;
    /// Tất cả ví (cho BXH). Mặc định rỗng.
    fn all(&mut self) -> Vec<(String, TlmnWalletData)> {
        Vec::new()
    }
}

/// File mặc định lưu ví xu (cùng thư mục `data/` với `data/store.json` —
/// xem `DB_FILE` trong `apps/john-tran/src/main.rs`). `.gitignore` đã
/// chặn `data/*` nên file ví không bao giờ lọt lên GitHub.
pub const TLMN_WALLET_FILE: &str = "data/tlmn_wallet.json";
/// Biến môi trường đổi đường dẫn file ví (vd test / chạy nhiều bot).
/// Tên cũ `JT_TLMN_WALLET_FILE` vẫn được chấp nhận (fallback).
pub const TLMN_WALLET_FILE_ENV: &str = "TLMN_WALLET_FILE";

/// Ví trong bộ nhớ + bền qua restart nhờ file JSON.
///
/// `TlmnWallet` là trait đồng bộ (handler gọi `load`/`save` trong lúc giữ
/// std Mutex nên không await được `store::Store` bất đồng bộ) — vì vậy ví
/// bền ghi thẳng file JSON thay vì qua `Store`: cùng cơ chế file JSON như
/// `store::json::JsonStore`, chỉ khác là gọi đồng bộ.
/// - `file = None`: chỉ RAM (mặc định của `Default`, test dùng).
/// - `file = Some`: nạp map từ file khi dựng (nếu có), ghi lại toàn bộ map
///   mỗi lần `save` (tạo thư mục cha nếu thiếu). Ghi lỗi → `save` trả
///   `false` và hoàn lại RAM như cũ (không lệch ví với file).
/// - File hỏng (không parse được JSON): giữ lại thành
///   `<file>.corrupt.<unix-secs>` rồi mới bắt đầu map rỗng (không ghi đè
///   mất dữ liệu như store cũ — xem fix store 8b60232); lần `save` sau
///   ghi file mới sạch.
#[derive(Debug, Default)]
pub struct MemTlmnWallet {
    map: HashMap<String, TlmnWalletData>,
    file: Option<PathBuf>,
}

impl MemTlmnWallet {
    /// Ví chỉ trong RAM (test dùng).
    pub fn new() -> Self {
        Self::default()
    }

    /// Ví bền qua restart: nạp map từ file JSON nếu có, ghi lại mỗi lần save.
    pub fn with_file(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let map = load_wallet_file(&path);
        Self {
            map,
            file: Some(path),
        }
    }

    /// Ví bền với đường dẫn từ `TLMN_WALLET_FILE`
    /// (mặc định `data/tlmn_wallet.json`).
    pub fn persisted() -> Self {
        let path = std::env::var(TLMN_WALLET_FILE_ENV)
            .or_else(|_| std::env::var("JT_TLMN_WALLET_FILE"))
            .unwrap_or_else(|_| TLMN_WALLET_FILE.to_string());
        Self::with_file(path)
    }

    /// Ghi toàn bộ map ra file JSON. Trả false khi ghi lỗi.
    /// `file = None` (chỉ RAM) thì luôn true — không có gì để ghi.
    fn persist(&self) -> bool {
        let Some(path) = &self.file else {
            return true;
        };
        let Ok(json) = serde_json::to_string(&self.map) else {
            return false;
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        std::fs::write(path, json).is_ok()
    }
}

/// Nạp map ví từ file JSON; file thiếu → map rỗng; file hỏng → giữ lại
/// bản hỏng thành `<file>.corrupt.<unix-secs>` rồi trả map rỗng.
fn load_wallet_file(path: &Path) -> HashMap<String, TlmnWalletData> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    match serde_json::from_str(&raw) {
        Ok(map) => map,
        Err(_) => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup = path.with_extension(format!("corrupt.{secs}"));
            let _ = std::fs::rename(path, backup);
            HashMap::new()
        }
    }
}

impl TlmnWallet for MemTlmnWallet {
    fn load(&mut self, uid: &str) -> TlmnWalletData {
        self.map.get(uid).cloned().unwrap_or_default()
    }
    fn save(&mut self, uid: &str, data: &TlmnWalletData) -> bool {
        let old = self.map.insert(uid.to_string(), data.clone());
        if self.file.is_some() && !self.persist() {
            // Ghi đĩa lỗi: hoàn lại RAM để ví không lệch với file.
            match old {
                Some(prev) => {
                    self.map.insert(uid.to_string(), prev);
                }
                None => {
                    self.map.remove(uid);
                }
            }
            return false;
        }
        true
    }
    fn all(&mut self) -> Vec<(String, TlmnWalletData)> {
        self.map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// Ví xu ảo toàn cục trong bộ nhớ (adapter dùng) — bền qua restart nhờ
/// file JSON (`data/tlmn_wallet.json`, xem `MemTlmnWallet::persisted`).
pub fn mem_tlmn_wallet() -> &'static Mutex<MemTlmnWallet> {
    static WALLET: std::sync::OnceLock<std::sync::Mutex<MemTlmnWallet>> =
        std::sync::OnceLock::new();
    WALLET.get_or_init(|| Mutex::new(MemTlmnWallet::persisted()))
}

/// Parse số tiền — port JS `parseAmount`.
///
/// Chấp nhận `10k`, `1.5m`, `2tr`, `50000`; k = 1.000, m/tr = 1.000.000;
/// làm tròn xuống. Trả `None` khi sai định dạng hoặc <= 0.
pub fn parse_amount(raw: &str) -> Option<i64> {
    let s: String = raw
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '$' | ',' | ' '))
        .collect();
    let (num_part, mult) = if let Some(stripped) = s.strip_suffix("tr") {
        (stripped, 1_000_000.0)
    } else if let Some(stripped) = s.strip_suffix('k') {
        (stripped, 1_000.0)
    } else if let Some(stripped) = s.strip_suffix('m') {
        (stripped, 1_000_000.0)
    } else {
        (s.as_str(), 1.0)
    };
    let num: f64 = num_part.parse().ok()?;
    if !num.is_finite() || num <= 0.0 {
        return None;
    }
    let amount = (num * mult).floor() as i64;
    if amount > 0 {
        Some(amount)
    } else {
        None
    }
}

/// Text help — y hệt JS `help(prefix)`.
pub fn tlmn_help(prefix: &str) -> String {
    [
        "🃏 LỆNH TIẾN LÊN MIỀN NAM".to_string(),
        format!("{prefix}tlmn go — mở bàn • ai — luyện tập với AI"),
        format!("{prefix}tlmn join <mã> — vào bàn • cuoc <số> — đặt cược"),
        format!("{prefix}tlmn start • leave • stop • info • bxh"),
        "Trong lượt: chon 1,2 • pass/bo • goiy • auto • 3dt • 4dt".to_string(),
        "Hướng dẫn luật chi tiết được Bot gửi riêng một lần khi bạn nhận bài lần đầu."
            .to_string(),
    ]
    .join("\n")
}

/// Text thông tin ví — y hệt JS `runCommand` nhánh `info`.
pub fn tlmn_wallet_info_text(data: &TlmnWalletData) -> String {
    let (vip, title) = tlmn_tier(data.coins);
    [
        "💰 TÀI SẢN SÒNG BÀI".to_string(),
        format!("🪙 Số dư: {}", format_money(data.coins)),
        vip.to_string(),
        format!("🏆 Danh hiệu: {title}"),
        format!(
            "🎮 Số ván: {} • Thắng: {} • Thua: {}",
            data.games, data.wins, data.losses
        ),
    ]
    .join("\n")
}

/// Text BXH đại gia — y hệt JS `runCommand` nhánh `bxh`.
pub fn tlmn_leaderboard_text(rows: &[(String, TlmnWalletData)]) -> String {
    let mut sorted: Vec<&(String, TlmnWalletData)> = rows.iter().collect();
    sorted.sort_by(|a, b| b.1.coins.cmp(&a.1.coins));
    sorted.truncate(10);
    if sorted.is_empty() {
        return "🏆 Chưa có dữ liệu xếp hạng Tiến Lên.".to_string();
    }
    let mut lines = vec!["🏆 BXH ĐẠI GIA TIẾN LÊN".to_string(), String::new()];
    for (i, (uid, data)) in sorted.iter().enumerate() {
        let name = if data.name.is_empty() {
            uid.clone()
        } else {
            data.name.clone()
        };
        lines.push(format!(
            "{}. {} — {}",
            i + 1,
            name,
            format_money(data.coins)
        ));
    }
    lines.push(String::new());
    lines.push("🪙 Tổng tài sản xu ảo trong sòng bài.".to_string());
    lines.join("\n")
}

/// Text kết quả + quyết toán — port `tlmn_settlement_text` của fun.rs.
///
/// `rows` là kết quả quyết toán từ ký quỹ (JS `finishGame` in số dư sau
/// ván mỗi người); `None` = chưa quyết toán (chỉ in net như trước).
pub fn tlmn_settlement_text(room: &TlmnRoom, rows: Option<&[SettleRow]>) -> String {
    let Some(settlement) = &room.settlement else {
        return String::new();
    };
    let mut lines = vec![format!("🏁 KẾT QUẢ TIẾN LÊN #{}", room.id), String::new()];
    if let Some((_, kind)) = &settlement.white_hand {
        lines.push(format!(
            "✨ TỚI TRẮNG: {} — {}.",
            room.player_name(&settlement.winner_uid),
            white_hand_label(kind)
        ));
    } else if settlement.ket_three_spades {
        lines.push(format!(
            "♠ KẾT 3 BÍCH: {} thắng bằng 3♠ cuối cùng!",
            room.player_name(&settlement.winner_uid)
        ));
    } else {
        lines.push(format!(
            "🏆 {} đã đánh hết 13 lá và về nhất.",
            room.player_name(&settlement.winner_uid)
        ));
    }
    for row in &room.results {
        lines.push(if row.2 == 1 {
            format!("👑 THẮNG • {} — còn {} lá", row.1, row.3)
        } else {
            format!("❌ THUA • {} — còn {} lá", row.1, row.3)
        });
    }
    lines.push(String::new());
    lines.push(format!("💰 MỨC CƯỢC: {}", format_money(room.bet)));
    match rows {
        Some(rows) => {
            for row in rows {
                lines.push(format!(
                    "{} {} xu • {} • Số dư {}",
                    if row.change >= 0 { "🟢 +" } else { "🔴 -" },
                    format_vi(row.change.abs()),
                    row.name,
                    format_vi(row.coins)
                ));
            }
        }
        None => {
            for (uid, net) in &settlement.net {
                lines.push(format!(
                    "{} {} xu • {}",
                    if *net >= 0 { "🟢 +" } else { "🔴 -" },
                    format_vi(net.abs()),
                    room.player_name(uid)
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push(if rows.is_some() {
        "💰 Xu đã cộng/trừ vào ví chung (ký quỹ + quyết toán).".to_string()
    } else {
        "💰 Xu đã cộng/trừ trong bộ nhớ (ví thật chưa nối).".to_string()
    });
    lines.push("👉 Gõ !tlmn go để mở bàn mới.".to_string());
    lines.join("\n")
}


/// Hậu tố ngẫu nhiên cho `transfer_id` khi tin gốc không có msgId
/// (port JS fallback `crypto.randomUUID()` — games không có dep uuid
/// nên dùng `rand` sẵn có, 16 byte hex).
fn random_transfer_suffix() -> String {
    use rand::Rng;
    let bytes: [u8; 16] = rand::thread_rng().gen();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Đầu vào của lệnh `/tlmn` (đã qua prefix + alias).
pub struct TlmnInput {
    pub thread_id: String,
    pub uid: String,
    pub name: String,
    /// Các token sau tên lệnh, giữ nguyên thứ tự (không lowercase).
    pub args: Vec<String>,
    pub prefix: String,
    /// Người gửi có phải admin bot không (JS `isAdmin` — admin + spadmin).
    pub is_admin: bool,
    /// Lệnh chỉ chạy trong nhóm (JS `createOrJoin`/`createAiPractice` group-only).
    pub is_group: bool,
    /// Game có đang bật trong nhóm không (JS `isEnabled`, mặc định BẬT).
    /// Adapter tạm truyền `true` vì `ThreadData` chưa có cờ `tlmn_enabled`.
    pub game_enabled: bool,
    /// Mention trong lệnh (uid, tên) — dùng cho `pay`/`nap`.
    pub mentions: Vec<(String, String)>,
    /// ID tin nhắn gốc (msgId/cliMsgId) — khóa idempotency cho `pay`/`nap`
    /// (`uid:msg_id`, port JS `transferId`); rỗng thì dùng hậu tố ngẫu nhiên.
    pub msg_id: String,
    pub now_ms: u64,
}

/// Tin nhắn thường (không phải lệnh) có thể là nước đi Tiến Lên.
pub struct TlmnIncoming {
    pub thread_id: String,
    pub uid: String,
    pub name: String,
    /// Nội dung tin nhắn gốc (giữ nguyên, không lowercase).
    pub text: String,
    pub is_admin: bool,
    pub is_group: bool,
    pub game_enabled: bool,
    pub now_ms: u64,
}

/// Một câu trả lời của lớp lệnh Tiến Lên.
#[derive(Debug, Clone)]
pub enum TlmnReply {
    /// Text gửi vào nhóm.
    Text(String),
}

impl TlmnReply {
    pub fn text(s: impl Into<String>) -> Self {
        TlmnReply::Text(s.into())
    }
}

/// Hiệu ứng router/adapter phải thực thi sau khi handler trả về.
#[derive(Debug, Clone)]
pub enum TlmnEffect {
    /// Gửi bài riêng (DM) cho 1 người chơi (bài sau khi chia / đổi lượt / gợi ý).
    SendPrivate { uid: String, text: String },
    /// Xóa bàn khỏi store (ván đã kết thúc/quyết toán).
    RemoveRoom,
    /// Hẹn giờ lượt 60s: tới hạn gọi `handle_turn_timeout`.
    ScheduleTurn { deadline_ms: u64, uid: String },
    /// Hủy timer lượt đang chờ (ván đã kết thúc sớm).
    CancelTurn,
    /// Hẹn đếm ngược 10s sau khi bấm start: tới hạn gọi
    /// `handle_countdown_complete` để chia bài (JS `scheduleStartCountdown`).
    ScheduleCountdown { deadline_ms: u64 },
    /// Hẹn hủy sảnh chờ 60 giây: tới hạn gọi `handle_lobby_timeout`
    /// (JS `scheduleLobbyCleanup` khi mở bàn).
    ScheduleLobby(TlmnLobbyTicket),
    /// Ghi cờ `tlmn_enabled` vào ThreadData (router viết store).
    SetGameEnabled(bool),
}

/// Kết quả của 1 lần xử lý (lệnh hoặc tin nhắn thường).
#[derive(Debug, Default)]
pub struct TlmnOutput {
    pub replies: Vec<TlmnReply>,
    pub effects: Vec<TlmnEffect>,
    /// `true` khi output này là cập nhật bàn (caption bàn + kết quả):
    /// adapter render card bàn Canvas kèm caption thay vì chỉ gửi text
    /// (JS `sendGroupRoom` gửi card `"tlmn"` view `"table"` mọi cập nhật).
    pub show_table: bool,
}

impl TlmnOutput {
    pub fn text(s: impl Into<String>) -> Self {
        TlmnOutput {
            replies: vec![TlmnReply::text(s)],
            effects: Vec::new(),
            show_table: false,
        }
    }
    /// Như `text` nhưng đánh dấu đây là cập nhật bàn → adapter render
    /// card bàn Canvas (xem `show_table`).
    pub fn table(s: impl Into<String>) -> Self {
        TlmnOutput {
            replies: vec![TlmnReply::text(s)],
            effects: Vec::new(),
            show_table: true,
        }
    }
    pub fn empty() -> Self {
        TlmnOutput::default()
    }
    pub fn with_effect(mut self, effect: TlmnEffect) -> Self {
        self.effects.push(effect);
        self
    }
    /// Ghép các reply text thành 1 chuỗi (adapter fun.rs gửi 1 tin).
    pub fn joined_text(&self) -> String {
        let mut parts = Vec::new();
        for r in &self.replies {
            let TlmnReply::Text(t) = r;
            parts.push(t.clone());
        }
        parts.join("\n")
    }
}

/// Handler lớp lệnh Tiến Lên (không giữ state — mọi bàn nằm trong `Games`).
// ── Spec Canvas (cho canvas, port input của `core/canvas/tlmn.js`) ───────

/// Một lá bài thành JSON cho renderer (`{suit: "b"|"ch"|"r"|"c", rank}`),
/// đúng shape test `tlmn_hand_renders_750x542` trong `render.rs` dùng.
fn card_json(card: &crate::cards::Card) -> serde_json::Value {
    serde_json::json!({ "suit": card.suit.code(), "rank": card.rank })
}

/// Loại bộ bài thành chuỗi JS cho `lastPlay.type` (renderer
/// `tlmn_combo_label` dịch: `pairRun` → "ĐÔI THÔNG", `fourKind` → "TỨ QUÝ"...).
fn combo_kind_str(kind: crate::cards::ComboKind) -> &'static str {
    use crate::cards::ComboKind::*;
    match kind {
        Single => "single",
        Pair => "pair",
        Triple => "triple",
        FourKind => "fourKind",
        Straight => "straight",
        PairRun => "pairRun",
    }
}

/// Bàn Tiến Lên thành JSON cho view `"table"` (JS `sendGroupRoom`).
/// - `handCount: null` khi bàn đang chờ (chưa chia bài) để renderer vẽ
///   "ĐANG CHỜ" thay vì "0 LÁ" (JS `handCount == null`).
/// - `mode` luôn `"countCards"`: chế độ xếp hạng cũ đã bỏ (JS `mode` trả
///   đúng câu đó; renderer mặc định cũng là `countCards`).
/// - `place` lấy từ `results` (chỉ có sau khi kết thúc ván).
fn tlmn_room_json(room: &TlmnRoom) -> serde_json::Value {
    let waiting = room.status == crate::tlmn::RoomStatus::Waiting;
    let players: Vec<serde_json::Value> = room
        .players
        .iter()
        .map(|p| {
            let place = room
                .results
                .iter()
                .find(|r| r.0 == p.uid)
                .map(|r| r.2)
                .unwrap_or(0);
            serde_json::json!({
                "uid": p.uid,
                "name": p.name,
                "handCount": if waiting {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(room.hand_count(&p.uid))
                },
                "place": place,
                "ai": p.ai,
            })
        })
        .collect();
    serde_json::json!({
        "id": room.id,
        "bet": room.bet,
        "mode": "countCards",
        "practice": room.practice,
        "players": players,
        "turnUid": room.turn_uid,
        "waiting": waiting,
        "playedCount": room.played_count,
        "previousWinnerUid": room.previous_winner_uid,
        "lastPlay": match &room.last_play {
            Some(combo) => serde_json::json!({
                "name": room.player_name(&room.last_play_uid),
                "type": combo_kind_str(combo.kind),
                "cards": combo.cards.iter().map(card_json).collect::<Vec<_>>(),
            }),
            None => serde_json::Value::Null,
        },
    })
}

/// Spec JSON cho renderer Canvas `"tlmn"` (`render_tlmn`, render.rs:4337).
/// - `view = "table"`: card bàn trong nhóm (JS `sendGroupRoom`, kèm
///   mention người đến lượt do adapter thêm vào caption).
/// - `view = "hand"`: card bài riêng DM cho `uid` (JS `sendPrivateHand`);
///   `is_admin` bật biến thể "BÀI HOÀNG GIA CỦA ADMIN" của renderer
///   (JS `isAdmin(item.uid)` — admin bot).
/// Renderer đã có sẵn từ trước; trước đợt này không có builder nên
/// adapter chỉ gửi text (lỗi T1–T3 trong AUDIT-GAME-REPORT.md).
pub fn tlmn_canvas_spec(
    room: &TlmnRoom,
    view: &str,
    uid: &str,
    is_admin: bool,
) -> serde_json::Value {
    if view == "hand" {
        let hand = room.hands.get(uid).cloned().unwrap_or_default();
        let name = room
            .players
            .iter()
            .find(|p| p.uid == uid)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| room.player_name(uid));
        return serde_json::json!({
            "type": "tlmn",
            "view": "hand",
            "room": {
                "id": room.id,
                "bet": room.bet,
                "mode": "countCards",
                "practice": room.practice,
            },
            "player": { "uid": uid, "name": name },
            "hand": hand.iter().map(card_json).collect::<Vec<_>>(),
            "isTurn": uid == room.turn_uid,
            "isAdmin": is_admin,
        });
    }
    serde_json::json!({
        "type": "tlmn",
        "view": "table",
        "room": tlmn_room_json(room),
    })
}

#[derive(Debug, Default)]
pub struct TlmnHandler;

impl TlmnHandler {
    pub fn new() -> Self {
        TlmnHandler
    }

    /// Hiệu ứng gửi bài riêng cho mọi người thật trong bàn.
    fn deal_hands(&self, room: &TlmnRoom) -> Vec<TlmnEffect> {
        room.players
            .iter()
            .filter(|p| !p.ai)
            .map(|p| TlmnEffect::SendPrivate {
                uid: p.uid.clone(),
                text: crate::tlmn::hand_text(room, &p.uid, p.uid == room.turn_uid),
            })
            .collect()
    }

    /// Output kết thúc ván: caption + dòng kết quả + quyết toán + xóa bàn
    /// + cộng/trừ xu vào ví chung.
    fn finish_output(
        &self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        room: &TlmnRoom,
        notice: &str,
    ) -> TlmnOutput {
        let mut out = TlmnOutput::empty();
        out.show_table = true;
        let mut lines = vec![table_caption(room, notice)];
        // Quyết toán từ ký quỹ (idempotent, port JS `settleRoomWallets`):
        // thắng/thua tính từ tiền đã giữ + top-up phần thối/chặt vượt
        // mức giữ; không trừ lặp. Bàn luyện tập AI không cược xu
        // (reserve 0) và ván chưa có settlement thì không chạm ví.
        let settle_rows: Option<Vec<SettleRow>> =
            if room.practice || room.settlement.is_none() {
                None
            } else {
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
                let net = room
                    .settlement
                    .as_ref()
                    .map(|s| s.net.clone())
                    .unwrap_or_default();
                let mut escrow = room.escrow.clone();
                match settle_room(
                    wallet,
                    ledger,
                    &mut escrow,
                    &token,
                    &players,
                    &net,
                    &room.winner_uid,
                    "tlmn-settle-rules-v2",
                    Some("tlmn-settlement-topup"),
                ) {
                    Ok(rows) => {
                        games.tlmn.set_escrow(&room.thread_id, escrow);
                        Some(rows)
                    }
                    // Đã quyết toán rồi (gọi lại sau restore): vẫn dọn bàn,
                    // không trừ lặp — số dư không còn nên in net như cũ.
                    Err(SettleError::AlreadySettled) => None,
                    Err(_) => {
                        // Giữ bàn để đối soát (đúng JS `finishGame`):
                        // không RemoveRoom, không tự trừ lặp.
                        return TlmnOutput::text(
                            "⚠️ Chưa thể chốt xu Tiến Lên an toàn. Bot giữ nguyên dữ liệu bàn để tự đối soát, không tự trừ lặp.",
                        );
                    }
                }
            };
        lines.push(tlmn_settlement_text(room, settle_rows.as_deref()));
        out.replies.push(TlmnReply::text(lines.join("\n")));
        out.effects.push(TlmnEffect::RemoveRoom);
        out.effects.push(TlmnEffect::CancelTurn);
        out
    }

    /// Caption bàn + hẹn giờ lượt (dùng sau khi chia bài / đánh / bỏ lượt).
    fn caption_with_turn(&self, room: &TlmnRoom, notice: &str) -> TlmnOutput {
        let mut out = TlmnOutput::table(table_caption(room, notice));
        if room.status == crate::tlmn::RoomStatus::Playing {
            if let Some(deadline) = room.turn_deadline_ms {
                out.effects.push(TlmnEffect::ScheduleTurn {
                    deadline_ms: deadline,
                    uid: room.turn_uid.clone(),
                });
            }
        }
        out
    }

    /// Chạy các lượt AI luyện tập cho tới khi tới lượt người / hết ván.
    /// Trả room mới nhất; `finished` = true khi AI đánh xong ván.
    fn advance_ai(&self, games: &mut Games, thread_id: &str) -> (Option<TlmnRoom>, bool) {
        let mut finished = false;
        let mut last: Option<TlmnRoom> = None;
        for _ in 0..12 {
            let room = games.tlmn.get(thread_id);
            let Some(room) = room else { break };
            if room.status != crate::tlmn::RoomStatus::Playing || !is_ai_uid(&room.turn_uid) {
                last = Some(room);
                break;
            }
            let Some(outcome) = games.tlmn.ai_take_turn(thread_id) else {
                break;
            };
            finished = outcome.finished;
            last = Some(outcome.room.clone());
            if finished {
                break;
            }
        }
        (last, finished)
    }

    /// Tên game đang xung đột với Tiến Lên trong nhóm (để in đúng text JS).
    fn conflict_name(games: &Games, thread_id: &str) -> Option<&'static str> {
        if games.sam.is_busy(thread_id) {
            Some("Sâm Lốc")
        } else if games.caro.is_busy(thread_id) {
            Some("Caro")
        } else if games.noitu.is_active(thread_id)
            || games.noitu_quick.is_active(thread_id)
            || games.noitu_rooms.get(thread_id).is_some()
        {
            Some("Nối Từ/Ghép Chữ")
        } else {
            None
        }
    }

    /// Tin nhắn thường này có phải input của bàn Tiến Lên không?
    ///
    /// Khớp JS `shouldQueueIncoming`: chưa có bàn → chỉ "go"; có bàn →
    /// stop/leave; đang chờ → go/start/join mã; đang chơi + người trong bàn
    /// → goiy/auto/bo/cú pháp bài.
    pub fn is_tlmn_message(
        &self,
        games: &Games,
        thread_id: &str,
        uid: &str,
        text: &str,
        game_enabled: bool,
    ) -> bool {
        if !game_enabled {
            return false;
        }
        let lower = text.trim().to_lowercase();
        if lower.is_empty() {
            return false;
        }
        let Some(room) = games.tlmn.get(thread_id) else {
            return lower == "go";
        };
        if lower == "stop" || lower == "leave" {
            return true;
        }
        match room.status {
            crate::tlmn::RoomStatus::Waiting => {
                lower == "go"
                    || lower == "start"
                    || (lower.starts_with("join ")
                        && lower[5..].trim().len() == 5
                        && lower[5..].trim().chars().all(|c| c.is_ascii_digit()))
            }
            crate::tlmn::RoomStatus::Playing => {
                if !room.is_player(uid) {
                    return false;
                }
                if matches!(
                    lower.as_str(),
                    "goi y" | "goiy" | "hint" | "suggest" | "auto" | "danh nhanh"
                        | "ra nhanh" | "tu dong" | "bo" | "pass" | "skip"
                ) {
                    return true;
                }
                looks_like_tlmn_play(&lower)
            }
            crate::tlmn::RoomStatus::Finished => false,
        }
    }

    /// Xử lý lệnh `/tlmn ...` — port JS `runCommand`.
    pub fn handle_command(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        input: TlmnInput,
    ) -> TlmnOutput {
        let prefix = input.prefix.clone();
        let action = input
            .args
            .first()
            .map(|a| a.to_lowercase())
            .unwrap_or_default();
        let rest: Vec<String> = input.args.iter().skip(1).cloned().collect();

        // help / không có action.
        if action.is_empty() || action == "help" {
            return TlmnOutput::text(tlmn_help(&prefix));
        }

        // Đang đếm ngược 10s: JS `runCommand` chỉ cho `stop`/`info`/
        // `help` (các nhánh `go`/`join`/`start`/`leave` dưới đây có câu
        // báo riêng từng trường hợp; `status` là phần mở rộng của Rust
        // nên cũng cho xem — caption lúc này hiện đồng hồ đếm ngược).
        // Mọi hành động khác (cuoc/mode/on/off/bxh/pay/goiy/auto/pass/
        // đánh bài...) đều bị chặn.
        if !matches!(
            action.as_str(),
            "go" | "join" | "start" | "leave" | "stop" | "info" | "status"
        ) {
            if let Some(room) = games.tlmn.get(&input.thread_id) {
                if room.start_countdown_at_ms.is_some() {
                    return TlmnOutput::text(
                        "⏱️ Bàn Tiến Lên đang đếm ngược. Chỉ chủ phòng có thể dùng !tlmn stop để hủy.",
                    );
                }
            }
        }

        // ai / vsai / bot — luyện tập với 3 AI (chỉ Admin bot, JS).
        if matches!(action.as_str(), "ai" | "vsai" | "bot") {
            if !input.is_group {
                return TlmnOutput::text(
                    "⚠️ Hãy dùng !tlmn ai trong nhóm để mở bàn luyện tập.",
                );
            }
            if !input.is_admin {
                return TlmnOutput::text(
                    "⛔ Chế độ luyện tập với AI hiện chỉ dành cho Admin bot.",
                );
            }
            if !input.game_enabled {
                return TlmnOutput::text("🚫 Game Tiến Lên đã tắt trong nhóm này.");
            }
            if games.tlmn.get(&input.thread_id).is_some() {
                return TlmnOutput::text(
                    "⚠️ Nhóm đang có bàn Tiến Lên hoặc dữ liệu bàn cần khôi phục. Hãy kết thúc bàn hiện tại trước.",
                );
            }
            if let Some(conflict) = Self::conflict_name(games, &input.thread_id) {
                return TlmnOutput::text(format!(
                    "⚠️ Nhóm đang chơi game {conflict}. Hãy kết thúc game đó trước."
                ));
            }
            return match games
                .tlmn
                .create_practice(&input.thread_id, &input.uid, &input.name)
            {
                Err(_) => TlmnOutput::text("⚠️ Không thể tạo bàn luyện tập với AI."),
                // JS `createAiPractice` gọi `startRoom` nên bàn luyện tập
                // cũng đếm ngược 10s như bàn thường; chia bài khi hết giờ
                // (xem `handle_countdown_complete`).
                Ok(_room) => match games.tlmn.begin_countdown(&input.thread_id, &input.uid) {
                    Err(_) => TlmnOutput::text("⚠️ Không thể bắt đầu bàn luyện tập."),
                    Ok(room) => {
                        let deadline = room.start_countdown_at_ms.unwrap_or(0);
                        let mut out = TlmnOutput::table(table_caption(
                            &room,
                            "⏱️ CHỦ PHÒNG ĐÃ BẤM START! Bàn đã mở, trận đấu bắt đầu sau 10 giây. Đồng hồ reaction sẽ đếm ngược; hãy chuẩn bị nhận bài.",
                        ));
                        out.effects.push(TlmnEffect::ScheduleCountdown {
                            deadline_ms: deadline,
                        });
                        out
                    }
                },
            };
        }

        // go — mở bàn hoặc vào bàn đang chờ.
        if action == "go" {
            if !input.is_group {
                return TlmnOutput::text("⚠️ Game Tiến Lên chỉ mở trong nhóm.");
            }
            if !input.game_enabled {
                return TlmnOutput::text("🚫 Game Tiến Lên đã tắt trong nhóm này.");
            }
            if let Some(room) = games.tlmn.get(&input.thread_id) {
                match room.status {
                    crate::tlmn::RoomStatus::Waiting => {
                        return match games.tlmn.join_waiting(
                            &input.thread_id,
                            &input.uid,
                            &input.name,
                        ) {
                            Err("STARTING") => TlmnOutput::text(
                                "⏱️ Bàn Tiến Lên đang đếm ngược, không thể vào giữa chừng.",
                            ),
                            Err(_) => TlmnOutput::text("⚠️ Không thể vào bàn đang chờ."),
                            Ok((room, already)) => {
                                let notice = if already {
                                    "✅ Bạn đã có tên trong bàn.".to_string()
                                } else {
                                    format!(
                                        "✅ {} đã tham gia bàn.",
                                        clean_name(&input.name, &input.uid)
                                    )
                                };
                                TlmnOutput::table(table_caption(&room, &notice))
                            }
                        };
                    }
                    crate::tlmn::RoomStatus::Playing => {
                        if room.is_player(&input.uid) {
                            return TlmnOutput::table(table_caption(
                                &room,
                                "✅ Bạn đang ở trong ván này.",
                            ));
                        }
                        return TlmnOutput::text(
                            "⚠️ Nhóm đang có một ván Tiến Lên. Hãy chờ ván hiện tại kết thúc.",
                        );
                    }
                    crate::tlmn::RoomStatus::Finished => {
                        games.tlmn.remove(&input.thread_id);
                    }
                }
            }
            if let Some(conflict) = Self::conflict_name(games, &input.thread_id) {
                return TlmnOutput::text(format!(
                    "⚠️ Nhóm đang chơi game {conflict}. Hãy kết thúc game đó trước khi mở Tiến Lên."
                ));
            }
            return match games
                .tlmn
                .create(&input.thread_id, &input.uid, &input.name, "")
            {
                Err(_) => TlmnOutput::text("⚠️ Nhóm đã có bàn Tiến Lên đang hoạt động."),
                Ok(room) => {
                    // Hẹn hủy sảnh chờ sau 60 giây (JS `scheduleLobbyCleanup`
                    // khi mở bàn) — vé đi theo effect để adapter hẹn timer.
                    let mut out = TlmnOutput::table(table_caption(
                        &room,
                        "💡 Chủ phòng có thể đổi mức cược trước khi bấm start.",
                    ));
                    if let Some(ticket) =
                        games.tlmn.schedule_lobby_timeout(&input.thread_id)
                    {
                        out.effects.push(TlmnEffect::ScheduleLobby(ticket));
                    }
                    out
                }
            };
        }

        // join <mã> — vào bàn theo mã 5 chữ số.
        if action == "join" {
            if !input.is_group {
                return TlmnOutput::text("⚠️ Hãy tham gia bàn trong nhóm đã mở bàn.");
            }
            if !input.game_enabled {
                return TlmnOutput::text("🚫 Game Tiến Lên đã tắt trong nhóm này.");
            }
            if let Some(conflict) = Self::conflict_name(games, &input.thread_id) {
                if games.tlmn.get(&input.thread_id).is_none() {
                    return TlmnOutput::text(format!(
                        "⚠️ Nhóm đang chơi game {conflict}."
                    ));
                }
            }
            let code = rest.first().cloned().unwrap_or_default();
            if code.len() != 5 || !code.chars().all(|c| c.is_ascii_digit()) {
                return TlmnOutput::text("⚠️ Mã bàn Tiến Lên phải có 5 chữ số.");
            }
            return match games
                .tlmn
                .join(&input.thread_id, &code, &input.uid, &input.name)
            {
                Err("ROOM_NOT_FOUND") => {
                    TlmnOutput::text(format!("⚠️ Không tìm thấy bàn Tiến Lên {code}."))
                }
                Err("WRONG_GROUP") => {
                    TlmnOutput::text(format!("⚠️ Bàn Tiến Lên {code} không thuộc nhóm này."))
                }
                Err("NOT_WAITING") => TlmnOutput::text(format!(
                    "⚠️ Bàn Tiến Lên {code} đã bắt đầu hoặc đã kết thúc."
                )),
                Err("STARTING") => TlmnOutput::text(
                    "⏱️ Bàn đang đếm ngược, không thể tham gia giữa chừng.",
                ),
                Err("FULL") => TlmnOutput::text(format!("⚠️ Bàn Tiến Lên {code} đã đầy.")),
                Err(_) => TlmnOutput::text("⚠️ Không thể tham gia bàn Tiến Lên."),
                Ok((room, already)) => {
                    let notice = if already {
                        "✅ Bạn đã ở trong bàn.".to_string()
                    } else {
                        format!("✅ {} đã vào bàn.", clean_name(&input.name, &input.uid))
                    };
                    TlmnOutput::table(table_caption(&room, &notice))
                }
            };
        }

        // start — giữ cược trước khi đếm ngược (JS `startRoom` đặt
        // `startCountdownAt`; chia bài chỉ khi hết giờ — xem
        // `handle_countdown_complete`). Không chia bài ngay như trước.
        if action == "start" {
            let Some(room) = games.tlmn.get(&input.thread_id) else {
                return TlmnOutput::text("⚠️ Không có bàn đang chờ trong nhóm.");
            };
            if room.status != crate::tlmn::RoomStatus::Waiting {
                return TlmnOutput::text("⚠️ Không có bàn đang chờ trong nhóm.");
            }
            if room.owner_id != input.uid {
                return TlmnOutput::text("⛔ Chỉ chủ phòng mới được bắt đầu.");
            }
            if room.start_countdown_at_ms.is_some() {
                return TlmnOutput::text("⏱️ Bàn đang đếm ngược. Vui lòng đợi đồng hồ về 0.");
            }
            if room.players.len() < 2 {
                return TlmnOutput::text("⚠️ Cần ít nhất 2 người chơi mới bắt đầu được.");
            }
            // JS: giữ 100×cược/người; bàn luyện tập giữ 0 (không ký quỹ).
            let reserve = crate::escrow::tlmn_reserve_per_player(room.bet, room.practice);
            if reserve > 0 {
                let mut room = room;
                let lock_id = if room.game_token.is_empty() {
                    room.id.clone()
                } else {
                    room.game_token.clone()
                };
                let players: Vec<EscrowPlayer> = room
                    .players
                    .iter()
                    .map(|p| EscrowPlayer { uid: p.uid.clone(), name: p.name.clone() })
                    .collect();
                match reserve_room(wallet, ledger, &mut room.escrow, &room.id, &players, reserve, &lock_id) {
                    ReserveOutcome::Ok { .. } => {
                        games.tlmn.set_escrow(&input.thread_id, room.escrow.clone());
                    }
                    ReserveOutcome::Insufficient { player_name, coins, required, refund_pending, .. } => {
                        games.tlmn.set_escrow(&input.thread_id, room.escrow.clone());
                        return TlmnOutput::text(if refund_pending {
                            "⚠️ Không thể xác nhận hoặc hoàn khoản giữ cược an toàn. Bàn chưa bắt đầu; dữ liệu đối soát được giữ lại.".to_string()
                        } else {
                            format!("💸 {player_name} chưa đủ xu. Cần giữ trước {} (hiện có {}).",
                                format_money(required), format_money(coins))
                        });
                    }
                    ReserveOutcome::StorageError { .. } => {
                        games.tlmn.set_escrow(&input.thread_id, room.escrow.clone());
                        return TlmnOutput::text("⚠️ Không thể xác nhận hoặc hoàn khoản giữ cược an toàn. Bàn chưa bắt đầu; dữ liệu đối soát được giữ lại.");
                    }
                }
            }
            return match games.tlmn.begin_countdown(&input.thread_id, &input.uid) {
                Err("NO_GAME") | Err("NOT_WAITING") => {
                    TlmnOutput::text("⚠️ Không có bàn đang chờ trong nhóm.")
                }
                Err("NOT_OWNER") => TlmnOutput::text("⛔ Chỉ chủ phòng mới được bắt đầu."),
                Err("NEED_TWO_PLAYERS") => {
                    TlmnOutput::text("⚠️ Cần ít nhất 2 người chơi mới bắt đầu được.")
                }
                Err("COUNTING_DOWN") => {
                    TlmnOutput::text("⏱️ Bàn đang đếm ngược. Vui lòng đợi đồng hồ về 0.")
                }
                Err(_) => TlmnOutput::text("⚠️ Không thể bắt đầu bàn Tiến Lên."),
                Ok(room) => {
                    let deadline = room.start_countdown_at_ms.unwrap_or(0);
                    let mut out = TlmnOutput::table(table_caption(
                        &room,
                        "⏱️ CHỦ PHÒNG ĐÃ BẤM START! Bàn đã mở, trận đấu bắt đầu sau 10 giây. Đồng hồ reaction sẽ đếm ngược; hãy chuẩn bị nhận bài.",
                    ));
                    out.effects.push(TlmnEffect::ScheduleCountdown {
                        deadline_ms: deadline,
                    });
                    out
                }
            };
        }

        // leave — rời bàn.
        if action == "leave" {
            return self.do_leave(games, wallet, ledger, &input.thread_id, &input.uid);
        }

        // stop — hủy bàn (chủ phòng).
        if action == "stop" {
            let Some(room) = games.tlmn.get(&input.thread_id) else {
                return TlmnOutput::text("⚠️ Không có bàn Tiến Lên.");
            };
            if room.owner_id != input.uid {
                return TlmnOutput::text("⛔ Chỉ chủ phòng mới được hủy bàn.");
            }
            return match games.tlmn.stop(&input.thread_id, &input.uid) {
                Err(_) => TlmnOutput::text("⚠️ Không có bàn Tiến Lên."),
                Ok(mut room) => {
                    if !refund_room(wallet, ledger, &mut room.escrow, &room.id) {
                        // Giữ bàn + ký quỹ để đối soát (đúng JS doLeave):
                        // bàn restore lại RAM, persist ghi snapshot dở.
                        games.tlmn.restore(room);
                        return TlmnOutput::text(
                            "⚠️ Bàn đang có khoản cược chờ chưa hoàn an toàn. Bàn vẫn được giữ để đối soát, chưa bị xóa.",
                        );
                    }
                    TlmnOutput::text(format!("🛑 Đã hủy bàn #{}.", room.id))
                        .with_effect(TlmnEffect::CancelTurn)
                }
            };
        }

        // cuoc / bet — đổi cược khi bàn đang chờ.
        if matches!(action.as_str(), "cuoc" | "bet") {
            let raw = rest.first().cloned().unwrap_or_default();
            let Some(amount) = parse_amount(&raw) else {
                return TlmnOutput::text("⚠️ Mức cược không hợp lệ. Ví dụ:!tlmn cuoc 10k.");
            };
            let Some(room) = games.tlmn.get(&input.thread_id) else {
                return TlmnOutput::text("⚠️ Chỉ đổi cược khi bàn đang chờ.");
            };
            if room.status != crate::tlmn::RoomStatus::Waiting {
                return TlmnOutput::text("⚠️ Ván đã bắt đầu, không thể đổi cược.");
            }
            if room.owner_id != input.uid {
                return TlmnOutput::text("⛔ Chỉ chủ phòng được đổi cược.");
            }
            if !(TLMN_MIN_BET..=TLMN_MAX_BET).contains(&amount) {
                return TlmnOutput::text("⚠️ Cược phải từ 1K$ đến 10M$.");
            }
            return match games.tlmn.set_bet(&input.thread_id, &input.uid, amount) {
                Err("NOT_OWNER") => TlmnOutput::text("⛔ Chỉ chủ phòng được đổi cược."),
                Err("INVALID_BET") => TlmnOutput::text("⚠️ Cược phải từ 1K$ đến 10M$."),
                Err(_) => TlmnOutput::text("⚠️ Ván đã bắt đầu, không thể đổi cược."),
                Ok(room) => TlmnOutput::table(table_caption(
                    &room,
                    &format!(
                        "💰 Chủ phòng đã đổi mức cược thành {}.",
                        format_money(amount)
                    ),
                )),
            };
        }

        // mode — chế độ xếp hạng cũ đã bỏ (JS).
        if action == "mode" {
            return TlmnOutput::text(
                "ℹ️ Luật mới kết thúc ván khi người đầu tiên đánh hết bài; chế độ xếp hạng cũ đã được bỏ.",
            );
        }

        // on / off — bật/tắt game (Admin bot).
        if action == "on" || action == "off" {
            if !input.is_admin {
                return TlmnOutput::text(
                    "⛔ Chỉ Spadmin/Admin bot mới được bật hoặc tắt game.",
                );
            }
            if action == "on" {
                return TlmnOutput::text("🟢 Đã bật Tiến Lên trong nhóm.")
                    .with_effect(TlmnEffect::SetGameEnabled(true));
            }
            games.tlmn.remove(&input.thread_id);
            let mut out = TlmnOutput::text("🔴 Đã tắt Tiến Lên trong nhóm.");
            out.effects.push(TlmnEffect::SetGameEnabled(false));
            out.effects.push(TlmnEffect::CancelTurn);
            return out;
        }

        // info — THÔNG TIN VÍ (JS), không phải trạng thái bàn.
        if action == "info" {
            let data = wallet.load(&input.uid);
            return TlmnOutput::text(tlmn_wallet_info_text(&data));
        }

        // status — trạng thái bàn (thêm, như fun.rs cũ).
        if action == "status" {
            return match games.tlmn.get(&input.thread_id) {
                Some(room) => TlmnOutput::table(table_caption(&room, "")),
                None => TlmnOutput::text("⚠️ Nhóm chưa có bàn Tiến Lên."),
            };
        }

        // bxh / rank — bảng xếp hạng đại gia.
        if matches!(action.as_str(), "bxh" | "rank") {
            let rows = wallet.all();
            return TlmnOutput::text(tlmn_leaderboard_text(&rows));
        }

        // pay / nap — chuyển / nạp xu.
        if matches!(action.as_str(), "pay" | "nap") {
            let target = input.mentions.first().cloned();
            let amount = rest.last().and_then(|r| parse_amount(r));
            let (Some((target_uid, target_name)), Some(amount)) = (target, amount) else {
                return TlmnOutput::text(format!(
                    "⚠️ Dùng:!tlmn {action} @user 10k."
                ));
            };
            if target_uid == input.uid {
                return TlmnOutput::text("⚠️ Không thể chuyển xu cho chính mình.");
            }
            if action == "nap" && !input.is_admin {
                return TlmnOutput::text("⛔ Chỉ Spadmin/Admin bot mới được nạp xu.");
            }
            // transferId = uid + ":" + msgId (JS) — rỗng thì hậu tố
            // ngẫu nhiên như JS fallback (crypto.randomUUID).
            let transfer_id = if input.msg_id.is_empty() {
                format!("{}:{}", input.uid, random_transfer_suffix())
            } else {
                format!("{}:{}", input.uid, input.msg_id)
            };
            // Giữ tên người nhận như bản Rust cũ (set khi tên rỗng) để
            // BXH hiển thị tên — JS pay không set tên người nhận.
            {
                let mut receiver = wallet.load(&target_uid);
                if receiver.name.is_empty() {
                    receiver.name = target_name.clone();
                    wallet.save(&target_uid, &receiver);
                }
            }
            if action == "pay" {
                match begin_pay(wallet, ledger, &input.uid, &target_uid, amount, &transfer_id) {
                    PayBeginOutcome::Ok => {}
                    PayBeginOutcome::Insufficient { .. } => {
                        return TlmnOutput::text(format!(
                            "💸 Bạn không đủ xu để chuyển {}.",
                            format_money(amount)
                        ))
                    }
                    PayBeginOutcome::HasPending => {
                        return TlmnOutput::text(
                            "⏳ Bạn đang có giao dịch chờ đồng bộ. Vui lòng đợi bot xử lý xong trước khi chuyển tiếp.",
                        )
                    }
                    PayBeginOutcome::StorageFailed => {
                        return TlmnOutput::text(
                            "⏳ Giao dịch đã lưu chờ xử lý. Không gửi lại lệnh.",
                        )
                    }
                }
                match complete_pay(wallet, ledger, &input.uid, &target_uid, amount, &transfer_id) {
                    Ok(()) => {
                        return TlmnOutput::text(format!(
                            "✅ Đã chuyển {} cho người chơi.",
                            format_money(amount)
                        ))
                    }
                    Err(PayCompleteError::TargetFailed) => {
                        return TlmnOutput::text(
                            "⏳ Giao dịch đã lưu chờ xử lý. Không gửi lại lệnh.",
                        )
                    }
                    Err(PayCompleteError::FinalizeFailed) => {
                        return TlmnOutput::text(
                            "⏳ Người nhận đã được cộng xu; bot đang hoàn tất biên nhận, không cần gửi lại lệnh.",
                        )
                    }
                }
            }
            // nap
            match nap(wallet, ledger, &target_uid, amount, &transfer_id) {
                Ok(_) => {
                    return TlmnOutput::text(format!(
                        "✅ Đã nạp {} cho người chơi.",
                        format_money(amount)
                    ))
                }
                Err(()) => {
                    return TlmnOutput::text(
                        "❌ Không thể cập nhật ví người nhận; vui lòng thử lại sau.",
                    )
                }
            }
        }

        // goiy / hint / suggest — gợi ý nước đi (gửi RIÊNG như JS).
        if matches!(action.as_str(), "goiy" | "hint" | "suggest") {
            return self.do_hint(games, &input.thread_id, &input.uid);
        }

        // auto — bot đánh giúp (nước gợi ý) hoặc tự bỏ lượt.
        if action == "auto" {
            return self.do_auto(games, wallet, ledger, &input.thread_id, &input.uid, &input.name);
        }

        // pass / bo — bỏ lượt.
        if matches!(action.as_str(), "pass" | "bo") {
            return self.do_pass(games, wallet, ledger, &input.thread_id, &input.uid, &input.name);
        }

        // Không khớp nhánh nào → help như JS.
        TlmnOutput::text(tlmn_help(&prefix))
    }

    /// Rời bàn — port JS `doLeave`. Đang đếm ngược thì không rời được
    /// (JS `doLeave` — chỉ chủ phòng `stop` mới hủy được).
    fn do_leave(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
    ) -> TlmnOutput {
        let Some(room) = games.tlmn.get(thread_id) else {
            return TlmnOutput::text("⚠️ Bạn chưa ở trong bàn Tiến Lên.");
        };
        if room.start_countdown_at_ms.is_some() {
            return TlmnOutput::text(
                "⏱️ Bàn Tiến Lên đang đếm ngược. Không thể rời bàn lúc này; chủ phòng có thể dùng !tlmn stop để hủy.",
            );
        }
        if !room.is_player(uid) {
            return TlmnOutput::text("⚠️ Bạn không có trong bàn Tiến Lên này.");
        }
        let was_playing = room.status == crate::tlmn::RoomStatus::Playing;
        match games.tlmn.leave(thread_id, uid) {
            Err(_) => TlmnOutput::text("⚠️ Bạn chưa ở trong bàn Tiến Lên."),
            Ok(outcome) => {
                if outcome.cancelled {
                    // Chủ rời / hết người → hủy bàn chờ: hoàn ký quỹ
                    // (thường chưa giữ gì vì reserve chỉ ở `start`).
                    let mut room = outcome.room;
                    if !refund_room(wallet, ledger, &mut room.escrow, &room.id) {
                        games.tlmn.restore(room);
                        return TlmnOutput::text(
                            "⚠️ Bàn đang có khoản cược chờ chưa hoàn an toàn. Bàn vẫn được giữ để đối soát, chưa bị xóa.",
                        );
                    }
                    let mut out = TlmnOutput::table(table_caption(
                        &room,
                        "👋 Một người chơi đã rời bàn.",
                    ));
                    out.replies.push(TlmnReply::text("👋 Bạn đã rời bàn chờ."));
                    out
                } else if outcome.finished {
                    self.finish_output(games, wallet, ledger, &outcome.room, "")
                } else {
                    let mut out =
                        self.caption_with_turn(&outcome.room, "👋 Một người chơi đã rời bàn.");
                    out.replies.push(TlmnReply::text(if was_playing {
                        "🚪 Bạn đã rời ván và bị xếp cuối bàn."
                    } else {
                        "👋 Bạn đã rời bàn chờ."
                    }));
                    out
                }
            }
        }
    }

    /// Gợi ý nước đi — port JS `sendMoveHint` (gửi RIÊNG như JS).
    ///
    /// Không có nước hợp lệ → gợi ý bỏ lượt (gửi riêng). Lỗi gửi DM được
    /// adapter báo lại bằng text "⚠️ Chưa gửi được gợi ý vào bài riêng."
    /// (xem `TlmnEffect::SendPrivate`).
    fn do_hint(&mut self, games: &mut Games, thread_id: &str, uid: &str) -> TlmnOutput {
        let Some(room) = games.tlmn.get(thread_id) else {
            return TlmnOutput::text("⚠️ Không có ván Tiến Lên đang chơi.");
        };
        if room.status != crate::tlmn::RoomStatus::Playing || room.turn_uid != uid {
            return TlmnOutput::text("⏳ Chưa đến lượt bạn.");
        }
        let Some(combo) = games.tlmn.hint_move(thread_id, uid) else {
            return TlmnOutput::empty().with_effect(TlmnEffect::SendPrivate {
                uid: uid.to_string(),
                text: "⛔ Không có bộ hợp lệ để chặn. Bạn có thể gõ bo để bỏ lượt."
                    .to_string(),
            });
        };
        let input = combo
            .cards
            .iter()
            .map(|c| c.code())
            .collect::<Vec<_>>()
            .join(" ");
        TlmnOutput::empty().with_effect(TlmnEffect::SendPrivate {
            uid: uid.to_string(),
            text: format!(
                "⚡ GỢI Ý NƯỚC ĐÁNH NHANH\nBộ: {}\nLá: {}\nLệnh: {}\nCó thể gõ auto để bot đánh giúp hoặc tự chọn bằng chon 1,2.",
                combo.kind.label(),
                format_cards(&combo.cards),
                input
            ),
        })
    }

    /// Bot đánh giúp — port JS `chooseQuickMove` + `doPlay` trong `handleIncoming`.
    fn do_auto(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
        _name: &str,
    ) -> TlmnOutput {
        let Some(room) = games.tlmn.get(thread_id) else {
            return TlmnOutput::text("⚠️ Không có ván Tiến Lên đang chơi.");
        };
        if room.status != crate::tlmn::RoomStatus::Playing || room.turn_uid != uid {
            return TlmnOutput::text("⏳ Chưa đến lượt bạn.");
        }
        let Some(combo) = games.tlmn.hint_move(thread_id, uid) else {
            // JS: không tìm được nước đánh → báo riêng, để người chơi tự gõ bo.
            return TlmnOutput::empty().with_effect(TlmnEffect::SendPrivate {
                uid: uid.to_string(),
                text: "⛔ Không tìm được nước đánh hợp lệ; hãy gõ bo nếu được phép."
                    .to_string(),
            });
        };
        let input = combo
            .cards
            .iter()
            .map(|c| c.code())
            .collect::<Vec<_>>()
            .join(" ");
        match games.tlmn.play(thread_id, uid, &input) {
            Err(_) => TlmnOutput::text("⚠️ Bot không đánh được nước gợi ý."),
            Ok(outcome) => {
                if outcome.finished {
                    return self.finish_output(games, wallet, ledger, &outcome.room, "");
                }
                let (room, finished) = self.advance_ai(games, thread_id);
                let Some(room) = room else {
                    return TlmnOutput::text("⚠️ Ván Tiến Lên đã kết thúc.");
                };
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                let mut out = self.caption_with_turn(
                    &room,
                    &format!(
                        "🤖 Bot đã đánh giúp bạn: {}.",
                        format_cards(&outcome.combo.cards)
                    ),
                );
                out.effects.extend(self.deal_hands(&room));
                out
            }
        }
    }

    /// Bỏ lượt — dùng chung cho lệnh `/tlmn pass` và tin nhắn thường "bo".
    fn do_pass(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
        name: &str,
    ) -> TlmnOutput {
        match games.tlmn.pass(thread_id, uid) {
            Err("NOT_PLAYER") => TlmnOutput::text("⚠️ Bạn không tham gia bàn này."),
            Err("NOT_TURN") => TlmnOutput::text("⏳ Chưa đến lượt bạn."),
            Err("CANNOT_PASS_ON_LEAD") => TlmnOutput::text(
                "⚠️ Bạn đang được quyền ra bài, không thể bỏ lượt ở vòng mới.",
            ),
            Err("LEADER_CANNOT_PASS") => TlmnOutput::text(
                "⚠️ Người vừa đánh bài không thể tự bỏ lượt ở vòng đó.",
            ),
            Err("NO_GAME") => TlmnOutput::text("⚠️ Ván đã kết thúc."),
            Err(_) => TlmnOutput::text("⚠️ Không thể bỏ lượt."),
            Ok(outcome) => {
                let (room, finished) = self.advance_ai(games, thread_id);
                let Some(room) = room else {
                    return TlmnOutput::text("⚠️ Ván Tiến Lên đã kết thúc.");
                };
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                let notice = if outcome.round_cleared {
                    format!("↪️ {name} đã bỏ lượt • Vòng mới bắt đầu.")
                } else {
                    format!("↪️ {name} đã bỏ lượt.")
                };
                let mut out = self.caption_with_turn(&room, &notice);
                out.effects.extend(self.deal_hands(&room));
                out
            }
        }
    }

    /// Đánh bài — dùng chung cho lệnh `/tlmn <nước>` và tin nhắn thường.
    fn do_play(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
        name: &str,
        text: &str,
    ) -> TlmnOutput {
        let Some(room) = games.tlmn.get(thread_id) else {
            return TlmnOutput::text(tlmn_help("/"));
        };
        if room.status != crate::tlmn::RoomStatus::Playing {
            return TlmnOutput::text(tlmn_help("/"));
        }
        if !room.is_player(uid) {
            return TlmnOutput::text(tlmn_help("/"));
        }
        match games.tlmn.play(thread_id, uid, text) {
            Err("NOT_PLAYER") => TlmnOutput::text("⚠️ Bạn không tham gia bàn này."),
            Err("NOT_TURN") => TlmnOutput::text("⏳ Chưa đến lượt bạn."),
            Err("UNRECOGNIZED_PLAY") => TlmnOutput::text(
                "⚠️ Không hiểu cách đánh. Ví dụ: 4b, doi 4, sanh 4567, tuquy 4.",
            ),
            Err("INVALID_SELECTION") => TlmnOutput::text(
                "⚠️ Số lá không hợp lệ. Dùng chon 1 hoặc chon 1,2 theo số trên ảnh.",
            ),
            Err("EMPTY_PLAY") => TlmnOutput::text("⚠️ Hãy nhập lá bài muốn đánh."),
            Err("NOT_ENOUGH_CARDS") => {
                TlmnOutput::text("⚠️ Bạn không có đủ lá để tạo tổ hợp đó.")
            }
            Err("INVALID_STRAIGHT") => TlmnOutput::text(
                "⚠️ Sảnh phải gồm ít nhất 3 lá liên tiếp và không được có heo.",
            ),
            Err("INVALID_COMBINATION") => TlmnOutput::text(
                "⚠️ Bộ bài không hợp lệ. Hãy kiểm tra lẻ/đôi/sám/sảnh/tứ quý/đôi thông.",
            ),
            Err("CARD_NOT_IN_HAND") => {
                TlmnOutput::text("⚠️ Lá bài đó không có trong bài riêng của bạn.")
            }
            Err("DUPLICATE_CARD") => {
                TlmnOutput::text("⚠️ Bạn đã nhập trùng một lá bài.")
            }
            Err("CANNOT_BEAT") => {
                TlmnOutput::text("⛔ Bài này không chặt được bộ đang nằm trên bàn.")
            }
            Err("ALREADY_PASSED") => TlmnOutput::text(
                "⛔ Bạn đã bỏ lượt; chỉ được quay lại vòng này bằng 4 đôi thông.",
            ),
            Err("MUST_PLAY_THREE_SPADES") => {
                TlmnOutput::text("♠ Ván đầu phải đánh 3♠.")
            }
            Err("NO_GAME") => TlmnOutput::text("⚠️ Ván đã kết thúc."),
            Err(_) => TlmnOutput::text("⚠️ Không thể đánh bộ bài này."),
            Ok(outcome) => {
                if outcome.finished {
                    return self.finish_output(games, wallet, ledger, &outcome.room, "");
                }
                let hand_count = outcome.room.hand_count(uid);
                let mut notice = format!(
                    "✅ {} vừa đánh {} • Còn {} lá.",
                    name,
                    format_cards(&outcome.combo.cards),
                    hand_count
                );
                if let Some(chop) = &outcome.chop {
                    notice.push_str(&format!("\n⚔️ Chặt {}!", format_money(chop.amount)));
                }
                let (room, finished) = self.advance_ai(games, thread_id);
                let Some(room) = room else {
                    return TlmnOutput::text("⚠️ Ván Tiến Lên đã kết thúc.");
                };
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                let mut out = self.caption_with_turn(&room, &notice);
                out.effects.extend(self.deal_hands(&room));
                out
            }
        }
    }

    /// Xử lý tin nhắn thường trong nhóm đang có bàn Tiến Lên — port JS
    /// `handleIncoming` / `shouldQueueIncoming`.
    ///
    /// Router chỉ gọi khi `is_tlmn_message` trả true.
    pub fn handle_incoming(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        incoming: TlmnIncoming,
    ) -> TlmnOutput {
        let text = incoming.text.trim().to_string();
        let lower = text.to_lowercase();
        let thread_id = incoming.thread_id.clone();
        let uid = incoming.uid.clone();
        let name = incoming.name.clone();

        // Chưa có bàn → chỉ "go" mở bàn.
        if games.tlmn.get(&thread_id).is_none() {
            if lower == "go" {
                let input = TlmnInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["go".to_string()],
                    prefix: "/".to_string(),
                    is_admin: incoming.is_admin,
                    is_group: incoming.is_group,
                    game_enabled: incoming.game_enabled,
                    mentions: Vec::new(),
                    msg_id: String::new(),
                    now_ms: incoming.now_ms,
                };
                return self.handle_command(games, wallet, ledger, input);
            }
            return TlmnOutput::empty();
        }

        // stop / leave nhận ở mọi trạng thái bàn.
        if lower == "stop" {
            let input = TlmnInput {
                thread_id: thread_id.clone(),
                uid: uid.clone(),
                name: name.clone(),
                args: vec!["stop".to_string()],
                prefix: "/".to_string(),
                is_admin: incoming.is_admin,
                is_group: incoming.is_group,
                game_enabled: incoming.game_enabled,
                mentions: Vec::new(),
                msg_id: String::new(),
                now_ms: incoming.now_ms,
            };
            return self.handle_command(games, wallet, ledger, input);
        }
        if lower == "leave" {
            return self.do_leave(games, wallet, ledger, &thread_id, &uid);
        }

        let Some(room) = games.tlmn.get(&thread_id) else {
            return TlmnOutput::empty();
        };
        if room.status == crate::tlmn::RoomStatus::Waiting {
            if lower == "go" {
                let input = TlmnInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["go".to_string()],
                    prefix: "/".to_string(),
                    is_admin: incoming.is_admin,
                    is_group: incoming.is_group,
                    game_enabled: incoming.game_enabled,
                    mentions: Vec::new(),
                    msg_id: String::new(),
                    now_ms: incoming.now_ms,
                };
                return self.handle_command(games, wallet, ledger, input);
            }
            if lower == "start" {
                let input = TlmnInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["start".to_string()],
                    prefix: "/".to_string(),
                    is_admin: incoming.is_admin,
                    is_group: incoming.is_group,
                    game_enabled: incoming.game_enabled,
                    mentions: Vec::new(),
                    msg_id: String::new(),
                    now_ms: incoming.now_ms,
                };
                return self.handle_command(games, wallet, ledger, input);
            }
            if lower.starts_with("join ") {
                let code = lower[5..].trim().to_string();
                let input = TlmnInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["join".to_string(), code],
                    prefix: "/".to_string(),
                    is_admin: incoming.is_admin,
                    is_group: incoming.is_group,
                    game_enabled: incoming.game_enabled,
                    mentions: Vec::new(),
                    msg_id: String::new(),
                    now_ms: incoming.now_ms,
                };
                return self.handle_command(games, wallet, ledger, input);
            }
            return TlmnOutput::empty();
        }
        if room.status != crate::tlmn::RoomStatus::Playing || !room.is_player(&uid) {
            return TlmnOutput::empty();
        }
        if matches!(lower.as_str(), "goi y" | "goiy" | "hint" | "suggest") {
            return self.do_hint(games, &thread_id, &uid);
        }
        if matches!(
            lower.as_str(),
            "auto" | "danh nhanh" | "ra nhanh" | "tu dong"
        ) {
            return self.do_auto(games, wallet, ledger, &thread_id, &uid, &name);
        }
        if matches!(lower.as_str(), "bo" | "pass" | "skip") {
            return self.do_pass(games, wallet, ledger, &thread_id, &uid, &name);
        }
        if looks_like_tlmn_play(&lower) {
            return self.do_play(games, wallet, ledger, &thread_id, &uid, &name, &text);
        }
        TlmnOutput::empty()
    }

    /// Timer trong fun.rs gọi khi tới deadline lượt (hiệu ứng `ScheduleTurn`).
    pub fn handle_turn_timeout(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
    ) -> TlmnOutput {
        match games.tlmn.timeout_turn(thread_id, uid) {
            Err(_) => TlmnOutput::empty(),
            Ok(outcome) => {
                if outcome.finished {
                    return self.finish_output(games, wallet, ledger, &outcome.room, "");
                }
                let (room, finished) = self.advance_ai(games, thread_id);
                let Some(room) = room else {
                    return TlmnOutput::text("⚠️ Ván Tiến Lên đã kết thúc.");
                };
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                let notice = if outcome.action == "pass" {
                    "⏰ Hết 60 giây, Bot tự bỏ lượt.".to_string()
                } else {
                    let cards = outcome
                        .combo
                        .as_ref()
                        .map(|c| format_cards(&c.cards))
                        .unwrap_or_default();
                    format!("⏰ Hết 60 giây, Bot tự đánh {cards}.")
                };
                let mut out = self.caption_with_turn(&room, &notice);
                out.effects.extend(self.deal_hands(&room));
                out
            }
        }
    }

    /// Timer trong fun.rs gọi khi hết 10s đếm ngược (hiệu ứng
    /// `ScheduleCountdown`): chia bài như `start` cũ — hoặc kết thúc
    /// ngay nếu tới trắng. Vé sai (bàn đã hủy / đếm ngược khác) thì im.
    /// Câu báo chia bài lấy đúng JS `completeStartCountdown` (khác câu
    /// cũ của Rust: "Đã chia bài cho từng người…" / luyện tập).
    pub fn handle_countdown_complete(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        deadline_ms: u64,
    ) -> TlmnOutput {
        match games.tlmn.complete_countdown(thread_id, deadline_ms) {
            Err(_) => TlmnOutput::empty(),
            Ok((room, finished)) => {
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                let (room, finished) = self.advance_ai(games, thread_id);
                let Some(room) = room else {
                    return TlmnOutput::text("⚠️ Không thể bắt đầu bàn Tiến Lên.");
                };
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                let notice = if room.practice {
                    "🎮 Đã chia bài luyện tập cho Admin. AI sẽ tự tìm nước đánh hợp lệ, không tự động nhường lượt."
                } else {
                    "🎮 Đã chia bài cho từng người. Người mở đầu được chọn ngẫu nhiên hoặc là người thắng ván trước."
                };
                let mut out = self.caption_with_turn(&room, notice);
                out.effects.extend(self.deal_hands(&room));
                out
            }
        }
    }

    /// Timer trong fun.rs gọi khi hết 60 giây sảnh chờ (hiệu ứng
    /// `ScheduleLobby`): hủy bàn + báo vào nhóm (JS
    /// `scheduleLobbyCleanup` — "⌛ Bàn Tiến Lên #… tự hủy sau thời
    /// gian chờ. Khoản cược chờ (nếu có) đã được hoàn."). Vé sai
    /// (bàn đã bắt đầu đếm ngược / đã chơi / vé cũ) thì im.
    pub fn handle_lobby_timeout(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        ticket: TlmnLobbyTicket,
        now_ms: u64,
    ) -> TlmnOutput {
        match games.tlmn.expire_lobby(thread_id, ticket, now_ms) {
            None => TlmnOutput::empty(),
            Some(mut room) => {
                if !refund_room(wallet, ledger, &mut room.escrow, &room.id) {
                    games.tlmn.restore(room);
                    return TlmnOutput::text(
                        "⚠️ Bàn Tiến Lên chờ quá lâu nhưng chưa hoàn được khoản cược đang chờ; bàn vẫn được giữ để đối soát.",
                    );
                }
                TlmnOutput::text(format!(
                    "⌛ Bàn Tiến Lên #{} tự hủy sau thời gian chờ. Khoản cược chờ (nếu có) đã được hoàn.",
                    room.id
                ))
            }
        }
    }
}

/// Handler Tiến Lên toàn cục trong bộ nhớ (adapter dùng).
pub fn tlmn_handler() -> &'static Mutex<TlmnHandler> {
    static HANDLER: std::sync::OnceLock<std::sync::Mutex<TlmnHandler>> =
        std::sync::OnceLock::new();
    HANDLER.get_or_init(|| Mutex::new(TlmnHandler::new()))
}

/// Tin nhắn thường này có giống cú pháp đánh bài Tiến Lên không?
///
/// Port JS `handleIncoming`: mã lá `(10|[3-9]|[jqka2])(ch|dt|b|r|c|t)`,
/// hoặc mở đầu bằng từ tổ hợp (doi/doithong/sam/tuquy/sanh/le) hoặc
/// `chon`/`select`/`vitri`.
pub fn looks_like_tlmn_play(lower: &str) -> bool {
    let text = lower.trim();
    if text.is_empty() {
        return false;
    }
    // Từ tổ hợp / chọn vị trí ở đầu.
    for word in [
        "doi", "doithong", "pair", "double", "sam", "triple", "tuquy", "four", "sanh",
        "straight", "le", "single", "chon", "select", "vitri",
    ] {
        if text == word || text.starts_with(&format!("{word} ")) {
            return true;
        }
    }
    if text.starts_with("tu quy") || text.starts_with("vi tri") || text.starts_with("doi thong")
        || text.starts_with("sam co")
    {
        return true;
    }
    // Mã lá: quét từng token, chấp nhận "3b", "10c", "ach", "2t", "qdt"...
    for token in text.split_whitespace() {
        let token = token.trim_matches(|c: char| !c.is_alphanumeric());
        if token.len() < 2 {
            continue;
        }
        let (rank, suit) = if let Some(rest) = token.strip_prefix("10") {
            ("10", rest)
        } else {
            // Cắt theo biên ký tự UTF-8: token có thể bắt đầu bằng chữ có
            // dấu ("đánh", "đôi") — `&token[..1]` panic vì byte 1 không
            // phải biên ký tự. Lấy độ dài byte của ký tự đầu rồi mới cắt.
            let first_len = token.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            (&token[..first_len], &token[first_len..])
        };
        let rank_ok = matches!(rank, "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "j" | "q" | "k" | "a" | "2");
        let suit_ok = matches!(suit, "ch" | "dt" | "b" | "r" | "c" | "t");
        if rank_ok && suit_ok {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(thread: &str, uid: &str, args: &[&str]) -> TlmnInput {
        TlmnInput {
            thread_id: thread.to_string(),
            uid: uid.to_string(),
            name: format!("Người {uid}"),
            args: args.iter().map(|a| a.to_string()).collect(),
            prefix: "/".to_string(),
            is_admin: false,
            is_group: true,
            game_enabled: true,
            mentions: Vec::new(),
            msg_id: String::new(),
            now_ms: 1_700_000_000_000,
        }
    }

    /// Nạp xu cho test start (giữ 100×cược = 500k/người, ví mặc định
    /// 100k không đủ — đúng JS `reserveRoomWallets`).
    fn fund(wallet: &mut MemTlmnWallet, uids: &[&str]) {
        for uid in uids {
            let mut d = wallet.load(uid);
            d.coins = 10_000_000;
            wallet.save(uid, &d);
        }
    }

    fn admin_input(thread: &str, uid: &str, args: &[&str]) -> TlmnInput {
        let mut i = input(thread, uid, args);
        i.is_admin = true;
        i
    }

    fn start_game(
        games: &mut Games,
        wallet: &mut MemTlmnWallet,
        mut ledger: &mut crate::escrow::TxLedger,
        thread: &str,
    ) {
        let mut h = TlmnHandler::new();
        h.handle_command(games, wallet, &mut ledger, input(thread, "u1", &["go"]));
        h.handle_command(games, wallet, &mut ledger, input(thread, "u2", &["go"]));
        // `start` chỉ bắt đầu đếm ngược 10s (JS `startRoom`) — chia bài
        // khi hết giờ qua `handle_countdown_complete` (câu báo chia bài
        // đúng JS `completeStartCountdown`).
        fund(wallet, &["u1", "u2"]);
        let out = h.handle_command(games, wallet, &mut ledger, input(thread, "u1", &["start"]));
        assert!(
            out.joined_text().contains("bắt đầu sau 10 giây"),
            "{}",
            out.joined_text()
        );
        let deadline = games
            .tlmn
            .get(thread)
            .and_then(|r| r.start_countdown_at_ms)
            .expect("phải đang đếm ngược sau start");
        let out = h.handle_countdown_complete(games, wallet, &mut ledger, thread, deadline);
        assert!(
            out.joined_text().contains("Đã chia bài cho từng người"),
            "{}",
            out.joined_text()
        );
    }

    #[test]
    fn canvas_spec_table_va_hand_dung_shape_renderer() {
        // Bàn đang chờ: handCount null (renderer vẽ "ĐANG CHỜ").
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-spec-tlmn", "u1", &["go"]));
        let room = games.tlmn.get("t-spec-tlmn").unwrap().clone();
        let spec = tlmn_canvas_spec(&room, "table", "u1", false);
        assert_eq!(spec["type"], "tlmn");
        assert_eq!(spec["view"], "table");
        assert_eq!(spec["room"]["bet"], 5000);
        assert_eq!(spec["room"]["waiting"], true);
        assert!(spec["room"]["players"][0]["handCount"].is_null());
        // Ván đã chia: mỗi người 13 lá, hand đủ lá, biến thể admin.
        start_game(&mut games, &mut wallet, &mut ledger, "t-spec-tlmn-2");
        let room = games.tlmn.get("t-spec-tlmn-2").unwrap().clone();
        let spec = tlmn_canvas_spec(&room, "table", "u1", false);
        assert_eq!(spec["room"]["waiting"], false);
        assert_eq!(spec["room"]["players"][0]["handCount"], 13);
        assert_eq!(spec["room"]["players"][1]["handCount"], 13);
        let turn_uid = spec["room"]["turnUid"].as_str().unwrap().to_string();
        let hand = tlmn_canvas_spec(&room, "hand", &turn_uid, false);
        assert_eq!(hand["view"], "hand");
        assert_eq!(hand["hand"].as_array().unwrap().len(), 13);
        assert_eq!(hand["isTurn"], true);
        assert_eq!(hand["isAdmin"], false);
        let royal = tlmn_canvas_spec(&room, "hand", &turn_uid, true);
        assert_eq!(royal["isAdmin"], true);
    }

    #[test]
    fn start_va_timeout_danh_dau_table_va_gui_dm_moi_nguoi() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        start_game(&mut games, &mut wallet, &mut ledger, "t-spec-tlmn-3");
        let mut h = TlmnHandler::new();
        // Lỗi (start lại khi đang chơi) không phải cập nhật bàn.
        let err = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-spec-tlmn-3", "u1", &["start"]));
        assert!(!err.show_table);
        // Hết giờ lượt đầu: nhóm nhận caption bàn + DM bài mới cho MỌI
        // người trong bàn — hồi quy lỗi T6 (timer vứt toàn bộ SendPrivate).
        let turn_uid = games.tlmn.get("t-spec-tlmn-3").unwrap().turn_uid.clone();
        let out = h.handle_turn_timeout(&mut games, &mut wallet, &mut ledger, "t-spec-tlmn-3", &turn_uid);
        assert!(out.show_table, "timeout phải là cập nhật bàn");
        let dms: Vec<&str> = out
            .effects
            .iter()
            .filter_map(|e| match e {
                TlmnEffect::SendPrivate { uid, .. } => Some(uid.as_str()),
                _ => None,
            })
            .collect();
        assert!(dms.contains(&"u1"), "thiếu DM cho u1: {dms:?}");
        assert!(dms.contains(&"u2"), "thiếu DM cho u2: {dms:?}");
    }

    #[test]
    fn parse_amount_k_m_tr() {
        assert_eq!(parse_amount("10k"), Some(10_000));
        assert_eq!(parse_amount("1.5m"), Some(1_500_000));
        assert_eq!(parse_amount("2tr"), Some(2_000_000));
        assert_eq!(parse_amount("50000"), Some(50_000));
        assert_eq!(parse_amount("0"), None);
        assert_eq!(parse_amount("abc"), None);
        assert_eq!(parse_amount("10x"), None);
    }

    #[test]
    fn wallet_tier_va_info() {
        let mut w = MemTlmnWallet::default();
        let data = w.load("u1");
        assert_eq!(data.coins, TLMN_DEFAULT_COINS);
        let text = tlmn_wallet_info_text(&data);
        assert!(text.contains("TÀI SẢN SÒNG BÀI"));
        assert!(text.contains("100K$"), "{text}");
        assert!(text.contains("Tân Binh Giàu Có"), "{text}");
        assert_eq!(tlmn_tier(10_000_000).1, "Đại Gia Hoàng Gia");
        assert_eq!(tlmn_tier(50_000).1, "Tân Binh Sòng Bài");
    }

    #[test]
    fn wallet_ben_qua_restart_nho_file_json() {
        // Ghi ví vào file tạm rồi dựng ví mới từ cùng file (mô phỏng
        // restart bot): số dư + thống kê phải còn nguyên.
        let dir = std::env::temp_dir().join(format!(
            "wallet-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("tlmn_wallet.json");
        let mut w = MemTlmnWallet::with_file(&path);
        let mut data = w.load("u1");
        data.coins = 123_456;
        data.wins = 3;
        assert!(w.save("u1", &data));
        assert!(path.is_file(), "save phải tạo file ví: {}", path.display());
        // Ví mới nạp từ file (restart).
        let mut w2 = MemTlmnWallet::with_file(&path);
        let loaded = w2.load("u1");
        assert_eq!(loaded.coins, 123_456);
        assert_eq!(loaded.wins, 3);
        // Ví mặc định (Default) vẫn chỉ RAM: save không tạo file.
        let mut w3 = MemTlmnWallet::default();
        let mut d3 = w3.load("u9");
        d3.coins = 7;
        assert!(w3.save("u9", &d3));
        assert_eq!(w3.load("u9").coins, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wallet_file_hong_thi_giu_ban_hong_khong_crash() {
        let dir = std::env::temp_dir().join(format!(
            "wallet-bad-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("tlmn_wallet.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{khong phai json").unwrap();
        let mut w = MemTlmnWallet::with_file(&path);
        assert_eq!(w.load("u1").coins, TLMN_DEFAULT_COINS);
        // File hỏng được giữ lại thành *.corrupt.* (không ghi đè mất).
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains("corrupt"));
        assert!(kept, "file ví hỏng phải được giữ lại thành *.corrupt.*");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_go_start_dem_nguoc_roi_moi_chia_bai() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t1", "u1", &["go"]));
        assert!(out.joined_text().contains("BÀN CHƠI TIẾN LÊN"), "{}", out.joined_text());
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t1", "u2", &["go"]));
        assert!(out.joined_text().contains("đã tham gia bàn"), "{}", out.joined_text());
        // `start` chỉ đếm ngược 10s, chưa chia bài (JS `startRoom`).
        fund(&mut wallet, &["u1", "u2"]);
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t1", "u1", &["start"]));
        let text = out.joined_text();
        assert!(text.contains("bắt đầu sau 10 giây"), "{text}");
        assert!(text.contains("Trận đấu bắt đầu sau"), "{text}");
        assert!(text.contains("Không thể vào/rời bàn trong lúc đếm ngược"), "{text}");
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, TlmnEffect::ScheduleCountdown { .. })));
        let room = games.tlmn.get("t1").unwrap();
        assert_eq!(room.hand_count("u1"), 0);
        assert_eq!(room.hand_count("u2"), 0);
        assert!(room.start_countdown_at_ms.is_some());
        // Hết 10s mới chia bài (JS `completeStartCountdown`).
        let deadline = room.start_countdown_at_ms.unwrap();
        let out = h.handle_countdown_complete(&mut games, &mut wallet, &mut ledger, "t1", deadline);
        let room = games.tlmn.get("t1").unwrap();
        // Engine có thể kết thúc ngay ở nhịp chia nếu một người được
        // "tới trắng" (ví dụ 6 đôi/tứ quý 2). Không phụ thuộc caption
        // ngẫu nhiên: invariant là đã chia đủ bài và timer đã được xóa.
        assert_eq!(room.hand_count("u1"), 13);
        assert_eq!(room.hand_count("u2"), 13);
        assert!(room.start_countdown_at_ms.is_none());
        if room.status == crate::tlmn::RoomStatus::Playing {
            assert!(out
                .effects
                .iter()
                .any(|e| matches!(e, TlmnEffect::SendPrivate { .. })));
            // Lượt đầu: người giữ 3♠ đi trước (hoặc người ngẫu nhiên nếu
            // 3♠ không được chia — engine tự chọn). Đánh lá đầu tay:
            // hợp lệ thì qua, không thì engine bắt lỗi 3♠.
            let turn_uid = room.turn_uid.clone();
            let hand = room.hands.get(&turn_uid).unwrap().clone();
            assert_eq!(hand.len(), 13);
            let first_code = hand[0].code();
            // Nước đi là tin nhắn thường → qua handle_incoming.
            let inc = TlmnIncoming {
                thread_id: "t1".to_string(),
                uid: turn_uid.clone(),
                name: format!("Người {turn_uid}"),
                text: first_code.clone(),
                is_admin: false,
                is_group: true,
                game_enabled: true,
                now_ms: 1_700_000_000_000,
            };
            assert!(h.is_tlmn_message(&games, "t1", &turn_uid, &first_code, true));
            let out = h.handle_incoming(&mut games, &mut wallet, &mut ledger, inc);
            let text = out.joined_text();
            assert!(
                text.contains("vừa đánh") || text.contains("phải đánh 3♠"),
                "{text}"
            );
        } else {
            // Có thể tới trắng ngay khi chia (6 đôi/tứ quý 2). Không
            // còn lượt đánh nào để kiểm tra ở trạng thái Finished.
            assert_eq!(room.status, crate::tlmn::RoomStatus::Finished);
            assert!(out.joined_text().contains("TỚI TRẮNG"), "{}", out.joined_text());
        }
    }

    #[test]
    fn dem_nguoc_chan_vao_roi_va_start_lai() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["go"]));
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u2", &["go"]));
        fund(&mut wallet, &["u1", "u2"]);
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["start"]));
        // Vào giữa chừng (go/join) bị chặn như JS `STARTING`.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u3", &["go"]));
        assert!(
            out.joined_text().contains("đang đếm ngược, không thể vào giữa chừng"),
            "{}",
            out.joined_text()
        );
        let code = games.tlmn.get("t-cd").unwrap().id.clone();
        let out = h.handle_command(
            &mut games,
            &mut wallet, &mut ledger,
            input("t-cd", "u3", &["join", &code]),
        );
        assert!(
            out.joined_text().contains("đang đếm ngược, không thể tham gia giữa chừng"),
            "{}",
            out.joined_text()
        );
        // Bấm start lại khi đang đếm ngược.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["start"]));
        assert!(
            out.joined_text().contains("đang đếm ngược. Vui lòng đợi đồng hồ về 0"),
            "{}",
            out.joined_text()
        );
        // Rời bàn lúc đếm ngược bị chặn; chỉ chủ phòng `stop` được.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u2", &["leave"]));
        assert!(
            out.joined_text().contains("Không thể rời bàn lúc này"),
            "{}",
            out.joined_text()
        );
        // Hành động khác (cuoc) cũng bị chặn bằng câu chung JS.
        let out =
            h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["cuoc", "5k"]));
        assert!(
            out.joined_text().contains("Chỉ chủ phòng có thể dùng !tlmn stop để hủy"),
            "{}",
            out.joined_text()
        );
        // Vé đếm ngược sai thì không chia bài (timer cũ tự vô hiệu).
        let out = h.handle_countdown_complete(&mut games, &mut wallet, &mut ledger, "t-cd", 1);
        assert!(out.joined_text().is_empty());
        assert_eq!(games.tlmn.get("t-cd").unwrap().hand_count("u1"), 0);
    }

    #[test]
    fn lobby_60_giay_het_han_huy_ban() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        // Mở bàn là có vé lobby 60 giây (JS `scheduleLobbyCleanup`).
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb", "u1", &["go"]));
        let ticket = out
            .effects
            .iter()
            .find_map(|e| match e {
                TlmnEffect::ScheduleLobby(t) => Some(*t),
                _ => None,
            })
            .expect("mở bàn phải hẹn hủy sảnh chờ");
        let room = games.tlmn.get("t-lb").unwrap();
        let wait = ticket.deadline_ms - room.created_at_ms;
        assert!(
            (crate::tlmn::LOBBY_TIMEOUT_MS..=crate::tlmn::LOBBY_TIMEOUT_MS + 5_000)
                .contains(&wait),
            "hạn sảnh chờ TLMN phải đúng ~60 giây, nhận {wait}ms"
        );
        // Chưa hết hạn thì không hủy (gọi sớm với now < deadline).
        let out =
            h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb", ticket, ticket.deadline_ms - 1);
        assert!(out.joined_text().is_empty());
        assert!(games.tlmn.get("t-lb").is_some());
        // Hết hạn → hủy bàn + báo đúng câu JS.
        let out = h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb", ticket, ticket.deadline_ms);
        let text = out.joined_text();
        assert!(text.contains("tự hủy sau thời gian chờ"), "{text}");
        assert!(text.contains("Khoản cược chờ (nếu có) đã được hoàn"), "{text}");
        assert!(games.tlmn.get("t-lb").is_none());
        // Vé cũ gọi lại cũng im (bàn đã mất).
        let out = h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb", ticket, ticket.deadline_ms);
        assert!(out.joined_text().is_empty());
    }

    #[test]
    fn lobby_khong_huy_ban_dang_dem_nguoc_va_ai_dem_nguoc() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb2", "u1", &["go"]));
        let ticket = out
            .effects
            .iter()
            .find_map(|e| match e {
                TlmnEffect::ScheduleLobby(t) => Some(*t),
                _ => None,
            })
            .expect("phải có vé lobby");
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb2", "u2", &["go"]));
        fund(&mut wallet, &["u1", "u2"]);
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb2", "u1", &["start"]));
        // Bắt đầu đếm ngược thì vé lobby cũ vô hiệu (ván sắp chia bài).
        let out =
            h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb2", ticket, ticket.deadline_ms);
        assert!(out.joined_text().is_empty());
        assert!(games.tlmn.get("t-lb2").is_some());
        // Bàn luyện tập AI cũng đếm ngược 10s như JS `createAiPractice`
        // gọi `startRoom` (không chia bài ngay).
        let out = h.handle_command(
            &mut games,
            &mut wallet, &mut ledger,
            admin_input("t-ai", "a1", &["ai"]),
        );
        let text = out.joined_text();
        assert!(text.contains("bắt đầu sau 10 giây"), "{text}");
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, TlmnEffect::ScheduleCountdown { .. })));
        let room = games.tlmn.get("t-ai").unwrap();
        assert_eq!(room.hand_count("a1"), 0);
        let deadline = room.start_countdown_at_ms.unwrap();
        let _out =
            h.handle_countdown_complete(&mut games, &mut wallet, &mut ledger, "t-ai", deadline);
        let room = games.tlmn.get("t-ai").unwrap();
        // Sau chia bài, một bộ ngẫu nhiên có thể kết thúc ngay do "tới trắng";
        // invariant ổn định là bài đã được chia đủ 13 lá và countdown đã xóa.
        assert_eq!(room.hand_count("a1"), 13);
        assert!(room.start_countdown_at_ms.is_none());
    }

    #[test]
    fn command_info_bxh_pay_nap() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        // info = ví, không phải trạng thái bàn.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["info"]));
        assert!(out.joined_text().contains("TÀI SẢN SÒNG BÀI"), "{}", out.joined_text());
        // bxh rỗng.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["bxh"]));
        assert!(out.joined_text().contains("Chưa có dữ liệu xếp hạng"));
        // pay: thiếu mention/amount.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["pay"]));
        assert!(out.joined_text().contains("Dùng:!tlmn pay @user 10k"));
        // pay 10k cho u2.
        let mut i = input("t2", "u1", &["pay", "10k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Đã chuyển 10K$"), "{}", out.joined_text());
        assert_eq!(wallet.load("u1").coins, 90_000);
        assert_eq!(wallet.load("u2").coins, 110_000);
        // nap cần admin.
        let mut i = input("t2", "u1", &["nap", "5k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Chỉ Spadmin/Admin bot"));
        let mut i = admin_input("t2", "a1", &["nap", "5k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Đã nạp 5K$"), "{}", out.joined_text());
        assert_eq!(wallet.load("u2").coins, 115_000);
        // bxh có dữ liệu: u2 giàu nhất.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["bxh"]));
        let text = out.joined_text();
        assert!(text.contains("BXH ĐẠI GIA TIẾN LÊN"), "{text}");
        assert!(text.contains("Người u2"), "{text}");
    }

    #[test]
    fn command_ai_chi_admin_va_on_off() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t3", "u1", &["ai"]));
        assert!(out.joined_text().contains("chỉ dành cho Admin bot"), "{}", out.joined_text());
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, admin_input("t3", "a1", &["ai"]));
        let text = out.joined_text();
        assert!(text.contains("Luyện tập với 3 AI") || text.contains("Đã chia 13 lá"), "{text}");
        // on/off cần admin — kiểm tra trên thread chưa đếm ngược (thread
        // t3 đang đếm ngược sau `ai` nên `off` bị chặn bằng câu đếm ngược
        // của JS trước khi tới nhánh kiểm tra quyền).
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t3-off", "u1", &["off"]));
        assert!(out.joined_text().contains("Chỉ Spadmin/Admin bot"));
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, admin_input("t3-off", "a1", &["off"]));
        assert!(out.joined_text().contains("Đã tắt Tiến Lên"));
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, TlmnEffect::SetGameEnabled(false))));
    }

    #[test]
    fn looks_like_play_nhan_dang_cu_phap() {
        assert!(looks_like_tlmn_play("3b"));
        assert!(looks_like_tlmn_play("10c"));
        assert!(looks_like_tlmn_play("doi 7"));
        assert!(looks_like_tlmn_play("chon 1,2"));
        assert!(looks_like_tlmn_play("sanh 345"));
        assert!(!looks_like_tlmn_play("xin chào mọi người"));
        assert!(!looks_like_tlmn_play("bo"));
    }

    #[test]
    fn looks_like_play_khong_panic_tieng_viet_co_dau() {
        // Hồi quy panic UTF-8: token bắt đầu bằng chữ có dấu ("đánh",
        // "đôi") từng cắt `&token[..1]` ngay giữa ký tự 2 byte.
        assert!(!looks_like_tlmn_play("đánh"));
        assert!(!looks_like_tlmn_play("đôi"));
        assert!(!looks_like_tlmn_play("🎴"));
        assert!(looks_like_tlmn_play("đánh 3b"));
        assert!(looks_like_tlmn_play("🎴 3b"));
    }

    #[test]
    fn format_money_khop_js() {
        assert_eq!(format_money(1_000_000), "1M$");
        assert_eq!(format_money(5_000), "5K$");
        assert_eq!(format_money(1_500), "1.500$");
        assert_eq!(format_money(500), "500$");
    }

    // ── Đợt 3 (B7): pay/nap idempotent + hoàn cược khi hủy ──

    #[test]
    fn pay_2_lan_cung_msg_id_chi_tru_1_lan() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        let mut i = input("t-pay2", "u1", &["pay", "10k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        i.msg_id = "msg-1".to_string();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Đã chuyển 10K$"), "{}", out.joined_text());
        assert_eq!(wallet.load("u1").coins, 90_000);
        assert_eq!(wallet.load("u2").coins, 110_000);
        // Gửi lại đúng lệnh (cùng msg_id) → báo thành công nhưng không trừ nữa.
        let mut i = input("t-pay2", "u1", &["pay", "10k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        i.msg_id = "msg-1".to_string();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Đã chuyển 10K$"), "{}", out.joined_text());
        assert_eq!(wallet.load("u1").coins, 90_000);
        assert_eq!(wallet.load("u2").coins, 110_000);
    }

    #[test]
    fn nap_2_lan_cung_msg_id_chi_cong_1_lan() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = TlmnHandler::new();
        let mut i = admin_input("t-nap2", "a1", &["nap", "5k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        i.msg_id = "msg-9".to_string();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Đã nạp 5K$"), "{}", out.joined_text());
        assert_eq!(wallet.load("u2").coins, 105_000);
        let mut i = admin_input("t-nap2", "a1", &["nap", "5k"]);
        i.mentions = vec![("u2".to_string(), "Người u2".to_string())];
        i.msg_id = "msg-9".to_string();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, i);
        assert!(out.joined_text().contains("Đã nạp 5K$"), "{}", out.joined_text());
        assert_eq!(wallet.load("u2").coins, 105_000);
    }

    #[test]
    fn stop_khi_dang_dem_nguoc_hoan_du_tien_giu() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        start_game(&mut games, &mut wallet, &mut ledger, "t-esc2");
        // start đã giữ 100×5000=500k/người (ví đã nạp 10M trong start_game).
        assert_eq!(wallet.load("u1").coins, 9_500_000);
        assert_eq!(wallet.load("u2").coins, 9_500_000);
        let mut h = TlmnHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-esc2", "u1", &["stop"]));
        assert!(out.joined_text().contains("Đã hủy bàn"), "{}", out.joined_text());
        assert_eq!(wallet.load("u1").coins, 10_000_000);
        assert_eq!(wallet.load("u2").coins, 10_000_000);
        assert!(games.tlmn.get("t-esc2").is_none());
    }
}
