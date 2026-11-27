//! Lệnh mới: gif, pin, meme, afk.
//!
//! | Lệnh | Alias       | Role | Cooldown | Nguồn (không cần API key riêng) |
//! |------|-------------|------|----------|--------------------------------|
//! | gif  | —           | 0    | 2s       | Tenor v1 (key demo công khai của chính Tenor) → fallback DuckDuckGo Images |
//! | pin  | pinterest   | 0    | 2s       | Trang tìm kiếm Pinterest (ảnh i.pinimg.com) → fallback DuckDuckGo `site:pinterest.com` |
//! | meme | —           | 0    | 2s       | Imgflip `get_memes` → fallback meme-api.com |
//! | afk  | —           | 2    | 2s       | Trạng thái lưu trong `ThreadData.afk` của nhóm |
//!
//! Quy tắc bot THUẦN CARD CANVAS: cả 4 lệnh đều trả thẻ Canvas
//! (`media-card`, theme Aurora) — kết quả tìm ảnh KHÔNG trả text trơn +
//! ảnh rời; chỉ câu lỗi/hướng dẫn dùng (vd thiếu từ khóa, không tìm thấy)
//! mới là text ngắn. Ảnh gửi dạng ORIGINAL: luôn ưu tiên URL gốc đầy đủ
//! (Tenor `gif` thay vì `tinygif`, Pinterest `/originals/` thay vì
//! `/236x/`…), không dùng bản HD/thumb.
//!
//! /gif giữ được ẢNH ĐỘNG: thẻ là file GIF động (khung Aurora vẽ lên
//! từng frame — xem `canvas::render_media_gif`), không phải PNG tĩnh
//! cắt từ frame đầu. /pin, /meme là ảnh tĩnh → thẻ PNG.
//!
//! /afk: chỉ admin bot (role 2, `config.admin_bot`) mới dùng được —
//! router chặn người thường bằng `ROLE_DENIED` như /theme, /adc. Đặt
//! AFK theo NHÓM (lưu trong ThreadData của nhóm đó): `/afk [lý do]`
//! → đặt; `/afk off` → gỡ; admin nhắn bất kỳ tin thường nào → gỡ lặng;
//! ai tag admin đang AFK trong nhóm → bot trả thẻ AFK (tên + lý do +
//! thời gian). Giới hạn đã biết: AFK chỉ có tác dụng trong nhóm đã đặt
//! (không lan sang nhóm khác); 1 nhóm chỉ 1 admin AFK tại 1 thời điểm;
//! việc tag chỉ bắt được khi Zalo gửi kèm mentions trong event (tin tag
//! kiểu gõ tay "@tên" không kèm mention thì bot không thấy).

use crate::media::MediaOutcome;
use crate::Mention;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::{AfkState, ThreadData};

// ---------------------------------------------------------------------------
// Metadata lệnh
// ---------------------------------------------------------------------------

pub const GIF_ALIASES: &[&str] = &[];
pub const GIF_ROLE: u8 = 0;
pub const PIN_ALIASES: &[&str] = &["pinterest"];
pub const PIN_ROLE: u8 = 0;
pub const MEME_ALIASES: &[&str] = &[];
pub const MEME_ROLE: u8 = 0;
pub const AFK_ALIASES: &[&str] = &[];
pub const AFK_ROLE: u8 = 2;

pub const GIF_USAGE: &str = "Dùng: /gif <từ khóa> — vd: /gif mèo cute";
pub const PIN_USAGE: &str = "Dùng: /pin <từ khóa> — vd: /pin phong cảnh anime";
pub const AFK_USAGE: &str = "Dùng: /afk [lý do] — vd: /afk đang bận họp\nGỡ AFK: /afk off";

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Key demo công khai Tenor nhúng trong chính web client của Tenor
/// (không phải secret của user); chỉ dùng để tìm GIF, hết hiệu lực thì
/// /gif tự rơi sang DuckDuckGo.
const TENOR_KEY: &str = "LIVDSRZULELA";

/// Tối đa frame GIF giữ lại khi vẽ thẻ động (GIF Tenor thường 10–30
/// frame; cap để thẻ không quá nặng / render không quá lâu).
pub const MAX_GIF_FRAMES: usize = 40;

// ---------------------------------------------------------------------------
// Kiểu dữ liệu chung
// ---------------------------------------------------------------------------

