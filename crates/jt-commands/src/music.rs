//! Nhóm nhạc: scl, lyric, noi.
//!
//! - `scl` chạy in-process qua crate jt-music (music-cmd) — không làm lại ở đây,
//!   module này không đụng vào nó.
//! - `lyric` (loibaihat, lrc) và `noi` (tts, doc) port từ
//!   plugins/commands/lyric.js và plugins/commands/noi.js, giữ nguyên tên
//!   lệnh, alias, role, cooldown và câu trả lời y hệt bản JS.
//! - Gọi in-process, không spawn binary (mục tiêu mọi lệnh < 1s; phần gọi
//!   API ngoài LRCLIB / Google TTS vẫn phụ thuộc mạng).
//!
//! Router nối dây: gọi `run_lyric` / `run_noi` rồi map kết quả sang Reply.
//! File âm thanh TTS do `synthesize_tts` ghi ra thư mục tạm — router gửi
//! xong thì tự dọn (như khối finally của bản JS).

use jt_music::{MusicEngine, Track};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

// ---------------------------------------------------------------- lyric ---

pub const LYRIC_NAME: &str = "lyric";
pub const LYRIC_ALIASES: &[&str] = &["loibaihat", "lrc"];
pub const LYRIC_ROLE: u8 = 0;
pub const LYRIC_COOLDOWN_SECS: u64 = 5;

const LRCLIB_SEARCH_API: &str = "https://lrclib.net/api/search";
const LRCLIB_UA: &str = "JOHNTRAN-JS/2.1.0 (lyrics lookup)";
const LRCLIB_TIMEOUT: Duration = Duration::from_secs(15);
/// Số lần thử lại khi gọi LRCLIB lỗi (JS: retries 2 → tổng 3 lần gọi).
const LRCLIB_RETRIES: usize = 2;

#[derive(Debug, Deserialize)]
struct LrclibItem {
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
}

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

/// Bỏ tag thời gian "[mm:ss]" / "[mm:ss.xx]" đầu dòng (định dạng synced lyrics).
/// Y hệt regex JS: /^\[\d{2}:\d{2}(?:\.\d{2,3})?\]\s*/.
fn strip_timestamp(line: &str) -> &str {
    let s = line.trim_start();
    if !s.starts_with('[') {
        return s;
    }
    let Some(close) = s.find(']') else {
        return s;
    };
    let tag = &s[1..close];
    let mut parts = tag.splitn(2, ':');
    let (Some(mm), Some(rest)) = (parts.next(), parts.next()) else {
        return s;
    };
    if mm.len() != 2 || !mm.bytes().all(|c| c.is_ascii_digit()) {
        return s;
    }
    let (ss, frac_ok) = match rest.split_once('.') {
        Some((ss, frac)) => (
            ss,
            (2..=3).contains(&frac.len()) && frac.bytes().all(|c| c.is_ascii_digit()),
        ),
        None => (rest, true),
    };
    if ss.len() != 2 || !ss.bytes().all(|c| c.is_ascii_digit()) || !frac_ok {
        return s;
    }
    s[close + 1..].trim_start()
}

