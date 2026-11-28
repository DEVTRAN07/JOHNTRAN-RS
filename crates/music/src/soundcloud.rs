// Port từ core/music/soundcloud.js (bản JS cũ, commit cha của 2fa8d2f).
// Giữ nguyên hành vi: tự lấy client_id từ trang chủ SoundCloud,
// gọi api-v2.soundcloud.com, sắp xếp theo độ phổ biến (plays + likes*3).
// Không thêm dependency mới: chỉ dùng reqwest / serde_json / tokio đã có sẵn.

use crate::{MusicError, Track};
use serde_json::Value;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const API_BASE: &str = "https://api-v2.soundcloud.com";
const HOME_URL: &str = "https://soundcloud.com/";
const WIDGET_URL: &str = "https://w.soundcloud.com/player/api.js";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

static CACHED_CLIENT_ID: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static NEGATIVE_UNTIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

/// Đường dẫn ffmpeg — tôn trọng `FFMPEG_PATH` như `commands::media`
/// (máy user có thể đặt ffmpeg-static / brew ffmpeg ngoài PATH).
fn ffmpeg_bin() -> String {
    std::env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string())
}

fn cached_client_id() -> Option<String> {
    let lock = CACHED_CLIENT_ID.get_or_init(|| Mutex::new(None));
    lock.lock().ok()?.clone()
}

fn set_cached_client_id(id: &str) {
    let lock = CACHED_CLIENT_ID.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = lock.lock() {
        *g = Some(id.to_string());
    }
    let neg = NEGATIVE_UNTIL.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = neg.lock() {
        *g = None;
    }
}

fn clear_cached_client_id() {
    let lock = CACHED_CLIENT_ID.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = lock.lock() {
        *g = None;
    }
    let neg = NEGATIVE_UNTIL.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = neg.lock() {
        *g = None;
    }
}

fn is_negative() -> bool {
    let lock = NEGATIVE_UNTIL.get_or_init(|| Mutex::new(None));
    match lock.lock() {
        Ok(g) => match *g {
            Some(t) => Instant::now() < t,
            None => false,
        },
        Err(_) => false,
    }
}

fn set_negative() {
    let lock = NEGATIVE_UNTIL.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = lock.lock() {
        *g = Some(Instant::now() + Duration::from_secs(5 * 60));
    }
}

