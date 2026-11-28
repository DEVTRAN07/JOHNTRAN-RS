//! Lớp lệnh `/sam` (Sâm Lốc) — port từ `plugins/commands/sam.js` (v1.0.0).
//!
//! Chủ sở hữu duy nhất của lớp lệnh Sâm Lốc trong games. `crates/commands/src/fun.rs`
//! chỉ còn adapter mỏng gọi sang đây (giữ nguyên signature `sam(ctx)`).
//!
//! Luật chơi và state machine nằm trong `crate::sam` (`lib.rs`) — file này chỉ là
//! lớp lệnh: parse subcommand, gọi engine, xếp câu trả lời y hệt JS, trả về hiệu
//! ứng cho router/adapter (gửi bài riêng, hẹn giờ lượt, xóa bàn, cộng/trừ xu).
//!
//! Giới hạn honest (ghi như caro — không giấu):
//! - Đếm ngược 10s khi bấm start (JS `START_COUNTDOWN_MS`): `start`
//!   chỉ đặt `start_countdown_at_ms`, hết 10s timer nền mới gọi
//!   `handle_countdown_complete` để chia bài. Trong lúc đếm ngược
//!   không vào/rời được bàn (trừ `stop` của chủ bàn). Tick reaction
//!   đồng hồ 🕙…⏰ của JS chưa port được: Rust chưa có API gửi
//!   reaction (chỉ có phát hiện reaction ở anti); đồng hồ đếm ngược
//!   hiện trong caption card bàn ("TRẬN ĐẤU BẮT ĐẦU SAU: X GIÂY").
//! - Sảnh chờ tự hủy sau 5 phút (JS `LOBBY_TIMEOUT_MS`): mở bàn là
//!   hẹn vé `ScheduleLobby`; hết hạn mà vẫn đang chờ thì hủy bàn +
//!   báo "⌛ Bàn Sâm #… tự hủy do chờ quá lâu…".
//! - Ký quỹ ví thật (`escrow::reserve_room`/`refund_room`/`settle_room`,
//!   port JS `reserveRoomWallets`/`refundRoomWallets`/`settleSamWallets`):
//!   `start` giữ 250×cược/người trước khi đếm ngược; thắng/thua quyết toán
//!   từ tiền giữ (idempotent qua `TxLedger`); hủy bàn hoàn tiền giữ.
//!   Ví là `TlmnWallet` chung với Tiến Lên như JS — adapter dùng
//!   `MemTlmnWallet` (bền qua restart nhờ file JSON); router cài trait lên
//!   Users store thật thì xu mới vào Supabase.
//! - Persist/restore bàn: snapshot bền qua `room_persist` + `ThreadData.sam_room`
//!   (adapter `fun.rs` lưu/khôi phục sau restart, port JS `persistRoom`/`onLoad`).
//! - Hướng dẫn luật (`gameGuide`) chỉ có dạng text ở đây (`game_guide_text`);
//!   JS gửi riêng 1 lần khi người chơi nhận bài lần đầu — adapter/router tự
//!   quyết định khi nào gửi (chưa có state "đã gửi guide" trong games).
//! - Canvas bàn/bài: renderer `render_sam` đã có sẵn trong
//!   `crates/canvas` (cả 2 view `table` + `hand`); builder spec
//!   `sam_canvas_spec` + nối render ở adapter `fun.rs` (xem dưới).
//!   Bài riêng gửi kèm card ảnh, text `sam::hand_text` làm caption.
//! - Chưa có cờ bật/tắt Sâm theo nhóm trong `ThreadData` (JS cũng không có
//!   on/off cho Sâm — chỉ Nối Từ/Tiến Lên có).

use std::sync::Mutex;

use crate::cards::format_cards;
use crate::escrow::{
    refund_room, reserve_room, settle_room, EscrowPlayer, ReserveOutcome, SettleError,
    SettleRow, TxLedger,
};
use crate::format_vi;
use crate::sam::{
    white_hand_label, SamLobbyTicket, SamRoom, SamStatus,
};
use crate::tlmn_cmd::TlmnWallet;
use crate::{clean_name, Games};

/// Tên lệnh JS.
pub const SAM_NAME: &str = "sam";
/// Alias JS.
pub const SAM_ALIASES: &[&str] = &["saml", "samloc"];
/// Role JS (0 = mọi người).
pub const SAM_ROLE: u8 = 0;
/// Cooldown JS (giây).
pub const SAM_COOLDOWN_SECS: u64 = 0;
/// Mô tả JS.
pub const SAM_DESCRIPTION: &str = "Sâm Lốc 2–4 người, 10 lá mỗi người, báo Sâm và lủng Sâm";
/// Nhóm JS.
pub const SAM_CATEGORY: &str = "Game";
/// Cách dùng JS.
pub const SAM_USAGE: &str = "sam [go|join <mã>|start|baosam|pass|leave|stop|info|help]";

/// Thời gian mỗi lượt (ms) — khớp `TURN_TIMEOUT_MS` của engine/JS.
pub const SAM_TURN_MS: u64 = 60_000;
/// Mức cược tối thiểu/tối đa (xu) — khớp JS `runCommand` nhánh cuoc.
pub const SAM_MIN_BET: i64 = 100;
pub const SAM_MAX_BET: i64 = 1_000_000;

/// Text help — y hệt JS `help(prefix)`.
pub fn sam_help(prefix: &str) -> String {
    [
        "🃏 LỆNH SÂM LỐC".to_string(),
        format!("{prefix}sam go — mở bàn • join <mã> — vào bàn"),
        format!("{prefix}sam cuoc <số> — đặt cược • start — bắt đầu"),
        format!("{prefix}sam baosam — báo Sâm • pass/bo — bỏ lượt"),
        format!("{prefix}sam info • leave • stop"),
        "Trong lượt: chon 1,2 • 3b • doi 7 • sam 9 • tuquy 5 • sanh 345".to_string(),
        "Hướng dẫn luật chi tiết được Bot gửi riêng một lần khi bạn nhận bài lần đầu."
            .to_string(),
    ]
    .join("\n")
}

/// Hướng dẫn luật chi tiết — y hệt JS `gameGuide(prefix)`.
///
/// JS gửi riêng 1 lần khi người chơi nhận bài lần đầu. Handler không tự gửi
/// (chưa có state "đã gửi guide"); adapter/router gọi hàm này khi cần.
pub fn sam_game_guide(prefix: &str) -> String {
    [
        "📘 HƯỚNG DẪN SÂM LỐC".to_string(),
        String::new(),
        "• Bộ bài 52 lá, 2–4 người, mỗi người 10 lá.".to_string(),
        "• Thứ tự số: 2 > A > K > Q > J > 10 > ... > 3. Sâm chỉ so số, không so chất.".to_string(),
        String::new(),
        "🧩 BỘ BÀI".to_string(),
        "Lẻ, đôi, sám cô, sảnh từ 3 lá liên tiếp và tứ quý. Không có sảnh K-A-2, A-2-3 hoặc 2-3-4.".to_string(),
        String::new(),
        "🔥 BÁO SÂM".to_string(),
        "Trước nước đánh đầu tiên, người chơi có thể hô baosam; người báo được đánh đầu. Nếu đánh hết bài mà không bị chặn, người báo ăn 20 cược từ mỗi nhà (không tính heo/hàng).".to_string(),
        String::new(),
        "💥 LỦNG SÂM / ĐỀN SÂM".to_string(),
        "Nếu người báo Sâm bị chặn dù chỉ một lần, báo Sâm thất bại; người báo đền 20 cược × (số người chơi − 1) cho người chặn.".to_string(),
        String::new(),
        "🎮 CÁCH ĐÁNH".to_string(),
        "Đánh ngược chiều kim đồng hồ; người sau phải cùng loại và lớn hơn. Tứ quý chặt được 2 và tứ quý nhỏ hơn. Bỏ lượt là nghỉ hết vòng, không được chen lại dù người khác vừa chặn; người đánh cuối mở vòng mới.".to_string(),
        "Người đầu tiên hết bài thắng duy nhất; tất cả nhà còn lại thua ngay. Không được đánh 2 làm lá cuối.".to_string(),
        String::new(),
        "🚨 BÁO 1 LÁ".to_string(),
        "Khi có người chỉ còn 1 lá, các đối thủ phải đánh lá có số lớn nhất trên tay. Sâm không phân biệt chất khi xác định lá lớn nhất. Đánh số nhỏ hơn để người báo 1 về nhất bị phạt theo tổng số lá còn lại × cược.".to_string(),
        String::new(),
        "✨ TỚI TRẮNG".to_string(),
        "Ưu tiên: sảnh rồng 10 lá > tứ quý 2 > 10 lá cùng màu > 3 sám cô > 5 đôi. Tới trắng ăn 20 cược từ mỗi nhà.".to_string(),
        String::new(),
        "💰 TÍNH TIỀN".to_string(),
        "Rác còn: 1 cược/lá • thối 2: 15 cược/lá • thối tứ quý: 15 cược/bộ.".to_string(),
        "Cóng: 15 cược cộng tiền thối heo/hàng. Chặt 2 hoặc tứ quý: 15 cược; chặt chồng: 15 cược cho mỗi lần.".to_string(),
        "Xu ảo dùng chung ví với Tiến Lên. Bot giữ cược trước ván và đối soát theo sổ giao dịch sau ván.".to_string(),
        String::new(),
        "🕹️ LỆNH".to_string(),
        format!("{prefix}sam go — mở bàn • join <mã> — vào bàn • cuoc <số> — cược"),
        format!("{prefix}sam start — bắt đầu • baosam — báo Sâm • pass/bo — bỏ lượt"),
        format!("{prefix}sam info • leave • stop"),
        "Trong lượt: chon 1,2 • 3b • doi 7 • sam 9 • tuquy 5 • sanh 345".to_string(),
        String::new(),
        "📩 Hướng dẫn này được gửi riêng một lần. Hãy cho phép nhận tin nhắn từ người lạ của Bot để nhận bài.".to_string(),
    ]
    .join("\n")
}

