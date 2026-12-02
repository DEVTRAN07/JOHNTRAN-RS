//! Lệnh bí thuật batch 4 (worker w1/2): /xemtrộm + /tựhủy.
//!
//! | Lệnh     | Tên gốc | Alias    | Role | Cooldown | Hành vi |
//! |----------|---------|----------|------|----------|---------|
//! | xemtrộm  | xemtrom | xemtrộm  | 0    | 2s       | Fetch link phía server, lấy OG + `<title>`, trả thẻ Canvas preview (không cần mở link) |
//! | tựhủy    | tuhuy   | tựhủy    | 0    | 2s       | Gửi nội dung dạng thẻ Canvas rồi tự thu hồi sau N giây (5–300s) |
//!
//! Quy tắc bot THUẦN CARD CANVAS: cả 2 lệnh đều trả thẻ Canvas (theme
//! Aurora) — chỉ câu lỗi/hướng dẫn mới là text ngắn 1 dòng. Tag người
//! gọi + chữ JOHNTRAN do lớp listen.rs gắn lên caption (xem
//! `tag_caller_reply`); handler chỉ trả caption rỗng.
//!
//! - /xemtrộm dùng `config::shared_client()` (không tạo client mới).
//!   Chỉ parse OG tags (`og:title`, `og:description`, `og:image`) +
//!   `<title>`; tải tối đa 1MB HTML, dừng ngay khi thấy `</head>`;
//!   timeout 8s. Ảnh preview là ảnh OG gốc của trang (ORIGINAL, không
//!   upscale/HD) — tải về file tạm rồi vẽ lên thẻ `media-card`.
//!   Không có ảnh OG (hoặc tải ảnh lỗi) thì vẫn trả thẻ `tb` với tiêu
//!   đề + mô tả (media-card không ảnh sẽ vẽ huy hiệu AFK, sai ngữ cảnh).
//! - /tựhủy dùng TTL NATIVE của Zalo (không vẽ đồng hồ/vết nứt lên
//!   thẻ, không dùng undo làm cơ chế chính): thẻ `tb` style 1 qua
//!   `CmdReply::AttachmentTtl { ttl_ms }` — router chuyển sang
//!   `Reply::AttachmentTtl`, listen.rs gửi qua
//!   `ZaloBot::send_attachment_with_caption_ttl_track` (upstream
//!   `SendMessageOptions.ttl`, đơn vị MILLISECONDS — zca-js
//!   `MessageContent.ttl` "Time-to-live for ephemeral messages").
//!   Zalo tự render đồng hồ đếm ngược + viền nứt trên khung chat của
//!   chính tin nhắn ("Tin nhắn tự xóa") và tự xóa tin sau ttl.
//!   Listen.rs vẫn hẹn `undo_message` cùng số giây làm DỰ PHÒNG nếu
//!   server bỏ qua ttl (undo lỗi chỉ log debug). Thẻ tb đọc thêm field
//!   `recallSecs` để footer ghi đúng số giây (mặc định 8 như tb 1 của
//!   /style khi thiếu field — xem canvas `render_tb`).
//!   CHƯA verify live: server có chấp nhận ttl tùy ý 5–300s hay chỉ
//!   nhận preset 1h/1d/7d/14d của `ChatTTL` (thread-level,
//!   `update_auto_delete_chat` — KHÔNG dùng vì nó áp cho MỌI tin
//!   trong nhóm) thì phải test trên máy user mới biết; nếu server bỏ
//!   qua ttl thì undo dự phòng vẫn xóa đúng hẹn.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use crate::media::MediaOutcome;
use crate::{CmdCtx, CmdReply};

// ---------------------------------------------------------------------------
// Metadata lệnh
// ---------------------------------------------------------------------------

pub const XEMTROM_ALIASES: &[&str] = &["xemtrộm"];
pub const XEMTROM_ROLE: u8 = 0;
pub const TUHUY_ALIASES: &[&str] = &["tựhủy"];
pub const TUHUY_ROLE: u8 = 0;

