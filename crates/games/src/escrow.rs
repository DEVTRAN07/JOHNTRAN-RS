//! Ký quỹ (escrow) + thanh toán idempotent cho Sâm/TLMN — port JS
//! `reserveRoomWallets` / `refundRoomWallets` / `reconcilePendingReservations` /
//! `settleRoomWallets` / `changeWallet` / `pay` trong `plugins/commands/tlmn.js`
//! (Sâm dùng chung qua `require("./tlmn")._test`).
//!
//! Mọi hàm ở đây đều thuần túy trên `&mut dyn TlmnWallet` + `&mut TxLedger`
//! nên test được mà không cần store/bot. Trạng thái ký quỹ của bàn sống
//! trong `RoomEscrow` — lúc tích hợp, field này gắn vào `SamRoom`/`TlmnRoom`
//! và đi theo snapshot persist (xem `room_persist.rs`).
//!
//! Hằng số khớp JS: Sâm giữ `250 * max(100, stake)`/người; TLMN giữ
//! `100 * bet`/người (bàn luyện tập giữ 0); `MIN_BET=1000`,
//! `MAX_BET=10_000_000`, `MAX_RESERVE=1_000_000_000`.
//!
//! Đánh đổi đã biết (ghi rõ trong DESIGN-GAME3.md): sổ giao dịch đã áp dụng
//! sống trong `TxLedger` (file riêng `data/pay_ledger.json`) thay vì trong
//! từng bản ghi ví như JS (`data.tlmn.transactions`). Giữa "lưu ví xong" và
//! "lưu ledger xong" còn 1 lần ghi file: crash đúng lúc đó + retry sau
//! restart có thể trả trùng 1 lần. Retry trong cùng process thì an toàn
//! (ledger trong RAM đã có tx). Nâng cấp sau: chuyển ledger vào
//! `TlmnWalletData.transactions` thì chỉ đổi `apply_tx` (check + ghi).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::now_ms;
use crate::tlmn_cmd::{TlmnWallet, TlmnWalletData, TLMN_DEFAULT_COINS};

/// Hệ số giữ cược TLMN: 100 cược/người (JS `RESERVE_MULTIPLIER`).
pub const TLMN_RESERVE_MULTIPLIER: i64 = 100;
/// Hệ số giữ cược Sâm: 250 lần mức cược/người (JS `250 * stake`).
pub const SAM_RESERVE_MULTIPLIER: i64 = 250;
/// Mức cược Sâm tối thiểu để tính ký quỹ (JS `Math.max(100, stake)`).
pub const SAM_MIN_STAKE_FOR_RESERVE: i64 = 100;
/// Ký quỹ tối đa cho phép (JS `MAX_RESERVE`).
pub const MAX_RESERVE: i64 = 1_000_000_000;
/// Số giao dịch đã áp dụng giữ lại (JS `transactions.slice(-2000)`).
pub const MAX_TX_LOG: usize = 2000;
/// Số chuyển khoản chờ đồng bộ giữ lại (JS `pendingTransfers.slice(-50)`).
pub const MAX_PENDING_TRANSFERS: usize = 50;

/// File mặc định lưu sổ giao dịch (cùng thư mục `data/` với ví).
pub const PAY_LEDGER_FILE: &str = "data/pay_ledger.json";
/// Biến môi trường đổi đường dẫn file sổ giao dịch.
/// Tên cũ `JT_PAY_LEDGER_FILE` vẫn được chấp nhận (fallback).
pub const PAY_LEDGER_FILE_ENV: &str = "PAY_LEDGER_FILE";

/// Một khoản ký quỹ đang chờ xác minh đã trừ tiền hay chưa — port JS
/// `room.lockPending[uid] = { amount, transactionId }`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingLock {
    pub amount: i64,
    pub transaction_id: String,
}

/// Trạng thái ký quỹ của 1 bàn — port JS `room.locked` / `room.lockPending` /
/// `room.lockTransactionId` / `room.reservePerPlayer` (+ cờ `settled` để
/// quyết toán không chạy 2 lần sau restore).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomEscrow {
    /// Số xu đang giữ của mỗi người (uid -> xu) — JS `room.locked`.
    #[serde(default)]
    pub locked: HashMap<String, i64>,
    /// Khoản giữ đang chờ xác minh — JS `room.lockPending`.
    #[serde(default)]
    pub lock_pending: HashMap<String, PendingLock>,
    /// ID giao dịch của lần giữ hiện tại — JS `room.lockTransactionId`.
    #[serde(default)]
    pub lock_transaction_id: Option<String>,
    /// Số xu giữ mỗi người trong lần giữ hiện tại.
    #[serde(default)]
    pub reserve_per_player: i64,
    /// `true` khi ván đã quyết toán xong (chống settle 2 lần).
    #[serde(default)]
    pub settled: bool,
}

impl RoomEscrow {
    /// Tổng xu đang giữ (dùng cho log/đối soát).
    pub fn total_locked(&self) -> i64 {
        self.locked.values().sum()
    }
}

/// Một chuyển khoản `pay` đang chờ đồng bộ — port JS `pendingTransfers`
/// `{id, target, amount, createdAt}` (+ `sender` để đối soát).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingTransfer {
    pub id: String,
    pub sender: String,
    pub target: String,
    pub amount: i64,
    pub created_at_ms: u64,
}