/// 1 ảnh tìm được (URL đã ưu tiên bản gốc).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundImage {
    pub url: String,
    pub title: String,
    pub source: String,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// "HH:mm dd/MM" theo giờ Việt Nam (UTC+7) từ mili-giây epoch.
pub fn fmt_hcm_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000) + 7 * 3600;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (hh, mm) = (rem / 3600, (rem % 3600) / 60);
    // Civil-from-days (Howard Hinnant): ngày → y/m/d.
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{hh:02}:{mm:02} {d:02}/{m:02}/{y}")
}

/// Percent-encode cho query string (chỉ giữ [A-Za-z0-9-_.~]).
pub fn url_encode(s: &str) -> String {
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

/// Kiểm tra magic bytes GIF (GIF87a / GIF89a).
pub fn is_gif_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a")
}

fn pick_random<T: Clone>(items: &[T]) -> Option<T> {
    if items.is_empty() {
        return None;
    }
    let i = rand::Rng::gen_range(&mut rand::thread_rng(), 0..items.len());
    Some(items[i].clone())
}

// ---------------------------------------------------------------------------
// Parser thuần (test được không cần mạng)
// ---------------------------------------------------------------------------

/// Parse Tenor v1 search: `results[].media_formats.gif.url` là bản GIF
/// gốc (không lấy `tinygif`/`nanogif` — bản nhỏ). Trả tối đa các kết quả
/// có URL GIF hợp lệ.
pub fn parse_tenor_results(v: &Value) -> Vec<FoundImage> {
    let mut out = Vec::new();
    let Some(results) = v.get("results").and_then(|r| r.as_array()) else {
        return out;
    };
    for r in results {
        let url = r
            .get("media_formats")
            .and_then(|m| m.get("gif"))
            .and_then(|g| g.get("url"))
            .and_then(|u| u.as_str())
            .or_else(|| {
                r.get("media_formats")
                    .and_then(|m| m.get("mediumgif"))
                    .and_then(|g| g.get("url"))
                    .and_then(|u| u.as_str())
            })
            .unwrap_or("");
        if url.is_empty() || !url.starts_with("https://") {
            continue;
        }
        let title = r
            .get("title")
            .and_then(|t| t.as_str())
            .or_else(|| r.get("content_description").and_then(|t| t.as_str()))
            .unwrap_or("")
            .to_string();
        out.push(FoundImage {
            url: url.to_string(),
            title,
            source: "Tenor".to_string(),
        });
    }
    out
}

/// Parse DuckDuckGo `i.js`: `results[].image` (+ `title`).
/// `gif_only` thì chỉ giữ URL ảnh động (.gif).
pub fn parse_ddg_results(v: &Value, gif_only: bool) -> Vec<FoundImage> {
    let mut out = Vec::new();
    let Some(results) = v.get("results").and_then(|r| r.as_array()) else {
        return out;
    };
    for r in results {
        let Some(url) = r.get("image").and_then(|u| u.as_str()) else {
            continue;
        };
        if url.is_empty() || !url.starts_with("https://") {
            continue;
        }
        if gif_only {
            let base = url.split('?').next().unwrap_or(url);
            if !base.to_ascii_lowercase().ends_with(".gif") {
                continue;
            }
        }
        let title = r
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        out.push(FoundImage {
            url: url.to_string(),
            title,
            source: "DuckDuckGo".to_string(),
        });
    }
    out
}

/// Lấy token `vqd` trong HTML DuckDuckGo (`vqd='4-123...'`). Không có
/// token thì i.js từ chối — trả None để caller báo lỗi rõ.
pub fn extract_vqd(html: &str) -> Option<String> {
    for pat in ["vqd='", "vqd=\""] {
        if let Some(i) = html.find(pat) {
            let rest = &html[i + pat.len()..];
            let quote = pat.chars().last().unwrap();
            if let Some(end) = rest.find(quote) {
                let tok = &rest[..end];
                if !tok.is_empty() && tok.len() < 64 {
                    return Some(tok.to_string());
                }
            }
        }
    }
    None
}

