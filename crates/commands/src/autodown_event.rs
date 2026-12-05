//! Pipeline tự động tải media (autodown event) — port `handleEvent` của
//! plugins/commands/autodown.js (phần lệnh `run` on/off/status đã có trong
//! [`crate::autocmds`]).
//!
//! Khi có người gửi link vào nhóm mà nhóm đã bật autodown thì bot tự tải
//! media rồi gửi lại. Nền tảng nhận: TikTok, Facebook, Instagram,
//! YouTube, Twitter (X) — đúng `supportedPlatforms` của JS; link khác
//! (vd drive.google.com, imgur...) bị bỏ qua lặng lẽ.
//!
//! Trình tải chính là yt-dlp (binary ngoài, 1000+ trang): trích media
//! trực tiếp qua `yt-dlp --dump-json`, fallback extractor cũ theo
//! nền tảng khi yt-dlp lỗi (TikTok: gọi thẳng trang TikTok — xem
//! [`crate::tiktok::fetch_video_info_direct`]; còn lại:
//! og-meta/page-scan). Máy chạy bot cần cài yt-dlp
//! (`brew install yt-dlp` trên Mac); thiếu binary thì autodown báo rõ
//! về nhóm thay vì lỗi chung chung.
//!
//! Luồng đúng bản JS (kể cả thứ tự kiểm tra trong vòng lặp từng URL):
//! 1. Bỏ qua tin không phải nhóm, nhóm tắt autodown, config global tắt,
//!    tin nhắn là lệnh (bắt đầu bằng prefix).
//! 2. Trích URL từ text, lọc chỉ nền tảng hỗ trợ (cheap-reject trước khi
//!    chạm state — như JS).
//! 3. Với từng URL: tra info-cache (trúng → tải gửi ngay, không qua
//!    rate/dedup/circuit); dedup 120s; circuit mở → bỏ qua; hết rate
//!    (5/300s) → dừng cả vòng; hết slot tải (tối đa 3) → dừng cả vòng;
//!    trích xuất media theo nền tảng; thành công → cache info 600s rồi
//!    tải + gửi; thất bại → cache lỗi 60s + tối đa 1 tin lỗi / 1 tin
//!    nhắn vào (như `eventErrorSent` của JS).
//!
//! Tái dùng code có sẵn, không viết lại:
//! - TikTok: trích xuất qua [`crate::tiktok::fetch_video_info_direct`]
//!   (gọi thẳng trang TikTok + chuẩn hóa của `run_tiktok`); chỉ phần tải
//!   + caption là riêng vì JS autodown gửi 1 file với caption
//!   `⬇️ AutoDown [platform]` khác hẳn caption lệnh /tiktok (gửi 2 file
//!   video + nhạc). Không gọi `run_tiktok` trực tiếp vì nó trả caption
//!   của /tiktok và không trả title/author để dựng caption autodown.
//! - Cache bytes media: [`media::cache::MediaCache`] (đã nối vào
//!   /tiktok) — tra trước khi tải, lưu sau khi tải.
//! - Cấu hình + text status: [`crate::autocmds::AutodownConfig`] /
//!   [`crate::autocmds::AutodownStats`] (đúng `DEFAULTS` của JS).
//! - Kiểm tra host: cùng luật với
//!   `media::http_client::HttpClient::host_allowed` (allowlist rỗng
//!   = cho tất cả).
//!
//! Khác biệt có chủ ý so với bản JS:
//! - JS trích URL cả từ `event.data.content/propertyExt/quote/href/msg`
//!   (object event Zalo đầy đủ); bản Rust trích từ text tin nhắn +
//!   thêm URL quét từ event thô (`extra_urls_text` — link dạng thẻ
//!   không có text vẫn bắt được; listen truyền text đã gộp).
//! - Không dùng crate `regex` (commands không có dep này): quét
//!   URL/meta-tag/googlevideo bằng code tay, đã test khớp các mẫu JS.
//! - JS cắt chuỗi theo đơn vị UTF-16; bản Rust cắt theo ký tự (char) —
//!   an toàn hơn với emoji, nội dung gần như giống hệt.
//! - Info-cache có giới hạn 2000 entry (JS không giới hạn): khi đầy thì
//!   dọn entry hết hạn trước, rồi entry cũ nhất — tránh tăng bộ nhớ vô
//!   hạn ở bot nhiều người dùng.
//! - `source` của TikTok là `"tiktok.com"` (gọi thẳng nền tảng);
//!   `author` TikTok thiếu → "Không rõ" (từ
//!   `normalize_rehydration_item`) được coi như không có tác giả,
//!   dòng `👤` bị bỏ như JS (JS mặc định tác giả = "TikTok" = tên nền
//!   tảng nên dòng cũng bị bỏ).
//!
//! Router/listen nối dây (xem thêm báo cáo):
//! - Giữ 1 [`AutodownEventState`] trong Router (state sống xuyên suốt
//!   đời bot — như các `Map` module-level của JS).
//! - Mỗi tin nhắn nhóm đến (không phải lệnh, không phải của bot): gọi
//!   [`autodown_handle_event`] với `group_enabled` đọc từ ThreadData
//!   (JS: `threadData.autodown === true || .enabled === true`), rồi
//!   gửi lần lượt các [`AutodownStep`] trả về; bước `SendMedia` thì gửi
//!   file đính kèm rồi xóa cả `temp_dir` (như khối `finally` của JS).
//! - Nhánh status của /autodown lấy số liệu từ
//!   [`AutodownEventState::stats`].

use crate::autocmds::{AutodownConfig, AutodownStats};
use crate::tiktok::{fetch_video_info_direct, is_http_url};
use media::cache::MediaCache;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// User-Agent dùng cho mọi lần fetch trang/API (như JS).
const PAGE_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
/// Timeout lấy trang HTML / JSON (JS: fetchText/fetchJson 30000, retries 1).
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout oembed YouTube (JS: 20000).
const OEMBED_TIMEOUT: Duration = Duration::from_secs(20);
/// Timeout quét trang YouTube (JS: 25000).
const YOUTUBE_PAGE_TIMEOUT: Duration = Duration::from_secs(25);
/// Timeout tải media (JS: queuedGetBuffer 180000, retries 1).
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
/// Số lần thử lại khi fetch/tải lỗi (JS: retries 1 → tổng 2 lần gọi).
const FETCH_RETRIES: usize = 1;
/// TTL cache lỗi trích xuất (JS: `cacheSet(key, {ok:false}, 60000)`).
const FAILURE_CACHE_TTL_MS: u64 = 60_000;
/// Giới hạn số entry info-cache (JS không giới hạn — xem ghi chú đầu file).
const MAX_INFO_CACHE_ENTRIES: usize = 2000;

/// Thời điểm hiện tại (unix millis).
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Cắt chuỗi còn tối đa `n` ký tự (như `truncate_chars` của tiktok.rs).
fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ===========================================================================
// Nền tảng
// ===========================================================================

/// Nền tảng media — đúng `detectPlatform` của JS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    TikTok,
    Youtube,
    Facebook,
    Instagram,
    Twitter,
    /// Mọi host còn lại — JS vẫn trích được (extractGeneric) nhưng
    /// `handleEvent` lọc bỏ vì không nằm trong `supportedPlatforms`.
    Generic,
}

impl Platform {
    /// Tên nền tảng như JS (`"tiktok"`, `"youtube"`, ...).
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::TikTok => "tiktok",
            Platform::Youtube => "youtube",
            Platform::Facebook => "facebook",
            Platform::Instagram => "instagram",
            Platform::Twitter => "twitter",
            Platform::Generic => "generic",
        }
    }

    /// Khóa circuit-breaker: facebook/instagram chung mạch `"meta"`
    /// (như JS), còn lại dùng tên nền tảng.
    pub fn circuit_key(&self) -> &'static str {
        match self {
            Platform::Facebook | Platform::Instagram => "meta",
            other => other.as_str(),
        }
    }
}

/// Host của 1 URL (chữ thường, không port) — port JS `hostOf`.
pub fn host_of(raw: &str) -> String {
    if let Ok(u) = reqwest::Url::parse(raw) {
        if let Some(h) = u.host_str() {
            return h.to_ascii_lowercase();
        }
    }
    let after_scheme = raw.split("://").nth(1).unwrap_or(raw);
    after_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Luật allowlist host — cùng luật với
/// `media::http_client::HttpClient::host_allowed`: allowlist rỗng
/// = cho tất cả; còn lại phải khớp đúng host hoặc subdomain của 1 mục.
pub fn host_allowed(url: &str, allowed_hosts: &[String]) -> bool {
    if allowed_hosts.is_empty() {
        return true;
    }
    let host = host_of(url);
    allowed_hosts.iter().any(|a| {
        let a = a.to_ascii_lowercase();
        host == a || host.ends_with(&format!(".{a}"))
    })
}

/// Port JS `detectPlatform` (test trên host, đúng cả các quirk regex
/// không neo đầu như `youtu.be$` hay `vm.tiktok.com`).
pub fn detect_platform(url: &str) -> Platform {
    let h = host_of(url);
    let exact_or_sub = |name: &str| h == name || h.ends_with(&format!(".{name}"));
    if exact_or_sub("tiktok.com")
        || h.contains("vm.tiktok.com")
        || h.contains("vt.tiktok.com")
        || exact_or_sub("douyin.com")
    {
        return Platform::TikTok;
    }
    if exact_or_sub("youtube.com") || h.ends_with("youtu.be") || exact_or_sub("googlevideo.com") {
        return Platform::Youtube;
    }
    if exact_or_sub("facebook.com") || h.ends_with("fb.watch") || exact_or_sub("fbcdn.net") {
        return Platform::Facebook;
    }
    if exact_or_sub("instagram.com") || exact_or_sub("cdninstagram.com") {
        return Platform::Instagram;
    }
    if exact_or_sub("twitter.com") || exact_or_sub("x.com") {
        return Platform::Twitter;
    }
    Platform::Generic
}

// ===========================================================================
// URL: chuẩn hóa / key / trích xuất
// ===========================================================================

/// Port JS `normalizeUrl`: parse URL rồi bỏ hash. Parse lỗi → trả
/// chuỗi đã trim (như nhánh `catch` của JS).
pub fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim();
    match reqwest::Url::parse(trimmed) {
        Ok(mut u) => {
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => trimmed.to_string(),
    }
}

/// Bỏ các query param khỏi URL (giữ lại các param còn lại, giữ nguyên
/// thứ tự); parse lỗi → trả nguyên chuỗi. Dùng cho `urlKey` và bản
/// TikTok đã lược tracking param.
fn remove_query_params(raw: &str, drop: &[&str]) -> String {
    let Ok(mut u) = reqwest::Url::parse(raw.trim()) else {
        return raw.trim().to_string();
    };
    let kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !drop.contains(&k.as_ref()))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(kept);
    }
    u.set_fragment(None);
    u.to_string()
}

/// Port JS `urlKey`: bỏ hash + 5 tracking param, toàn bộ chữ thường.
/// Parse lỗi → `normalizeUrl(raw).toLowerCase()`.
pub fn url_key(raw: &str) -> String {
    const DROP: &[&str] = &["_r", "_t", "is_from_webapp", "sender_device", "web_id"];
    match reqwest::Url::parse(raw.trim()) {
        Ok(_) => remove_query_params(raw, DROP).to_ascii_lowercase(),
        Err(_) => normalize_url(raw).to_ascii_lowercase(),
    }
}

/// Bản TikTok đã lược hết tracking param (JS `extractTikTok` thử thêm
/// bản này sau bản gốc).
fn strip_tiktok_tracking_params(raw: &str) -> String {
    const DROP: &[&str] = &[
        "_r",
        "_t",
        "is_from_webapp",
        "sender_device",
        "web_id",
        "checksum",
        "sec_user_id",
        "share_app_id",
        "share_link_id",
        "share_item_id",
        "u_code",
        "timestamp",
        "user_id",
    ];
    remove_query_params(raw, DROP)
}

