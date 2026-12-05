//! Lệnh /tiktok — port in-process từ plugins/commands/tiktok.js +
//! core/tiktok.js (`getVideoInfo`).
//!
//! | Lệnh   | Alias   | Role | Cooldown | Nguồn JS                              |
//! |--------|---------|------|----------|---------------------------------------|
//! | tiktok | tt, tik | 0    | 10s      | plugins/commands/tiktok.js, core/tiktok.js |
//!
//! Luồng mới (API RIÊNG — bỏ TikWM, 2026-12-05): gọi THẲNG nền tảng
//! TikTok bằng reqwest, không qua API trung gian:
//!   1. GET trang video (`https://www.tiktok.com/@user/video/<id>`)
//!      với User-Agent trình duyệt → HTML chứa script
//!      `__UNIVERSAL_DATA_FOR_REHYDRATION__` với đầy đủ
//!      `itemStruct` (video.playAddr, music.playUrl, tác giả, mô tả,
//!      thời lượng, cover). Không cần signature/cookie để lấy trang.
//!   2. Tải video/nhạc trực tiếp từ URL CDN trong `itemStruct` — URL
//!      video cần cookie trang vừa trả (`tt_chain_token`, `ttwid`,
//!      ...) + `Referer: https://www.tiktok.com/`, không có thì CDN
//!      trả 403 "Access Denied" (đã kiểm chứng 2026-12-05 trên VM:
//!      trang 200 + `playAddr` có đủ, video không cookie → 403, có
//!      cookie → 200 MP4 thật; nhạc tải được cả khi không cookie).
//!   3. Chỉ khi gọi thẳng lỗi (trang challenge / không có dữ liệu /
//!      tải lỗi) mới fallback sang yt-dlp — binary ĐÃ là dependency
//!      sẵn của bot (`config.autodown.yt_dlp_path`, máy chạy bot cần
//!      `brew install yt-dlp`), không thêm binary/service mới nào.
//!      Fallback tải bằng chính yt-dlp (nó tự xử lý cookie/header
//!      của CDN TikTok).
//! Câu trả lời giữ y hệt bản JS (kể cả câu lỗi).
//!
//! Khác biệt có chủ ý so với bản JS:
//!   - Cache media: JS cache bytes theo content-hash trên S3/local
//!     (core/mediaCache.js); bản Rust dùng `media::cache` — cache
//!     trên đĩa theo SHA-256 của URL, TTL 24h, tối đa 500MB. Video lấy
//!     từ cache thì caption là "(cache)" như JS, còn "(mới)" khi tải mới.
//!   - HTTP download chạy async trong handler; listener áp dụng queue
//!     theo nhóm và giới hạn toàn cục 64 handler để không tạo vô hạn tác vụ.
//!     Không có lane media riêng nên lệnh tải nặng vẫn chiếm một slot
//!     handler tới khi hoàn tất hoặc timeout.
//!   - JS `String.slice(0, 60)` / `.slice(0, 180)` cắt theo đơn vị UTF-16;
//!     bản Rust cắt theo ký tự (char) — an toàn hơn với emoji, nội dung
//!     gần như giống hệt.
//!   - `music` chỉ đọc `data.music` như JS; binary tiktok cũ còn thử
//!     `music_url` / `music_info.play` — không dùng để khớp JS.
//!   - JS không giới hạn dung lượng tải về cho lệnh này (chỉ timeout) nên
//!     bản Rust cũng không đặt giới hạn dung lượng.
//!   - TikWM (`https://www.tikwm.com/api`, API trung gian) đã XÓA hẳn:
//!     không còn endpoint nào trong code/config, `services.tiktok_api_url`
//!     cũng xóa theo. Endpoint `api16-.../aweme/v1/feed/` của TikTok
//!     thử cùng ngày trả 429 rate-limit nên không dùng — trang web đủ.
//!
//! Router nối dây trực tiếp qua `commands::tiktok::run_tiktok`.
//! Kết quả `Media` được map sang `Reply::Attachments`; listener gửi
//! lần lượt video và nhạc gốc vì API Zalo-RS nhận một file mỗi lần gửi.
//! Các file được hẹn dọn sau khoảng upload an toàn; lỗi giữa chừng thì
//! hàm tải tự dọn thư mục tạm.

use media::cache::{default_cache, MediaCache};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Metadata lệnh (để router/worker khác dựng registry, không cần đọc lại JS)
// ---------------------------------------------------------------------------

pub const TIKTOK_NAME: &str = "tiktok";
pub const TIKTOK_ALIASES: &[&str] = &["tik"]; // "tt" đã nhường cho game Tu Tiên (/tt, GĐ1).
pub const TIKTOK_ROLE: u8 = 0;
pub const TIKTOK_COOLDOWN_SECS: u64 = 10;

const TIKTOK_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36";
/// Timeout lấy trang video TikTok (trang ~400KB, không cần signature).
const INFO_TIMEOUT: Duration = Duration::from_secs(45);
/// Timeout tải video (JS: queuedGetBuffer timeout 180000).
const VIDEO_TIMEOUT: Duration = Duration::from_secs(180);
/// Timeout tải nhạc (JS: queuedGetBuffer timeout 120000).
const MUSIC_TIMEOUT: Duration = Duration::from_secs(120);
/// Số lần thử lại khi tải media lỗi (JS: retries 1 → tổng 2 lần gọi).
const DOWNLOAD_RETRIES: usize = 1;
/// Timeout chạy yt-dlp 1 lần (như autodown `YT_DLP_TIMEOUT`).
const YT_DLP_TIMEOUT: Duration = Duration::from_secs(90);

/// Thông báo khi máy chạy bot chưa cài yt-dlp — trả về nhóm để user
/// biết phải làm gì (cùng câu chữ với autodown).
pub const YT_DLP_MISSING_MSG: &str =
    "chưa cài yt-dlp trên máy chạy bot — cài bằng `brew install yt-dlp` rồi restart bot";

/// Script JSON trong HTML trang video TikTok chứa `itemStruct`.
const REHYDRATION_OPEN: &str =
    "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">";
const REHYDRATION_CLOSE: &str = "</script>";

