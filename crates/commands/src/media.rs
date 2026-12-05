//! Nhóm media — port in-process từ plugins/commands/*.js.
//!
//! Đã port xong (gọi in-process, không spawn binary):
//!   getavt, getlink, getvd, getvoice, girl, hon, vdgirl, infofb, adc.
//! Router sẽ gọi các hàm `*_run` dưới đây trực tiếp (xem docs/ARCHITECTURE.md
//! mục Hiệu năng) — không spawn binary mỗi lệnh như bản cũ.
//!
//! | Lệnh     | Alias                 | Role | Cooldown | Nguồn JS                    |
//! |----------|-----------------------|------|----------|-----------------------------|
//! | getavt   | avt, avatar           | 0    | 3s       | plugins/commands/getavt.js  |
//! | getlink  | link, gl              | 0    | 3s       | plugins/commands/getlink.js |
//! | getvd    | vd, getvideo          | 0    | 10s      | plugins/commands/getvd.js   |
//! | getvoice | gvo, voice            | 0    | 10s      | plugins/commands/getvoice.js|
//! | girl     | gai                   | 0    | 2s       | plugins/commands/girl.js    |
//! | hon      | kiss, hôn             | 0    | 2s       | plugins/commands/hon.js     |
//! | vdgirl   | vdgai                 | 0    | 2s       | plugins/commands/vdgirl.js  |
//! | infofb   | fbinfo, fb            | 0    | 10s      | plugins/commands/infofb.js  |
//! | adc      | getcode, upcode       | 2    | 2s       | plugins/commands/adc.js     |
//!
//! Câu trả lời giữ y hệt bản JS (kể cả câu lỗi). Hai điểm khác biệt có chủ ý:
//!   - getavt: JS re-encode ảnh về PNG bằng canvas; bản Rust lưu đúng bytes
//!     gốc với đuôi phát hiện từ magic bytes (jpg/png/webp) — Zalo nhận
//!     như nhau, nhanh hơn và không cần canvas.
//!   - infofb: JS cào Facebook bằng curl_cffi; bản Rust dùng oEmbed
//!     gốc của Facebook (plugins oEmbed) như binary infofb cũ —
//!     không qua noembed (đã bỏ).
//!     giới tính/sinh nhật/địa điểm luôn là "Không công khai" vì oEmbed
//!     không trả các trường đó.
//!
//! Tích hợp runtime hiện tại:
//!   - listen.rs trích EventFields/QuotedMedia từ event Zalo; router truyền
//!     quote vào getlink, getvd và getvoice.
//!   - getvoice được map sang Reply::Voice; listener upload AAC và gửi
//!     bằng API voice note thay vì gửi file đính kèm thông thường.
//!   - infofb trả MediaOutcome::Card và router render bằng Canvas.
//!   - File tạm được router hẹn dọn sau khi gửi; GIF nguồn được dọn sau
//!     khi render xong thẻ động.

use crate::QuotedMedia;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Metadata lệnh (để router/worker khác dựng registry, không cần đọc lại JS)
// ---------------------------------------------------------------------------

pub const GETAVT_ALIASES: &[&str] = &["avt", "avatar"];
pub const GETAVT_ROLE: u8 = 0;
pub const GETLINK_ALIASES: &[&str] = &["link", "gl"];
pub const GETLINK_ROLE: u8 = 0;
pub const GETVD_ALIASES: &[&str] = &["vd", "getvideo"];
pub const GETVD_ROLE: u8 = 0;
pub const GETVOICE_ALIASES: &[&str] = &["gvo", "voice"];
pub const GETVOICE_ROLE: u8 = 0;
pub const GIRL_ALIASES: &[&str] = &["gai"];
pub const GIRL_ROLE: u8 = 0;
pub const HON_ALIASES: &[&str] = &["kiss", "hôn"];
pub const HON_ROLE: u8 = 0;
pub const VDGIRL_ALIASES: &[&str] = &["vdgai"];
pub const VDGIRL_ROLE: u8 = 0;
pub const INFOFB_ALIASES: &[&str] = &["fbinfo", "fb"];
pub const INFOFB_ROLE: u8 = 0;
pub const ADC_ALIASES: &[&str] = &["getcode", "upcode"];
pub const ADC_ROLE: u8 = 2;

// ---------------------------------------------------------------------------
// Kiểu trả về chung — map 1-1 sang Router::Reply (trừ Voice/Card, xem trên)
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum MediaOutcome {
    /// Trả text y hệt JS.
    Text(String),
    /// File đính kèm + caption. `mention_uid`: uid được tag (chỉ hon dùng,
    /// router gắn mention khi hỗ trợ — vị trí tên nằm ở đầu caption).
    File {
        text: String,
        path: PathBuf,
        mention_uid: Option<String>,
    },
    /// File voice AAC (getvoice) — cần đường gửi voice ở listen.rs.
    Voice { path: PathBuf },
    /// Spec JSON cho canvas vẽ thành ảnh (infofb).
    Card { spec: Value },
    /// Thẻ GIF động: spec `media-card` + file GIF đã tải (canvas vẽ khung
    /// Aurora lên từng frame, xuất lại GIF động — xem
    /// `canvas::render_media_gif`). Router render qua blocking pool như Card.
    AnimatedCard { spec: Value, gif_path: PathBuf },
}

impl MediaOutcome {
    pub fn text(msg: impl Into<String>) -> Self {
        MediaOutcome::Text(msg.into())
    }
    pub fn file(text: impl Into<String>, path: PathBuf) -> Self {
        MediaOutcome::File {
            text: text.into(),
            path,
            mention_uid: None,
        }
    }
}

/// Hồ sơ người dùng tối thiểu mà getavt/hon cần.
#[derive(Debug, Clone)]
pub struct UserProfile {
    pub uid: String,
    pub display_name: String,
    pub avatar_url: String,
}

/// Parse linh hoạt Value trả về từ `ZaloBot::get_user_info` (shape của
/// upstream có thể là object/array/lồng data). Tìm avatar/displayName ở
/// mọi dạng quen thuộc; không tìm thấy thì trả None.
pub fn parse_user_profile(uid: &str, value: &Value) -> Option<UserProfile> {
    fn find_obj<'a>(v: &'a Value) -> Option<&'a Value> {
        match v {
            Value::Object(_) => Some(v),
            Value::Array(a) => a.iter().find_map(find_obj),
            _ => None,
        }
    }
    // get_user_info có thể trả { "uid": {...} } hoặc { data: {...} }.
    let mut candidates: Vec<&Value> = vec![value];
    if let Some(data) = value.get("data") {
        candidates.push(data);
        if let Some(by_uid) = data.get(uid) {
            candidates.push(by_uid);
        }
    }
    if let Some(by_uid) = value.get(uid) {
        candidates.push(by_uid);
    }
    for cand in candidates {
        if let Some(obj) = find_obj(cand) {
            let avatar = obj
                .get("avatar")
                .and_then(|x| x.as_str())
                .or_else(|| obj.get("avatarUrl").and_then(|x| x.as_str()))
                .or_else(|| obj.get("avt").and_then(|x| x.as_str()))
                .unwrap_or("")
                .to_string();
            let display_name = obj
                .get("displayName")
                .and_then(|x| x.as_str())
                .or_else(|| obj.get("zaloName").and_then(|x| x.as_str()))
                .or_else(|| obj.get("name").and_then(|x| x.as_str()))
                .unwrap_or("")
                .to_string();
            // Chỉ nhận khi ít nhất có 1 trong 2 trường — tránh nhầm object khác.
            if !avatar.is_empty() || !display_name.is_empty() {
                return Some(UserProfile {
                    uid: uid.to_string(),
                    display_name,
                    avatar_url: avatar,
                });
            }
        }
    }
    None
}

// `QuotedMedia` đầy đủ (video/image/file/thumb/sticker/...) định nghĩa ở
// `lib.rs` — getlink/getvd/getvoice chỉ đọc 3 URL video/image/file.

/// Câu hint của JS khi tin reply không chứa đúng loại media.
pub fn hint(kind: &str) -> String {
    let name = match kind {
        "video" => "video",
        "image" => "ảnh",
        "gif" => "GIF",
        "sticker" => "sticker",
        "file" => "file",
        _ => "media",
    };
    format!(
        "❌ Tin được reply không chứa {name}.\nHãy reply đúng tin ảnh/video/GIF/sticker rồi gõ lại lệnh."
    )
}

/// Danh sách URL nguồn nhúng từ assets (giống binary girl/vdgirl/hon cũ).
#[derive(Debug, Clone)]
pub struct MediaAssets {
    pub girl_urls: Vec<String>,
    pub vdgirl_urls: Vec<String>,
    pub hon_urls: Vec<String>,
}

impl MediaAssets {
    /// Đọc từ assets của repo (compile-time, như các binary cũ).
    pub fn embedded() -> Self {
        let girl_urls: Vec<String> =
            serde_json::from_str(include_str!("../../../assets/girl.json")).unwrap_or_default();
        let vdgirl_urls: Vec<String> =
            serde_json::from_str(include_str!("../../../assets/vdgirl.json")).unwrap_or_default();
        let hon_urls: Vec<String> =
            serde_json::from_str(include_str!("../../media/assets/hon.json"))
                .unwrap_or_default();
        Self {
            girl_urls,
            vdgirl_urls,
            hon_urls,
        }
    }
}

/// Môi trường chung các lệnh media cần (router tạo 1 lần, dùng lại).
pub struct MediaEnv<'a> {
    pub http: &'a reqwest::Client,
    pub assets: &'a MediaAssets,
    /// Base URL server panel của bot để mint link paste riêng
    /// (`game.base_url` trong config, trống = http://localhost:8000).
    pub paste_base_url: &'a str,
    /// Thư mục plugins/commands — adc đọc/ghi file .js ở đây.
    pub plugin_dir: &'a Path,
}