fn configured_client_id() -> Option<String> {
    for key in [
        "SOUNDCLOUD_CLIENT_ID",
        "MUSIC_SOUNDCLOUD_CLIENT_ID",
        "JT_MUSIC_SOUNDCLOUD_CLIENT_ID",
        "JT_SOUNDCLOUD_CLIENT_ID",
    ] {
        if let Ok(v) = std::env::var(key) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn extract_from_pos(text: &str, start: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        // Bỏ qua ký tự không phải alphanum.
        while i < bytes.len() && !bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let run_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let run_len = i - run_start;
        if run_len == 32 {
            return Some(text[run_start..i].to_string());
        }
        // Nếu run dài hơn 32 mà bắt đầu ngay sau client_id thì vẫn có thể là client_id
        // bị dính thêm ký tự khác — chỉ lấy đúng 32 ký tự đầu khi run_len > 32
        // và ký tự trước run là một trong = : " '.
        if run_len > 32 && run_start > 0 {
            let prev = bytes[run_start - 1] as char;
            if prev == '=' || prev == ':' || prev == '"' || prev == '\'' {
                return Some(text[run_start..run_start + 32].to_string());
            }
        }
        if run_len == 0 {
            break;
        }
    }
    None
}

pub fn extract_all_client_ids(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if text.is_empty() {
        return out;
    }
    for needle in ["client_id", "clientId"] {
        let mut search_from = 0;
        while let Some(pos) = text[search_from..].find(needle) {
            let abs = search_from + pos;
            if let Some(id) = extract_from_pos(text, abs + needle.len()) {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            search_from = abs + needle.len();
        }
    }
    out
}

pub fn extract_client_id(text: &str) -> Option<String> {
    extract_all_client_ids(text).into_iter().next()
}

fn script_urls_from_html(html: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(idx) = html[pos..].find("<script") {
        let start = pos + idx;
        // Tìm src= trong thẻ script này (trước dấu >).
        let tag_end = html[start..].find('>').map(|i| start + i).unwrap_or(html.len());
        let tag = &html[start..tag_end];
        if let Some(src_pos) = tag.find("src=") {
            let after = &tag[src_pos + 4..];
            let after = after.trim_start();
            if let Some(q) = after.chars().next() {
                if q == '"' || q == '\'' {
                    let rest = &after[1..];
                    if let Some(end) = rest.find(q) {
                        let src = &rest[..end];
                        if !src.is_empty() && src.contains(".js") {
                            let full = if src.starts_with("//") {
                                format!("https:{src}")
                            } else if src.starts_with('/') && !src.starts_with("//") {
                                format!("https://soundcloud.com{src}")
                            } else if src.starts_with("http") {
                                src.to_string()
                            } else {
                                String::new()
                            };
                            if !full.is_empty()
                                && (full.contains("sndcdn.com") || full.contains("soundcloud.com"))
                            {
                                urls.push(full);
                            }
                        }
                    }
                }
            }
        }
        pos = tag_end + 1;
        if pos >= html.len() {
            break;
        }
    }
    // Dedup, ưu tiên sndcdn /assets/ trước (bundle chính chứa client_id).
    let mut seen: Vec<String> = Vec::new();
    for u in urls {
        if !seen.contains(&u) {
            seen.push(u);
        }
    }
    seen.sort_by_key(|u| {
        if u.contains("sndcdn.com/assets/") {
            0
        } else if u.contains("sndcdn") {
            1
        } else {
            2
        }
    });
    seen
}

async fn discover_client_id_candidates(client: &reqwest::Client) -> Result<Vec<String>, MusicError> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(id) = configured_client_id() {
        candidates.push(id);
    }
    if let Some(id) = cached_client_id() {
        if !candidates.contains(&id) {
            candidates.push(id);
        }
    }
    if !candidates.is_empty() {
        return Ok(candidates);
    }
    if is_negative() {
        return Err(MusicError::NotAvailable(
            "Dịch vụ SoundCloud tạm thời không khả dụng (không lấy được client_id), vui lòng thử lại sau hoặc đặt SOUNDCLOUD_CLIENT_ID.".to_string(),
        ));
    }

    let home = client
        .get(HOME_URL)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| {
            MusicError::NotAvailable(format!(
                "Không kết nối được trang chủ SoundCloud để lấy client_id: {e}"
            ))
        })?;
    if home.status().as_u16() >= 400 {
        return Err(MusicError::NotAvailable(format!(
            "Trang chủ SoundCloud trả về lỗi {} khi lấy client_id.",
            home.status().as_u16()
        )));
    }
    let html = home.text().await.map_err(|e| {
        MusicError::NetworkError(format!("Không đọc được trang chủ SoundCloud: {e}"))
    })?;

    for id in extract_all_client_ids(&html) {
        if !candidates.contains(&id) {
            candidates.push(id);
        }
    }

    // Tải 15 bundle JS SONG SONG (JoinSet) thay vì nối tiếp: mỗi bundle
    // timeout 5s nên bản nối tiếp cũ tốn tới ~10s+ ở lần search đầu
    // sau restart (log live 19:04: search 9993ms) — song song thì chỉ
    // còn bằng bundle chậm nhất. Kết quả gom giống hệt bản nối tiếp
    // (cùng tập URL, cùng thứ tự ưu tiên qua `candidates.contains`).
    let script_urls = script_urls_from_html(&html);
    let mut fetch_set = tokio::task::JoinSet::new();
    for url in script_urls.iter().take(15) {
        let client = client.clone();
        let url = url.clone();
        fetch_set.spawn(async move {
            let resp = client
                .get(&url)
                .header("User-Agent", UA)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .ok()?;
            let js = resp.text().await.ok()?;
            Some((url, js))
        });
    }
    while let Some(joined) = fetch_set.join_next().await {
        if let Ok(Some((url, js))) = joined {
            for id in extract_all_client_ids(&js)
                .into_iter()
                .chain(extract_all_client_ids(&url))
            {
                if !candidates.contains(&id) {
                    candidates.push(id);
                }
            }
        }
    }

    // Fallback: widget API script.
    if let Ok(resp) = client
        .get(WIDGET_URL)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(15))
        .send()
        .await
    {
        if let Ok(js) = resp.text().await {
            for id in extract_all_client_ids(&js) {
                if !candidates.contains(&id) {
                    candidates.push(id);
                }
            }
        }
    }

    if candidates.is_empty() {
        set_negative();
        return Err(MusicError::NotAvailable(
            "Không tìm thấy client_id của SoundCloud (trang web đã thay đổi cấu trúc). Thử đặt SOUNDCLOUD_CLIENT_ID trong env.".to_string(),
        ));
    }
    Ok(candidates)
}

