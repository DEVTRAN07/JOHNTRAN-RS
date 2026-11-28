//! /add word — thêm từ cấm cho anti (xem `anti::extra_words`).
//!
//! | Quy tắc | Cách làm |
//! |---|
//! | Role 2 — chỉ admin bot (như /theme, /add theme) | router kiểm tra trước khi gọi |
//! | Từ/cụm nhiều từ | ghép toàn bộ arg bằng khoảng trắng (từ cấm khớp cả cụm, xem `find_bad_word`) |
//! | Hiển thị | thẻ Canvas `"add-word-result"` (từ vừa thêm + tổng số từ cấm); lỗi thì 1 dòng text ngắn |
//! | Lưu + hot-reload | overlay `data/anti_words_extra.json` + router tải lại observer đang chạy, không restart |
//! | Tag + JOHNTRAN | lớp tag trung tâm ở listen.rs gắn lên caption, không tự chế tag riêng |

use serde_json::{Value, json};

/// Quyền /add word: 2 — chỉ admin bot.
pub const ADD_WORD_ROLE: u8 = 2;
/// /add word không có alias (lệnh mới, theo mẫu /add theme).
pub const ADD_WORD_ALIASES: &[&str] = &[];
/// Hướng dẫn ngắn 1 dòng khi gõ sai cú pháp.
pub const ADD_WORD_USAGE: &str = "Dùng /add word <từ> để thêm từ cấm. Vd: /add word <từ>.";
/// Câu fallback khi render thẻ lỗi.
pub const ADD_WORD_RENDER_FALLBACK: &str = "Đã thêm từ cấm nhưng không tạo được thẻ xác nhận.";
/// Caption kèm thẻ xác nhận (listen.rs gắn "@Tên\nJOHNTRAN\n" lên đầu).
pub const ADD_WORD_CAPTION: &str = "🚫 Đã thêm từ cấm cho Anti";

/// Ghép các arg thành 1 từ/cụm (cho phép cụm nhiều từ, vd "đồ ngu") —
/// từ cấm khớp cả cụm (xem `find_bad_word`). Trả Err kèm hướng dẫn khi
/// không có arg nào.
pub fn parse_word_arg(args: &[String]) -> Result<String, String> {
    let word = args.join(" ").trim().to_string();
    if word.is_empty() {
        Err(ADD_WORD_USAGE.to_string())
    } else {
        Ok(word)
    }
}

/// Spec JSON cho renderer `"add-word-result"` — `word` là từ admin gõ
/// (hiển thị nguyên văn), `total` là tổng số từ cấm sau khi thêm.
pub fn add_word_spec(word: &str, total: usize) -> Value {
    json!({
        "type": "add-word-result",
        "word": word,
        "total": total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_word_arg_ghep_cum_va_bao_loi() {
        assert_eq!(ADD_WORD_ROLE, 2);
        assert!(ADD_WORD_ALIASES.is_empty());
        assert!(parse_word_arg(&[]).is_err());
        assert!(parse_word_arg(&["   ".to_string()]).is_err());
        assert_eq!(
            parse_word_arg(&["đồ".to_string(), "ngu".to_string()]).unwrap(),
            "đồ ngu"
        );
        assert_eq!(
            parse_word_arg(&["  fuck  ".to_string()]).unwrap(),
            "fuck"
        );
    }

    #[test]
    fn add_word_spec_dung_type() {
        let spec = add_word_spec("đồ ngu", 12);
        assert_eq!(spec["type"], "add-word-result");
        assert_eq!(spec["word"], "đồ ngu");
        assert_eq!(spec["total"], 12);
    }
}