/// Sổ giao dịch đã áp dụng + chuyển khoản chờ — port JS
/// `data.tlmn.transactions` / `data.tlmn.pendingTransfers`, gom chung 1 file
/// để không phải thêm field vào `TlmnWalletData` (xem ghi chú đầu file).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TxLedger {
    /// ID các giao dịch đã áp dụng (giữ 2000 gần nhất) — JS `transactions`.
    #[serde(default)]
    pub applied: Vec<String>,
    /// Chuyển khoản `pay` chờ đồng bộ — JS `pendingTransfers`.
    #[serde(default)]
    pub pending: Vec<PendingTransfer>,
    /// File bền (None = chỉ RAM, test dùng).
    #[serde(skip)]
    pub file: Option<PathBuf>,
}

impl TxLedger {
    /// Sổ chỉ trong RAM (test dùng).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sổ bền qua restart: nạp từ file JSON nếu có.
    pub fn with_file(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut ledger = load_ledger_file(&path);
        ledger.file = Some(path);
        ledger
    }

    /// Sổ bền với đường dẫn từ `PAY_LEDGER_FILE`
    /// (mặc định `data/pay_ledger.json`).
    pub fn persisted() -> Self {
        let path =
            std::env::var(PAY_LEDGER_FILE_ENV)
                .or_else(|_| std::env::var("JT_PAY_LEDGER_FILE"))
                .unwrap_or_else(|_| PAY_LEDGER_FILE.to_string());
        Self::with_file(path)
    }

    /// Đã áp dụng giao dịch này chưa (idempotency key).
    pub fn contains(&self, tx_id: &str) -> bool {
        self.applied.iter().any(|t| t == tx_id)
    }

    /// Ghi nhận giao dịch đã áp dụng (giữ 2000 gần nhất) + ghi file.
    /// Trả `false` khi ghi file lỗi (RAM vẫn có tx — retry trong cùng
    /// process an toàn; chỉ restart mới mất dấu, xem ghi chú đầu file).
    pub fn record(&mut self, tx_id: &str) -> bool {
        self.record_quiet(tx_id);
        self.persist()
    }

    /// Ghi nhận vào RAM, chưa ghi file (migrate gọi nhiều lần rồi
    /// `persist()` 1 lần ở cuối).
    pub fn record_quiet(&mut self, tx_id: &str) {
        if !self.contains(tx_id) {
            self.applied.push(tx_id.to_string());
            if self.applied.len() > MAX_TX_LOG {
                let excess = self.applied.len() - MAX_TX_LOG;
                self.applied.drain(..excess);
            }
        }
    }

    /// Ghi toàn bộ sổ ra file. `file = None` thì luôn true.
    pub fn persist(&self) -> bool {
        let Some(path) = &self.file else {
            return true;
        };
        let Ok(json) = serde_json::to_string(self) else {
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

/// Nạp sổ từ file; file thiếu → sổ rỗng; file hỏng → giữ lại thành
/// `<file>.corrupt.<unix-secs>` rồi trả sổ rỗng (cùng mẫu `MemTlmnWallet`).
fn load_ledger_file(path: &Path) -> TxLedger {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return TxLedger::default();
    };
    match serde_json::from_str(&raw) {
        Ok(ledger) => ledger,
        Err(_) => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup = path.with_extension(format!("corrupt.{secs}"));
            let _ = std::fs::rename(path, backup);
            TxLedger::default()
        }
    }
}

/// Kết quả 1 lần đổi ví có idempotency key — port JS `changeWallet`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxOutcome {
    /// Đã áp dụng, trả số dư sau.
    Applied { coins: i64 },
    /// Tx này đã áp dụng trước đó — không đổi gì, trả số dư hiện tại.
    AlreadyApplied { coins: i64 },
    /// Số dư sau sẽ âm — từ chối, không đổi gì, trả số dư hiện tại.
    Insufficient { coins: i64 },
    /// Không lưu được ví — không đổi gì, không ghi nhận tx.
    StorageFailed,
}

/// Đổi ví có idempotency key — port JS `changeWallet(Users, uid, delta,
/// transactionId, {mutateData})`.
///
/// - Tx đã có trong sổ → `AlreadyApplied`, không chạm ví.
/// - Số dư sau < 0 → `Insufficient`, không chạm ví (JS chỉ cho âm khi
///   `allowNegative`, không lệnh nào trong đợt này dùng).
/// - `mutate` chạy trên bản ghi ví trước khi lưu (vd +1 ván/thắng/thua,
///   đặt tên) — port JS `options.mutateData`.
/// - Chỉ ghi nhận tx vào sổ SAU khi `save` thành công (tx chưa ghi nhận
///   thì retry được; tx đã ghi nhận mà ví chưa lưu thì không bao giờ xảy
///   ra vì thứ tự này).
pub fn apply_tx(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    uid: &str,
    delta: i64,
    tx_id: &str,
    mut mutate: impl FnMut(&mut TlmnWalletData),
) -> TxOutcome {
    if ledger.contains(tx_id) {
        let coins = wallet.load(uid).coins;
        return TxOutcome::AlreadyApplied { coins };
    }
    let mut data = wallet.load(uid);
    let next = match data.coins.checked_add(delta) {
        Some(n) if n >= 0 => n,
        _ => return TxOutcome::Insufficient { coins: data.coins },
    };
    data.coins = next;
    mutate(&mut data);
    if !wallet.save(uid, &data) {
        return TxOutcome::StorageFailed;
    }
    ledger.record(tx_id);
    TxOutcome::Applied { coins: next }
}