// ---------------------------------------------------------------------------
// Helper dùng chung
// ---------------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Đường dẫn file tạm duy nhất trong os tmp (caller xóa sau khi gửi xong).
fn temp_file(prefix: &str, ext: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "{prefix}_{}_{n}.{ext}",
        std::process::id() + (nanos as u32 % 100000)
    ))
}

/// Đoán đuôi ảnh từ magic bytes — port JS imageExtension (girl.js).
pub fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 16 {
        return None;
    }
    if bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    None
}

/// GET trả (bytes, content-type, status). Timeout riêng từng lệnh (JS: 10-180s).
/// `max_bytes` > 0 thì đọc body theo chunk và lỗi sớm ngay khi vượt cap —
/// trước đây `resp.bytes()` nạp toàn bộ body vào RAM rồi mới kiểm tra
/// kích thước (video 2GB có thể OOM/treo phút trước khi báo lỗi).
async fn http_get(
    http: &reqwest::Client,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, &str)],
    max_bytes: u64,
) -> Result<(Vec<u8>, String, u16), String> {
    let mut req = http.get(url).timeout(Duration::from_secs(timeout_secs));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if max_bytes > 0 && (bytes.len() as u64 + chunk.len() as u64) > max_bytes {
            return Err(format!(
                "nội dung quá lớn (>{}MB)",
                max_bytes / 1_048_576
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, ct, status))
}

/// HEAD probe — JS getlink: link sống khi status == 200, lỗi thì coi như chết.
/// Timeout 5s (trước 12s): probe chậm không được chặn reply /getlink.
async fn head_alive(http: &reqwest::Client, url: &str) -> bool {
    let r = http
        .head(url)
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    matches!(r, Ok(resp) if resp.status().as_u16() == 200)
}

/// Đuôi file từ URL — port JS extFromUrl (getvd.js), fallback "mp4".
pub fn ext_from_url(url: &str, fallback: &str) -> String {
    let no_query = url.split('?').next().unwrap_or(url);
    let base = no_query.rsplit('/').next().unwrap_or(no_query);
    if let Some(dot) = base.rfind('.') {
        let ext = &base[dot + 1..];
        if (2..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            return ext.to_lowercase();
        }
    }
    fallback.to_string()
}

/// Kiểm tra buffer có phải video không — port JS isVideo (vdgirl.js).
pub fn is_video(bytes: &[u8], content_type: &str) -> bool {
    if bytes.len() < 512 {
        return false;
    }
    let ct = content_type.to_lowercase();
    let has_mp4 = bytes.len() >= 12 && &bytes[4..8] == b"ftyp";
    ct.starts_with("video/") || ct.contains("octet-stream") || has_mp4
}

// ---------------------------------------------------------------------------
// getavt — Lấy ảnh đại diện (JS: plugins/commands/getavt.js)
// ---------------------------------------------------------------------------

pub const GETAVT_HELP: &str = "=== 『 GET-AVATAR 』 ===\n\n• getavt id [uid] → lấy ảnh theo UID người muốn lấy\n• getavt link [link] → lấy theo link profile\n• getavt user → lấy avatar của chính người dùng lệnh\n• getavt user [@mentions] → lấy avatar người vừa tag\n\n• HDSD => không lấy được avatar khi người đó chưa đặt ảnh hoặc chặn bot";

/// Kết quả parse tham số getavt (thuần, test được).
#[derive(Debug, Clone, PartialEq)]
pub enum GetavtPlan {
    Help,
    Uid(String),
    Err(String),
}

fn is_uid(s: &str) -> bool {
    s.len() >= 6 && s.chars().all(|c| c.is_ascii_digit())
}

/// Port đúng nhánh parse của JS run() (id/link/user/gõ nhanh).
pub fn getavt_plan(args: &[String], uid_from: &str, mention_uid: Option<&str>) -> GetavtPlan {
    if args.is_empty() {
        return GetavtPlan::Help;
    }
    let sub = args[0].to_lowercase();
    match sub.as_str() {
        "id" => match args.get(1) {
            Some(uid) if is_uid(uid) => GetavtPlan::Uid(uid.clone()),
            _ => GetavtPlan::Err("⚠️ Vui lòng nhập uid cần get avatar.".to_string()),
        },
        "link" => {
            let link = args[1..].join(" ");
            if link.is_empty() {
                return GetavtPlan::Err("⚠️ Vui lòng nhập link cần get avatar.".to_string());
            }
            // Zalo không có link profile công khai kiểu FB → lấy uid nếu
            // link có dạng zalo.me/xxxx, nếu không lấy dãy số trong link.
            let uid = extract_zalo_uid(&link);
            match uid {
                Some(u) => GetavtPlan::Uid(u),
                None => GetavtPlan::Err(
                    "❌ Không đọc được uid từ link này (Zalo cần uid, không lấy được từ link FB)."
                        .to_string(),
                ),
            }
        }
        "user" => {
            if let Some(m) = mention_uid {
                return GetavtPlan::Uid(m.to_string());
            }
            if let Some(uid) = args.get(1) {
                if is_uid(uid) {
                    return GetavtPlan::Uid(uid.clone());
                }
            }
            GetavtPlan::Uid(uid_from.to_string())
        }
        _ => {
            if is_uid(&sub) {
                return GetavtPlan::Uid(sub);
            }
            if let Some(m) = mention_uid {
                return GetavtPlan::Uid(m.to_string());
            }
            GetavtPlan::Err("❌ Sai lệnh. Gõ /getavt để xem hướng dẫn.".to_string())
        }
    }
}

/// Lấy uid từ link: ưu tiên zalo.me/<uid>, nếu không lấy dãy số đầu tiên ≥6 chữ số.
pub fn extract_zalo_uid(link: &str) -> Option<String> {
    // Dạng zalo.me/123456...
    if let Some(pos) = link.find("zalo.me/") {
        let rest = &link[pos + "zalo.me/".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 6 {
            return Some(digits);
        }
    }
    // Dãy số bất kỳ ≥6 chữ số trong link.
    let mut cur = String::new();
    for ch in link.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else {
            if cur.len() >= 6 {
                return Some(cur);
            }
            cur.clear();
        }
    }
    if cur.len() >= 6 {
        return Some(cur);
    }
    None
}

/// Tải avatar của 1 profile rồi lưu file tạm (đuôi theo magic bytes).
/// Câu lỗi y hệt JS getAvatar().
pub async fn getavt_fetch(http: &reqwest::Client, profile: Option<UserProfile>) -> MediaOutcome {
    let Some(profile) = profile else {
        return MediaOutcome::text("❌ Người dùng không tồn tại.");
    };
    let avatar = profile.avatar_url.trim().to_string();
    if !(avatar.starts_with("http://") || avatar.starts_with("https://")) {
        let name = if profile.display_name.is_empty() {
            profile.uid.clone()
        } else {
            profile.display_name.clone()
        };
        return MediaOutcome::text(format!(
            "⚠️ Không lấy được ảnh đại diện của {name}.\n(Zalo trả về đường dẫn mặc định \"{}\" — người này chưa đặt ảnh hoặc chặn bot.)",
            if avatar.is_empty() { "trống" } else { &avatar }
        ));
    }
    match http_get(http, &avatar, 30, &[], 10 * 1024 * 1024).await {
        Ok((bytes, _, status)) if status >= 200 && status < 300 && !bytes.is_empty() => {
            let ext = detect_image_ext(&bytes).unwrap_or("jpg");
            let path = temp_file("avt", ext);
            match std::fs::write(&path, &bytes) {
                Ok(()) => MediaOutcome::file("", path),
                Err(_) => MediaOutcome::text("❌ Không thể lấy ảnh người dùng."),
            }
        }
        _ => MediaOutcome::text("❌ Không thể lấy ảnh người dùng."),
    }
}

/// Chạy trọn lệnh getavt: parse args → fetch profile qua callback → tải ảnh.
/// `fetch_profile` do router cấp (khóa vào ZaloBot::get_user_info).
pub async fn getavt_run<F, Fut>(
    http: &reqwest::Client,
    args: &[String],
    uid_from: &str,
    mention_uid: Option<&str>,
    fetch_profile: F,
) -> MediaOutcome
where
    F: Fn(&str) -> Fut,
    Fut: std::future::Future<Output = Option<UserProfile>>,
{
    match getavt_plan(args, uid_from, mention_uid) {
        GetavtPlan::Help => MediaOutcome::text(GETAVT_HELP),
        GetavtPlan::Err(msg) => MediaOutcome::text(msg),
        GetavtPlan::Uid(uid) => {
            let profile = fetch_profile(&uid).await;
            getavt_fetch(http, profile).await
        }
    }
}

// ---------------------------------------------------------------------------
// getlink — Lấy link từ tin được reply (JS: plugins/commands/getlink.js)
// ---------------------------------------------------------------------------

/// Soạn câu trả lời getlink từ media đã quote (thuần, test được).
/// `link_alive`: true = HEAD trả 200 → thêm "✅ Link sống".
pub fn getlink_message(quote: Option<&QuotedMedia>, link_alive: bool) -> MediaOutcome {
    let Some(media) = quote else {
        return MediaOutcome::text("❌ Hãy reply tin nhắn cần lấy link rồi gõ /getlink");
    };
    let (url, kind) = if let Some(u) = &media.video {
        (u.clone(), "🎬 Video")
    } else if let Some(u) = &media.image {
        (u.clone(), "🖼️ Ảnh")
    } else if let Some(u) = &media.file {
        (u.clone(), "📎 File")
    } else {
        return MediaOutcome::text(hint("file"));
    };
    let note = if link_alive { "✅ Link sống" } else { "" };
    MediaOutcome::text(format!(
        "🔗 {kind}\n━━━━━━━━━━\n{url}\n━━━━━━━━━━\n{note}"
    ))
}

/// Chạy trọn lệnh getlink: quote → HEAD probe → câu trả lời.
pub async fn getlink_run(http: &reqwest::Client, quote: Option<&QuotedMedia>) -> MediaOutcome {
    let Some(media) = quote else {
        return MediaOutcome::text("❌ Hãy reply tin nhắn cần lấy link rồi gõ /getlink");
    };
    let url = media
        .video
        .as_ref()
        .or(media.image.as_ref())
        .or(media.file.as_ref());
    let Some(url) = url else {
        return MediaOutcome::text(hint("file"));
    };
    // HEAD fail chỉ là thông tin thêm — không được giấu link (như JS).
    let alive = head_alive(http, url).await;
    getlink_message(quote, alive)
}

// ---------------------------------------------------------------------------
// getvd — Reply video để gửi lại bản gốc (JS: plugins/commands/getvd.js)
// ---------------------------------------------------------------------------

/// Chạy trọn lệnh getvd: tải video về file tạm, kiểm tra >100MB như JS.
pub async fn getvd_run(http: &reqwest::Client, quote: Option<&QuotedMedia>) -> MediaOutcome {
    let Some(media) = quote else {
        return MediaOutcome::text("❌ Hãy reply tin video cần gửi lại.");
    };
    let Some(video_url) = media.video.as_ref().or(media.file.as_ref()) else {
        return MediaOutcome::text(hint("video"));
    };
    let ext = ext_from_url(video_url, "mp4");
    match http_get(http, video_url, 180, &[], 100 * 1024 * 1024).await {
        Ok((bytes, _, status)) if status >= 200 && status < 300 => {
            let size_mb = bytes.len() as f64 / 1_048_576.0;
            if size_mb > 100.0 {
                return MediaOutcome::text(format!(
                    "❌ Video quá lớn ({size_mb:.1}MB > 100MB) nên Zalo không nhận."
                ));
            }
            let path = temp_file("gvd", &ext);
            match std::fs::write(&path, &bytes) {
                Ok(()) => MediaOutcome::file(
                    format!("🎬 GETVD — {size_mb:.1}MB • {}", ext.to_uppercase()),
                    path,
                ),
                Err(e) => MediaOutcome::text(format!("❌ Tải video thất bại: {e}")),
            }
        }
        Ok((_, _, status)) => MediaOutcome::text(format!("❌ Tải video thất bại: HTTP {status}")),
        Err(e) => MediaOutcome::text(format!("❌ Tải video thất bại: {e}")),
    }
}

// ---------------------------------------------------------------------------
// getvoice — Trích audio từ video reply rồi gửi voice (JS: getvoice.js)
// ---------------------------------------------------------------------------

fn ffmpeg_bin() -> String {
    std::env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string())
}