/// Text kết quả + quyết toán — port `sam_settlement_text` của fun.rs.
///
/// `rows` là kết quả quyết toán từ ký quỹ (JS `finishGame` in số dư sau
/// ván mỗi người); `None` = chưa quyết toán (chỉ in net như trước).
pub fn sam_settlement_text(room: &SamRoom, rows: Option<&[SettleRow]>) -> String {
    let Some(settlement) = &room.settlement else {
        return String::new();
    };
    let mut lines = vec![
        format!("🏁 KẾT QUẢ SÂM LỐC #{}", room.id),
        String::new(),
        format!("💰 MỨC CƯỢC: {} xu", format_vi(room.stake)),
    ];
    for row in &room.results {
        lines.push(if row.2 == 1 {
            format!("👑 THẮNG • {} — còn {} lá", row.1, row.3)
        } else {
            format!("❌ THUA • {} — còn {} lá", row.1, row.3)
        });
    }
    lines.push(String::new());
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
                let name = room.player_name(uid);
                lines.push(format!(
                    "{} {} xu • {name}",
                    if *net >= 0 { "🟢 +" } else { "🔴 -" },
                    format_vi(net.abs())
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
    lines.push("👉 Gõ !sam go để mở bàn Sâm mới.".to_string());
    lines.join("\n")
}

/// Parse mức cược Sâm — port JS `runCommand` nhánh cuoc.
///
/// Chấp nhận `500`, `1.5k`, `2m`; k = 1.000, m = 1.000.000; làm tròn xuống.
/// Trả `None` khi sai định dạng hoặc ngoài 100..=1.000.000.
pub fn parse_sam_bet(raw: &str) -> Option<i64> {
    let s: String = raw
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '$' | ',' | ' '))
        .collect();
    let (num_part, mult) = if let Some(stripped) = s.strip_suffix('k') {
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
    if (SAM_MIN_BET..=SAM_MAX_BET).contains(&amount) {
        Some(amount)
    } else {
        None
    }
}

/// Đầu vào của lệnh `/sam` (đã qua prefix + alias).
pub struct SamInput {
    pub thread_id: String,
    pub uid: String,
    pub name: String,
    /// Các token sau tên lệnh, giữ nguyên thứ tự (không lowercase).
    pub args: Vec<String>,
    pub prefix: String,
    /// Lệnh chỉ chạy trong nhóm (JS `createOrJoin` group-only).
    pub is_group: bool,
    pub now_ms: u64,
}

/// Tin nhắn thường (không phải lệnh) có thể là nước đi Sâm.
pub struct SamIncoming {
    pub thread_id: String,
    pub uid: String,
    pub name: String,
    /// Nội dung tin nhắn gốc (giữ nguyên, không lowercase).
    pub text: String,
    pub is_group: bool,
    pub now_ms: u64,
}

/// Một câu trả lời của lớp lệnh Sâm.
#[derive(Debug, Clone)]
pub enum SamReply {
    /// Text gửi vào nhóm.
    Text(String),
}

impl SamReply {
    pub fn text(s: impl Into<String>) -> Self {
        SamReply::Text(s.into())
    }
}

/// Hiệu ứng router/adapter phải thực thi sau khi handler trả về.
#[derive(Debug, Clone)]
pub enum SamEffect {
    /// Gửi bài riêng (DM) cho 1 người chơi (bài sau khi chia / đổi lượt).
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
    /// Hẹn hủy sảnh chờ 5 phút: tới hạn gọi `handle_lobby_timeout`
    /// (JS `scheduleLobbyCleanup` khi mở bàn).
    ScheduleLobby(SamLobbyTicket),
}

/// Kết quả của 1 lần xử lý (lệnh hoặc tin nhắn thường).
#[derive(Debug, Default)]
pub struct SamOutput {
    pub replies: Vec<SamReply>,
    pub effects: Vec<SamEffect>,
    /// `true` khi output này là cập nhật bàn (caption bàn + kết quả):
    /// adapter render card bàn Canvas kèm caption thay vì chỉ gửi text
    /// (JS `sendGroupRoom` gửi card `"sam"` view `"table"` mọi cập nhật).
    pub show_table: bool,
}

impl SamOutput {
    pub fn text(s: impl Into<String>) -> Self {
        SamOutput {
            replies: vec![SamReply::text(s)],
            effects: Vec::new(),
            show_table: false,
        }
    }
    /// Như `text` nhưng đánh dấu đây là cập nhật bàn → adapter render
    /// card bàn Canvas (xem `show_table`).
    pub fn table(s: impl Into<String>) -> Self {
        SamOutput {
            replies: vec![SamReply::text(s)],
            effects: Vec::new(),
            show_table: true,
        }
    }
    pub fn empty() -> Self {
        SamOutput::default()
    }
    pub fn with_effect(mut self, effect: SamEffect) -> Self {
        self.effects.push(effect);
        self
    }
    /// Ghép các reply text thành 1 chuỗi (adapter fun.rs gửi 1 tin).
    pub fn joined_text(&self) -> String {
        let mut parts = Vec::new();
        for r in &self.replies {
            let SamReply::Text(t) = r;
            parts.push(t.clone());
        }
        parts.join("\n")
    }
}

// ── Spec Canvas (cho canvas, port input của `core/canvas/sam.js`) ────────

/// Một lá bài thành JSON cho renderer (`{suit: "b"|"ch"|"r"|"c", rank}`),
/// đúng shape test `sam_hand_renders_750x542` trong `render.rs` dùng.
fn card_json(card: &crate::cards::Card) -> serde_json::Value {
    serde_json::json!({ "suit": card.suit.code(), "rank": card.rank })
}

/// Bàn Sâm thành JSON cho view `"table"` (JS `sendGroupRoom` đưa cả `room`).
/// - `"bet"` lấy từ `room.stake` (mức cược thật; field `bet` của `SamRoom`
///   là giá trị cũ 1000 không ai đổi, xem `set_bet`).
/// - `handCount: null` khi bàn đang chờ (chưa chia bài) để renderer vẽ
///   "ĐANG CHỜ" thay vì "0 LÁ" (JS `handCount == null`).
/// - `samStatus` chỉ đưa khi đang báo Sâm (`called`/`success`/`failed`).
fn sam_room_json(room: &SamRoom) -> serde_json::Value {
    let waiting = room.status == crate::sam::RoomStatus::Waiting;
    let players: Vec<serde_json::Value> = room
        .players
        .iter()
        .map(|p| {
            serde_json::json!({
                "uid": p.uid,
                "name": p.name,
                "handCount": if waiting {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(room.hand_count(&p.uid))
                },
                "place": p.place,
            })
        })
        .collect();
    let mut r = serde_json::json!({
        "id": room.id,
        "bet": room.stake,
        "players": players,
        "turnUid": room.turn_uid,
        "waiting": waiting,
        "playedCount": room.played_count,
        "previousWinnerUid": room.previous_winner_uid,
        "lastPlay": match &room.last_play {
            Some(combo) => serde_json::json!({
                "name": room.player_name(&room.last_play_uid),
                "cards": combo.cards.iter().map(card_json).collect::<Vec<_>>(),
            }),
            None => serde_json::Value::Null,
        },
    });
    if room.sam_status != SamStatus::None {
        r["samStatus"] = serde_json::Value::String(
            match room.sam_status {
                SamStatus::Called => "called",
                SamStatus::Success => "success",
                SamStatus::Failed => "failed",
                SamStatus::None => unreachable!(),
            }
            .to_string(),
        );
    }
    r
}

/// Spec JSON cho renderer Canvas `"sam"` (`render_sam`, render.rs:4321).
/// - `view = "table"`: card bàn trong nhóm (JS `sendGroupRoom`).
/// - `view = "hand"`: card bài riêng DM cho `uid` (JS `sendPrivateHand`;
///   Sâm JS không có biến thể admin nên `isAdmin` luôn `false`).
/// Renderer đã có sẵn từ trước; trước đợt này không có builder nên
/// adapter chỉ gửi text (lỗi S1 trong AUDIT-GAME-REPORT.md).
pub fn sam_canvas_spec(room: &SamRoom, view: &str, uid: &str) -> serde_json::Value {
    if view == "hand" {
        let hand = room.hands.get(uid).cloned().unwrap_or_default();
        let name = room
            .players
            .iter()
            .find(|p| p.uid == uid)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| room.player_name(uid));
        return serde_json::json!({
            "type": "sam",
            "view": "hand",
            "room": { "id": room.id, "bet": room.stake },
            "player": { "uid": uid, "name": name },
            "hand": hand.iter().map(card_json).collect::<Vec<_>>(),
            "isTurn": uid == room.turn_uid,
            "isAdmin": false,
        });
    }
    serde_json::json!({
        "type": "sam",
        "view": "table",
        "room": sam_room_json(room),
    })
}

