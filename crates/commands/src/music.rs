//! Nhóm nhạc: scl, lyric, noi.
//!
//! - `scl` chạy in-process qua crate music (music-cmd) — không làm lại ở đây,
//!   module này không đụng vào nó.
//! - `lyric` (loibaihat, lrc) và `noi` (tts, doc) port từ
//!   plugins/commands/lyric.js và plugins/commands/noi.js, giữ nguyên tên
//!   lệnh, alias, role, cooldown và câu trả lời y hệt bản JS.
//! - `noi` ưu tiên TTS local: lệnh `say` có sẵn của macOS + giọng Việt
//!   (Linh, vi_VN) đã tải trên máy — không cài thêm gì, không gọi API
//!   ngoài. Chỉ khi máy chưa có giọng Việt mới fallback sang Google TTS
//!   (miễn phí) như cũ, có log rõ đường nào đang chạy. `say` gọi giọng
//!   lạ thì im lặng fallback giọng mặc định (exit 0) nên code BẮT BUỘC
//!   kiểm tra `say -v '?'` trước, không gọi mù.
//! - Phần gọi API ngoài (LRCLIB / Google TTS fallback) vẫn phụ thuộc mạng.
//!
//! Router nối dây: gọi `run_lyric` / `run_noi` rồi map kết quả sang Reply.
//! File âm thanh TTS do `synthesize_tts` ghi ra thư mục tạm — router gửi
//! xong thì tự dọn (như khối finally của bản JS).

use music::{MusicEngine, Track};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

// ---------------------------------------------------------------- lyric ---

pub const LYRIC_NAME: &str = "lyric";
pub const LYRIC_ALIASES: &[&str] = &["loibaihat", "lrc"];
pub const LYRIC_ROLE: u8 = 0;
pub const LYRIC_COOLDOWN_SECS: u64 = 5;

const LRCLIB_SEARCH_API: &str = "https://lrclib.net/api/search";
const LRCLIB_UA: &str = "JOHNTRAN-RS/2.1.0 (lyrics lookup)";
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

// ------------------------------------------------------- lyric disk cache ---
//
// API RIÊNG vòng 2: lời bài hát đã tra được lưu bền trên đĩa ở
// `data/lyrics_cache/` (override bằng env `LYRICS_CACHE_DIR`), lần sau
// cùng bài thì trả từ cache, không gọi LRCLIB nữa. Lời bài hát không đổi
// theo thời gian nên cache KHÔNG hết hạn. Chỉ commit code — file cache
// KHÔNG commit (`data/*` đã gitignore).
//
// Lần đầu vẫn gọi LRCLIB: không có nguồn lời local có license (vòng 1 đã
// xác minh: dump LRCLIB ~19-20GB không license, dataset GitHub/HF không có
// lời Việt có license, subtitle yt-dlp không ổn định). KHÔNG bịa DB lời
// mới, KHÔNG dùng subtitle yt-dlp.

/// Thư mục cache lời bài hát trên đĩa.
pub fn lyrics_cache_dir() -> PathBuf {
    std::env::var("LYRICS_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("data/lyrics_cache"))
}

/// Key cache từ artist + title đã chuẩn hoá: chữ thường, ký tự không an
/// toàn cho tên file → `_`, gom `_` lặp, cắt tối đa 120 ký tự.
pub fn lyric_cache_key(title: &str, artist: &str) -> String {
    let raw = format!("{}_{}", artist.trim(), title.trim()).to_lowercase();
    let mut out = String::with_capacity(raw.len());
    let mut last_underscore = true; // bỏ `_` ở đầu
    for c in raw.chars() {
        if c.is_alphanumeric() {
            out.push(c);
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.chars().count() > 120 {
        out = out.chars().take(120).collect();
        while out.ends_with('_') {
            out.pop();
        }
    }
    out
}

fn lyric_cache_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.json"))
}

/// Đọc lời từ disk cache: file thiếu / hỏng / lời rỗng → None (caller
/// tải lại từ LRCLIB).
pub fn lyric_cache_get(dir: &Path, title: &str, artist: &str) -> Option<Vec<String>> {
    let key = lyric_cache_key(title, artist);
    if key.is_empty() {
        return None;
    }
    let raw = std::fs::read(lyric_cache_path(dir, &key)).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let lines: Vec<String> = v
        .get("lines")?
        .as_array()?
        .iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines)
    }
}