fn ffprobe_bin() -> String {
    std::env::var("FFPROBE_PATH").unwrap_or_else(|_| "ffprobe".to_string())
}

const FFMPEG_MISSING: &str =
    "Không tìm thấy FFmpeg. Hãy cài FFmpeg hệ thống hoặc cung cấp ffmpeg-static/FFMPEG_PATH.";

#[derive(serde::Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
}
#[derive(serde::Deserialize)]
struct ProbeOut {
    streams: Option<Vec<ProbeStream>>,
}

/// Kiểm tra video có audio stream không (ffprobe -show_streams, JSON).
/// JS dùng regex trên stderr của `ffmpeg -i`; kết quả tương đương.
fn video_has_audio(video_path: &Path) -> Result<bool, String> {
    let out = std::process::Command::new(ffprobe_bin())
        .args(["-v", "error", "-show_streams", "-of", "json"])
        .arg(video_path)
        .output()
        .map_err(|_| FFMPEG_MISSING.to_string())?;
    if !out.status.success() {
        return Err("Không đọc được thông tin video.".to_string());
    }
    let probe: ProbeOut = serde_json::from_slice(&out.stdout)
        .map_err(|_| "Không đọc được thông tin video.".to_string())?;
    Ok(probe
        .streams
        .unwrap_or_default()
        .iter()
        .any(|s| s.codec_type.as_deref() == Some("audio")))
}

/// Trích AAC 128k thẳng từ video (1 pass ffmpeg) — trước đây 2 pass
/// (MP4→MP3 rồi MP3→AAC) qua file MP3 trung gian, tốn ~40% thời gian
/// convert thêm. Chạy blocking (ffmpeg đồng bộ) nên caller phải gọi
/// trong spawn_blocking.
fn extract_aac(video_path: &Path, tmp_dir: &Path) -> Result<PathBuf, String> {
    let aac_path = tmp_dir.join("out.aac");
    let st = std::process::Command::new(ffmpeg_bin())
        .args(["-y", "-i"])
        .arg(video_path)
        .args(["-vn", "-acodec", "aac", "-b:a", "128k"])
        .arg(&aac_path)
        .status()
        .map_err(|_| FFMPEG_MISSING.to_string())?;
    if !st.success() {
        return Err("Không trích được audio (ffmpeg lỗi)".to_string());
    }
    if std::fs::metadata(&aac_path).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err("Không trích được audio (buffer rỗng)".to_string());
    }
    Ok(aac_path)
}

/// Chuyển file MP3 thành AAC (voice note Zalo) bằng ffmpeg, đồng bộ.
/// Chạy blocking (ffmpeg đồng bộ) nên caller phải gọi trong spawn_blocking
/// (như `extract_aac` trên). File AAC nằm cạnh MP3, cùng tên gốc
/// (`<tên>.aac`); lỗi ffmpeg / thiếu file trả đúng câu lỗi để caller in.
/// Port bước convert của JS `utils/media.js::processAudio` (mp3 → aac
/// 128k) mà luồng nhạc `/scl` dùng trước khi upload voice.
pub fn mp3_to_aac(mp3_path: &Path) -> Result<PathBuf, String> {
    if !mp3_path.exists() {
        return Err("Không tìm thấy file MP3 để chuyển sang AAC".to_string());
    }
    let aac_path = mp3_path.with_extension("aac");
    let st = std::process::Command::new(ffmpeg_bin())
        .args(["-y", "-i"])
        .arg(mp3_path)
        .args(["-acodec", "aac", "-b:a", "128k"])
        .arg(&aac_path)
        .status()
        .map_err(|_| FFMPEG_MISSING.to_string())?;
    if !st.success() {
        return Err("Không chuyển được MP3 sang AAC".to_string());
    }
    if std::fs::metadata(&aac_path).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err("Không chuyển được MP3 sang AAC (file rỗng)".to_string());
    }
    Ok(aac_path)
}

/// Chạy trọn lệnh getvoice: tải video → kiểm tra có tiếng → trích AAC.
/// Trả `Voice{path}` — router/listen cần đường gửi voice (xem đầu file).
pub async fn getvoice_run(http: &reqwest::Client, quote: Option<&QuotedMedia>) -> MediaOutcome {
    let Some(media) = quote else {
        return MediaOutcome::text("❌ Hãy reply tin video cần trích audio.");
    };
    let Some(video_url) = media.video.as_ref().or(media.file.as_ref()) else {
        return MediaOutcome::text(hint("video"));
    };
    // 1) Tải video (timeout 120s như JS).
    let bytes = match http_get(http, video_url, 120, &[], 100 * 1024 * 1024).await {
        Ok((b, _, status)) if status >= 200 && status < 300 => b,
        Ok((_, _, status)) => {
            return MediaOutcome::text(format!("❌ Trích audio thất bại: HTTP {status}"));
        }
        Err(e) => return MediaOutcome::text(format!("❌ Trích audio thất bại: {e}")),
    };
    let video_path = temp_file("gvo_in", "mp4");
    if std::fs::write(&video_path, &bytes).is_err() {
        return MediaOutcome::text("❌ Trích audio thất bại: không ghi được file tạm");
    }
    // 2)+3) Probe + trích AAC trong task blocking (ffmpeg đồng bộ, 180s như JS).
    let work = tokio::task::spawn_blocking(move || {
        let has_audio = video_has_audio(&video_path)?;
        if !has_audio {
            return Err("__NO_AUDIO__".to_string());
        }
        let tmp_dir = video_path.parent().unwrap_or(Path::new("/tmp")).to_path_buf();
        extract_aac(&video_path, &tmp_dir)
    });
    match tokio::time::timeout(Duration::from_secs(180), work).await {
        Ok(Ok(Ok(aac_path))) => MediaOutcome::Voice { path: aac_path },
        Ok(Ok(Err(e))) if e == "__NO_AUDIO__" => {
            MediaOutcome::text("❌ Video này không có tiếng nên không trích được audio.")
        }
        Ok(Ok(Err(e))) => MediaOutcome::text(format!("❌ Trích audio thất bại: {e}")),
        Ok(Err(e)) => MediaOutcome::text(format!("❌ Trích audio thất bại: {e}")),
        Err(_) => MediaOutcome::text("❌ Trích audio thất bại: quá thời gian 180s"),
    }
}

// ---------------------------------------------------------------------------
// Disk cache media (API RIÊNG, nhóm F) — vdgirl/autosend/hon
// ---------------------------------------------------------------------------
//
// File tĩnh của các lệnh media (video Mixkit, GIF Imgur) trước đây tải
// lại từ host ngoài MỖI lần gọi. Nay tải 1 lần rồi lưu local ở
// `data/media_cache/` (override bằng env `MEDIA_CACHE_DIR`), lần sau
// đọc từ ổ cứng — cùng mẫu với cache khung `data/discord_decor` của
// router. Đây là GIẢM gọi, KHÔNG phải riêng hoàn toàn: file chưa có
// trong cache thì vẫn phải tải 1 lần đầu từ host gốc (Mixkit/Imgur),
// vì 45 video + 64 GIF không nhét được vào repo (file nhị phân lớn,
// push-files chỉ nhận text). File gửi đi vẫn là file TẠM riêng
// (router hẹn dọn sau khi gửi) — file cache KHÔNG BAO GIỜ bị xóa bởi
// đường gửi, chỉ ghi đè khi tải lại.
//
// Tên file cache ổn định theo URL: `{hash16}.{ext}` (DefaultHasher của
// URL đầy đủ) — không dùng tên gốc trong URL để tránh path traversal
// (URL thêm bằng `/add gif` là do user nhập).
//
// Kích thước tối đa: 45 video Mixkit ~1.6MB ≈ 72MB + 64 GIF autosend
// + 2 GIF hon (mỗi GIF Imgur thường <10MB) — cache chỉ tăng khi gặp
// URL mới, không tự xóa. `data/*` đã chặn trong .gitignore nên cache
// không bao giờ lọt vào commit.

