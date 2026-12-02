//! /chữmờ + /mở — tin chữ mờ (spoiler) theo nhóm.
//!
//! Zalo KHÔNG có spoiler native nên làm bằng thẻ Canvas + lệnh /mở:
//! - `/chữmờ <nội dung>` → lưu nội dung theo nhóm (mã `CM-XXXXXX`, hết
//!   hạn 24 giờ), trả thẻ Canvas `"chumo-card"`: nội dung vẽ thành vạch
//!   che (không đọc được — renderer chỉ đo chữ để vẽ vạch, KHÔNG vẽ
//!   chữ thật), kèm mã xem trong thẻ + caption.
//! - `/mở <mã>` hoặc reply tin chữ mờ bằng `/mở` → trả thẻ Canvas
//!   `"chumo-reveal"` với nội dung rõ, tự thu hồi sau 30 giây
//!   (`CmdReply::AttachmentRecall` — listen.rs hẹn `undo_message`).
//! - Reply `/mở`: mã lấy từ caption tin được reply (`ctx.quoted.text`
//!   chứa `"Mã xem: CM-XXXXXX"`) — quote của Zalo không kèm msgId tin
//!   gốc nên không tra theo tin được, chỉ tra theo mã trong caption.
//!   Không parse được mã → 1 dòng hướng dẫn gõ `/mở <mã>`.
//! - Lưu trữ: 1 file JSON `data/chumo.json` (key `"{thread}:{mã}"`,
//!   value `{"content","exp","by"}`), qua `store::Store` (JsonStore,
//!   batch persist như các lệnh khác); `data/*` đã gitignore nên
//!   không commit file dữ liệu. Nội dung KHÔNG xóa sau khi xem —
//!   đọc lại được trong 24 giờ, hết hạn thì `/mở` báo hết hạn.
//!
//! Role 0 — mọi người trong nhóm đã bật bot đều dùng được.

use rand::Rng;
use serde_json::{json, Value};

use crate::CmdCtx;

/// File dữ liệu chữ mờ (mặc định; env `CHUMO_FILE` ghi đè — cho test).
pub const CHUMO_FILE: &str = "data/chumo.json";
/// Env ghi đè đường dẫn file dữ liệu.
pub const CHUMO_FILE_ENV: &str = "CHUMO_FILE";
/// Nội dung chữ mờ hết hạn sau 24 giờ.
pub const CHUMO_TTL_SECS: u64 = 24 * 3600;
/// Thẻ mở rõ tự thu hồi sau 30 giây.
pub const CHUMO_RECALL_SECS: u64 = 30;
/// Nội dung tối đa (ký tự) — giữ thẻ mở rõ đọc được, render < 1s.
pub const CHUMO_MAX_CHARS: usize = 2000;
/// Role /chữmờ + /mở: 0 — mọi người trong nhóm đều dùng được.
pub const CHUMO_ROLE: u8 = 0;
/// Alias không dấu của /chữmờ (quy ước repo: tên gốc ASCII + alias
/// có dấu — như `hon` + alias `"hôn"`).
pub const CHUMO_ALIASES: &[&str] = &["chữmờ"];
/// Alias không dấu của /mở.
pub const MO_ALIASES: &[&str] = &["mở"];
/// Hướng dẫn 1 dòng khi /chữmờ thiếu nội dung.
pub const CHUMO_USAGE: &str =
    "Dùng: /chữmờ <nội dung> — vd: /chữmờ tối nay 8h họp nhóm";
/// Hướng dẫn 1 dòng khi /mở thiếu mã và không reply tin chữ mờ.
pub const MO_USAGE: &str =
    "Dùng: /mở <mã> — vd: /mở CM-AB12CD (hoặc reply tin chữ mờ bằng /mở)";
/// Câu fallback khi render thẻ lỗi (hiếm — renderer lỗi mới tới đây).
pub const CHUMO_RENDER_FALLBACK: &str = "Không thể tạo thẻ chữ mờ lúc này, thử lại sau nhé.";
/// Số vạch che tối đa trên thẻ mờ (nội dung dài hơn thì ghi chú còn N dòng).
pub const CHUMO_MASK_MAX_LINES: usize = 8;
/// Số dòng tối đa trên thẻ mở rõ (như /ask: 26 dòng, thừa thì cắt).
pub const CHUMO_REVEAL_MAX_LINES: usize = 26;

/// Bảng chữ sinh mã — bỏ 0/O, 1/I/L để không đọc nhầm khi gõ tay.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
/// Độ dài phần ngẫu nhiên của mã (sau tiền tố `CM-`).
const CODE_LEN: usize = 6;