/// Port JS `extractUrls` trên 1 chuỗi text: quét `http(s)://` tới ký
/// tự phân cách (`<>"')\]}`, khoảng trắng), cắt dấu câu cuối
/// (`.,;:!?`), chuẩn hóa, khử trùng (giữ thứ tự xuất hiện đầu tiên).
pub fn extract_urls(text: &str) -> Vec<String> {
    const TERMINATORS: &[char] = &[' ', '\t', '\n', '\r', '<', '>', '"', '\'', ')', ']', '}'];
    const TRAILING_PUNCT: &[char] = &['.', ',', ';', ':', '!', '?'];
    let lower = text.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut pos = 0usize;
    while pos < lower.len() {
        let rest = &lower[pos..];
        let http_at = rest.find("http://");
        let https_at = rest.find("https://");
        let at = match (http_at, https_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(rel) = at else { break };
        let start = pos + rel;
        let mut end = text.len();
        for (i, ch) in text[start..].char_indices() {
            if TERMINATORS.contains(&ch) {
                end = start + i;
                break;
            }
        }
        let mut u = text[start..end].trim_end_matches(TRAILING_PUNCT).to_string();
        if is_http_url(&u) {
            u = normalize_url(&u);
            if seen.insert(u.clone()) {
                out.push(u);
            }
        }
        pos = end.max(start + 1);
    }
    out
}

/// Port JS `isCommandMessage`: text (đã trim đầu) bắt đầu bằng prefix
/// thì là lệnh → pipeline bỏ qua. Prefix rỗng coi như không có prefix.
/// Trích thêm URL từ event thô (tin dạng thẻ link/attachment có thể
/// không có text — URL nằm trong `content.href`/`quote`/`msg`...).
/// Quét đệ quy mọi chuỗi trong JSON (sâu tối đa 5), chạy `extract_urls`
/// trên từng chuỗi, khử trùng (giữ thứ tự xuất hiện), nối bằng khoảng
/// trắng để gộp vào text đưa cho `plan_supported_urls`. Chỉ dùng làm
/// đầu vào phụ (đã lọc nền tảng ở `plan_supported_urls`) nên URL CDN
/// của chính attachment cũng không lọt qua.
pub fn extra_urls_text(raw: &serde_json::Value) -> String {
    fn walk(
        v: &serde_json::Value,
        depth: usize,
        out: &mut Vec<String>,
        seen: &mut HashSet<String>,
    ) {
        if depth == 0 {
            return;
        }
        match v {
            serde_json::Value::String(s) => {
                for u in extract_urls(s) {
                    if seen.insert(u.clone()) {
                        out.push(u);
                    }
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, depth - 1, out, seen);
                }
            }
            serde_json::Value::Object(map) => {
                for (_, val) in map {
                    walk(val, depth - 1, out, seen);
                }
            }
            _ => {}
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    walk(raw, 5, &mut out, &mut seen);
    out.join(" ")
}

pub fn is_command_message(text: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return false;
    }
    text.trim_start().starts_with(prefix)
}

/// Cheap-reject path của JS `handleEvent`: bỏ tin lệnh rồi trích URL,
/// chỉ giữ URL thuộc nền tảng hỗ trợ. Trả danh sách (url, platform)
/// theo thứ tự xuất hiện.
pub fn plan_supported_urls(text: &str, prefix: &str) -> Vec<(String, Platform)> {
    if is_command_message(text, prefix) {
        return Vec::new();
    }
    extract_urls(text)
        .into_iter()
        .map(|u| {
            let p = detect_platform(&u);
            (u, p)
        })
        .filter(|(_, p)| *p != Platform::Generic)
        .collect()
}

/// Port JS `fmtBytes`: `12.34MB` → `"12.3MB"`, `0.5MB` → `"0.50MB"`.
pub fn fmt_bytes(n: u64) -> String {
    let mb = n as f64 / 1_048_576.0;
    if mb >= 10.0 {
        format!("{mb:.1}MB")
    } else {
        format!("{mb:.2}MB")
    }
}

/// Port JS `extFrom`: đuôi theo content-type trước, rồi đuôi trong URL,
/// cuối cùng là fallback.
pub fn ext_from(content_type: &str, url: &str, fallback: &str) -> String {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("image/jpeg") || ct.contains("image/jpg") {
        return "jpg".to_string();
    }
    if ct.contains("image/png") {
        return "png".to_string();
    }
    if ct.contains("image/gif") {
        return "gif".to_string();
    }
    if ct.contains("image/webp") {
        return "webp".to_string();
    }
    if ct.contains("video/mp4") {
        return "mp4".to_string();
    }
    if ct.contains("video/webm") {
        return "webm".to_string();
    }
    if ct.contains("audio/mpeg") {
        return "mp3".to_string();
    }
    if ct.contains("audio/mp4") || ct.contains("audio/aac") {
        return "m4a".to_string();
    }
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    let file = no_query.rsplit('/').next().unwrap_or("");
    if let Some(dot) = file.rfind('.') {
        let ext = &file[dot + 1..];
        if (2..=5).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return ext.to_ascii_lowercase();
        }
    }
    fallback.to_string()
}

/// Port JS `safeFilename`: chỉ giữ `[A-Za-z0-9_.-]`, cụm ký tự lạ →
/// 1 dấu `_`, tối đa 80 ký tự, rỗng → fallback.
pub fn safe_filename(s: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_underscore = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' || ch == '-' {
            out.push(ch);
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
        if out.chars().count() >= 80 {
            break;
        }
    }
    let trimmed: String = out.chars().take(80).collect();
    let trimmed = trimmed.trim_matches('_').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

// ===========================================================================
// MediaInfo + bước trả về cho router
// ===========================================================================

/// Media đã trích xuất được từ 1 link — đúng shape object JS
/// `extractTikTok`/`extractOgMedia`/`extractYouTube` trả về.
#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub platform: Platform,
    /// Nguồn trích xuất: `"yt-dlp"` / `"tiktok.com"` / `"og-meta"` / `"page-scan"`.
    pub source: String,
    /// Cookie trang TikTok trả về (chỉ đường gọi thẳng TikTok có):
    /// tải video CDN phải gửi kèm, không có → 403. Các nguồn khác
    /// để rỗng.
    pub cookies: String,
    pub title: String,
    pub author: String,
    pub duration: i64,
    pub thumbnail: String,
    pub video_url: String,
    pub audio_url: String,
    pub page_url: String,
}

/// Một bước pipeline trả về cho router — theo mẫu
/// [`crate::autocmds::AutoStep`]: `Ignore` = không làm gì,
/// `Reply` = gửi text, `SendMedia` ≈ `ReplyWithAttachment` nhưng kèm
/// cả thư mục tạm để router xóa sau khi gửi (như `finally` của JS).
#[derive(Debug)]
pub enum AutodownStep {
    /// Không làm gì với tin này.
    Ignore,
    /// Gửi text (tin lỗi — tối đa 1 tin / 1 tin nhắn vào).
    Reply(String),
    /// Gửi media: caption + file đính kèm trong thư mục tạm.
    /// Router gửi xong thì xóa cả `temp_dir`.
    /// `thumbnail`: URL thumbnail trích từ trang (og:image / yt-dlp
    /// `thumbnail` / TikTok cover) — đường gửi video dùng làm ảnh
    /// bìa tin nhắn video; rỗng thì cắt frame bằng ffmpeg.
    SendMedia {
        text: String,
        file: PathBuf,
        temp_dir: PathBuf,
        thumbnail: String,
    },
}

/// Đầu vào cố định của pipeline (router/listen dựng 1 lần).
pub struct AutodownEventCtx<'a> {
    /// Client HTTP dùng chung (router tạo 1 lần, như `run_tiktok`).
    pub http: &'a reqwest::Client,
    /// Cache bytes media (dùng lại của /tiktok).
    pub media_cache: &'a MediaCache,
    /// Allowlist host (`config.privacy.allowed_hosts`; rỗng = cho tất cả).
    pub allowed_hosts: &'a [String],
    /// Cookie Facebook/Instagram (`config.media.facebook_cookies`, "" = không có).
    pub facebook_cookies: &'a str,
    /// Đường dẫn binary yt-dlp (`config.autodown.yt_dlp_path`,
    /// `"yt-dlp"` = tìm qua PATH).
    pub yt_dlp_path: &'a str,
    /// Prefix lệnh (`"/"`) — tin bắt đầu bằng prefix thì bỏ qua.
    pub prefix: &'a str,
}

/// Trạng thái runtime của pipeline — router giữ 1 instance sống xuyên
/// suốt đời bot (như các `Map` module-level của JS).
#[derive(Debug)]
pub struct AutodownEventState {
    pub config: AutodownConfig,
    rate_buckets: HashMap<String, RateBucket>,
    dedup: HashMap<String, u64>,
    info_cache: HashMap<String, CachedInfo>,
    circuit: HashMap<String, CircuitState>,
    active_downloads: u32,
}

#[derive(Debug, Clone)]
struct RateBucket {
    tokens: u32,
    reset_at_ms: u64,
}

#[derive(Debug, Clone)]
struct CircuitState {
    fails: u32,
    open_until_ms: u64,
}

#[derive(Debug, Clone)]
pub struct CachedInfo {
    pub ok: bool,
    pub info: Option<MediaInfo>,
    pub expire_ms: u64,
}

impl Default for AutodownEventState {
    fn default() -> Self {
        Self::new(AutodownConfig::default())
    }
}

impl AutodownEventState {
    pub fn new(config: AutodownConfig) -> Self {
        Self {
            config,
            rate_buckets: HashMap::new(),
            dedup: HashMap::new(),
            info_cache: HashMap::new(),
            circuit: HashMap::new(),
            active_downloads: 0,
        }
    }

    /// Số liệu cho nhánh status của /autodown (đúng shape
    /// [`AutodownStats`] mà `autodown_status_text` đọc).
    pub fn stats(&self) -> AutodownStats {
        let mut circuits_open = HashMap::new();
        for p in ["tiktok", "youtube", "meta", "twitter", "generic"] {
            circuits_open.insert(p.to_string(), self.circuit_open(p));
        }
        AutodownStats {
            active_downloads: self.active_downloads,
            circuits_open,
        }
    }

    /// Port JS `consumeRate`: hết cửa sổ thì reset bucket; hết token
    /// thì trả `false` (không trừ).
    pub fn consume_rate(&mut self, thread_id: &str) -> bool {
        let c = &self.config;
        let t = now_ms();
        let b = self
            .rate_buckets
            .entry(thread_id.to_string())
            .or_insert_with(|| RateBucket {
                tokens: c.rate_limit_max,
                reset_at_ms: t + c.rate_limit_window_ms,
            });
        if t >= b.reset_at_ms {
            b.tokens = c.rate_limit_max;
            b.reset_at_ms = t + c.rate_limit_window_ms;
        }
        if b.tokens == 0 {
            return false;
        }
        b.tokens -= 1;
        true
    }

    /// Port JS `isDeduped`: đã thấy key trong TTL thì trả `true`
    /// (bỏ qua); chưa thấy thì đánh dấu rồi trả `false`.
    pub fn check_and_mark_dedup(&mut self, thread_id: &str, key: &str) -> bool {
        let k = format!("{thread_id}::{key}");
        let t = now_ms();
        if let Some(exp) = self.dedup.get(&k) {
            if *exp > t {
                return true;
            }
        }
        self.dedup
            .insert(k, t + self.config.url_dedup_ttl_ms);
        false
    }

    /// Port JS `circuitOpen`.
    pub fn circuit_open(&self, circuit: &str) -> bool {
        self.circuit
            .get(circuit)
            .map(|st| st.open_until_ms > now_ms())
            .unwrap_or(false)
    }

    /// Port JS `circuitFail`: đủ ngưỡng thì mở mạch trong cooldown.
    pub fn record_circuit_fail(&mut self, circuit: &str) {
        let c = &self.config;
        let st = self.circuit.entry(circuit.to_string()).or_insert(CircuitState {
            fails: 0,
            open_until_ms: 0,
        });
        st.fails += 1;
        if st.fails >= c.circuit_fail_threshold {
            st.open_until_ms = now_ms() + c.circuit_cooldown_ms;
        }
    }

    /// Port JS `circuitSuccess`: xóa trạng thái mạch.
    pub fn record_circuit_success(&mut self, circuit: &str) {
        self.circuit.remove(circuit);
    }

    /// Port JS `acquireSlot`: còn slot thì giữ 1 slot rồi trả `true`.
    pub fn acquire_slot(&mut self) -> bool {
        if self.active_downloads >= self.config.max_concurrent_downloads {
            return false;
        }
        self.active_downloads += 1;
        true
    }

    /// Port JS `releaseSlot` (không âm).
    pub fn release_slot(&mut self) {
        self.active_downloads = self.active_downloads.saturating_sub(1);
    }

    /// Tra info-cache (hết hạn thì xóa rồi coi như trượt — như JS
    /// `cacheGet`).
    pub fn info_cache_get(&mut self, key: &str) -> Option<CachedInfo> {
        let t = now_ms();
        match self.info_cache.get(key) {
            Some(item) if item.expire_ms > t => Some(item.clone()),
            Some(_) => {
                self.info_cache.remove(key);
                None
            }
            None => None,
        }
    }

    /// Cache info trích xuất thành công (TTL = `cache_ttl_ms`).
    pub fn info_cache_put_success(&mut self, key: &str, info: MediaInfo) {
        self.info_cache_put(key, true, Some(info), self.config.cache_ttl_ms);
    }

    /// Cache lỗi trích xuất (TTL 60s như JS).
    pub fn info_cache_put_failure(&mut self, key: &str) {
        self.info_cache_put(key, false, None, FAILURE_CACHE_TTL_MS);
    }