/// Thư mục cache disk cho file media (vdgirl/autosend/hon).
pub fn media_cache_dir() -> PathBuf {
    std::env::var("MEDIA_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("data/media_cache"))
}

/// Đuôi file từ URL (chỉ nhận đuôi media đã biết, còn lại `bin`).
fn media_cache_ext(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp4" => "mp4",
        "gif" => "gif",
        "jpg" | "jpeg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        _ => "bin",
    }
}

fn media_cache_path_in(dir: &Path, url: &str) -> PathBuf {
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    dir.join(format!("{:016x}.{}", h.finish(), media_cache_ext(url)))
}

fn media_disk_cache_get_in(dir: &Path, url: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(media_cache_path_in(dir, url)).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(bytes)
}

fn media_disk_cache_put_in(dir: &Path, url: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let dest = media_cache_path_in(dir, url);
    // Ghi qua file tạm + rename để 2 task tải song song không ghi dở
    // lên nhau; lỗi ổ đĩa thì bỏ qua im lặng (lần sau tải lại).
    let tmp = dest.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &dest);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Đường dẫn file cache ổn định cho 1 URL (dùng chung cho cả media.rs
/// lẫn router/autosend — cùng 1 URL thì cùng 1 file cache).
pub fn media_cache_path(url: &str) -> PathBuf {
    media_cache_path_in(&media_cache_dir(), url)
}

/// Đọc file media từ disk cache (rỗng/hỏng → None để caller tải lại).
pub fn media_disk_cache_get(url: &str) -> Option<Vec<u8>> {
    media_disk_cache_get_in(&media_cache_dir(), url)
}

/// Ghi file media vào disk cache — best-effort (xem `media_disk_cache_put_in`).
pub fn media_disk_cache_put(url: &str, bytes: &[u8]) {
    media_disk_cache_put_in(&media_cache_dir(), url, bytes)
}

// ---------------------------------------------------------------------------
// girl — Ảnh ngẫu nhiên (JS: plugins/commands/girl.js)
// ---------------------------------------------------------------------------

// Cache ảnh trong bộ nhớ — port đúng JS: TTL 1h, tối đa 12 ảnh, 24MB,
// không cache ảnh >4MB, LRU (ảnh vừa dùng đưa lên cuối).
const GIRL_CACHE_TTL: Duration = Duration::from_secs(3600);
const GIRL_CACHE_MAX_ENTRIES: usize = 12;
const GIRL_CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;
const GIRL_CACHE_MAX_SINGLE: usize = 4 * 1024 * 1024;

struct CachedImage {
    bytes: Vec<u8>,
    ext: &'static str,
    created: Instant,
}

struct GirlCache {
    map: HashMap<String, CachedImage>,
    bytes: usize,
}

static GIRL_CACHE: OnceLock<Mutex<GirlCache>> = OnceLock::new();

fn girl_cache() -> &'static Mutex<GirlCache> {
    GIRL_CACHE.get_or_init(|| {
        Mutex::new(GirlCache {
            map: HashMap::new(),
            bytes: 0,
        })
    })
}

fn girl_cache_get(url: &str) -> Option<(Vec<u8>, &'static str)> {
    let mut cache = girl_cache().lock().ok()?;
    if !cache.map.contains_key(url) {
        return None;
    }
    let entry = cache.map.remove(url)?;
    if entry.created.elapsed() > GIRL_CACHE_TTL {
        cache.bytes = cache.bytes.saturating_sub(entry.bytes.len());
        return None;
    }
    // LRU: xóa + chèn lại để làm mới vị trí.
    let out = (entry.bytes.clone(), entry.ext);
    cache.map.insert(url.to_string(), entry);
    Some(out)
}

fn girl_cache_put(url: &str, bytes: Vec<u8>, ext: &'static str) {
    if bytes.len() > GIRL_CACHE_MAX_SINGLE {
        return;
    }
    let mut cache = match girl_cache().lock() {
        Ok(c) => c,
        Err(_) => return,
    };
    if let Some(old) = cache.map.remove(url) {
        cache.bytes = cache.bytes.saturating_sub(old.bytes.len());
    }
    cache.bytes += bytes.len();
    cache.map.insert(
        url.to_string(),
        CachedImage {
            bytes,
            ext,
            created: Instant::now(),
        },
    );
    // Evict entry cũ nhất (theo thời gian tạo) tới khi vừa giới hạn.
    while cache.map.len() > GIRL_CACHE_MAX_ENTRIES || cache.bytes > GIRL_CACHE_MAX_BYTES {
        let oldest = cache
            .map
            .iter()
            .min_by_key(|(_, e)| e.created)
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                if let Some(old) = cache.map.remove(&k) {
                    cache.bytes = cache.bytes.saturating_sub(old.bytes.len());
                }
            }
            None => break,
        }
    }
}

/// Thử 1 nguồn ảnh girl (cache trước, rồi tải) — dùng cho race song song.
/// Thứ tự: RAM cache (nhanh, TTL 1h) → disk cache `data/media_cache/`
/// (API RIÊNG vòng 2: sống qua restart, ảnh đã tải thì không gọi Imgur
/// nữa — như vdgirl/hon) → tải mới rồi ghi cả 2 cache.
async fn try_girl_source(
    http: &reqwest::Client,
    url: &str,
) -> Result<(Vec<u8>, &'static str), String> {
    if let Some(cached) = girl_cache_get(url) {
        return Ok(cached);
    }
    if let Some(bytes) = media_disk_cache_get(url) {
        if let Some(ext) = detect_image_ext(&bytes) {
            girl_cache_put(url, bytes.clone(), ext);
            return Ok((bytes, ext));
        }
    }
    let (bytes, _, status) = http_get(
        http,
        url,
        10,
        &[
            ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36"),
            ("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8"),
        ],
        10 * 1024 * 1024,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("Nguồn ảnh trả HTTP {status}"));
    }
    let ext = detect_image_ext(&bytes)
        .ok_or_else(|| "Nguồn không trả về ảnh JPEG, PNG hoặc WebP hợp lệ".to_string())?;
    girl_cache_put(url, bytes.clone(), ext);
    media_disk_cache_put(url, &bytes);
    Ok((bytes, ext))
}

/// Chạy trọn lệnh girl: chọn ngẫu nhiên, thử tối đa 4 nguồn (như JS).
/// 4 nguồn chạy SONG SONG, lấy cái thành công đầu tiên (trước đây thử
/// tuần tự 10s/nguồn → worst 40s; nay worst ~10s, thường 0.3–2s).
pub async fn girl_run(http: &reqwest::Client, assets: &MediaAssets) -> MediaOutcome {
    if assets.girl_urls.is_empty() {
        return MediaOutcome::text("❌ Hiện chưa có ảnh để gửi.");
    }
    let start = rand::Rng::gen_range(&mut rand::thread_rng(), 0..assets.girl_urls.len());
    let attempts = 4usize.min(assets.girl_urls.len());
    let mut set = tokio::task::JoinSet::new();
    for i in 0..attempts {
        let url = assets.girl_urls[(start + i) % assets.girl_urls.len()].clone();
        let client = http.clone();
        set.spawn(async move { try_girl_source(&client, &url).await });
    }
    let mut last_err: Option<String> = None;
    let mut selected: Option<(Vec<u8>, &'static str)> = None;
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok(found)) => {
                selected = Some(found);
                set.abort_all();
                break;
            }
            Ok(Err(e)) => last_err = Some(e),
            Err(_) => {}
        }
    }
    let Some((bytes, ext)) = selected else {
        let msg = last_err.unwrap_or_else(|| "Không có nguồn ảnh hợp lệ.".to_string());
        return MediaOutcome::text(format!(
            "❌ Không thể tải/gửi ảnh lúc này: {}",
            msg.chars().take(160).collect::<String>()
        ));
    };
    let path = temp_file("girl", ext);
    match std::fs::write(&path, &bytes) {
        Ok(()) => MediaOutcome::file("📷 Ảnh ngẫu nhiên", path),
        Err(e) => MediaOutcome::text(format!(
            "❌ Không thể tải/gửi ảnh lúc này: {}",
            e.to_string().chars().take(160).collect::<String>()
        )),
    }
}

// ---------------------------------------------------------------------------
// hon — Hôn người được tag (JS: plugins/commands/hon.js)
// ---------------------------------------------------------------------------