/// Quét URL ảnh Pinterest (`https://i.pinimg.com/...`) trong HTML trang
/// tìm kiếm. Không dùng regex (crate không có): tìm tiền tố rồi cắt tới
/// ký tự kết thúc (`"`, `\`, `'`, khoảng trắng, `<`).
pub fn parse_pinterest_urls(html: &str) -> Vec<String> {
    const PREFIX: &str = "https://i.pinimg.com/";
    let mut out: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find(PREFIX) {
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| c == '"' || c == '\\' || c == '\'' || c.is_whitespace() || c == '<')
            .unwrap_or(tail.len());
        let url = tail[..end].to_string();
        // Chỉ nhận URL ảnh (đuôi ảnh hoặc /originals/ không đuôi rõ).
        let base = url.split('?').next().unwrap_or(&url);
        let looks_image = base.ends_with(".jpg")
            || base.ends_with(".jpeg")
            || base.ends_with(".png")
            || base.ends_with(".webp")
            || base.contains("/originals/");
        if looks_image && !out.contains(&url) {
            out.push(url);
        }
        rest = &tail[end.min(tail.len())..];
    }
    out
}

/// Đổi URL ảnh Pinterest sang bản gốc: đoạn kích thước (`/236x/`,
/// `/474x/`, `/736x/`, …) → `/originals/`. Đã là `/originals/` thì giữ
/// nguyên. (Bản gốc = ORIGINAL, không phải HD/thumb.)
pub fn prefer_pin_original(url: &str) -> String {
    let mut parts: Vec<&str> = url.split('/').collect();
    for part in parts.iter_mut() {
        if part.len() >= 3
            && part[..part.len() - 1].chars().all(|c| c.is_ascii_digit())
            && part.ends_with('x')
        {
            *part = "originals";
        }
    }
    parts.join("/")
}

/// Parse Imgflip `get_memes`: `data.memes[].url` (ảnh gốc i.imgflip.com).
pub fn parse_imgflip_memes(v: &Value) -> Vec<FoundImage> {
    let mut out = Vec::new();
    let Some(memes) = v
        .get("data")
        .and_then(|d| d.get("memes"))
        .and_then(|m| m.as_array())
    else {
        return out;
    };
    for m in memes {
        let Some(url) = m.get("url").and_then(|u| u.as_str()) else {
            continue;
        };
        if url.is_empty() || !url.starts_with("https://") {
            continue;
        }
        out.push(FoundImage {
            url: url.to_string(),
            title: m
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string(),
            source: "Imgflip".to_string(),
        });
    }
    out
}

/// Parse meme-api.com/gimme: lấy preview lớn nhất, fallback `url`.
pub fn parse_meme_api(v: &Value) -> Option<FoundImage> {
    let url = v
        .get("preview")
        .and_then(|p| p.as_array())
        .and_then(|arr| arr.last())
        .and_then(|u| u.as_str())
        .or_else(|| v.get("url").and_then(|u| u.as_str()))?;
    if !url.starts_with("https://") {
        return None;
    }
    Some(FoundImage {
        url: url.to_string(),
        title: v
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        source: "meme-api".to_string(),
    })
}

// ---------------------------------------------------------------------------
// HTTP helper (riêng module này — giống media::http_get: timeout + cap)
// ---------------------------------------------------------------------------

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
            return Err(format!("nội dung quá lớn (>{}MB)", max_bytes / 1_048_576));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, ct, status))
}

async fn http_get_json(
    http: &reqwest::Client,
    url: &str,
    timeout_secs: u64,
    headers: &[(&str, &str)],
) -> Result<Value, String> {
    let (bytes, _, status) = http_get(http, url, timeout_secs, headers, 2 * 1024 * 1024).await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("JSON lỗi: {e}"))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_file(prefix: &str, ext: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "newcmd_{prefix}_{}_{n}.{ext}",
        std::process::id() + (nanos as u32 % 100000)
    ))
}

// ---------------------------------------------------------------------------
// Spec thẻ Canvas dùng chung (type "media-card" — renderer ở canvas)
// ---------------------------------------------------------------------------

/// Spec thẻ `media-card`: tiêu đề + phụ đề + ảnh (đường dẫn file local
/// đã tải về — renderer chỉ đọc file local, không tải URL) + nguồn +
/// chân trang. `image_path = None` → thẻ không ảnh (dùng cho /afk).
pub fn media_card_spec(
    title: &str,
    subtitle: &str,
    image_path: Option<&str>,
    source: &str,
    footer: &str,
) -> Value {
    let mut spec = json!({
        "type": "media-card",
        "title": title,
        "subtitle": subtitle,
        "source": source,
        "footer": footer,
    });
    if let Some(p) = image_path {
        spec["imagePath"] = json!(p);
    }
    spec
}

