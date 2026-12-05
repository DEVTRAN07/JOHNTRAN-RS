//! Lyrics: `GET /lyrics?track=...&artist=...`
//!
//! Đã thử thật (2026-12-05):
//! 1. **Bundle dataset LRC / dump LRCLIB: KHÔNG được.** LRCLIB công bố
//!    dump SQLite đầy đủ tại `https://lrclib.net/db-dumps` nhưng dump
//!    nặng **12–26 GB** — không thể bundle vào repo hay tải trên VM/server
//!    thường. Bỏ hướng này.
//! 2. **LRCLIB API trực tiếp (đã thử thật, chạy được):** miễn phí, không
//!    cần key, `GET https://lrclib.net/api/get?track_name=&artist_name=`
//!    trả `syncedLyrics` (LRC) + `plainLyrics`. Thử bằng curl từ VM:
//!    Nirvana "Come As You Are" trả đủ lời đồng bộ.
//! 3. **Fallback lyrics.ovh (đã thử thật, chạy được):**
//!    `GET https://api.lyrics.ovh/v1/{artist}/{title}` trả lời thường
//!    (không đồng bộ). Thử: Coldplay "Yellow" trả đủ lời.
//! 4. **Cache local:** kết quả đã tra được lưu JSON vào
//!    `JT_API_LYRICS_CACHE_DIR` (mặc định `data/jt-api-lyrics-cache`),
//!    lần sau cùng bài thì trả từ cache, không gọi mạng.
//!
//! Lưu ý bản quyền: lời bài hát do cộng đồng LRCLIB đóng góp, không có
//! giấy phép nhà xuất bản — chỉ dùng nội bộ/bot riêng, không phân phối lại.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const LRCLIB_BASE: &str = "https://lrclib.net";
const OVH_BASE: &str = "https://api.lyrics.ovh";
const UA: &str = "jt-api/1.0 (https://github.com/DEVTRAN07/JOHNTRAN-RS)";

/// Hash FNV-1a 64-bit -> hex, làm tên file cache (không cần dep hash).
pub fn cache_key(track: &str, artist: &str, album: &str, duration: &str) -> String {
    let norm = format!(
        "{}\0{}\0{}\0{}",
        track.trim().to_lowercase(),
        artist.trim().to_lowercase(),
        album.trim().to_lowercase(),
        duration.trim()
    );
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in norm.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

pub fn cache_path(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("{key}.json"))
}

/// Xoá credential khỏi thông báo lỗi (VD: proxy URL `http://user:pass@host`
/// nếu reqwest vô tình đưa vào message) trước khi trả cho client.
fn sanitize_err(e: &reqwest::Error) -> String {
    let s = e.to_string();
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(pos) = rest.find("://") {
        let after = &rest[pos + 3..];
        if let Some(at) = after.find('@') {
            // Chỉ cắt khi phần trước @ trông như user:pass (có ':' và không có '/').
            let cred = &after[..at];
            if cred.contains(':') && !cred.contains('/') {
                out.push_str(&rest[..pos + 3]);
                out.push_str("[redacted]@");
                rest = &after[at + 1..];
                continue;
            }
        }
        out.push_str(&rest[..pos + 3]);
        rest = after;
    }
    out.push_str(rest);
    // Thêm root cause (vd: InvalidCertificate(UnknownIssuer)) để 502 rõ
    // nguyên nhân; source chain không chứa URL/credential.
    {
        use std::error::Error as _;
        let mut src = e.source();
        let mut causes = Vec::new();
        while let Some(c) = src {
            causes.push(c.to_string());
            src = c.source();
        }
        if !causes.is_empty() {
            out.push_str(&format!(" [nguyên nhân: {}]", causes.join(" | ")));
        }
    }
    out
}

fn lrclib_to_response(rec: &Value, source: &str) -> Option<Value> {
    let plain = rec.get("plainLyrics").and_then(|v| v.as_str())?;
    if plain.trim().is_empty() && rec.get("syncedLyrics").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
        return None;
    }
    Some(json!({
        "track": rec.get("trackName"),
        "artist": rec.get("artistName"),
        "album": rec.get("albumName"),
        "duration": rec.get("duration"),
        "instrumental": rec.get("instrumental").and_then(|v| v.as_bool()).unwrap_or(false),
        "synced_lyrics": rec.get("syncedLyrics"),
        "plain_lyrics": plain,
        "source": source,
    }))
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(UA)
        .build()
        .expect("reqwest client")
}

/// Client cho TEST: chấp nhận cert tự ký — VM test đi qua egress proxy
/// MITM TLS bằng CA riêng (curl tin CA hệ thống nên chạy, reqwest dùng
/// webpki-roots nên báo UnknownIssuer). CHỈ dùng trong test, code chạy
/// thật trên máy chủ (không proxy MITM) dùng client() thường.
#[cfg(test)]
fn test_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(UA)
        .danger_accept_invalid_certs(true)
        .build()
        .expect("reqwest test client")
}

/// Tra lời: cache -> LRCLIB /get -> LRCLIB /search -> lyrics.ovh.
/// Ok(None) = không tìm thấy bài (để route trả 404).
/// Err(String) = lỗi mạng/upstream (để route trả 502).
pub async fn fetch_lyrics(
    cache_dir: &Path,
    track: &str,
    artist: &str,
    album: &str,
    duration: &str,
) -> Result<Option<Value>, String> {
    fetch_lyrics_with(&client(), cache_dir, track, artist, album, duration).await
}