/// Chạy trọn lệnh hon: cần tag người nhận; gif ngẫu nhiên từ hon.json.
pub async fn hon_run<F, Fut>(
    http: &reqwest::Client,
    assets: &MediaAssets,
    mention_uid: Option<&str>,
    fetch_profile: F,
) -> MediaOutcome
where
    F: Fn(&str) -> Fut,
    Fut: std::future::Future<Output = Option<UserProfile>>,
{
    let Some(receiver) = mention_uid else {
        return MediaOutcome::text("❌ Bạn cần tag người muốn hôn!");
    };
    let receiver = receiver.to_string();
    let profile = fetch_profile(&receiver).await;
    let Some(profile) = profile else {
        return MediaOutcome::text(
            "❌ Không thể gửi hành động hôn: Không đọc được hồ sơ người được tag.",
        );
    };
    if assets.hon_urls.is_empty() {
        return MediaOutcome::text("❌ Không thể gửi hành động hôn: không có gif.");
    }
    let link =
        &assets.hon_urls[rand::Rng::gen_range(&mut rand::thread_rng(), 0..assets.hon_urls.len())];
    let name = if profile.display_name.is_empty() {
        receiver.clone()
    } else {
        profile.display_name.clone()
    };
    // GIF đã có trong disk cache thì dùng luôn, không gọi Imgur nữa;
    // chưa có thì tải 1 lần rồi lưu cache cho lần sau (như vdgirl).
    let cached_bytes = media_disk_cache_get(link);
    let bytes = match cached_bytes {
        Some(b) => b,
        None => match http_get(
            http,
            link,
            20,
            &[
                ("User-Agent", "Mozilla/5.0"),
                ("Referer", "https://imgur.com/"),
                ("Accept", "image/*,*/*;q=0.8"),
            ],
            10 * 1024 * 1024,
        )
        .await
        {
            Ok((bytes, _, status)) if (200..300).contains(&status) && !bytes.is_empty() => {
                media_disk_cache_put(link, &bytes);
                bytes
            }
            Ok((_, _, _)) => {
                return MediaOutcome::text(
                    "❌ Không thể gửi hành động hôn: Ảnh động tải về rỗng.",
                );
            }
            Err(e) => {
                return MediaOutcome::text(format!("❌ Không thể gửi hành động hôn: {e}"));
            }
        },
    };
    let path = temp_file("hon", "gif");
    match std::fs::write(&path, &bytes) {
        Ok(()) => MediaOutcome::File {
            text: format!("{name} 𝗕𝗮𝗲 𝗰𝗵𝗼 𝗮𝗻𝗵 𝘁𝗵𝗼̛𝗺 𝗺𝗼̣̂𝘁 𝗰𝗮́𝗶 𝗻𝗲̀ 💞"),
            path,
            mention_uid: Some(receiver),
        },
        Err(e) => MediaOutcome::text(format!("❌ Không thể gửi hành động hôn: {e}")),
    }
}

// ---------------------------------------------------------------------------
// vdgirl — Video ngẫu nhiên (JS: plugins/commands/vdgirl.js)
// ---------------------------------------------------------------------------

/// Thử 1 nguồn video vdgirl — dùng cho race song song.
/// Cache disk trước (xem `media_disk_cache_get`): video đã tải rồi thì
/// không gọi Mixkit nữa; chưa có thì tải rồi lưu cache cho lần sau.
async fn try_vdgirl_source(http: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    if let Some(bytes) = media_disk_cache_get(url) {
        // Không còn Content-Type gốc — validate bằng magic `ftyp`
        // (`is_video` chấp nhận magic khi ct rỗng).
        if is_video(&bytes, "") {
            return Ok(bytes);
        }
    }
    let (bytes, ct, status) = http_get(
        http,
        url,
        15,
        &[
            ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36"),
            ("Referer", "https://assets.mixkit.co/"),
            ("Accept", "video/mp4,video/*;q=0.9,application/octet-stream;q=0.8,*/*;q=0.5"),
        ],
        100 * 1024 * 1024,
    )
    .await?;
    if status >= 400 {
        return Err(format!("Nguồn video trả HTTP {status}"));
    }
    if !is_video(&bytes, &ct) {
        return Err(format!(
            "Nguồn không trả về video hợp lệ ({})",
            if ct.is_empty() { "không rõ định dạng" } else { &ct }
        ));
    }
    // Video hợp lệ thì lưu disk cache cho lần sau (best-effort).
    media_disk_cache_put(url, &bytes);
    Ok(bytes)
}

/// Số nguồn thử song song mỗi lần gọi /vdgirl — tăng từ 3 lên 5
/// (xem chú thích ở `vdgirl_run`).
pub const VDGIRL_ATTEMPTS: usize = 5;

/// Chạy trọn lệnh vdgirl: chọn ngẫu nhiên, thử tối đa 5 nguồn.
/// 5 nguồn chạy SONG SONG, lấy cái thành công đầu tiên (trước đây thử
/// tuần tự 15s/nguồn → worst 45s; nay worst ~15s). Tăng từ 3 lên 5
/// vì danh sách catbox cũ chập chờn: kiểm tra 2026-11-28, 2 lần chạy
/// cách nhau vài phút đều chỉ còn 19/45 link sống (1 link 404 thật,
/// 25 link proxy trả empty-reply) mà TẬP link sống còn đổi giữa 2 lần
/// chạy — cùng 1 URL lúc trả 206 lúc ProxyError, nên không giữ được
/// link catbox nào chắc chắn. Danh sách đã thay TOÀN BỘ 45 link bằng
/// preview 360p của Mixkit (assets.mixkit.co, mục woman/girl/dancing),
/// kiểm chứng 53/53 link trả 206 + video/mp4 + magic ftyp, tải thử
/// file đầy đủ 1.6MB/2s (h264 640x360, 26s) — tỉ lệ trượt ~0.
/// Cap 100MB lỗi sớm ngay khi đang tải thay vì kiểm tra sau khi tải xong.
/// Disk cache (API RIÊNG, nhóm F): mỗi URL tải 1 lần rồi lưu
/// `data/media_cache/` (`try_vdgirl_source`) — lần sau đọc từ ổ cứng,
/// không gọi Mixkit nữa; video chưa có trong cache vẫn tải 1 lần đầu.
pub async fn vdgirl_run(http: &reqwest::Client, assets: &MediaAssets) -> MediaOutcome {
    if assets.vdgirl_urls.is_empty() {
        return MediaOutcome::text("❌ Chưa có nguồn video.");
    }
    let start = rand::Rng::gen_range(&mut rand::thread_rng(), 0..assets.vdgirl_urls.len());
    let attempts = VDGIRL_ATTEMPTS.min(assets.vdgirl_urls.len());
    let mut set = tokio::task::JoinSet::new();
    for i in 0..attempts {
        let url = assets.vdgirl_urls[(start + i) % assets.vdgirl_urls.len()].clone();
        let client = http.clone();
        set.spawn(async move {
            let r = try_vdgirl_source(&client, &url).await;
            (url, r)
        });
    }
    let mut last_err: Option<String> = None;
    let mut downloaded: Option<Vec<u8>> = None;
    while let Some(res) = set.join_next().await {
        match res {
            Ok((_, Ok(bytes))) => {
                downloaded = Some(bytes);
                set.abort_all();
                break;
            }
            // Ghi rõ từng nguồn fail vì sao (URL + lý do) để lần sau
            // soi log là ra ngay, thay vì chỉ giữ lỗi cuối cùng.
            Ok((url, Err(e))) => {
                println!("[vdgirl] nguồn {url} lỗi: {e}");
                last_err = Some(e);
            }
            Err(_) => {}
        }
    }
    let Some(bytes) = downloaded else {
        let msg = last_err.unwrap_or_else(|| "Không có nguồn video khả dụng.".to_string());
        return MediaOutcome::text(format!(
            "❌ Không thể tải/gửi video: {}",
            msg.chars().take(180).collect::<String>()
        ));
    };
    let size_mb = bytes.len() as f64 / 1_048_576.0;
    if size_mb > 100.0 {
        return MediaOutcome::text(format!(
            "❌ Không thể tải/gửi video: Video quá lớn ({size_mb:.1}MB > 100MB), Zalo không nhận."
        ));
    }
    let path = temp_file("vdgirl", "mp4");
    match std::fs::write(&path, &bytes) {
        Ok(()) => {
            // Kiểm tra file tạm còn sống + đủ byte trước khi trả về:
            // đường gửi đọc file sau nên file rỗng/mất sẽ thành lỗi
            // im lặng ở khâu gửi.
            match std::fs::metadata(&path) {
                Ok(md) if md.len() == bytes.len() as u64 => {
                    println!("[vdgirl] đã ghi {} ({size_mb:.1}MB)", path.display());
                    MediaOutcome::file("🎥 Video ngẫu nhiên", path)
                }
                Ok(md) => MediaOutcome::text(format!(
                    "❌ Không thể tải/gửi video: file tạm ghi thiếu ({} / {} byte).",
                    md.len(),
                    bytes.len()
                )),
                Err(e) => MediaOutcome::text(format!(
                    "❌ Không thể tải/gửi video: không đọc được file tạm: {}",
                    e.to_string().chars().take(120).collect::<String>()
                )),
            }
        }
        Err(e) => MediaOutcome::text(format!(
            "❌ Không thể tải/gửi video: {}",
            e.to_string().chars().take(180).collect::<String>()
        )),
    }
}

// ---------------------------------------------------------------------------
// infofb — Thông tin người dùng Facebook (JS: plugins/commands/infofb.js)
// ---------------------------------------------------------------------------

/// Rút gọn số như JS shortNum: >=1e6 → "x.xM", >=1e3 → "xK".
pub fn short_num(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{}K", n / 1_000)
    } else {
        format!("{n}")
    }
}