/// Store chữ mờ toàn cục (một instance duy nhất cho cả process —
/// cùng mẫu `tutien_store()` của game Tu Tiên).
pub fn chumo_store() -> &'static store::Store {
    static STORE: std::sync::OnceLock<store::Store> = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        let path =
            std::env::var(CHUMO_FILE_ENV).unwrap_or_else(|_| CHUMO_FILE.to_string());
        store::Store::new_json(&path)
    })
}

/// Số giây epoch hiện tại.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sinh mã xem `CM-XXXXXX` (6 ký tự từ bảng không gây nhầm lẫn).
pub fn generate_code() -> String {
    let mut rng = rand::thread_rng();
    let mut code = String::with_capacity(3 + CODE_LEN);
    code.push_str("CM-");
    for _ in 0..CODE_LEN {
        let idx = rng.gen_range(0..CODE_ALPHABET.len());
        code.push(CODE_ALPHABET[idx] as char);
    }
    code
}

/// Tách mã `CM-XXXXXX` khỏi 1 đoạn text (caption tin chữ mờ hoặc arg
/// người gõ): tìm `CM-` rồi lấy tối đa 6 ký tự [A-Z0-9] sau đó, viết
/// hoa toàn bộ. Trả None khi không thấy mã đủ 6 ký tự.
pub fn parse_code(text: &str) -> Option<String> {
    let upper = text.to_uppercase();
    let bytes = upper.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"CM-" {
            let mut code = String::with_capacity(3 + CODE_LEN);
            code.push_str("CM-");
            let mut j = i + 3;
            while j < bytes.len() && code.len() < 3 + CODE_LEN {
                let c = bytes[j] as char;
                if c.is_ascii_alphanumeric() {
                    code.push(c);
                    j += 1;
                } else {
                    break;
                }
            }
            if code.len() == 3 + CODE_LEN {
                return Some(code);
            }
        }
        i += 1;
    }
    None
}

/// Key lưu trữ của 1 mã trong 1 nhóm.
pub fn spoiler_key(thread_id: &str, code: &str) -> String {
    format!("{thread_id}:{code}")
}

/// Lưu nội dung chữ mờ của 1 nhóm, trả mã xem vừa sinh (mã duy nhất
/// trong nhóm — thử lại tối đa 10 lần nếu trùng mã đã có).
pub async fn save_spoiler(
    store: &store::Store,
    thread_id: &str,
    content: &str,
    by_uid: &str,
    now: u64,
) -> Result<String, String> {
    for _ in 0..10 {
        let code = generate_code();
        let key = spoiler_key(thread_id, &code);
        match store.get(&key).await {
            Ok(None) => {
                let value = json!({
                    "content": content,
                    "exp": now + CHUMO_TTL_SECS,
                    "by": by_uid,
                })
                .to_string();
                store
                    .set(&key, &value)
                    .await
                    .map_err(|e| format!("Không lưu được chữ mờ: {e}"))?;
                return Ok(code);
            }
            Ok(Some(_)) => continue, // trùng mã — sinh mã khác
            Err(e) => return Err(format!("Không lưu được chữ mờ: {e}")),
        }
    }
    Err("Không sinh được mã xem, thử lại sau nhé.".to_string())
}