pub async fn fetch_lyrics_with(
    http: &reqwest::Client,
    cache_dir: &Path,
    track: &str,
    artist: &str,
    album: &str,
    duration: &str,
) -> Result<Option<Value>, String> {
    let key = cache_key(track, artist, album, duration);
    let path = cache_path(cache_dir, &key);
    if let Ok(raw) = tokio::fs::read(&path).await {
        if let Ok(mut v) = serde_json::from_slice::<Value>(&raw) {
            v["source"] = json!("cache");
            return Ok(Some(v));
        }
    }

    // 1) LRCLIB /get (khớp chính xác, duration ±2s nếu có).
    let mut url = format!(
        "{LRCLIB_BASE}/api/get?track_name={}&artist_name={}",
        url_encode(track),
        url_encode(artist)
    );
    if !album.is_empty() {
        url.push_str(&format!("&album_name={}", url_encode(album)));
    }
    if !duration.is_empty() {
        url.push_str(&format!("&duration={}", url_encode(duration)));
    }
    let mut found: Option<Value> = None;
    let mut lrclib_failed = false;
    let mut lrclib_err: Option<String> = None;
    match http
        .get(&url)
        .header("Lrclib-Client", UA)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(rec) = resp.json::<Value>().await {
                found = lrclib_to_response(&rec, "lrclib");
            }
        }
        Ok(resp) if resp.status().as_u16() == 404 => {}
        Ok(resp) => {
            // 429/5xx: vẫn thử /search rồi mới báo lỗi.
            lrclib_failed = resp.status().as_u16() >= 500;
        }
        Err(e) => {
            // Mạng tới LRCLIB lỗi hẳn -> thử ovh, nếu ovh cũng lỗi thì 502.
            lrclib_failed = true;
            lrclib_err = Some(sanitize_err(&e));
        }
    }
    // 2) LRCLIB /search nếu /get không ra.
    if found.is_none() {
        let search_url = format!(
            "{LRCLIB_BASE}/api/search?track_name={}&artist_name={}",
            url_encode(track),
            url_encode(artist)
        );
        if let Ok(resp) = http
            .get(&search_url)
            .header("Lrclib-Client", UA)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(list) = resp.json::<Vec<Value>>().await {
                    for rec in &list {
                        if let Some(v) = lrclib_to_response(rec, "lrclib") {
                            found = Some(v);
                            break;
                        }
                    }
                }
            } else if resp.status().as_u16() >= 500 {
                lrclib_failed = true;
            }
        }
    }
    // 3) Fallback lyrics.ovh (chỉ lời thường).
    if found.is_none() {
        let ovh_url = format!(
            "{OVH_BASE}/v1/{}/{}",
            url_encode(artist),
            url_encode(track)
        );
        match http.get(&ovh_url).send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(rec) = resp.json::<Value>().await {
                    if let Some(lyrics) = rec.get("lyrics").and_then(|v| v.as_str()) {
                        if !lyrics.trim().is_empty() {
                            found = Some(json!({
                                "track": track,
                                "artist": artist,
                                "album": if album.is_empty() { Value::Null } else { json!(album) },
                                "duration": Value::Null,
                                "instrumental": false,
                                "synced_lyrics": Value::Null,
                                "plain_lyrics": lyrics,
                                "source": "lyrics.ovh",
                            }));
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                if lrclib_failed {
                    let detail = lrclib_err
                        .as_deref()
                        .unwrap_or("không rõ nguyên nhân");
                    return Err(format!(
                        "không tới được LRCLIB ({detail}) lẫn lyrics.ovh ({})",
                        sanitize_err(&e)
                    ));
                }
            }
        }
    }

    if let Some(v) = found {
        // Lưu cache (lỗi ghi cache không làm hỏng response).
        if let Ok(raw) = serde_json::to_vec(&v) {
            let _ = tokio::fs::create_dir_all(cache_dir).await;
            let _ = tokio::fs::write(&path, raw).await;
        }
        return Ok(Some(v));
    }
    if lrclib_failed {
        return Err("LRCLIB lỗi phía server (5xx/mạng), thử lại sau".to_string());
    }
    Ok(None)
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_on_dinh_va_phan_biet() {
        let a = cache_key("Yellow", "Coldplay", "", "");
        let b = cache_key("yellow", "coldplay", "", "");
        assert_eq!(a, b);
        assert_ne!(a, cache_key("Yellow", "Coldplay", "Parachutes", ""));
        assert_eq!(a.len(), 16);
    }

    /// Thử thật LRCLIB từ VM qua test client (chấp nhận cert MITM của
    /// proxy VM). Nếu môi trường chạy test hoàn toàn không có mạng thì bỏ
    /// qua thay vì fail; còn lại phải trả lời thật + cache lần 2.
    #[tokio::test]
    async fn fetch_lyrics_that_lrclib() {
        let dir = std::env::temp_dir().join("jt-api-lyrics-test");
        let _ = std::fs::remove_dir_all(&dir);
        let http = test_client();
        match fetch_lyrics_with(&http, &dir, "Come As You Are", "Nirvana", "", "").await {
            Ok(Some(v)) => {
                assert_eq!(v["source"], "lrclib");
                let plain = v["plain_lyrics"].as_str().unwrap_or("");
                assert!(plain.to_lowercase().contains("come as you are"));
                // Lần 2 phải ra từ cache.
                let v2 = fetch_lyrics_with(&http, &dir, "Come As You Are", "Nirvana", "", "")
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(v2["source"], "cache");
            }
            Ok(None) => panic!("LRCLIB phai co bai Nirvana - Come As You Are"),
            Err(e) => {
                eprintln!("[test] bo qua fetch_lyrics_that (khong co mang?): {e}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

