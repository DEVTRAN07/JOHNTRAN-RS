//! Lệnh /tiktok — port in-process từ plugins/commands/tiktok.js +
//! core/tiktok.js (`getVideoInfo`).
//!
//! | Lệnh   | Alias   | Role | Cooldown | Nguồn JS                              |
//! |--------|---------|------|----------|---------------------------------------|
//! | tiktok | tt, tik | 0    | 10s      | plugins/commands/tiktok.js, core/tiktok.js |
//!
//! Luồng đúng bản JS: lấy metadata qua API tikwm (endpoint trong config
//! `services.tiktok_api_url` trước, rồi 2 endpoint dự phòng) → tải video
//! (timeout 180s, thử lại 1 lần) + nhạc gốc (timeout 120s, thử lại 1 lần)
//! → gửi 1 tin kèm cả 2 file (video.mp4 + audio.mp3/m4a/...).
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

/// Endpoint mặc định của core/tiktok.js.
pub const DEFAULT_TIKWM_API: &str = "https://www.tikwm.com/api";
/// Chuỗi endpoint dự phòng của core/tiktok.js (đã gồm endpoint mặc định).
pub const FALLBACK_TIKWM_APIS: &[&str] = &[
    "https://www.tikwm.com/api",
    "https://api.tikwm.com/api",
];

const TIKTOK_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36";
/// Timeout lấy metadata (JS: axios timeout 45000).
const INFO_TIMEOUT: Duration = Duration::from_secs(45);
/// Timeout tải video (JS: queuedGetBuffer timeout 180000).
const VIDEO_TIMEOUT: Duration = Duration::from_secs(180);
/// Timeout tải nhạc (JS: queuedGetBuffer timeout 120000).
const MUSIC_TIMEOUT: Duration = Duration::from_secs(120);
/// Số lần thử lại khi tải media lỗi (JS: retries 1 → tổng 2 lần gọi).
const DOWNLOAD_RETRIES: usize = 1;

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

/// Mã hóa 1 thành phần query như JS `encodeURIComponent` (cùng cách làm
/// của music.rs).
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

