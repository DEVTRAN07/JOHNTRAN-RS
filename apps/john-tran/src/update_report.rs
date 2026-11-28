//! Báo cáo kết quả cập nhật khi bot khởi động lại — port JS
//! `core/runtime/updateReport.js` (`formatUpdateReport` +
//! `readPendingResult`) và khớp shape result của supervisor
//! (`apps/john-tran-supervisor/src/lib.rs`, `UpdateResult`).
//!
//! Luồng /update đầy đủ:
//! 1. Lệnh `/update` (router) ghi `data/update-request.json` rồi thoát
//!    code 3.
//! 2. Supervisor (`john-tran-supervisor`) git pull (+ build lại nếu
//!    code đổi), ghi `data/update-result.json` đúng shape JS
//!    `completeUpdate`, rồi khởi động lại bot.
//! 3. **File này (bước còn thiếu):** bot khởi động, đọc result, format
//!    báo cáo đúng từng dòng JS, trả về để gửi về nhóm, rồi xóa file.
//!
//! File này KHÔNG gửi tin Zalo — chỉ đọc + format + trả dữ liệu.
//! Nó cũng không tự gọi lúc khởi động: điểm tích hợp ở `main.rs`
//! (xem cuối file).
//!
//! Khác biệt có chủ ý so với JS:
//! - JS tách riêng `readPendingResult` (chỉ đọc) và `clearPendingResult`
//!   (xóa theo id). Hàm `read_pending_update_report` ở đây gộp cả hai:
//!   đọc thành công thì xóa file luôn (theo đúng yêu cầu task), để
//!   bot không báo trùng ở lần khởi động sau.
//! - `String.slice(0, n)` của JS đếm theo đơn vị UTF-16, còn
//!   `first_n_chars` đếm theo char (code point). Với text ASCII (lỗi
//!   git, tên file...) hai cách giống hệt nhau; chỉ khác khi lỗi chứa
//!   emoji hoặc ký tự ngoài BMP.
//! - `threadType`/`completedAt`/`changedFiles` chấp nhận cả số lẫn
//!   chuỗi số (JS lỏng kiểu; supervisor luôn ghi số).

use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// File kết quả cập nhật mà supervisor ghi (JS `getFiles().resultFile`).
pub const RESULT_FILE: &str = "data/update-result.json";
/// Kết quả quá 24h thì bỏ (JS `RESULT_TTL_MS = 24 * 60 * 60 * 1000`).
pub const RESULT_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// Tên bot mặc định khi field `botName` vắng/trống (JS dùng `"main"`).
const DEFAULT_BOT_NAME: &str = "main";

// ---------------------------------------------------------------------------
// Kiểu dữ liệu — khớp 100% shape supervisor ghi (JS `completeUpdate`)
// ---------------------------------------------------------------------------

/// Kết quả cập nhật trong `data/update-result.json`.
/// Field giữ đúng tên/shape JS (botName, threadId, threadType...).
/// Mọi field đều có default + chấp nhận số/chuỗi lỏng kiểu ở các
/// field số, để file viết tay hoặc file cũ vẫn đọc được khi có thể.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "botName", default)]
    pub bot_name: String,
    #[serde(rename = "threadId", default, deserialize_with = "de_string_or_number")]
    pub thread_id: String,
    #[serde(rename = "threadType", default, deserialize_with = "de_i64_or_string")]
    pub thread_type: i64,
    #[serde(rename = "createdAt", default, deserialize_with = "de_u64_or_string")]
    pub created_at: u64,
    /// "success" | "failed"
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub updated: bool,
    #[serde(rename = "oldSha", default)]
    pub old_sha: String,
    #[serde(rename = "newSha", default)]
    pub new_sha: String,
    #[serde(rename = "changedFiles", default, deserialize_with = "de_usize_nonneg")]
    pub changed_files: usize,
    /// Lỗi (supervisor đã cắt tối đa 700 ký tự khi ghi).
    #[serde(default)]
    pub error: String,
    /// Ghi chú thêm của supervisor (vd đã tự bỏ thay đổi local ở
    /// Cargo.lock trước khi pull). Field mới ngoài shape JS — có
    /// default để file kết quả cũ (không có field) vẫn đọc được.
    #[serde(default)]
    pub note: String,
    #[serde(rename = "completedAt", default, deserialize_with = "de_u64_or_string")]
    pub completed_at: u64,
}