/// Parse target Facebook từ username/uid/link — port JS parseTarget.
/// Khác 1 điểm có chủ ý: link profile.php?id=4 được rút ra uid "4"
/// (bản JS qua các bước strip sẽ còn lại "profile.php" và fetch lỗi).
pub fn parse_fb_target(raw: &str) -> String {
    let mut s = raw.trim().trim_start_matches('@').to_string();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(scheme) {
            let rest = rest.to_string();
            // Bỏ subdomain www/m/web/business + facebook.com/
            for host in [
                "www.facebook.com/",
                "m.facebook.com/",
                "web.facebook.com/",
                "business.facebook.com/",
                "facebook.com/",
            ] {
                if let Some(after) = rest.strip_prefix(host) {
                    s = after.to_string();
                    break;
                }
            }
            if s == rest {
                // Không phải facebook.com — giữ nguyên phần sau scheme.
                s = rest;
            }
            break;
        }
    }
    // profile.php?id=4 → lấy id.
    if let Some(q) = s.split('?').nth(1) {
        for part in q.split('&') {
            if let Some(id) = part.strip_prefix("id=") {
                if !id.is_empty() {
                    return id.to_string();
                }
            }
        }
    }
    // Bỏ query, bỏ slash cuối, lấy đoạn path đầu tiên.
    let no_query = s.split('?').next().unwrap_or(&s).to_string();
    let trimmed = no_query.trim_end_matches('/').to_string();
    trimmed
        .split('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

/// Dữ liệu thẻ info Facebook (oEmbed gốc Facebook).
#[derive(Debug, Clone, Default)]
pub struct FbInfo {
    pub name: String,
    pub username: String,
    pub avatar_url: String,
    pub bio: String,
    pub followers: u64,
    pub likes: u64,
}

#[derive(serde::Deserialize, Default)]
struct OEmbed {
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    author_url: Option<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    followers: Option<u64>,
    #[serde(default)]
    likes: Option<u64>,
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn fb_url_for(target: &str) -> String {
    if !target.is_empty() && target.chars().all(|c| c.is_ascii_digit()) {
        format!("https://www.facebook.com/profile.php?id={target}")
    } else {
        format!("https://www.facebook.com/{target}")
    }
}

/// Lấy oEmbed gốc của Facebook (plugins oEmbed), không qua trung gian.
/// Trước đây fallback noembed khi FB oEmbed lỗi — đã bỏ: FB oEmbed lỗi
/// (thường 400 do cần token) thì /infofb báo lỗi như cũ.
async fn fetch_oembed(http: &reqwest::Client, fb_url: &str) -> Result<OEmbed, String> {
    let encoded = percent_encode(fb_url);
    let fb_endpoint = format!("https://www.facebook.com/plugins/oembed?url={encoded}");
    let try_fetch = |url: String| async move {
        let resp = http
            .get(&url)
            .timeout(Duration::from_secs(20))
            .send()
            .await;
        match resp {
            Ok(r) if r.status().is_success() => {
                let bytes = r.bytes().await.map_err(|e| e.to_string())?;
                serde_json::from_slice::<OEmbed>(&bytes).map_err(|e| e.to_string())
            }
            Ok(r) => Err(format!("HTTP {}", r.status())),
            Err(e) => Err(e.to_string()),
        }
    };
    try_fetch(fb_endpoint).await
}

/// Spec JSON cho thẻ infofb — cùng rows như JS (giới tính/sinh nhật/địa điểm
/// oEmbed không có nên luôn "Không công khai"; link cắt tối đa 46 ký tự).
pub fn infofb_card_spec(info: &FbInfo, target: &str) -> Value {
    let link = if !info.bio.is_empty() {
        info.bio.chars().take(46).collect::<String>()
    } else if !info.username.is_empty() {
        format!("@{}", info.username)
    } else {
        target.to_string()
    };
    json!({
        "type": "infofb",
        "name": info.name,
        "avatarUrl": info.avatar_url,
        "rows": [
            ["» Người theo dõi", short_num(info.followers)],
            ["» Lượt thích", short_num(info.likes)],
            ["» Giới tính", "Không công khai"],
            ["» Sinh nhật", "Không công khai"],
            ["» Địa điểm", "Không công khai"],
            ["» ID", if info.username.is_empty() { target.to_string() } else { info.username.clone() }],
        ],
        "link": link,
    })
}

/// Chạy trọn lệnh infofb: parse target → oEmbed → spec thẻ Canvas.
/// Lỗi fetch → đúng câu JS: error hoặc "Không lấy được hồ sơ {target}".
pub async fn infofb_run(http: &reqwest::Client, prefix: &str, args: &[String]) -> MediaOutcome {
    let Some(raw) = args.first() else {
        return MediaOutcome::text(format!(
            "Cách dùng:\n{prefix}infofb <username> (vd: zuck)\n{prefix}infofb <uid> (vd: 4)\n{prefix}infofb <link facebook>"
        ));
    };
    let target = parse_fb_target(raw);
    if target.is_empty() {
        return MediaOutcome::text(format!("Không đọc được target từ: {raw}"));
    }
    let fb_url = fb_url_for(&target);
    match fetch_oembed(http, &fb_url).await {
        Ok(o) => {
            let username = o
                .author_url
                .as_deref()
                .and_then(|u| u.rsplit('/').next().map(|s| s.to_string()))
                .unwrap_or_default();
            let info = FbInfo {
                name: o.author_name.clone().unwrap_or_else(|| target.clone()),
                username,
                avatar_url: o.thumbnail_url.clone().unwrap_or_default(),
                bio: o.description.clone().unwrap_or_default(),
                followers: o.followers.unwrap_or(0),
                likes: o.likes.unwrap_or(0),
            };
            MediaOutcome::Card {
                spec: infofb_card_spec(&info, &target),
            }
        }
        Err(e) => MediaOutcome::text(format!("Không lấy được hồ sơ {target}: {e}")),
    }
}

// ---------------------------------------------------------------------------
// adc — Áp dụng code / tải code lên (JS: plugins/commands/adc.js, role 2)
// ---------------------------------------------------------------------------

/// Kiểm tra tên file hợp lệ — port JS getSafePluginPath (chỉ [a-zA-Z0-9_-],
/// không cho vượt thư mục plugin). Trả tên đã bỏ đuôi .js, hoặc None.
pub fn adc_safe_name(name: &str) -> Option<String> {
    let name = name.strip_suffix(".js").unwrap_or(name);
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(name.to_string())
}

pub const ADC_INVALID_NAME: &str = "Tên file không hợp lệ hoặc đường dẫn vượt ngoài thư mục plugin. Chỉ cho phép chữ cái, số, gạch dưới và gạch ngang.";

/// Upload code lên paste riêng của bot (TTL 7 ngày của
/// kho paste RAM-only trên server panel).
/// POST text thuần lên `{base}/paste`, trả link `{base}/paste/{id}`.
pub async fn adc_upload_paste(
    http: &reqwest::Client,
    paste_base_url: &str,
    code: &str,
) -> Result<String, String> {
    let base = paste_base_url.trim_end_matches('/');
    let resp = http
        .post(format!("{base}/paste"))
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("User-Agent", "Mozilla/5.0")
        .body(code.to_string())
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Không thể upload lên paste riêng: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Không thể upload lên paste riêng: HTTP {}",
            resp.status()
        ));
    }
    let text = resp.text().await.map_err(|_| {
        "Không thể upload lên paste riêng: Phản hồi không hợp lệ từ server.".to_string()
    })?;
    // text + from_str thay vì resp.json(): commands không bật feature
    // `json` của reqwest (xem tiktok.rs), tránh lệ thuộc feature unification.
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
        "Không thể upload lên paste riêng: Phản hồi không hợp lệ từ server.".to_string()
    })?;
    match v.get("url").and_then(|u| u.as_str()) {
        Some(url) if !url.is_empty() => Ok(url.to_string()),
        _ => Err(
            "Không thể upload lên paste riêng: Phản hồi không hợp lệ từ server.".to_string(),
        ),
    }
}

/// Lấy code thô từ link paste riêng của bot (`{base}/paste/{id}`).
/// Link tự chứa base (localhost hoặc Funnel) nên GET thẳng URL đó.
async fn adc_fetch_paste(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let resp = http
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

/// Trích code trong khối .language-js của trang buildtool/tinyurl.
/// JS dùng cheerio; ở đây làm bằng string thuần (không có crate HTML).
pub fn adc_extract_code_block(html: &str) -> Option<String> {
    // Tìm class language-js rồi lấy nội dung trong thẻ code/pre gần nhất.
    let lower = html.to_lowercase();
    let marker = lower.find("language-js")?;
    let after = &html[marker..];
    // Tìm '>' kết thúc thẻ mở.
    let gt = after.find('>')?;
    let mut content = &after[gt + 1..];
    // Bỏ qua các thẻ mở lồng nhau (vd <pre class="language-js"><code>...).
    loop {
        let trimmed = content.trim_start();
        if trimmed.starts_with('<') && !trimmed.starts_with("</") {
            match trimmed.find('>') {
                Some(end) => content = &trimmed[end + 1..],
                None => break,
            }
        } else {
            content = trimmed;
            break;
        }
    }
    // Kết thúc ở </code> hoặc </pre> gần nhất.
    let lower_content = content.to_lowercase();
    let end = lower_content
        .find("</code>")
        .or_else(|| lower_content.find("</pre>"))
        .unwrap_or(content.len());
    let raw = content[..end].trim();
    if raw.is_empty() {
        return None;
    }
    Some(html_unescape(raw))
}

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// Tải file từ URL về đường dẫn đích (Google Drive) — port JS downloadFile.
async fn adc_download_file(http: &reqwest::Client, url: &str, dest: &Path) -> Result<(), String> {
    let (bytes, _, status) = http_get(http, url, 60, &[], 50 * 1024 * 1024).await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    // plugins/commands không có sẵn trong repo Rust (chỉ bản JS cũ mới có) —
    // tạo thư mục trước khi ghi, nếu không std::fs::write lỗi ENOENT.
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(dest, &bytes).map_err(|e| e.to_string())
}

/// Chạy trọn lệnh adc (role 2 — router kiểm tra quyền trước khi gọi).
/// `quoted_text`: nội dung tin được reply (JS lấy từ messageCache qua cliMsgId).
/// `plugin_dir`: thư mục plugins/commands để đọc/ghi file .js.
pub async fn adc_run(
    env: &MediaEnv<'_>,
    args: &[String],
    quoted_text: Option<&str>,
) -> MediaOutcome {
    if args.is_empty() {
        return MediaOutcome::text("Vui lòng nhập tên file hoặc reply link chứa code!");
    }
    let Some(name) = adc_safe_name(&args[0]) else {
        return MediaOutcome::text(ADC_INVALID_NAME);
    };
    let file_path = env.plugin_dir.join(format!("{name}.js"));

    // Có reply link → tải code từ link rồi ghi file.
    if let Some(link) = quoted_text
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
    {
        let url = extract_first_url(&link);
        let Some(url) = url else {
            return MediaOutcome::text("Vui lòng chỉ reply 1 link hợp lệ!");
        };
        if url.contains("/paste/") {
            return match adc_fetch_paste(env.http, &url).await {
                Ok(code) => adc_write_plugin(&file_path, &name, &code),
                Err(e) => MediaOutcome::text(format!("Lỗi khi xử lý: {e}")),
            };
        }
        if url.contains("buildtool") || url.contains("tinyurl.com") {
            return match http_get(env.http, &url, 30, &[("User-Agent", "Mozilla/5.0")], 5 * 1024 * 1024).await {
                Ok((bytes, _, _)) => {
                    let html = String::from_utf8_lossy(&bytes).to_string();
                    match adc_extract_code_block(&html) {
                        Some(code) => adc_write_plugin(&file_path, &name, &code),
                        None => MediaOutcome::text("Không tìm thấy code trong trang."),
                    }
                }
                Err(e) => MediaOutcome::text(format!("Lỗi khi xử lý: {e}")),
            };
        }
        if url.contains("drive.google") {
            let Some(id) = extract_drive_id(&url) else {
                return MediaOutcome::text("Không lấy được ID từ link Google Drive.");
            };
            let dl = format!("https://drive.google.com/u/0/uc?id={id}&export=download");
            return match adc_download_file(env.http, &dl, &file_path).await {
                Ok(()) => MediaOutcome::text(format!(
                    "Đã tải plugin \"{name}.js\". ⚠️ Cảnh báo: tính năng tải code từ link chỉ dành cho admin, có nguy cơ RCE - chỉ chạy code từ nguồn tin cậy. File .js chỉ được lưu vào plugins/commands, bot Rust không nạp/chạy được lệnh .js lúc chạy."
                )),
                Err(e) => MediaOutcome::text(format!("Lỗi khi xử lý: {e}")),
            };
        }
        return MediaOutcome::text("Không hỗ trợ link này.");
    }

    // Không reply link → đọc file plugin rồi upload paste riêng.
    match std::fs::read_to_string(&file_path) {
        Ok(code) => match adc_upload_paste(env.http, env.paste_base_url, &code).await {
            Ok(url) => MediaOutcome::text(url),
            Err(e) => MediaOutcome::text(e),
        },
        Err(_) => MediaOutcome::text(format!("Không tìm thấy file \"{name}.js\" để upload.")),
    }
}

fn adc_write_plugin(file_path: &Path, name: &str, code: &str) -> MediaOutcome {
    // plugins/commands không có sẵn trong repo Rust (chỉ bản JS cũ mới có) —
    // tạo thư mục trước khi ghi, nếu không std::fs::write lỗi ENOENT và
    // /adc luôn trả "Không thể ghi file" khi chạy live.
    if let Some(parent) = file_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return MediaOutcome::text(format!("Không thể ghi file \"{name}.js\" ({e})."));
        }
    }
    match std::fs::write(file_path, code) {
        Ok(()) => MediaOutcome::text(format!(
            "Đã tải plugin \"{name}.js\". ⚠️ Cảnh báo: tính năng ghi code từ link chỉ dành cho admin, có nguy cơ RCE - chỉ áp dụng code bạn tin cậy. File .js chỉ được lưu vào plugins/commands, bot Rust không nạp/chạy được lệnh .js lúc chạy."
        )),
        Err(e) => MediaOutcome::text(format!("Không thể ghi file \"{name}.js\" ({e}).")),
    }
}

