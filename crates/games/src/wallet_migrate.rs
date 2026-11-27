//! Migrate số dư Tiến Lên/Sâm cũ từ bản JS sang ví Rust — port audit T8.
//!
//! Bản JS lưu ví trong Users store (`data.tlmn` trong `data/store.json`,
//! cùng file mà bot Rust đọc qua `DB_FILE`); bản Rust hiện lưu ví riêng
//! ở `data/tlmn_wallet.json` nên người chơi cũ bị reset về 100k. Module này
//! đọc file store JSON cũ và nhập số dư vào ví Rust đang dùng.
//!
//! Không giả định 1 dạng key duy nhất (key Users của JS không còn tài liệu
//! chắc chắn trong cây Rust): quét MỌI bản ghi trong file store, bản ghi nào
//! có `data.tlmn` (hoặc `tlmn` trực tiếp) thì lấy; uid lấy từ `userId`
//! trong bản ghi, nếu không có thì lấy phần sau dấu `:` cuối của key.
//! Các dạng đã kiểm tra bằng test: bản ghi phẳng `{"user:<uid>": "{...}"}`,
//! bản ghi object trực tiếp, và key `Users` lồng object uid → bản ghi.
//!
//! Quy tắc hợp nhất (không mất tiền — xem DESIGN-GAME3.md):
//! - uid chưa có trong ví Rust → nhập nguyên ví JS (xu/ván/thắng/thua/tên).
//! - ví Rust còn nguyên mặc định (100k, 0 ván, chưa đặt tên) + ví JS có
//!   lịch sử (xu khác 100k hoặc đã chơi ván) → thay bằng ví JS.
//! - ví Rust đã có hoạt động thật → GIỮ Rust, báo `skipped_conflict`
//!   (không ghi đè lặng — đối soát tay; số xu JS không tự biến mất khỏi
//!   file store cũ).
//! - số dư JS hỏng (âm / không phải số nguyên / null — JS cũng khóa thao
//!   tác với ví này) → bỏ qua, báo `skipped_corrupt`.
//! - giao dịch cũ (`transactions`) nhập vào `TxLedger` để 1 tx quyết toán
//!   / ký quỹ từ thời JS không bị áp dụng lại; `pendingTransfers` cũ nhập
//!   vào `ledger.pending` để `reconcile_pending_transfers` hoàn tất nốt.
//! - Chạy lại lần 2 không đổi gì (idempotent): uid đã nhập thì lần sau
//!   rơi vào nhánh "ví Rust có hoạt động" hoặc "trùng khớp" và bị bỏ qua.

use std::collections::HashMap;

use crate::escrow::{PendingTransfer, TxLedger};
use crate::tlmn_cmd::{TlmnWallet, TlmnWalletData, TLMN_DEFAULT_COINS};

/// Đường dẫn file store mặc định (khớp `main.rs`: env `DB_FILE`,
/// mặc định `data/store.json`).
pub fn default_store_path() -> String {
    std::env::var("DB_FILE")
        .or_else(|_| std::env::var("JT_DB_FILE"))
        .unwrap_or_else(|_| "data/store.json".to_string())
}

/// Ví JS cũ của 1 người (đã chuẩn hóa như `normalizeWallet` trong tlmn.js).
#[derive(Debug, Clone, Default)]
pub struct LegacyWallet {
    pub coins: i64,
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
    pub name: String,
    /// ID giao dịch cũ (giữ 2000 gần nhất) — nhập vào `TxLedger`.
    pub transactions: Vec<String>,
    /// Chuyển khoản chờ cũ — nhập vào `ledger.pending`.
    pub pending: Vec<PendingTransfer>,
}