/// Ghi lời vào disk cache — best-effort: tạo thư mục trước khi ghi
/// (như fix adc), ghi qua file tạm + rename; lỗi đĩa thì bỏ qua im
/// lặng (lần sau gọi lại LRCLIB).
pub fn lyric_cache_put(dir: &Path, title: &str, artist: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let key = lyric_cache_key(title, artist);
    if key.is_empty() {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let dest = lyric_cache_path(dir, &key);
    let body = serde_json::json!({
        "title": title.trim(),
        "artist": artist.trim(),
        "lines": lines,
    });
    let Ok(bytes) = serde_json::to_vec(&body) else {
        return;
    };
    let tmp = dest.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, &bytes).is_ok() {
        if std::fs::rename(&tmp, &dest).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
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
/// SoundCloud khác metadata của LRCLIB). Mỗi cặp (title, artist) tra
/// disk cache trước — trúng thì không gọi mạng; tải được thì lưu cache.
async fn find_lyrics(
    client: &reqwest::Client,
    cache_dir: &Path,
    title: &str,
    artist: &str,
) -> Result<Vec<String>, String> {
    let title = title.trim();
    let artist = artist.trim();
    if title.is_empty() {
        return Err("Không xác định được tên bài hát để tìm lời.".to_string());
    }
    let mut pairs: Vec<(&str, &str)> = vec![(title, artist)];
    if !artist.is_empty() {
        pairs.push((title, ""));
    }

    let mut last_error: Option<String> = None;
    for (t, a) in pairs {
        if let Some(lines) = lyric_cache_get(cache_dir, t, a) {
            return Ok(lines);
        }
        let mut params = format!("track_name={}", encode_component(t));
        if !a.is_empty() {
            params.push_str(&format!("&artist_name={}", encode_component(a)));
        }
        let url = format!("{LRCLIB_SEARCH_API}?{params}");
        for _attempt in 0..=LRCLIB_RETRIES {
            match fetch_lyric_lines(client, &url).await {
                Ok(Some(lines)) => {
                    lyric_cache_put(cache_dir, t, a, &lines);
                    return Ok(lines);
                }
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
    parts.push(music::models::BRAND.to_string());
    parts.join("\n")
}

/// Chạy lệnh /lyric. `pending_track` là bài SoundCloud vừa tìm gần nhất
/// (lấy từ pending của engine, key = threadId:userId) — dùng khi người
/// dùng gõ /lyric mà không nhập tên bài. Ok = tin nhắn lời bài hát,
/// Err = câu lỗi y hệt bản JS. Cache đĩa mặc định `data/lyrics_cache/`.
pub async fn run_lyric(
    client: &reqwest::Client,
    engine: &mut MusicEngine,
    pending_track: Option<&Track>,
    args: &[String],
) -> Result<String, String> {
    run_lyric_with_cache(client, engine, pending_track, args, &lyrics_cache_dir()).await
}

/// Như `run_lyric` nhưng dùng thư mục cache cho trước (router/test).
pub async fn run_lyric_with_cache(
    client: &reqwest::Client,
    engine: &mut MusicEngine,
    pending_track: Option<&Track>,
    args: &[String],
    cache_dir: &Path,
) -> Result<String, String> {
    if args.is_empty() {
        let Some(track) = pending_track else {
            return Err(
                "Bạn chưa tìm bài nào gần đây. Dùng: /lyric <tên bài hát>".to_string(),
            );
        };
        let lines = find_lyrics(client, cache_dir, &track.title, &track.artist).await?;
        return Ok(format_lyric_message(&track.title, &track.artist, &lines));
    }

    let query = args.join(" ").trim().to_string();
    let mut errors: Vec<String> = Vec::new();

    // Tìm thẳng trên LRCLIB trước để /lyric vẫn hoạt động ngay cả khi
    // SoundCloud đổi client_id hoặc API tìm nhạc đang gián đoạn.
    match find_lyrics(client, cache_dir, &query, "").await {
        Ok(lines) => return Ok(format_lyric_message(&query, "", &lines)),
        Err(e) => errors.push(format!("LRCLIB: {e}")),
    }

    // Nếu truy vấn trực tiếp không khớp, dùng SoundCloud để xác định nghệ
    // sĩ và thử một vài kết quả thay vì chỉ thử track đầu tiên.
    match engine.search("scl", &query, Some(5)).await {
        Ok(tracks) => {
            let mut lyric_errors: Vec<String> = Vec::new();
            for track in tracks.iter().take(5) {
                match find_lyrics(client, cache_dir, &track.title, &track.artist).await {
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

pub const TTS_OFF_MESSAGE: &str = "Tính năng đọc giọng nói đang tắt. Admin bật trong config.toml → ai.tts_enabled: true.";

const TTS_URL: &str = "https://translate.google.com/translate_tts";
const TTS_CHUNK: usize = 180;
/// Giọng Việt ưu tiên của `say` (macOS): Linh (vi_VN).
const SAY_PREFERRED_VOICE: &str = "Linh";

/// Lệnh `say` của macOS — cho phép test/dev ghi đè qua env `SAY_BIN`
/// (mặc định "say"). Không có binary ngoài nào khác được gọi cho TTS.
fn say_bin() -> String {
    std::env::var("SAY_BIN").unwrap_or_else(|_| "say".to_string())
}

/// ffmpeg đã là phụ thuộc sẵn của bot (/scl, /stk dùng) — đổi AIFF
/// của `say` sang MP3 để router đổi tiếp sang AAC như cũ.
fn ffmpeg_bin_local() -> String {
    std::env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string())
}

/// Parse 1 dòng của `say -v '?'`: `Tên<khoảng trắng>locale  # mẫu`.
/// Trả (tên, locale); dòng nào không có token locale thì bỏ qua.
/// Tên giọng có thể chứa khoảng trắng ("Eddy (German (Germany))").
fn parse_say_voice_line(line: &str) -> Option<(String, String)> {
    let head = line.split('#').next().unwrap_or("").trim();
    if head.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = head.split_whitespace().collect();
    // Token locale dạng xx_YY (vi_VN, en_US) hoặc xx_NNN (ar_001).
    let is_locale = |t: &str| {
        let mut parts = t.split('_');
        let lang_ok = matches!(parts.next(), Some(l) if l.len() == 2 && l.bytes().all(|b| b.is_ascii_lowercase()));
        let region_ok = matches!(parts.next(), Some(r) if (r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase())) || (r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit())));
        lang_ok && region_ok && parts.next().is_none()
    };
    let idx = tokens.iter().rposition(|t| is_locale(t))?;
    let name = tokens[..idx].join(" ");
    if name.is_empty() {
        return None;
    }
    Some((name, tokens[idx].to_string()))
}

/// Parse toàn bộ stdout của `say -v '?'` thành danh sách (tên, locale).
pub fn parse_say_voices(output: &str) -> Vec<(String, String)> {
    output.lines().filter_map(parse_say_voice_line).collect()
}

/// Chọn giọng Việt trong danh sách `say -v '?'`: ưu tiên Linh,
/// rồi giọng vi_VN bất kỳ, rồi locale vi_* bất kỳ.
pub fn pick_vietnamese_voice(voices: &[(String, String)]) -> Option<String> {
    if voices.iter().any(|(n, _)| n == SAY_PREFERRED_VOICE) {
        return Some(SAY_PREFERRED_VOICE.to_string());
    }
    voices
        .iter()
        .find(|(_, loc)| loc == "vi_VN")
        .or_else(|| {
            voices
                .iter()
                .find(|(_, loc)| loc == "vi" || loc.starts_with("vi_"))
        })
        .map(|(n, _)| n.clone())
}

/// Tìm giọng Việt local: chạy `say -v '?'` rồi chọn giọng Việt.
/// Trả None khi: không có binary `say` (không phải macOS), `say` lỗi,
/// hoặc máy chưa tải giọng Việt nào. `say` gọi giọng lạ thì im lặng
/// fallback giọng mặc định (exit 0) nên BẮT BUỘC kiểm tra danh sách
/// trước — không bao giờ gọi `say -v Linh` khi Linh không có trong list.
async fn local_vietnamese_voice() -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(say_bin())
            .args(["-v", "?"])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    pick_vietnamese_voice(&parse_say_voices(&text))
}

/// Đọc văn bản bằng `say` (macOS, có sẵn) rồi đổi AIFF → MP3 bằng
/// ffmpeg. `say` không viết được MP3 (tên .mp3 ra file rỗng 16 byte
/// mà vẫn exit 0) nên luôn đi qua AIFF + ffmpeg.
async fn synthesize_with_say(text: &str, voice: &str) -> Result<PathBuf, String> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let aiff_path = std::env::temp_dir().join(format!("tts_{millis}.aiff"));
    let mp3_path = std::env::temp_dir().join(format!("tts_{millis}.mp3"));
    // `--` trước text: text bắt đầu bằng `-` sẽ bị `say` đọc thành option.
    let st = tokio::time::timeout(
        Duration::from_secs(120),
        tokio::process::Command::new(say_bin())
            .args(["-v", voice, "-o"])
            .arg(&aiff_path)
            .args(["--", text])
            .status(),
    )
    .await
    .map_err(|_| "say: quá thời gian".to_string())?
    .map_err(|_| "không chạy được lệnh say (không phải macOS?)".to_string())?;
    if !st.success() {
        return Err("say: lỗi khi tổng hợp giọng".to_string());
    }
    let aiff_len = std::fs::metadata(&aiff_path)
        .map(|m| m.len())
        .unwrap_or(0);
    if aiff_len < 1000 {
        let _ = std::fs::remove_file(&aiff_path);
        return Err("say: file âm thanh rỗng".to_string());
    }
    let st = tokio::time::timeout(
        Duration::from_secs(60),
        tokio::process::Command::new(ffmpeg_bin_local())
            .args(["-y", "-i"])
            .arg(&aiff_path)
            .args(["-codec:a", "libmp3lame", "-q:a", "4"])
            .arg(&mp3_path)
            .status(),
    )
    .await
    .map_err(|_| "ffmpeg: quá thời gian".to_string())?
    .map_err(|_| {
        "không tìm thấy FFmpeg. Hãy cài FFmpeg hệ thống hoặc cung cấp FFMPEG_PATH."
            .to_string()
    })?;
    let _ = std::fs::remove_file(&aiff_path);
    if !st.success() {
        return Err("ffmpeg: không đổi được AIFF sang MP3".to_string());
    }
    if std::fs::metadata(&mp3_path)
        .map(|m| m.len())
        .unwrap_or(0)
        == 0
    {
        return Err("ffmpeg: file MP3 rỗng".to_string());
    }
    Ok(mp3_path)
}

pub enum NoiOutcome {
    /// Trả lời bằng text (hướng dẫn / tắt tính năng / lỗi).
    Text(String),
    /// File mp3 sẵn sàng gửi dạng voice + văn bản đã làm sạch.
    Voice { audio_path: PathBuf, text: String },
}

/// Nội dung thẻ hướng dẫn khi gõ /noi mà không có văn bản — cùng dòng
/// như JS reply.card (router render text; thẻ Canvas do canvas lo sau).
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

/// Đọc văn bản thành mp3, ghi file tạm, trả về (đường dẫn file, văn bản
/// đã làm sạch tối đa 900 ký tự).
///
/// Ưu tiên TTS local: giọng Việt của lệnh `say` có sẵn trên macOS
/// (Linh, vi_VN — không cài thêm gì). Chỉ khi máy không có giọng Việt
/// (chưa tải trong System Settings → Accessibility → Spoken Content)
/// hoặc `say`/ffmpeg lỗi mới fallback sang Google TTS như cũ — log rõ
/// đường nào đang chạy, không im lặng.
pub async fn synthesize_tts(
    client: &reqwest::Client,
    text: &str,
) -> Result<(PathBuf, String), String> {
    let clean: String = text.trim().chars().take(NOI_MAX_CHARS).collect();
    if clean.is_empty() {
        return Err("empty text".to_string());
    }
    match local_vietnamese_voice().await {
        Some(voice) => match synthesize_with_say(&clean, &voice).await {
            Ok(path) => {
                println!("[tts] local say giong {voice}");
                return Ok((path, clean));
            }
            Err(e) => {
                println!("[tts] say loi ({e}) — fallback Google TTS");
            }
        },
        None => {
            println!("[tts] khong co giong Viet local (say) — fallback Google TTS");
        }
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
    fn lyric_cache_key_chuan_hoa() {
        assert_eq!(lyric_cache_key("Hello", "Adele"), "adele_hello");
        assert_eq!(
            lyric_cache_key("  Hello World! ", "Adele"),
            "adele_hello_world"
        );
        // Nghệ sĩ trống → chỉ còn tên bài (không `_` đầu).
        assert_eq!(lyric_cache_key("Hello", ""), "hello");
        // Ký tự không an toàn → `_`, gom `_` lặp, bỏ `_` cuối.
        assert_eq!(lyric_cache_key("A/B: C?", "X&Y"), "x_y_a_b_c");
        // Chữ Việt giữ nguyên (is_alphanumeric Unicode).
        assert_eq!(lyric_cache_key("Sơn Tùng", "M-TP"), "m_tp_sơn_tùng");
        // Rỗng cả hai → key rỗng (caller bỏ qua cache).
        assert_eq!(lyric_cache_key("", ""), "");
        // Key dài quá 120 ký tự thì cắt.
        let long = "a".repeat(200);
        assert!(lyric_cache_key(&long, "").chars().count() <= 120);
    }

    #[test]
    fn lyric_cache_put_get_vong_tron() {
        let dir = std::env::temp_dir()
            .join(format!("lyric_cache_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lines = vec!["dòng một".to_string(), "dòng hai".to_string()];
        // Miss trước khi put.
        assert_eq!(lyric_cache_get(&dir, "Hello", "Adele"), None);
        lyric_cache_put(&dir, "Hello", "Adele", &lines);
        assert_eq!(
            lyric_cache_get(&dir, "Hello", "Adele"),
            Some(lines.clone())
        );
        // Key không phân biệt hoa/thường và khoảng trắng thừa.
        assert_eq!(lyric_cache_get(&dir, "  HELLO ", "adele"), Some(lines));
        // Bài khác → miss.
        assert_eq!(lyric_cache_get(&dir, "Yellow", "Coldplay"), None);
        // File hỏng → None (không panic).
        std::fs::write(
            dir.join(format!("{}.json", lyric_cache_key("Hello", "Adele"))),
            b"{hong",
        )
        .unwrap();
        assert_eq!(lyric_cache_get(&dir, "Hello", "Adele"), None);
        // Lời rỗng không ghi.
        lyric_cache_put(&dir, "Rong", "Ai do", &[]);
        assert_eq!(lyric_cache_get(&dir, "Rong", "Ai do"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn find_lyrics_trung_cache_khong_cham_mang() {
        // Cache hit phải trả lời mà không gọi HTTP: client trỏ vào
        // host không tồn tại vẫn phải Ok.
        let dir = std::env::temp_dir()
            .join(format!("lyric_cache_hit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lines = vec!["la la".to_string()];
        lyric_cache_put(&dir, "Bai hat", "Ca si", &lines);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(200))
            .build()
            .unwrap();
        let got = find_lyrics(&client, &dir, "Bai hat", "Ca si").await;
        assert_eq!(got.unwrap(), lines);
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn parse_say_voices_lay_dung_ten_va_locale() {
        let out = "Albert              en_US    # Hello! My name is Albert.\nLinh                vi_VN    # Xin chào! Tên tôi là Linh.\nEddy (German (Germany)) de_DE    # Hallo! Ich heiße Eddy.\n";
        let voices = parse_say_voices(out);
        assert_eq!(voices.len(), 3);
        assert_eq!(voices[0], ("Albert".to_string(), "en_US".to_string()));
        assert_eq!(voices[1], ("Linh".to_string(), "vi_VN".to_string()));
        assert_eq!(voices[2].0, "Eddy (German (Germany))");
        assert_eq!(voices[2].1, "de_DE");
    }

    #[test]
    fn parse_say_voices_bo_dong_khong_locale() {
        let out = "Just some header\nSamantha            en_US    # Hello!\n";
        let voices = parse_say_voices(out);
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].0, "Samantha");
    }

    #[test]
    fn pick_vietnamese_voice_uu_tien_linh() {
        let voices = vec![
            ("Mai".to_string(), "vi_VN".to_string()),
            ("Linh".to_string(), "vi_VN".to_string()),
        ];
        assert_eq!(pick_vietnamese_voice(&voices).as_deref(), Some("Linh"));
    }

    #[test]
    fn pick_vietnamese_voice_khong_co_linh_lay_vi_khac() {
        let voices = vec![
            ("Samantha".to_string(), "en_US".to_string()),
            ("Linh (Enhanced)".to_string(), "vi_VN".to_string()),
        ];
        assert_eq!(
            pick_vietnamese_voice(&voices).as_deref(),
            Some("Linh (Enhanced)")
        );
    }

    #[test]
    fn pick_vietnamese_voice_khong_co_giong_viet() {
        let voices = vec![("Samantha".to_string(), "en_US".to_string())];
        assert_eq!(pick_vietnamese_voice(&voices), None);
    }

    /// Fake `say` end-to-end cho đường local: list giọng thì in danh
    /// sách có Linh; tổng hợp thì dùng ffmpeg tạo AIFF sine thật để đi
    /// hết pipeline say → ffmpeg → mp3, không chạm mạng.
    #[tokio::test]
    async fn synthesize_tts_dung_say_local_khi_co_giong_viet() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            eprintln!("SKIP fake-say: không có ffmpeg trong sandbox");
            return;
        }
        let dir = std::env::temp_dir()
            .join(format!("fake-say-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fake = dir.join("say");
        let script = r#"#!/bin/bash
if [ "$1" = "-v" ] && [ "$2" = "?" ]; then
  printf 'Samantha            en_US    # Hello!\nLinh                vi_VN    # Xin chào! Tên tôi là Linh.\n'
  exit 0
fi
out=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then out="$a"; fi
  prev="$a"
done
ffmpeg -y -v error -f lavfi -i "sine=frequency=440:duration=0.5" "$out"
"#;
        std::fs::write(&fake, script).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(
                &fake,
                std::fs::Permissions::from_mode(0o755),
            );
        }
        let old = std::env::var("SAY_BIN").ok();
        std::env::set_var("SAY_BIN", &fake);
        let client = reqwest::Client::new();
        let r = synthesize_tts(&client, "Xin chào các bạn").await;
        match old {
            Some(v) => std::env::set_var("SAY_BIN", v),
            None => std::env::remove_var("SAY_BIN"),
        }
        let (path, text) = r.expect("say local phải tổng hợp được mp3");
        assert_eq!(text, "Xin chào các bạn");
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("mp3"));
        assert!(std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 0);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn synthesize_tts_text_rong_loi_khong_cham_mang() {
        let client = reqwest::Client::new();
        let r = synthesize_tts(&client, "   ").await;
        assert_eq!(r.unwrap_err(), "empty text");
    }
}