/// Đuôi nhạc cho phép (JS `audioExtensionFromUrl`); còn lại → "mp3".
const AUDIO_EXTS: &[&str] = &["mp3", "m4a", "aac", "wav", "ogg", "opus"];

// ---------------------------------------------------------------------------
// Kiểu dữ liệu
// ---------------------------------------------------------------------------

/// Metadata video TikTok — đúng shape `normalizeVideoData` trả về.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TikTokInfo {
    pub title: String,
    pub author: String,
    pub duration: i64,
    pub video_url: String,
    pub music_url: String,
    pub thumbnail: String,
}

/// Kết quả lệnh /tiktok — theo mẫu `NoiOutcome` (music.rs) /
/// `MediaOutcome` (media.rs) vì `CmdReply` chỉ mang được 1 file, còn
/// lệnh này gửi video + nhạc chung 1 tin như JS.
#[derive(Debug)]
pub enum TiktokOutcome {
    /// Trả text y hệt JS (hướng dẫn / lỗi / không tìm thấy media).
    Text(String),
    /// Caption + các file đính kèm (video.mp4 trước, audio sau — đúng
    /// thứ tự `attachments` của JS) + thư mục tạm chứa chúng.
    /// Router gửi xong thì xóa `temp_dir` (xem `cleanup_temp_dir`).
    Media {
        text: String,
        files: Vec<PathBuf>,
        temp_dir: PathBuf,
    },
}

// ---------------------------------------------------------------------------
// Helper thuần (test được offline)
// ---------------------------------------------------------------------------

