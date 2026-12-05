use serde::Serialize;
use serde_json::{json, Value};
use std::env;
use thiserror::Error;

#[derive(Error, Debug)]
enum TikTokError {
    #[error("missing URL argument")]
    MissingUrl,
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("invalid JSON response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("API error: {0}")]
    Api(String),
}

#[derive(Debug, Serialize)]
struct Author {
    nickname: String,
    avatar: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    title: String,
    author: Author,
    duration: i64,
    width: i64,
    height: i64,
    video_url: String,
    image_url: String,
    music_url: String,
}

fn as_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string().trim_matches('"').to_string(),
    }
}

fn as_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

/// Lấy metadata TikTok bằng cách gọi THẲNG trang video (không qua API
/// trung gian — TikWM đã xóa): GET trang với UA trình duyệt, trích
/// `itemStruct` từ script `__UNIVERSAL_DATA_FOR_REHYDRATION__`.
async fn fetch_tiktok(input_url: &str) -> Result<Output, TikTokError> {
    const OPEN: &str =
        "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">";
    let client = media::http_client::timed_client(10);
    let html = client
        .get(input_url)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let start = html
        .find(OPEN)
        .ok_or_else(|| TikTokError::Api("trang TikTok không trả dữ liệu video".to_string()))?;
    let json_start = start + OPEN.len();
    let end = html[json_start..]
        .find("</script>")
        .ok_or_else(|| TikTokError::Api("dữ liệu video TikTok không đầy đủ".to_string()))?;
    let parsed: Value = serde_json::from_str(&html[json_start..json_start + end])?;
    let data = parsed
        .pointer("/__DEFAULT_SCOPE__/webapp.video-detail/itemInfo/itemStruct")
        .ok_or_else(|| TikTokError::Api("missing data".to_string()))?;

    let author = data.get("author");
    let nickname = as_str(author.and_then(|a| a.get("nickname")));
    let avatar = as_str(author.and_then(|a| a.get("avatarThumb")));
    let video = data.get("video");
    let video_url = {
        let v = as_str(video.and_then(|v| v.get("playAddr")));
        if !v.is_empty() {
            v
        } else {
            as_str(video.and_then(|v| v.get("downloadAddr")))
        }
    };
    let image_url = {
        let v = as_str(video.and_then(|v| v.get("cover")));
        if !v.is_empty() {
            v
        } else {
            as_str(video.and_then(|v| v.get("originCover")))
        }
    };
    let music_url = as_str(data.get("music").and_then(|m| m.get("playUrl")));

    Ok(Output {
        title: as_str(data.get("desc")),
        author: Author { nickname, avatar },
        duration: as_i64(video.and_then(|v| v.get("duration"))),
        width: as_i64(video.and_then(|v| v.get("width"))),
        height: as_i64(video.and_then(|v| v.get("height"))),
        video_url,
        image_url,
        music_url,
    })
}

#[tokio::main]
async fn main() {
    let input = env::args().nth(1);
    let result = match input.as_deref() {
        Some(url) if !url.is_empty() => fetch_tiktok(url).await,
        _ => Err(TikTokError::MissingUrl),
    };

    match result {
        Ok(out) => match serde_json::to_string(&out) {
            Ok(s) => println!("{}", s),
            Err(e) => println!("{}", json!({"error": e.to_string()})),
        },
        Err(e) => {
            println!("{}", json!({"error": e.to_string()}));
        }
    }
}
