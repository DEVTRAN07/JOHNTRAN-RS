//! Điểm vào web cho 5 game — DESIGN.md §2/§2c.
//!
//! Bản gộp: nền sam-b (đầy đủ nhất: entry tập trung + guard tắt game)
//! + mint_named để token mang tên người chơi (caro/tlmn dùng tên này)
//! + alias `render_event_card_to_temp` / `render_spec_to_temp` cho
//! panel và code tt-a cũ.
//!
//! Gọi lệnh game trong Zalo → bot trả 2 tin độc lập, theo thứ tự:
//! (1) card Canvas entry (ảnh bìa/hub game, KHÔNG chứa link — spec và
//! caption không có URL); (2) tin text riêng chứa link Funnel (URL trần
//! để Zalo render link preview như chia sẻ bài viết).
//! Card + link đi chung trong 1 `CmdReply::AttachmentWithFollowupText`;
//! `listen.rs` gửi card trước rồi mới gửi tin link (thứ tự chắc chắn).
//! Render lỗi → chỉ gửi tin link dạng text (link vẫn tới tay người chơi).

use crate::{CmdCtx, CmdReply};
use std::sync::{Mutex, MutexGuard};

/// Tiêu đề card theo game.
pub fn game_title(game: &str) -> &'static str {
    match game {
        "tt" => "PHI THĂNG TIÊN GIỚI",
        "caro" => "CARO",
        "tlmn" => "TIẾN LÊN MIỀN NAM",
        "noitu" => "NỐI TỪ",
        "sam" => "SÂM LỐC",
        _ => "GAME",
    }
}

/// Nhãn ngắn dùng trong tin link (vd "Chơi Sâm Lốc tại đây:").
pub fn game_label(game: &str) -> &'static str {
    match game {
        "tt" => "Tu Tiên",
        "caro" => "Caro",
        "tlmn" => "Tiến Lên Miền Nam",
        "noitu" => "Nối Từ",
        "sam" => "Sâm Lốc",
        _ => "Game",
    }
}

/// Dòng luật nhanh trên card entry (không chứa link).
fn game_rules(game: &str) -> &'static [&'static str] {
    match game {
        "tt" => &[
            "Tu luyện, độ kiếp, săn boss, đấu tông môn.",
            "Cấp, linh thạch và đồ giữ nguyên như trong nhóm.",
        ],
        "caro" => &[
            "Bàn 16×16, 5 quân liên tiếp thắng.",
            "Mỗi lượt 60 giây — tới lượt bạn sẽ được báo.",
        ],
        "tlmn" => &[
            "2–4 người, 13 lá mỗi người.",
            "Chặt 2, ba đôi thông, tứ quý — như trong nhóm.",
        ],
        "noitu" => &[
            "Nối từ theo chữ cuối, đúng luật mới được đi tiếp.",
            "Hết giờ hoặc bí từ là thua vòng.",
        ],
        "sam" => &[
            "2–4 người, 10 lá mỗi người.",
            "Báo Sâm, chặt 2, tới trắng — như trong nhóm.",
        ],
        _ => &["Chơi trên web — luật giữ nguyên như trong nhóm."],
    }
}

/// Spec card entry (type "card" — renderer generic đã có). KHÔNG nhận
/// URL và KHÔNG chứa URL: spec/caption không có chuỗi `http`.
/// `"flat": true` = vẽ theo Aurora Flat (nền phẳng, hairline).
pub fn entry_spec(game: &str, title: &str) -> serde_json::Value {
    let rules = game_rules(game);
    serde_json::json!({
        "type": "card",
        "flat": true,
        "title": title,
        "subtitle": "Chơi trên web — bàn chung của nhóm",
        "sections": [
            {
                "title": "Vào bàn",
                "lines": [
                    "Mở link riêng ở tin nhắn bên dưới để vào bàn.",
                    "Link chỉ dùng cho bạn, trong nhóm này, hạn 24 giờ.",
                    "Hết hạn thì gõ lại lệnh để lấy link mới.",
                ],
            },
            {
                "title": "Luật nhanh",
                "lines": rules,
            },
        ],
        "caption": entry_caption(game, title),
    })
}

/// Caption kèm card entry — KHÔNG chứa link (link đi tin riêng §2c).
/// Dùng nhãn Title Case (`game_label`, vd "Nối Từ") thay vì tiêu đề HOA
/// để caption đọc tự nhiên; tiêu đề HOA vẫn nằm trên ảnh card (`entry_spec`).
pub fn entry_caption(game: &str, title: &str) -> String {
    let _ = title;
    format!("{} — chơi trên web\nLink vào bàn ở tin nhắn riêng ngay bên dưới.", game_label(game))
}

/// Tin link riêng: tag người gọi + JOHNTRAN + 1 dòng ngắn + URL trần
/// trên dòng riêng (Zalo render link preview như chia sẻ bài viết).
/// Tên hiển thị chỉ lấy 1 dòng, tối đa 40 ký tự (như `clean_name`).
pub fn link_message(display_name: &str, game_label: &str, url: &str) -> String {
    let name: String = display_name
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(40)
        .collect();
    let name = if name.is_empty() { "Bạn" } else { name.as_str() };
    format!("@{name}\nJOHNTRAN\nChơi {game_label} tại đây:\n{url}")
}

/// Base URL để mint link game: `game.base_url` trong config, bỏ `/`
/// cuối; trống → `http://localhost:8000` (mở ngay trên Mac).
pub fn game_base_url(config: &config::Config) -> String {
    let base = config.game.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        "http://localhost:8000".to_string()
    } else {
        base.to_string()
    }
}