// ---------------------------------------------------------------------------
// Tìm kiếm mạng (mỗi hàm thử 1 nguồn; run_* xếp fallback)
// ---------------------------------------------------------------------------

async fn tenor_search(http: &reqwest::Client, query: &str) -> Result<Vec<FoundImage>, String> {
    let url = format!(
        "https://g.tenor.com/v1/search?q={}&key={}&limit=12&media_filter=gif&contentfilter=low",
        url_encode(query),
        TENOR_KEY
    );
    let v = http_get_json(http, &url, 10, &[("User-Agent", UA)]).await?;
    Ok(parse_tenor_results(&v))
}

async fn ddg_image_search(
    http: &reqwest::Client,
    query: &str,
    gif_only: bool,
) -> Result<Vec<FoundImage>, String> {
    let q = url_encode(query);
    let (html, _, status) = http_get(
        http,
        &format!("https://duckduckgo.com/?q={q}&iax=images&ia=images"),
        10,
        &[("User-Agent", UA)],
        2 * 1024 * 1024,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("DuckDuckGo trả HTTP {status}"));
    }
    let html = String::from_utf8_lossy(&html).into_owned();
    let Some(vqd) = extract_vqd(&html) else {
        return Err("DuckDuckGo không trả token tìm kiếm (vqd)".to_string());
    };
    let v = http_get_json(
        http,
        &format!("https://duckduckgo.com/i.js?l=us-en&o=json&q={q}&vqd={vqd}&f=,,,,,&p=1"),
        10,
        &[
            ("User-Agent", UA),
            ("Referer", "https://duckduckgo.com/"),
            ("Accept", "application/json"),
        ],
    )
    .await?;
    Ok(parse_ddg_results(&v, gif_only))
}

async fn pinterest_search(http: &reqwest::Client, query: &str) -> Result<Vec<String>, String> {
    let (html, _, status) = http_get(
        http,
        &format!(
            "https://www.pinterest.com/search/pins/?q={}",
            url_encode(query)
        ),
        10,
        &[
            ("User-Agent", UA),
            ("Accept-Language", "en-US,en;q=0.9"),
        ],
        4 * 1024 * 1024,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("Pinterest trả HTTP {status}"));
    }
    let html = String::from_utf8_lossy(&html).into_owned();
    let urls = parse_pinterest_urls(&html);
    if urls.is_empty() {
        return Err("Pinterest không trả ảnh nào".to_string());
    }
    Ok(urls)
}

async fn imgflip_memes(http: &reqwest::Client) -> Result<Vec<FoundImage>, String> {
    let v = http_get_json(
        http,
        "https://api.imgflip.com/get_memes",
        10,
        &[("User-Agent", UA)],
    )
    .await?;
    let memes = parse_imgflip_memes(&v);
    if memes.is_empty() {
        return Err("Imgflip không trả meme nào".to_string());
    }
    Ok(memes)
}

async fn meme_api_random(http: &reqwest::Client) -> Result<FoundImage, String> {
    let v = http_get_json(http, "https://meme-api.com/gimme", 10, &[("User-Agent", UA)]).await?;
    parse_meme_api(&v).ok_or_else(|| "meme-api không trả meme".to_string())
}

/// Tải ảnh/GIF về file tạm. Trả đường dẫn file; lỗi → text lỗi ngắn.
async fn download_to_temp(
    http: &reqwest::Client,
    url: &str,
    prefix: &str,
    max_bytes: u64,
) -> Result<PathBuf, String> {
    let (bytes, _, status) = http_get(
        http,
        url,
        15,
        &[
            ("User-Agent", UA),
            ("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8"),
        ],
        max_bytes,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("Nguồn ảnh trả HTTP {status}"));
    }
    if bytes.is_empty() {
        return Err("Nguồn ảnh trả về rỗng".to_string());
    }
    let ext = if is_gif_bytes(&bytes) {
        "gif"
    } else {
        crate::media::detect_image_ext(&bytes).ok_or_else(|| {
            "Nguồn không trả về ảnh JPEG, PNG hoặc WebP hợp lệ".to_string()
        })?
    };
    let path = temp_file(prefix, ext);
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// /gif — tìm GIF theo từ khóa, trả thẻ GIF động
// ---------------------------------------------------------------------------

