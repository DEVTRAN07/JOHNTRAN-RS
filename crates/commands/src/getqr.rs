//! /get qr — tạo mã QR từ chữ hoặc link (thẻ Canvas Aurora: QR đen
//! trên nền trắng vuông cân giữa, nội dung bên dưới — xem
//! `canvas::getqr`).
//!
//! | Quy tắc | Cách làm |
//! |---|
//! | Role 0 — mọi người trong nhóm đã bật bot đều dùng được | `GETQR_ROLE = 0`, không alias |
//! | Nhóm menu Utility (public) | `menu_group_by_name` map tên "get" -> "public" (xem admin.rs) |
//! | Bot thuần card Canvas | trả spec `"get-qr"` (renderer ở `canvas::getqr`), router vẽ qua `render_card_with_caption` |
//! | Tag + JOHNTRAN | lớp tag trung tâm ở listen.rs gắn lên caption, không tự chế tag riêng |
//! | Lệnh `get` chung 2 subcommand | `qr` (role 0, track này) + `dis` (role 2, worker khác đang code, kiểm tra quyền trong handler — registry `get` để role 0, xem ghi chú ở router) |
//! | Nội dung | tối đa 500 ký tự, mức sửa lỗi M, quiet zone 4 module (chuẩn QR) |

use serde_json::{Value, json};

/// Role /get qr: 0 — mọi người trong nhóm đã bật bot đều dùng được.
pub const GETQR_ROLE: u8 = 0;
/// /get qr không có alias (gọi qua subcommand `qr` của lệnh `get`).
pub const GETQR_ALIASES: &[&str] = &[];
/// Caption kèm thẻ (listen.rs gắn "@Tên\nJOHNTRAN\n" lên đầu).
pub const GETQR_CAPTION: &str = "📷 Quét mã QR để xem nội dung";
/// Câu fallback khi render lỗi (hiếm — chỉ khi tạo QR thất bại).
pub const GETQR_RENDER_FALLBACK: &str = "Không thể tạo mã QR lúc này, thử lại sau nhé.";
/// Hướng dẫn ngắn 1 dòng khi thiếu nội dung.
pub const GETQR_USAGE: &str = "Dùng: /get qr <chữ hoặc link> — tối đa 500 ký tự.";
/// Nội dung tối đa (ký tự) — theo `canvas::getqr::GETQR_MAX_CHARS`.
pub const GETQR_MAX_CHARS: usize = canvas::getqr::GETQR_MAX_CHARS;

/// Kiểm tra nội dung: rỗng → câu hướng dẫn; quá dài → câu lỗi 1 dòng.
/// Trả nội dung đã trim khi hợp lệ.
pub fn getqr_validate(content: &str) -> Result<String, String> {
    let content = content.trim();
    if content.is_empty() {
        return Err(GETQR_USAGE.to_string());
    }
    if content.chars().count() > GETQR_MAX_CHARS {
        return Err(format!(
            "Nội dung quá dài (tối đa {GETQR_MAX_CHARS} ký tự)."
        ));
    }
    Ok(content.to_string())
}

/// Spec JSON cho renderer `"get-qr"` (canvas vẽ theo spec).
pub fn getqr_spec(content: &str) -> Value {
    json!({"type": "get-qr", "content": content})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getqr_validate_rong_qua_dai_va_hop_le() {
        assert_eq!(getqr_validate("").unwrap_err(), GETQR_USAGE);
        assert_eq!(getqr_validate("   ").unwrap_err(), GETQR_USAGE);
        assert!(getqr_validate(&"a".repeat(GETQR_MAX_CHARS + 1)).is_err());
        assert_eq!(
            getqr_validate("  https://example.com  ").unwrap(),
            "https://example.com"
        );
    }

    #[test]
    fn getqr_spec_dung_type_va_noi_dung() {
        let spec = getqr_spec("hello");
        assert_eq!(spec["type"], "get-qr");
        assert_eq!(spec["content"], "hello");
        assert_eq!(GETQR_ROLE, 0);
        assert!(GETQR_ALIASES.is_empty());
    }
}