fn strip_lyric_lines(raw: &str) -> Vec<String> {
    raw.lines()
        .map(|line| strip_timestamp(line).trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Gọi LRCLIB một lần: trả Ok(Some(lines)) nếu có lời, Ok(None) nếu không
/// khớp bài nào, Err nếu lỗi HTTP/mạng.
async fn fetch_lyric_lines(
    client: &reqwest::Client,
    url: &str,
) -> Result<Option<Vec<String>>, String> {
    let resp = client
        .get(url)
        .header("User-Agent", LRCLIB_UA)
        .timeout(LRCLIB_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status >= 400 {
        return Err(format!("LRCLIB trả về HTTP {status}"));
    }
    let data: Vec<LrclibItem> = resp.json().await.map_err(|e| e.to_string())?;
    let found = data.into_iter().find(|item| {
        item.plain_lyrics
            .as_ref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || item
                .synced_lyrics
                .as_ref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
    });
    let Some(item) = found else {
        return Ok(None);
    };
    let raw = item.plain_lyrics.or(item.synced_lyrics).unwrap_or_default();
    let lines = strip_lyric_lines(&raw);
    if lines.is_empty() {
        Ok(None)
    } else {
        Ok(Some(lines))
    }
}

/// Tìm lời trên LRCLIB, port y hệt JS findLyrics: thử đúng tên bài +
/// nghệ sĩ trước, rồi thử lại chỉ với tên bài (khi tên nghệ sĩ trên
/// SoundCloud khác metadata của LRCLIB).
async fn find_lyrics(
    client: &reqwest::Client,
    title: &str,
    artist: &str,
) -> Result<Vec<String>, String> {
    let title = title.trim();
    let artist = artist.trim();
    if title.is_empty() {
        return Err("Không xác định được tên bài hát để tìm lời.".to_string());
    }
    let mut queries: Vec<String> = Vec::new();
    let mut exact = format!("track_name={}", encode_component(title));
    if !artist.is_empty() {
        exact.push_str(&format!("&artist_name={}", encode_component(artist)));
    }
    queries.push(exact);
    if !artist.is_empty() {
        queries.push(format!("track_name={}", encode_component(title)));
    }

    let mut last_error: Option<String> = None;
    for params in &queries {
        let url = format!("{LRCLIB_SEARCH_API}?{params}");
        for _attempt in 0..=LRCLIB_RETRIES {
            match fetch_lyric_lines(client, &url).await {
                Ok(Some(lines)) => return Ok(lines),
                Ok(None) => break, // Không khớp query này → thử query khác.
                Err(e) => last_error = Some(e),
            }
        }
    }
    if let Some(e) = last_error {
        return Err(e);
    }
    Err(format!(
        "Không tìm thấy lời bài hát \"{title}\" trên LRCLIB."
    ))
}

/// Tin nhắn lời bài hát — y hệt JS showLyric (kể cả dòng trống và BRAND).
pub fn format_lyric_message(title: &str, artist: &str, lines: &[String]) -> String {
    let artist = artist.trim();
    let title = title.trim();
    let title = if title.is_empty() { "Lời bài hát" } else { title };
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("♫ {title}"));
    if !artist.is_empty() && artist != "Không rõ" {
        parts.push(format!("🎤 {artist}"));
    }
    parts.push("━━━━━━━━━━━━━━━━".to_string());
    parts.push(String::new());
    parts.extend(lines.iter().cloned());
    parts.push(String::new());
    parts.push(jt_music::models::BRAND.to_string());
    parts.join("\n")
}

/// Chạy lệnh /lyric. `pending_track` là bài SoundCloud vừa tìm gần nhất
/// (lấy từ pending của engine, key = threadId:userId) — dùng khi người
/// dùng gõ /lyric mà không nhập tên bài. Ok = tin nhắn lời bài hát,
/// Err = câu lỗi y hệt bản JS.
pub async fn run_lyric(
    client: &reqwest::Client,
    engine: &mut MusicEngine,
    pending_track: Option<&Track>,
    args: &[String],
) -> Result<String, String> {
    if args.is_empty() {
        let Some(track) = pending_track else {
            return Err(
                "Bạn chưa tìm bài nào gần đây. Dùng: /lyric <tên bài hát>".to_string(),
            );
        };
        let lines = find_lyrics(client, &track.title, &track.artist).await?;
        return Ok(format_lyric_message(&track.title, &track.artist, &lines));
    }

    let query = args.join(" ").trim().to_string();
    let mut errors: Vec<String> = Vec::new();

    // Tìm thẳng trên LRCLIB trước để /lyric vẫn hoạt động ngay cả khi
    // SoundCloud đổi client_id hoặc API tìm nhạc đang gián đoạn.
    match find_lyrics(client, &query, "").await {
        Ok(lines) => return Ok(format_lyric_message(&query, "", &lines)),
        Err(e) => errors.push(format!("LRCLIB: {e}")),
    }

    // Nếu truy vấn trực tiếp không khớp, dùng SoundCloud để xác định nghệ
    // sĩ và thử một vài kết quả thay vì chỉ thử track đầu tiên.
    match engine.search("scl", &query, Some(5)).await {
        Ok(tracks) => {
            let mut lyric_errors: Vec<String> = Vec::new();
            for track in tracks.iter().take(5) {
                match find_lyrics(client, &track.title, &track.artist).await {
                    Ok(lines) => {
                        return Ok(format_lyric_message(
                            &track.title,
                            &track.artist,
                            &lines,
                        ))
                    }
                    Err(e) => lyric_errors.push(e),
                }
            }
            errors.push(
                lyric_errors
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| {
                        "Không tìm thấy lời cho các kết quả SoundCloud.".to_string()
                    }),
            );
        }
        Err(e) => errors.push(format!("SoundCloud: {e}")),
    }

    Err(format!(
        "Không tìm thấy lời bài hát \"{query}\".\n{}",
        errors
            .iter()
            .map(|item| format!("• {item}"))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

// ------------------------------------------------------------------- noi ---

pub const NOI_NAME: &str = "noi";
pub const NOI_ALIASES: &[&str] = &["tts", "doc"];
pub const NOI_ROLE: u8 = 0;
pub const NOI_COOLDOWN_SECS: u64 = 5;
/// Tối đa 900 ký tự như bản JS.
pub const NOI_MAX_CHARS: usize = 900;

pub const TTS_OFF_MESSAGE: &str = "Tính năng đọc giọng nói đang tắt. Admin bật trong config.yml → ai.tts_enabled: true.";

const TTS_URL: &str = "https://translate.google.com/translate_tts";
const TTS_CHUNK: usize = 180;

pub enum NoiOutcome {
    /// Trả lời bằng text (hướng dẫn / tắt tính năng / lỗi).
    Text(String),
    /// File mp3 sẵn sàng gửi dạng voice + văn bản đã làm sạch.
    Voice { audio_path: PathBuf, text: String },
}

/// Nội dung thẻ hướng dẫn khi gõ /noi mà không có văn bản — cùng dòng
/// như JS reply.card (router render text; thẻ Canvas do jt-canvas lo sau).
pub fn tts_usage_text(prefix: &str) -> String {
    vec![
        "Đọc giọng nói".to_string(),
        "Bot sẽ đọc văn bản bạn gửi".to_string(),
        "Cách dùng:".to_string(),
        format!("{prefix}noi <văn bản> — tối đa 900 ký tự"),
        format!("{prefix}noi (reply tin nhắn) — đọc tin được reply"),
        "ᴶᴼᴴᴺ ᵀᴿᴬᴺ • AI".to_string(),
    ]
    .join("\n")
}

/// Chia văn bản thành đoạn ≤ 180 ký tự theo câu (. ! ? xuống dòng),
/// tối đa 900 ký tự → tối đa 5 đoạn. Port từ binary noi.rs.
pub fn split_chunks(text: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    for part in text.split_inclusive(|c| c == '.' || c == '!' || c == '?' || c == '\n') {
        let s = part.trim();
        if s.is_empty() {
            continue;
        }
        if !current.is_empty() && current.len() + s.len() + 1 > TTS_CHUNK {
            chunks.push(current.trim().to_string());
            current = s.to_string();
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(s);
        }
    }
    if !current.trim().is_empty() {
        chunks.push(current.trim().to_string());
    }
    if chunks.is_empty() {
        chunks.push(text.trim().to_string());
    }
    chunks.truncate((NOI_MAX_CHARS + TTS_CHUNK - 1) / TTS_CHUNK);
    chunks
}

async fn synthesize_chunks(
    client: &reqwest::Client,
    chunks: &[String],
) -> Result<Vec<u8>, String> {
    let mut buf: Vec<u8> = Vec::new();
    for chunk in chunks {
        let url = format!(
            "{TTS_URL}?ie=UTF-8&client=tw-ob&tl=vi&q={}",
            encode_component(chunk)
        );
        let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() < 200 {
            return Err("empty tts response".to_string());
        }
        buf.extend_from_slice(&bytes);
    }
    Ok(buf)
}

/// Đọc văn bản thành mp3 (Google TTS, giọng vi), ghi file tạm, trả về
/// (đường dẫn file, văn bản đã làm sạch tối đa 900 ký tự).
pub async fn synthesize_tts(
    client: &reqwest::Client,
    text: &str,
) -> Result<(PathBuf, String), String> {
    let clean: String = text.trim().chars().take(NOI_MAX_CHARS).collect();
    if clean.is_empty() {
        return Err("empty text".to_string());
    }
    let chunks = split_chunks(&clean);
    let buf = synthesize_chunks(client, &chunks).await?;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("tts_{millis}.mp3"));
    std::fs::write(&path, &buf).map_err(|e| e.to_string())?;
    Ok((path, clean))
}

/// Chạy lệnh /noi. `quoted_text` là nội dung tin được reply (nếu có).
/// Trả text hướng dẫn khi chưa có văn bản, text lỗi khi tắt tính năng
/// hoặc TTS lỗi, file voice khi thành công — y hệt bản JS.
pub async fn run_noi(
    client: &reqwest::Client,
    args: &[String],
    quoted_text: Option<&str>,
    tts_enabled: bool,
    prefix: &str,
) -> NoiOutcome {
    if !tts_enabled {
        return NoiOutcome::Text(TTS_OFF_MESSAGE.to_string());
    }
    let joined = args.join(" ");
    let source = if !joined.trim().is_empty() {
        joined
    } else {
        quoted_text.unwrap_or("").to_string()
    };
    if source.trim().is_empty() {
        return NoiOutcome::Text(tts_usage_text(prefix));
    }
    match synthesize_tts(client, &source).await {
        Ok((audio_path, text)) => NoiOutcome::Voice { audio_path, text },
        Err(e) => NoiOutcome::Text(format!("Lỗi đọc giọng nói: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_timestamp_giong_js() {
        assert_eq!(strip_timestamp("[00:12.34] hello"), "hello");
        assert_eq!(strip_timestamp("[01:02] hi"), "hi");
        assert_eq!(strip_timestamp("[00:12.345] x"), "x");
        assert_eq!(strip_timestamp("không có tag"), "không có tag");
        assert_eq!(strip_timestamp("[ab:cd] x"), "[ab:cd] x");
        assert_eq!(strip_timestamp("[00:12]"), "");
    }

    #[test]
    fn format_lyric_message_giong_js() {
        let lines = vec!["dòng một".to_string(), "dòng hai".to_string()];
        let msg = format_lyric_message("Bài hát", "Ca sĩ", &lines);
        assert_eq!(
            msg,
            "♫ Bài hát\n🎤 Ca sĩ\n━━━━━━━━━━━━━━━━\n\ndòng một\ndòng hai\n\nᴶᴼᴴᴺ ᵀᴿᴬᴺ"
        );
        // Nghệ sĩ trống / "Không rõ" thì không có dòng 🎤.
        let msg2 = format_lyric_message("Bài hát", "", &lines);
        assert!(!msg2.contains('🎤'));
        let msg3 = format_lyric_message("Bài hát", "Không rõ", &lines);
        assert!(!msg3.contains('🎤'));
    }

    #[test]
    fn split_chunks_ngan_giu_nguyen() {
        let chunks = split_chunks("Xin chào. Tạm biệt!");
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].contains("Xin chào"));
    }

    #[test]
    fn split_chunks_dai_tach_doan() {
        let text = "Câu đầu tiên trong đoạn văn này rất dài và nhiều chữ. Câu thứ hai cũng dài không kém gì câu đầu tiên cả. Câu thứ ba tiếp tục kể thêm nhiều chi tiết nữa. Câu thứ tư vẫn còn đang viết tiếp đây. Câu thứ năm là câu kết thúc đoạn văn.";
        assert!(text.len() > 180);
        let chunks = split_chunks(text);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| !c.is_empty()));
    }

    #[test]
    fn tts_usage_co_prefix() {
        let text = tts_usage_text("/");
        assert!(text.contains("/noi <văn bản> — tối đa 900 ký tự"));
        assert!(text.contains("/noi (reply tin nhắn)"));
    }
}