pub async fn gif_run(http: &reqwest::Client, args: &[String]) -> MediaOutcome {
    let query = args.join(" ").trim().to_string();
    if query.is_empty() {
        return MediaOutcome::text(GIF_USAGE);
    }
    // Tenor trước, DuckDuckGo sau (cả 2 đều không cần key riêng).
    let mut found: Vec<FoundImage> = tenor_search(http, &query)
        .await
        .unwrap_or_default();
    if found.is_empty() {
        found = ddg_image_search(http, &format!("{query} gif"), true)
            .await
            .unwrap_or_default();
    }
    let Some(img) = pick_random(&found) else {
        return MediaOutcome::text(format!(
            "❌ Không tìm thấy GIF nào cho \"{query}\". Thử từ khóa khác nhé."
        ));
    };
    match download_to_temp(http, &img.url, "gif", 15 * 1024 * 1024).await {
        Ok(path) => {
            let title = if img.title.is_empty() {
                query.clone()
            } else {
                img.title.clone()
            };
            let spec = media_card_spec(
                &format!("GIF · {title}"),
                &format!("Từ khóa: {query}"),
                Some(&path.to_string_lossy()),
                &img.source,
                "Gõ /gif <từ khóa> để tìm GIF khác",
            );
            MediaOutcome::AnimatedCard {
                spec,
                gif_path: path,
            }
        }
        Err(e) => MediaOutcome::text(format!("❌ Không tải được GIF: {}", truncate(&e, 160))),
    }
}

// ---------------------------------------------------------------------------
// /pin — tìm ảnh Pinterest theo từ khóa, trả thẻ Canvas
// ---------------------------------------------------------------------------

pub async fn pin_run(http: &reqwest::Client, args: &[String]) -> MediaOutcome {
    let query = args.join(" ").trim().to_string();
    if query.is_empty() {
        return MediaOutcome::text(PIN_USAGE);
    }
    // Pinterest trước (ảnh i.pinimg.com thật), DuckDuckGo site: sau.
    let mut urls: Vec<String> = pinterest_search(http, &query).await.unwrap_or_default();
    if urls.is_empty() {
        if let Ok(found) =
            ddg_image_search(http, &format!("site:pinterest.com {query}"), false).await
        {
            urls = found
                .into_iter()
                .filter(|f| f.url.contains("pinimg.com"))
                .map(|f| f.url)
                .collect();
        }
    }
    // Ưu tiên bản gốc (ORIGINAL) trước khi tải.
    let urls: Vec<String> = urls.iter().map(|u| prefer_pin_original(u)).collect();
    let Some(url) = pick_random(&urls) else {
        return MediaOutcome::text(format!(
            "❌ Không tìm thấy ảnh Pinterest nào cho \"{query}\". Thử từ khóa khác nhé."
        ));
    };
    match download_to_temp(http, &url, "pin", 10 * 1024 * 1024).await {
        Ok(path) => {
            let spec = media_card_spec(
                &format!("Pinterest · {query}"),
                "Ảnh từ Pinterest",
                Some(&path.to_string_lossy()),
                "Pinterest",
                "Gõ /pin <từ khóa> để tìm ảnh khác",
            );
            MediaOutcome::Card { spec }
        }
        Err(e) => MediaOutcome::text(format!("❌ Không tải được ảnh: {}", truncate(&e, 160))),
    }
}

// ---------------------------------------------------------------------------
// /meme — ảnh meme ngẫu nhiên, trả thẻ Canvas
// ---------------------------------------------------------------------------

