// Port từ core/music/soundcloud.js (bản JS cũ, commit cha của 2fa8d2f).
// Giữ nguyên hành vi: tự lấy client_id từ trang chủ SoundCloud,
// gọi api-v2.soundcloud.com, sắp xếp theo độ phổ biến (plays + likes*3).
// Không thêm dependency mới: chỉ dùng reqwest / serde_json / tokio đã có sẵn.

use crate::{MusicError, Track};
use serde_json::Value;
use std::collections::HashMap;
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

// ------------------------------------------------------------ cache kết quả --
// (a) Prefetch + cache media (mục 10): lần tìm /scl LẶP lại không phải gọi
// lại SoundCloud, lần chọn bài ngay sau tìm không phải resolve lại.
// - Cache kết quả tìm: RAM, key = query đã chuẩn hóa + limit, TTL 10 phút,
//   tối đa 64 query (xóa entry cũ nhất khi đầy). Chỉ cache kết quả
//   không rỗng — query không ra bài thì lần sau tìm lại bình thường.
// - Cache resolve (link stream): RAM, key = track id, TTL 10 phút, tối đa
//   128 bài. TTL ngắn vì link stream SoundCloud có ký (hết hạn sớm);
//   hết hạn thì resolve lại, không dùng link cũ.
// - Prefetch: sau 1 lần tìm MỚI (miss), làm ấm resolve cho 3 bài đầu
//   trong task nền, best-effort — chọn bài ngay sau đó thường trúng
//   cache resolve, khỏi chờ 1 vòng API. KHÔNG prefetch query mù:
//   bot không có bảng xếp hạng query phổ biến nào lưu sẵn (metrics chỉ
//   đếm số lần search), đoán query cứng để prefetch sẽ tốn quota API
//   vô ích; làm ấm client_id ở boot (warmup_client_id) đã lo lần tìm
//   ĐẦU không phải trả chi phí discovery (~10s).
// - Cache tĩnh toàn cục (như CACHED_CLIENT_ID) để sống qua checkout
//   MusicEngine của router — engine bị thay bằng engine mới rỗng mỗi
//   lần checkout nên cache để trên engine sẽ mất.
// - Mutex std chỉ giữ trong lúc chạm HashMap (không await bên trong).

/// TTL cache kết quả tìm / resolve: 10 phút.
pub const SEARCH_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// Tối đa 64 query trong cache tìm.
pub const SEARCH_CACHE_MAX: usize = 64;
/// Tối đa 128 bài trong cache resolve.
pub const RESOLVE_CACHE_MAX: usize = 128;

struct SearchCacheEntry {
    at: Instant,
    tracks: Vec<Track>,
}

struct ResolveCacheEntry {
    at: Instant,
    url: String,
}

static SEARCH_CACHE: OnceLock<Mutex<HashMap<String, SearchCacheEntry>>> = OnceLock::new();
static RESOLVE_CACHE: OnceLock<Mutex<HashMap<String, ResolveCacheEntry>>> = OnceLock::new();