pub const XEMTROM_USAGE: &str =
    "Dùng: /xemtrộm <link> — vd: /xemtrộm https://example.com/bai-viet";
pub const TUHUY_USAGE: &str =
    "Dùng: /tựhủy <giây 5-300> <nội dung> — vd: /tựhủy 60 Hẹn gặp lúc 8h tối";

/// Tối đa HTML tải về để parse OG (OG nằm trong `<head>` nên 1MB là thừa).
pub const MAX_HTML_BYTES: u64 = 1024 * 1024;
/// Timeout fetch trang (giây) — ngắn để lệnh không treo đường trả lời.
pub const FETCH_TIMEOUT_SECS: u64 = 8;
/// Tối đa ảnh OG tải về (10MB như /pin, /meme).
pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// Giới hạn giây tự hủy (5–300).
pub const TUHUY_MIN_SECS: u64 = 5;
pub const TUHUY_MAX_SECS: u64 = 300;
/// Nội dung /tựhủy tối đa (ký tự) — thân thẻ tb 1 cao cố định, chỉ vừa
/// ~3–4 dòng; dài hơn thì cắt để không tràn khỏi khung thẻ.
pub const TUHUY_MAX_CHARS: usize = 180;
/// Tiêu đề / mô tả trên thẻ preview tối đa (ký tự) — renderer cắt 1 dòng.
pub const XEMTROM_TITLE_MAX_CHARS: usize = 80;
pub const XEMTROM_DESC_MAX_CHARS: usize = 120;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn truncate_chars(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        format!("{t}…")
    } else {
        t
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cleanup_later(path: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let _ = std::fs::remove_file(&path);
    });
}

// ---------------------------------------------------------------------------
// Parse OG + <title> (thuần, test được không cần mạng)
// ---------------------------------------------------------------------------

/// Kết quả xem trước của 1 link: tiêu đề, mô tả, URL ảnh OG (có thể là
/// URL tương đối — resolve bằng `resolve_image_url` trước khi tải).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinkPreview {
    pub title: String,
    pub description: String,
    pub image: Option<String>,
}

/// Giải mã thực thể HTML thường gặp trong OG/title (`&amp;`, `&lt;`,
/// `&gt;`, `&quot;`, `&apos;`, `&#39;`, `&#x27;`, `&#NN;`...). Thực thể
/// lạ thì giữ nguyên (không đoán).
pub fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let tail = &rest[idx..];
        match tail.find(';') {
            Some(e) if e <= 10 => {
                let ent = &tail[1..e];
                let decoded: Option<char> = match ent {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                    }
                    _ if let Some(num) = ent.strip_prefix('#') => {
                        num.parse::<u32>().ok().and_then(char::from_u32)
                    }
                    _ => None,
                };
                match decoded {
                    Some(c) => {
                        out.push(c);
                        rest = &tail[e + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &tail[1..];
                    }
                }
            }
            _ => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parse các cặp (tên, giá trị) trong 1 thẻ `<meta ...>` — tên thuộc
/// tính thường, giá trị có/không có dấu nháy, thứ tự tùy ý.
fn parse_tag_attrs(tag: &str) -> Vec<(String, String)> {
    let b = tag.as_bytes();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/' || b[i] == b'<') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let name_start = i;
        while i < b.len()
            && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_' || b[i] == b':'
                || b[i] == b'.')
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
        if name == "meta" {
            continue;
        }
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vstart = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
                if i < b.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
            }
        }
        out.push((name, value));
    }
    out
}