/// Báo cáo đã sẵn sàng gửi về nhóm: nơi gửi + nội dung.
/// `thread_type`: 0 = chat riêng, 1 = nhóm (như Zalo API).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUpdateReport {
    pub thread_id: String,
    pub thread_type: i64,
    pub text: String,
}

pub fn result_path(repo_dir: &Path) -> PathBuf {
    repo_dir.join(RESULT_FILE)
}

/// Mili-giây hiện tại (epoch Unix).
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Deserializer lỏng kiểu (JS không ép kiểu chặt)
// ---------------------------------------------------------------------------

fn de_string_or_number<'de, D>(d: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

fn value_to_i64(v: &serde_json::Value) -> i64 {
    match v {
        serde_json::Value::Number(n) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().map(|f| f as i64).unwrap_or(0)),
        serde_json::Value::String(s) => s.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0),
        _ => 0,
    }
}

fn de_i64_or_string<'de, D>(d: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(value_to_i64(&serde_json::Value::deserialize(d)?))
}

fn value_to_u64(v: &serde_json::Value) -> u64 {
    match v {
        serde_json::Value::Number(n) => n
            .as_u64()
            .unwrap_or_else(|| n.as_f64().map(|f| f.max(0.0) as u64).unwrap_or(0)),
        serde_json::Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map(|f| f.max(0.0) as u64)
            .unwrap_or(0),
        _ => 0,
    }
}

fn de_u64_or_string<'de, D>(d: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(value_to_u64(&serde_json::Value::deserialize(d)?))
}

fn de_usize_nonneg<'de, D>(d: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    // Khớp JS `Math.max(0, Number(changedFiles) || 0)`: số âm → 0.
    Ok(value_to_u64(&serde_json::Value::deserialize(d)?) as usize)
}

// ---------------------------------------------------------------------------
// Format — port y hệt JS `formatUpdateReport`
// ---------------------------------------------------------------------------

/// Rút gọn SHA còn 7 ký tự đầu; rỗng/sai định dạng → "unknown".
/// JS: `/^[a-f0-9]{7,40}$/i` thì lấy 7 ký tự đầu, còn lại "unknown".
pub fn short_commit(value: &str) -> String {
    let hash = value.trim();
    if (7..=40).contains(&hash.len()) && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        hash[..7].to_string()
    } else {
        "unknown".to_string()
    }
}

/// Lấy tối đa `n` ký tự đầu (xem ghi chú UTF-16 ở đầu file).
fn first_n_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Port JS `formatUpdateReport(report)` — từng dòng, kể cả thứ tự.
pub fn format_update_report(report: &UpdateResult) -> String {
    let old_commit = short_commit(&report.old_sha);
    // JS: `shortCommit(report.newSha || report.oldSha)` — newSha rỗng
    // thì dùng oldSha.
    let new_commit = short_commit(if report.new_sha.is_empty() {
        &report.old_sha
    } else {
        &report.new_sha
    });

    if report.status != "success" {
        let reason = if report.error.is_empty() {
            "Updater không hoàn tất.".to_string()
        } else {
            format!("Lý do: {}", first_n_chars(&report.error, 450))
        };
        let mut lines = vec![
            "❌ CẬP NHẬT JOHNTRAN-RS THẤT BẠI".to_string(),
            format!("Phiên bản đang chạy: {new_commit}"),
            reason,
            "Bot giữ nguyên mã nguồn hiện tại.".to_string(),
        ];
        append_note(&mut lines, report);
        return lines.join("\n");
    }

    if !report.updated {
        let mut lines = vec![
            "✅ JOHNTRAN-RS ĐÃ Ở BẢN MỚI NHẤT".to_string(),
            format!("Phiên bản hiện tại: {new_commit}"),
            "Đã đồng bộ với GitHub main, không có commit mới.".to_string(),
        ];
        append_note(&mut lines, report);
        return lines.join("\n");
    }

    let mut lines = vec![
        "✅ CẬP NHẬT JOHNTRAN-RS THÀNH CÔNG".to_string(),
        format!("Phiên bản cũ: {old_commit}"),
        format!("Phiên bản mới: {new_commit}"),
        format!("Số file thay đổi: {}", report.changed_files),
        "Bot đã khởi động lại bằng mã nguồn mới.".to_string(),
    ];
    append_note(&mut lines, report);
    lines.join("\n")
}