fn search_cache() -> &'static Mutex<HashMap<String, SearchCacheEntry>> {
    SEARCH_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn resolve_cache() -> &'static Mutex<HashMap<String, ResolveCacheEntry>> {
    RESOLVE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Key cache tìm: query trim + lowercase ("/SCL  Sơn Tùng " và
/// "sơn tùng" là 1) + limit — limit khác nhau có thể trả tập khác nhau.
pub fn search_cache_key(query: &str, limit: Option<i64>) -> String {
    format!("{}|{}", query.trim().to_lowercase(), limit.unwrap_or(20))
}

fn search_cache_lookup(key: &str) -> Option<Vec<Track>> {
    let mut g = search_cache().lock().ok()?;
    let entry = g.get(key)?;
    if entry.at.elapsed() > SEARCH_CACHE_TTL {
        g.remove(key);
        return None;
    }
    Some(entry.tracks.clone())
}

fn search_cache_store(key: String, tracks: Vec<Track>) {
    if let Ok(mut g) = search_cache().lock() {
        if g.len() >= SEARCH_CACHE_MAX && !g.contains_key(&key) {
            // Xóa entry cũ nhất (theo thời điểm lưu) cho vừa giới hạn.
            if let Some(oldest) = g
                .iter()
                .min_by_key(|(_, e)| e.at)
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
        }
        g.insert(key, SearchCacheEntry { at: Instant::now(), tracks });
    }
}

fn resolve_cache_lookup(track_id: &str) -> Option<String> {
    let mut g = resolve_cache().lock().ok()?;
    let entry = g.get(track_id)?;
    if entry.at.elapsed() > SEARCH_CACHE_TTL {
        g.remove(track_id);
        return None;
    }
    Some(entry.url.clone())
}

fn resolve_cache_store(track_id: String, url: String) {
    if track_id.trim().is_empty() || url.trim().is_empty() {
        return;
    }
    if let Ok(mut g) = resolve_cache().lock() {
        if g.len() >= RESOLVE_CACHE_MAX && !g.contains_key(&track_id) {
            if let Some(oldest) = g
                .iter()
                .min_by_key(|(_, e)| e.at)
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
        }
        g.insert(track_id, ResolveCacheEntry { at: Instant::now(), url });
    }
}

/// Làm ấm cache resolve cho tối đa 3 bài đầu của 1 kết quả tìm mới —
/// task nền, best-effort, không chặn đường trả kết quả tìm. Mỗi bài
/// chỉ tốn 1 lần gọi api-v2 (không tải audio); bài đã có trong cache
/// resolve thì bỏ qua.
fn prefetch_top_resolves(client: reqwest::Client, tracks: &[Track]) {
    let top: Vec<Track> = tracks.iter().take(3).cloned().collect();
    if top.is_empty() {
        return;
    }
    tokio::spawn(async move {
        for t in top {
            if resolve_cache_lookup(&t.id).is_some() {
                continue;
            }
            match resolve(&client, &t).await {
                Ok(_) => println!("[scl] prefetch resolve xong id={}", t.id),
                Err(_) => println!("[scl] prefetch resolve lỗi id={}", t.id),
            }
        }
    });
}

#[cfg(test)]
fn clear_caches_for_test() {
    if let Ok(mut g) = search_cache().lock() {
        g.clear();
    }
    if let Ok(mut g) = resolve_cache().lock() {
        g.clear();
    }
}

/// Id SoundCloud đã cấu hình qua Config (`[music] soundcloud_client_id`
/// trong config.toml, hoặc `SOUNDCLOUD_CLIENT_ID` trong .env / env —
/// router đăng ký ở `Router::new`): thắng discovery, khỏi quét trang chủ.
/// Tách khỏi `CACHED_CLIENT_ID` (id discovery được, có thể hết hạn):
/// id đã cấu hình không bao giờ bị `clear_cached_client_id` xóa.
static CONFIGURED_CLIENT_ID: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// Đăng ký id SoundCloud đã cấu hình (từ Config đã resolve xong).
/// Chuỗi rỗng/trắng → bỏ qua, giữ hành vi tự discovery.
pub fn set_configured_client_id(id: &str) {
    let id = id.trim();
    if id.is_empty() {
        return;
    }
    let lock = CONFIGURED_CLIENT_ID.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = lock.lock() {
        *g = Some(id.to_string());
    }
}

fn configured_client_id() -> Option<String> {
    if let Some(lock) = CONFIGURED_CLIENT_ID.get() {
        if let Ok(g) = lock.lock() {
            if let Some(v) = g.clone().filter(|v| !v.trim().is_empty()) {
                return Some(v);
            }
        }
    }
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

/// Trích giá trị client_id CHẶT ngay sau 1 key (`client_id` / `clientId`):
/// chỉ nhận literal nằm NGAY sau key — `client_id:"<32 ký tự alnum>"`,
/// `client_id = '...'` — hoặc param URL không quote
/// (`?client_id=<32 ký tự>&...`, đúng 32 ký tự rồi tới ký tự phân cách).
/// KHÔNG quét xa: bản cũ lấy run 32 ký tự ĐẦU TIÊN sau key dù cách xa
/// hàng nghìn ký tự nên gom toàn rác — tên hàm JS
/// (`getCreatorSubscriptionIdentifier`), hash hex, chuỗi charset
/// (`ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef`) — 14/15 candidate trả 401, còn
/// id thật duy nhất (trong bundle chính ~3MB, hay quá timeout 5s) thì
/// lúc có lúc không; warmup vẫn in "xong" vì cache phải rác đó.
/// Đã kiểm chứng 2026-12-03 trên bundle thật: bản chặt chỉ ra đúng 1 id
/// `7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6`, các bundle khác ra 0.
fn extract_value_at(text: &str, key_end: usize) -> Option<String> {
    let b = text.as_bytes();
    let mut i = key_end;
    // Khoảng trắng ngay sau key (vd `client_id : "..."`), tối đa 4 ký tự.
    let mut skipped = 0;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') && skipped < 4 {
        i += 1;
        skipped += 1;
    }
    if i >= b.len() || (b[i] != b':' && b[i] != b'=') {
        return None;
    }
    let sep = b[i];
    i += 1;
    skipped = 0;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') && skipped < 4 {
        i += 1;
        skipped += 1;
    }
    if i >= b.len() {
        return None;
    }
    // Sau `:` phải là literal có quote (vd `client_id:"..."`); giá trị
    // không quote sau `:` chỉ là tên biến/hàm (`client_id:n(4)...`,
    // `clientId:g`) — không phải id. Sau `=` mới chấp nhận cả dạng
    // param URL không quote (`?client_id=<32 ký tự>&...`).
    if sep == b':' && b[i] != b'"' && b[i] != b'\'' {
        return None;
    }
    if b[i] == b'"' || b[i] == b'\'' {
        let q = b[i];
        let start = i + 1;
        if start + 32 > b.len() || !text.is_char_boundary(start + 32) {
            return None;
        }
        let val = &text[start..start + 32];
        if !val.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        if b[start + 32] != q {
            return None;
        }
        return Some(val.to_string());
    }
    if b[i].is_ascii_alphanumeric() {
        let start = i;
        let mut end = i;
        while end < b.len() && b[end].is_ascii_alphanumeric() {
            end += 1;
        }
        if end - start == 32 {
            return Some(text[start..end].to_string());
        }
        return None;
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
            if let Some(id) = extract_value_at(text, abs + needle.len()) {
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
    // timeout 10s nên bản nối tiếp cũ tốn tới ~10s+ ở lần search đầu
    // sau restart (log live 19:04: search 9993ms) — song song thì chỉ
    // còn bằng bundle chậm nhất. Bundle chính chứa client_id (~3MB)
    // hay quá timeout 5s cũ trên mạng chậm nên nới lên 10s: mất bundle
    // này là mất luôn id thật duy nhất (nguyên nhân 401 live 14:42).
    // Kết quả gom giống hệt bản nối tiếp (cùng tập URL, cùng thứ tự ưu
    // tiên qua `candidates.contains`).
    let script_urls = script_urls_from_html(&html);
    let mut fetch_set = tokio::task::JoinSet::new();
    for url in script_urls.iter().take(15) {
        let client = client.clone();
        let url = url.clone();
        fetch_set.spawn(async move {
            let resp = client
                .get(&url)
                .header("User-Agent", UA)
                .timeout(Duration::from_secs(10))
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
/// Khác bản cũ: KIỂM CHỨNG id vừa lấy bằng 1 lần search thật (limit 1)
/// rồi mới in "xong" — bản cũ chỉ discovery xong đã in "xong" dù id
/// cache phải rác 401 (live 14:42: warmup xong nhưng search vẫn 401).
/// Kiểm chứng lỗi thì xóa cache để search đầu discovery lại từ đầu.
pub async fn warmup_client_id(client: &reqwest::Client) {
    let warmed = tokio::time::timeout(
        Duration::from_secs(30),
        async {
            discover_client_id(client).await?;
            api_get(
                client,
                "/search/tracks",
                &[("q", "soundcloud".to_string()), ("limit", "1".to_string())],
            )
            .await?;
            Ok::<(), MusicError>(())
        },
    )
    .await;
    match warmed {
        Ok(Ok(_)) => println!("[scl] warmup client_id xong (đã kiểm chứng)"),
        _ => {
            clear_cached_client_id();
            println!("[scl] warmup client_id chưa được (search đầu sẽ tự lấy)")
        }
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
    // Trúng cache tìm → trả ngay, không chạm SoundCloud (lần tìm lặp
    // sau lần đầu: log live /scl search ~15s → <1ms).
    let cache_key = search_cache_key(query, limit);
    if let Some(tracks) = search_cache_lookup(&cache_key) {
        println!("[scl] search cache hit q={query:?}");
        return Ok(tracks);
    }
    println!("[scl] search cache miss q={query:?}");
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
    let tracks: Vec<Track> = collection.iter().map(to_track).collect();
    if !tracks.is_empty() {
        search_cache_store(cache_key, tracks.clone());
        // Làm ấm resolve cho 3 bài đầu để lần chọn ngay sau đó không
        // phải chờ thêm 1 vòng API (task nền, không chặn kết quả tìm).
        prefetch_top_resolves(client.clone(), &tracks);
    }
    Ok(tracks)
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

/// Resolve link stream của 1 bài, có cache tĩnh (TTL 10 phút, tối đa
/// 128 bài — sống qua checkout MusicEngine của router). Link hết hạn
/// thì lần resolve sau tự lấy lại, không dùng link cũ.
pub async fn resolve(
    client: &reqwest::Client,
    track: &Track,
) -> Result<String, MusicError> {
    if let Some(url) = resolve_cache_lookup(&track.id) {
        println!("[scl] resolve cache hit id={}", track.id);
        return Ok(url);
    }
    println!("[scl] resolve cache miss id={}", track.id);
    let url = resolve_uncached(client, track).await?;
    resolve_cache_store(track.id.clone(), url.clone());
    Ok(url)
}

async fn resolve_uncached(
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

    /// Key cache tìm chuẩn hóa query: trim + lowercase + gắn limit.
    #[test]
    fn search_cache_key_chuan_hoa_query_va_limit() {
        assert_eq!(
            search_cache_key("  Sơn Tùng M-TP ", Some(16)),
            search_cache_key("sơn tùng m-tp", Some(16))
        );
        assert_ne!(
            search_cache_key("sơn tùng", Some(16)),
            search_cache_key("sơn tùng", Some(5))
        );
    }

    /// Cache tìm + resolve: hit trả đúng dữ liệu đã lưu, miss trả None,
    /// đầy giới hạn thì xóa entry cũ nhất, và search trúng cache thì
    /// trả về ngay không chạm mạng (đo: <100ms cho 1 lần tìm lặp, so
    /// với ~15s gọi API SoundCloud trên log live).
    #[tokio::test]
    async fn search_va_resolve_cache_hit_miss_va_gioi_han() {
        clear_caches_for_test();
        // --- search: miss trước, hit sau khi lưu.
        let key = search_cache_key("Bai Test Rieng Biet 10", Some(16));
        assert!(search_cache_lookup(&key).is_none(), "chưa lưu thì miss");
        let tracks = vec![Track {
            id: "424242".to_string(),
            title: "Bài Test".to_string(),
            artist: "Ca Sĩ Test".to_string(),
            duration: 180,
            thumbnail: None,
            source: "SoundCloud".to_string(),
            source_url: Some("https://soundcloud.com/test/bai-test".to_string()),
            plays: 100,
            likes: 10,
            preview_url: None,
        }];
        search_cache_store(key.clone(), tracks.clone());
        // Track không derive PartialEq nên so sánh theo field.
        let hit = search_cache_lookup(&key).expect("đã lưu thì lookup trúng");
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].id, "424242");
        assert_eq!(hit[0].title, "Bài Test");
        // --- search() trúng cache: trả ngay, không cần mạng.
        let client = reqwest::Client::new();
        let started = std::time::Instant::now();
        let got = search(&client, "Bai Test Rieng Biet 10", Some(16))
            .await
            .expect("trúng cache thì search không lỗi");
        let elapsed = started.elapsed();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "424242");
        assert!(
            elapsed.as_millis() < 100,
            "tìm lặp trúng cache phải <100ms, thực tế: {elapsed:?}"
        );
        // --- resolve: miss trước, hit sau khi lưu.
        assert_eq!(resolve_cache_lookup("424242"), None);
        resolve_cache_store(
            "424242".to_string(),
            "https://cf-media.sndcdn.com/stream.mp3".to_string(),
        );
        assert_eq!(
            resolve_cache_lookup("424242"),
            Some("https://cf-media.sndcdn.com/stream.mp3".to_string())
        );
        // --- đầy giới hạn search (64): lưu thêm 64 key khác nhau thì
        // entry cũ nhất (key trên) phải bị xóa, key mới nhất còn lại.
        for i in 0..SEARCH_CACHE_MAX {
            search_cache_store(
                search_cache_key(&format!("nhoi-gioi-han-{i}"), Some(16)),
                tracks.clone(),
            );
        }
        assert!(
            search_cache_lookup(&key).is_none(),
            "quá 64 query thì entry cũ nhất phải bị xóa"
        );
        assert!(
            search_cache_lookup(&search_cache_key(
                &format!("nhoi-gioi-han-{}", SEARCH_CACHE_MAX - 1),
                Some(16)
            ))
            .is_some(),
            "entry mới nhất phải còn lại"
        );
        clear_caches_for_test();
    }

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

    /// Extractor CHẶT chỉ nhận literal ngay sau key — hồi quy lỗi 401
    /// live 2026-12-03: bản cũ quét run 32 ký tự đầu tiên sau key dù
    /// cách xa nên gom rác (tên hàm JS, hash hex, chuỗi charset).
    #[test]
    fn trich_client_id_chat_chi_nhan_literal_ngay_sau_key() {
        // Literal thật: nhận (cả `:` / `=` / khoảng trắng / nháy đơn).
        assert_eq!(
            extract_client_id(r#"client_id:"7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6""#).as_deref(),
            Some("7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6")
        );
        assert_eq!(
            extract_client_id(r#"clientId = '7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6'"#).as_deref(),
            Some("7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6")
        );
        // Param URL không quote: nhận khi đúng 32 ký tự + phân cách.
        assert_eq!(
            extract_client_id("https://api-v2.soundcloud.com/x?client_id=7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6&limit=2")
                .as_deref(),
            Some("7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6")
        );
        // Key khác trỏ tới hàm/biến, không phải literal → không nhận,
        // và KHÔNG được quét xa lấy run 32 ký tự ở chỗ khác trong file.
        assert_eq!(
            extract_client_id(
                r#"a={client_id:n(4).get("client_id")};function getCreatorSubscriptionIdentifier(){}"#
            ),
            None
        );
        assert_eq!(
            extract_client_id(r#"var x={clientId:g,refreshToken:v}"#),
            None
        );
        // Key Google/Apple có đuôi khác: giá trị chứa dấu chấm, không
        // phải 32 alnum → không nhận (bản cũ quét xa lấy hash rác).
        assert_eq!(
            extract_client_id(
                r#"google_client_id:"984739005367.apps.googleusercontent.com",apple_id_client_id:"com.soundcloud.services.siwa",x:"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef""#
            ),
            None
        );
        // Chuỗi charset 32 ký tự KHÔNG nằm sau key → không nhận.
        assert_eq!(
            extract_client_id(r#"var c="ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef""#),
            None
        );
        // Hash hex 32 ký tự sau key nhưng không quote/ngay sau → không nhận.
        assert_eq!(
            extract_client_id(r#"client_id: 1403ed11563185e9cff6cfeedf4f2ecf"#),
            None
        );
    }

    /// Hồi quy bằng đoạn bundle 55 thật (2026-12-03): trong cả đoạn chỉ
    /// có đúng 1 id thật, extractor phải ra đúng nó và không thêm rác.
    #[test]
    fn trich_client_id_doan_bundle_55_that_chi_ra_1_id_dung() {
        let js = r#"ps://web-errors.soundcloud.com",client_application_id:46941,client_id:"7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6",client_is_expiring:!1,force_sso_via_connect_session_cookie:!1,airbrake_project_id:"129825",fb_app_id:"19507961798",google_client_id:"984739005367.apps.googleusercontent.com",apple_id_client_id:"com.soundcloud.services.siwa",query:function(){return{client_id:r(4).get("client_id")}}}"#;
        assert_eq!(
            extract_all_client_ids(js),
            vec!["7F6tGPFXuZvAMUI0hmrlsTnCBQ6JIDo6".to_string()]
        );
    }

    /// Id đã cấu hình qua `set_configured_client_id` thắng env/discovery
    /// (đường Config: config.toml `[music]` / SOUNDCLOUD_CLIENT_ID
    /// trong .env). Khôi phục sau test để không ảnh hưởng test khác.
    #[test]
    fn id_da_cau_hinh_thang_env_va_discovery() {
        let lock = CONFIGURED_CLIENT_ID.get_or_init(|| Mutex::new(None));
        let prev = lock.lock().ok().and_then(|g| g.clone());
        set_configured_client_id("  id-da-cau-hinh-0123456789abcdef  ");
        assert_eq!(
            configured_client_id().as_deref(),
            Some("id-da-cau-hinh-0123456789abcdef")
        );
        // Chuỗi rỗng không ghi đè id đã đăng ký.
        set_configured_client_id("   ");
        assert_eq!(
            configured_client_id().as_deref(),
            Some("id-da-cau-hinh-0123456789abcdef")
        );
        if let Ok(mut g) = lock.lock() {
            *g = prev;
        }
    }
}