/// Giá trị `content` của thẻ `<meta property|name="<property>">` đầu
/// tiên có content không rỗng (không phân biệt hoa/thường, chấp nhận
/// `property` đứng trước hay sau `content`).
pub fn extract_og(html: &str, property: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(idx) = lower[pos..].find("<meta") {
        let start = pos + idx;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + end_rel];
        let attrs = parse_tag_attrs(tag);
        let prop = attrs
            .iter()
            .find(|(k, _)| k == "property" || k == "name")
            .map(|(_, v)| v.as_str());
        if prop == Some(property) {
            if let Some((_, content)) = attrs.iter().find(|(k, _)| k == "content") {
                let content = content.trim();
                if !content.is_empty() {
                    return Some(decode_html_entities(content));
                }
            }
        }
        pos = start + end_rel + 1;
    }
    None
}

/// Nội dung `<title>...</title>` (không phân biệt hoa/thường), đã giải
/// mã thực thể + gọn khoảng trắng. Trả None khi thiếu/rỗng.
pub fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after = lower[start..].find('>')? + start + 1;
    let end = lower[after..].find("</title")? + after;
    let raw = html[after..end].trim();
    if raw.is_empty() {
        return None;
    }
    Some(collapse_ws(&decode_html_entities(raw)))
}

/// Parse preview của 1 trang: `og:title` (fallback `<title>`),
/// `og:description`, `og:image` (fallback `og:image:secure_url`).
pub fn parse_link_preview(html: &str) -> LinkPreview {
    let title = extract_og(html, "og:title")
        .or_else(|| extract_title(html))
        .map(|t| truncate_chars(&collapse_ws(&t), XEMTROM_TITLE_MAX_CHARS))
        .unwrap_or_default();
    let description = extract_og(html, "og:description")
        .map(|d| truncate_chars(&collapse_ws(&d), XEMTROM_DESC_MAX_CHARS))
        .unwrap_or_default();
    let image = extract_og(html, "og:image")
        .or_else(|| extract_og(html, "og:image:secure_url"))
        .filter(|u| !u.trim().is_empty());
    LinkPreview {
        title,
        description,
        image,
    }
}

/// Resolve URL ảnh OG (tuyệt đối / tương đối / `//host/...`) theo URL
/// trang — dùng `reqwest::Url::join` (chuẩn URL, không nối chuỗi tay).
pub fn resolve_image_url(page_url: &str, image_url: &str) -> Option<String> {
    let img = image_url.trim();
    if img.is_empty() {
        return None;
    }
    if img.starts_with("http://") || img.starts_with("https://") {
        return Some(img.to_string());
    }
    let base = reqwest::Url::parse(page_url).ok()?;
    base.join(img).ok().map(|u| u.to_string())
}

/// Host của URL trang (làm badge nguồn trên thẻ); lỗi thì rỗng.
pub fn page_host(page_url: &str) -> String {
    reqwest::Url::parse(page_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// /xemtrộm — fetch + thẻ preview
// ---------------------------------------------------------------------------

/// Link hợp lệ từ args: arg đầu, phải là http(s), không khoảng trắng.
/// Sai thì trả usage (router gửi 1 dòng hướng dẫn).
pub fn parse_xemtrom_url(args: &[String]) -> Result<String, &'static str> {
    let raw = args.first().map(|s| s.trim()).unwrap_or("");
    if raw.is_empty() {
        return Err(XEMTROM_USAGE);
    }
    let lower = raw.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(XEMTROM_USAGE);
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(XEMTROM_USAGE);
    }
    Ok(raw.to_string())
}