/// Cắt chuỗi còn tối đa `n` ký tự (JS `.slice(0, n)` cắt theo UTF-16;
/// cắt theo char an toàn hơn với emoji, xem ghi chú đầu file).
fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Chuỗi endpoint thử lần lượt: endpoint trong config (nếu admin tự cấu
/// hình, chuỗi rỗng = không cấu hình) trước, rồi các bản dự phòng —
/// đúng `apiChain()` của core/tiktok.js, đã khử trùng.
pub fn api_chain(configured: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let configured = configured.trim();
    if !configured.is_empty() {
        out.push(configured.to_string());
    }
    for base in FALLBACK_TIKWM_APIS {
        if !out.iter().any(|b| b == base) {
            out.push(base.to_string());
        }
    }
    out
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

/// Port JS `normalizeVideoData` (core/tiktok.js):
/// videoUrl = hdplay → play → wmplay (chuỗi không rỗng đầu tiên);
/// musicUrl = `data.music`; thiếu cả 2 thì lỗi như JS.
pub fn normalize_video_data(data: &Value) -> Result<TikTokInfo, String> {
    let video_url = ["hdplay", "play", "wmplay"]
        .iter()
        .map(|k| as_trimmed_str(data.get(*k)))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let music_url = as_trimmed_str(data.get("music"));
    if video_url.is_empty() && music_url.is_empty() {
        return Err("TikTok không trả về link video hoặc âm thanh khả dụng.".to_string());
    }
    let title = as_trimmed_str(data.get("title"));
    let author = data
        .get("author")
        .and_then(|a| a.get("nickname"))
        .map(|n| as_trimmed_str(Some(n)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Không rõ".to_string());
    let duration = as_f64(data.get("duration")) as i64;
    let thumbnail = ["cover", "origin_cover"]
        .iter()
        .map(|k| as_trimmed_str(data.get(*k)))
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
// Gọi API tikwm + tải media
// ---------------------------------------------------------------------------

/// Port JS `getVideoInfo`: thử lần lượt từng endpoint cho tới khi có kết
/// quả. Lỗi từng endpoint được gom lại như JS (`errors.join(" | ")`,
/// cắt 180 ký tự ở thông báo cuối). Các endpoint chạy SONG SONG, lấy
/// cái thành công đầu tiên (trước đây tuần tự 45s/base → worst 135s;
/// nay worst ~45s).
pub async fn fetch_video_info(
    http: &reqwest::Client,
    url: &str,
    api_bases: &[String],
) -> Result<TikTokInfo, String> {
    let mut set = tokio::task::JoinSet::new();
    for base in api_bases {
        let client = http.clone();
        let base = base.clone();
        let url = url.to_string();
        set.spawn(async move {
            let endpoint = format!("{base}/?url={}&hd=1", encode_component(&url));
            let attempt = async {
                let resp = client
                    .get(&endpoint)
                    .header("User-Agent", TIKTOK_UA)
                    .header("Accept", "application/json")
                    .timeout(INFO_TIMEOUT)
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(format!("HTTP {status}"));
                }
                // `.json()` cần feature `json` mà commands không bật
                // (chỉ rustls-tls + gzip) nên đọc text rồi parse tay — như
                // autocmds.rs đã làm; không dựa vào feature unification.
                let text = resp.text().await.map_err(|e| e.to_string())?;
                let body: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                let code_ok = matches!(
                    body.get("code").and_then(|c| c.as_i64()),
                    Some(0) | Some(200)
                );
                match (code_ok, body.get("data")) {
                    (true, Some(data)) if !data.is_null() => normalize_video_data(data),
                    _ => Err(body
                        .get("msg")
                        .and_then(|m| m.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("không có dữ liệu")
                        .to_string()),
                }
            };
            match attempt.await {
                Ok(info) => Ok(info),
                // JS: normalize lỗi cũng chỉ là lỗi của endpoint đó.
                Err(e) => Err(format!("{base}: {e}")),
            }
        });
    }
    let mut errors: Vec<String> = Vec::new();
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok(info)) => {
                set.abort_all();
                return Ok(info);
            }
            Ok(Err(e)) => errors.push(e),
            Err(_) => {}
        }
    }
    Err(format!(
        "Không tải được TikTok ({})",
        truncate_chars(&errors.join(" | "), 180)
    ))
}

/// Tải 1 URL thành bytes, thử lại `retries` lần khi lỗi (tổng
/// `retries + 1` lần gọi — JS: retries 1). Trả lỗi của lần thử cuối.
/// `max_bytes` > 0 thì đọc theo chunk và lỗi sớm khi vượt cap (trước
/// đây `resp.bytes()` nạp toàn bộ body rồi mới biết quá lớn).
async fn download_bytes(
    http: &reqwest::Client,
    url: &str,
    timeout: Duration,
    retries: usize,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    for _ in 0..=retries {
        let attempt = async {
            let mut resp = http
                .get(url)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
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

// ---------------------------------------------------------------------------
// Điểm vào lệnh
// ---------------------------------------------------------------------------

/// Chạy lệnh /tiktok. `api_url` là `config.services.tiktok_api_url`
/// (chuỗi rỗng = không cấu hình, dùng endpoint mặc định).
/// Trả text hướng dẫn/lỗi y hệt JS, hoặc `Media` với caption + file
/// video/nhạc để router gửi trong 1 tin.
pub async fn run_tiktok(
    http: &reqwest::Client,
    args: &[String],
    api_url: &str,
) -> TiktokOutcome {
    run_tiktok_with_cache(http, args, api_url, default_cache()).await
}

/// Như `run_tiktok` nhưng dùng cache truyền vào (để test/router tự
/// chọn thư mục cache; `run_tiktok` dùng cache mặc định toàn cục).
pub async fn run_tiktok_with_cache(
    http: &reqwest::Client,
    args: &[String],
    api_url: &str,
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
    match run_inner(http, url, api_url, &dir, cache).await {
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
async fn run_inner(
    http: &reqwest::Client,
    url: &str,
    api_url: &str,
    dir: &Path,
    cache: &MediaCache,
) -> Result<TiktokOutcome, String> {
    let bases = api_chain(api_url);
    let info = fetch_video_info(http, url, &bases).await?;

    // VIDEO + NHẠC tải SONG SONG (trước đây tải video xong mới tải nhạc
    // → tổng = video + nhạc; nay tổng ≈ max(video, nhạc)). Giữ đúng ngữ
    // nghĩa lỗi cũ: lỗi tải video → Err chung; nhạc rỗng thì bỏ qua lặng.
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
        text: format_result_text(&info, has_video, has_music, video_cached),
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

    // --- api chain ---

    #[test]
    fn api_chain_uu_tien_endpoint_cau_hinh() {
        assert_eq!(
            api_chain(""),
            vec![
                "https://www.tikwm.com/api".to_string(),
                "https://api.tikwm.com/api".to_string(),
            ]
        );
        assert_eq!(
            api_chain("https://tikwm.example/api"),
            vec![
                "https://tikwm.example/api".to_string(),
                "https://www.tikwm.com/api".to_string(),
                "https://api.tikwm.com/api".to_string(),
            ]
        );
        // Endpoint cấu hình trùng fallback → chỉ xuất hiện 1 lần.
        assert_eq!(
            api_chain("https://www.tikwm.com/api").len(),
            2,
            "khử trùng endpoint cấu hình với fallback"
        );
    }

    // --- normalize ---

    #[test]
    fn normalize_uu_tien_hdplay_play_wmplay() {
        let d = json!({"hdplay": "https://cdn/hd.mp4", "play": "https://cdn/p.mp4", "music": "https://cdn/m.mp3", "title": "Clip hay", "author": {"nickname": "An"}, "duration": 42});
        let info = normalize_video_data(&d).unwrap();
        assert_eq!(info.video_url, "https://cdn/hd.mp4");
        assert_eq!(info.music_url, "https://cdn/m.mp3");
        assert_eq!(info.title, "Clip hay");
        assert_eq!(info.author, "An");
        assert_eq!(info.duration, 42);

        // hdplay rỗng → rơi xuống play → wmplay.
        let d = json!({"hdplay": "  ", "play": "", "wmplay": "https://cdn/wm.mp4"});
        assert_eq!(
            normalize_video_data(&d).unwrap().video_url,
            "https://cdn/wm.mp4"
        );
        // Chỉ có nhạc, không có video → vẫn ok.
        let d = json!({"music": "https://cdn/m.mp3"});
        let info = normalize_video_data(&d).unwrap();
        assert_eq!(info.video_url, "");
        assert_eq!(info.music_url, "https://cdn/m.mp3");
        assert_eq!(info.title, "TikTok video");
        assert_eq!(info.author, "Không rõ");
        assert_eq!(info.duration, 0);
    }

    #[test]
    fn normalize_thieu_ca_video_lan_nhac_thi_loi() {
        let d = json!({"title": "x", "play": "", "music": ""});
        assert_eq!(
            normalize_video_data(&d).unwrap_err(),
            "TikTok không trả về link video hoặc âm thanh khả dụng."
        );
        assert!(normalize_video_data(&json!({})).is_err());
    }

    #[test]
    fn normalize_duration_chuoi_va_thumbnail() {
        let d = json!({"play": "https://cdn/p.mp4", "duration": "12.7", "cover": "https://cdn/c.jpg"});
        let info = normalize_video_data(&d).unwrap();
        assert_eq!(info.duration, 12);
        assert_eq!(info.thumbnail, "https://cdn/c.jpg");
        let d = json!({"play": "https://cdn/p.mp4", "duration": "abc", "origin_cover": "https://cdn/o.jpg"});
        let info = normalize_video_data(&d).unwrap();
        assert_eq!(info.duration, 0);
        assert_eq!(info.thumbnail, "https://cdn/o.jpg");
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
    async fn fetch_video_info_thanh_cong_qua_server_noi_bo() {
        let body = json!({"code": 0, "data": {
            "hdplay": "https://cdn/hd.mp4",
            "play": "https://cdn/p.mp4",
            "music": "https://cdn/m.mp3",
            "title": "Clip test",
            "author": {"nickname": "Bình"},
            "duration": 15,
            "cover": "https://cdn/c.jpg"
        }})
        .to_string();
        let addr = serve_once(body);
        let base = format!("http://{addr}");
        let info = fetch_video_info(&client(), "https://www.tiktok.com/@u/video/1", &[base])
            .await
            .expect("phải fetch được từ server nội bộ");
        assert_eq!(info.video_url, "https://cdn/hd.mp4");
        assert_eq!(info.music_url, "https://cdn/m.mp3");
        assert_eq!(info.title, "Clip test");
        assert_eq!(info.author, "Bình");
        assert_eq!(info.duration, 15);
    }

    #[tokio::test]
    async fn fetch_video_info_code_loi_thi_gom_loi() {
        // Endpoint trả code != 0 → lỗi gom theo format JS.
        let body = json!({"code": -1, "msg": "video không tồn tại"}).to_string();
        let addr = serve_once(body);
        let base = format!("http://{addr}");
        let err = fetch_video_info(&client(), "https://www.tiktok.com/@u/video/1", &[base])
            .await
            .unwrap_err();
        assert!(
            err.starts_with("Không tải được TikTok ("),
            "thông báo lỗi phải đúng format JS, nhận được: {err}"
        );
        assert!(err.contains("video không tồn tại"), "giữ msg của API: {err}");
    }

    #[tokio::test]
    async fn fetch_video_info_endpoint_chet_thi_loi_nhanh() {
        // Cổng không ai nghe → connection refused, không treo test.
        let err = fetch_video_info(
            &client(),
            "https://www.tiktok.com/@u/video/1",
            &["http://127.0.0.1:1".to_string()],
        )
        .await
        .unwrap_err();
        assert!(err.starts_with("Không tải được TikTok ("), "{err}");
    }

    // --- điểm vào: nhánh kiểm tra args (không chạm mạng) ---

    /// Server nội bộ phục vụ nhiều request cho test cache: `/api...` →
    /// metadata JSON (video_url trỏ về `/v.mp4` trên cùng server),
    /// `/v.mp4` → bytes video; đếm số lần video được tải để chứng minh
    /// lần 2 dùng cache.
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
                let (ctype, body): (&str, Vec<u8>) = if path.starts_with("/v.mp4") {
                    video_hits.fetch_add(1, Ordering::Relaxed);
                    ("video/mp4", b"FAKEVIDEOBYTES".to_vec())
                } else {
                    let meta = json!({"code": 0, "data": {
                        "play": format!("http://{addr}/v.mp4"),
                        "title": "Clip cache",
                        "author": {"nickname": "Test"},
                        "duration": 5
                    }})
                    .to_string();
                    ("application/json", meta.into_bytes())
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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
        let api = format!("http://{addr}/api");
        let args = vec!["https://www.tiktok.com/@u/video/1".to_string()];

        // Lần 1: tải mới, caption "(mới)".
        let out1 = run_tiktok_with_cache(&client(), &args, &api, &cache).await;
        let (text1, dir1) = match out1 {
            TiktokOutcome::Media {
                text,
                files,
                temp_dir,
            } => {
                assert_eq!(files.len(), 1);
                assert_eq!(std::fs::read(&files[0]).unwrap(), b"FAKEVIDEOBYTES");
                (text, temp_dir)
            }
            _ => panic!("lần 1 phải trả Media"),
        };
        assert!(text1.contains("🎥 Video (mới)"), "{text1}");
        cleanup_temp_dir(&dir1);

        // Lần 2: video lấy từ cache, caption "(cache)", server chỉ bị
        // gọi tải video đúng 1 lần (lần 1).
        let out2 = run_tiktok_with_cache(&client(), &args, &api, &cache).await;
        let (text2, dir2) = match out2 {
            TiktokOutcome::Media { text, temp_dir, .. } => (text, temp_dir),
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
        let out = run_tiktok(&client(), &no_args, "").await;
        match out {
            TiktokOutcome::Text(t) => assert_eq!(
                t,
                "⚠️ Vui lòng nhập link TikTok/Douyin.\nVD: /tiktok https://www.tiktok.com/@user/video/123"
            ),
            _ => panic!("thiếu link phải trả text hướng dẫn"),
        }
        let out = run_tiktok(&client(), &["tiktok.com/@u/video/1".to_string()], "").await;
        match out {
            TiktokOutcome::Text(t) => assert_eq!(
                t,
                "❌ Link không hợp lệ. Vui lòng nhập link bắt đầu bằng http(s)://"
            ),
            _ => panic!("link không http(s) phải trả text lỗi"),
        }
    }

    /// Server nội bộ trả 1 response sau `delay_ms` (cho test race).
    fn serve_once_delayed(body: String, delay_ms: u64) -> std::net::SocketAddr {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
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

    /// Race endpoint: 1 base chậm 2s + 1 base trả ngay — fetch phải trả
    /// về trong < 1s nhờ lấy kết quả của base nhanh (trước đây thử tuần
    /// tự: base chậm 2s chặn base nhanh).
    #[tokio::test]
    async fn fetch_video_info_race_lay_endpoint_nhanh_nhat() {
        let body = json!({"code": 0, "data": {
            "play": "https://cdn/p.mp4",
            "title": "Clip race",
            "author": {"nickname": "Test"},
            "duration": 5
        }})
        .to_string();
        let slow = serve_once_delayed(body.clone(), 2000);
        let fast = serve_once_delayed(body, 0);
        let start = std::time::Instant::now();
        let info = fetch_video_info(
            &client(),
            "https://www.tiktok.com/@u/video/1",
            &[format!("http://{slow}"), format!("http://{fast}")],
        )
        .await
        .expect("phải fetch được từ endpoint nhanh");
        assert_eq!(info.title, "Clip race");
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "race endpoint mất {:?}, phải < 1s",
            start.elapsed()
        );
    }

    /// Download cap: body 100KB với cap 1KB phải lỗi sớm "quá lớn"
    /// thay vì tải hết rồi mới biết.
    #[tokio::test]
    async fn download_bytes_vuot_cap_loi_som() {
        let body = "x".repeat(100 * 1024);
        let addr = serve_once(body);
        let url = format!("http://{addr}/big.bin");
        let err = download_bytes(&client(), &url, Duration::from_secs(10), 0, 1024)
            .await
            .unwrap_err();
        assert!(err.contains("quá lớn"), "lỗi cap phải ghi 'quá lớn': {err}");
    }
}