/// Handler lớp lệnh Sâm (không giữ state — mọi ván nằm trong `Games`).
#[derive(Debug, Default)]
pub struct SamHandler;

impl SamHandler {
    pub fn new() -> Self {
        SamHandler
    }

    /// Hiệu ứng gửi bài riêng cho mọi người trong bàn (sau khi chia / đổi lượt).
    fn deal_hands(&self, room: &SamRoom) -> Vec<SamEffect> {
        room.players
            .iter()
            .map(|p| SamEffect::SendPrivate {
                uid: p.uid.clone(),
                text: crate::sam::hand_text(room, &p.uid, p.uid == room.turn_uid),
            })
            .collect()
    }

    /// Output kết thúc ván: caption + dòng kết quả + quyết toán + xóa bàn
    /// + cộng/trừ xu vào ví chung. `notice` là dòng phụ trong caption
    /// (ví dụ lủng Sâm), rỗng nếu không có.
    fn finish_output(
        &self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        room: &SamRoom,
        notice: &str,
    ) -> SamOutput {
        let mut out = SamOutput::empty();
        out.show_table = true;
        let mut lines = vec![crate::sam::room_caption(room, notice)];
        if !room.winner_uid.is_empty() {
            let winner = room.player_name(&room.winner_uid);
            let outcome = if let Some((_, kind)) = &room.white_hand {
                format!(
                    "✨ ĂN TRẮNG: {winner} — {}.",
                    white_hand_label(kind)
                )
            } else if room.sam_status == SamStatus::Success {
                format!("🔥 BÁO SÂM THÀNH CÔNG: {winner} đã về nhất.")
            } else if room.sam_status == SamStatus::Failed {
                format!(
                    "💥 LỦNG SÂM: người báo Sâm bị {} chặn. Ván kết thúc.",
                    room.player_name(&room.sam_blocked_by_uid)
                )
            } else {
                format!("🏆 {winner} đã đánh hết 10 lá và về nhất.")
            };
            lines.push(outcome);
        }
        // Quyết toán từ ký quỹ (idempotent, port JS `finishGame` /
        // `settleSamWallets`): thắng/thua tính từ tiền đã giữ, không
        // trừ lặp. Chưa có settlement thì không chạm ví.
        let settle_rows: Option<Vec<SettleRow>> = match &room.settlement {
            None => None,
            Some(_) => {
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
                    "sam-settle",
                    None,
                ) {
                    Ok(rows) => {
                        games.sam.set_escrow(&room.thread_id, escrow);
                        Some(rows)
                    }
                    // Đã quyết toán rồi (gọi lại sau restore): vẫn dọn bàn,
                    // không trừ lặp — số dư không còn nên in net như cũ.
                    Err(SettleError::AlreadySettled) => None,
                    Err(_) => {
                        // Giữ bàn để đối soát (đúng JS `finishGame`):
                        // không RemoveRoom, không tự trừ lặp.
                        return SamOutput::text(
                            "⚠️ Chưa thể chốt xu Sâm an toàn. Bot giữ nguyên dữ liệu bàn để tự đối soát, không tự trừ lặp.",
                        );
                    }
                }
            }
        };
        lines.push(sam_settlement_text(room, settle_rows.as_deref()));
        out.replies.push(SamReply::text(lines.join("\n")));
        out.effects.push(SamEffect::RemoveRoom);
        out.effects.push(SamEffect::CancelTurn);
        out
    }

    /// Caption bàn + hẹn giờ lượt (dùng sau khi chia bài / đánh / bỏ lượt).
    fn caption_with_turn(&self, room: &SamRoom, notice: &str) -> SamOutput {
        let mut out = SamOutput::table(crate::sam::room_caption(room, notice));
        if room.status == crate::sam::RoomStatus::Playing {
            if let Some(deadline) = room.turn_deadline_ms {
                out.effects.push(SamEffect::ScheduleTurn {
                    deadline_ms: deadline,
                    uid: room.turn_uid.clone(),
                });
            }
        }
        out
    }

    /// Tên game đang xung đột với Sâm trong nhóm (để in đúng text JS).
    fn conflict_name(games: &Games, thread_id: &str) -> Option<&'static str> {
        if games.tlmn.is_busy(thread_id) {
            Some("Tiến Lên")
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

    /// Tin nhắn thường này có phải input của ván Sâm không?
    ///
    /// Khớp JS `handleIncomingImpl`: bàn phải tồn tại; "start" khi đang chờ,
    /// "leave"/"roi ban", "stop"/"huy ban" luôn nhận; khi đang chơi thì chỉ
    /// nhận baosam/pass/cú pháp bài từ người trong bàn.
    pub fn is_sam_message(&self, games: &Games, thread_id: &str, uid: &str, text: &str) -> bool {
        let Some(room) = games.sam.get(thread_id) else {
            return false;
        };
        let lower = text.trim().to_lowercase();
        if lower.is_empty() {
            return false;
        }
        if room.status == crate::sam::RoomStatus::Waiting {
            return lower == "start" || lower == "leave" || lower == "roi ban" || lower == "stop" || lower == "huy ban";
        }
        if room.status != crate::sam::RoomStatus::Playing {
            return false;
        }
        if !room.is_player(uid) {
            return false;
        }
        if matches!(
            lower.as_str(),
            "baosam" | "bao sam" | "xin lang" | "xinlang" | "pass" | "bo" | "bo luot" | "skip"
                | "leave" | "roi ban" | "stop" | "huy ban"
        ) {
            return true;
        }
        looks_like_sam_play(&lower)
    }

    /// Xử lý lệnh `/sam ...` — port JS `runCommand`.
    pub fn handle_command(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        input: SamInput,
    ) -> SamOutput {
        let prefix = input.prefix.clone();
        let action = input
            .args
            .first()
            .map(|a| a.to_lowercase())
            .unwrap_or_default();
        let rest: Vec<String> = input.args.iter().skip(1).cloned().collect();

        // help / không có action.
        if action.is_empty() || action == "help" {
            return SamOutput::text(sam_help(&prefix));
        }

        // Đang đếm ngược 10s: JS `runCommand` chỉ cho `stop`/`info`/
        // `status`/`help` (các nhánh `go`/`join`/`start`/`leave` dưới
        // đây có câu báo riêng từng trường hợp — xem từng nhánh).
        // Mọi hành động khác (baosam/pass/cuoc/đánh bài...) đều bị chặn.
        if !matches!(
            action.as_str(),
            "go" | "open" | "create" | "join" | "start" | "leave" | "stop" | "info" | "status"
        ) {
            if let Some(room) = games.sam.get(&input.thread_id) {
                if room.start_countdown_at_ms.is_some() {
                    return SamOutput::text(
                        "⏱️ Bàn Sâm đang đếm ngược. Chỉ chủ phòng có thể dùng !sam stop để hủy.",
                    );
                }
            }
        }

        // go / open / create — mở bàn hoặc vào bàn đang chờ.
        if matches!(action.as_str(), "go" | "open" | "create") {
            if !input.is_group {
                return SamOutput::text("⚠️ Sâm Lốc chỉ chơi trong nhóm.");
            }
            if let Some(room) = games.sam.get(&input.thread_id) {
                match room.status {
                    crate::sam::RoomStatus::Waiting => {
                        return match games.sam.join_waiting(
                            &input.thread_id,
                            &input.uid,
                            &input.name,
                        ) {
                            Err("STARTING") => SamOutput::text(
                                "⏱️ Bàn Sâm đang đếm ngược, không thể tham gia giữa chừng.",
                            ),
                            Err(_) => SamOutput::text("⚠️ Không thể vào bàn Sâm."),
                            Ok((room, already)) => {
                                let notice = if already {
                                    "✅ Bạn đã có trong bàn.".to_string()
                                } else {
                                    format!(
                                        "✅ {} đã tham gia.",
                                        clean_name(&input.name, &input.uid)
                                    )
                                };
                                let mut out = SamOutput::table(crate::sam::room_caption(
                                    &room, &notice,
                                ));
                                // Gửi lại bài riêng cho người vừa vào (nếu đã có bài).
                                if room.hand_count(&input.uid) > 0 {
                                    out.effects.push(SamEffect::SendPrivate {
                                        uid: input.uid.clone(),
                                        text: crate::sam::hand_text(&room, &input.uid, false),
                                    });
                                }
                                out
                            }
                        };
                    }
                    crate::sam::RoomStatus::Playing => {
                        if room.is_player(&input.uid) {
                            return SamOutput::table(crate::sam::room_caption(
                                &room,
                                "✅ Bạn đang ở trong ván Sâm này.",
                            ));
                        }
                        return SamOutput::text(
                            "⚠️ Nhóm đang có ván Sâm Lốc. Hãy chờ ván hiện tại kết thúc.",
                        );
                    }
                    crate::sam::RoomStatus::Finished => {
                        games.sam.remove(&input.thread_id);
                    }
                }
            }
            if let Some(conflict) = Self::conflict_name(games, &input.thread_id) {
                return SamOutput::text(format!(
                    "⚠️ Nhóm đang chơi {conflict}. Hãy kết thúc ván đó trước."
                ));
            }
            return match games
                .sam
                .create(&input.thread_id, &input.uid, &input.name, "")
            {
                Err(_) => SamOutput::text("⚠️ Nhóm đã có bàn Sâm hoạt động."),
                Ok(room) => {
                    // Hẹn hủy sảnh chờ sau 5 phút (JS `scheduleLobbyCleanup`
                    // khi mở bàn) — vé đi theo effect để adapter hẹn timer.
                    let mut out = SamOutput::table(crate::sam::room_caption(
                        &room,
                        "💡 Gõ!sam go để tham gia hoặc!sam start khi đủ người.",
                    ));
                    if let Some(ticket) =
                        games.sam.schedule_lobby_timeout(&input.thread_id)
                    {
                        out.effects.push(SamEffect::ScheduleLobby(ticket));
                    }
                    out
                }
            };
        }

        // join <mã> — vào bàn theo mã 5 chữ số.
        if action == "join" {
            let code = rest.first().cloned().unwrap_or_default();
            if code.len() != 5 || !code.chars().all(|c| c.is_ascii_digit()) {
                return SamOutput::text("⚠️ Mã bàn Sâm phải có 5 chữ số.");
            }
            return match games
                .sam
                .join(&input.thread_id, &code, &input.uid, &input.name)
            {
                Err("ROOM_NOT_FOUND") => {
                    SamOutput::text(format!("⚠️ Không tìm thấy bàn Sâm {code}."))
                }
                Err("WRONG_GROUP") => {
                    SamOutput::text(format!("⚠️ Bàn Sâm {code} không thuộc nhóm này."))
                }
                Err("STARTING") => SamOutput::text(
                    "⏱️ Bàn Sâm đang đếm ngược, không thể tham gia giữa chừng.",
                ),
                Err("NOT_WAITING") => SamOutput::text(format!(
                    "⚠️ Bàn Sâm {code} đã bắt đầu hoặc đã kết thúc."
                )),
                Err("FULL") => SamOutput::text(format!("⚠️ Bàn Sâm {code} đã đầy.")),
                Err(_) => SamOutput::text("⚠️ Không thể tham gia bàn Sâm."),
                Ok((room, already)) => {
                    let notice = if already {
                        "✅ Bạn đã ở trong bàn.".to_string()
                    } else {
                        format!("✅ {} đã vào bàn.", clean_name(&input.name, &input.uid))
                    };
                    SamOutput::table(crate::sam::room_caption(&room, &notice))
                }
            };
        }

        // start — giữ cược trước khi đếm ngược (JS `startRoom` đặt
        // `startCountdownAt`; chia bài chỉ khi hết giờ — xem
        // `handle_countdown_complete`). Không chia bài ngay như trước.
        if action == "start" {
            let Some(mut room) = games.sam.get(&input.thread_id) else {
                return SamOutput::text("⚠️ Không có bàn Sâm đang chờ.");
            };
            if room.status != crate::sam::RoomStatus::Waiting {
                return SamOutput::text("⚠️ Không có bàn Sâm đang chờ.");
            }
            if room.owner_id != input.uid {
                return SamOutput::text("⛔ Chỉ chủ bàn mới được bắt đầu.");
            }
            if room.start_countdown_at_ms.is_some() {
                return SamOutput::text(
                    "⏱️ Bàn Sâm đang đếm ngược. Vui lòng chờ đồng hồ về 0.",
                );
            }
            if room.players.len() < 2 {
                return SamOutput::text("⚠️ Cần ít nhất 2 người chơi.");
            }
            // JS: stake=max(100, stake), bet=1000, giữ 250*stake/người.
            room.stake = room.stake.max(crate::escrow::SAM_MIN_STAKE_FOR_RESERVE);
            room.bet = 1000;
            games.sam.restore(room.clone());
            let reserve = crate::escrow::sam_reserve_per_player(room.stake);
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
                    games.sam.set_escrow(&input.thread_id, room.escrow.clone());
                }
                ReserveOutcome::Insufficient { player_name, coins, required, refund_pending, .. } => {
                    games.sam.set_escrow(&input.thread_id, room.escrow.clone());
                    return SamOutput::text(if refund_pending {
                        "⚠️ Không thể xác nhận hoặc hoàn khoản giữ cược an toàn. Bàn chưa bắt đầu; dữ liệu đối soát được giữ lại.".to_string()
                    } else {
                        format!("💸 {player_name} không đủ xu. Cần giữ {} xu để đảm bảo thanh toán thối/chặt. (hiện có {})",
                            crate::format_vi(required), crate::format_vi(coins))
                    });
                }
                ReserveOutcome::StorageError { .. } => {
                    games.sam.set_escrow(&input.thread_id, room.escrow.clone());
                    return SamOutput::text("⚠️ Không thể giữ cược trong ví. Ván chưa bắt đầu.");
                }
            }
            return match games.sam.begin_countdown(&input.thread_id, &input.uid) {
                Err("NO_GAME") | Err("NOT_WAITING") => {
                    SamOutput::text("⚠️ Không có bàn Sâm đang chờ.")
                }
                Err("NOT_OWNER") => SamOutput::text("⛔ Chỉ chủ bàn mới được bắt đầu."),
                Err("NEED_TWO_PLAYERS") => {
                    SamOutput::text("⚠️ Cần ít nhất 2 người chơi.")
                }
                Err("COUNTING_DOWN") => SamOutput::text(
                    "⏱️ Bàn Sâm đang đếm ngược. Vui lòng chờ đồng hồ về 0.",
                ),
                Err(_) => SamOutput::text("⚠️ Không thể bắt đầu bàn Sâm."),
                Ok(room) => {
                    let deadline = room.start_countdown_at_ms.unwrap_or(0);
                    let mut out = SamOutput::table(crate::sam::room_caption(
                        &room,
                        "⏱️ CHỦ PHÒNG ĐÃ BẤM START! Bàn đã mở, trận đấu bắt đầu sau 10 giây. Đồng hồ reaction sẽ đếm ngược; hãy chuẩn bị nhận bài.",
                    ));
                    out.effects.push(SamEffect::ScheduleCountdown {
                        deadline_ms: deadline,
                    });
                    out
                }
            };
        }

        // baosam / bao / xinlang — báo Sâm.
        if matches!(action.as_str(), "baosam" | "bao" | "xinlang") {
            return match games.sam.call_sam(&input.thread_id, &input.uid) {
                Err("TOO_LATE") => {
                    SamOutput::text("⚠️ Chỉ được báo Sâm trước khi có nước bài đầu tiên.")
                }
                Err("NOT_PLAYER") => SamOutput::text("⚠️ Bạn không ở trong bàn Sâm."),
                Err(_) => SamOutput::text("⚠️ Không thể báo Sâm lúc này."),
                Ok(room) => {
                    let mut out = self.caption_with_turn(
                        &room,
                        &format!(
                            "🔥 {} đã BÁO SÂM và giành lượt mở đầu! Đánh hết 10 lá mà không bị chặn để thắng.",
                            clean_name(&input.name, &input.uid)
                        ),
                    );
                    out.effects.push(SamEffect::SendPrivate {
                        uid: input.uid.clone(),
                        text: crate::sam::hand_text(&room, &input.uid, true),
                    });
                    out
                }
            };
        }

        // pass / bo — bỏ lượt.
        if matches!(action.as_str(), "pass" | "bo") {
            return self.do_pass(games, wallet, ledger, &input.thread_id, &input.uid, &input.name);
        }

        // leave — rời bàn. Đang đếm ngược thì không rời được
        // (JS `leaveRoom` — chỉ chủ phòng `stop` mới hủy được).
        if action == "leave" {
            if let Some(room) = games.sam.get(&input.thread_id) {
                if room.start_countdown_at_ms.is_some() {
                    return SamOutput::text(
                        "⏱️ Bàn Sâm đang đếm ngược. Không thể rời bàn lúc này; chủ phòng có thể dùng !sam stop để hủy.",
                    );
                }
            }
            return match games.sam.leave(&input.thread_id, &input.uid) {
                Err(_) => SamOutput::text("⚠️ Bạn không có trong bàn Sâm."),
                Ok(outcome) => {
                    if outcome.cancelled {
                        let mut room = outcome.room;
                        if !refund_room(wallet, ledger, &mut room.escrow, &room.id) {
                            // Giữ bàn + ký quỹ để đối soát (đúng JS
                            // stopRoom/cancelPending): bàn restore lại RAM,
                            // persist sẽ ghi snapshot có escrow dở.
                            games.sam.restore(room);
                            return SamOutput::text("⚠️ Chưa hoàn được khoản cược đang chờ; bàn vẫn được khóa và sẽ tự thử lại, chưa bị xóa.");
                        }
                        SamOutput::text(
                            "🛑 Đã hủy bàn Sâm. Khoản cược chờ (nếu có) đã được hoàn.",
                        )
                    } else if outcome.finished {
                        self.finish_output(games, wallet, ledger, &outcome.room, "")
                    } else {
                        let out = self.caption_with_turn(
                            &outcome.room,
                            "👋 Người chơi đã rời bàn.",
                        );
                        out
                    }
                }
            };
        }

        // stop — hủy bàn (chủ bàn).
        if action == "stop" {
            let Some(room) = games.sam.get(&input.thread_id) else {
                return SamOutput::text("⚠️ Không có bàn Sâm.");
            };
            if room.owner_id != input.uid {
                return SamOutput::text("⛔ Chỉ chủ bàn mới được hủy.");
            }
            if room.status == crate::sam::RoomStatus::Finished {
                games.sam.remove(&input.thread_id);
                return SamOutput::text("ℹ️ Ván Sâm đã được quyết toán, không cần hủy.");
            }
            return match games.sam.stop(&input.thread_id, &input.uid) {
                Err(_) => SamOutput::text("⚠️ Không có bàn Sâm."),
                Ok(mut room) => {
                    let refunded = refund_room(wallet, ledger, &mut room.escrow, &room.id);
                    if !refunded {
                        // Giữ bàn + ký quỹ để đối soát (đúng JS
                        // stopRoom/cancelPending): bàn restore lại RAM,
                        // persist sẽ ghi snapshot có escrow dở.
                        games.sam.restore(room);
                        return SamOutput::text("⚠️ Chưa hoàn được khoản cược đang chờ; bàn vẫn được khóa và sẽ tự thử lại, chưa bị xóa.");
                    }
                    SamOutput::text(format!(
                        "🛑 Đã hủy bàn Sâm #{}. Cược đã được hoàn (nếu có).",
                        room.id
                    ))
                    .with_effect(SamEffect::CancelTurn)
                }
            };
        }

        // cuoc / bet — đổi cược khi bàn đang chờ.
        if matches!(action.as_str(), "cuoc" | "bet") {
            let raw = rest.first().cloned().unwrap_or_default();
            let Some(amount) = parse_sam_bet(&raw) else {
                return SamOutput::text(
                    "⚠️ Cược Sâm từ 100 đến 1M xu. Ví dụ:!sam cuoc 500.",
                );
            };
            let Some(room) = games.sam.get(&input.thread_id) else {
                return SamOutput::text("⚠️ Chỉ đổi cược khi bàn đang chờ.");
            };
            if room.status != crate::sam::RoomStatus::Waiting {
                return SamOutput::text("⚠️ Chỉ đổi cược khi bàn đang chờ.");
            }
            if room.owner_id != input.uid {
                return SamOutput::text("⛔ Chỉ chủ bàn được đổi cược.");
            }
            return match games.sam.set_bet(&input.thread_id, &input.uid, amount) {
                Err(_) => SamOutput::text(
                    "⚠️ Cược Sâm từ 100 đến 1M xu. Ví dụ:!sam cuoc 500.",
                ),
                Ok(room) => SamOutput::table(crate::sam::room_caption(
                    &room,
                    &format!("💰 Đã đặt cược Sâm: {} xu/người.", format_vi(amount)),
                )),
            };
        }

        // info / status — xem bàn. Đang đếm ngược thì JS `info` trả
        // text báo còn bao nhiêu giây (không gửi card bàn).
        if matches!(action.as_str(), "info" | "status") {
            return match games.sam.get(&input.thread_id) {
                Some(room) => {
                    let secs = room.countdown_remaining_secs();
                    if secs > 0 {
                        SamOutput::text(format!(
                            "⏱️ Bàn Sâm #{} đang chuẩn bị bắt đầu. Còn {} giây.",
                            room.id, secs
                        ))
                    } else {
                        SamOutput::table(crate::sam::room_caption(&room, ""))
                    }
                }
                None => SamOutput::text("⚠️ Nhóm chưa có bàn Sâm."),
            };
        }

        // Còn lại → coi như nước đi (nhập bài trực tiếp sau lệnh /sam).
        let text = input.args.join(" ");
        self.do_play(
            games,
            wallet,
            ledger,
            &input.thread_id,
            &input.uid,
            &input.name,
            &text,
        )
    }

    /// Bỏ lượt — dùng chung cho lệnh `/sam pass` và tin nhắn thường "pass"/"bo".
    fn do_pass(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        _ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
        name: &str,
    ) -> SamOutput {
        match games.sam.pass(thread_id, uid) {
            Err("NOT_PLAYER") => SamOutput::text("⚠️ Bạn không ở trong bàn Sâm."),
            Err("NOT_TURN") => SamOutput::text("⏳ Chưa đến lượt bạn."),
            Err("CANNOT_PASS_ON_LEAD") => {
                SamOutput::text("⛔ Bạn đang cầm cái, không thể bỏ lượt.")
            }
            Err("LEADER_CANNOT_PASS") => SamOutput::text(
                "⛔ Người đánh bộ hiện tại không thể tự bỏ lượt.",
            ),
            Err("MUST_PLAY_HIGHEST_CARD") => SamOutput::text(
                "⛔ Có người sắp báo 1 lá. Bạn phải đánh lá cao nhất của mình để chặn, không được bỏ lượt.",
            ),
            Err("NO_GAME") => SamOutput::text("⚠️ Không có ván Sâm đang chơi."),
            Err(_) => SamOutput::text("⚠️ Không thể bỏ lượt."),
            Ok(outcome) => {
                let mut out = self.caption_with_turn(
                    &outcome.room,
                    if outcome.round_cleared {
                        "🔄 Vòng đã hết người chặn. Người vừa đánh được quyền ra bộ mới."
                    } else {
                        "⏭️ Người chơi đã bỏ lượt."
                    },
                );
                // Gửi lại bài riêng cho người vừa bỏ lượt + người tới lượt.
                let room = &outcome.room;
                out.effects.push(SamEffect::SendPrivate {
                    uid: uid.to_string(),
                    text: crate::sam::hand_text(room, uid, false),
                });
                out.effects.push(SamEffect::SendPrivate {
                    uid: room.turn_uid.clone(),
                    text: crate::sam::hand_text(room, &room.turn_uid, true),
                });
                let _ = (wallet, name);
                out
            }
        }
    }

    /// Đánh bài — dùng chung cho lệnh `/sam <nước>` và tin nhắn thường.
    fn do_play(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
        name: &str,
        text: &str,
    ) -> SamOutput {
        let Some(room) = games.sam.get(thread_id) else {
            return SamOutput::text(sam_help("/"));
        };
        if room.status != crate::sam::RoomStatus::Playing {
            return SamOutput::text(sam_help("/"));
        }
        if !room.is_player(uid) {
            return SamOutput::text(sam_help("/"));
        }
        match games.sam.play(thread_id, uid, text) {
            Err("NO_GAME") => SamOutput::text("⚠️ Không có ván Sâm đang chơi."),
            Err("NOT_PLAYER") => SamOutput::text("⚠️ Bạn không ở trong bàn Sâm."),
            Err("NOT_TURN") => SamOutput::text("⏳ Chưa đến lượt bạn."),
            Err("ALREADY_PASSED") => {
                SamOutput::text("⛔ Bạn đã bỏ lượt trong vòng này, hãy chờ vòng mới.")
            }
            Err("CANNOT_LEAVE_TWO_LAST") => {
                SamOutput::text("⛔ Chỉ còn 2 người chơi, không thể rời bàn.")
            }
            Err("CANNOT_FINISH_WITH_TWO") => {
                SamOutput::text("⛔ Không thể về nhất bằng lá 2. Hãy chọn lá khác.")
            }
            Err("CANNOT_BEAT") => {
                SamOutput::text("⛔ Bộ bài này không chặt được bộ đang nằm trên bàn.")
            }
            Err("INVALID_COMBINATION") => SamOutput::text(
                "⚠️ Bộ bài không hợp lệ. Hãy kiểm tra lẻ/đôi/sám/sảnh/tứ quý.",
            ),
            Err("INVALID_SELECTION") => {
                SamOutput::text("⚠️ Số lá chọn không hợp lệ.")
            }
            Err("CARD_NOT_IN_HAND") => {
                SamOutput::text("⚠️ Lá bài đó không có trong bài của bạn.")
            }
            Err(_) => SamOutput::text("⚠️ Không thể đánh bộ bài này."),
            Ok(outcome) => {
                if outcome.finished {
                    let notice = if outcome.sam_lung {
                        format!(
                            "💥 {} BỊ LỦNG SÂM! {} đã chặn.",
                            outcome.room.player_name(&outcome.room.sam_caller_uid),
                            outcome.room.player_name(&outcome.room.sam_blocked_by_uid)
                        )
                    } else {
                        String::new()
                    };
                    return self.finish_output(games, wallet, ledger, &outcome.room, &notice);
                }
                let actor = outcome.room.player_name(uid);
                let notice = if outcome.sam_lung {
                    format!(
                        "💥 {} BỊ LỦNG SÂM! {} đã chặn.",
                        outcome.room.player_name(&outcome.room.sam_caller_uid),
                        outcome.room.player_name(&outcome.room.sam_blocked_by_uid)
                    )
                } else {
                    format!("{} đánh {}.", actor, format_cards(&outcome.combo.cards))
                };
                let mut out = self.caption_with_turn(&outcome.room, &notice);
                let room = &outcome.room;
                out.effects.push(SamEffect::SendPrivate {
                    uid: uid.to_string(),
                    text: crate::sam::hand_text(room, uid, false),
                });
                out.effects.push(SamEffect::SendPrivate {
                    uid: room.turn_uid.clone(),
                    text: crate::sam::hand_text(room, &room.turn_uid, true),
                });
                let _ = name;
                out
            }
        }
    }

    /// Xử lý tin nhắn thường trong nhóm đang có bàn Sâm — port JS
    /// `handleIncomingImpl`.
    ///
    /// Router chỉ gọi khi `is_sam_message` trả true.
    pub fn handle_incoming(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        incoming: SamIncoming,
    ) -> SamOutput {
        let text = incoming.text.trim().to_string();
        let lower = text.to_lowercase();
        let thread_id = incoming.thread_id.clone();
        let uid = incoming.uid.clone();
        let name = incoming.name.clone();

        let Some(room) = games.sam.get(&thread_id) else {
            return SamOutput::empty();
        };
        if room.status == crate::sam::RoomStatus::Waiting {
            if lower == "start" {
                let input = SamInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["start".to_string()],
                    prefix: "/".to_string(),
                    is_group: incoming.is_group,
                    now_ms: incoming.now_ms,
                };
                return self.handle_command(games, wallet, ledger, input);
            }
            if lower == "leave" || lower == "roi ban" {
                return self.handle_command(
                    games,
                    wallet,
                    ledger,
                    SamInput {
                        thread_id: thread_id.clone(),
                        uid: uid.clone(),
                        name: name.clone(),
                        args: vec!["leave".to_string()],
                        prefix: "/".to_string(),
                        is_group: incoming.is_group,
                        now_ms: incoming.now_ms,
                    },
                );
            }
            if lower == "stop" || lower == "huy ban" {
                return self.handle_command(
                    games,
                    wallet,
                    ledger,
                    SamInput {
                        thread_id: thread_id.clone(),
                        uid: uid.clone(),
                        name: name.clone(),
                        args: vec!["stop".to_string()],
                        prefix: "/".to_string(),
                        is_group: incoming.is_group,
                        now_ms: incoming.now_ms,
                    },
                );
            }
            return SamOutput::empty();
        }
        if room.status != crate::sam::RoomStatus::Playing || !room.is_player(&uid) {
            return SamOutput::empty();
        }
        if matches!(lower.as_str(), "baosam" | "bao sam" | "xin lang" | "xinlang") {
            let input = SamInput {
                thread_id: thread_id.clone(),
                uid: uid.clone(),
                name: name.clone(),
                args: vec!["baosam".to_string()],
                prefix: "/".to_string(),
                is_group: incoming.is_group,
                now_ms: incoming.now_ms,
            };
            return self.handle_command(games, wallet, ledger, input);
        }
        if matches!(lower.as_str(), "pass" | "bo" | "bo luot" | "skip") {
            return self.do_pass(games, wallet, ledger, &thread_id, &uid, &name);
        }
        if lower == "leave" || lower == "roi ban" {
            return self.handle_command(
                games,
                wallet,
                ledger,
                SamInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["leave".to_string()],
                    prefix: "/".to_string(),
                    is_group: incoming.is_group,
                    now_ms: incoming.now_ms,
                },
            );
        }
        if lower == "stop" || lower == "huy ban" {
            return self.handle_command(
                games,
                wallet,
                ledger,
                SamInput {
                    thread_id: thread_id.clone(),
                    uid: uid.clone(),
                    name: name.clone(),
                    args: vec!["stop".to_string()],
                    prefix: "/".to_string(),
                    is_group: incoming.is_group,
                    now_ms: incoming.now_ms,
                },
            );
        }
        if looks_like_sam_play(&lower) {
            return self.do_play(games, wallet, ledger, &thread_id, &uid, &name, &text);
        }
        SamOutput::empty()
    }

    /// Timer trong fun.rs gọi khi tới deadline lượt (hiệu ứng `ScheduleTurn`).
    pub fn handle_turn_timeout(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        uid: &str,
    ) -> SamOutput {
        match games.sam.timeout_turn(thread_id, uid) {
            Err(_) => SamOutput::empty(),
            Ok(outcome) => {
                if outcome.finished {
                    return self.finish_output(games, wallet, ledger, &outcome.room, "");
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
                let mut out = self.caption_with_turn(&outcome.room, &notice);
                let room = &outcome.room;
                // DM bài mới cho người vừa bị bot đánh hộ (JS sam.js:998-1002):
                // tay bài của họ đã đổi nên phải biết mình vừa bị đánh lá nào.
                // Chỉ khi bot thực sự đánh bài hộ (pass thì bài không đổi).
                if outcome.action != "pass" && room.is_player(uid) {
                    out.effects.push(SamEffect::SendPrivate {
                        uid: uid.to_string(),
                        text: crate::sam::hand_text(room, uid, false),
                    });
                }
                out.effects.push(SamEffect::SendPrivate {
                    uid: room.turn_uid.clone(),
                    text: crate::sam::hand_text(room, &room.turn_uid, true),
                });
                out
            }
        }
    }

    /// Timer trong fun.rs gọi khi hết 10s đếm ngược (hiệu ứng
    /// `ScheduleCountdown`): chia bài như `start` cũ — hoặc kết thúc
    /// ngay nếu tới trắng. Vé sai (bàn đã hủy / đếm ngược khác) thì im.
    pub fn handle_countdown_complete(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        deadline_ms: u64,
    ) -> SamOutput {
        match games.sam.complete_countdown(thread_id, deadline_ms) {
            Err(_) => SamOutput::empty(),
            Ok((room, finished)) => {
                if finished {
                    return self.finish_output(games, wallet, ledger, &room, "");
                }
                // JS `completeStartCountdown`: "Đã chia đúng 10 lá…"
                // + ai mở đầu (người thắng ván trước / ngẫu nhiên).
                let opener = if !room.previous_winner_uid.is_empty()
                    && room.players.iter().any(|p| p.uid == room.previous_winner_uid)
                {
                    "Người thắng ván trước được mở đầu."
                } else {
                    "Người mở đầu được chọn ngẫu nhiên."
                };
                let mut out = self.caption_with_turn(
                    &room,
                    &format!("🎮 Đã chia đúng 10 lá cho mỗi người. {opener}"),
                );
                out.effects.extend(self.deal_hands(&room));
                out
            }
        }
    }

    /// Timer trong fun.rs gọi khi hết 5 phút sảnh chờ (hiệu ứng
    /// `ScheduleLobby`): hủy bàn + báo vào nhóm (JS
    /// `scheduleLobbyCleanup` — "⌛ Bàn Sâm #… tự hủy do chờ quá lâu.
    /// Khoản cược chờ (nếu có) đã được hoàn."). Vé sai (bàn đã bắt
    /// đầu đếm ngược / đã chơi / vé cũ) thì im.
    pub fn handle_lobby_timeout(
        &mut self,
        games: &mut Games,
        wallet: &mut dyn TlmnWallet,
        ledger: &mut TxLedger,
        thread_id: &str,
        ticket: SamLobbyTicket,
        now_ms: u64,
    ) -> SamOutput {
        match games.sam.expire_lobby(thread_id, ticket, now_ms) {
            None => SamOutput::empty(),
            Some(mut room) => {
                if !refund_room(wallet, ledger, &mut room.escrow, &room.id) {
                    games.sam.restore(room);
                    return SamOutput::text(
                        "⚠️ Bàn Sâm chờ quá lâu nhưng chưa hoàn được khoản cược đang chờ; bàn vẫn được giữ để đối soát.",
                    );
                }
                SamOutput::text(format!(
                    "⌛ Bàn Sâm #{} tự hủy do chờ quá lâu. Khoản cược chờ (nếu có) đã được hoàn.",
                    room.id
                ))
            }
        }
    }
}