/// Đối soát các khoản giữ đang chờ — port JS `reconcilePendingReservations`.
///
/// Mỗi `lockPending`: tx đã nằm trong sổ (tiền đã trừ thật) → chuyển thành
/// `locked`; tx chưa áp dụng (tiền chưa rời ví) → chỉ xóa pending.
/// Không trả lỗi: bản ghi ký quỹ hỏng không chặn được — caller kiểm tra
/// `locked`/`lock_pending` sau đó như JS `onLoad` làm.
pub fn reconcile_pending(escrow: &mut RoomEscrow, ledger: &TxLedger) {
    let pending = std::mem::take(&mut escrow.lock_pending);
    for (uid, item) in pending {
        if ledger.contains(&item.transaction_id) {
            escrow.locked.insert(uid, item.amount.max(0));
        }
    }
}

/// Một người chơi trong bàn (chỉ cần uid + tên để báo lỗi/đối soát).
#[derive(Debug, Clone)]
pub struct EscrowPlayer {
    pub uid: String,
    pub name: String,
}

/// Kết quả giữ cược — port JS `reserveRoomWallets`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReserveOutcome {
    /// Giữ thành công, trả mức giữ/người.
    Ok { reserve: i64 },
    /// Một người không đủ xu — phần đã giữ của người trước đã hoàn lại.
    /// `refund_pending=true` = còn tiền chưa hoàn được, bàn giữ để đối soát.
    Insufficient {
        player_uid: String,
        player_name: String,
        coins: i64,
        required: i64,
        refund_pending: bool,
    },
    /// Lỗi lưu trữ (đọc ví / ghi ví / ghi ledger) — ván chưa bắt đầu.
    StorageError { refund_pending: bool },
}

/// Giữ cược trước ván — port JS `reserveRoomWallets(Users, room, onChange)`.
///
/// Thứ tự đúng JS: đối soát pending cũ → hoàn ký quỹ cũ (nếu có) → từng
/// người: kiểm tra số dư → ghi `lockPending` → trừ tiền (tx
/// `reserve:<room>:<lock>:<uid>`) → chuyển thành `locked`. Người nào thiếu
/// xu thì hoàn toàn bộ phần đã giữ trong lần này rồi báo thiếu.
pub fn reserve_room(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    escrow: &mut RoomEscrow,
    room_id: &str,
    players: &[EscrowPlayer],
    reserve_per_player: i64,
    lock_id: &str,
) -> ReserveOutcome {
    if players.len() < 2
        || players.len() > 4
        || reserve_per_player <= 0
        || reserve_per_player > MAX_RESERVE
    {
        return ReserveOutcome::StorageError {
            refund_pending: false,
        };
    }
    reconcile_pending(escrow, ledger);
    if !escrow.locked.is_empty() {
        if !refund_room(wallet, ledger, escrow, room_id) {
            return ReserveOutcome::StorageError {
                refund_pending: true,
            };
        }
    }
    escrow.lock_transaction_id = Some(lock_id.to_string());
    escrow.reserve_per_player = reserve_per_player;
    escrow.settled = false;
    for player in players {
        let balance = wallet.load(&player.uid).coins;
        if balance < reserve_per_player {
            let refunded = refund_room(wallet, ledger, escrow, room_id);
            return ReserveOutcome::Insufficient {
                player_uid: player.uid.clone(),
                player_name: player.name.clone(),
                coins: balance,
                required: reserve_per_player,
                refund_pending: !refunded,
            };
        }
        let tx_id = format!("reserve:{room_id}:{lock_id}:{}", player.uid);
        escrow.lock_pending.insert(
            player.uid.clone(),
            PendingLock {
                amount: reserve_per_player,
                transaction_id: tx_id.clone(),
            },
        );
        let outcome = apply_tx(
            wallet,
            ledger,
            &player.uid,
            -reserve_per_player,
            &tx_id,
            |_| {},
        );
        match outcome {
            TxOutcome::Applied { .. } | TxOutcome::AlreadyApplied { .. } => {
                escrow.locked.insert(player.uid.clone(), reserve_per_player);
                escrow.lock_pending.remove(&player.uid);
            }
            TxOutcome::Insufficient { coins } => {
                escrow.lock_pending.remove(&player.uid);
                let refunded = refund_room(wallet, ledger, escrow, room_id);
                return ReserveOutcome::Insufficient {
                    player_uid: player.uid.clone(),
                    player_name: player.name.clone(),
                    coins,
                    required: reserve_per_player,
                    refund_pending: !refunded,
                };
            }
            TxOutcome::StorageFailed => {
                // Giữ lockPending để lần đối soát sau biết khoản này
                // có thể đã trừ — đúng JS (pending còn thì onLoad
                // reconcile lại thay vì mất dấu).
                return ReserveOutcome::StorageError {
                    refund_pending: false,
                };
            }
        }
    }
    ReserveOutcome::Ok {
        reserve: reserve_per_player,
    }
}