/// Tải HTML của trang: tối đa 1MB, dừng ngay khi thấy `</head>` (OG nằm
/// trong head nên không cần tải thân trang), timeout 8s. Link không
/// phải HTML (ảnh, PDF...) thì lỗi rõ ràng thay vì parse bừa.
async fn fetch_html_preview(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let mut resp = http
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "text/html,application/xhtml+xml,*/*;q=0.8")
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("trang trả HTTP {}", status.as_u16()));
    }
    if let Some(ct) = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
    {
        let ct = ct.to_ascii_lowercase();
        if !ct.contains("html") && !ct.contains("xml") {
            return Err("link không phải trang web (không có HTML)".to_string());
        }
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() as u64 + chunk.len() as u64 > MAX_HTML_BYTES {
            let room = MAX_HTML_BYTES as usize - bytes.len();
            bytes.extend_from_slice(&chunk[..room]);
            break;
        }
        bytes.extend_from_slice(&chunk);
        // Dừng ngay khi thấy </head> (token có thể bị chẻ đôi giữa 2
        // chunk nên soi cả 7 byte cuối của chunk trước).
        let window_start = bytes.len().saturating_sub(chunk.len() + 7);
        if bytes[window_start..]
            .windows(7)
            .any(|w| w.eq_ignore_ascii_case(b"</head>"))
        {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Điểm vào /xemtrộm: fetch link phía server rồi trả thẻ Canvas
/// preview (media-card có ảnh OG, hoặc thẻ tb khi không có ảnh).
/// Lỗi/timeout/không có OG → 1 dòng text ngắn.
pub async fn xemtrom_run(args: &[String]) -> MediaOutcome {
    let Ok(url) = parse_xemtrom_url(args) else {
        return MediaOutcome::text(XEMTROM_USAGE);
    };
    let http = config::shared_client();
    let html = match fetch_html_preview(http, &url).await {
        Ok(h) => h,
        Err(e) => {
            return MediaOutcome::text(format!(
                "❌ Không mở được link: {}",
                truncate_chars(&e, 120)
            ));
        }
    };
    let preview = parse_link_preview(&html);
    if preview.title.is_empty()
        && preview.description.is_empty()
        && preview.image.is_none()
    {
        return MediaOutcome::text(
            "❌ Link này không có thông tin xem trước (không có thẻ OG/title).",
        );
    }
    let host = page_host(&url);
    let title = if !preview.title.is_empty() {
        preview.title.clone()
    } else if !preview.description.is_empty() {
        truncate_chars(&preview.description, 60)
    } else if !host.is_empty() {
        host.clone()
    } else {
        "Xem trước link".to_string()
    };
    // Ảnh OG gốc (ORIGINAL, không upscale/HD): tải về file tạm rồi vẽ
    // lên thẻ. Tải lỗi thì vẫn trả thẻ tb với tiêu đề + mô tả.
    let mut image_path: Option<PathBuf> = None;
    if let Some(img_url) = preview
        .image
        .as_deref()
        .and_then(|u| resolve_image_url(&url, u))
    {
        match crate::newcmds::download_to_temp(
            http,
            &img_url,
            "xemtrom",
            MAX_IMAGE_BYTES,
            Some(&url),
        )
        .await
        {
            Ok(p) => {
                cleanup_later(p.clone());
                image_path = Some(p);
            }
            Err(e) => tracing::warn!("xemtrom: khong tai duoc anh OG {img_url}: {e}"),
        }
    }
    let spec = match &image_path {
        Some(p) => crate::newcmds::media_card_spec(
            &title,
            &preview.description,
            Some(&p.to_string_lossy()),
            &host,
            "Xem trước link — không cần mở trình duyệt",
        ),
        None => {
            let text = if !preview.description.is_empty() {
                truncate_chars(&preview.description, TUHUY_MAX_CHARS)
            } else {
                title.clone()
            };
            json!({
                "type": "tb",
                "tbStyle": 1,
                "title": "XEM TRƯỚC LINK",
                "text": text,
                "requesterName": "JOHNTRAN",
            })
        }
    };
    MediaOutcome::Card { spec }
}

// ---------------------------------------------------------------------------
// /tựhủy — thẻ tb tự thu hồi sau N giây
// ---------------------------------------------------------------------------

/// Parse args `/tựhủy <giây> <nội dung>`: giây 5–300, nội dung không
/// rỗng (cắt 180 ký tự cho vừa thân thẻ tb). Sai thì trả usage.
pub fn parse_tuhuy_args(args: &[String]) -> Result<(u64, String), &'static str> {
    let secs_raw = args.first().map(|s| s.trim()).unwrap_or("");
    let secs: u64 = secs_raw.parse().map_err(|_| TUHUY_USAGE)?;
    if !(TUHUY_MIN_SECS..=TUHUY_MAX_SECS).contains(&secs) {
        return Err(TUHUY_USAGE);
    }
    let content = args[1..].join(" ").trim().to_string();
    if content.is_empty() {
        return Err(TUHUY_USAGE);
    }
    Ok((secs, truncate_chars(&content, TUHUY_MAX_CHARS)))
}

/// Spec thẻ tb 1 cho /tựhủy — `recallSecs` để footer thẻ ghi đúng số
/// giây (renderer mặc định 8 khi thiếu field, như tb 1 của /style).
pub fn tuhuy_spec(secs: u64, content: &str, requester_name: &str) -> Value {
    json!({
        "type": "tb",
        "tbStyle": 1,
        "title": format!("TIN NHẮN TỰ HỦY · {secs}s"),
        "text": content,
        "requesterName": requester_name,
        "recallSecs": secs,
    })
}

/// Điểm vào /tựhủy: vẽ nội dung lên thẻ tb rồi trả
/// `CmdReply::AttachmentTtl` — listen.rs gửi kèm ttl native của Zalo
/// (`ttl_ms` = giây × 1000, zca-js `MessageContent.ttl` tính bằng
/// MILLISECONDS) để Zalo tự render đồng hồ + viền nứt trên khung chat
/// và tự xóa tin. Render xong trả lời ngay, không chặn đường trả lời
/// (task nền + sleep nằm ở listen.rs — undo dự phòng).
pub async fn tuhuy_run(ctx: &CmdCtx<'_>) -> CmdReply {
    let Ok((secs, content)) = parse_tuhuy_args(&ctx.args) else {
        return CmdReply::Text(TUHUY_USAGE.to_string());
    };
    let spec = tuhuy_spec(secs, &content, ctx.sender_display_name());
    match crate::syscmds::render_png_temp("tb", ctx.thread_id, spec).await {
        Ok(path) => {
            cleanup_later(path.clone());
            CmdReply::AttachmentTtl {
                text: String::new(),
                file: path,
                ttl_ms: secs as i64 * 1000,
            }
        }
        Err(_) => CmdReply::Text("❌ Không tạo được thẻ tự hủy. Thử lại sau nhé.".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaOutcome;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn ctx_for_test(args: Vec<String>) -> CmdCtx<'static> {
        let config = Box::leak(Box::new(config::Config::default()));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/jt-bithuat-test-store.json"),
        }));
        CmdCtx::new(
            "123",
            true,
            "100",
            args,
            config,
            thread_store,
            None,
            std::time::Instant::now(),
            crate::EventFields::default(),
        )
        .with_sender_name("An")
    }

    // ── parse OG ──

    #[test]
    fn parse_og_du_tieu_de_mo_ta_anh() {
        let html = r#"<!doctype html><html><head>
<meta property="og:title" content="Bài viết hay &amp; dài">
<meta property="og:description" content="Mô tả ngắn gọn.">
<meta property="og:image" content="https://cdn.example.com/a.jpg">
<title>Tiêu đề dự phòng</title>
</head><body>x</body></html>"#;
        let p = parse_link_preview(html);
        assert_eq!(p.title, "Bài viết hay & dài");
        assert_eq!(p.description, "Mô tả ngắn gọn.");
        assert_eq!(p.image.as_deref(), Some("https://cdn.example.com/a.jpg"));
    }

    #[test]
    fn parse_og_chap_thu_tu_thuoc_tinh_dao_va_nhay_don() {
        let html = r#"<head>
<meta content='https://cdn.example.com/b.png' property='og:image'>
<meta content="Chỉ có mô tả" property="og:description">
</head>"#;
        let p = parse_link_preview(html);
        assert_eq!(p.image.as_deref(), Some("https://cdn.example.com/b.png"));
        assert_eq!(p.description, "Chỉ có mô tả");
        assert!(p.title.is_empty());
    }

    #[test]
    fn parse_og_thieu_thi_fallback_title() {
        let html = "<head><title>  Trang không OG  </title></head>";
        let p = parse_link_preview(html);
        assert_eq!(p.title, "Trang không OG");
        assert!(p.description.is_empty());
        assert!(p.image.is_none());
    }

    #[test]
    fn parse_og_khong_co_gi_thi_rong() {
        let p = parse_link_preview("<html><head></head><body>xin chào</body></html>");
        assert!(p.title.is_empty());
        assert!(p.description.is_empty());
        assert!(p.image.is_none());
    }

    #[test]
    fn decode_html_entities_du_dang() {
        assert_eq!(
            decode_html_entities("a &amp; b &lt;c&gt; &quot;x&quot; &#39;y&#39; &#x27;z&#x27;"),
            "a & b <c> \"x\" 'y' 'z'"
        );
        assert_eq!(decode_html_entities("giữ &bogus; nguyên"), "giữ &bogus; nguyên");
        assert_eq!(decode_html_entities("không có thực thể"), "không có thực thể");
    }

    #[test]
    fn resolve_image_url_du_dang() {
        assert_eq!(
            resolve_image_url("https://example.com/a/b", "https://cdn.x/i.jpg").as_deref(),
            Some("https://cdn.x/i.jpg")
        );
        assert_eq!(
            resolve_image_url("https://example.com/a/b", "/img/c.jpg").as_deref(),
            Some("https://example.com/img/c.jpg")
        );
        assert_eq!(
            resolve_image_url("https://example.com/a/b", "img/c.jpg").as_deref(),
            Some("https://example.com/a/img/c.jpg")
        );
        assert_eq!(
            resolve_image_url("https://example.com/a/b", "//cdn.x/i.jpg").as_deref(),
            Some("https://cdn.x/i.jpg")
        );
        assert!(resolve_image_url("https://example.com/a/b", "  ").is_none());
    }

    // ── /xemtrộm: parse URL ──

    #[test]
    fn parse_xemtrom_url_chi_nhan_http() {
        assert_eq!(
            parse_xemtrom_url(&args(&["https://example.com/x"])).unwrap(),
            "https://example.com/x"
        );
        assert_eq!(
            parse_xemtrom_url(&args(&["HTTP://EXAMPLE.COM/X"])).unwrap(),
            "HTTP://EXAMPLE.COM/X"
        );
        assert!(parse_xemtrom_url(&args(&[])).is_err());
        assert!(parse_xemtrom_url(&args(&["example.com/x"])).is_err());
        assert!(parse_xemtrom_url(&args(&["ftp://example.com/x"])).is_err());
        assert!(parse_xemtrom_url(&args(&["https://exa mple.com"])).is_err());
    }

    #[tokio::test]
    async fn xemtrom_run_thieu_link_tra_usage() {
        match xemtrom_run(&args(&[])).await {
            MediaOutcome::Text(t) => assert_eq!(t, XEMTROM_USAGE),
            other => panic!("thiếu link phải trả text usage, nhận {other:?}"),
        }
        match xemtrom_run(&args(&["example.com/khong-co-scheme"])).await {
            MediaOutcome::Text(t) => assert_eq!(t, XEMTROM_USAGE),
            other => panic!("link không scheme phải trả text usage, nhận {other:?}"),
        }
    }

    // ── /tựhủy: giới hạn giây + nội dung ──

    #[test]
    fn parse_tuhuy_args_gioi_han_5_300() {
        assert_eq!(
            parse_tuhuy_args(&args(&["5", "hi"])).unwrap(),
            (5, "hi".to_string())
        );
        assert_eq!(
            parse_tuhuy_args(&args(&["300", "hi"])).unwrap(),
            (300, "hi".to_string())
        );
        assert!(parse_tuhuy_args(&args(&["4", "hi"])).is_err());
        assert!(parse_tuhuy_args(&args(&["301", "hi"])).is_err());
        assert!(parse_tuhuy_args(&args(&["0", "hi"])).is_err());
        assert!(parse_tuhuy_args(&args(&["abc", "hi"])).is_err());
        assert!(parse_tuhuy_args(&args(&["60"])).is_err());
        assert!(parse_tuhuy_args(&args(&[])).is_err());
        // Nội dung nhiều từ được nối lại.
        assert_eq!(
            parse_tuhuy_args(&args(&["60", "hẹn", "gặp", "lúc", "8h"])).unwrap(),
            (60, "hẹn gặp lúc 8h".to_string())
        );
    }

    #[test]
    fn parse_tuhuy_args_noi_dung_dai_bi_cat_180_ky_tu() {
        let long = "x".repeat(500);
        let (secs, content) = parse_tuhuy_args(&args(&["60", long.as_str()])).unwrap();
        assert_eq!(secs, 60);
        assert!(content.chars().count() <= TUHUY_MAX_CHARS + 1);
        assert!(content.ends_with('…'));
    }

    #[test]
    fn tuhuy_spec_mang_dung_so_giay() {
        let spec = tuhuy_spec(60, "hẹn gặp lúc 8h", "An");
        assert_eq!(spec["type"], "tb");
        assert_eq!(spec["tbStyle"], 1);
        assert_eq!(spec["recallSecs"], 60);
        assert_eq!(spec["title"], "TIN NHẮN TỰ HỦY · 60s");
        assert_eq!(spec["text"], "hẹn gặp lúc 8h");
        assert_eq!(spec["requesterName"], "An");
    }

    #[tokio::test]
    async fn tuhuy_run_tra_the_attachment_ttl_dung_giay() {
        let ctx = ctx_for_test(args(&["60", "Hẹn gặp lúc 8h tối"]));
        match tuhuy_run(&ctx).await {
            CmdReply::AttachmentTtl { file, ttl_ms, .. } => {
                assert_eq!(ttl_ms, 60_000, "ttl native Zalo tính bằng ms: 60s = 60000ms");
                assert!(file.exists(), "thẻ tự hủy phải được ghi ra file");
                assert_eq!(file.extension().and_then(|e| e.to_str()), Some("jpg"));
                let _ = std::fs::remove_file(&file);
            }
            _ => panic!("tuhuy hợp lệ phải trả AttachmentTtl"),
        }
        // Giây ngoài khoảng → 1 dòng hướng dẫn.
        let ctx = ctx_for_test(args(&["4", "quá nhanh"]));
        match tuhuy_run(&ctx).await {
            CmdReply::Text(t) => assert_eq!(t, TUHUY_USAGE),
            _ => panic!("giây 4 phải trả text usage"),
        }
        // Thiếu nội dung → 1 dòng hướng dẫn.
        let ctx = ctx_for_test(args(&["60"]));
        match tuhuy_run(&ctx).await {
            CmdReply::Text(t) => assert_eq!(t, TUHUY_USAGE),
            _ => panic!("thiếu nội dung phải trả text usage"),
        }
    }

    #[test]
    fn metadata_lenh_moi_role_0() {
        assert_eq!(XEMTROM_ROLE, 0);
        assert_eq!(TUHUY_ROLE, 0);
        assert_eq!(XEMTROM_ALIASES, &["xemtrộm"]);
        assert_eq!(TUHUY_ALIASES, &["tựhủy"]);
        // Giới hạn giây theo spec: 5–300.
        assert_eq!((TUHUY_MIN_SECS, TUHUY_MAX_SECS), (5, 300));
    }
}