pub async fn meme_run(http: &reqwest::Client) -> MediaOutcome {
    let found: Vec<FoundImage> = imgflip_memes(http).await.unwrap_or_default();
    let mut picked: Option<FoundImage> = pick_random(&found);
    if picked.is_none() {
        if let Ok(m) = meme_api_random(http).await {
            picked = Some(m);
        }
    }
    let Some(img) = picked else {
        return MediaOutcome::text("❌ Không tải được meme lúc này. Thử lại sau nhé.");
    };
    // Imgflip trả URL gốc (i.imgflip.com) — đã là bản ORIGINAL.
    match download_to_temp(http, &img.url, "meme", 10 * 1024 * 1024).await {
        Ok(path) => {
            let title = if img.title.is_empty() {
                "Meme ngẫu nhiên".to_string()
            } else {
                img.title.clone()
            };
            let spec = media_card_spec(
                &format!("Meme · {title}"),
                "Meme ngẫu nhiên",
                Some(&path.to_string_lossy()),
                &img.source,
                "Gõ /meme để xem meme khác",
            );
            MediaOutcome::Card { spec }
        }
        Err(e) => MediaOutcome::text(format!("❌ Không tải được meme: {}", truncate(&e, 160))),
    }
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ---------------------------------------------------------------------------
// /afk — báo vắng mặt (chỉ admin bot). Logic thuần trên ThreadData;
// router lo phần đọc/ghi store + kiểm tra role + render thẻ.
// ---------------------------------------------------------------------------

/// Đặt AFK cho admin trong nhóm. Ghi đè trạng thái AFK cũ (nếu có).
pub fn afk_set(data: &mut ThreadData, uid: &str, name: &str, reason: &str) {
    data.afk = Some(AfkState {
        uid: uid.to_string(),
        name: if name.trim().is_empty() {
            uid.to_string()
        } else {
            name.trim().to_string()
        },
        reason: reason.trim().to_string(),
        since_ms: now_ms(),
    });
}

/// Gỡ AFK. Trả true nếu trước đó có người AFK.
pub fn afk_clear(data: &mut ThreadData) -> bool {
    let had = data.afk.is_some();
    data.afk = None;
    had
}

/// Admin đang AFK trong nhóm (nếu có).
pub fn afk_state(data: &ThreadData) -> Option<&AfkState> {
    data.afk.as_ref()
}

/// Tin nhắn có tag admin đang AFK không — trả trạng thái AFK đó để
/// router báo. Chỉ khớp mention theo UID (tag gõ tay không kèm mention
/// thì Zalo không gửi mentions, bot không thấy — xem giới hạn ở đầu file).
pub fn afk_mentioned<'a>(data: &'a ThreadData, mentions: &[Mention]) -> Option<&'a AfkState> {
    let st = data.afk.as_ref()?;
    if mentions.iter().any(|m| m.uid == st.uid) {
        Some(st)
    } else {
        None
    }
}

/// Người gửi có phải admin đang AFK không (tin thường của họ sẽ gỡ AFK).
pub fn afk_is_sender(data: &ThreadData, uid: &str) -> bool {
    data.afk.as_ref().is_some_and(|st| st.uid == uid)
}

/// Spec thẻ AFK (không ảnh): `mode` = "set" (vừa đặt), "notify" (ai đó
/// tag admin AFK), "back" (đã quay lại), "none" (không ai AFK).
pub fn afk_card_spec(st: Option<&AfkState>, mode: &str) -> Value {
    match (mode, st) {
        (_, Some(s)) => {
            let (badge, title) = match mode {
                "notify" => ("AFK · ĐANG VẮNG MẶT", format!("{} đang AFK", s.name)),
                "back" => ("AFK · ĐÃ QUAY LẠI", format!("{} đã quay lại", s.name)),
                _ => ("AFK · ĐANG VẮNG MẶT", format!("{} đã bật AFK", s.name)),
            };
            let reason = if s.reason.is_empty() {
                "Không ghi lý do.".to_string()
            } else {
                format!("Lý do: {}", s.reason)
            };
            media_card_spec(
                &title,
                &reason,
                None,
                badge,
                &format!("AFK từ {}", fmt_hcm_time(s.since_ms)),
            )
        }
        _ => media_card_spec(
            "Không ai đang AFK",
            "Gõ /afk [lý do] để bật chế độ vắng mặt (chỉ admin bot).",
            None,
            "AFK",
            AFK_USAGE,
        ),
    }
}