/// Port JS `isHttpUrl`: chuỗi bắt đầu bằng http:// hoặc https://
/// (không phân biệt hoa thường).
pub fn is_http_url(value: &str) -> bool {
    let l = value.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// Port JS `isTikTokUrl` (core/tiktok.js):
/// `/(?:^|\.)(?:tiktok|douyin)\.com\/|vm\.tiktok\.com|vt\.tiktok\.com/`.
/// Lệnh /tiktok không dùng hàm này (chỉ kiểm tra http(s) như JS) — để
/// sẵn cho router/autodown kiểm tra link trước khi gọi lệnh.
pub fn is_tiktok_url(url: &str) -> bool {
    let l = url.trim().to_ascii_lowercase();
    let after_scheme = l.split("://").nth(1).unwrap_or(&l);
    let host = after_scheme.split('/').next().unwrap_or("");
    let host_is = host == "tiktok.com"
        || host == "douyin.com"
        || host.ends_with(".tiktok.com")
        || host.ends_with(".douyin.com");
    // Regex yêu cầu có "/" ngay sau .com (tiktok.com/...).
    if host_is && after_scheme.contains('/') {
        return true;
    }
    l.contains("vm.tiktok.com") || l.contains("vt.tiktok.com")
}

/// Cắt chuỗi còn tối đa `n` ký tự (JS `.slice(0, n)` cắt theo UTF-16;
/// cắt theo char an toàn hơn với emoji, xem ghi chú đầu file).
fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn as_trimmed_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

fn as_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Ghép các header `Set-Cookie` của 1 response thành 1 chuỗi `Cookie`
/// (`name=value; name2=value2`) để gửi kèm khi tải media từ CDN
/// TikTok. Chỉ lấy phần trước dấu `;` đầu tiên của mỗi cookie.
pub fn cookie_header_from_set_cookie(values: &[&str]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for v in values {
        if let Some(pair) = v.split(';').next() {
            let pair = pair.trim();
            if !pair.is_empty() {
                parts.push(pair.to_string());
            }
        }
    }
    parts.join("; ")
}

/// Lấy chuỗi `Cookie` từ các header `Set-Cookie` của response trang
/// TikTok (reqwest không bật `cookie_store` nên gom tay).
fn cookies_from_response(resp: &reqwest::Response) -> String {
    let values: Vec<&str> = resp
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    cookie_header_from_set_cookie(&values)
}

/// Chuẩn hóa `itemStruct` trong `__UNIVERSAL_DATA_FOR_REHYDRATION__`
/// thành `TikTokInfo`: `desc` → title, `author.nickname`,
/// `video.duration` (giây), video = `downloadAddr` (không watermark)
/// rồi `playAddr` (có watermark), nhạc = `music.playUrl`,
/// thumbnail = `cover` rồi `originCover`.
/// Thiếu cả video lẫn nhạc thì lỗi (như `normalizeVideoData` cũ).
pub fn normalize_rehydration_item(item: &Value) -> Result<TikTokInfo, String> {
    let video = item.get("video");
    let video_url = [video.and_then(|v| v.get("downloadAddr")), video.and_then(|v| v.get("playAddr"))]
        .into_iter()
        .map(as_trimmed_str)
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let music_url = as_trimmed_str(item.get("music").and_then(|m| m.get("playUrl")));
    if video_url.is_empty() && music_url.is_empty() {
        return Err("TikTok không trả về link video hoặc âm thanh khả dụng.".to_string());
    }
    let title = as_trimmed_str(item.get("desc"));
    let author = item
        .get("author")
        .and_then(|a| a.get("nickname"))
        .map(|n| as_trimmed_str(Some(n)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Không rõ".to_string());
    let duration = as_f64(video.and_then(|v| v.get("duration"))) as i64;
    let thumbnail = [video.and_then(|v| v.get("cover")), video.and_then(|v| v.get("originCover"))]
        .into_iter()
        .map(as_trimmed_str)
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    Ok(TikTokInfo {
        title: if title.is_empty() {
            "TikTok video".to_string()
        } else {
            title
        },
        author,
        duration,
        video_url,
        music_url,
        thumbnail,
    })
}

/// Trích `itemStruct` từ HTML trang video TikTok: tìm script
/// `__UNIVERSAL_DATA_FOR_REHYDRATION__`, parse JSON, đi theo đường
/// `__DEFAULT_SCOPE__` → `webapp.video-detail` → `itemInfo` →
/// `itemStruct`. Trang challenge / thiếu script → lỗi để caller
/// fallback sang yt-dlp.
pub fn parse_rehydration_html(html: &str) -> Result<TikTokInfo, String> {
    let start = html.find(REHYDRATION_OPEN).ok_or_else(|| {
        "Trang TikTok không trả dữ liệu video (có thể bị chặn/challenge).".to_string()
    })?;
    let json_start = start + REHYDRATION_OPEN.len();
    let end = html[json_start..]
        .find(REHYDRATION_CLOSE)
        .ok_or_else(|| "Trang TikTok trả dữ liệu video không đầy đủ.".to_string())?;
    let data: Value = serde_json::from_str(&html[json_start..json_start + end])
        .map_err(|e| format!("Dữ liệu video TikTok lỗi: {e}"))?;
    let item = data
        .pointer("/__DEFAULT_SCOPE__/webapp.video-detail/itemInfo/itemStruct")
        .ok_or_else(|| "Trang TikTok không có thông tin video.".to_string())?;
    normalize_rehydration_item(item)
}

/// Port JS `audioExtensionFromUrl`: đuôi của URL nhạc, chỉ nhận đuôi
/// trong danh sách cho phép, còn lại → "mp3".
pub fn audio_extension_from_url(raw_url: &str) -> String {
    let no_query = raw_url.split(['?', '#']).next().unwrap_or(raw_url);
    let file = no_query.rsplit('/').next().unwrap_or("");
    let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if file.contains('.') && AUDIO_EXTS.contains(&ext.as_str()) {
        ext
    } else {
        "mp3".to_string()
    }
}

/// Caption kết quả — y hệt JS: video từ cache thì "(cache)", tải mới
/// thì "(mới)" (plugins/commands/tiktok.js:194).
pub fn format_result_text(
    info: &TikTokInfo,
    has_video: bool,
    has_music: bool,
    video_cached: bool,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("🎬 {}", truncate_chars(&info.title, 60)));
    lines.push(format!("👤 {}", info.author));
    if has_video {
        lines.push(format!(
            "🎥 Video ({})",
            if video_cached { "cache" } else { "mới" }
        ));
    }
    if has_music {
        lines.push("🎵 Nhạc gốc (đính kèm)".to_string());
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// File tạm (như media.rs: caller xóa sau khi gửi xong)
// ---------------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Thư mục tạm duy nhất cho 1 lần chạy lệnh (JS dùng tiền tố "jt_tk_",
/// bản Rust dùng "tk_").
fn make_temp_dir() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "tk_{}_{n}",
        std::process::id() + (nanos as u32 % 100000)
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Xóa thư mục tạm của 1 lần chạy lệnh (router gọi sau khi gửi xong;
/// `run_tiktok` tự gọi trên đường lỗi — như khối `finally` của JS).
pub fn cleanup_temp_dir(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------
// Gọi thẳng TikTok (đường chính) + fallback yt-dlp
// ---------------------------------------------------------------------------

/// GET trang video TikTok với User-Agent trình duyệt rồi trích
/// `itemStruct` từ `__UNIVERSAL_DATA_FOR_REHYDRATION__`. Trả kèm
/// chuỗi `Cookie` gom từ `Set-Cookie` của response — tải video CDN
/// phải gửi kèm cookie này (không có → 403). Link ngắn
/// (vm/vt.tiktok.com) tự redirect tới trang chính nhờ reqwest.
pub async fn fetch_video_info_direct(
    http: &reqwest::Client,
    url: &str,
) -> Result<(TikTokInfo, String), String> {
    let resp = http
        .get(url)
        .header("User-Agent", TIKTOK_UA)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .timeout(INFO_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("TikTok trả HTTP {status}"));
    }
    let cookies = cookies_from_response(&resp);
    let html = resp.text().await.map_err(|e| e.to_string())?;
    parse_rehydration_html(&html).map(|info| (info, cookies))
}

/// Tải 1 URL thành bytes, thử lại `retries` lần khi lỗi (tổng
/// `retries + 1` lần gọi — JS: retries 1). Trả lỗi của lần thử cuối.
/// `max_bytes` > 0 thì đọc theo chunk và lỗi sớm khi vượt cap (trước
/// đây `resp.bytes()` nạp toàn bộ body rồi mới biết quá lớn).
/// `cookie` rỗng → không gửi header `Cookie`; `referer` rỗng → không
/// gửi header `Referer` (video CDN TikTok cần cả 2).
async fn download_bytes(
    http: &reqwest::Client,
    url: &str,
    timeout: Duration,
    retries: usize,
    max_bytes: u64,
    cookie: &str,
    referer: &str,
) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    for _ in 0..=retries {
        let attempt = async {
            let mut req = http.get(url).timeout(timeout);
            if !cookie.is_empty() {
                req = req.header(reqwest::header::COOKIE, cookie);
            }
            if !referer.is_empty() {
                req = req.header(reqwest::header::REFERER, referer);
            }
            let mut resp = req.send().await.map_err(|e| e.to_string())?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("HTTP {status}"));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                if max_bytes > 0 && (bytes.len() as u64 + chunk.len() as u64) > max_bytes {
                    return Err(format!("nội dung quá lớn (>{}MB)", max_bytes / 1_048_576));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        };
        match attempt.await {
            Ok(bytes) => return Ok(bytes),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

// --- fallback yt-dlp (chỉ khi gọi thẳng lỗi) ---

/// Chạy `yt-dlp --dump-json --no-playlist <url>` 1 lần, trả JSON.
/// `--no-warnings` để stdout là JSON sạch (như autodown).
async fn run_ytdlp_dump_json(yt_dlp_path: &str, url: &str) -> Result<Value, String> {
    let fut = tokio::process::Command::new(yt_dlp_path)
        .args(["--dump-json", "--no-playlist", "--no-warnings", url])
        .output();
    let out = match tokio::time::timeout(YT_DLP_TIMEOUT, fut).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(YT_DLP_MISSING_MSG.to_string());
        }
        Ok(Err(e)) => return Err(e.to_string()),
        Err(_) => return Err("yt-dlp quá thời gian 90s".to_string()),
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let last = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        return Err(if last.is_empty() {
            format!("yt-dlp lỗi (exit {})", out.status)
        } else {
            truncate_chars(last, 200)
        });
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    serde_json::from_str(trimmed)
        .or_else(|_| {
            let first = trimmed.lines().next().unwrap_or("");
            serde_json::from_str(first)
        })
        .map_err(|e| format!("yt-dlp trả JSON lỗi: {e}"))
}

/// Chọn URL media trực tiếp từ `formats` của yt-dlp (cùng tiêu chí
/// với `pick_ytdlp_media` của autodown): format gộp (video+audio)
/// có độ phân giải cao nhất; không có thì video-only tốt nhất +
/// audio-only tốt nhất.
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
    let mut best_combined: Option<&Value> = None;
    let mut best_video: Option<&Value> = None;
    let mut best_audio: Option<&Value> = None;
    for f in formats {
        if url_of(f).is_empty() {
            continue;
        }
        let vc = codec(f, "vcodec");
        let ac = codec(f, "acodec");
        let key = (height(f), size(f));
        let better = |cur: &Option<&Value>| match cur {
            None => true,
            Some(c) => key > (height(c), size(c)),
        };
        if has_codec(&vc) && has_codec(&ac) {
            if better(&best_combined) {
                best_combined = Some(f);
            }
        } else if has_codec(&vc) {
            if better(&best_video) {
                best_video = Some(f);
            }
        } else if has_codec(&ac) {
            if better(&best_audio) {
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

/// Chuẩn hóa JSON `yt-dlp --dump-json` của 1 video TikTok thành
/// `TikTokInfo`: title, uploader → author, duration, `formats` →
/// video/nhạc; không có `formats` thì dùng URL trực tiếp `url`.
pub fn normalize_ytdlp_json(v: &Value) -> Result<TikTokInfo, String> {
    let title = as_trimmed_str(v.get("title"));
    let author = [v.get("uploader"), v.get("channel"), v.get("uploader_id")]
        .into_iter()
        .map(as_trimmed_str)
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "Không rõ".to_string());
    let duration = as_f64(v.get("duration")) as i64;
    let thumbnail = as_trimmed_str(v.get("thumbnail"));
    let (video_url, music_url) = match v.get("formats").and_then(|f| f.as_array()) {
        Some(formats) if !formats.is_empty() => pick_ytdlp_media(formats),
        _ => (as_trimmed_str(v.get("url")), String::new()),
    };
    if video_url.is_empty() && music_url.is_empty() {
        return Err("TikTok không trả về link video hoặc âm thanh khả dụng.".to_string());
    }
    Ok(TikTokInfo {
        title: if title.is_empty() {
            "TikTok video".to_string()
        } else {
            title
        },
        author,
        duration,
        video_url,
        music_url,
        thumbnail,
    })
}

/// Lấy metadata TikTok qua yt-dlp (fallback khi gọi thẳng lỗi).
async fn fetch_video_info_ytdlp(yt_dlp_path: &str, url: &str) -> Result<TikTokInfo, String> {
    let json = run_ytdlp_dump_json(yt_dlp_path, url).await?;
    normalize_ytdlp_json(&json)
}

/// Tải 1 file bằng chính yt-dlp (`yt-dlp -f <format> -o <dir>/<prefix>.%(ext)s
/// <url>`): dùng khi URL CDN TikTok cần cookie/header mà chỉ yt-dlp
/// tự xử lý được. Trả đường dẫn file thật vừa tải.
async fn download_via_ytdlp(
    yt_dlp_path: &str,
    url: &str,
    dir: &Path,
    prefix: &str,
    format: &str,
    timeout: Duration,
) -> Result<PathBuf, String> {
    let template = dir.join(format!("{prefix}.%(ext)s"));
    let fut = tokio::process::Command::new(yt_dlp_path)
        .args([
            "--no-playlist",
            "--no-warnings",
            "-f",
            format,
            "-o",
            &template.to_string_lossy(),
            url,
        ])
        .output();
    let out = match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(YT_DLP_MISSING_MSG.to_string());
        }
        Ok(Err(e)) => return Err(e.to_string()),
        Err(_) => {
            return Err(format!("yt-dlp tải quá thời gian {}s", timeout.as_secs()));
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
        return Err(if last.is_empty() {
            format!("yt-dlp lỗi (exit {})", out.status)
        } else {
            truncate_chars(last, 200)
        });
    }
    let mut found: Option<PathBuf> = None;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&format!("{prefix}.")) {
                found = Some(e.path());
                break;
            }
        }
    }
    found.ok_or_else(|| "yt-dlp chạy xong nhưng không thấy file tải về".to_string())
}

// ---------------------------------------------------------------------------
// Điểm vào lệnh
// ---------------------------------------------------------------------------

/// Chạy lệnh /tiktok. `yt_dlp_path` là `config.autodown.yt_dlp_path`
/// (chỉ dùng khi gọi thẳng TikTok lỗi — fallback).
/// Trả text hướng dẫn/lỗi y hệt JS, hoặc `Media` với caption + file
/// video/nhạc để router gửi trong 1 tin.
pub async fn run_tiktok(
    http: &reqwest::Client,
    args: &[String],
    yt_dlp_path: &str,
) -> TiktokOutcome {
    run_tiktok_with_cache(http, args, yt_dlp_path, default_cache()).await
}

/// Như `run_tiktok` nhưng dùng cache truyền vào (để test/router tự
/// chọn thư mục cache; `run_tiktok` dùng cache mặc định toàn cục).
pub async fn run_tiktok_with_cache(
    http: &reqwest::Client,
    args: &[String],
    yt_dlp_path: &str,
    cache: &MediaCache,
) -> TiktokOutcome {
    let url = args.first().map(|s| s.trim()).unwrap_or("");

    if url.is_empty() {
        return TiktokOutcome::Text(
            "⚠️ Vui lòng nhập link TikTok/Douyin.\nVD: /tiktok https://www.tiktok.com/@user/video/123"
                .to_string(),
        );
    }

    if !is_http_url(url) {
        return TiktokOutcome::Text(
            "❌ Link không hợp lệ. Vui lòng nhập link bắt đầu bằng http(s)://".to_string(),
        );
    }

    // JS tạo thư mục tạm TRƯỚC khi lấy metadata; finally luôn dọn.
    // Bản Rust: lỗi giữa chừng tự dọn ở đây; thành công thì router dọn
    // sau khi gửi (file phải sống qua lúc hàm trả về).
    let dir = make_temp_dir();
    match run_inner(http, url, yt_dlp_path, &dir, cache).await {
        Ok(outcome) => outcome,
        Err(e) => {
            cleanup_temp_dir(&dir);
            TiktokOutcome::Text(format!(
                "❌ Tải TikTok thất bại: {}",
                truncate_chars(&e, 180)
            ))
        }
    }
}

/// Phần chính trong khối try của JS. `Err` = lỗi rơi vào catch chung
/// ("❌ Tải TikTok thất bại: ..."); `Ok(Text)` = các `return sendMessage`
/// trực tiếp của JS (không qua catch).
/// Đường chính: gọi thẳng TikTok; lỗi ở bất kỳ bước nào (trang
/// challenge, tải video 403, ...) → fallback yt-dlp.
async fn run_inner(
    http: &reqwest::Client,
    url: &str,
    yt_dlp_path: &str,
    dir: &Path,
    cache: &MediaCache,
) -> Result<TiktokOutcome, String> {
    match fetch_video_info_direct(http, url).await {
        Ok((info, cookies)) => match run_direct(http, &info, &cookies, url, dir, cache).await {
            Ok(outcome) => Ok(outcome),
            Err(direct_err) => {
                println!(
                    "[tiktok] tải trực tiếp lỗi ({direct_err}), fallback yt-dlp"
                );
                run_ytdlp_fallback(yt_dlp_path, url, dir).await
            }
        },
        Err(direct_err) => {
            println!("[tiktok] gọi thẳng TikTok lỗi ({direct_err}), fallback yt-dlp");
            run_ytdlp_fallback(yt_dlp_path, url, dir).await
        }
    }
}

/// Đường chính: tải video + nhạc trực tiếp từ URL CDN trong
/// `itemStruct`, gửi kèm cookie trang + Referer (CDN TikTok chặn
/// hotlink không cookie). VIDEO + NHẠC tải SONG SONG (trước đây tải
/// video xong mới tải nhạc → tổng = video + nhạc; nay tổng ≈
/// max(video, nhạc)). Giữ đúng ngữ nghĩa lỗi cũ: lỗi tải video →
/// Err chung; nhạc rỗng thì bỏ qua lặng.
async fn run_direct(
    http: &reqwest::Client,
    info: &TikTokInfo,
    cookies: &str,
    page_url: &str,
    dir: &Path,
    cache: &MediaCache,
) -> Result<TiktokOutcome, String> {
    let video_fut = async {
        if info.video_url.is_empty() {
            return Ok::<Option<(Vec<u8>, bool)>, String>(None);
        }
        let (bytes, cached) = match cache
            .lookup(&info.video_url)
            .and_then(|p| std::fs::read(p).ok())
        {
            Some(b) if !b.is_empty() => (b, true),
            _ => {
                let b = download_bytes(
                    http,
                    &info.video_url,
                    VIDEO_TIMEOUT,
                    DOWNLOAD_RETRIES,
                    200 * 1024 * 1024,
                    cookies,
                    page_url,
                )
                .await?;
                if b.is_empty() {
                    return Err("Video tải về rỗng".to_string());
                }
                cache.store(&info.video_url, &b, "video/mp4");
                (b, false)
            }
        };
        Ok(Some((bytes, cached)))
    };
    let music_fut = async {
        if info.music_url.is_empty() {
            return Ok::<Option<Vec<u8>>, String>(None);
        }
        let bytes = match cache
            .lookup(&info.music_url)
            .and_then(|p| std::fs::read(p).ok())
        {
            Some(b) if !b.is_empty() => b,
            _ => {
                let b = download_bytes(
                    http,
                    &info.music_url,
                    MUSIC_TIMEOUT,
                    DOWNLOAD_RETRIES,
                    50 * 1024 * 1024,
                    cookies,
                    page_url,
                )
                .await?;
                if !b.is_empty() {
                    let ext = audio_extension_from_url(&info.music_url);
                    cache.store(&info.music_url, &b, &format!("audio/{ext}"));
                }
                b
            }
        };
        Ok(Some(bytes))
    };
    let (video_res, music_res) = tokio::join!(video_fut, music_fut);
    let mut files: Vec<PathBuf> = Vec::new();
    let mut has_video = false;
    let mut video_cached = false;
    if let Some((bytes, cached)) = video_res? {
        let path = dir.join("video.mp4");
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        files.push(path);
        has_video = true;
        video_cached = cached;
    }
    let mut has_music = false;
    if let Some(bytes) = music_res? {
        if !bytes.is_empty() {
            let ext = audio_extension_from_url(&info.music_url);
            let path = dir.join(format!("audio.{ext}"));
            std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
            files.push(path);
            has_music = true;
        }
    }

    if !has_video && !has_music {
        return Ok(TiktokOutcome::Text(
            "❌ Không tìm thấy video hoặc nhạc trong link này.".to_string(),
        ));
    }
    if files.is_empty() {
        return Ok(TiktokOutcome::Text(
            "❌ Không có file video hoặc âm thanh hợp lệ để gửi.".to_string(),
        ));
    }

    Ok(TiktokOutcome::Media {
        text: format_result_text(info, has_video, has_music, video_cached),
        files,
        temp_dir: dir.to_path_buf(),
    })
}

/// Fallback yt-dlp: metadata qua `yt-dlp --dump-json`, tải video
/// (gộp bv+ba) + nhạc (ba) bằng chính yt-dlp. Không dùng cache đĩa
/// (URL CDN yt-dlp trích khác URL đường chính).
async fn run_ytdlp_fallback(
    yt_dlp_path: &str,
    url: &str,
    dir: &Path,
) -> Result<TiktokOutcome, String> {
    let info = fetch_video_info_ytdlp(yt_dlp_path, url).await?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut has_video = false;
    let mut has_music = false;
    if !info.video_url.is_empty() {
        let path = download_via_ytdlp(yt_dlp_path, url, dir, "video", "bv+ba/b", VIDEO_TIMEOUT)
            .await?;
        files.push(path);
        has_video = true;
    }
    if !info.music_url.is_empty() {
        let path = download_via_ytdlp(yt_dlp_path, url, dir, "audio", "ba/b", MUSIC_TIMEOUT).await?;
        files.push(path);
        has_music = true;
    }

    if !has_video && !has_music {
        return Ok(TiktokOutcome::Text(
            "❌ Không tìm thấy video hoặc nhạc trong link này.".to_string(),
        ));
    }
    if files.is_empty() {
        return Ok(TiktokOutcome::Text(
            "❌ Không có file video hoặc âm thanh hợp lệ để gửi.".to_string(),
        ));
    }

    Ok(TiktokOutcome::Media {
        text: format_result_text(&info, has_video, has_music, false),
        files,
        temp_dir: dir.to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{atomic::AtomicUsize, Arc};

    fn client() -> reqwest::Client {
        reqwest::Client::new()
    }

    // --- kiểm tra link ---

    #[test]
    fn is_http_url_nhu_js() {
        assert!(is_http_url("https://www.tiktok.com/@u/video/1"));
        assert!(is_http_url("http://x/y"));
        assert!(is_http_url("HTTPS://x/y"));
        assert!(!is_http_url("ftp://x/y"));
        assert!(!is_http_url("tiktok.com/@u/video/1"));
        assert!(!is_http_url(""));
    }

    #[test]
    fn is_tiktok_url_nhu_js() {
        assert!(is_tiktok_url("https://www.tiktok.com/@u/video/123"));
        assert!(is_tiktok_url("https://tiktok.com/@u/video/123"));
        assert!(is_tiktok_url("https://www.douyin.com/video/123"));
        assert!(is_tiktok_url("https://vm.tiktok.com/abc"));
        assert!(is_tiktok_url("https://vt.tiktok.com/abc"));
        // Không có "/" sau .com → regex JS không khớp.
        assert!(!is_tiktok_url("https://tiktok.com"));
        assert!(!is_tiktok_url("https://www.youtube.com/watch?v=1"));
        assert!(!is_tiktok_url("https://tiktok.com.evil.com/x"));
        assert!(!is_tiktok_url("https://eviltiktok.com/x"));
    }

    // --- cookie ---

    #[test]
    fn cookie_header_chi_lay_phan_name_value() {
        assert_eq!(
            cookie_header_from_set_cookie(&[
                "tt_chain_token=abc123; Path=/; HttpOnly",
                "ttwid=1%7Cxyz; Domain=.tiktok.com; Path=/",
                "tt_csrf_token=tok; Path=/",
            ]),
            "tt_chain_token=abc123; ttwid=1%7Cxyz; tt_csrf_token=tok"
        );
        assert_eq!(cookie_header_from_set_cookie(&[]), "");
        assert_eq!(cookie_header_from_set_cookie(&["; Path=/"]), "");
    }

    // --- normalize rehydration ---

    /// Fixture thu nhỏ theo đúng shape trang thật (video Zach King
    /// 6768504823336815877, đã kiểm chứng 2026-12-05).
    fn rehydration_fixture(video_url: &str, music_url: &str) -> String {
        json!({
            "__DEFAULT_SCOPE__": {
                "webapp.video-detail": {
                    "itemInfo": {
                        "itemStruct": {
                            "id": "6768504823336815877",
                            "desc": "They rejected my application to Hogwarts but I still found a way to be a wizard. 🧹#illusion",
                            "video": {
                                "duration": 18,
                                "cover": "https://cdn/c.jpg",
                                "originCover": "https://cdn/o.jpg",
                                "playAddr": "https://cdn/wm.mp4",
                                "downloadAddr": video_url
                            },
                            "author": {"nickname": "Zach King", "uniqueId": "zachking"},
                            "music": {"title": "Zach Kings Magic Broomstick", "playUrl": music_url}
                        }
                    }
                }
            }
        })
        .to_string()
    }

    fn rehydration_html(video_url: &str, music_url: &str) -> String {
        format!(
            "<html><head></head><body><script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">{}</script></body></html>",
            rehydration_fixture(video_url, music_url)
        )
    }

    #[test]
    fn parse_rehydration_html_dung_shape_trang_that() {
        let info =
            parse_rehydration_html(&rehydration_html("https://cdn/play.mp4", "https://cdn/m.mp3"))
                .unwrap();
        assert_eq!(info.video_url, "https://cdn/play.mp4");
        assert_eq!(info.music_url, "https://cdn/m.mp3");
        assert_eq!(
            info.title,
            "They rejected my application to Hogwarts but I still found a way to be a wizard. 🧹#illusion"
        );
        assert_eq!(info.author, "Zach King");
        assert_eq!(info.duration, 18);
        assert_eq!(info.thumbnail, "https://cdn/c.jpg");
    }

    #[test]
    fn parse_rehydration_html_thieu_script_thi_loi_de_fallback() {
        let err = parse_rehydration_html("<html><body>challenge</body></html>").unwrap_err();
        assert!(err.contains("không trả dữ liệu video"), "{err}");
        // downloadAddr rỗng → rơi xuống playAddr; cả 2 rỗng + không nhạc → lỗi.
        let mut item = json!({"video": {"playAddr": "https://cdn/play.mp4", "downloadAddr": ""}});
        assert_eq!(
            normalize_rehydration_item(&item).unwrap().video_url,
            "https://cdn/play.mp4"
        );
        // playAddr rỗng → vẫn lấy downloadAddr (ưu tiên không watermark).
        item = json!({"video": {"playAddr": "", "downloadAddr": "https://cdn/wm.mp4"}});
        assert_eq!(
            normalize_rehydration_item(&item).unwrap().video_url,
            "https://cdn/wm.mp4"
        );
        item = json!({"video": {"playAddr": "", "downloadAddr": ""}});
        assert!(normalize_rehydration_item(&item).is_err());
        // Chỉ có nhạc, không có video → vẫn ok.
        let item = json!({"music": {"playUrl": "https://cdn/m.mp3"}});
        let info = normalize_rehydration_item(&item).unwrap();
        assert_eq!(info.video_url, "");
        assert_eq!(info.music_url, "https://cdn/m.mp3");
        assert_eq!(info.title, "TikTok video");
        assert_eq!(info.author, "Không rõ");
        assert_eq!(info.duration, 0);
    }

    // --- normalize yt-dlp ---

    #[test]
    fn normalize_ytdlp_json_uu_tien_format_gop() {
        let v = json!({
            "title": "Clip hay",
            "uploader": "An",
            "duration": 42,
            "thumbnail": "https://cdn/t.jpg",
            "formats": [
                {"url": "https://cdn/v360.mp4", "vcodec": "h264", "acodec": "none", "height": 360, "filesize": 100},
                {"url": "https://cdn/v720.mp4", "vcodec": "h264", "acodec": "aac", "height": 720, "filesize": 500},
                {"url": "https://cdn/a.mp3", "vcodec": "none", "acodec": "mp3", "height": 0, "filesize": 50}
            ]
        });
        let info = normalize_ytdlp_json(&v).unwrap();
        assert_eq!(info.video_url, "https://cdn/v720.mp4");
        assert_eq!(info.music_url, "");
        assert_eq!(info.title, "Clip hay");
        assert_eq!(info.author, "An");
        assert_eq!(info.duration, 42);

        // Không có format gộp → video-only tốt nhất + audio-only tốt nhất.
        let v = json!({
            "title": "Clip",
            "uploader_id": "user1",
            "duration": 10,
            "formats": [
                {"url": "https://cdn/v360.mp4", "vcodec": "h264", "acodec": "none", "height": 360},
                {"url": "https://cdn/v1080.mp4", "vcodec": "h264", "acodec": "none", "height": 1080},
                {"url": "https://cdn/a.mp3", "vcodec": "none", "acodec": "mp3", "height": 0}
            ]
        });
        let info = normalize_ytdlp_json(&v).unwrap();
        assert_eq!(info.video_url, "https://cdn/v1080.mp4");
        assert_eq!(info.music_url, "https://cdn/a.mp3");
        assert_eq!(info.author, "user1");

        // Không có formats → dùng url trực tiếp; không có gì → lỗi.
        let v = json!({"title": "Clip", "url": "https://cdn/direct.mp4"});
        assert_eq!(
            normalize_ytdlp_json(&v).unwrap().video_url,
            "https://cdn/direct.mp4"
        );
        assert!(normalize_ytdlp_json(&json!({})).is_err());
    }

    // --- đuôi nhạc ---

    #[test]
    fn audio_ext_chi_nhan_duoi_cho_phep() {
        assert_eq!(
            audio_extension_from_url("https://cdn/m.MP3?x=1"),
            "mp3"
        );
        assert_eq!(audio_extension_from_url("https://cdn/m.m4a"), "m4a");
        assert_eq!(audio_extension_from_url("https://cdn/m.aac"), "aac");
        assert_eq!(audio_extension_from_url("https://cdn/m.wav"), "wav");
        assert_eq!(audio_extension_from_url("https://cdn/m.ogg"), "ogg");
        assert_eq!(audio_extension_from_url("https://cdn/m.opus"), "opus");
        assert_eq!(audio_extension_from_url("https://cdn/m.mp4"), "mp3");
        assert_eq!(audio_extension_from_url("https://cdn/m"), "mp3");
        assert_eq!(audio_extension_from_url("https://cdn/m.flac"), "mp3");
    }

    // --- caption ---

    #[test]
    fn format_result_text_giong_js() {
        let info = TikTokInfo {
            title: "Clip hay".to_string(),
            author: "An".to_string(),
            duration: 10,
            video_url: "https://cdn/v.mp4".to_string(),
            music_url: "https://cdn/m.mp3".to_string(),
            thumbnail: String::new(),
        };
        assert_eq!(
            format_result_text(&info, true, true, false),
            "🎬 Clip hay\n👤 An\n🎥 Video (mới)\n🎵 Nhạc gốc (đính kèm)"
        );
        assert_eq!(
            format_result_text(&info, true, false, false),
            "🎬 Clip hay\n👤 An\n🎥 Video (mới)"
        );
        assert_eq!(
            format_result_text(&info, false, true, false),
            "🎬 Clip hay\n👤 An\n🎵 Nhạc gốc (đính kèm)"
        );
        // Video lấy từ cache → "(cache)", nhạc không đổi.
        assert_eq!(
            format_result_text(&info, true, true, true),
            "🎬 Clip hay\n👤 An\n🎥 Video (cache)\n🎵 Nhạc gốc (đính kèm)"
        );
        // Tiêu đề dài cắt còn 60 ký tự.
        let long = TikTokInfo {
            title: "x".repeat(100),
            ..info
        };
        // "🎬 " = 2 ký tự (emoji + khoảng trắng) + tiêu đề cắt còn 60.
        let text = format_result_text(&long, true, false, false);
        assert_eq!(text.lines().next().unwrap().chars().count(), 2 + 60);
    }

    #[test]
    fn truncate_chars_giu_nguyen_emoji() {
        assert_eq!(truncate_chars("a😀b", 2), "a😀");
        assert_eq!(truncate_chars("ngắn", 99), "ngắn");
    }

    // --- fetch qua server nội bộ (không cần mạng ngoài) ---

    /// Server HTTP nội bộ trả đúng 1 response rồi đóng (cho test fetch).
    fn serve_once(body: String) -> std::net::SocketAddr {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        addr
    }

    #[tokio::test]
    async fn fetch_direct_thanh_cong_qua_server_noi_bo() {
        let addr = serve_once(rehydration_html("https://cdn/play.mp4", "https://cdn/m.mp3"));
        // serve_once trả Content-Type json nhưng body là HTML — parser
        // chỉ đọc text nên vẫn trích được (như trang thật).
        let (info, cookies) =
            fetch_video_info_direct(&client(), &format!("http://{addr}/@u/video/1"))
                .await
                .expect("phải fetch được từ server nội bộ");
        assert_eq!(info.video_url, "https://cdn/play.mp4");
        assert_eq!(info.music_url, "https://cdn/m.mp3");
        assert!(info.title.starts_with("They rejected"));
        assert_eq!(info.author, "Zach King");
        assert_eq!(info.duration, 18);
        assert_eq!(cookies, "");
    }

    #[tokio::test]
    async fn fetch_direct_trang_challenge_thi_loi() {
        let addr = serve_once("<html><body>challenge</body></html>".to_string());
        let err = fetch_video_info_direct(&client(), &format!("http://{addr}/@u/video/1"))
            .await
            .unwrap_err();
        assert!(err.contains("không trả dữ liệu video"), "{err}");
    }

    #[tokio::test]
    async fn fetch_direct_endpoint_chet_thi_loi_nhanh() {
        // Cổng không ai nghe → connection refused, không treo test.
        let err = fetch_video_info_direct(&client(), "http://127.0.0.1:1/@u/video/1")
            .await
            .unwrap_err();
        assert!(!err.is_empty(), "lỗi kết nối phải có thông báo");
    }

    // --- điểm vào: nhánh kiểm tra args (không chạm mạng) ---

    /// Server nội bộ phục vụ nhiều request cho test cache: trang HTML
    /// (rehydration JSON, video_url trỏ về `/v.mp4` trên cùng server,
    /// kèm `Set-Cookie` để chứng minh cookie được gom) + `/v.mp4` →
    /// bytes video; đếm số lần video được tải để chứng minh lần 2
    /// dùng cache.
    fn serve_tiktok_routes(video_hits: Arc<AtomicUsize>) -> std::net::SocketAddr {
        use std::io::{Read, Write};
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else { continue };
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let (headers, body): (String, Vec<u8>) = if path.starts_with("/v.mp4") {
                    video_hits.fetch_add(1, Ordering::Relaxed);
                    (
                        "Content-Type: video/mp4".to_string(),
                        b"FAKEVIDEOBYTES".to_vec(),
                    )
                } else {
                    // Không có nhạc trong fixture này (chỉ test video + cache).
                    let page = rehydration_html(&format!("http://{addr}/v.mp4"), "");
                    (
                        "Content-Type: text/html\r\nSet-Cookie: tt_chain_token=abc123; Path=/; HttpOnly"
                            .to_string(),
                        page.into_bytes(),
                    )
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        addr
    }

    #[tokio::test]
    async fn run_tiktok_dung_cache_lan_hai() {
        use std::sync::atomic::Ordering;
        let hits = Arc::new(AtomicUsize::new(0));
        let addr = serve_tiktok_routes(hits.clone());
        let cache_dir = std::env::temp_dir()
            .join(format!("tk_cache_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache_dir);
        let cache = MediaCache::with_config(
            cache_dir.clone(),
            Duration::from_secs(3600),
            10 * 1024 * 1024,
        );
        // Không đi qua run_tiktok_with_cache: nó fetch THẲNG trang
        // TikTok thật (không còn base API để trỏ sang server nội bộ
        // như bản TikWM cũ) nên test sẽ phụ thuộc mạng + video id
        // thật. Gọi thẳng run_direct với TikTokInfo trỏ về mock
        // server — đúng phần cần kiểm chứng (tải + cache đĩa).
        let info = TikTokInfo {
            title: "Clip hay".to_string(),
            author: "An".to_string(),
            duration: 42,
            video_url: format!("http://{addr}/v.mp4"),
            music_url: String::new(),
            thumbnail: String::new(),
        };
        let page_url = format!("http://{addr}/@u/video/1");
        let cookies = "tt_chain_token=abc123";

        // Lần 1: tải mới, caption "(mới)". yt-dlp không được gọi vì
        // đường chính thành công (binary "yt-dlp" có hay không cũng
        // không ảnh hưởng).
        let dir1 = make_temp_dir();
        let out1 = run_direct(&client(), &info, cookies, &page_url, &dir1, &cache)
            .await
            .expect("lần 1 phải tải được");
        let text1 = match out1 {
            TiktokOutcome::Media {
                text,
                files,
                temp_dir,
            } => {
                assert_eq!(files.len(), 1);
                assert_eq!(std::fs::read(&files[0]).unwrap(), b"FAKEVIDEOBYTES");
                assert_eq!(temp_dir, dir1);
                text
            }
            _ => panic!("lần 1 phải trả Media"),
        };
        assert!(text1.contains("🎥 Video (mới)"), "{text1}");
        cleanup_temp_dir(&dir1);

        // Lần 2: video lấy từ cache, caption "(cache)", server chỉ bị
        // gọi tải video đúng 1 lần (lần 1).
        let dir2 = make_temp_dir();
        let out2 = run_direct(&client(), &info, cookies, &page_url, &dir2, &cache)
            .await
            .expect("lần 2 phải lấy được từ cache");
        let text2 = match out2 {
            TiktokOutcome::Media { text, .. } => text,
            _ => panic!("lần 2 phải trả Media"),
        };
        assert!(text2.contains("🎥 Video (cache)"), "{text2}");
        assert_eq!(hits.load(Ordering::Relaxed), 1, "video chỉ tải 1 lần");
        cleanup_temp_dir(&dir2);
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[tokio::test]
    async fn run_tiktok_thieu_link_va_link_sai() {
        let no_args: Vec<String> = vec![];
        let out = run_tiktok(&client(), &no_args, "yt-dlp").await;
        match out {
            TiktokOutcome::Text(t) => assert_eq!(
                t,
                "⚠️ Vui lòng nhập link TikTok/Douyin.\nVD: /tiktok https://www.tiktok.com/@user/video/123"
            ),
            _ => panic!("thiếu link phải trả text hướng dẫn"),
        }
        let out = run_tiktok(&client(), &["tiktok.com/@u/video/1".to_string()], "yt-dlp").await;
        match out {
            TiktokOutcome::Text(t) => assert_eq!(
                t,
                "❌ Link không hợp lệ. Vui lòng nhập link bắt đầu bằng http(s)://"
            ),
            _ => panic!("link không http(s) phải trả text lỗi"),
        }
    }

    /// Download cap: body 100KB với cap 1KB phải lỗi sớm "quá lớn"
    /// thay vì tải hết rồi mới biết.
    #[tokio::test]
    async fn download_bytes_vuot_cap_loi_som() {
        let body = "x".repeat(100 * 1024);
        let addr = serve_once(body);
        let url = format!("http://{addr}/big.bin");
        let err = download_bytes(&client(), &url, Duration::from_secs(10), 0, 1024, "", "")
            .await
            .unwrap_err();
        assert!(err.contains("quá lớn"), "lỗi cap phải ghi 'quá lớn': {err}");
    }
}