/// Hoàn toàn bộ ký quỹ đang giữ — port JS `refundRoomWallets`.
///
/// Mỗi người được cộng lại `locked[uid]` bằng tx
/// `refund:<room>:<lock>:<uid>` (idempotent → retry sau lỗi an toàn).
/// Trả `false` khi còn khoản chưa hoàn được (giữ `locked`/`lockPending`
/// lại để đối soát tiếp); `true` khi đã hoàn hết + xóa `lockTransactionId`.
pub fn refund_room(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    escrow: &mut RoomEscrow,
    room_id: &str,
) -> bool {
    reconcile_pending(escrow, ledger);
    let lock_id = escrow
        .lock_transaction_id
        .clone()
        .unwrap_or_else(|| "legacy".to_string());
    let locked: Vec<(String, i64)> = escrow
        .locked
        .iter()
        .map(|(uid, amount)| (uid.clone(), *amount))
        .collect();
    for (uid, amount) in locked {
        if amount <= 0 {
            escrow.locked.remove(&uid);
            continue;
        }
        let tx_id = format!("refund:{room_id}:{lock_id}:{uid}");
        match apply_tx(wallet, ledger, &uid, amount, &tx_id, |_| {}) {
            TxOutcome::Applied { .. } | TxOutcome::AlreadyApplied { .. } => {
                escrow.locked.remove(&uid);
            }
            TxOutcome::Insufficient { .. } | TxOutcome::StorageFailed => return false,
        }
    }
    if !escrow.locked.is_empty() || !escrow.lock_pending.is_empty() {
        return false;
    }
    escrow.lock_transaction_id = None;
    escrow.reserve_per_player = 0;
    true
}

/// Một dòng quyết toán (đủ để in số dư sau ván như JS `finishGame`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleRow {
    pub uid: String,
    pub name: String,
    /// Số xu ròng của ván (âm = mất, dương = được).
    pub change: i64,
    /// Số dư sau khi quyết toán.
    pub coins: i64,
}

/// Lỗi quyết toán — port các `throw` trong JS `settleRoomWallets` /
/// `settleSamWallets`: ván được GIỮ NGUYÊN để đối soát, không tự trừ lặp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettleError {
    /// Ván đã quyết toán rồi (gọi lại sau restore).
    AlreadySettled,
    /// Còn khoản giữ đang chờ xác minh.
    PendingEscrow,
    /// Thiếu ký quỹ (chưa đủ người / sai mức giữ).
    IncompleteEscrow,
    /// Sổ net không khớp (thiếu người / tổng khác 0).
    InvalidNet,
    /// Không chốt được xu cho người này (thiếu xu top-up / lỗi lưu).
    WalletFailed { uid: String },
}

/// Quyết toán ván từ tiền ký quỹ — port JS `settleRoomWallets` (TLMN) +
/// `settleSamWallets` (Sâm), gộp chung vì cùng hình dạng.
///
/// - `net`: số xu ròng mỗi người (tổng phải = 0 — bản Rust không thu phí
///   nhà cái; JS TLMN kiểm tra tổng = `-houseFee`).
/// - `settle_prefix`: `"sam-settle"` (Sâm) / `"tlmn-settle-rules-v2"` (TLMN);
///   tx quyết toán: `{prefix}:{gameToken|roomId}:{uid}`.
/// - `top_up_prefix`: `Some("tlmn-settlement-topup")` cho TLMN (bù phần
///   thối/chặt vượt mức giữ); Sâm truyền `None` (JS Sâm không top-up —
///   net tổng 0 + ký quỹ 250 cược luôn đủ trả).
/// - Thắng/thua tính theo `winner_uid` như JS (không theo dấu net).
/// - Thành công: trả `locked+net` cho mỗi người, xóa `locked`, đặt
///   `settled=true`. Thất bại giữa chừng: giữ nguyên bàn + ký quỹ còn lại
///   để đối soát (tx idempotent nên chạy lại an toàn).
#[allow(clippy::too_many_arguments)]
pub fn settle_room(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    escrow: &mut RoomEscrow,
    game_token_or_room_id: &str,
    players: &[EscrowPlayer],
    net: &HashMap<String, i64>,
    winner_uid: &str,
    settle_prefix: &str,
    top_up_prefix: Option<&str>,
) -> Result<Vec<SettleRow>, SettleError> {
    if escrow.settled {
        return Err(SettleError::AlreadySettled);
    }
    if !escrow.lock_pending.is_empty() {
        return Err(SettleError::PendingEscrow);
    }
    if escrow.locked.len() != players.len()
        || players
            .iter()
            .any(|p| escrow.locked.get(&p.uid).copied().unwrap_or(0) < escrow.reserve_per_player)
    {
        return Err(SettleError::IncompleteEscrow);
    }
    if net.len() != players.len()
        || players.iter().any(|p| !net.contains_key(&p.uid))
        || net.values().sum::<i64>() != 0
    {
        return Err(SettleError::InvalidNet);
    }
    // Top-up TLMN: người nào `locked + net < 0` thì trừ thêm phần thiếu
    // trước (tx riêng, idempotent) — port JS `tlmn-settlement-topup`.
    if let Some(prefix) = top_up_prefix {
        for player in players {
            let locked = escrow.locked.get(&player.uid).copied().unwrap_or(0);
            let net_value = net.get(&player.uid).copied().unwrap_or(0);
            let top_up = (-(locked + net_value)).max(0);
            if top_up == 0 {
                continue;
            }
            let tx_id = format!("{prefix}:{game_token_or_room_id}:{}", player.uid);
            match apply_tx(wallet, ledger, &player.uid, -top_up, &tx_id, |_| {}) {
                TxOutcome::Applied { .. } | TxOutcome::AlreadyApplied { .. } => {
                    escrow.locked.insert(player.uid.clone(), locked + top_up);
                }
                TxOutcome::Insufficient { .. } | TxOutcome::StorageFailed => {
                    return Err(SettleError::WalletFailed {
                        uid: player.uid.clone(),
                    });
                }
            }
        }
    }
    let mut rows = Vec::new();
    for player in players {
        let locked = escrow.locked.get(&player.uid).copied().unwrap_or(0);
        let net_value = net.get(&player.uid).copied().unwrap_or(0);
        if locked + net_value < 0 {
            return Err(SettleError::InvalidNet);
        }
        let tx_id = format!("{settle_prefix}:{game_token_or_room_id}:{}", player.uid);
        let is_winner = player.uid == winner_uid;
        let name = player.name.clone();
        let outcome = apply_tx(
            wallet,
            ledger,
            &player.uid,
            locked + net_value,
            &tx_id,
            |data| {
                data.games += 1;
                if is_winner {
                    data.wins += 1;
                } else {
                    data.losses += 1;
                }
                data.name = name.chars().take(40).collect();
            },
        );
        match outcome {
            TxOutcome::Applied { coins } | TxOutcome::AlreadyApplied { coins } => {
                rows.push(SettleRow {
                    uid: player.uid.clone(),
                    name: player.name.clone(),
                    change: net_value,
                    coins,
                });
            }
            TxOutcome::Insufficient { .. } | TxOutcome::StorageFailed => {
                return Err(SettleError::WalletFailed {
                    uid: player.uid.clone(),
                });
            }
        }
    }
    escrow.locked.clear();
    escrow.lock_transaction_id = None;
    escrow.reserve_per_player = 0;
    escrow.settled = true;
    Ok(rows)
}