    fn info_cache_put(&mut self, key: &str, ok: bool, info: Option<MediaInfo>, ttl_ms: u64) {
        if self.info_cache.len() >= MAX_INFO_CACHE_ENTRIES {
            // Dọn entry hết hạn trước, rồi entry cũ nhất — tránh tăng
            // bộ nhớ vô hạn (JS không giới hạn; xem ghi chú đầu file).
            let t = now_ms();
            self.info_cache.retain(|_, v| v.expire_ms > t);
            if self.info_cache.len() >= MAX_INFO_CACHE_ENTRIES {
                if let Some(oldest) = self
                    .info_cache
                    .iter()
                    .min_by_key(|(_, v)| v.expire_ms)
                    .map(|(k, _)| k.clone())
                {
                    self.info_cache.remove(&oldest);
                }
            }
        }
        self.info_cache.insert(
            key.to_string(),
            CachedInfo {
                ok,
                info,
                expire_ms: now_ms() + ttl_ms,
            },
        );
    }
}

// ===========================================================================
// Quét thẻ meta trong HTML (không dùng regex — commands không có dep)
// ===========================================================================

/// Bỏ escape HTML mà JS `extractMeta` làm: `&amp;` → `&`, `&quot;` → `"`.
fn unescape_html(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"")
}

/// Đọc các attribute của 1 thẻ (dạng `name="v"`, `name='v'`,
/// `name=v`) — tên attribute chữ thường, giữ nguyên giá trị.
fn parse_tag_attrs(tag: &str) -> Vec<(String, String)> {
    let b = tag.as_bytes();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        // Bỏ khoảng trắng + `/` cuối thẻ.
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() || b[i] == b'>' {
            break;
        }
        // Tên attribute: [A-Za-z0-9_:-]+
        let name_start = i;
        while i < b.len()
            && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b':' || b[i] == b'-')
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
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
                let v_start = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = tag[v_start..i].to_string();
                if i < b.len() {
                    i += 1;
                }
            } else {
                let v_start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = tag[v_start..i].to_string();
            }
        }
        out.push((name, value));
    }
    out
}

/// Port JS `extractMeta`: tìm thẻ `<meta>` có attribute `property`
/// hoặc `name` bằng 1 trong các key (theo thứ tự), trả `content` của
/// nó (bỏ escape). Không phân biệt hoa thường, không phụ thuộc thứ tự
/// attribute trong thẻ (JS phải thử cả 2 thứ tự bằng 2 regex).
pub fn meta_content_any(html: &str, keys: &[&str]) -> String {
    let lower = html.to_ascii_lowercase();
    for key in keys {
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find("<meta") {
            let tag_start = pos + rel;
            let Some(tag_end_rel) = html[tag_start..].find('>') else {
                break;
            };
            let tag_end = tag_start + tag_end_rel;
            let attrs = parse_tag_attrs(&html[tag_start + 5..tag_end]);
            let matched = attrs.iter().any(|(n, v)| {
                (n == "property" || n == "name") && v.eq_ignore_ascii_case(key)
            });
            if matched {
                if let Some((_, content)) =
                    attrs.iter().find(|(n, _)| n == "content")
                {
                    let v = unescape_html(content);
                    if !v.is_empty() {
                        return v;
                    }
                }
            }
            pos = tag_end + 1;
        }
    }
    String::new()
}

/// Port JS `extractMeta` cho `<title>`: thử og:title trước, rồi thẻ
/// `<title>...</title>`.
pub fn extract_title(html: &str) -> String {
    let og = meta_content_any(html, &["og:title"]);
    if !og.is_empty() {
        return og;
    }
    let lower = html.to_ascii_lowercase();
    if let Some(rel) = lower.find("<title") {
        let start = rel;
        if let Some(gt_rel) = html[start..].find('>') {
            let content_start = start + gt_rel + 1;
            let rest_lower = &lower[content_start..];
            let end = rest_lower
                .find("</title")
                .map(|r| content_start + r)
                .unwrap_or_else(|| {
                    rest_lower
                        .find('<')
                        .map(|r| content_start + r)
                        .unwrap_or(html.len())
                });
            let title = unescape_html(html[content_start..end].trim());
            if !title.is_empty() {
                return title;
            }
        }
    }
    String::new()
}

/// Port JS regex quét link googlevideo trong trang YouTube:
/// `https://[host-chars]googlevideo.com/videoplayback...` (tới ký tự
/// `"`, `'`, `\` hoặc khoảng trắng). LƯU Ý (đúng JS, không phải bug):
/// regex JS `[^"'\\\s]+` dừng ngay ở dấu `\` nên một link dạng
/// `...?expire=1\u0026ip=2` chỉ khớp tới `...?expire=1` — hai lệnh
/// `replace` dưới đây (bỏ `\u0026` → `&`, bỏ `\` còn lại) là port
/// y hệt JS và trong thực tế không bao giờ kích hoạt, vì `raw`
/// không bao giờ chứa `\`; giữ lại để hành vi khớp 100% với JS
/// thay vì "thông minh" hơn bản gốc.
pub fn scan_googlevideo(html: &str) -> Option<String> {
    let needle = "googlevideo.com/videoplayback";
    let mut search_from = 0usize;
    while let Some(rel) = html[search_from..].find(needle) {
        let hit = search_from + rel;
        // Đi ngược: host chỉ gồm [A-Za-z0-9.-].
        let mut host_start = hit;
        while host_start > 0 {
            let c = html.as_bytes()[host_start - 1] as char;
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                host_start -= 1;
            } else {
                break;
            }
        }
        let has_scheme = host_start >= 8 && &html[host_start - 8..host_start] == "https://";
        if has_scheme {
            let mut end = hit + needle.len();
            while end < html.len() {
                let c = html.as_bytes()[end] as char;
                if c == '"' || c == '\'' || c == '\\' || c.is_whitespace() {
                    break;
                }
                end += 1;
            }
            if end > hit + needle.len() {
                let raw = &html[host_start - 8..end];
                let cleaned = raw.replace("\\u0026", "&").replace('\\', "");
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
        }
        search_from = hit + needle.len();
    }
    None
}

// ===========================================================================
// Fetch helpers (reqwest trực tiếp, như tiktok.rs)
// ===========================================================================