/// Handler Sâm toàn cục trong bộ nhớ (adapter dùng).
pub fn sam_handler() -> &'static Mutex<SamHandler> {
    static HANDLER: std::sync::OnceLock<std::sync::Mutex<SamHandler>> =
        std::sync::OnceLock::new();
    HANDLER.get_or_init(|| Mutex::new(SamHandler::new()))
}

/// Tin nhắn thường này có giống cú pháp đánh bài Sâm không?
///
/// Port JS `handleIncomingImpl`: mã lá `(10|[3-9]|[jqka2])(ch|b|r|c|t)`,
/// hoặc mở đầu bằng từ tổ hợp (doi/sam/tuquy/sanh) hoặc `chon`/`vitri`.
pub fn looks_like_sam_play(lower: &str) -> bool {
    let text = lower.trim();
    if text.is_empty() {
        return false;
    }
    for word in [
        "doi", "pair", "sam", "samco", "tuquy", "four", "triple", "sanh", "straight",
        "chon", "select", "vitri",
    ] {
        if text == word || text.starts_with(&format!("{word} ")) {
            return true;
        }
    }
    if text.starts_with("tu quy") || text.starts_with("vi tri") {
        return true;
    }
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
        let suit_ok = matches!(suit, "ch" | "b" | "r" | "c" | "t");
        if rank_ok && suit_ok {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tlmn_cmd::MemTlmnWallet;

    fn input(thread: &str, uid: &str, args: &[&str]) -> SamInput {
        SamInput {
            thread_id: thread.to_string(),
            uid: uid.to_string(),
            name: format!("Người {uid}"),
            args: args.iter().map(|a| a.to_string()).collect(),
            prefix: "/".to_string(),
            is_group: true,
            now_ms: 1_700_000_000_000,
        }
    }

    fn start_game(
        games: &mut Games,
        wallet: &mut MemTlmnWallet,
        mut ledger: &mut crate::escrow::TxLedger,
        thread: &str,
    ) {
        let mut h = SamHandler::new();
        h.handle_command(games, wallet, &mut ledger, input(thread, "u1", &["go"]));
        h.handle_command(games, wallet, &mut ledger, input(thread, "u2", &["go"]));
        // `start` chỉ bắt đầu đếm ngược 10s (JS `startRoom`) — chia bài
        // khi hết giờ qua `handle_countdown_complete`.
        let out = h.handle_command(games, wallet, &mut ledger, input(thread, "u1", &["start"]));
        assert!(
            out.joined_text().contains("bắt đầu sau 10 giây"),
            "{}",
            out.joined_text()
        );
        let deadline = games
            .sam
            .get(thread)
            .and_then(|r| r.start_countdown_at_ms)
            .expect("phải đang đếm ngược sau start");
        let out = h.handle_countdown_complete(games, wallet, &mut ledger, thread, deadline);
        assert!(
            out.joined_text().contains("Đã chia đúng 10 lá"),
            "{}",
            out.joined_text()
        );
    }

    #[test]
    fn canvas_spec_table_va_hand_dung_shape_renderer() {
        // Bàn đang chờ: handCount null (renderer vẽ "ĐANG CHỜ"), bet = stake.
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-spec-sam", "u1", &["go"]));
        let room = games.sam.get("t-spec-sam").unwrap().clone();
        let spec = sam_canvas_spec(&room, "table", "u1");
        assert_eq!(spec["type"], "sam");
        assert_eq!(spec["view"], "table");
        assert_eq!(spec["room"]["bet"], 300);
        assert_eq!(spec["room"]["waiting"], true);
        assert!(spec["room"]["players"][0]["handCount"].is_null());
        // Ván đã chia: mỗi người 10 lá, turnUid có người, hand đủ lá.
        start_game(&mut games, &mut wallet, &mut ledger, "t-spec-sam-2");
        let room = games.sam.get("t-spec-sam-2").unwrap().clone();
        let spec = sam_canvas_spec(&room, "table", "u1");
        assert_eq!(spec["room"]["waiting"], false);
        assert_eq!(spec["room"]["players"][0]["handCount"], 10);
        assert_eq!(spec["room"]["players"][1]["handCount"], 10);
        assert!(!spec["room"]["turnUid"].as_str().unwrap().is_empty());
        let turn_uid = spec["room"]["turnUid"].as_str().unwrap().to_string();
        let hand = sam_canvas_spec(&room, "hand", &turn_uid);
        assert_eq!(hand["view"], "hand");
        assert_eq!(hand["hand"].as_array().unwrap().len(), 10);
        assert_eq!(hand["isTurn"], true);
        assert!(matches!(
            hand["hand"][0]["suit"].as_str(),
            Some("b" | "ch" | "r" | "c")
        ));
        assert!(hand["hand"][0]["rank"].as_u64().unwrap() >= 3);
    }

    #[test]
    fn start_va_timeout_danh_dau_table_va_gui_dm_ca_actor() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        start_game(&mut games, &mut wallet, &mut ledger, "t-spec-sam-3");
        // Lỗi (start lại khi đang chơi) không phải cập nhật bàn.
        let mut h = SamHandler::new();
        let err = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-spec-sam-3", "u1", &["start"]));
        assert!(!err.show_table);
        // Hết giờ lượt đầu (chưa có bộ bài trên bàn nên bot đánh hộ, không pass):
        // nhóm nhận caption bàn + DM cho CẢ người bị đánh hộ (bài mới)
        // lẫn người kế (nhắc lượt) — hồi quy lỗi S5 (timer vứt DM).
        let turn_uid = games.sam.get("t-spec-sam-3").unwrap().turn_uid.clone();
        let out = h.handle_turn_timeout(&mut games, &mut wallet, &mut ledger, "t-spec-sam-3", &turn_uid);
        assert!(out.show_table, "timeout phải là cập nhật bàn");
        let dms: Vec<&str> = out
            .effects
            .iter()
            .filter_map(|e| match e {
                SamEffect::SendPrivate { uid, .. } => Some(uid.as_str()),
                _ => None,
            })
            .collect();
        assert!(dms.contains(&turn_uid.as_str()), "thiếu DM cho người bị đánh hộ: {dms:?}");
        assert!(dms.len() >= 2, "phải có DM cho cả actor lẫn người kế: {dms:?}");
    }

    #[test]
    fn parse_bet_k_m_va_gioi_han() {
        assert_eq!(parse_sam_bet("500"), Some(500));
        assert_eq!(parse_sam_bet("1.5k"), Some(1_500));
        assert_eq!(parse_sam_bet("1m"), Some(1_000_000));
        assert_eq!(parse_sam_bet("2m"), None);
        assert_eq!(parse_sam_bet("50"), None);
        assert_eq!(parse_sam_bet("2M"), None);
        assert_eq!(parse_sam_bet("abc"), None);
        assert_eq!(parse_sam_bet("1.5"), None);
    }

    #[test]
    fn command_go_join_start_dem_nguoc_roi_moi_chia_bai() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t1", "u1", &["go"]));
        assert!(out.joined_text().contains("SÂM LỐC"), "{}", out.joined_text());
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t1", "u2", &["go"]));
        assert!(out.joined_text().contains("đã tham gia"), "{}", out.joined_text());
        // `start` chỉ đếm ngược 10s, chưa chia bài (JS `startRoom`).
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t1", "u1", &["start"]));
        let text = out.joined_text();
        assert!(text.contains("bắt đầu sau 10 giây"), "{text}");
        assert!(text.contains("ĐANG ĐẾM NGƯỢC"), "{text}");
        assert!(text.contains("TRẬN ĐẤU BẮT ĐẦU SAU"), "{text}");
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, SamEffect::ScheduleCountdown { .. })));
        let room = games.sam.get("t1").unwrap();
        assert_eq!(room.hand_count("u1"), 0);
        assert_eq!(room.hand_count("u2"), 0);
        assert!(room.start_countdown_at_ms.is_some());
        // Hết 10s mới chia bài (JS `completeStartCountdown`).
        let deadline = room.start_countdown_at_ms.unwrap();
        let out = h.handle_countdown_complete(&mut games, &mut wallet, &mut ledger, "t1", deadline);
        let text = out.joined_text();
        assert!(text.contains("Đã chia đúng 10 lá"), "{text}");
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, SamEffect::SendPrivate { .. })));
        let room = games.sam.get("t1").unwrap();
        assert_eq!(room.hand_count("u1"), 10);
        assert_eq!(room.hand_count("u2"), 10);
        assert!(room.start_countdown_at_ms.is_none());
    }

    #[test]
    fn dem_nguoc_chan_vao_roi_va_start_lai() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["go"]));
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u2", &["go"]));
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["start"]));
        // Vào giữa chừng (go/join) bị chặn như JS `STARTING`.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u3", &["go"]));
        assert!(
            out.joined_text().contains("đang đếm ngược, không thể tham gia giữa chừng"),
            "{}",
            out.joined_text()
        );
        let code = games.sam.get("t-cd").unwrap().id.clone();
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
            out.joined_text().contains("đang đếm ngược. Vui lòng chờ đồng hồ về 0"),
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
        // Hành động khác (baosam/cuoc) cũng bị chặn bằng câu chung JS.
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["baosam"]));
        assert!(
            out.joined_text().contains("Chỉ chủ phòng có thể dùng !sam stop để hủy"),
            "{}",
            out.joined_text()
        );
        // `info` lúc đếm ngược báo còn bao nhiêu giây (JS `info`).
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-cd", "u1", &["info"]));
        assert!(
            out.joined_text().contains("đang chuẩn bị bắt đầu. Còn"),
            "{}",
            out.joined_text()
        );
        // Vé đếm ngược sai thì không chia bài (timer cũ tự vô hiệu).
        let out = h.handle_countdown_complete(&mut games, &mut wallet, &mut ledger, "t-cd", 1);
        assert!(out.joined_text().is_empty());
        assert_eq!(games.sam.get("t-cd").unwrap().hand_count("u1"), 0);
    }

    #[test]
    fn lobby_5_phut_het_han_huy_ban() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        // Mở bàn là có vé lobby 5 phút (JS `scheduleLobbyCleanup`).
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb", "u1", &["go"]));
        let ticket = out
            .effects
            .iter()
            .find_map(|e| match e {
                SamEffect::ScheduleLobby(t) => Some(*t),
                _ => None,
            })
            .expect("mở bàn phải hẹn hủy sảnh chờ");
        let room = games.sam.get("t-lb").unwrap();
        let wait = ticket.deadline_ms - room.created_at_ms;
        assert!(
            (crate::sam::LOBBY_TIMEOUT_MS..=crate::sam::LOBBY_TIMEOUT_MS + 5_000)
                .contains(&wait),
            "hạn sảnh chờ Sâm phải đúng ~5 phút, nhận {wait}ms"
        );
        // Chưa hết hạn thì không hủy (gọi sớm với now < deadline).
        let out =
            h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb", ticket, ticket.deadline_ms - 1);
        assert!(out.joined_text().is_empty());
        assert!(games.sam.get("t-lb").is_some());
        // Hết hạn → hủy bàn + báo đúng câu JS.
        let out = h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb", ticket, ticket.deadline_ms);
        let text = out.joined_text();
        assert!(text.contains("tự hủy do chờ quá lâu"), "{text}");
        assert!(text.contains("Khoản cược chờ (nếu có) đã được hoàn"), "{text}");
        assert!(games.sam.get("t-lb").is_none());
        // Vé cũ gọi lại cũng im (bàn đã mất).
        let out = h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb", ticket, ticket.deadline_ms);
        assert!(out.joined_text().is_empty());
    }

    #[test]
    fn lobby_khong_huy_ban_dang_dem_nguoc() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb2", "u1", &["go"]));
        let ticket = out
            .effects
            .iter()
            .find_map(|e| match e {
                SamEffect::ScheduleLobby(t) => Some(*t),
                _ => None,
            })
            .expect("phải có vé lobby");
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb2", "u2", &["go"]));
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-lb2", "u1", &["start"]));
        // Bắt đầu đếm ngược thì vé lobby cũ vô hiệu (ván sắp chia bài).
        let out =
            h.handle_lobby_timeout(&mut games, &mut wallet, &mut ledger, "t-lb2", ticket, ticket.deadline_ms);
        assert!(out.joined_text().is_empty());
        assert!(games.sam.get("t-lb2").is_some());
    }

    #[test]
    fn command_cuoc_chi_chu_phong_doi_duoc() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["go"]));
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u2", &["cuoc", "500"]));
        assert!(out.joined_text().contains("Chỉ chủ bàn được đổi cược"));
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["cuoc", "50"]));
        assert!(out.joined_text().contains("Cược Sâm từ 100 đến 1M xu"));
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t2", "u1", &["cuoc", "1k"]));
        assert!(out.joined_text().contains("Đã đặt cược Sâm: 1.000 xu/người"), "{}", out.joined_text());
        assert_eq!(games.sam.get("t2").unwrap().stake, 1_000);
    }

    #[test]
    fn choi_1_nuoc_hop_le_qua_incoming() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        start_game(&mut games, &mut wallet, &mut ledger, "t3");
        let room = games.sam.get("t3").unwrap();
        let turn_uid = room.turn_uid.clone();
        let code = room.hands.get(&turn_uid).unwrap()[0].code();
        let mut h = SamHandler::new();
        let inc = SamIncoming {
            thread_id: "t3".to_string(),
            uid: turn_uid.clone(),
            name: format!("Người {turn_uid}"),
            text: code.clone(),
            is_group: true,
            now_ms: 1_700_000_000_000,
        };
        assert!(h.is_sam_message(&games, "t3", &turn_uid, &code));
        let out = h.handle_incoming(&mut games, &mut wallet, &mut ledger, inc);
        let text = out.joined_text();
        assert!(text.contains("đánh"), "{text}");
        assert_eq!(games.sam.get("t3").unwrap().hand_count(&turn_uid), 9);
    }

    #[test]
    fn leave_khi_con_1_nguoi_thi_ket_thuc_va_quyet_toan_xu() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        start_game(&mut games, &mut wallet, &mut ledger, "t4");
        let mut h = SamHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t4", "u1", &["leave"]));
        let text = out.joined_text();
        assert!(text.contains("KẾT QUẢ SÂM LỐC"), "{text}");
        assert!(out
            .effects
            .iter()
            .any(|e| matches!(e, SamEffect::RemoveRoom)));
        // Người ở lại thắng, người rời thua: ván/thắng/thua được ghi vào ví.
        // (Xu ròng có thể bằng 0 nếu người rời không còn lá nào — chỉ assert
        // chiều không âm/dương sai hướng.)
        assert!(wallet.load("u2").coins >= 100_000, "u2={}", wallet.load("u2").coins);
        assert!(wallet.load("u1").coins <= 100_000, "u1={}", wallet.load("u1").coins);
        assert_eq!(wallet.load("u2").games, 1);
        assert_eq!(wallet.load("u2").wins, 1);
        assert_eq!(wallet.load("u1").games, 1);
        assert_eq!(wallet.load("u1").losses, 1);
    }

    #[test]
    fn looks_like_play_nhan_dang_cu_phap() {
        assert!(looks_like_sam_play("3b"));
        assert!(looks_like_sam_play("10c"));
        assert!(looks_like_sam_play("doi 7"));
        assert!(looks_like_sam_play("chon 1,2"));
        assert!(!looks_like_sam_play("xin chào mọi người"));
        assert!(!looks_like_sam_play("bo"));
    }

    #[test]
    fn looks_like_play_khong_panic_tieng_viet_co_dau() {
        // Hồi quy panic UTF-8: token bắt đầu bằng chữ có dấu ("đánh",
        // "đôi") từng cắt `&token[..1]` ngay giữa ký tự 2 byte.
        assert!(!looks_like_sam_play("đánh"));
        assert!(!looks_like_sam_play("đôi"));
        assert!(!looks_like_sam_play("🎴"));
        assert!(looks_like_sam_play("đánh 3b"));
        assert!(looks_like_sam_play("🎴 3b"));
    }

    #[test]
    fn game_guide_khop_js() {
        let text = sam_game_guide("/");
        assert!(text.contains("📘 HƯỚNG DẪN SÂM LỐC"));
        assert!(text.contains("Sâm chỉ so số, không so chất"));
        assert!(text.contains("📩 Hướng dẫn này được gửi riêng một lần"));
    }

    // ── Đợt 3 (B7): ký quỹ ──

    #[test]
    fn start_thieu_xu_giu_cuoc_bao_loi_va_hoan_du() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        let mut h = SamHandler::new();
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-esc1", "u1", &["go"]));
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-esc1", "u2", &["go"]));
        // Đổi cược lên 1000 → giữ 250k/người, ví mặc định 100k không đủ.
        h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-esc1", "u1", &["cuoc", "1k"]));
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-esc1", "u1", &["start"]));
        let text = out.joined_text();
        assert!(text.contains("không đủ xu"), "{text}");
        assert!(games.sam.get("t-esc1").unwrap().start_countdown_at_ms.is_none());
        // Người đã giữ trước (u1 đủ? không — u1 cũng thiếu nên không ai bị trừ;
        // ví cả 2 giữ nguyên 100k).
        assert_eq!(wallet.load("u1").coins, 100_000);
        assert_eq!(wallet.load("u2").coins, 100_000);
    }

    #[test]
    fn stop_khi_dang_dem_nguoc_hoan_du_tien_giu() {
        let mut games = Games::default();
        let mut wallet = MemTlmnWallet::default();
        let mut ledger = crate::escrow::TxLedger::new();
        start_game(&mut games, &mut wallet, &mut ledger, "t-esc2");
        // start đã giữ 250*300=75k/người.
        assert_eq!(wallet.load("u1").coins, 25_000);
        assert_eq!(wallet.load("u2").coins, 25_000);
        let mut h = SamHandler::new();
        let out = h.handle_command(&mut games, &mut wallet, &mut ledger, input("t-esc2", "u1", &["stop"]));
        assert!(out.joined_text().contains("Đã hủy bàn Sâm"), "{}", out.joined_text());
        assert_eq!(wallet.load("u1").coins, 100_000);
        assert_eq!(wallet.load("u2").coins, 100_000);
        assert!(games.sam.get("t-esc2").is_none());
    }
}
