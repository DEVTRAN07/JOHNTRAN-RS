// Port từ core/music/models.js (bản JS cũ).
// Giữ nguyên định dạng thẻ text của bot để không đổi trải nghiệm người dùng.

use crate::Track;

pub const BRAND: &str = "ᴶᴼᴴᴺ ᵀᴿᴬᴺ";

pub use crate::{MusicError, Pending};

pub fn format_duration(seconds: i64) -> String {
    let total = seconds.max(0);
    let minutes = total / 60;
    let secs = total % 60;
    format!("{}:{:02}", minutes, secs)
}

pub fn create_track(
    id: impl Into<String>,
    title: impl Into<String>,
    artist: impl Into<String>,
    duration: i64,
    thumbnail: Option<String>,
    source: impl Into<String>,
    source_url: Option<String>,
    preview_url: Option<String>,
    plays: i64,
    likes: i64,
) -> Track {
    let title = title.into();
    let title = if title.trim().is_empty() {
        "Không rõ".to_string()
    } else {
        title.trim().to_string()
    };
    let artist = artist.into();
    let artist = if artist.trim().is_empty() {
        "Không rõ".to_string()
    } else {
        artist.trim().to_string()
    };
    Track {
        id: id.into(),
        title,
        artist,
        duration: duration.max(0),
        thumbnail,
        source: source.into(),
        source_url,
        plays,
        likes,
        preview_url,
    }
}

pub fn track_card(track: &Track, index: usize, total: usize) -> String {
    let duration = if track.duration > 0 {
        format_duration(track.duration)
    } else {
        "--:--".to_string()
    };
    let number = format!("{:>2}", index + 1);
    let counter = if total > 0 {
        format!(" ({}/{})", index + 1, total)
    } else {
        String::new()
    };
    format!(
        "{}. ♪ {}\n     ♫ {}\n     ⏱ {} • 📡 {}{}",
        number, track.title, track.artist, duration, track.source, counter
    )
}

pub fn track_header(query: &str, tracks: &[Track], source_label: &str) -> String {
    format!(
        "╭─「 {} • NHẠC 」\n│ 🔎 Từ khóa: {}\n│ 📡 Nguồn: {}\n│ 🎵 Tìm thấy: {} kết quả\n╰──────────◆",
        BRAND,
        query,
        source_label,
        tracks.len()
    )
}

pub fn now_playing_card(track: &Track) -> String {
    let duration = if track.duration > 0 {
        format_duration(track.duration)
    } else {
        "--:--".to_string()
    };
    format!(
        "╭─「 {} • ĐANG PHÁT 」\n│ ♪ {}\n│ ♫ {}\n│ ⏱ {} • 📡 {}\n╰──────────◆",
        BRAND, track.title, track.artist, duration, track.source
    )
}

pub fn pick_prompt() -> String {
    format!(
        "╭─「 {} • HƯỚNG DẪN 」\n│ 💡 Trả lời số thứ tự để tải bài hát\n│ Ví dụ: 1\n╰──────────◆",
        BRAND
    )
}