/// Render spec Canvas thành file JPG tạm (dùng chung cho card entry và
/// card sự kiện game gửi riêng §2b). Caller xóa file sau khi gửi.
pub fn render_event_card(spec: &serde_json::Value) -> Option<std::path::PathBuf> {
    let jpg = canvas::render_jpeg(spec).ok()?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("game-event-{ts}.jpg"));
    std::fs::write(&path, &jpg).ok()?;
    Some(path)
}

/// Alias của `render_event_card` (tên tlmn/tt dùng): render spec
/// thành file JPG tạm, caller xóa file sau khi gửi.
pub fn render_event_card_to_temp(spec: &serde_json::Value) -> Option<std::path::PathBuf> {
    render_event_card(spec)
}

/// Alias của `render_event_card` (tên tt-a dùng): `prefix` chỉ để
/// đặt tên file cho dễ debug, không đổi hành vi.
pub fn render_spec_to_temp(spec: &serde_json::Value, _prefix: &str) -> Option<std::path::PathBuf> {
    render_event_card(spec)
}

/// Khóa Mutex, tự phục hồi khi poisoned (cùng mẫu `fun::lock_recover`).
fn lock_recover<'a, T>(m: &'a Mutex<T>) -> MutexGuard<'a, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Game đã bị admin tắt trong nhóm thì entry trả đúng câu báo tắt của
/// engine cũ thay vì link web — giữ ngữ nghĩa on/off: cờ tắt vẫn chặn
/// chơi (mint token cũng không chạy). Trả `None` khi game đang bật.
/// Caro/Nối Từ/Tiến Lên: cờ `*_enabled` trong ThreadData, vắng = BẬT.
/// Tu Tiên: `TuTienStore.is_enabled`, vắng = TẮT. Sâm: không có cờ.
async fn disabled_reply(ctx: &CmdCtx<'_>, game: &str) -> Option<CmdReply> {
    match game {
        "caro" | "noitu" | "tlmn" => {
            let data = ctx.thread_store.get_data(ctx.thread_id).await.ok()?;
            let off = match game {
                "caro" => data.caro_enabled == Some(false),
                "noitu" => data.noitu_enabled == Some(false),
                _ => data.tlmn_enabled == Some(false),
            };
            if !off {
                return None;
            }
            let msg = match game {
                "caro" => "🚫 Game Caro đã được Admin tắt trong nhóm này.".to_string(),
                "noitu" => format!(
                    "🚫 Game Nối Từ đang tắt trong nhóm này. Admin dùng {}nt on để bật lại.",
                    ctx.config.prefix
                ),
                _ => "🚫 Game Tiến Lên đã tắt trong nhóm này.".to_string(),
            };
            Some(CmdReply::Text(msg))
        }
        "tt" => {
            let store = lock_recover(games::tutien_cmd::tutien_store());
            if store.is_enabled(ctx.thread_id) {
                None
            } else {
                Some(CmdReply::Text(
                    "BÍ TỊCH TU TIÊN — Phi Thăng Tiên Giới đang tắt. Gõ /tt on để mở game."
                        .to_string(),
                ))
            }
        }
        _ => None,
    }
}

/// Trả entry cho 1 lệnh game: mint token, render card entry, kèm tin
/// link riêng. Thông báo timeout đang chờ (nếu có) ghép vào caption.
pub async fn entry_reply(ctx: &CmdCtx<'_>, game: &str) -> CmdReply {
    if let Some(reply) = disabled_reply(ctx, game).await {
        return reply;
    }
    let title = game_title(game);
    let label = game_label(game);
    let name = ctx.sender_display_name().to_string();
    let token = games::game_token::mint_named(ctx.uid_from, ctx.thread_id, game, &name);
    let url = format!("{}/game/{game}?t={token}", game_base_url(ctx.config));
    let spec = entry_spec(game, title);
    let caption = crate::fun::with_pending_notices(ctx.thread_id, entry_caption(game, title));
    let followup = link_message(&name, label, &url);
    match tokio::task::spawn_blocking(move || render_event_card(&spec)).await {
        Ok(Some(path)) => CmdReply::AttachmentWithFollowupText {
            text: caption,
            file: path,
            followup,
        },
        _ => CmdReply::Text(followup),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_spec_khong_chua_url() {
        for game in ["tt", "caro", "tlmn", "noitu", "sam"] {
            let spec = entry_spec(game, game_title(game));
            let text = spec.to_string();
            assert!(!text.contains("http"), "{game}: spec chua URL: {text}");
            assert!(!text.contains("/game/"), "{game}: spec chua duong dan game");
            assert_eq!(spec["type"], "card");
            assert_eq!(spec["flat"], true);
        }
    }

    #[test]
    fn link_message_dung_dinh_dang_2c() {
        let msg = link_message(
            "Quang",
            "Sâm Lốc",
            "https://may.tailnet.ts.net/game/sam?t=abc123",
        );
        assert_eq!(
            msg,
            "@Quang\nJOHNTRAN\nChơi Sâm Lốc tại đây:\nhttps://may.tailnet.ts.net/game/sam?t=abc123"
        );
        // URL trần trên dòng riêng (để Zalo render preview).
        assert!(msg.lines().last().unwrap().starts_with("https://"));
    }

    #[test]
    fn link_message_ten_rong_ve_ban() {
        let msg = link_message("", "Caro", "http://localhost:8000/game/caro?t=x");
        assert!(msg.starts_with("@Bạn\nJOHNTRAN\n"));
    }

    #[test]
    fn game_base_url_mac_dinh_va_cat_slash() {
        let mut cfg = config::Config::default();
        assert_eq!(game_base_url(&cfg), "http://localhost:8000");
        cfg.game.base_url = "https://may.tailnet.ts.net/".to_string();
        assert_eq!(game_base_url(&cfg), "https://may.tailnet.ts.net");
    }
}