/// Đọc nội dung chữ mờ theo mã trong 1 nhóm. Hết hạn (quá 24 giờ)
/// hoặc mã không có → None (mục hết hạn được xóa luôn để file gọn).
/// Sai định dạng JSON (dữ liệu hỏng) → None, không xóa.
pub async fn load_spoiler(
    store: &store::Store,
    thread_id: &str,
    code: &str,
    now: u64,
) -> Option<String> {
    let key = spoiler_key(thread_id, code);
    let raw = store.get(&key).await.ok()??;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let exp = value.get("exp").and_then(|v| v.as_u64()).unwrap_or(0);
    if exp <= now {
        let _ = store.delete(&key).await;
        return None;
    }
    value
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

/// Spec thẻ mờ `"chumo-card"` cho renderer Canvas: `content` chỉ để
/// renderer đo/wrap rồi vẽ VẠCH CHE — renderer KHÔNG được vẽ chữ thật
/// của `content` lên thẻ (xem `canvas::render_chumo_card`).
pub fn chumo_card_spec(code: &str, content: &str) -> Value {
    json!({
        "type": "chumo-card",
        "code": code,
        "content": content,
        "footer": "Reply tin này bằng /mở, hoặc gõ /mở ".to_string() + code,
    })
}

/// Spec thẻ mở rõ `"chumo-reveal"` cho renderer Canvas.
pub fn chumo_reveal_spec(code: &str, content: &str) -> Value {
    json!({
        "type": "chumo-reveal",
        "code": code,
        "content": content,
        "footer": "Tin này tự thu hồi sau 30 giây",
    })
}

/// Caption kèm thẻ mờ (listen.rs gắn tag + JOHNTRAN lên đầu).
pub fn chumo_caption(code: &str) -> String {
    format!("🔒 Chữ mờ — Mã xem: {code}\nReply tin này bằng /mở, hoặc gõ /mở {code}")
}

/// Caption kèm thẻ mở rõ (listen.rs gắn tag + JOHNTRAN lên đầu).
pub fn chumo_reveal_caption(code: &str) -> String {
    format!("🔓 Đã mở chữ mờ — Mã {code}\nTin tự thu hồi sau 30 giây.")
}

/// Kết quả chạy /chữmờ hoặc /mở — router chuyển sang Reply.
pub enum ChumoOutcome {
    /// 1 dòng text (lỗi / hướng dẫn).
    Text(String),
    /// Thẻ mờ (không thu hồi).
    Card { spec: Value, caption: String },
    /// Thẻ mở rõ (tự thu hồi sau 30 giây).
    Reveal { spec: Value, caption: String },
}

/// Chạy /chữmờ: lưu nội dung → thẻ mờ kèm mã xem.
/// - Không có nội dung → text hướng dẫn.
/// - Nội dung quá dài → cắt ở mức tối đa rồi lưu phần đã cắt.
pub async fn chumo_create(ctx: &CmdCtx<'_>) -> ChumoOutcome {
    let content = ctx.args.join(" ").trim().to_string();
    if content.is_empty() {
        return ChumoOutcome::Text(CHUMO_USAGE.to_string());
    }
    let content: String = content.chars().take(CHUMO_MAX_CHARS).collect();
    match save_spoiler(
        chumo_store(),
        ctx.thread_id,
        &content,
        ctx.uid_from,
        now_secs(),
    )
    .await
    {
        Ok(code) => {
            let caption = chumo_caption(&code);
            ChumoOutcome::Card {
                spec: chumo_card_spec(&code, &content),
                caption,
            }
        }
        Err(e) => ChumoOutcome::Text(e),
    }
}

/// Chạy /mở: mã lấy từ arg đầu tiên, nếu không có thì parse từ
/// caption tin được reply; không có mã → text hướng dẫn. Mã không
/// có / đã hết hạn (24 giờ) → 1 dòng báo rõ.
pub async fn chumo_open(ctx: &CmdCtx<'_>) -> ChumoOutcome {
    let code = ctx
        .args
        .first()
        .and_then(|a| parse_code(a))
        .or_else(|| ctx.quoted.as_ref().and_then(|q| parse_code(&q.text)));
    let Some(code) = code else {
        return ChumoOutcome::Text(MO_USAGE.to_string());
    };
    match load_spoiler(chumo_store(), ctx.thread_id, &code, now_secs()).await {
        Some(content) => ChumoOutcome::Reveal {
            spec: chumo_reveal_spec(&code, &content),
            caption: chumo_reveal_caption(&code),
        },
        None => ChumoOutcome::Text(format!(
            "❌ Không tìm thấy chữ mờ mã {code} trong nhóm này (sai mã hoặc đã hết hạn 24 giờ)."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CmdCtx;
    use store::ThreadStore;

    fn ctx_with(args: &[&str], quoted_text: Option<&str>) -> CmdCtx<'static> {
        let config = Box::leak(Box::new(config::Config::default()));
        let thread_store = Box::leak(Box::new(ThreadStore {
            store: store::Store::new_json("/tmp/jt-chumo-test-store.json"),
        }));
        let mut ctx = CmdCtx::new(
            "123",
            true,
            "100",
            args.iter().map(|s| s.to_string()).collect(),
            config,
            thread_store,
            None,
            std::time::Instant::now(),
            crate::EventFields::default(),
        );
        if let Some(text) = quoted_text {
            let mut q = crate::QuotedMedia::default();
            q.text = text.to_string();
            ctx.quoted = Some(q);
        }
        ctx
    }

    fn temp_store(tag: &str) -> store::Store {
        let path = format!("/tmp/jt-chumo-test-{tag}.json");
        let _ = std::fs::remove_file(&path);
        store::Store::new_json(&path)
    }

    #[test]
    fn ma_sinh_dung_dinh_dang_cm_6_ky_tu() {
        for _ in 0..50 {
            let code = generate_code();
            assert!(code.starts_with("CM-"), "{code}");
            assert_eq!(code.len(), 9, "{code}");
            assert!(
                code[3..].chars().all(|c| c.is_ascii_alphanumeric()),
                "{code}"
            );
            // Không chứa ký tự dễ nhầm 0/O/1/I/L.
            assert!(
                !code[3..].contains(['0', 'O', '1', 'I', 'L']),
                "{code}"
            );
        }
    }

    #[test]
    fn parse_code_tu_caption_va_arg() {
        assert_eq!(
            parse_code("🔒 Chữ mờ — Mã xem: CM-AB12CD\nReply tin này bằng /mở"),
            Some("CM-AB12CD".to_string())
        );
        assert_eq!(parse_code("cm-ab12cd"), Some("CM-AB12CD".to_string()));
        assert_eq!(parse_code("/mở CM-AB12CD"), Some("CM-AB12CD".to_string()));
        assert_eq!(parse_code("không có mã ở đây"), None);
        assert_eq!(parse_code("CM-ABC"), None); // thiếu ký tự
        assert_eq!(parse_code(""), None);
    }

    #[test]
    fn spec_the_mo_va_the_mo_ro_dung_type() {
        let card = chumo_card_spec("CM-AB12CD", "bí mật");
        assert_eq!(card["type"], "chumo-card");
        assert_eq!(card["code"], "CM-AB12CD");
        assert_eq!(card["content"], "bí mật");
        let reveal = chumo_reveal_spec("CM-AB12CD", "bí mật");
        assert_eq!(reveal["type"], "chumo-reveal");
        assert_eq!(reveal["code"], "CM-AB12CD");
        assert_eq!(reveal["content"], "bí mật");
    }

    #[test]
    fn caption_chua_ma_xem_de_reply_parse_duoc() {
        let caption = chumo_caption("CM-AB12CD");
        assert!(caption.contains("CM-AB12CD"));
        // Caption thật phải parse lại được mã (đường reply /mở dựa vào đó).
        assert_eq!(parse_code(&caption), Some("CM-AB12CD".to_string()));
        assert!(chumo_reveal_caption("CM-AB12CD").contains("30 giây"));
    }

    #[tokio::test]
    async fn luu_va_mo_dung_ma_het_han_bao_loi() {
        let store = temp_store("luu-mo");
        let now = 1_700_000_000u64;
        let code = save_spoiler(&store, "123", "tối nay 8h họp", "100", now)
            .await
            .expect("lưu được");
        assert_eq!(parse_code(&code), Some(code.clone()));
        // Đọc đúng nhóm + đúng mã, trước hạn.
        assert_eq!(
            load_spoiler(&store, "123", &code, now + 3600).await.as_deref(),
            Some("tối nay 8h họp")
        );
        // Sai nhóm thì không thấy.
        assert_eq!(load_spoiler(&store, "999", &code, now + 3600).await, None);
        // Sai mã thì không thấy.
        assert_eq!(
            load_spoiler(&store, "123", "CM-XXXXXX", now + 3600).await,
            None
        );
        // Quá 24 giờ → hết hạn, đọc lại vẫn None (đã xóa).
        assert_eq!(
            load_spoiler(&store, "123", &code, now + CHUMO_TTL_SECS + 1).await,
            None
        );
        assert_eq!(
            load_spoiler(&store, "123", &code, now + CHUMO_TTL_SECS + 2).await,
            None
        );
        let _ = std::fs::remove_file("/tmp/jt-chumo-test-luu-mo.json");
    }

    #[tokio::test]
    async fn chumo_create_khong_noi_dung_bao_huong_dan() {
        let ctx = ctx_with(&[], None);
        assert!(matches!(
            chumo_create(&ctx).await,
            ChumoOutcome::Text(t) if t.contains("/chữmờ")
        ));
    }

    #[tokio::test]
    async fn chumo_open_khong_ma_bao_huong_dan() {
        // Không arg, không reply → hướng dẫn.
        let ctx = ctx_with(&[], None);
        assert!(matches!(
            chumo_open(&ctx).await,
            ChumoOutcome::Text(t) if t.contains("/mở")
        ));
        // Reply tin không có mã → hướng dẫn.
        let ctx = ctx_with(&[], Some("tin thường không có mã"));
        assert!(matches!(
            chumo_open(&ctx).await,
            ChumoOutcome::Text(t) if t.contains("/mở")
        ));
        // Mã không tồn tại trong nhóm → báo sai mã / hết hạn.
        let ctx = ctx_with(&["CM-AB12CD"], None);
        assert!(matches!(
            chumo_open(&ctx).await,
            ChumoOutcome::Text(t) if t.contains("CM-AB12CD")
        ));
    }
}
