//! /mybank — hiện mã QR ngân hàng của chủ bot để mọi người quét chuyển
//! khoản (thẻ Canvas dọc: nền theo mẫu + QR BIDV ghép lên bảng trắng,
//! kèm tên NH / chủ TK / STK hiển thị — ảnh nhúng base64 trong
//! `canvas::mybank_assets`, không còn file ảnh trong repo).
//!
//! | Quy tắc | Cách làm |
//! |---|
//! | Role 0 — mọi người trong nhóm đã bật bot đều dùng được | `MYBANK_ROLE = 0`, không alias |
//! | Nhóm menu Utility (public) | `menu_group_by_name` map tên "mybank" -> "public" (xem admin.rs) |
//! | Bot thuần card Canvas | trả spec `"mybank"` (renderer ở `canvas::mybank`), router vẽ qua `render_card_with_caption` |
//! | Tag + JOHNTRAN | lớp tag trung tâm ở listen.rs gắn lên caption, không tự chế tag riêng |
//! | Thông tin NH/chủ TK | decode từ payload QR thật (EMVCo TLV), KHÔNG đoán mò — decode lỗi thì thẻ chỉ có QR |
//! | STK hiển thị | `canvas::mybank::MYBANK_DISPLAY_CODE` ("8886017694", số thật do user cung cấp) — thay cho số decode từ payload; ảnh QR giữ nguyên |
//! | Mẫu nền | `/mybank <1-3>` đổi mẫu (chỉ admin bot role 2 + QTV nhóm, router kiểm tra); `/mybank` trần vẽ theo mẫu đang chọn; lựa chọn lưu CHUNG 1 file `data/mybank/template.json` (mẫu là gu của chủ thẻ nên dùng chung mọi nhóm, khác /style lưu theo nhóm) |

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Role /mybank: 0 — mọi người trong nhóm đã bật bot đều dùng được.
pub const MYBANK_ROLE: u8 = 0;
/// /mybank không có alias.
pub const MYBANK_ALIASES: &[&str] = &[];
/// Caption kèm thẻ (listen.rs gắn "@Tên\nJOHNTRAN\n" lên đầu).
pub const MYBANK_CAPTION: &str = "💳 Quét mã QR để chuyển khoản";
/// Câu fallback khi render lỗi (hiếm — chỉ khi decode asset nhúng lỗi).
pub const MYBANK_RENDER_FALLBACK: &str = "Không thể tạo thẻ ngân hàng lúc này, thử lại sau nhé.";
/// Hướng dẫn ngắn 1 dòng khi gõ sai cú pháp (số mẫu sai).
pub const MYBANK_USAGE: &str = "Dùng /mybank để xem thẻ. Đổi mẫu: /mybank 1-3.";
/// Số mẫu nền (theo canvas).
pub const MYBANK_TEMPLATE_COUNT: u8 = canvas::mybank::MYBANK_TEMPLATE_COUNT;

/// Spec JSON cho renderer `"mybank"` (mẫu mặc định 1 — asset cố định).
pub fn mybank_spec() -> Value {
    canvas::mybank::mybank_spec()
}

/// Spec JSON với mẫu nền cho trước.
pub fn mybank_spec_for(template: u8) -> Value {
    canvas::mybank::mybank_spec_for(template)
}

// ── Lựa chọn mẫu (lưu chung 1 file) ──────────────────────────────────────

/// Tìm thư mục `data/mybank/` — biến môi trường `JT_MYBANK_TEMPLATE_DIR`/
/// `MYBANK_TEMPLATE_DIR` trước, rồi đi ngược từ thư mục làm việc (tối đa
/// 8 cấp) tìm thư mục `data/mybank/` có sẵn; không thấy thì dùng
/// `<cwd>/data/mybank` (ghi lựa chọn sẽ tạo thư mục này). Cùng mẫu với
/// `style_dir` của /style (nhưng lưu CHUNG, không theo nhóm).
pub fn mybank_template_dir() -> PathBuf {
    if let Ok(d) = std::env::var("JT_MYBANK_TEMPLATE_DIR")
        .or_else(|_| std::env::var("MYBANK_TEMPLATE_DIR"))
    {
        let d = d.trim();
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..8 {
        let cand = dir.join("data").join("mybank");
        if cand.is_dir() {
            return cand;
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
        .join("mybank")
}

fn template_file(dir: &Path) -> PathBuf {
    dir.join("template.json")
}

/// Đọc mẫu đang chọn — file thiếu/hỏng/số ngoài khoảng -> mẫu mặc định 1.
pub fn load_mybank_template(dir: &Path) -> u8 {
    let raw = match std::fs::read_to_string(template_file(dir)) {
        Ok(t) => t,
        Err(_) => return canvas::mybank::DEFAULT_MYBANK_TEMPLATE,
    };
    let v: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return canvas::mybank::DEFAULT_MYBANK_TEMPLATE,
    };
    v.get("template")
        .and_then(|x| x.as_u64())
        .map(|n| canvas::mybank::clamp_mybank_template(n as u8))
        .unwrap_or(canvas::mybank::DEFAULT_MYBANK_TEMPLATE)
}

/// Đọc mẫu đang chọn trong thư mục mặc định.
pub fn load_mybank_template_default() -> u8 {
    load_mybank_template(&mybank_template_dir())
}

/// Ghi mẫu đang chọn (atom: file tạm + rename, như `write_selection`
/// của theme). Lỗi ghi trả câu lỗi để lệnh báo lại.
pub fn save_mybank_template(dir: &Path, template: u8) -> Result<(), String> {
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(format!("Không thể lưu mẫu mybank: {e}"));
    }
    let template = canvas::mybank::clamp_mybank_template(template);
    let path = template_file(dir);
    let tmp_path = dir.join(format!("template.{}.tmp", std::process::id()));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = json!({
        "template": template,
        "updatedAt": now,
    });
    let write_result = (|| -> std::io::Result<()> {
        std::fs::write(
            &tmp_path,
            serde_json::to_string_pretty(&body).unwrap_or_else(|_| "{}".to_string()),
        )?;
        std::fs::rename(&tmp_path, &path)?;
        Ok(())
    })();
    match write_result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(format!("Không thể lưu mẫu mybank: {e}"))
        }
    }
}

/// Ghi mẫu đang chọn vào thư mục mặc định.
pub fn save_mybank_template_default(template: u8) -> Result<(), String> {
    save_mybank_template(&mybank_template_dir(), template)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fresh_template_dir() -> PathBuf {
        let n = TEST_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("jt-mybank-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        dir
    }

    #[test]
    fn mybank_spec_dung_type() {
        assert_eq!(mybank_spec()["type"], "mybank");
        assert_eq!(MYBANK_ROLE, 0);
        assert!(MYBANK_ALIASES.is_empty());
    }

    #[test]
    fn mybank_spec_for_ghi_dung_mau() {
        assert_eq!(mybank_spec_for(3)["template"], 3);
        assert_eq!(mybank_spec_for(9)["template"], 1);
    }

    #[test]
    fn template_luu_doc_tron_1_file() {
        let dir = fresh_template_dir();
        assert_eq!(load_mybank_template(&dir), 1, "chưa có file -> mẫu 1");
        save_mybank_template(&dir, 3).expect("ghi được");
        assert_eq!(load_mybank_template(&dir), 3);
        save_mybank_template(&dir, 9).expect("ghi được (số lạ kẹp về 1)");
        assert_eq!(load_mybank_template(&dir), 1);
        std::fs::write(template_file(&dir), "{hong").unwrap();
        assert_eq!(load_mybank_template(&dir), 1, "file hỏng -> mẫu 1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