/// Dựng HeaderMap, bỏ qua header có giá trị không hợp lệ (vd cookie
/// chứa ký tự lạ) thay vì panic.
fn headers_of(pairs: &[(&str, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        if let (Ok(name), Ok(value)) = (
            k.parse::<reqwest::header::HeaderName>(),
            HeaderValue::from_str(v),
        ) {
            map.insert(name, value);
        }
    }
    map
}

/// GET 1 URL thành text, thử lại 1 lần khi lỗi (JS: retries 1).
/// HTTP >= 400 → lỗi `HTTP {status}` (như JS `fetchText`).
async fn fetch_text(
    http: &reqwest::Client,
    url: &str,
    headers: &[(&str, String)],
    timeout: Duration,
) -> Result<String, String> {
    let mut last_err = String::new();
    for _ in 0..=FETCH_RETRIES {
        let attempt = async {
            let resp = http
                .get(url)
                .headers(headers_of(headers))
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("HTTP {status}"));
            }
            resp.text().await.map_err(|e| e.to_string())
        };
        match attempt.await {
            Ok(text) => return Ok(text),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// GET 1 URL thành JSON, thử lại 1 lần (JS: `fetchJson`, retries 1
/// mặc định). HTTP >= 400 hoặc body null → lỗi `HTTP {status}`.
async fn fetch_json(
    http: &reqwest::Client,
    url: &str,
    headers: &[(&str, String)],
    timeout: Duration,
) -> Result<Value, String> {
    let mut last_err = String::new();
    for _ in 0..=FETCH_RETRIES {
        let attempt = async {
            let resp = http
                .get(url)
                .headers(headers_of(headers))
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("HTTP {status}"));
            }
            let text = resp.text().await.map_err(|e| e.to_string())?;
            let body: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            if body.is_null() {
                return Err(format!("HTTP {status}"));
            }
            Ok(body)
        };
        match attempt.await {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Tải 1 URL thành bytes + content-type, thử lại 1 lần (như
/// `download_bytes` của tiktok.rs). Trả lỗi của lần thử cuối.
/// `max_bytes` > 0 thì đọc theo chunk và lỗi sớm khi vượt cap (trước
/// đây tải xong mới kiểm tra `max_video_mb` ở caller).
async fn download_bytes(
    http: &reqwest::Client,
    url: &str,
    headers: &[(&str, String)],
    timeout: Duration,
    max_bytes: u64,
) -> Result<(Vec<u8>, String), String> {
    let mut last_err = String::new();
    for _ in 0..=FETCH_RETRIES {
        let attempt = async {
            let mut resp = http
                .get(url)
                .headers(headers_of(headers))
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("HTTP {status}"));
            }
            let ct = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                if max_bytes > 0 && (bytes.len() as u64 + chunk.len() as u64) > max_bytes {
                    return Err(format!("nội dung quá lớn (>{}MB)", max_bytes / 1_048_576));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok((bytes, ct))
        };
        match attempt.await {
            Ok(out) => return Ok(out),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn as_trimmed_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

fn page_headers() -> Vec<(&'static str, String)> {
    vec![
        ("User-Agent", PAGE_UA.to_string()),
        ("Accept", "text/html,application/xhtml+xml".to_string()),
    ]
}

// ===========================================================================
// Trích xuất theo nền tảng
// ===========================================================================

/// Port JS `extractTikTok`: thử bản URL gốc rồi bản đã lược tracking
/// param; mỗi bản gọi thẳng trang TikTok
/// ([`crate::tiktok::fetch_video_info_direct`]) — không qua API trung
/// gian. Lỗi gom lại như JS (`TikTok extraction failed (...)`, cắt
/// 220 ký tự). Các candidate chạy SONG SONG, lấy cái thành công đầu
/// tiên. Cookie trang trả về được giữ trong `MediaInfo.cookies` để
/// bước tải video CDN gửi kèm (không có → 403).
async fn extract_tiktok(http: &reqwest::Client, url: &str) -> Result<MediaInfo, String> {
    let mut candidates: Vec<String> = vec![normalize_url(url)];
    let cleaned = strip_tiktok_tracking_params(url);
    if cleaned != candidates[0] {
        candidates.push(cleaned);
    }
    let mut set = tokio::task::JoinSet::new();
    for candidate in &candidates {
        let client = http.clone();
        let candidate = candidate.clone();
        set.spawn(async move {
            match fetch_video_info_direct(&client, &candidate).await {
                Ok((info, cookies)) => Ok((candidate, info, cookies)),
                Err(e) => Err(e),
            }
        });
    }
    let mut errors: Vec<String> = Vec::new();
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok((candidate, info, cookies))) => {
                set.abort_all();
                return Ok(MediaInfo {
                    platform: Platform::TikTok,
                    source: "tiktok.com".to_string(),
                    cookies,
                    title: info.title,
                    author: info.author,
                    duration: info.duration,
                    thumbnail: info.thumbnail,
                    video_url: info.video_url,
                    audio_url: info.music_url,
                    page_url: candidate,
                });
            }
            Ok(Err(e)) => errors.push(e),
            Err(_) => {}
        }
    }
    Err(format!(
        "TikTok extraction failed ({})",
        truncate_chars(&errors.join(" | "), 220)
    ))
}

/// Port JS `extractOgMedia`: fetch trang rồi đọc og:video (+ og:image,
/// og:title). Lỗi host / không có og:video → Err như JS.
async fn extract_og_media(
    http: &reqwest::Client,
    url: &str,
    platform: Platform,
    allowed_hosts: &[String],
    cookies: &str,
) -> Result<MediaInfo, String> {
    if !host_allowed(url, allowed_hosts) {
        return Err(format!("host not allowed: {}", host_of(url)));
    }
    let mut headers = page_headers();
    if !cookies.trim().is_empty() {
        headers.push(("Cookie", cookies.trim().to_string()));
    }
    let html = fetch_text(http, url, &headers, FETCH_TIMEOUT).await?;
    let video_url = meta_content_any(
        &html,
        &[
            "og:video:secure_url",
            "og:video:url",
            "og:video",
            "twitter:player:stream",
        ],
    );
    if video_url.is_empty() {
        return Err(format!("no og:video found for {}", platform.as_str()));
    }
    let thumbnail = meta_content_any(&html, &["og:image"]);
    let title = extract_title(&html);
    Ok(MediaInfo {
        platform,
        source: "og-meta".to_string(),
        cookies: String::new(),
        title: if title.is_empty() {
            format!("{} media", platform.as_str())
        } else {
            title
        },
        author: platform.as_str().to_string(),
        duration: 0,
        thumbnail,
        video_url,
        audio_url: String::new(),
        page_url: url.to_string(),
    })
}

/// Port JS `extractYouTube`: oEmbed gốc của YouTube (chỉ lấy title/author/
/// thumbnail, lỗi nuốt lặng) → quét trang tìm link googlevideo trực
/// tiếp → og:video. Không lấy được media thì lỗi như JS.
/// (Đã bỏ noembed: trung gian thừa, oEmbed gốc trả đủ 3 trường này.)
async fn extract_youtube(
    http: &reqwest::Client,
    url: &str,
    allowed_hosts: &[String],
) -> Result<MediaInfo, String> {
    let mut title = "YouTube video".to_string();
    let mut author = "YouTube".to_string();
    let mut thumbnail = String::new();
    let oembed_url = format!(
        "https://www.youtube.com/oembed?url={}&format=json",
        encode_component(url)
    );
    // Chỉ gọi oEmbed gốc của YouTube (noembed đã bỏ: trung gian thừa,
    // oEmbed gốc trả đủ title/author/thumbnail; lỗi thì giữ mặc định
    // rồi quét trang như trước).
    if let Ok(o) = fetch_json(http, &oembed_url, &[], OEMBED_TIMEOUT).await {
        title = as_trimmed_str(o.get("title")).if_empty(title);
        author = as_trimmed_str(o.get("author_name")).if_empty(author);
        thumbnail = as_trimmed_str(o.get("thumbnail_url"));
    }
    if host_allowed(url, allowed_hosts) {
        // Lỗi ở bước quét trang được nuốt lặng như JS (try/catch {}).
        let headers: Vec<(&str, String)> = vec![
            ("User-Agent", "Mozilla/5.0".to_string()),
            ("Accept-Language", "en-US,en;q=0.9".to_string()),
        ];
        if let Ok(html) = fetch_text(http, url, &headers, YOUTUBE_PAGE_TIMEOUT).await {
            if let Some(media) = scan_googlevideo(&html) {
                return Ok(MediaInfo {
                    platform: Platform::Youtube,
                    source: "page-scan".to_string(),
                    cookies: String::new(),
                    title: title.clone(),
                    author: author.clone(),
                    duration: 0,
                    thumbnail: thumbnail.clone(),
                    video_url: media,
                    audio_url: String::new(),
                    page_url: url.to_string(),
                });
            }
            let og = meta_content_any(
                &html,
                &["og:video:secure_url", "og:video:url", "og:video"],
            );
            if !og.is_empty() && host_allowed(&og, allowed_hosts) {
                return Ok(MediaInfo {
                    platform: Platform::Youtube,
                    source: "og-meta".to_string(),
                    cookies: String::new(),
                    title: title.clone(),
                    author: author.clone(),
                    duration: 0,
                    thumbnail: thumbnail.clone(),
                    video_url: og,
                    audio_url: String::new(),
                    page_url: url.to_string(),
                });
            }
        }
    }
    Err(format!(
        "YouTube direct media unavailable in pure-JS mode ({title})"
    ))
}

/// Port JS `extractGeneric`: như og-media với nền tảng generic.
async fn extract_generic(
    http: &reqwest::Client,
    url: &str,
    allowed_hosts: &[String],
) -> Result<MediaInfo, String> {
    extract_og_media(http, url, Platform::Generic, allowed_hosts, "").await
}

/// Timeout chạy yt-dlp 1 lần (tải trang + trích JSON). Chạy trong task
/// nền autodown nên không vướng tiêu chí <1s của lệnh.
const YT_DLP_TIMEOUT: Duration = Duration::from_secs(90);

/// Thông báo khi máy chạy bot chưa cài yt-dlp — trả về nhóm để user
/// biết phải làm gì, thay vì lỗi chung chung.
pub const YT_DLP_MISSING_MSG: &str =
    "chưa cài yt-dlp trên máy chạy bot — cài bằng `brew install yt-dlp` rồi restart bot";

/// Lỗi của yt-dlp: thiếu binary (báo rõ, không fallback) hay chạy lỗi
/// / không có media (caller fallback extractor cũ).
enum YtdlpError {
    Missing,
    Failed(String),
}

/// Chạy `yt-dlp --dump-json --no-playlist <url>` 1 lần, trả JSON.
/// `--no-warnings` để stdout là JSON sạch (cảnh báo không lẫn vào).
async fn run_ytdlp_dump_json(yt_dlp_path: &str, url: &str) -> Result<Value, YtdlpError> {
    let fut = tokio::process::Command::new(yt_dlp_path)
        .args(["--dump-json", "--no-playlist", "--no-warnings", url])
        .output();
    let out = match tokio::time::timeout(YT_DLP_TIMEOUT, fut).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(YtdlpError::Missing);
        }
        Ok(Err(e)) => return Err(YtdlpError::Failed(e.to_string())),
        Err(_) => {
            return Err(YtdlpError::Failed(
                "yt-dlp quá thời gian 90s".to_string(),
            ));
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let last = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        return Err(YtdlpError::Failed(if last.is_empty() {
            format!("yt-dlp lỗi (exit {})", out.status)
        } else {
            truncate_chars(last, 200)
        }));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    serde_json::from_str(trimmed)
        .or_else(|_| {
            // Phòng khi có nhiều dòng JSON: thử dòng đầu tiên.
            let first = trimmed.lines().next().unwrap_or("");
            serde_json::from_str(first)
        })
        .map_err(|e| YtdlpError::Failed(format!("yt-dlp trả JSON lỗi: {e}")))
}

/// Tải file media bằng chính yt-dlp (`yt-dlp -o <dir>/ytdlp.%(ext)s
/// <page_url>`). Dùng khi tải trực tiếp URL CDN đã trích bị chặn —
/// thường HTTP 403 (URL hết hạn / chặn hotlink / thiếu header mà chỉ
/// yt-dlp mới xử lý được: nó tự trích lại URL mới nên không dính URL
/// cũ đã chết). `--max-filesize` chặn file vượt cap như đường tải
/// trực tiếp. Trả (bytes, content-type đoán từ đuôi file thật).
async fn download_via_ytdlp(
    yt_dlp_path: &str,
    page_url: &str,
    is_video: bool,
    dir: &Path,
    max_bytes: u64,
) -> Result<(Vec<u8>, String), YtdlpError> {
    let template = dir.join("ytdlp.%(ext)s");
    // Video: cap 720p — đủ nét trong chat, tải + convert nhanh hơn
    // hẳn best 1080p/4K (live 2026-12-05: tải TikTok 30–48s, phần lớn
    // là tải/convert trước upload, upload chỉ ~3s). Audio giữ nguyên.
    let format = if is_video {
        "bv[height<=720]+ba/b[height<=720]"
    } else {
        "ba/b"
    };
    let max_arg = format!("{}M", (max_bytes / 1_048_576).max(1));
    let fut = tokio::process::Command::new(yt_dlp_path)
        .args([
            "--no-playlist",
            "--no-warnings",
            "--max-filesize",
            &max_arg,
            "-f",
            format,
            "-o",
            &template.to_string_lossy(),
            page_url,
        ])
        .output();
    let out = match tokio::time::timeout(DOWNLOAD_TIMEOUT, fut).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(YtdlpError::Missing);
        }
        Ok(Err(e)) => return Err(YtdlpError::Failed(e.to_string())),
        Err(_) => {
            return Err(YtdlpError::Failed(format!(
                "yt-dlp tải quá thời gian {}s",
                DOWNLOAD_TIMEOUT.as_secs()
            )));
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let last = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        return Err(YtdlpError::Failed(if last.is_empty() {
            format!("yt-dlp lỗi (exit {})", out.status)
        } else {
            truncate_chars(last, 200)
        }));
    }
    // Tìm file yt-dlp vừa tải (đuôi thật do yt-dlp chọn).
    let mut found: Option<PathBuf> = None;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("ytdlp.") {
                found = Some(e.path());
                break;
            }
        }
    }
    let Some(path) = found else {
        return Err(YtdlpError::Failed(
            "yt-dlp chạy xong nhưng không thấy file tải về".to_string(),
        ));
    };
    let bytes = std::fs::read(&path).map_err(|e| YtdlpError::Failed(e.to_string()))?;
    if bytes.is_empty() {
        return Err(YtdlpError::Failed(
            "yt-dlp tải về file rỗng".to_string(),
        ));
    }
    if (bytes.len() as u64) > max_bytes {
        return Err(YtdlpError::Failed(format!(
            "video quá lớn ({} > {}MB)",
            fmt_bytes(bytes.len() as u64),
            max_bytes / 1_048_576
        )));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ct = match ext.as_str() {
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        _ => "application/octet-stream",
    };
    Ok((bytes, ct.to_string()))
}

/// Chọn URL media trực tiếp từ `formats` của yt-dlp: ưu tiên format
/// gộp (video+audio) có độ phân giải cao nhất NHƯNG cap 720p (đủ nét
/// trong chat, tải nhanh hơn hẳn best 1080p/4K — live 2026-12-05 tải
/// TikTok 30–48s, phần lớn là tải/convert trước upload); nếu không có
/// format nào ≤720p thì lấy format thấp nhất có thể (đỡ nặng nhất).
/// Không có format gộp thì video-only tốt nhất (cùng luật cap) +
/// audio-only tốt nhất (trả về cặp `(video_url, audio_url)`).
fn pick_ytdlp_media(formats: &[Value]) -> (String, String) {
    fn codec(v: &Value, key: &str) -> String {
        as_trimmed_str(v.get(key))
    }
    fn has_codec(c: &str) -> bool {
        !c.is_empty() && c != "none"
    }
    fn height(v: &Value) -> i64 {
        v.get("height").and_then(|x| x.as_i64()).unwrap_or(0)
    }
    fn size(v: &Value) -> i64 {
        v.get("filesize")
            .and_then(|x| x.as_i64())
            .or_else(|| v.get("filesize_approx").and_then(|x| x.as_i64()))
            .unwrap_or(0)
    }
    fn url_of(v: &Value) -> String {
        as_trimmed_str(v.get("url"))
    }
    /// Format ứng viên có tốt hơn format đang giữ không: dưới cap
    /// (≤720p) luôn thắng trên cap; trong cùng nhóm thì dưới cap lấy
    /// cao nhất, trên cap lấy thấp nhất (đỡ nặng), rồi file lớn hơn.
    const MAX_HEIGHT: i64 = 720;
    fn better(cur: &Option<&Value>, cand: &Value) -> bool {
        let Some(c) = cur else {
            return true;
        };
        let (ch, cs) = (height(c), size(c));
        let (nh, ns) = (height(cand), size(cand));
        match (ch <= MAX_HEIGHT, nh <= MAX_HEIGHT) {
            (true, false) => false,
            (false, true) => true,
            (true, true) => (nh, ns) > (ch, cs),
            (false, false) => nh < ch || (nh == ch && ns > cs),
        }
    }
    let mut best_combined: Option<&Value> = None;
    let mut best_video: Option<&Value> = None;
    let mut best_audio: Option<&Value> = None;
    for f in formats {
        if url_of(f).is_empty() {
            continue;
        }
        let vc = codec(f, "vcodec");
        let ac = codec(f, "acodec");
        if has_codec(&vc) && has_codec(&ac) {
            if better(&best_combined, f) {
                best_combined = Some(f);
            }
        } else if has_codec(&vc) {
            if better(&best_video, f) {
                best_video = Some(f);
            }
        } else if has_codec(&ac) {
            if better(&best_audio, f) {
                best_audio = Some(f);
            }
        }
    }
    if let Some(f) = best_combined {
        return (url_of(f), String::new());
    }
    (
        best_video.map(url_of).unwrap_or_default(),
        best_audio.map(url_of).unwrap_or_default(),
    )
}

/// Parse JSON `yt-dlp --dump-json` thành MediaInfo. Trả `None` khi
/// không có URL media trực tiếp nào dùng được.
fn parse_ytdlp_json(v: &Value, platform: Platform, page_url: &str) -> Option<MediaInfo> {
    let title = as_trimmed_str(v.get("title"));
    let author = as_trimmed_str(v.get("uploader")).if_empty(as_trimmed_str(v.get("channel")));
    let duration = v
        .get("duration")
        .and_then(|x| x.as_f64())
        .map(|d| d as i64)
        .unwrap_or(0);
    let thumbnail = as_trimmed_str(v.get("thumbnail"));
    let page = as_trimmed_str(v.get("webpage_url")).if_empty(page_url.to_string());
    let (video_url, audio_url) = match v.get("formats").and_then(|f| f.as_array()) {
        Some(formats) if !formats.is_empty() => pick_ytdlp_media(formats),
        _ => (as_trimmed_str(v.get("url")), String::new()),
    };
    if video_url.is_empty() && audio_url.is_empty() {
        return None;
    }
    Some(MediaInfo {
        platform,
        source: "yt-dlp".to_string(),
        cookies: String::new(),
        title: if title.is_empty() {
            format!("{} video", platform.as_str())
        } else {
            title
        },
        author,
        duration,
        thumbnail,
        video_url,
        audio_url,
        page_url: page,
    })
}

/// Trích media bằng yt-dlp (trình tải chính — 1000+ trang).
/// Thiếu binary → `Missing`; chạy lỗi / không có media → `Failed`.
async fn extract_with_ytdlp(
    yt_dlp_path: &str,
    platform: Platform,
    url: &str,
) -> Result<MediaInfo, YtdlpError> {
    let json = run_ytdlp_dump_json(yt_dlp_path, url).await?;
    parse_ytdlp_json(&json, platform, url).ok_or_else(|| {
        YtdlpError::Failed("yt-dlp không tìm được media trực tiếp".to_string())
    })
}

/// Trích media info từ link theo nền tảng (chỉ gọi mạng, không chạm
/// state): kiểm tra circuit + ghi kết quả circuit do caller làm
/// (xem `autodown_handle_event_concurrent`) để không giữ lock state
/// xuyên suốt lúc tải trang/oEmbed.
///
/// Thứ tự: yt-dlp trước (trình tải chính); thiếu binary thì báo rõ
/// (không fallback — extractor cũ cũng sẽ lỗi và che mất nguyên nhân);
/// yt-dlp chạy lỗi thì fallback extractor cũ theo nền tảng
/// (TikTok: gọi thẳng trang TikTok; còn lại: og-meta/page-scan).
async fn extract_by_platform(
    ctx: &AutodownEventCtx<'_>,
    platform: Platform,
    url: &str,
) -> Result<MediaInfo, String> {
    match extract_with_ytdlp(ctx.yt_dlp_path, platform, url).await {
        Ok(info) => return Ok(info),
        Err(YtdlpError::Missing) => return Err(YT_DLP_MISSING_MSG.to_string()),
        Err(YtdlpError::Failed(e)) => {
            println!(
                "[autodown] yt-dlp lỗi ({} {url}), fallback extractor cũ: {e}",
                platform.as_str()
            );
        }
    }
    match platform {
        Platform::TikTok => extract_tiktok(ctx.http, url).await,
        Platform::Facebook | Platform::Instagram => {
            extract_og_media(
                ctx.http,
                url,
                platform,
                ctx.allowed_hosts,
                ctx.facebook_cookies,
            )
            .await
        }
        Platform::Youtube => extract_youtube(ctx.http, url, ctx.allowed_hosts).await,
        Platform::Twitter => {
            extract_og_media(ctx.http, url, platform, ctx.allowed_hosts, "").await
        }
        Platform::Generic => extract_generic(ctx.http, url, ctx.allowed_hosts).await,
    }
}

/// Mã hóa 1 thành phần query như JS `encodeURIComponent` (cùng cách
/// làm của tiktok.rs).
fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

trait IfEmpty {
    fn if_empty(self, fallback: String) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: String) -> String {
        if self.is_empty() {
            fallback
        } else {
            self
        }
    }
}