/// Thêm dòng ghi chú của supervisor vào cuối báo cáo (nếu có).
/// Ghi chú rỗng → không thêm dòng, báo cáo giữ y hệt JS cũ.
fn append_note(lines: &mut Vec<String>, report: &UpdateResult) {
    let note = report.note.trim();
    if !note.is_empty() {
        lines.push(format!("Ghi chú: {}", first_n_chars(note, 300)));
    }
}

// ---------------------------------------------------------------------------
// Đọc kết quả chờ báo cáo — port JS `readPendingResult`
// ---------------------------------------------------------------------------

/// Đọc `data/update-result.json` khi bot khởi động, kiểm tra như JS
/// `readPendingResult` rồi format sẵn text để gửi về nhóm.
///
/// Trả `None` (và KHÔNG xóa file) khi: file không có, JSON hỏng,
/// `botName` không khớp, `completedAt` quá 24h, hoặc `threadId` trống
/// (không biết gửi đi đâu).
///
/// Trả `Some` khi đọc + validate thành công — lúc này file đã bị xóa
/// để lần khởi động sau không báo trùng. Xóa lỗi thì bỏ qua (lần sau
/// đọc lại và báo lại — còn hơn mất báo cáo).
pub fn read_pending_update_report(repo_dir: &Path, bot_name: &str) -> Option<PendingUpdateReport> {
    let path = result_path(repo_dir);
    let text = std::fs::read_to_string(&path).ok()?;
    let report: UpdateResult = serde_json::from_str(&text).ok()?;

    // JS: `String(report.botName || "main") !== String(botName || "main")`
    // thì bỏ.
    let want = if bot_name.trim().is_empty() {
        DEFAULT_BOT_NAME
    } else {
        bot_name.trim()
    };
    let got = if report.bot_name.trim().is_empty() {
        DEFAULT_BOT_NAME
    } else {
        report.bot_name.trim()
    };
    if got != want {
        return None;
    }
    // JS: `completedAt` không hợp lệ hoặc quá RESULT_TTL_MS thì bỏ.
    // completedAt = 0 (thiếu) → quá hạn → bỏ, giống JS (NaN → bỏ).
    // completedAt ở tương lai → hiệu saturate về 0 → còn hạn, giống JS.
    if now_millis().saturating_sub(report.completed_at) > RESULT_TTL_MS {
        return None;
    }
    if report.thread_id.trim().is_empty() {
        return None;
    }

    let text = format_update_report(&report);
    let _ = std::fs::remove_file(&path);
    Some(PendingUpdateReport {
        thread_id: report.thread_id,
        thread_type: report.thread_type,
        text,
    })
}

