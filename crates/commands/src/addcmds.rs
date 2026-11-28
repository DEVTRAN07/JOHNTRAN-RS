//! Lệnh `/add gif` — thêm URL GIF riêng vào kho autosend.
//!
//! Lệnh `add` có nhiều subcommand (theme/gif/word) do các worker khác nhau
//! xây song song; file này chỉ chứa subcommand `gif`. Router arm `"add"`
//! định tuyến theo subcommand; coordinator gộp các arm khi đẩy.

use crate::autocmds::{add_extra_autosend_gif, load_base_autosend_gifs, ADD_GIF_MAX_BYTES};
use crate::newcmds::is_gif_bytes;
use serde_json::{json, Value};
use std::path::PathBuf;

/// Hướng dẫn khi gõ sai cú pháp (1 dòng text ngắn).
pub const ADD_USAGE: &str =
    "Dùng: /add gif <url> — vd: /add gif https://i.imgur.com/xxx.gif";
pub const ADD_GIF_USAGE: &str =
    "Dùng: /add gif <url> — vd: /add gif https://i.imgur.com/xxx.gif";

/// Kết quả của `/add gif`: text ngắn (lỗi/trùng/sai cú pháp) hoặc thẻ
/// Canvas xác nhận kèm file GIF tạm làm ảnh preview.
pub enum AddGifOutcome {
    Text(String),
    Card {
        spec: Value,
        caption: String,
        preview: PathBuf,
    },
}

/// Chạy `/add gif <url>`: kiểm tra URL (http/https), tải thử (tối đa 8 MB)
/// và bắt buộc là GIF thật (magic GIF87a/GIF89a), rồi ghi vào overlay
/// `data/autosend_gifs_extra.json`. Trả thẻ media-card xác nhận khi thêm
/// mới; trùng hoặc lỗi thì trả 1 dòng text ngắn.
pub async fn run_add_gif(http: &reqwest::Client, args: &[String]) -> AddGifOutcome {
    let Some(url) = args.first().map(|s| s.trim().to_string()) else {
        return AddGifOutcome::Text(ADD_GIF_USAGE.to_string());
    };
    if url.is_empty() {
        return AddGifOutcome::Text(ADD_GIF_USAGE.to_string());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return AddGifOutcome::Text(
            "Link phải bắt đầu bằng http:// hoặc https://.".to_string(),
        );
    }
    // Tải thử: download_to_temp cap 8 MB + timeout 15s; lỗi đã là câu
    // ngắn tiếng Việt (HTTP khác 2xx / rỗng / không phải ảnh).
    let preview = match crate::newcmds::download_to_temp(
        http,
        &url,
        "addgif",
        ADD_GIF_MAX_BYTES,
        None,
    )
    .await
    {
        Ok(p) => p,
        Err(e) => return AddGifOutcome::Text(e),
    };
    let bytes = std::fs::read(&preview).unwrap_or_default();
    if !is_gif_bytes(&bytes) {
        let _ = std::fs::remove_file(&preview);
        return AddGifOutcome::Text(
            "Link không phải ảnh GIF (chỉ nhận file GIF động).".to_string(),
        );
    }
    match add_extra_autosend_gif(&url) {
        Ok((true, total)) => {
            let base = load_base_autosend_gifs().len();
            let extra = total.saturating_sub(base);
            let short_url = if url.chars().count() > 80 {
                format!("{}…", url.chars().take(80).collect::<String>())
            } else {
                url.clone()
            };
            let spec = json!({
                "type": "media-card",
                "title": "✅ Đã thêm GIF vào kho autosend",
                "subtitle": short_url,
                "imagePath": preview.to_string_lossy().to_string(),
                "source": "AUTOSEND",
                "footer": format!("Tổng: {total} GIF • Gõ /autosend test để xem GIF mới"),
            });
            let caption = format!(
                "✅ Đã thêm GIF vào kho autosend.\n📦 Tổng: {total} GIF ({base} gốc + {extra} thêm)."
            );
            AddGifOutcome::Card {
                spec,
                caption,
                preview,
            }
        }
        Ok((false, total)) => {
            let _ = std::fs::remove_file(&preview);
            AddGifOutcome::Text(format!("GIF này đã có trong kho rồi (tổng {total} GIF)."))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&preview);
            AddGifOutcome::Text(e)
        }
    }
}