/// Mức giữ cược của Sâm từ mức cược bàn — port JS
/// `250 * Math.max(100, floor(stake || 300))`.
pub fn sam_reserve_per_player(stake: i64) -> i64 {
    SAM_RESERVE_MULTIPLIER * stake.max(SAM_MIN_STAKE_FOR_RESERVE)
}

/// Mức giữ cược của TLMN từ mức cược bàn — port JS
/// `practice ? 0 : 100 * bet`.
pub fn tlmn_reserve_per_player(bet: i64, practice: bool) -> i64 {
    if practice {
        0
    } else {
        TLMN_RESERVE_MULTIPLIER * bet.max(1)
    }
}

// ── pay / nap ───────────────────────────────────────────────────────────────

/// Kết quả bắt đầu chuyển xu — port JS nhánh `pay` trong `tlmn.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayBeginOutcome {
    /// Đã trừ người gửi + ghi pending. Gọi tiếp `complete_pay`.
    Ok,
    /// Người gửi không đủ xu.
    Insufficient { coins: i64 },
    /// Người gửi đang có giao dịch chờ đồng bộ — JS chặn chuyển tiếp.
    HasPending,
    /// Không lưu được ví.
    StorageFailed,
}

/// Bắt đầu chuyển xu: trừ người gửi (tx `pay-out:<id>`) + ghi pending.
/// Retry cùng `transfer_id` an toàn: lần 2 trả `Ok` mà không trừ lần nữa
/// (tx đã áp dụng) và không ghi pending trùng.
pub fn begin_pay(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    sender: &str,
    target: &str,
    amount: i64,
    transfer_id: &str,
) -> PayBeginOutcome {
    if ledger
        .pending
        .iter()
        .any(|p| p.sender == sender && p.id != transfer_id)
    {
        return PayBeginOutcome::HasPending;
    }
    let tx_id = format!("pay-out:{transfer_id}");
    match apply_tx(wallet, ledger, sender, -amount, &tx_id, |_| {}) {
        TxOutcome::Applied { .. } | TxOutcome::AlreadyApplied { .. } => {}
        TxOutcome::Insufficient { coins } => return PayBeginOutcome::Insufficient { coins },
        TxOutcome::StorageFailed => return PayBeginOutcome::StorageFailed,
    }
    if !ledger.pending.iter().any(|p| p.id == transfer_id) {
        ledger.pending.push(PendingTransfer {
            id: transfer_id.to_string(),
            sender: sender.to_string(),
            target: target.to_string(),
            amount,
            created_at_ms: now_ms(),
        });
        if ledger.pending.len() > MAX_PENDING_TRANSFERS {
            let excess = ledger.pending.len() - MAX_PENDING_TRANSFERS;
            ledger.pending.drain(..excess);
        }
        ledger.persist();
    }
    PayBeginOutcome::Ok
}