/// Kết quả 1 lần migrate (đủ để log + đối soát tay phần conflict).
#[derive(Debug, Clone, Default)]
pub struct MigrationReport {
    /// Uid đã nhập mới (chưa có trong ví Rust).
    pub imported: Vec<String>,
    /// Uid đã thay ví mặc định bằng ví JS có lịch sử.
    pub replaced_pristine: Vec<String>,
    /// Uid giữ ví Rust (đã có hoạt động thật) — cần đối soát tay.
    pub skipped_conflict: Vec<String>,
    /// Uid có số dư JS hỏng nên bị bỏ qua.
    pub skipped_corrupt: Vec<String>,
    /// Số bản ghi không có ví tlmn (không phải lỗi).
    pub skipped_no_wallet: usize,
    /// Số tx cũ đã nhập vào sổ.
    pub imported_tx_ids: usize,
    /// Số pending transfer cũ đã nhập vào sổ.
    pub imported_pending: usize,
}

fn non_negative_u32(value: &serde_json::Value) -> u32 {
    value.as_i64().map(|n| n.max(0) as u32).unwrap_or(0)
}

/// Chuẩn hóa 1 ví JS (`data.tlmn`) theo đúng `normalizeWallet` tlmn.js.
/// `None` = số dư hỏng (có key `coins` nhưng âm / không phải số nguyên /
/// null) → JS khóa thao tác, migrate cũng bỏ qua.
fn normalize_legacy_wallet(tlmn: &serde_json::Value, sender_uid: &str) -> Option<LegacyWallet> {
    let has_coins = tlmn.get("coins").is_some();
    let coins = match tlmn.get("coins") {
        None => TLMN_DEFAULT_COINS,
        Some(v) => {
            let n = v.as_i64()?;
            if n < 0 {
                return None;
            }
            n
        }
    };
    let _ = has_coins;
    let name = tlmn
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .take(40)
        .collect::<String>();
    let transactions: Vec<String> = tlmn
        .get("transactions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
        .into_iter()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let pending: Vec<PendingTransfer> = tlmn
        .get("pendingTransfers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_string();
                    let target = item.get("target")?.as_str()?.to_string();
                    let amount = item.get("amount")?.as_i64()?;
                    if id.is_empty() || target.is_empty() || amount <= 0 {
                        return None;
                    }
                    Some(PendingTransfer {
                        id,
                        sender: sender_uid.to_string(),
                        target,
                        amount,
                        created_at_ms: item
                            .get("createdAt")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0)
                            .max(0) as u64,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
        .into_iter()
        .rev()
        .take(50)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(LegacyWallet {
        coins,
        games: tlmn.get("games").map(non_negative_u32).unwrap_or(0),
        wins: tlmn.get("wins").map(non_negative_u32).unwrap_or(0),
        losses: tlmn.get("losses").map(non_negative_u32).unwrap_or(0),
        name,
        transactions,
        pending,
    })
}

/// Tách (uid, bản ghi) từ 1 entry của file store. Bản ghi có thể là object
/// trực tiếp hoặc chuỗi JSON. Ví nằm ở `record.data.tlmn` (đúng JS
/// `Users.getData` trả `{data: {...}}`) hoặc `record.tlmn`.
fn entry_to_wallet(key: &str, value: &serde_json::Value) -> Option<(String, LegacyWallet, bool)> {
    // Trả (uid, ví, corrupt): corrupt=true khi có tlmn nhưng số dư hỏng.
    let record: serde_json::Value = match value {
        serde_json::Value::String(s) => serde_json::from_str(s).ok()?,
        serde_json::Value::Object(_) => value.clone(),
        _ => return None,
    };
    let tlmn = record
        .get("data")
        .and_then(|d| d.get("tlmn"))
        .or_else(|| record.get("tlmn"))?;
    if !tlmn.is_object() {
        return None;
    }
    let uid = record
        .get("userId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            record
                .get("data")
                .and_then(|d| d.get("userId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| key.rsplit(':').next().unwrap_or(key).to_string());
    if uid.is_empty() {
        return None;
    }
    match normalize_legacy_wallet(tlmn, &uid) {
        Some(w) => Some((uid, w, false)),
        None => Some((uid, LegacyWallet::default(), true)),
    }
}

/// Quét toàn bộ file store JSON, trả danh sách (uid, ví JS cũ).
/// Cả bản ghi hỏng số dư cũng trả về (đánh dấu corrupt) để caller báo cáo.
pub fn parse_legacy_users_wallets(store_json: &str) -> Vec<(String, LegacyWallet, bool)> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(store_json) else {
        return Vec::new();
    };
    let Some(obj) = root.as_object() else {
        return Vec::new();
    };
    let mut out: Vec<(String, LegacyWallet, bool)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let push_entry = |key: &str,
                      value: &serde_json::Value,
                      out: &mut Vec<(String, LegacyWallet, bool)>,
                      seen: &mut Vec<String>| {
        if let Some((uid, wallet, corrupt)) = entry_to_wallet(key, value) {
            if !seen.contains(&uid) {
                seen.push(uid.clone());
                out.push((uid, wallet, corrupt));
            }
        }
    };
    for (key, value) in obj {
        // Dạng lồng: {"Users": {"<uid>": {...record...}, ...}}.
        if key == "Users" {
            if let Some(users) = value.as_object() {
                for (uid, record) in users {
                    push_entry(uid, record, &mut out, &mut seen);
                }
            }
            continue;
        }
        push_entry(key, value, &mut out, &mut seen);
    }
    out
}

fn is_pristine(data: &TlmnWalletData) -> bool {
    data.coins == TLMN_DEFAULT_COINS
        && data.games == 0
        && data.wins == 0
        && data.losses == 0
        && data.name.is_empty()
}

fn legacy_has_history(w: &LegacyWallet) -> bool {
    w.coins != TLMN_DEFAULT_COINS
        || w.games > 0
        || w.wins > 0
        || w.losses > 0
        || !w.transactions.is_empty()
}

/// Migrate từ nội dung file store JSON (dạng text) vào ví + sổ đang dùng.
/// Không bao giờ ghi đè ví Rust đã có hoạt động thật; không reset ai về
/// 100k khi họ đã có số dư JS cũ.
pub fn migrate_legacy_wallets(
    store_json: &str,
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
) -> MigrationReport {
    let mut report = MigrationReport::default();
    let existing: HashMap<String, TlmnWalletData> = wallet
        .all()
        .into_iter()
        .collect::<std::collections::HashMap<_, _>>();
    let mut ledger_changed = false;
    for (uid, legacy, corrupt) in parse_legacy_users_wallets(store_json) {
        if corrupt {
            report.skipped_corrupt.push(uid);
            continue;
        }
        let has_history = legacy_has_history(&legacy);
        match existing.get(&uid) {
            None => {
                let data = TlmnWalletData {
                    name: legacy.name.clone(),
                    coins: legacy.coins,
                    games: legacy.games,
                    wins: legacy.wins,
                    losses: legacy.losses,
                };
                if wallet.save(&uid, &data) {
                    report.imported.push(uid);
                } else {
                    report.skipped_conflict.push(uid);
                    continue;
                }
            }
            Some(current) if is_pristine(current) && has_history => {
                let data = TlmnWalletData {
                    name: legacy.name.clone(),
                    coins: legacy.coins,
                    games: legacy.games,
                    wins: legacy.wins,
                    losses: legacy.losses,
                };
                if wallet.save(&uid, &data) {
                    report.replaced_pristine.push(uid);
                } else {
                    report.skipped_conflict.push(uid);
                    continue;
                }
            }
            Some(_) => {
                report.skipped_conflict.push(uid);
                continue;
            }
        }
        // Chỉ nhập lịch sử giao dịch khi ví đã nhập/thay thành công.
        for tx in &legacy.transactions {
            if !ledger.contains(tx) {
                ledger.record_quiet(tx);
                report.imported_tx_ids += 1;
                ledger_changed = true;
            }
        }
        for item in &legacy.pending {
            if !ledger.pending.iter().any(|p| p.id == item.id) {
                ledger.pending.push(item.clone());
                report.imported_pending += 1;
                ledger_changed = true;
            }
        }
    }
    if ledger_changed {
        if ledger.pending.len() > 50 {
            let excess = ledger.pending.len() - 50;
            ledger.pending.drain(..excess);
        }
        ledger.persist();
    }
    // Đếm bản ghi không có ví (đã quét mà không match) — chỉ để log:
    // đếm lại từng entry (mở cả key `Users` lồng nhau).
    if let Ok(root) = serde_json::from_str::<serde_json::Value>(store_json) {
        if let Some(obj) = root.as_object() {
            let mut no_wallet = 0usize;
            for (key, value) in obj {
                if key == "Users" {
                    if let Some(users) = value.as_object() {
                        for (uid, record) in users {
                            if entry_to_wallet(uid, record).is_none() {
                                no_wallet += 1;
                            }
                        }
                    }
                    continue;
                }
                if entry_to_wallet(key, value).is_none() {
                    no_wallet += 1;
                }
            }
            report.skipped_no_wallet = no_wallet;
        }
    }
    report
}

/// Migrate từ file store trên đĩa (mặc định `default_store_path()`).
/// File không tồn tại → báo cáo rỗng, không lỗi (bot mới chưa có dữ liệu JS).
pub fn migrate_legacy_wallets_from_files(
    store_path: &str,
    wallet: &mut dyn TlmnWallet,
    ledger: &mut TxLedger,
) -> MigrationReport {
    match std::fs::read_to_string(store_path) {
        Ok(text) => migrate_legacy_wallets(&text, wallet, ledger),
        Err(_) => MigrationReport::default(),
    }
}

/// Chạy migrate 1 lần duy nhất cho cả process (adapter gọi lúc xử lý lệnh
/// sam/tlmn đầu tiên). Log kết quả ra stderr để đối soát; không panic khi
/// file store thiếu/hỏng (bot mới chạy bình thường, ví bắt đầu từ 100k).
pub fn ensure_wallet_migrated_once() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut wallet = crate::tlmn_cmd::mem_tlmn_wallet()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut ledger = crate::escrow::pay_ledger()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let report = migrate_legacy_wallets_from_files(
            &default_store_path(),
            &mut *wallet,
            &mut *ledger,
        );
        if !report.imported.is_empty()
            || !report.replaced_pristine.is_empty()
            || !report.skipped_conflict.is_empty()
            || !report.skipped_corrupt.is_empty()
        {
            eprintln!(
                "[wallet-migrate] imported={} replaced_pristine={} skipped_conflict={:?} skipped_corrupt={:?} tx_ids={} pending={}",
                report.imported.len(),
                report.replaced_pristine.len(),
                report.skipped_conflict,
                report.skipped_corrupt,
                report.imported_tx_ids,
                report.imported_pending
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::escrow::TxLedger;
    use crate::tlmn_cmd::MemTlmnWallet;

    fn js_store(entries: &[(&str, &str)]) -> String {
        let mut map = serde_json::Map::new();
        for (k, v) in entries {
            map.insert(k.to_string(), serde_json::Value::String(v.to_string()));
        }
        serde_json::Value::Object(map).to_string()
    }

    fn js_user_record(uid: &str, coins: i64, games: u32) -> String {
        serde_json::json!({
            "userId": uid,
            "data": {
                "name": format!("Player {uid}"),
                "tlmn": {
                    "coins": coins,
                    "games": games,
                    "wins": 2,
                    "losses": 1,
                    "transactions": ["reserve:1:lock:u1", "sam-settle:1:u1"],
                    "pendingTransfers": []
                }
            }
        })
        .to_string()
    }

    #[test]
    fn so_du_cu_duoc_giu_khong_reset_100k() {
        let store = js_store(&[
            ("user:111", &js_user_record("111", 750_000, 12)),
            ("user:222", &js_user_record("222", 50_000, 3)),
        ]);
        let mut wallet = MemTlmnWallet::new();
        let mut ledger = TxLedger::new();
        let report = migrate_legacy_wallets(&store, &mut wallet, &mut ledger);
        assert_eq!(report.imported, vec!["111".to_string(), "222".to_string()]);
        assert_eq!(wallet.load("111").coins, 750_000);
        assert_eq!(wallet.load("111").games, 12);
        assert_eq!(wallet.load("222").coins, 50_000);
        // Tx cũ vào sổ để không áp dụng lại.
        assert!(ledger.contains("reserve:1:lock:u1"));
        // Chạy lại lần 2: không đổi gì (uid đã có → conflict, không nhập lại).
        let report2 = migrate_legacy_wallets(&store, &mut wallet, &mut ledger);
        assert!(report2.imported.is_empty() && report2.replaced_pristine.is_empty());
        assert_eq!(wallet.load("111").coins, 750_000);
    }

    #[test]
    fn vi_mac_dinh_nguyen_trang_duoc_thay_bang_vi_cu() {
        let store = js_store(&[("user:111", &js_user_record("111", 750_000, 12))]);
        let mut wallet = MemTlmnWallet::new();
        // Ví Rust đã có entry mặc định 100k do người chơi gõ /tlmn info
        // trước khi migrate chạy (đúng lỗi T8: về 100k).
        let _ = wallet.load("111");
        wallet.save("111", &TlmnWalletData::default());
        let mut ledger = TxLedger::new();
        let report = migrate_legacy_wallets(&store, &mut wallet, &mut ledger);
        assert_eq!(report.replaced_pristine, vec!["111".to_string()]);
        assert_eq!(wallet.load("111").coins, 750_000);
        assert_eq!(wallet.load("111").games, 12);
    }

    #[test]
    fn vi_rust_da_choi_that_thi_giu_khong_ghi_de() {
        let store = js_store(&[("user:111", &js_user_record("111", 750_000, 12))]);
        let mut wallet = MemTlmnWallet::new();
        let mut d = TlmnWalletData::default();
        d.coins = 130_000;
        d.games = 5;
        d.name = "An".to_string();
        wallet.save("111", &d);
        let mut ledger = TxLedger::new();
        let report = migrate_legacy_wallets(&store, &mut wallet, &mut ledger);
        assert_eq!(report.skipped_conflict, vec!["111".to_string()]);
        assert_eq!(wallet.load("111").coins, 130_000);
    }

    #[test]
    fn so_du_hong_bi_bo_qua_nhu_js_khoa_vi() {
        let bad = serde_json::json!({
            "userId": "999",
            "data": {"tlmn": {"coins": -5, "games": 1}}
        })
        .to_string();
        let store = js_store(&[("user:999", &bad)]);
        let mut wallet = MemTlmnWallet::new();
        let mut ledger = TxLedger::new();
        let report = migrate_legacy_wallets(&store, &mut wallet, &mut ledger);
        assert_eq!(report.skipped_corrupt, vec!["999".to_string()]);
        // load() mặc định 100k — nhưng đó là ví mới, không phải số dư JS.
        assert_eq!(wallet.load("999").coins, TLMN_DEFAULT_COINS);
        assert!(wallet.all().iter().all(|(uid, _)| uid != "999"));
    }

    #[test]
    fn dang_users_long_va_ban_ghi_object_truc_tiep_doc_duoc() {
        let store = serde_json::json!({
            "Users": {
                "555": {"userId": "555", "data": {"tlmn": {"coins": 200_000, "games": 0}}},
                "666": {"userId": "666", "data": {"tlmn": {"coins": 300_000}}}
            },
            "thread-1": {"prefix": "/"},
            "777": {"data": {"tlmn": {"coins": 400_000, "games": 7}}}
        })
        .to_string();
        let mut wallet = MemTlmnWallet::new();
        let mut ledger = TxLedger::new();
        let report = migrate_legacy_wallets(&store, &mut wallet, &mut ledger);
        assert_eq!(report.imported.len(), 3);
        assert_eq!(wallet.load("555").coins, 200_000);
        assert_eq!(wallet.load("666").coins, 300_000);
        assert_eq!(wallet.load("777").coins, 400_000);
        assert_eq!(wallet.load("777").games, 7);
    }

    #[test]
    fn file_store_thieu_thi_bao_cao_rong_khong_loi() {
        let mut wallet = MemTlmnWallet::new();
        let mut ledger = TxLedger::new();
        let report = migrate_legacy_wallets("", &mut wallet, &mut ledger);
        assert!(report.imported.is_empty());
        let report = migrate_legacy_wallets("khong phai json", &mut wallet, &mut ledger);
        assert!(report.imported.is_empty());
    }
}