// ---------------------------------------------------------------------------
// Điểm tích hợp (dành cho worker nối main.rs — KHÔNG tự sửa main.rs)
// ---------------------------------------------------------------------------
// Trong `apps/john-tran/src/main.rs`:
//   1. Thêm `mod update_report;` cạnh `mod health; mod listen;`.
//   2. Sau khi login thành công và `router.set_bot(...)` (bot đã sẵn
//      sàng gửi tin), gọi:
//          let repo_dir = std::env::current_dir()
//              .unwrap_or_else(|_| PathBuf::from("."));
//          if let Some(report) = update_report::read_pending_update_report(
//              &repo_dir, &cfg.name_bot,
//          ) {
//              // Best-effort: gửi lỗi thì chỉ log, không làm hỏng boot.
//              if let Err(e) = bot.send_message(
//                  &report.thread_id, &report.text, report.thread_type == 1,
//              ).await {
//                  println!("[update] Không gửi được báo cáo cập nhật: {e}");
//              }
//          }
//      `cfg.name_bot` là tên bot trong config.toml; trống thì hàm tự
//      dùng "main" như JS. `thread_type == 1` = nhóm, `== 0` = riêng.
//      Gọi TRƯỚC `listen::serve(...)` để báo cáo gửi ngay khi bot lên,
//      không đợi tin nhắn đầu tiên.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "updrep-test-{}-{}-{}",
            std::process::id(),
            n,
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        dir
    }

    fn sample_result() -> UpdateResult {
        UpdateResult {
            id: "req-1".to_string(),
            bot_name: "JohnTran Bot".to_string(),
            thread_id: "123".to_string(),
            thread_type: 1,
            created_at: 1_700_000_000_000,
            status: "success".to_string(),
            updated: true,
            old_sha: "a".repeat(40),
            new_sha: "b".repeat(40),
            changed_files: 3,
            error: String::new(),
            note: String::new(),
            completed_at: now_millis(),
        }
    }

    fn write_result(dir: &Path, text: &str) {
        std::fs::write(result_path(dir), text).unwrap();
    }

    #[test]
    fn short_commit_cases() {
        assert_eq!(short_commit(&"abcdef1234567890".to_string()), "abcdef1");
        assert_eq!(short_commit("ABCDEF1234567890"), "ABCDEF1"); // JS regex /i nhưng slice giữ nguyên case
        assert_eq!(short_commit("abcdef1"), "abcdef1"); // đúng 7 ký tự
        assert_eq!(short_commit("abc"), "unknown"); // quá ngắn
        assert_eq!(short_commit(""), "unknown");
        assert_eq!(short_commit("xyz"), "unknown"); // không phải hex
        assert_eq!(short_commit("  abcdef1234567890  "), "abcdef1"); // trim
    }

    #[test]
    fn format_thanh_cong_giong_js() {
        let r = sample_result();
        assert_eq!(
            format_update_report(&r),
            "✅ CẬP NHẬT JOHNTRAN-RS THÀNH CÔNG\n\
             Phiên bản cũ: aaaaaaa\n\
             Phiên bản mới: bbbbbbb\n\
             Số file thay đổi: 3\n\
             Bot đã khởi động lại bằng mã nguồn mới."
        );
    }

    #[test]
    fn format_khong_co_thay_doi_giong_js() {
        let mut r = sample_result();
        r.updated = false;
        assert_eq!(
            format_update_report(&r),
            "✅ JOHNTRAN-RS ĐÃ Ở BẢN MỚI NHẤT\n\
             Phiên bản hiện tại: bbbbbbb\n\
             Đã đồng bộ với GitHub main, không có commit mới."
        );
    }

    #[test]
    fn format_that_bai_co_loi_giong_js() {
        let mut r = sample_result();
        r.status = "failed".to_string();
        r.updated = false;
        r.error = "git pull thất bại".to_string();
        assert_eq!(
            format_update_report(&r),
            "❌ CẬP NHẬT JOHNTRAN-RS THẤT BẠI\n\
             Phiên bản đang chạy: bbbbbbb\n\
             Lý do: git pull thất bại\n\
             Bot giữ nguyên mã nguồn hiện tại."
        );
    }

    #[test]
    fn format_that_bai_khong_loi_giong_js() {
        let mut r = sample_result();
        r.status = "failed".to_string();
        r.error = String::new();
        assert_eq!(
            format_update_report(&r),
            "❌ CẬP NHẬT JOHNTRAN-RS THẤT BẠI\n\
             Phiên bản đang chạy: bbbbbbb\n\
             Updater không hoàn tất.\n\
             Bot giữ nguyên mã nguồn hiện tại."
        );
    }

    #[test]
    fn format_new_sha_rong_thi_dung_old_sha() {
        let mut r = sample_result();
        r.new_sha = String::new();
        let text = format_update_report(&r);
        assert!(text.contains("Phiên bản mới: aaaaaaa"));
        // oldSha không hợp lệ → "unknown" cả 2 chỗ.
        r.old_sha = "xyz".to_string();
        let text = format_update_report(&r);
        assert!(text.contains("Phiên bản cũ: unknown"));
        assert!(text.contains("Phiên bản mới: unknown"));
    }

    #[test]
    fn format_co_ghi_chu_thi_them_dong_ghi_chu() {
        // Supervisor tự bỏ Cargo.lock bẩn → ghi chú phải hiện cuối báo cáo.
        let mut r = sample_result();
        r.note = "Đã tự bỏ thay đổi local ở Cargo.lock (do cargo sửa lúc build) rồi kéo code mới."
            .to_string();
        let text = format_update_report(&r);
        assert!(text.ends_with(
            "Ghi chú: Đã tự bỏ thay đổi local ở Cargo.lock (do cargo sửa lúc build) rồi kéo code mới."
        ));
        // Không có ghi chú → báo cáo giữ y hệt cũ, không thêm dòng.
        let r = sample_result();
        assert!(!format_update_report(&r).contains("Ghi chú:"));
    }

    #[test]
    fn format_loi_dai_cat_450_ky_tu() {
        let mut r = sample_result();
        r.status = "failed".to_string();
        r.error = "x".repeat(600);
        let text = format_update_report(&r);
        let reason = text.lines().nth(2).unwrap();
        assert_eq!(reason.len(), "Lý do: ".len() + 450);
    }

    #[test]
    fn roundtrip_doc_roi_xoa_file() {
        let dir = test_dir("roundtrip");
        let r = sample_result();
        write_result(&dir, &serde_json::to_string_pretty(&r).unwrap());
        let got = read_pending_update_report(&dir, "JohnTran Bot").unwrap();
        assert_eq!(got.thread_id, "123");
        assert_eq!(got.thread_type, 1);
        assert_eq!(got.text, format_update_report(&r));
        // Đọc thành công → file đã bị xóa.
        assert!(!result_path(&dir).exists());
        // Đọc lại → None (không báo trùng).
        assert!(read_pending_update_report(&dir, "JohnTran Bot").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_hong_tra_none_va_khong_xoa() {
        let dir = test_dir("corrupt");
        write_result(&dir, "{ khong phai json");
        assert!(read_pending_update_report(&dir, "JohnTran Bot").is_none());
        assert!(result_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn khong_co_file_tra_none() {
        let dir = test_dir("nofile");
        assert!(read_pending_update_report(&dir, "JohnTran Bot").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn het_han_24h_tra_none_va_khong_xoa() {
        let dir = test_dir("expired");
        let mut r = sample_result();
        r.completed_at = now_millis() - 25 * 60 * 60 * 1000; // 25h trước
        write_result(&dir, &serde_json::to_string_pretty(&r).unwrap());
        assert!(read_pending_update_report(&dir, "JohnTran Bot").is_none());
        assert!(result_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai_bot_name_tra_none() {
        let dir = test_dir("wrongbot");
        let r = sample_result(); // botName "JohnTran Bot"
        write_result(&dir, &serde_json::to_string_pretty(&r).unwrap());
        assert!(read_pending_update_report(&dir, "Bot Khac").is_none());
        assert!(result_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_id_trong_tra_none() {
        let dir = test_dir("nothread");
        let mut r = sample_result();
        r.thread_id = String::new();
        write_result(&dir, &serde_json::to_string_pretty(&r).unwrap());
        assert!(read_pending_update_report(&dir, "JohnTran Bot").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_type_dang_chuoi_van_doc_duoc() {
        let dir = test_dir("strtype");
        let json = serde_json::json!({
            "id": "req-2",
            "botName": "JohnTran Bot",
            "threadId": "456",
            "threadType": "1",
            "createdAt": 1_700_000_000_000u64,
            "status": "success",
            "updated": false,
            "oldSha": "c".repeat(40),
            "newSha": "c".repeat(40),
            "changedFiles": 0,
            "error": "",
            "completedAt": now_millis(),
        });
        write_result(&dir, &serde_json::to_string_pretty(&json).unwrap());
        let got = read_pending_update_report(&dir, "JohnTran Bot").unwrap();
        assert_eq!(got.thread_id, "456");
        assert_eq!(got.thread_type, 1);
        assert!(got.text.contains("ĐÃ Ở BẢN MỚI NHẤT"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changed_files_am_ve_0() {
        let json = serde_json::json!({ "changedFiles": -5 });
        let r: UpdateResult = serde_json::from_value(json).unwrap();
        assert_eq!(r.changed_files, 0);
    }
}