/// URL http(s) đầu tiên trong text — port JS `link.match(/https?:\/\/[^\s]+/g)`.
pub fn extract_first_url(text: &str) -> Option<String> {
    for prefix in ["https://", "http://"] {
        if let Some(idx) = text.find(prefix) {
            let rest = &text[idx..];
            let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
            let url = &rest[..end];
            if url.len() > prefix.len() {
                return Some(url.to_string());
            }
        }
    }
    None
}

/// ID file Google Drive: dãy [-\w]{25,} đầu tiên — port JS.
pub fn extract_drive_id(url: &str) -> Option<String> {
    let mut cur = String::new();
    for ch in url.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            cur.push(ch);
        } else {
            if cur.len() >= 25 {
                return Some(cur);
            }
            cur.clear();
        }
    }
    if cur.len() >= 25 {
        return Some(cur);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getavt_plan_giong_js() {
        assert_eq!(getavt_plan(&[], "111", None), GetavtPlan::Help);
        assert_eq!(
            getavt_plan(&["id".into(), "123456".into()], "111", None),
            GetavtPlan::Uid("123456".into())
        );
        assert_eq!(
            getavt_plan(&["id".into()], "111", None),
            GetavtPlan::Err("⚠️ Vui lòng nhập uid cần get avatar.".into())
        );
        assert_eq!(
            getavt_plan(&["id".into(), "abc".into()], "111", None),
            GetavtPlan::Err("⚠️ Vui lòng nhập uid cần get avatar.".into())
        );
        assert_eq!(
            getavt_plan(&["user".into()], "999999", None),
            GetavtPlan::Uid("999999".into())
        );
        assert_eq!(
            getavt_plan(&["user".into()], "999999", Some("555555")),
            GetavtPlan::Uid("555555".into())
        );
        assert_eq!(
            getavt_plan(&["777777".into()], "111", None),
            GetavtPlan::Uid("777777".into())
        );
        assert_eq!(
            getavt_plan(&["xyz".into()], "111", None),
            GetavtPlan::Err("❌ Sai lệnh. Gõ /getavt để xem hướng dẫn.".into())
        );
    }

    #[test]
    fn zalo_uid_tu_link() {
        assert_eq!(
            extract_zalo_uid("https://zalo.me/123456789"),
            Some("123456789".to_string())
        );
        assert_eq!(
            extract_zalo_uid("xem profile 987654321 nhé"),
            Some("987654321".to_string())
        );
        assert_eq!(extract_zalo_uid("https://facebook.com/abc"), None);
    }

    #[test]
    fn getlink_message_giong_js() {
        // Không reply gì.
        assert!(matches!(
            getlink_message(None, false),
            MediaOutcome::Text(ref t) if t.contains("Hãy reply tin nhắn cần lấy link")
        ));
        // Quote không có url nào → hint file.
        let q = QuotedMedia::default();
        assert!(matches!(
            getlink_message(Some(&q), false),
            MediaOutcome::Text(ref t) if t.contains("không chứa file")
        ));
        // Quote có ảnh, link chết → không có "Link sống".
        let q = QuotedMedia {
            image: Some("https://x/y.jpg".into()),
            ..Default::default()
        };
        let m = getlink_message(Some(&q), false);
        if let MediaOutcome::Text(t) = m {
            assert!(t.starts_with("🔗 🖼️ Ảnh\n━━━━━━━━━━\nhttps://x/y.jpg\n━━━━━━━━━━\n"));
            assert!(!t.contains("Link sống"));
        } else {
            panic!("expected Text");
        }
        // Link sống → có "✅ Link sống".
        let m = getlink_message(Some(&q), true);
        if let MediaOutcome::Text(t) = m {
            assert!(t.ends_with("✅ Link sống"));
        } else {
            panic!("expected Text");
        }
    }

    #[test]
    fn ext_va_is_video() {
        assert_eq!(ext_from_url("https://a/b.mp4?x=1", "mp4"), "mp4");
        assert_eq!(ext_from_url("https://a/b.MOV", "mp4"), "mov");
        assert_eq!(ext_from_url("https://a/b", "mp4"), "mp4");
        let mut buf = vec![0u8; 600];
        buf[4..8].copy_from_slice(b"ftyp");
        assert!(is_video(&buf, "application/octet-stream"));
        assert!(!is_video(&[0u8; 10], "text/html"));
    }

    #[test]
    fn temp_file_vdgirl_duy_nhat_va_dung_duoi() {
        // Hồi quy /vdgirl: đường dẫn file tạm phải duy nhất mỗi lần
        // gọi, đúng đuôi mp4, nằm trong thư mục tạm của hệ thống —
        // để đường gửi (Attachment) đọc được file đã tải về.
        let a = temp_file("vdgirl", "mp4");
        let b = temp_file("vdgirl", "mp4");
        assert_ne!(a, b);
        assert_eq!(a.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert!(a.starts_with(std::env::temp_dir()));
        assert!(a
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with("vdgirl_"))
            .unwrap_or(false));
    }

    #[test]
    fn vdgirl_danh_sach_url_hop_le() {
        // Hồi quy /vdgirl "không lấy được video": danh sách nguồn
        // nhúng phải đủ 45 URL duy nhất, đều là https .mp4 trên host
        // đã kiểm chứng còn sống (Mixkit) — link chết/chập chờn
        // (catbox cũ) làm 3 nguồn thử ngẫu nhiên trượt hết.
        let assets = MediaAssets::embedded();
        assert_eq!(assets.vdgirl_urls.len(), 45);
        let mut seen = std::collections::HashSet::new();
        for u in &assets.vdgirl_urls {
            assert!(u.starts_with("https://"), "url phải https: {u}");
            assert!(u.ends_with(".mp4"), "url phải đuôi mp4: {u}");
            assert!(
                u.starts_with("https://assets.mixkit.co/videos/"),
                "url phải ở host Mixkit đã kiểm chứng: {u}"
            );
            assert!(seen.insert(u.clone()), "url trùng: {u}");
        }
    }

    #[test]
    fn vdgirl_thu_5_nguon_song_song() {
        // Hồi quy: mỗi lần gọi phải thử 5 nguồn song song, không phải 3.
        assert_eq!(VDGIRL_ATTEMPTS, 5);
    }

    #[test]
    fn media_disk_cache_duong_dan_on_dinh_theo_url() {
        // Cùng URL → cùng file cache; khác URL → khác file; đuôi giữ
        // theo URL (mp4/gif); URL lạ → `bin`, không bao giờ lộ tên
        // gốc hay `..` trong URL ra đường dẫn (chống traversal).
        let dir = std::env::temp_dir().join("jt-apirieng-static-test-cache");
        let a = "https://assets.mixkit.co/videos/1012/1012-360.mp4";
        let b = "https://assets.mixkit.co/videos/1038/1038-360.mp4";
        let c = "https://i.imgur.com/WgrgquD.gif";
        assert_eq!(media_cache_path_in(&dir, a), media_cache_path_in(&dir, a));
        assert_ne!(media_cache_path_in(&dir, a), media_cache_path_in(&dir, b));
        assert_ne!(media_cache_path_in(&dir, a), media_cache_path_in(&dir, c));
        assert!(media_cache_path_in(&dir, a)
            .to_string_lossy()
            .ends_with(".mp4"));
        assert!(media_cache_path_in(&dir, c)
            .to_string_lossy()
            .ends_with(".gif"));
        assert!(!media_cache_path_in(&dir, "https://x/../../etc/passwd")
            .to_string_lossy()
            .contains(".."));
    }

    #[test]
    fn media_disk_cache_ghi_doc_vong_tron() {
        // Roundtrip put/get trong thư mục tạm riêng (không chạm
        // `data/media_cache` thật); file rỗng không được cache.
        let dir = std::env::temp_dir().join("jt-apirieng-static-test-cache2");
        let _ = std::fs::remove_dir_all(&dir);
        let url = "https://assets.mixkit.co/videos/1012/1012-360.mp4";
        assert_eq!(media_disk_cache_get_in(&dir, url), None);
        media_disk_cache_put_in(&dir, url, b"fake-video-bytes");
        assert_eq!(
            media_disk_cache_get_in(&dir, url),
            Some(b"fake-video-bytes".to_vec())
        );
        media_disk_cache_put_in(&dir, url, b"");
        assert_eq!(
            media_disk_cache_get_in(&dir, url),
            Some(b"fake-video-bytes".to_vec())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_ext_magic_bytes() {
        let mut jpg = vec![0u8; 16];
        jpg[0] = 0xFF;
        jpg[1] = 0xD8;
        jpg[2] = 0xFF;
        assert_eq!(detect_image_ext(&jpg), Some("jpg"));
        let mut png = vec![0u8; 16];
        png[..8].copy_from_slice(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(detect_image_ext(&png), Some("png"));
        assert_eq!(detect_image_ext(&[1, 2, 3]), None);
    }

    #[test]
    fn fb_target_va_short_num() {
        assert_eq!(parse_fb_target("@zuck"), "zuck");
        assert_eq!(parse_fb_target("https://www.facebook.com/zuck?x=1"), "zuck");
        assert_eq!(parse_fb_target("https://m.facebook.com/4/"), "4");
        assert_eq!(
            parse_fb_target("https://www.facebook.com/profile.php?id=4"),
            "4"
        );
        assert_eq!(short_num(999), "999");
        assert_eq!(short_num(1500), "1K");
        assert_eq!(short_num(2_500_000), "2.5M");
    }

    #[test]
    fn adc_ten_va_url() {
        assert_eq!(adc_safe_name("my_cmd-1"), Some("my_cmd-1".to_string()));
        assert_eq!(adc_safe_name("evil.js"), Some("evil".to_string()));
        assert_eq!(adc_safe_name("../x"), None);
        assert_eq!(adc_safe_name("a b"), None);
        assert_eq!(adc_safe_name(""), None);
        assert_eq!(
            extract_first_url("xem này http://localhost:8000/paste/AbC123xYz nhé"),
            Some("http://localhost:8000/paste/AbC123xYz".to_string())
        );
        assert_eq!(extract_first_url("không có link"), None);
        assert_eq!(
            extract_drive_id("https://drive.google.com/file/d/1aBcDeFgHiJkLmNoPqRsTuVwXyZ/view"),
            Some("1aBcDeFgHiJkLmNoPqRsTuVwXyZ".to_string())
        );
        let block = adc_extract_code_block(
            "<div class=\"language-js\"><code>const a = 1;</code></div>",
        );
        assert_eq!(block, Some("const a = 1;".to_string()));
        assert_eq!(adc_extract_code_block("<p>không có code</p>"), None);
    }

    #[test]
    fn adc_ghi_file_tao_thu_muc_plugins() {
        // Hồi quy /adc live: repo Rust không có thư mục plugins/commands
        // (chỉ bản JS cũ mới có) nên ghi file luôn lỗi ENOENT.
        // adc_write_plugin phải tự tạo thư mục cha trước khi ghi.
        let dir = std::env::temp_dir().join(format!(
            "adc_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let file_path = dir.join("plugins").join("commands").join("hello.js");
        let out = adc_write_plugin(&file_path, "hello", "module.exports = {};");
        assert!(matches!(out, MediaOutcome::Text(ref t) if t.contains("Đã tải plugin")));
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            "module.exports = {};"
        );
        // Thông báo thành công phải theo quyết định audit: nói rõ bot Rust
        // không nạp được file .js — không được chỉ sang "cmd load" (lệnh
        // này đã trỏ sang /update, không nạp plugin).
        if let MediaOutcome::Text(t) = out {
            assert!(!t.contains("cmd load"), "không được chỉ sang cmd load: {t}");
            assert!(
                t.contains("không nạp"),
                "phải báo rõ không nạp được .js: {t}"
            );
        } else {
            panic!("expected Text");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_user_profile_nhieu_dang() {
        let v: Value = serde_json::json!({"displayName": "An", "avatar": "https://x/a.jpg"});
        let p = parse_user_profile("123", &v).unwrap();
        assert_eq!(p.display_name, "An");
        assert_eq!(p.avatar_url, "https://x/a.jpg");
        let v: Value = serde_json::json!({"data": {"123": {"zaloName": "Bình"}}});
        let p = parse_user_profile("123", &v).unwrap();
        assert_eq!(p.display_name, "Bình");
        let v: Value = serde_json::json!({"foo": 1});
        assert!(parse_user_profile("123", &v).is_none());
    }

    /// mp3_to_aac (/scl voice): mp3 mẫu → file .aac không rỗng, đúng
    /// codec AAC (ffprobe); file thiếu → lỗi rõ ràng.
    /// Cần ffmpeg/ffprobe hệ thống; thiếu thì test bỏ qua có ghi chú.
    #[test]
    fn mp3_to_aac_doi_mp3_mau_thanh_aac() {
        if std::process::Command::new(ffmpeg_bin())
            .arg("-version")
            .output()
            .is_err()
        {
            eprintln!("SKIP mp3_to_aac: không có ffmpeg trong sandbox");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "mp3-to-aac-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let mp3_path = dir.join("sample.mp3");
        let st = std::process::Command::new(ffmpeg_bin())
            .args([
                "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
                "-acodec", "libmp3lame", "-q:a", "2",
            ])
            .arg(&mp3_path)
            .status()
            .expect("chạy ffmpeg tạo mp3 mẫu");
        assert!(st.success(), "không tạo được mp3 mẫu");
        assert!(
            std::fs::metadata(&mp3_path).map(|m| m.len()).unwrap_or(0) > 0,
            "mp3 mẫu rỗng"
        );
        let aac_path = mp3_to_aac(&mp3_path).expect("mp3_to_aac phải đổi được");
        assert_eq!(aac_path, mp3_path.with_extension("aac"));
        let len = std::fs::metadata(&aac_path).map(|m| m.len()).unwrap_or(0);
        assert!(len > 0, "file AAC rỗng");
        // ADTS header (0xFFF + layer) + ffprobe xác nhận codec aac.
        let head = std::fs::read(&aac_path).unwrap();
        assert!(head.len() >= 2 && head[0] == 0xFF && (head[1] & 0xF0) == 0xF0,
            "AAC phải bắt đầu bằng ADTS sync");
        let probe = std::process::Command::new(ffprobe_bin())
            .args([
                "-v", "error", "-select_streams", "a:0",
                "-show_entries", "stream=codec_name", "-of",
                "csv=p=0",
            ])
            .arg(&aac_path)
            .output()
            .expect("chạy ffprobe");
        assert_eq!(
            String::from_utf8_lossy(&probe.stdout).trim(),
            "aac",
            "codec phải là aac"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mp3_to_aac_file_thieu_bao_loi_ro() {
        let missing = std::env::temp_dir().join(format!(
            "mp3-missing-{}-khong-co.mp3",
            std::process::id()
        ));
        let err = mp3_to_aac(&missing).expect_err("file thiếu phải lỗi");
        assert!(
            err.contains("Không tìm thấy file MP3"),
            "lỗi phải rõ ràng: {err}"
        );
    }

    #[test]
    fn media_disk_cache_put_get_vong_tron() {
        let dir = std::env::temp_dir().join(format!(
            "media_disk_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let url = "https://i.imgur.com/test-girl-anh.jpg";
        assert_eq!(media_disk_cache_get_in(&dir, url), None);
        // Bytes rỗng không ghi.
        media_disk_cache_put_in(&dir, url, b"");
        assert_eq!(media_disk_cache_get_in(&dir, url), None);
        let bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        media_disk_cache_put_in(&dir, url, &bytes);
        assert_eq!(media_disk_cache_get_in(&dir, url), Some(bytes));
        // URL khác → miss.
        assert_eq!(
            media_disk_cache_get_in(&dir, "https://i.imgur.com/khac.jpg"),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn try_girl_source_doc_disk_cache_khong_cham_mang() {
        // /girl vòng 2: ảnh đã có trong disk cache thì trả luôn, không
        // gọi Imgur (client trỏ host chết vẫn phải Ok).
        let dir = std::env::temp_dir().join(format!(
            "girl_disk_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let url = format!(
            "https://i.imgur.com/girl-disk-{}.jpg",
            std::process::id()
        );
        let bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        media_disk_cache_put_in(&dir, &url, &bytes);
        let old = std::env::var("MEDIA_CACHE_DIR").ok();
        std::env::set_var("MEDIA_CACHE_DIR", &dir);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(200))
            .build()
            .unwrap();
        let got = try_girl_source(&client, &url).await;
        match old {
            Some(v) => std::env::set_var("MEDIA_CACHE_DIR", v),
            None => std::env::remove_var("MEDIA_CACHE_DIR"),
        }
        let (out, ext) = got.expect("disk cache hit phải trả ảnh");
        assert_eq!(ext, "jpg");
        assert_eq!(out, bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