/// Lỗi hoàn tất chuyển xu — port JS: người nhận đã cộng nhưng biên nhận
/// chưa xong thì báo "đang hoàn tất, không gửi lại lệnh", pending giữ lại
/// để `reconcile_pending_transfers` hoàn tất sau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayCompleteError {
    /// Không cộng được cho người nhận — pending giữ lại, retry sau.
    TargetFailed,
    /// Người nhận đã cộng, chỉ chưa xóa pending — retry sau an toàn.
    FinalizeFailed,
}

/// Hoàn tất chuyển xu: cộng người nhận (tx `pay-in:<id>`) rồi xóa pending
/// (tx `pay-settled:<id>`). Cả 2 bước đều idempotent nên gọi lại an toàn.
pub fn complete_pay(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    sender: &str,
    target: &str,
    amount: i64,
    transfer_id: &str,
) -> Result<(), PayCompleteError> {
    let tx_in = format!("pay-in:{transfer_id}");
    match apply_tx(wallet, ledger, target, amount, &tx_in, |_| {}) {
        TxOutcome::Applied { .. } | TxOutcome::AlreadyApplied { .. } => {}
        TxOutcome::Insufficient { .. } | TxOutcome::StorageFailed => {
            return Err(PayCompleteError::TargetFailed)
        }
    }
    let tx_settled = format!("pay-settled:{transfer_id}");
    match apply_tx(wallet, ledger, sender, 0, &tx_settled, |_| {}) {
        TxOutcome::Applied { .. } | TxOutcome::AlreadyApplied { .. } => {}
        TxOutcome::Insufficient { .. } | TxOutcome::StorageFailed => {
            return Err(PayCompleteError::FinalizeFailed)
        }
    }
    ledger.pending.retain(|p| p.id != transfer_id);
    ledger.persist();
    Ok(())
}

/// Nạp xu (chỉ admin) — port JS nhánh `nap`: cộng thẳng người nhận bằng
/// tx `admin-nap:<id>`, không qua pending. Retry cùng id không cộng trùng.
pub fn nap(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
    target: &str,
    amount: i64,
    transfer_id: &str,
) -> Result<i64, ()> {
    let tx_id = format!("admin-nap:{transfer_id}");
    match apply_tx(wallet, ledger, target, amount, &tx_id, |_| {}) {
        TxOutcome::Applied { coins } | TxOutcome::AlreadyApplied { coins } => Ok(coins),
        TxOutcome::Insufficient { .. } | TxOutcome::StorageFailed => Err(()),
    }
}

/// Đối soát các chuyển khoản `pay` còn pending — port JS
/// `reconcilePendingTransfers(Users)`: cộng nốt người nhận rồi xóa pending.
/// Trả danh sách id đã hoàn tất (để log).
pub fn reconcile_pending_transfers(
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
) -> Vec<String> {
    let mut recovered = Vec::new();
    let pending = ledger.pending.clone();
    for item in pending {
        if item.sender == item.target || item.amount <= 0 {
            ledger.pending.retain(|p| p.id != item.id);
            continue;
        }
        if complete_pay(
            wallet,
            ledger,
            &item.sender,
            &item.target,
            item.amount,
            &item.id,
        )
        .is_ok()
        {
            recovered.push(item.id);
        }
    }
    if !recovered.is_empty() {
        ledger.persist();
    }
    recovered
}

/// Sổ giao dịch toàn cục trong bộ nhớ (adapter dùng) — bền qua restart nhờ
/// file JSON (`data/pay_ledger.json`, xem `TxLedger::persisted`).
/// Cùng mẫu `mem_tlmn_wallet()`: 1 instance duy nhất cho cả process.
pub fn pay_ledger() -> &'static std::sync::Mutex<TxLedger> {
    static LEDGER: std::sync::OnceLock<std::sync::Mutex<TxLedger>> = std::sync::OnceLock::new();
    LEDGER.get_or_init(|| std::sync::Mutex::new(TxLedger::persisted()))
}