/// Xử lý args của /afk trên ThreadData đã đọc. Trả (spec thẻ, có đổi
/// trạng thái AFK không — true thì router ghi lại store).
/// - `off` → gỡ (chỉ khi đang có AFK; không có thì thẻ "không ai AFK").
/// - rỗng + đang AFK → xem lại thẻ AFK hiện tại (không đổi trạng thái).
/// - rỗng + chưa AFK → thẻ hướng dẫn.
/// - có lý do → đặt AFK cho người gọi.
pub fn afk_handle(data: &mut ThreadData, uid: &str, name: &str, args: &[String]) -> (Value, bool) {
    let rest = args.join(" ").trim().to_string();
    if rest.eq_ignore_ascii_case("off") {
        if afk_clear(data) {
            let st = AfkState {
                uid: uid.to_string(),
                name: if name.trim().is_empty() {
                    uid.to_string()
                } else {
                    name.trim().to_string()
                },
                reason: String::new(),
                since_ms: now_ms(),
            };
            return (afk_card_spec(Some(&st), "back"), true);
        }
        return (afk_card_spec(None, "none"), false);
    }
    if rest.is_empty() {
        if let Some(st) = data.afk.clone() {
            return (afk_card_spec(Some(&st), "set"), false);
        }
        return (afk_card_spec(None, "none"), false);
    }
    afk_set(data, uid, name, &rest);
    let st = data.afk.clone().unwrap();
    (afk_card_spec(Some(&st), "set"), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tenor_parse_lay_gif_goc_bo_tinygif() {
        let v = json!({"results": [
            {"title": "mèo cute", "media_formats": {"gif": {"url": "https://media.tenor.com/abc.gif"}, "tinygif": {"url": "https://media.tenor.com/tiny.gif"}}},
            {"title": "không gif", "media_formats": {"tinygif": {"url": "https://media.tenor.com/t.gif"}}},
            {"title": "rác", "media_formats": {"gif": {"url": "http://x/y.gif"}}}
        ]});
        let out = parse_tenor_results(&v);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].url, "https://media.tenor.com/abc.gif");
        assert_eq!(out[0].title, "mèo cute");
        assert_eq!(out[0].source, "Tenor");
    }

    #[test]
    fn ddg_parse_loc_gif_khi_can() {
        let v = json!({"results": [
            {"image": "https://a.com/x.gif", "title": "gif 1"},
            {"image": "https://a.com/y.jpg", "title": "jpg"},
            {"image": "https://a.com/z.gif?x=1", "title": "gif 2"}
        ]});
        assert_eq!(parse_ddg_results(&v, true).len(), 2);
        assert_eq!(parse_ddg_results(&v, false).len(), 3);
        assert!(parse_ddg_results(&json!({}), false).is_empty());
    }

    #[test]
    fn vqd_trich_dung_ca_2_dang_quote() {
        assert_eq!(
            extract_vqd("... vqd='4-1234567890' ...").as_deref(),
            Some("4-1234567890")
        );
        assert_eq!(
            extract_vqd("... vqd=\"4-abcdef\" ...").as_deref(),
            Some("4-abcdef")
        );
        assert!(extract_vqd("không có token").is_none());
    }

    #[test]
    fn pinterest_quet_url_va_bo_trung() {
        let html = r#"{"images":[{"url":"https://i.pinimg.com/736x/aa/bb/cc.jpg"},{"url":"https://i.pinimg.com/236x/aa/bb/cc.jpg"}]} "https://i.pinimg.com/originals/dd/ee/ff.png" https://example.com/x.jpg"#;
        let urls = parse_pinterest_urls(html);
        assert_eq!(urls.len(), 3);
        assert!(urls[0].contains("736x"));
        assert!(urls.iter().any(|u| u.contains("originals")));
    }

    #[test]
    fn pin_original_doi_kich_thuoc_giu_originals() {
        assert_eq!(
            prefer_pin_original("https://i.pinimg.com/736x/aa/bb.jpg"),
            "https://i.pinimg.com/originals/aa/bb.jpg"
        );
        assert_eq!(
            prefer_pin_original("https://i.pinimg.com/236x/aa/bb.jpg"),
            "https://i.pinimg.com/originals/aa/bb.jpg"
        );
        assert_eq!(
            prefer_pin_original("https://i.pinimg.com/originals/aa/bb.jpg"),
            "https://i.pinimg.com/originals/aa/bb.jpg"
        );
    }

    #[test]
    fn imgflip_va_meme_api_parse_dung() {
        let v = json!({"success": true, "data": {"memes": [
            {"id": "1", "name": "Drake", "url": "https://i.imgflip.com/1.jpg"},
            {"id": "2", "name": "X", "url": ""}
        ]}});
        let out = parse_imgflip_memes(&v);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "Drake");
        let v = json!({"title": "meme hay", "url": "https://i.redd.it/x.jpg", "preview": ["https://preview.redd.it/a.jpg?width=108", "https://preview.redd.it/a.jpg?width=640"]});
        let m = parse_meme_api(&v).unwrap();
        assert!(m.url.contains("width=640"));
        assert_eq!(m.title, "meme hay");
    }

    #[test]
    fn gif_magic_nhan_dung() {
        assert!(is_gif_bytes(b"GIF89a...."));
        assert!(is_gif_bytes(b"GIF87a...."));
        assert!(!is_gif_bytes(b"\x89PNG...."));
        assert!(!is_gif_bytes(b"GIF8"));
    }

    #[test]
    fn hcm_time_doi_dung() {
        // 2026-11-27 00:00:00 UTC = 07:00 27/11 giờ HCM.
        assert_eq!(fmt_hcm_time(1795737600000), "07:00 27/11/2026");
    }

    #[test]
    fn url_encode_giu_ky_tu_an_toan() {
        assert_eq!(url_encode("mèo cute"), "m%C3%A8o%20cute");
        assert_eq!(url_encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn media_card_spec_du_truong() {
        let spec = media_card_spec("T", "S", Some("/tmp/x.jpg"), "Pinterest", "F");
        assert_eq!(spec["type"], "media-card");
        assert_eq!(spec["imagePath"], "/tmp/x.jpg");
        let spec = media_card_spec("T", "S", None, "AFK", "F");
        assert!(spec.get("imagePath").is_none());
    }

    #[test]
    fn afk_set_clear_mention_day_du() {
        let mut data = ThreadData::default();
        assert!(afk_state(&data).is_none());
        afk_set(&mut data, "418", "Quang", "đang bận họp");
        let st = afk_state(&data).unwrap();
        assert_eq!(st.uid, "418");
        assert_eq!(st.reason, "đang bận họp");
        assert!(afk_is_sender(&data, "418"));
        assert!(!afk_is_sender(&data, "999"));
        // Tag đúng uid → báo; tag người khác → im.
        let mentions = vec![Mention {
            uid: "999".into(),
            name: "Khác".into(),
            pos: 0,
            len: 3,
        }];
        assert!(afk_mentioned(&data, &mentions).is_none());
        let mentions = vec![Mention {
            uid: "418".into(),
            name: "Quang".into(),
            pos: 0,
            len: 3,
        }];
        assert!(afk_mentioned(&data, &mentions).is_some());
        assert!(afk_clear(&mut data));
        assert!(afk_state(&data).is_none());
        assert!(!afk_clear(&mut data));
    }

    #[test]
    fn afk_handle_off_dat_xem_dung() {
        let mut data = ThreadData::default();
        // Chưa AFK: /afk off → thẻ "không ai AFK", không đổi store.
        let (spec, changed) = afk_handle(&mut data, "418", "Quang", &["off".to_string()]);
        assert!(!changed);
        assert!(spec["title"].as_str().unwrap().contains("Không ai"));
        // Đặt AFK có lý do.
        let (spec, changed) = afk_handle(
            &mut data,
            "418",
            "Quang",
            &["đang".to_string(), "bận".to_string()],
        );
        assert!(changed);
        assert!(spec["subtitle"].as_str().unwrap().contains("đang bận"));
        assert_eq!(afk_state(&data).unwrap().reason, "đang bận");
        // Gõ /afk trần khi đang AFK → xem lại, không đổi store.
        let (_, changed) = afk_handle(&mut data, "418", "Quang", &[]);
        assert!(!changed);
        // /afk off → gỡ.
        let (spec, changed) = afk_handle(&mut data, "418", "Quang", &["off".to_string()]);
        assert!(changed);
        assert!(spec["title"].as_str().unwrap().contains("quay lại"));
        assert!(afk_state(&data).is_none());
    }

    #[test]
    fn afk_card_spec_khong_anh_nhung_du_chu() {
        let st = AfkState {
            uid: "418".into(),
            name: "Quang".into(),
            reason: "họp".into(),
            since_ms: 1795737600000,
        };
        let spec = afk_card_spec(Some(&st), "notify");
        assert_eq!(spec["type"], "media-card");
        assert!(spec["title"].as_str().unwrap().contains("Quang"));
        assert!(spec["subtitle"].as_str().unwrap().contains("họp"));
        assert!(spec["footer"].as_str().unwrap().contains("07:00 27/11/2026"));
    }
}