// ===========================================================================
// Tải + gửi media (port JS `downloadAndSend`, trả bước thay vì gửi trực tiếp)
// ===========================================================================

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Thư mục tạm duy nhất cho 1 lần tải (JS dùng tiền tố "jt_autodown_",
/// bản Rust dùng "autodown_").
fn make_temp_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "autodown_{}_{n}",
        std::process::id() + (nanos as u32 % 100000)
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Xóa thư mục tạm (router gọi sau khi gửi xong; đường lỗi tự dọn —
/// như khối `finally` của JS).
pub fn cleanup_temp_dir(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// Caption gửi kèm media — đúng từng dòng JS `downloadAndSend`.
/// `author == "Không rõ"` được coi như không có tác giả (xem ghi chú
/// đầu file): dòng `👤` bị bỏ như JS (JS mặc định tác giả = tên nền
/// tảng nên dòng cũng bị bỏ).
pub fn autodown_caption(info: &MediaInfo, size: u64, ext: &str) -> String {
    let mut parts: Vec<String> = vec![format!("⬇️ AutoDown [{}]", info.platform.as_str())];
    if !info.title.is_empty() {
        parts.push(truncate_chars(&info.title, 180));
    }
    if !info.author.is_empty()
        && info.author != info.platform.as_str()
        && info.author != "Không rõ"
    {
        parts.push(format!("👤 {}", info.author));
    }
    parts.push(format!(
        "📦 {} • {} • {}",
        fmt_bytes(size),
        ext.to_ascii_uppercase(),
        if info.source.is_empty() {
            "extract".to_string()
        } else {
            info.source.clone()
        }
    ));
    parts.join("\n")
}

/// Port JS `downloadAndSend`: lấy 1 file media (video trước, không có
/// thì nhạc) về thư mục tạm rồi trả bước `SendMedia` cho router gửi.
/// Lỗi → Err (router báo lỗi 1 lần / tin nhắn, như `eventErrorSent`).
/// Thư mục tạm chỉ sống khi thành công (router xóa sau khi gửi); lỗi
/// thì hàm tự dọn.
/// Chỉ nhận `max_video_mb` (số, copy) thay vì `&AutodownEventState` để
/// đường concurrent tải mà không cần giữ lock state.
async fn download_and_send(
    max_video_mb: u64,
    ctx: &AutodownEventCtx<'_>,
    info: &MediaInfo,
) -> Result<AutodownStep, String> {
    let media_url = if !info.video_url.is_empty() {
        info.video_url.clone()
    } else {
        info.audio_url.clone()
    };
    if media_url.is_empty() {
        return Err("no media url".to_string());
    }
    if !host_allowed(&media_url, ctx.allowed_hosts) {
        return Err(format!("media host not allowed: {}", host_of(&media_url)));
    }

    let dir = make_temp_dir();
    let result = download_and_send_inner(max_video_mb, ctx, info, &media_url, &dir).await;
    if result.is_err() {
        cleanup_temp_dir(&dir);
    }
    result
}

async fn download_and_send_inner(
    max_video_mb: u64,
    ctx: &AutodownEventCtx<'_>,
    info: &MediaInfo,
    media_url: &str,
    dir: &Path,
) -> Result<AutodownStep, String> {
    // Tra cache bytes trước (như `cachedMedia` của JS qua MediaCache);
    // trượt thì tải rồi lưu cache.
    let (bytes, content_type) = match ctx
        .media_cache
        .lookup(media_url)
        .and_then(|p| std::fs::read(p).ok())
    {
        Some(b) if !b.is_empty() => (b, String::new()),
        _ => {
            let mut headers: Vec<(&str, String)> = vec![
                ("User-Agent", PAGE_UA.to_string()),
                (
                    "Referer",
                    if info.page_url.is_empty() {
                        media_url.to_string()
                    } else {
                        info.page_url.clone()
                    },
                ),
            ];
            // Video CDN TikTok cần cookie trang trả về lúc trích xuất
            // (không có → 403); các nguồn khác để trống nên không gửi.
            if !info.cookies.trim().is_empty() {
                headers.push(("Cookie", info.cookies.trim().to_string()));
            }
            // Tải trực tiếp URL CDN đã trích; lỗi (thường HTTP 403: URL
            // hết hạn / CDN chặn hotlink) thì tải lại bằng chính yt-dlp
            // từ trang gốc — yt-dlp tự trích URL mới nên qua được.
            // Lỗi vượt cap dung lượng thì không fallback (yt-dlp cũng
            // sẽ tải đúng file to đó).
            let max_bytes = (max_video_mb.max(1)) * 1_048_576;
            let (b, ct) = match download_bytes(
                ctx.http,
                media_url,
                &headers,
                DOWNLOAD_TIMEOUT,
                max_bytes,
            )
            .await
            {
                Ok(v) => v,
                Err(e) if !e.starts_with("nội dung quá lớn") => {
                    if info.page_url.is_empty() {
                        return Err(e);
                    }
                    println!(
                        "[autodown] tải trực tiếp lỗi ({e}), fallback yt-dlp: {media_url}"
                    );
                    match download_via_ytdlp(
                        ctx.yt_dlp_path,
                        &info.page_url,
                        !info.video_url.is_empty(),
                        dir,
                        max_bytes,
                    )
                    .await
                    {
                        Ok(v) => v,
                        Err(YtdlpError::Missing) => {
                            return Err(YT_DLP_MISSING_MSG.to_string());
                        }
                        Err(YtdlpError::Failed(f)) => {
                            return Err(format!("{e}; yt-dlp cũng lỗi: {f}"));
                        }
                    }
                }
                Err(e) => return Err(e),
            };
            if b.is_empty() {
                return Err("empty media".to_string());
            }
            ctx.media_cache.store(media_url, &b, &ct);
            (b, ct)
        }
    };
    let size = bytes.len() as u64;
    if !info.video_url.is_empty() {
        let max_bytes = (max_video_mb.max(1)) * 1_048_576;
        if size > max_bytes {
            return Err(format!(
                "video quá lớn ({} > {}MB)",
                fmt_bytes(size),
                max_video_mb
            ));
        }
    }
    let ext = ext_from(
        &content_type,
        media_url,
        if info.video_url.is_empty() { "mp3" } else { "mp4" },
    );
    let file_name = format!(
        "{}_{}.{}",
        safe_filename(info.platform.as_str(), "media"),
        now_ms(),
        ext
    );
    let file = dir.join(file_name);
    std::fs::write(&file, &bytes).map_err(|e| e.to_string())?;
    Ok(AutodownStep::SendMedia {
        text: autodown_caption(info, size, &ext),
        file,
        temp_dir: dir.to_path_buf(),
        thumbnail: info.thumbnail.clone(),
    })
}

// ===========================================================================
// Điểm vào pipeline — port JS `handleEvent`
// ===========================================================================

/// Xử lý 1 tin nhắn nhóm: trả về các bước router cần làm, theo thứ tự
/// URL xuất hiện (như JS gửi lần lượt từng URL).
///
/// Điều kiện gọi (router/listen đảm bảo, như các guard đầu của JS):
/// tin nhắn thường (không phải lệnh — hàm tự bỏ tin bắt đầu bằng
/// prefix), không phải của bot. `is_group` + `group_enabled` (cờ
/// autodown của nhóm trong ThreadData) phải đúng thì mới xử lý.
///
/// ĐƯỜNG CHẠY THẬT (listen gọi): `autodown_handle_event_concurrent`
/// nhận `&Mutex<State>` và chỉ khóa state lúc đọc/ghi các bảng nhỏ
/// (rate/dedup/circuit/info-cache/slot) — extract trang + tải file
/// (mạng, hàng chục giây) chạy KHÔNG giữ lock. Trước đây caller giữ
/// lock xuyên suốt cả pipeline nên 1 link TikTok đang tải là autodown
/// của MỌI nhóm đều đứng chờ; slot `max_concurrent_downloads` vẫn
/// giới hạn số lượt tải song song như cũ.
pub async fn autodown_handle_event_concurrent(
    state: &tokio::sync::Mutex<AutodownEventState>,
    ctx: &AutodownEventCtx<'_>,
    text: &str,
    thread_id: &str,
    is_group: bool,
    group_enabled: bool,
) -> Vec<AutodownStep> {
    let mut out: Vec<AutodownStep> = Vec::new();
    let (enabled, max_video_mb) = {
        let s = state.lock().await;
        (s.config.enabled, s.config.max_video_mb as u64)
    };
    if !is_group || !group_enabled || !enabled {
        return out;
    }
    // Cheap-reject: không có link hỗ trợ thì không chạm state (như JS).
    let supported = plan_supported_urls(text, ctx.prefix);
    if supported.is_empty() {
        return out;
    }

    let mut error_sent = false;
    for (raw_url, platform) in supported {
        let key = format!("{}:{}", platform.as_str(), url_key(&raw_url));

        // Info-cache trúng → tải gửi ngay, bỏ qua rate/dedup/circuit.
        // LƯU Ý: mỗi lần chạm state phải gán vào `let` rồi mới dùng —
        // guard tạm của `state.lock().await...` trong điều kiện `if let`
        // sống tới hết câu lệnh `if` nên lần lock tiếp theo trong thân
        // sẽ deadlock chính nó (Mutex tokio không reentrant).
        let cached = state.lock().await.info_cache_get(&key);
        if let Some(cached) = cached {
            if cached.ok {
                if let Some(info) = cached.info {
                    let acquired = state.lock().await.acquire_slot();
                    if !acquired {
                        break;
                    }
                    match download_and_send(max_video_mb, ctx, &info).await {
                        Ok(step) => out.push(step),
                        Err(e) => {
                            if !error_sent {
                                error_sent = true;
                                out.push(AutodownStep::Reply(format!(
                                    "❌ AutoDown: không gửi được media ({e})"
                                )));
                            }
                        }
                    }
                    state.lock().await.release_slot();
                }
            }
            continue;
        }

        let deduped = state.lock().await.check_and_mark_dedup(thread_id, &key);
        if deduped {
            continue;
        }
        let circuit_open = state.lock().await.circuit_open(platform.circuit_key());
        if circuit_open {
            continue;
        }
        let allowed = state.lock().await.consume_rate(thread_id);
        if !allowed {
            break;
        }
        let acquired = state.lock().await.acquire_slot();
        if !acquired {
            break;
        }
        let circuit = platform.circuit_key();
        match extract_by_platform(ctx, platform, &raw_url).await {
            Ok(info) => {
                state.lock().await.record_circuit_success(circuit);
                state.lock().await.info_cache_put_success(&key, info.clone());
                match download_and_send(max_video_mb, ctx, &info).await {
                    Ok(step) => out.push(step),
                    Err(e) => {
                        if !error_sent {
                            error_sent = true;
                            out.push(AutodownStep::Reply(format!(
                                "❌ AutoDown: không gửi được media ({e})"
                            )));
                        }
                    }
                }
            }
            Err(e) => {
                state.lock().await.record_circuit_fail(circuit);
                state.lock().await.info_cache_put_failure(&key);
                if !error_sent {
                    error_sent = true;
                    out.push(AutodownStep::Reply(format!(
                        "❌ AutoDown: không lấy được media từ link {}.\n{}",
                        platform.as_str(),
                        truncate_chars(&e, 180)
                    )));
                }
            }
        }
        state.lock().await.release_slot();
    }
    out
}

/// Adapter giữ API cũ (`&mut State`) cho test: gói state vào Mutex tạm
/// rồi gọi đường concurrent — test vẫn chạy đúng logic mới mà không
/// phải đổi call-site.
pub async fn autodown_handle_event(
    state: &mut AutodownEventState,
    ctx: &AutodownEventCtx<'_>,
    text: &str,
    thread_id: &str,
    is_group: bool,
    group_enabled: bool,
) -> Vec<AutodownStep> {
    let owned = std::mem::take(state);
    let m = tokio::sync::Mutex::new(owned);
    let out =
        autodown_handle_event_concurrent(&m, ctx, text, thread_id, is_group, group_enabled)
            .await;
    *state = m.into_inner();
    out
}

// ===========================================================================
// Test (offline — không gọi mạng)
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration as StdDuration;

    fn test_client() -> reqwest::Client {
        reqwest::Client::new()
    }

    fn test_ctx<'a>(
        http: &'a reqwest::Client,
        cache: &'a MediaCache,
    ) -> AutodownEventCtx<'a> {
        AutodownEventCtx {
            http,
            media_cache: cache,
            allowed_hosts: &[],
            facebook_cookies: "",
            yt_dlp_path: "yt-dlp",
            prefix: "/",
        }
    }

    fn test_cache(tag: &str) -> (MediaCache, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "autodown_test_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        (MediaCache::with_config(root.clone(), StdDuration::from_secs(3600), 1024 * 1024), root)
    }

    // --- URL: trích xuất / chuẩn hóa / key ---

    #[test]
    fn extract_urls_cat_dau_cau_va_khu_trung() {
        let text = "xem này https://www.tiktok.com/@u/video/123, hay quá! còn https://youtu.be/abc?x=1.";
        let urls = extract_urls(text);
        assert_eq!(urls.len(), 2);
        assert!(urls[0].starts_with("https://www.tiktok.com/@u/video/123"));
        assert_eq!(urls[1], "https://youtu.be/abc?x=1");
        // Trùng → chỉ giữ 1; link không http bị bỏ.
        let dup = extract_urls("a https://x.com/a b https://x.com/a c ftp://x.com/a");
        assert_eq!(dup, vec!["https://x.com/a".to_string()]);
        // Dấu đóng ngoặc/kép cắt URL như regex JS.
        let cut = extract_urls("xem (https://fb.watch/abc) nhé");
        assert_eq!(cut, vec!["https://fb.watch/abc".to_string()]);
        assert!(extract_urls("không có link nào").is_empty());
    }

    #[test]
    fn normalize_va_url_key_bo_hash_va_tracking_param() {
        assert_eq!(
            normalize_url("https://www.tiktok.com/@u/video/1#frag"),
            "https://www.tiktok.com/@u/video/1"
        );
        assert_eq!(
            url_key("https://www.tiktok.com/@u/video/1?_r=1&web_id=9&x=2#frag"),
            "https://www.tiktok.com/@u/video/1?x=2"
        );
        assert_eq!(
            url_key("HTTPS://WWW.TikTok.COM/@U/Video/1"),
            "https://www.tiktok.com/@u/video/1"
        );
        // Parse lỗi → chuỗi trim chữ thường.
        assert_eq!(url_key("  not a url  "), "not a url");
    }

    #[test]
    fn strip_tiktok_tracking_params_bo_them_13_param() {
        let u = strip_tiktok_tracking_params(
            "https://www.tiktok.com/@u/video/1?checksum=1&sec_user_id=2&u_code=3&keep=4",
        );
        assert_eq!(u, "https://www.tiktok.com/@u/video/1?keep=4");
    }

    // --- nền tảng ---

    #[test]
    fn detect_platform_du_host_nhu_js() {
        assert_eq!(detect_platform("https://www.tiktok.com/@u/video/1"), Platform::TikTok);
        assert_eq!(detect_platform("https://vm.tiktok.com/abc"), Platform::TikTok);
        assert_eq!(detect_platform("https://vt.tiktok.com/abc"), Platform::TikTok);
        assert_eq!(detect_platform("https://www.douyin.com/video/1"), Platform::TikTok);
        assert_eq!(detect_platform("https://www.youtube.com/watch?v=1"), Platform::Youtube);
        assert_eq!(detect_platform("https://youtu.be/abc"), Platform::Youtube);
        assert_eq!(detect_platform("https://r1.googlevideo.com/videoplayback?x=1"), Platform::Youtube);
        assert_eq!(detect_platform("https://www.facebook.com/watch/?v=1"), Platform::Facebook);
        assert_eq!(detect_platform("https://fb.watch/abc"), Platform::Facebook);
        assert_eq!(detect_platform("https://www.instagram.com/p/abc/"), Platform::Instagram);
        assert_eq!(detect_platform("https://www.twitter.com/u/status/1"), Platform::Twitter);
        assert_eq!(detect_platform("https://x.com/u/status/1"), Platform::Twitter);
        assert_eq!(detect_platform("https://drive.google.com/file/d/1"), Platform::Generic);
        assert_eq!(detect_platform("https://imgur.com/a/b"), Platform::Generic);
        // Host na ná không khớp: tiktok.com.evil.com, eviltiktok.com.
        assert_eq!(detect_platform("https://tiktok.com.evil.com/x"), Platform::Generic);
        assert_eq!(detect_platform("https://eviltiktok.com/x"), Platform::Generic);
    }

    #[test]
    fn circuit_key_meta_chung_fb_ig() {
        assert_eq!(Platform::Facebook.circuit_key(), "meta");
        assert_eq!(Platform::Instagram.circuit_key(), "meta");
        assert_eq!(Platform::TikTok.circuit_key(), "tiktok");
        assert_eq!(Platform::Youtube.circuit_key(), "youtube");
    }

    // --- lệnh / cheap-reject ---

    #[test]
    fn is_command_message_chi_nhan_prefix() {
        assert!(is_command_message("/autodown on", "/"));
        assert!(is_command_message("  /menu", "/"));
        assert!(!is_command_message("xem link này https://x.com/1", "/"));
        assert!(!is_command_message("/menu", ""));
    }

    #[test]
    fn plan_supported_urls_loc_link_khong_ho_tro_va_lenh() {
        assert!(plan_supported_urls("/tiktok https://www.tiktok.com/@u/video/1", "/").is_empty());
        assert!(plan_supported_urls("xem https://drive.google.com/file/d/1 nhé", "/").is_empty());
        let got = plan_supported_urls(
            "2 link https://www.tiktok.com/@u/video/1 và https://youtu.be/abc nhé",
            "/",
        );
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].1, Platform::TikTok);
        assert_eq!(got[1].1, Platform::Youtube);
    }

    // --- format helpers ---

    #[test]
    fn fmt_bytes_giong_js() {
        assert_eq!(fmt_bytes(524_288), "0.50MB");
        assert_eq!(fmt_bytes(1_048_576), "1.00MB");
        assert_eq!(fmt_bytes(12_582_912), "12.0MB");
        assert_eq!(fmt_bytes(0), "0.00MB");
    }

    #[test]
    fn ext_from_uu_tien_content_type_roi_url() {
        assert_eq!(ext_from("video/mp4", "https://cdn/v.webm", "mp4"), "mp4");
        assert_eq!(ext_from("image/jpeg", "https://cdn/a.png", "mp4"), "jpg");
        assert_eq!(ext_from("audio/mpeg", "https://cdn/a", "mp4"), "mp3");
        assert_eq!(ext_from("audio/aac", "https://cdn/a", "mp4"), "m4a");
        assert_eq!(ext_from("", "https://cdn/clip.WEBM?x=1", "mp4"), "webm");
        assert_eq!(ext_from("", "https://cdn/noext", "mp4"), "mp4");
        assert_eq!(ext_from("", "https://cdn/a.toolongext", "mp4"), "mp4");
    }

    #[test]
    fn safe_filename_chi_giu_ky_tu_an_toan() {
        assert_eq!(safe_filename("tiktok", "media"), "tiktok");
        assert_eq!(safe_filename("a/b c:d", "media"), "a_b_c_d");
        assert_eq!(safe_filename("!!!", "media"), "media");
        assert!(safe_filename(&"x".repeat(100), "media").chars().count() <= 80);
    }

    // --- quét HTML ---

    #[test]
    fn meta_content_any_ca_2_thu_tu_attribute_va_unescape() {
        let html = r#"<html><head>
            <meta property="og:video:secure_url" content="https://cdn/v.mp4?a=1&amp;b=2">
            <meta content="https://cdn/img.jpg" property="og:image">
            <meta property='og:title' content='Tiêu đề &quot;hay&quot;'>
        </head></html>"#;
        assert_eq!(
            meta_content_any(&html, &["og:video:secure_url"]),
            "https://cdn/v.mp4?a=1&b=2"
        );
        assert_eq!(meta_content_any(&html, &["og:image"]), "https://cdn/img.jpg");
        assert_eq!(
            meta_content_any(&html, &["og:video:url", "og:video"]),
            ""
        );
        assert_eq!(extract_title(html), "Tiêu đề \"hay\"");
    }

    #[test]
    fn extract_title_fallback_the_title() {
        let html = "<html><head><title>  Video hay </title></head></html>";
        assert_eq!(extract_title(html), "Video hay");
        assert_eq!(extract_title("<html></html>"), "");
    }

    #[test]
    fn scan_googlevideo_tim_link_va_bo_escape() {
        // Đúng JS (autodown.js:364): regex [^"'\\\s]+ dừng ở dấu `\`
        // nên link `...?expire=1\u0026ip=2` chỉ khớp tới `...?expire=1`.
        // Không "sửa" cho thông minh hơn JS — hành vi phải giống hệt.
        let html = r#"xxx "https://r1---sn-abc.googlevideo.com/videoplayback?expire=1\u0026ip=2" yyy"#;
        assert_eq!(
            scan_googlevideo(html).unwrap(),
            "https://r1---sn-abc.googlevideo.com/videoplayback?expire=1"
        );
        assert_eq!(scan_googlevideo("không có gì"), None);
        // Không có https:// trước host → không khớp như regex JS.
        assert_eq!(
            scan_googlevideo("x googlevideo.com/videoplayback?expire=1"),
            None
        );
    }

    // --- caption ---

    #[test]
    fn autodown_caption_dung_tung_dong_js() {
        let info = MediaInfo {
            platform: Platform::TikTok,
            source: "tiktok.com".to_string(),
            cookies: String::new(),
            title: "Clip hay".to_string(),
            author: "An".to_string(),
            duration: 42,
            thumbnail: String::new(),
            video_url: "https://cdn/v.mp4".to_string(),
            audio_url: String::new(),
            page_url: "https://www.tiktok.com/@u/video/1".to_string(),
        };
        assert_eq!(
            autodown_caption(&info, 2_097_152, "mp4"),
            "⬇️ AutoDown [tiktok]\nClip hay\n👤 An\n📦 2.00MB • MP4 • tiktok.com"
        );
        // Tác giả trùng nền tảng hoặc "Không rõ" → bỏ dòng 👤.
        let mut no_author = info.clone();
        no_author.author = "tiktok".to_string();
        assert!(!autodown_caption(&no_author, 100, "mp4").contains("👤"));
        let mut unknown = info.clone();
        unknown.author = "Không rõ".to_string();
        assert!(!autodown_caption(&unknown, 100, "mp4").contains("👤"));
    }

    // --- state: rate / dedup / circuit / slot ---

    #[test]
    fn rate_bucket_5_token_roi_reset_khi_het_cua_so() {
        let mut st = AutodownEventState::default();
        for _ in 0..5 {
            assert!(st.consume_rate("t1"));
        }
        assert!(!st.consume_rate("t1"));
        // Nhóm khác có bucket riêng.
        assert!(st.consume_rate("t2"));
        // Hết cửa sổ → reset (giả lập bằng cách sửa bucket).
        let b = st.rate_buckets.get_mut("t1").unwrap();
        b.reset_at_ms = now_ms().saturating_sub(1);
        assert!(st.consume_rate("t1"));
    }

    #[test]
    fn dedup_trong_ttl_thi_bo_qua_het_ttl_thi_lam_lai() {
        let mut st = AutodownEventState::default();
        assert!(!st.check_and_mark_dedup("t1", "tiktok:https://x/1"));
        assert!(st.check_and_mark_dedup("t1", "tiktok:https://x/1"));
        // Nhóm khác không bị dedup chung.
        assert!(!st.check_and_mark_dedup("t2", "tiktok:https://x/1"));
        // Hết TTL → làm lại được.
        let k = "t1::tiktok:https://x/1".to_string();
        *st.dedup.get_mut(&k).unwrap() = now_ms().saturating_sub(1);
        assert!(!st.check_and_mark_dedup("t1", "tiktok:https://x/1"));
    }

    #[test]
    fn circuit_mo_sau_3_fail_va_dong_khi_thanh_cong() {
        let mut st = AutodownEventState::default();
        assert!(!st.circuit_open("meta"));
        st.record_circuit_fail("meta");
        st.record_circuit_fail("meta");
        assert!(!st.circuit_open("meta"));
        st.record_circuit_fail("meta");
        assert!(st.circuit_open("meta"));
        st.record_circuit_success("meta");
        assert!(!st.circuit_open("meta"));
        // Mở rồi hết cooldown → đóng (giả lập hết hạn).
        st.record_circuit_fail("tiktok");
        st.record_circuit_fail("tiktok");
        st.record_circuit_fail("tiktok");
        assert!(st.circuit_open("tiktok"));
        st.circuit.get_mut("tiktok").unwrap().open_until_ms = now_ms().saturating_sub(1);
        assert!(!st.circuit_open("tiktok"));
    }

    #[test]
    fn slot_gioi_han_3_dong_thoi() {
        let mut st = AutodownEventState::default();
        assert!(st.acquire_slot());
        assert!(st.acquire_slot());
        assert!(st.acquire_slot());
        assert!(!st.acquire_slot());
        st.release_slot();
        assert!(st.acquire_slot());
        // Release không âm.
        let mut st2 = AutodownEventState::default();
        st2.release_slot();
        assert_eq!(st2.active_downloads, 0);
    }

    #[test]
    fn info_cache_thanh_cong_va_loi_co_ttl_rieng() {
        let mut st = AutodownEventState::default();
        let info = MediaInfo {
            platform: Platform::Youtube,
            source: "og-meta".to_string(),
            cookies: String::new(),
            title: "Y".to_string(),
            author: "youtube".to_string(),
            duration: 0,
            thumbnail: String::new(),
            video_url: "https://cdn/v.mp4".to_string(),
            audio_url: String::new(),
            page_url: "https://youtu.be/a".to_string(),
        };
        st.info_cache_put_success("k1", info.clone());
        let got = st.info_cache_get("k1").unwrap();
        assert!(got.ok);
        assert_eq!(got.info.unwrap().title, "Y");
        st.info_cache_put_failure("k2");
        let got2 = st.info_cache_get("k2").unwrap();
        assert!(!got2.ok);
        assert!(got2.info.is_none());
        // Hết hạn → trượt và bị xóa.
        st.info_cache.get_mut("k1").unwrap().expire_ms = now_ms().saturating_sub(1);
        assert!(st.info_cache_get("k1").is_none());
        assert!(!st.info_cache.contains_key("k1"));
    }

    #[test]
    fn stats_snapshot_dung_shape_status_text() {
        let mut st = AutodownEventState::default();
        st.acquire_slot();
        st.record_circuit_fail("meta");
        st.record_circuit_fail("meta");
        st.record_circuit_fail("meta");
        let stats = st.stats();
        assert_eq!(stats.active_downloads, 1);
        assert_eq!(stats.circuits_open.get("meta"), Some(&true));
        assert_eq!(stats.circuits_open.get("tiktok"), Some(&false));
        // Text status đọc được từ stats (khớp nhánh status autodown.js).
        let text = crate::autocmds::autodown_status_text(false, &AutodownConfig::default(), &stats);
        assert!(text.contains("Nhóm: TẮT"));
        assert!(text.contains("meta:OPEN"));
        assert!(text.contains("Active downloads: 1"));
    }

    // --- pipeline: các đường early-return (offline, không gọi mạng) ---

    #[tokio::test]
    async fn handle_event_nhom_tat_khong_lam_gi() {
        let http = test_client();
        let (cache, root) = test_cache("off");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        let out = autodown_handle_event(
            &mut st,
            &ctx,
            "xem https://www.tiktok.com/@u/video/1",
            "t1",
            true,
            false,
        )
        .await;
        assert!(out.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_khong_phai_nhom_khong_lam_gi() {
        let http = test_client();
        let (cache, root) = test_cache("dm");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        let out = autodown_handle_event(
            &mut st,
            &ctx,
            "xem https://www.tiktok.com/@u/video/1",
            "t1",
            false,
            true,
        )
        .await;
        assert!(out.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_khong_co_link_ho_tro_khong_cham_state() {
        let http = test_client();
        let (cache, root) = test_cache("nolink");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        let out = autodown_handle_event(&mut st, &ctx, "chào mọi người", "t1", true, true).await;
        assert!(out.is_empty());
        assert!(st.rate_buckets.is_empty());
        assert!(st.dedup.is_empty());
        let out2 = autodown_handle_event(
            &mut st,
            &ctx,
            "xem https://drive.google.com/file/d/1",
            "t1",
            true,
            true,
        )
        .await;
        assert!(out2.is_empty());
        assert!(st.rate_buckets.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_het_rate_thi_dung_khong_goi_mang() {
        let http = test_client();
        let (cache, root) = test_cache("rate");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        for _ in 0..5 {
            assert!(st.consume_rate("t1"));
        }
        let out = autodown_handle_event(
            &mut st,
            &ctx,
            "xem https://www.tiktok.com/@u/video/1",
            "t1",
            true,
            true,
        )
        .await;
        assert!(out.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_link_dedup_hoac_circuit_mo_thi_bo_qua() {
        let http = test_client();
        let (cache, root) = test_cache("dedup");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        // Đánh dấu dedup trước → pipeline bỏ qua, không gọi mạng.
        assert!(!st.check_and_mark_dedup("t1", "tiktok:https://www.tiktok.com/@u/video/1"));
        let out = autodown_handle_event(
            &mut st,
            &ctx,
            "xem https://www.tiktok.com/@u/video/1",
            "t1",
            true,
            true,
        )
        .await;
        assert!(out.is_empty());
        // Circuit mở → bỏ qua luôn.
        let mut st2 = AutodownEventState::default();
        for _ in 0..3 {
            st2.record_circuit_fail("tiktok");
        }
        let out2 = autodown_handle_event(
            &mut st2,
            &ctx,
            "xem https://www.tiktok.com/@u/video/1",
            "t1",
            true,
            true,
        )
        .await;
        assert!(out2.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_cache_info_trung_thi_gui_ngay_khong_can_mang() {
        let http = test_client();
        let (cache, root) = test_cache("hit");
        // Ghi bytes media vào MediaCache trước (như /tiktok đã tải).
        let media_url = "https://cdn/v.mp4";
        cache.store(media_url, b"VIDEO BYTES", "video/mp4");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        let info = MediaInfo {
            platform: Platform::TikTok,
            source: "tiktok.com".to_string(),
            cookies: String::new(),
            title: "Clip hay".to_string(),
            author: "An".to_string(),
            duration: 10,
            thumbnail: "https://cdn/t.jpg".to_string(),
            video_url: media_url.to_string(),
            audio_url: String::new(),
            page_url: "https://www.tiktok.com/@u/video/1".to_string(),
        };
        let key = format!("tiktok:{}", url_key("https://www.tiktok.com/@u/video/1"));
        st.info_cache_put_success(&key, info);
        let out = autodown_handle_event(
            &mut st,
            &ctx,
            "xem https://www.tiktok.com/@u/video/1",
            "t1",
            true,
            true,
        )
        .await;
        assert_eq!(out.len(), 1);
        match &out[0] {
            AutodownStep::SendMedia {
                text,
                file,
                temp_dir,
                thumbnail,
            } => {
                assert!(text.contains("⬇️ AutoDown [tiktok]"));
                assert!(text.contains("Clip hay"));
                assert!(text.contains("👤 An"));
                assert_eq!(thumbnail, "https://cdn/t.jpg");
                assert_eq!(std::fs::read(file).unwrap(), b"VIDEO BYTES");
                assert_eq!(st.active_downloads, 0, "slot đã trả sau vòng lặp");
                cleanup_temp_dir(temp_dir);
                assert!(!temp_dir.exists());
            }
            other => panic!("mong đợi SendMedia, nhận {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_concurrent_khong_giu_lock_khi_tai() {
        // Đường concurrent (listen gọi): 2 nhóm tải song song qua
        // cache-hit, cả 2 đều ra SendMedia và slot trả về 0 — lock state
        // không bị giữ xuyên suốt lúc tải (trước đây 1 lượt tải chặn
        // mọi nhóm khác).
        let http = test_client();
        let (cache, root) = test_cache("conc");
        let media_url = "https://cdn/v.mp4";
        cache.store(media_url, b"VIDEO BYTES", "video/mp4");
        let ctx = test_ctx(&http, &cache);
        let st = tokio::sync::Mutex::new(AutodownEventState::default());
        for url in [
            "https://www.tiktok.com/@u/video/1",
            "https://www.tiktok.com/@u/video/2",
        ] {
            let key = format!("tiktok:{}", url_key(url));
            st.lock().await.info_cache_put_success(
                &key,
                MediaInfo {
                    platform: Platform::TikTok,
                    source: "tiktok.com".to_string(),
                    cookies: String::new(),
                    title: "Clip hay".to_string(),
                    author: "An".to_string(),
                    duration: 10,
                    thumbnail: String::new(),
                    video_url: media_url.to_string(),
                    audio_url: String::new(),
                    page_url: url.to_string(),
                },
            );
        }
        let (out1, out2) = tokio::join!(
            autodown_handle_event_concurrent(
                &st,
                &ctx,
                "xem https://www.tiktok.com/@u/video/1",
                "t1",
                true,
                true,
            ),
            autodown_handle_event_concurrent(
                &st,
                &ctx,
                "xem https://www.tiktok.com/@u/video/2",
                "t2",
                true,
                true,
            ),
        );
        assert_eq!(out1.len(), 1);
        assert_eq!(out2.len(), 1);
        assert!(matches!(&out1[0], AutodownStep::SendMedia { .. }));
        assert!(matches!(&out2[0], AutodownStep::SendMedia { .. }));
        assert_eq!(
            st.lock().await.active_downloads,
            0,
            "slot đã trả sau cả 2 lượt"
        );
        for step in out1.into_iter().chain(out2) {
            if let AutodownStep::SendMedia { temp_dir, .. } = step {
                cleanup_temp_dir(&temp_dir);
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn handle_event_cache_loi_thi_bo_qua_khong_thu_lai() {
        let http = test_client();
        let (cache, root) = test_cache("failcache");
        let ctx = test_ctx(&http, &cache);
        let mut st = AutodownEventState::default();
        let key = format!("youtube:{}", url_key("https://youtu.be/abc"));
        st.info_cache_put_failure(&key);
        let out = autodown_handle_event(&mut st, &ctx, "xem https://youtu.be/abc", "t1", true, true).await;
        assert!(out.is_empty(), "cache lỗi → bỏ qua, không thử lại trong 60s");
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- yt-dlp: chọn format / parse JSON (dữ liệu mẫu cố định, offline) ---

    fn ytdlp_sample_formats() -> Vec<Value> {
        vec![
            serde_json::json!({"format_id": "18", "url": "https://cdn.example/360.mp4", "vcodec": "avc1", "acodec": "mp4a", "height": 360, "filesize": 1000}),
            serde_json::json!({"format_id": "22", "url": "https://cdn.example/720.mp4", "vcodec": "avc1", "acodec": "mp4a", "height": 720, "filesize": 5000}),
            serde_json::json!({"format_id": "137", "url": "https://cdn.example/1080v.mp4", "vcodec": "avc1", "acodec": "none", "height": 1080, "filesize": 9000}),
            serde_json::json!({"format_id": "140", "url": "https://cdn.example/audio.m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 800}),
        ]
    }

    #[test]
    fn ytdlp_pick_format_uu_tien_format_gop() {
        // Có format gộp 720p → lấy nó, không lấy video-only 1080p.
        let (video, audio) = pick_ytdlp_media(&ytdlp_sample_formats());
        assert_eq!(video, "https://cdn.example/720.mp4");
        assert!(audio.is_empty());
    }

    #[test]
    fn ytdlp_pick_format_tach_video_audio_khi_khong_co_gop() {
        let formats = vec![
            serde_json::json!({"format_id": "136", "url": "https://cdn.example/720v.mp4", "vcodec": "avc1", "acodec": "none", "height": 720, "filesize": 4000}),
            serde_json::json!({"format_id": "137", "url": "https://cdn.example/1080v.mp4", "vcodec": "avc1", "acodec": "none", "height": 1080, "filesize": 9000}),
            serde_json::json!({"format_id": "139", "url": "https://cdn.example/audio-low.m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 300}),
            serde_json::json!({"format_id": "140", "url": "https://cdn.example/audio.m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 800}),
        ];
        let (video, audio) = pick_ytdlp_media(&formats);
        // Cap 720p: lấy video 720p thay vì 1080p như trước.
        assert_eq!(video, "https://cdn.example/720v.mp4");
        assert_eq!(audio, "https://cdn.example/audio.m4a");
    }

    #[test]
    fn ytdlp_pick_format_cap_720_khi_tat_ca_deu_cao_hon() {
        // Không có format nào ≤720p → lấy format thấp nhất có thể
        // (1080p thay vì 2160p) cho đỡ nặng.
        let formats = vec![
            serde_json::json!({"format_id": "137", "url": "https://cdn.example/1080.mp4", "vcodec": "avc1", "acodec": "mp4a", "height": 1080, "filesize": 9000}),
            serde_json::json!({"format_id": "138", "url": "https://cdn.example/2160.mp4", "vcodec": "avc1", "acodec": "mp4a", "height": 2160, "filesize": 20000}),
        ];
        let (video, audio) = pick_ytdlp_media(&formats);
        assert_eq!(video, "https://cdn.example/1080.mp4");
        assert!(audio.is_empty());
    }

    #[test]
    fn ytdlp_pick_format_bo_format_khong_url_va_rong() {
        assert_eq!(pick_ytdlp_media(&[]), (String::new(), String::new()));
        let formats = vec![
            serde_json::json!({"format_id": "999", "vcodec": "avc1", "acodec": "mp4a", "height": 720}),
        ];
        assert_eq!(pick_ytdlp_media(&formats), (String::new(), String::new()));
    }

    #[test]
    fn ytdlp_parse_json_du_field() {
        let v: Value = serde_json::json!({
            "title": "Clip hay",
            "uploader": "Kênh A",
            "duration": 125.6,
            "thumbnail": "https://cdn.example/thumb.jpg",
            "webpage_url": "https://www.youtube.com/watch?v=abc",
            "formats": ytdlp_sample_formats(),
        });
        let info = parse_ytdlp_json(&v, Platform::Youtube, "https://youtu.be/abc").unwrap();
        assert_eq!(info.source, "yt-dlp");
        assert_eq!(info.title, "Clip hay");
        assert_eq!(info.author, "Kênh A");
        assert_eq!(info.duration, 125);
        assert_eq!(info.thumbnail, "https://cdn.example/thumb.jpg");
        assert_eq!(info.video_url, "https://cdn.example/720.mp4");
        assert_eq!(info.page_url, "https://www.youtube.com/watch?v=abc");
    }

    #[test]
    fn ytdlp_parse_json_khong_co_media() {
        // Không formats, không url gốc → None.
        let v: Value = serde_json::json!({"title": "Clip", "formats": []});
        assert!(parse_ytdlp_json(&v, Platform::Youtube, "https://youtu.be/abc").is_none());
        // Chỉ có url gốc (extractor đơn giản) → dùng làm video_url.
        let v2: Value = serde_json::json!({"title": "Clip", "url": "https://cdn.example/direct.mp4"});
        let info = parse_ytdlp_json(&v2, Platform::Twitter, "https://x.com/u/status/1").unwrap();
        assert_eq!(info.video_url, "https://cdn.example/direct.mp4");
    }

    #[tokio::test]
    async fn extract_by_platform_ytdlp_thieu_binary_bao_loi_ro() {
        // Binary không tồn tại → lỗi rõ "chưa cài yt-dlp", không gọi mạng.
        let http = test_client();
        let (cache, root) = test_cache("ytdlp-missing");
        let ctx = AutodownEventCtx {
            http: &http,
            media_cache: &cache,
            allowed_hosts: &[],
            facebook_cookies: "",
            yt_dlp_path: "/khong/co/yt-dlp",
            prefix: "/",
        };
        let err = extract_by_platform(&ctx, Platform::Youtube, "https://youtu.be/abc")
            .await
            .unwrap_err();
        assert!(
            err.contains("yt-dlp"),
            "lỗi phải nhắc yt-dlp, nhận được: {err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- tải: fallback yt-dlp khi CDN trả 403 (lỗi user gặp live) ---

    /// Server HTTP nội bộ trả cùng 1 status + body cho mọi request
    /// (tải trực tiếp thử lại 1 lần nên cần phục vụ ≥2 kết nối).
    fn serve_status(status: u16, body: Vec<u8>) -> std::net::SocketAddr {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let reason = match status {
            200 => "OK",
            403 => "Forbidden",
            _ => "Error",
        };
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        addr
    }

    /// yt-dlp GIẢ (script bash): ghi bytes cố định ra file `-o`
    /// (đổi `%(ext)s` → mp4) + chạm marker `called` để chứng minh nó
    /// đã chạy. `fail=true` thì chạm marker rồi exit 1.
    fn fake_ytdlp(dir: &std::path::Path, fail: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("yt-dlp");
        let body = if fail {
            "#!/bin/bash\ntouch \"$(dirname \"$0\")/called\"\necho \"fake yt-dlp boom\" >&2\nexit 1\n"
        } else {
            "#!/bin/bash\nout=\"\"; prev=\"\"\nfor a in \"$@\"; do if [ \"$prev\" = \"-o\" ]; then out=\"$a\"; fi; prev=\"$a\"; done\ntouch \"$(dirname \"$0\")/called\"\nout=\"${out//%(ext)s/mp4}\"\nprintf 'FAKEYTDLPBYTES' > \"$out\"\n"
        };
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    fn test_media_info(video_url: String) -> MediaInfo {
        MediaInfo {
            platform: Platform::TikTok,
            source: "yt-dlp".to_string(),
            cookies: String::new(),
            title: "Clip hay".to_string(),
            author: "An".to_string(),
            duration: 42,
            thumbnail: String::new(),
            video_url,
            audio_url: String::new(),
            page_url: "https://www.tiktok.com/@u/video/1".to_string(),
        }
    }

    #[tokio::test]
    async fn tai_truc_tiep_403_thi_fallback_ytdlp() {
        // Tái hiện đúng lỗi user gặp: CDN trả 403 cho GET trực tiếp →
        // phải tải bằng yt-dlp và trả SendMedia, không báo lỗi 403.
        let addr = serve_status(403, Vec::new());
        let info = test_media_info(format!("http://{addr}/v.mp4"));
        let http = test_client();
        let (cache, root) = test_cache("dl403-fallback");
        let fake_dir = std::env::temp_dir().join(format!(
            "autodown_fake_ytdlp_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&fake_dir);
        std::fs::create_dir_all(&fake_dir).unwrap();
        let fake = fake_ytdlp(&fake_dir, false);
        let ctx = AutodownEventCtx {
            http: &http,
            media_cache: &cache,
            allowed_hosts: &[],
            facebook_cookies: "",
            yt_dlp_path: fake.to_str().unwrap(),
            prefix: "/",
        };
        let step = download_and_send(200, &ctx, &info)
            .await
            .expect("403 phải fallback yt-dlp, không được lỗi");
        match step {
            AutodownStep::SendMedia {
                text,
                file,
                temp_dir,
                ..
            } => {
                assert!(text.contains("AutoDown [tiktok]"), "caption: {text}");
                assert_eq!(std::fs::read(&file).unwrap(), b"FAKEYTDLPBYTES");
                assert_eq!(file.extension().and_then(|e| e.to_str()), Some("mp4"));
                let _ = std::fs::remove_dir_all(&temp_dir);
            }
            other => panic!("phải ra SendMedia, nhận được: {other:?}"),
        }
        assert!(
            fake_dir.join("called").exists(),
            "yt-dlp giả phải được gọi khi tải trực tiếp 403"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&fake_dir);
    }

    #[tokio::test]
    async fn tai_truc_tiep_403_va_thieu_ytdlp_thi_bao_loi_ro() {
        // 403 + máy không có yt-dlp → lỗi rõ "chưa cài yt-dlp".
        let addr = serve_status(403, Vec::new());
        let info = test_media_info(format!("http://{addr}/v.mp4"));
        let http = test_client();
        let (cache, root) = test_cache("dl403-noytdlp");
        let ctx = AutodownEventCtx {
            http: &http,
            media_cache: &cache,
            allowed_hosts: &[],
            facebook_cookies: "",
            yt_dlp_path: "/khong/co/yt-dlp",
            prefix: "/",
        };
        let err = download_and_send(200, &ctx, &info).await.unwrap_err();
        assert!(
            err.contains("chưa cài yt-dlp"),
            "lỗi phải nhắc cài yt-dlp, nhận được: {err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn tai_truc_tiep_ok_thi_khong_goi_ytdlp() {
        // Tải trực tiếp thành công → không chạm yt-dlp (giữ đường nhanh).
        let addr = serve_status(200, b"DIRECTBYTES".to_vec());
        let info = test_media_info(format!("http://{addr}/v.mp4"));
        let http = test_client();
        let (cache, root) = test_cache("dl200-noytdlp");
        let fake_dir = std::env::temp_dir().join(format!(
            "autodown_fake_ytdlp_ok_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&fake_dir);
        std::fs::create_dir_all(&fake_dir).unwrap();
        let fake = fake_ytdlp(&fake_dir, true);
        let ctx = AutodownEventCtx {
            http: &http,
            media_cache: &cache,
            allowed_hosts: &[],
            facebook_cookies: "",
            yt_dlp_path: fake.to_str().unwrap(),
            prefix: "/",
        };
        let step = download_and_send(200, &ctx, &info)
            .await
            .expect("tải trực tiếp 200 phải thành công");
        match step {
            AutodownStep::SendMedia { file, temp_dir, .. } => {
                assert_eq!(std::fs::read(&file).unwrap(), b"DIRECTBYTES");
                let _ = std::fs::remove_dir_all(&temp_dir);
            }
            other => panic!("phải ra SendMedia, nhận được: {other:?}"),
        }
        assert!(
            !fake_dir.join("called").exists(),
            "tải trực tiếp OK thì không được gọi yt-dlp"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&fake_dir);
    }

    #[tokio::test]
    async fn tai_truc_tiep_vuot_cap_thi_khong_fallback_ytdlp() {
        // Vượt cap dung lượng → lỗi "quá lớn", không fallback yt-dlp
        // (yt-dlp cũng sẽ tải đúng file to đó).
        let addr = serve_status(200, vec![b'x'; 2 * 1024 * 1024]);
        let info = test_media_info(format!("http://{addr}/v.mp4"));
        let http = test_client();
        let (cache, root) = test_cache("dl200-toolarge");
        let fake_dir = std::env::temp_dir().join(format!(
            "autodown_fake_ytdlp_big_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&fake_dir);
        std::fs::create_dir_all(&fake_dir).unwrap();
        let fake = fake_ytdlp(&fake_dir, false);
        let ctx = AutodownEventCtx {
            http: &http,
            media_cache: &cache,
            allowed_hosts: &[],
            facebook_cookies: "",
            yt_dlp_path: fake.to_str().unwrap(),
            prefix: "/",
        };
        let err = download_and_send(1, &ctx, &info).await.unwrap_err();
        assert!(err.contains("quá lớn"), "lỗi phải báo quá lớn: {err}");
        assert!(
            !fake_dir.join("called").exists(),
            "vượt cap thì không được gọi yt-dlp"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&fake_dir);
    }

    // --- extra_urls_text: URL trong event thô ---

    #[test]
    fn extra_urls_text_lay_href_trong_content_object() {
        let raw: Value = serde_json::json!({
            "data": {
                "content": {"title": "xem này", "href": "https://youtu.be/abc"},
                "msg": "gửi bạn https://www.tiktok.com/@u/video/1 nhé",
                "quote": {"content": "https://youtu.be/abc"}
            }
        });
        let got = extra_urls_text(&raw);
        assert!(got.contains("https://youtu.be/abc"), "got={got}");
        assert!(got.contains("https://www.tiktok.com/@u/video/1"), "got={got}");
        // Trùng (href + quote) → chỉ 1 lần.
        assert_eq!(got.matches("https://youtu.be/abc").count(), 1);
    }

    #[test]
    fn extra_urls_text_rong_khi_khong_co_link() {
        let raw: Value = serde_json::json!({"data": {"content": "hello", "uidFrom": "123"}});
        assert!(extra_urls_text(&raw).is_empty());
    }
}