/// Số xu mặc định cho ví mới — dùng chung với `TlmnWalletData::default`.
pub fn default_coins() -> i64 {
    TLMN_DEFAULT_COINS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tlmn_cmd::{MemTlmnWallet, TlmnWalletData};

    fn players() -> Vec<EscrowPlayer> {
        vec![
            EscrowPlayer {
                uid: "u1".to_string(),
                name: "An".to_string(),
            },
            EscrowPlayer {
                uid: "u2".to_string(),
                name: "Bình".to_string(),
            },
        ]
    }

    fn rich_wallet() -> MemTlmnWallet {
        let mut w = MemTlmnWallet::new();
        for (uid, coins) in [("u1", 500_000i64), ("u2", 500_000i64)] {
            let mut d = TlmnWalletData::default();
            d.coins = coins;
            w.save(uid, &d);
        }
        w
    }

    fn net(win_uid: &str, win_amount: i64) -> HashMap<String, i64> {
        let mut m = HashMap::new();
        m.insert(
            "u1".to_string(),
            if win_uid == "u1" {
                win_amount
            } else {
                -win_amount
            },
        );
        m.insert(
            "u2".to_string(),
            if win_uid == "u2" {
                win_amount
            } else {
                -win_amount
            },
        );
        m
    }

    #[test]
    fn vao_ban_tru_tien_thang_tra_thuong_thua_mat_ky_quy() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        let ps = players();
        assert_eq!(
            reserve_room(
                &mut wallet,
                &mut ledger,
                &mut escrow,
                "12345",
                &ps,
                250_000,
                "lock1"
            ),
            ReserveOutcome::Ok { reserve: 250_000 }
        );
        assert_eq!(wallet.load("u1").coins, 250_000);
        assert_eq!(wallet.load("u2").coins, 250_000);
        assert_eq!(escrow.locked.get("u1"), Some(&250_000));
        // u1 thắng 100k net: nhận lại 250k giữ + 100k = 350k; u2 còn 150k.
        let rows = settle_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &ps,
            &net("u1", 100_000),
            "u1",
            "sam-settle",
            None,
        )
        .expect("settle ok");
        assert_eq!(wallet.load("u1").coins, 600_000);
        assert_eq!(wallet.load("u2").coins, 400_000);
        assert!(escrow.locked.is_empty() && escrow.settled);
        let r1 = rows.iter().find(|r| r.uid == "u1").unwrap();
        assert_eq!((r1.change, r1.coins), (100_000, 600_000));
    }

    #[test]
    fn thieu_xu_khong_vao_duoc_va_nguoi_truoc_duoc_hoan() {
        let mut wallet = rich_wallet();
        // u2 chỉ còn 100k < 250k giữ.
        let mut d = TlmnWalletData::default();
        d.coins = 100_000;
        wallet.save("u2", &d);
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        let ps = players();
        assert_eq!(
            reserve_room(
                &mut wallet,
                &mut ledger,
                &mut escrow,
                "12345",
                &ps,
                250_000,
                "lock1"
            ),
            ReserveOutcome::Insufficient {
                player_uid: "u2".to_string(),
                player_name: "Bình".to_string(),
                coins: 100_000,
                required: 250_000,
                refund_pending: false,
            }
        );
        // u1 đã bị trừ 250k rồi được hoàn lại đủ.
        assert_eq!(wallet.load("u1").coins, 500_000);
        assert_eq!(wallet.load("u2").coins, 100_000);
        assert!(escrow.locked.is_empty());
    }

    #[test]
    fn huy_ban_giua_chung_hoan_tien() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        assert_eq!(
            reserve_room(
                &mut wallet,
                &mut ledger,
                &mut escrow,
                "12345",
                &players(),
                100_000,
                "lock1"
            ),
            ReserveOutcome::Ok { reserve: 100_000 }
        );
        assert!(refund_room(&mut wallet, &mut ledger, &mut escrow, "12345"));
        assert_eq!(wallet.load("u1").coins, 500_000);
        assert_eq!(wallet.load("u2").coins, 500_000);
        assert!(escrow.locked.is_empty() && escrow.lock_transaction_id.is_none());
    }

    #[test]
    fn hoan_tien_retry_khong_cong_trung() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        reserve_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &players(),
            100_000,
            "lock1",
        );
        assert!(refund_room(&mut wallet, &mut ledger, &mut escrow, "12345"));
        // Hoàn lần 2 (vd timer hủy + lệnh stop chạy cùng lúc): không đổi gì.
        assert!(refund_room(&mut wallet, &mut ledger, &mut escrow, "12345"));
        assert_eq!(wallet.load("u1").coins, 500_000);
    }

    #[test]
    fn quyet_toan_2_lan_cung_key_chi_cong_1_lan() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        reserve_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &players(),
            100_000,
            "lock1",
        );
        let ps = players();
        let first = settle_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &ps,
            &net("u1", 50_000),
            "u1",
            "sam-settle",
            None,
        );
        assert!(first.is_ok());
        assert_eq!(wallet.load("u1").coins, 550_000);
        // Gọi settle lại (vd timeout + thắng cùng lúc): bị chặn bởi cờ settled.
        let second = settle_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &ps,
            &net("u1", 50_000),
            "u1",
            "sam-settle",
            None,
        );
        assert_eq!(second, Err(SettleError::AlreadySettled));
        assert_eq!(wallet.load("u1").coins, 550_000);
        // Kể cả khi cờ settled bị mất (vd restore từ snapshot cũ không có
        // cờ): tx quyết toán đã ghi trong sổ nên apply lại cũng không cộng.
        let mut escrow2 = RoomEscrow::default();
        escrow2.locked.insert("u1".to_string(), 100_000);
        escrow2.locked.insert("u2".to_string(), 100_000);
        escrow2.reserve_per_player = 100_000;
        let retry = settle_room(
            &mut wallet,
            &mut ledger,
            &mut escrow2,
            "12345",
            &ps,
            &net("u1", 50_000),
            "u1",
            "sam-settle",
            None,
        );
        assert!(retry.is_ok());
        assert_eq!(wallet.load("u1").coins, 550_000);
        assert_eq!(wallet.load("u2").coins, 450_000);
    }

    #[test]
    fn settle_thieu_ky_quy_thi_giu_ban_khong_tru_them() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        // Không reserve mà settle thẳng: bị chặn, ví không đổi.
        let err = settle_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &players(),
            &net("u1", 50_000),
            "u1",
            "sam-settle",
            None,
        );
        assert_eq!(err, Err(SettleError::IncompleteEscrow));
        assert_eq!(wallet.load("u1").coins, 500_000);
    }

    #[test]
    fn doi_soat_pending_sau_restart() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        let mut escrow = RoomEscrow::default();
        reserve_room(
            &mut wallet,
            &mut ledger,
            &mut escrow,
            "12345",
            &players(),
            100_000,
            "lock1",
        );
        // Giả lập crash giữa chừng: pending còn 1 khoản đã trừ thật
        // (tx đã ghi sổ) nhưng chưa chuyển thành locked.
        escrow.locked.remove("u2");
        escrow.lock_pending.insert(
            "u2".to_string(),
            PendingLock {
                amount: 100_000,
                transaction_id: "reserve:12345:lock1:u2".to_string(),
            },
        );
        reconcile_pending(&mut escrow, &ledger);
        assert_eq!(escrow.locked.get("u2"), Some(&100_000));
        assert!(escrow.lock_pending.is_empty());
        // Hoàn sau đối soát vẫn đủ tiền.
        assert!(refund_room(&mut wallet, &mut ledger, &mut escrow, "12345"));
        assert_eq!(wallet.load("u2").coins, 500_000);
    }

    #[test]
    fn pay_du_2_lan_chi_tru_1_lan() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        // Chuyển 50k u1 -> u2, gọi begin+complete 2 lần cùng transfer id.
        assert_eq!(
            begin_pay(&mut wallet, &mut ledger, "u1", "u2", 50_000, "u1:msg1"),
            PayBeginOutcome::Ok
        );
        assert!(complete_pay(&mut wallet, &mut ledger, "u1", "u2", 50_000, "u1:msg1").is_ok());
        assert_eq!(wallet.load("u1").coins, 450_000);
        assert_eq!(wallet.load("u2").coins, 550_000);
        assert_eq!(
            begin_pay(&mut wallet, &mut ledger, "u1", "u2", 50_000, "u1:msg1"),
            PayBeginOutcome::Ok
        );
        assert!(complete_pay(&mut wallet, &mut ledger, "u1", "u2", 50_000, "u1:msg1").is_ok());
        assert_eq!(wallet.load("u1").coins, 450_000);
        assert_eq!(wallet.load("u2").coins, 550_000);
    }

    #[test]
    fn pay_thieu_xu_va_co_pending_thi_chan() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        assert_eq!(
            begin_pay(&mut wallet, &mut ledger, "u1", "u2", 600_000, "u1:msg1"),
            PayBeginOutcome::Insufficient { coins: 500_000 }
        );
        // begin ok nhưng chưa complete -> chuyển tiếp bị chặn (JS).
        assert_eq!(
            begin_pay(&mut wallet, &mut ledger, "u1", "u2", 10_000, "u1:msg1"),
            PayBeginOutcome::Ok
        );
        assert_eq!(
            begin_pay(&mut wallet, &mut ledger, "u1", "u2", 10_000, "u1:msg2"),
            PayBeginOutcome::HasPending
        );
        // Đối soát hoàn tất pending dở.
        let recovered = reconcile_pending_transfers(&mut wallet, &mut ledger);
        assert_eq!(recovered, vec!["u1:msg1".to_string()]);
        assert_eq!(wallet.load("u2").coins, 510_000);
    }

    #[test]
    fn nap_retry_khong_cong_trung() {
        let mut wallet = rich_wallet();
        let mut ledger = TxLedger::new();
        assert_eq!(
            nap(&mut wallet, &mut ledger, "u2", 20_000, "u1:msg9"),
            Ok(520_000)
        );
        assert_eq!(
            nap(&mut wallet, &mut ledger, "u2", 20_000, "u1:msg9"),
            Ok(520_000)
        );
    }

    #[test]
    fn muc_giu_khop_js() {
        assert_eq!(sam_reserve_per_player(300), 75_000);
        assert_eq!(sam_reserve_per_player(50), 25_000); // max(100, stake)
        assert_eq!(tlmn_reserve_per_player(10_000, false), 1_000_000);
        assert_eq!(tlmn_reserve_per_player(10_000, true), 0);
    }

    #[test]
    fn escrow_serialize_khoi_phuc_du_trang_thai() {
        let mut escrow = RoomEscrow::default();
        escrow.locked.insert("u1".to_string(), 250_000);
        escrow.lock_pending.insert(
            "u2".to_string(),
            PendingLock {
                amount: 250_000,
                transaction_id: "reserve:12345:lock1:u2".to_string(),
            },
        );
        escrow.lock_transaction_id = Some("lock1".to_string());
        escrow.reserve_per_player = 250_000;
        let json = serde_json::to_string(&escrow).unwrap();
        let back: RoomEscrow = serde_json::from_str(&json).unwrap();
        assert_eq!(back.locked.get("u1"), Some(&250_000));
        assert_eq!(back.lock_transaction_id.as_deref(), Some("lock1"));
        assert_eq!(back.lock_pending.get("u2").unwrap().amount, 250_000);
        assert!(!back.settled);
    }

    #[test]
    fn ledger_ghi_file_va_nap_lai() {
        let dir = std::env::temp_dir().join("game3-ledger-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pay_ledger.json");
        let mut ledger = TxLedger::with_file(&path);
        assert!(ledger.record("tx-1"));
        assert!(ledger.record("tx-2"));
        let back = TxLedger::with_file(&path);
        assert!(back.contains("tx-1") && back.contains("tx-2"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