async fn discover_client_id(client: &reqwest::Client) -> Result<String, MusicError> {
    let candidates = discover_client_id_candidates(client).await?;
    let first = candidates[0].clone();
    set_cached_client_id(&first);
    Ok(first)
}

/// Làm ấm cache `client_id` SoundCloud ở nền khi bot khởi động: lần
/// search /scl đầu tiên sau restart phải trả chi phí discovery (tải
/// trang chủ + 15 bundle JS, tới ~10s trên log live 19:04) — warmup
/// ở boot để search đầu chỉ còn 1 lần gọi API. Best-effort: lỗi/mất
/// mạng thì thôi, search đầu sẽ tự discovery lại. Giới hạn 30s để
/// task nền không treo mãi.
pub async fn warmup_client_id(client: &reqwest::Client) {
    match tokio::time::timeout(Duration::from_secs(30), discover_client_id(client)).await {
        Ok(Ok(_)) => println!("[scl] warmup client_id xong"),
        _ => println!("[scl] warmup client_id chưa được (search đầu sẽ tự lấy)"),
    }
}

async fn api_get(
    client: &reqwest::Client,
    path: &str,
    params: &[(&str, String)],
) -> Result<Value, MusicError> {
    let mut tried: Vec<String> = Vec::new();
    let mut candidates = discover_client_id_candidates(client).await?;
    let mut refreshed = false;

    loop {
        let next_id = candidates
            .iter()
            .find(|id| !tried.contains(id))
            .cloned();
        let client_id = match next_id {
            Some(id) => id,
            None if !refreshed => {
                refreshed = true;
                clear_cached_client_id();
                candidates = discover_client_id_candidates(client).await?;
                match candidates.iter().find(|id| !tried.contains(id)).cloned() {
                    Some(id) => id,
                    None => break,
                }
            }
            None => break,
        };
        tried.push(client_id.clone());

        let mut url = format!("{API_BASE}{path}?");
        let mut first = true;
        for (k, v) in params {
            if !first {
                url.push('&');
            }
            first = false;
            url.push_str(&format!("{}={}", k, urlencoding(v)));
        }
        if !first {
            url.push('&');
        }
        url.push_str(&format!("client_id={}", urlencoding(&client_id)));

        let resp = client
            .get(&url)
            .header("Accept", "application/json")
            .header("User-Agent", UA)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| MusicError::NetworkError(format!("SoundCloud request lỗi: {e}")))?;

        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| {
            MusicError::ParseError(format!("Không đọc được phản hồi SoundCloud: {e}"))
        })?;
        let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);

        if status == 401 || status == 403 {
            clear_cached_client_id();
            continue;
        }
        if status >= 400 {
            let msg = data
                .get("errors")
                .and_then(|e| e.as_array())
                .and_then(|a| a.first())
                .and_then(|e| e.get("error_message"))
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    data.get("message")
                        .and_then(|m| m.as_str())
                        .map(|s| s.to_string())
                })
                .or_else(|| {
                    data.get("error")
                        .and_then(|m| m.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_else(|| format!("SoundCloud API lỗi {status}"));
            if status == 429 {
                return Err(MusicError::NotAvailable(msg));
            }
            return Err(MusicError::NetworkError(msg));
        }
        if let Some(errors) = data.get("errors").and_then(|e| e.as_array()) {
            if !errors.is_empty() {
                let msg = errors[0]
                    .get("error_message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("Lỗi SoundCloud API")
                    .to_string();
                return Err(MusicError::NotAvailable(msg));
            }
        }
        set_cached_client_id(&client_id);
        return Ok(data);
    }
    Err(MusicError::NotAvailable(
        "SoundCloud API trả về 401/403 (client_id không hợp lệ). Hãy đặt SOUNDCLOUD_CLIENT_ID trong env hoặc thử lại sau.".to_string(),
    ))
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn as_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn as_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn to_track(item: &Value) -> Track {
    let id_val = item.get("id");
    let id = match id_val {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let title = as_str(item.get("title"));
    let title = if title.trim().is_empty() {
        "Không rõ".to_string()
    } else {
        title.trim().to_string()
    };
    let artist = item
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .to_string();
    let artist = if artist.trim().is_empty() {
        "Không rõ".to_string()
    } else {
        artist.trim().to_string()
    };
    let duration_ms = as_i64(item.get("duration")).max(0);
    let full_ms = as_i64(item.get("full_duration")).max(0);
    let duration = ((if duration_ms > 0 { duration_ms } else { full_ms }) / 1000).max(0);
    let thumb_raw = as_str(item.get("artwork_url"));
    let thumbnail = if thumb_raw.is_empty() {
        None
    } else {
        Some(thumb_raw.replace("-large.", "-t500x500."))
    };
    let preview_url = item
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(|t| t.as_array())
        .and_then(|list| {
            list.iter().find(|t| {
                t.get("format")
                    .and_then(|f| f.get("protocol"))
                    .and_then(|p| p.as_str())
                    == Some("hls")
            })
        })
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());

    Track {
        id,
        title,
        artist,
        duration,
        thumbnail,
        source: "SoundCloud".to_string(),
        source_url: {
            let s = as_str(item.get("permalink_url"));
            if s.is_empty() { None } else { Some(s) }
        },
        plays: as_i64(item.get("playback_count")),
        likes: {
            let l = as_i64(item.get("likes_count"));
            if l != 0 {
                l
            } else {
                as_i64(item.get("favoritings_count"))
            }
        },
        preview_url,
    }
}

fn popularity(item: &Value) -> i64 {
    let plays = as_i64(item.get("playback_count"));
    let likes = {
        let l = as_i64(item.get("likes_count"));
        if l != 0 {
            l
        } else {
            as_i64(item.get("favoritings_count"))
        }
    };
    plays + likes * 3
}

pub async fn search(
    client: &reqwest::Client,
    query: &str,
    limit: Option<i64>,
) -> Result<Vec<Track>, MusicError> {
    let wanted = limit.unwrap_or(20).max(20);
    let fetch_limit = wanted.max(40);
    let data = api_get(
        client,
        "/search/tracks",
        &[
            ("q", query.to_string()),
            ("limit", fetch_limit.to_string()),
        ],
    )
    .await?;
    let mut collection: Vec<Value> = data
        .get("collection")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    collection.retain(|item| {
        let has_id = item.get("id").is_some();
        let policy = item
            .get("policy")
            .and_then(|p| p.as_str())
            .unwrap_or("");
        has_id && !policy.contains("BLOCK")
    });
    collection.sort_by_key(|item| std::cmp::Reverse(popularity(item)));
    collection.truncate(wanted as usize);
    Ok(collection.iter().map(to_track).collect())
}

fn pick_transcoding(transcodings: &[Value]) -> Option<(Value, &'static str)> {
    let progressive = transcodings.iter().find(|t| {
        t.get("format")
            .and_then(|f| f.get("protocol"))
            .and_then(|p| p.as_str())
            == Some("progressive")
    });
    if let Some(t) = progressive {
        return Some((t.clone(), "progressive"));
    }
    let hls_aac = transcodings.iter().find(|t| {
        let proto = t
            .get("format")
            .and_then(|f| f.get("protocol"))
            .and_then(|p| p.as_str())
            == Some("hls");
        if !proto {
            return false;
        }
        let mime = t
            .get("format")
            .and_then(|f| f.get("mime_type"))
            .and_then(|m| m.as_str())
            .unwrap_or("");
        let preset = t.get("preset").and_then(|p| p.as_str()).unwrap_or("");
        mime.to_lowercase().contains("aac") || preset.to_lowercase().contains("aac")
    });
    if let Some(t) = hls_aac {
        return Some((t.clone(), "hls"));
    }
    let hls_any = transcodings.iter().find(|t| {
        t.get("format")
            .and_then(|f| f.get("protocol"))
            .and_then(|p| p.as_str())
            == Some("hls")
    });
    if let Some(t) = hls_any {
        return Some((t.clone(), "hls"));
    }
    None
}

async fn resolve_transcoding_url(
    client: &reqwest::Client,
    transcoding_url: &str,
    client_id: &str,
) -> Result<String, MusicError> {
    let mut id = client_id.to_string();
    for attempt in 0..2 {
        let sep = if transcoding_url.contains('?') { '&' } else { '?' };
        let url = format!("{transcoding_url}{sep}client_id={}", urlencoding(&id));
        let resp = client
            .get(&url)
            .header("User-Agent", UA)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| {
                MusicError::NotAvailable(format!("Không lấy được link stream từ SoundCloud: {e}"))
            })?;
        let status = resp.status().as_u16();
        if (status == 401 || status == 403) && attempt == 0 {
            clear_cached_client_id();
            if let Ok(fresh) = discover_client_id(client).await {
                id = fresh;
                continue;
            }
        }
        if status >= 400 {
            return Err(MusicError::NotAvailable(format!(
                "Không lấy được link stream từ SoundCloud (HTTP {status})"
            )));
        }
        let data: Value = resp.json().await.map_err(|e| {
            MusicError::NotAvailable(format!("Không lấy được link stream từ SoundCloud: {e}"))
        })?;
        if let Some(u) = data
            .get("url")
            .and_then(|u| u.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
        {
            return Ok(u);
        }
    }
    Err(MusicError::NotAvailable(
        "Không lấy được link stream từ SoundCloud".to_string(),
    ))
}

pub async fn resolve(
    client: &reqwest::Client,
    track: &Track,
) -> Result<String, MusicError> {
    let data = api_get(
        client,
        &format!("/tracks/{}", urlencoding(&track.id)),
        &[],
    )
    .await?;
    let client_id = discover_client_id(client).await?;
    let transcodings: Vec<Value> = data
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    let (picked, protocol) = pick_transcoding(&transcodings).ok_or_else(|| {
        MusicError::NotAvailable(
            "Bài hát này không có bản tải xuống (có thể là Go+ hoặc bị giới hạn vùng/bản quyền)"
                .to_string(),
        )
    })?;
    let transcoding_url = picked
        .get("url")
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .to_string();
    match resolve_transcoding_url(client, &transcoding_url, &client_id).await {
        Ok(url) => Ok(url),
        Err(e) => {
            if protocol == "progressive" {
                // Fallback sang HLS như bản JS.
                let hls = transcodings.iter().find(|t| {
                    t.get("format")
                        .and_then(|f| f.get("protocol"))
                        .and_then(|p| p.as_str())
                        == Some("hls")
                });
                if let Some(h) = hls {
                    if let Some(u) = h.get("url").and_then(|x| x.as_str()) {
                        if let Ok(url) =
                            resolve_transcoding_url(client, u, &client_id).await
                        {
                            return Ok(url);
                        }
                    }
                }
            }
            Err(e)
        }
    }
}

pub async fn download_to_file(
    client: &reqwest::Client,
    stream_url: &str,
    extension: &str,
    fallback_url: &str,
    quality: Option<i64>,
) -> Result<String, MusicError> {
    if stream_url.trim().is_empty() {
        if fallback_url.trim().is_empty() {
            return Err(MusicError::NotAvailable(
                "Không có link stream để tải.".to_string(),
            ));
        }
        return Err(MusicError::NotAvailable(format!(
            "Không có link stream, thử fallback URL: {fallback_url}"
        )));
    }
    let ext = if extension.trim().is_empty() {
        "mp3"
    } else {
        extension.trim()
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "johntran-scl-{}-{}.{}",
        std::process::id(),
        now_ms,
        ext
    ));
    let path_str = path.to_string_lossy().to_string();

    let is_hls = stream_url.contains("m3u8") || stream_url.contains("/hls/");
    if is_hls {
        // HLS cần ffmpeg để chuyển thành mp3, như bản JS dùng ffmpeg-static/system ffmpeg.
        let bitrate = if quality == Some(320) { "320k" } else { "128k" };
        let ffmpeg_check = tokio::process::Command::new(ffmpeg_bin())
            .arg("-version")
            .output()
            .await;
        if ffmpeg_check.is_err() {
            return Err(MusicError::NotAvailable(
                "Không tìm thấy ffmpeg để xử lý stream HLS.".to_string(),
            ));
        }
        let run = tokio::time::timeout(
            Duration::from_secs(90),
            tokio::process::Command::new(ffmpeg_bin())
                .args([
                    "-nostdin",
                    "-y",
                    "-reconnect",
                    "1",
                    "-reconnect_streamed",
                    "1",
                    "-reconnect_delay_max",
                    "5",
                    "-protocol_whitelist",
                    "file,http,https,tcp,tls,crypto",
                    "-allowed_extensions",
                    "ALL",
                    "-i",
                    stream_url,
                    "-vn",
                    "-acodec",
                    "libmp3lame",
                    "-b:a",
                    bitrate,
                    "-f",
                    "mp3",
                    &path_str,
                ])
                .output(),
        )
        .await;
        match run {
            Ok(Ok(out)) if out.status.success() => {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if size < 1024 {
                    return Err(MusicError::NetworkError(
                        "ffmpeg hoàn tất nhưng file output không hợp lệ.".to_string(),
                    ));
                }
                return Ok(path_str);
            }
            Ok(Ok(out)) => {
                let err = String::from_utf8_lossy(&out.stderr).to_string();
                return Err(MusicError::NetworkError(format!(
                    "ffmpeg lỗi: {}",
                    err.lines().last().unwrap_or("unknown")
                )));
            }
            Ok(Err(e)) => {
                return Err(MusicError::NetworkError(format!("Lỗi chạy ffmpeg: {e}")));
            }
            Err(_) => {
                return Err(MusicError::NetworkError(
                    "ffmpeg timeout sau 90s.".to_string(),
                ));
            }
        }
    }

    // Progressive / file trực tiếp: tải bằng reqwest.
    let resp = client
        .get(stream_url)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(90))
        .send()
        .await
        .map_err(|e| MusicError::NetworkError(format!("Tải stream lỗi: {e}")))?;
    if !resp.status().is_success() {
        return Err(MusicError::NetworkError(format!(
            "Tải stream lỗi HTTP {}",
            resp.status().as_u16()
        )));
    }
    let bytes = resp.bytes().await.map_err(|e| {
        MusicError::NetworkError(format!("Đọc stream lỗi: {e}"))
    })?;
    if bytes.len() < 1024 {
        return Err(MusicError::NetworkError(
            "File tải về quá nhỏ / không hợp lệ.".to_string(),
        ));
    }
    tokio::fs::write(&path, &bytes).await.map_err(|e| {
        MusicError::NetworkError(format!("Ghi file lỗi: {e}"))
    })?;
    Ok(path_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ffmpeg_bin tôn trọng FFMPEG_PATH (như commands::media), mặc
    /// định là "ffmpeg" — HLS và mp3_to_aac dùng chung một đường dẫn.
    #[test]
    fn ffmpeg_bin_ton_trong_ffmpeg_path() {
        let prev = std::env::var("FFMPEG_PATH").ok();
        std::env::set_var("FFMPEG_PATH", "/opt/ffmpeg-static/ffmpeg");
        assert_eq!(ffmpeg_bin(), "/opt/ffmpeg-static/ffmpeg");
        match prev {
            Some(v) => std::env::set_var("FFMPEG_PATH", v),
            None => std::env::remove_var("FFMPEG_PATH"),
        }
        assert_eq!(ffmpeg_bin(), "ffmpeg");
    }

    /// Discovery dùng `client_id` đã cache thì không chạm mạng: warmup
    /// ở boot xong, search /scl đầu tiên không phải tải lại trang chủ
    /// + bundle JS. (Khôi phục cache cũ sau test để không ảnh hưởng
    /// test khác trong cùng process.)
    #[tokio::test]
    async fn discovery_dung_client_id_da_cache_khong_cham_mang() {
        let prev = cached_client_id();
        set_cached_client_id("test-client-id-123");
        let client = reqwest::Client::new();
        let candidates = discover_client_id_candidates(&client)
            .await
            .expect("có cache thì discovery không lỗi");
        assert!(
            candidates.contains(&"test-client-id-123".to_string()),
            "candidates phải chứa id đã cache, thực tế: {candidates:?}"
        );
        match prev {
            Some(v) => set_cached_client_id(&v),
            None => clear_cached_client_id(),
        }
    }
}
