use serde::Serialize;
use serde_json::json;
use std::env;
use thiserror::Error;
use url::Url;

#[derive(Error, Debug)]
enum AutodownError {
    #[error("missing URL argument")]
    MissingUrl,
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("API error: {0}")]
    Api(String),
}

#[derive(Debug, Serialize)]
struct Output {
    platform: String,
    #[serde(rename = "mediaUrl")]
    media_url: String,
    #[serde(rename = "thumbnailUrl")]
    thumbnail_url: String,
    title: String,
    duration: i64,
    width: i64,
    height: i64,
    error: Option<String>,
}

fn as_str(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Null) | None => String::new(),
        Some(other) => other.to_string().trim_matches('"').to_string(),
    }
}
fn as_i64(v: Option<&serde_json::Value>) -> i64 {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn detect_platform(url: &str) -> String {
    let host = Url::parse(url).map(|u| u.host_str().unwrap_or("").to_lowercase()).unwrap_or_default();
    if host.contains("tiktok.com") { return "tiktok".into(); }
    if host.contains("youtube.com") || host == "youtu.be" { return "youtube".into(); }
    if host.contains("facebook.com") || host == "fb.watch" { return "facebook".into(); }
    if host.contains("instagram.com") { return "instagram".into(); }
    "generic".into()
}

fn extract_url(text: &str) -> Option<String> {
    let re = regex::Regex::new(r#"https?://[^\\s<>"'\\]]+"#).ok()?;
    re.find(text).map(|m| m.as_str().trim_end_matches(|c: char| ",;:!?".contains(c)).to_string())
}

/// TikTok: gọi THẲNG trang video (TikWM đã xóa) — trích `itemStruct`
/// từ script `__UNIVERSAL_DATA_FOR_REHYDRATION__` trong HTML.
async fn fetch_tiktok(client: &reqwest::Client, url: &str) -> Result<Output, AutodownError> {
    const OPEN: &str =
        "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">";
    let html = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let start = html
        .find(OPEN)
        .ok_or_else(|| AutodownError::Api("trang TikTok không trả dữ liệu video".into()))?;
    let json_start = start + OPEN.len();
    let end = html[json_start..]
        .find("</script>")
        .ok_or_else(|| AutodownError::Api("dữ liệu video TikTok không đầy đủ".into()))?;
    let resp: serde_json::Value = serde_json::from_str(&html[json_start..json_start + end])?;
    let d = resp
        .pointer("/__DEFAULT_SCOPE__/webapp.video-detail/itemInfo/itemStruct")
        .ok_or_else(|| AutodownError::Api("missing data".into()))?;
    let video = d.get("video");
    let video_url = {
        let v = as_str(video.and_then(|v| v.get("playAddr")));
        if !v.is_empty() {
            v
        } else {
            as_str(video.and_then(|v| v.get("downloadAddr")))
        }
    };
    let thumbnail = {
        let v = as_str(video.and_then(|v| v.get("cover")));
        if !v.is_empty() {
            v
        } else {
            as_str(video.and_then(|v| v.get("originCover")))
        }
    };
    Ok(Output {
        platform: "tiktok".into(),
        media_url: video_url,
        thumbnail_url: thumbnail,
        title: as_str(d.get("desc")),
        duration: as_i64(video.and_then(|v| v.get("duration"))),
        width: as_i64(video.and_then(|v| v.get("width"))),
        height: as_i64(video.and_then(|v| v.get("height"))),
        error: None,
    })
}

/// Lấy metadata qua oEmbed GỐC của từng nền tảng (không qua noembed).
/// - YouTube: `youtube.com/oembed` → title/author/thumbnail đầy đủ.
/// - Facebook: `facebook.com/plugins/oembed` → chỉ có author_name
///   (lấy làm title), không có thumbnail/duration.
/// - Instagram: oEmbed gốc đòi access token Meta (bot không có) nên
///   KHÔNG hỗ trợ ở binary này; đường autodown live (in-process)
///   vẫn xử lý Instagram qua yt-dlp → og-meta page-scan.
/// `media_url` = URL gốc (trước đây noembed cũng chỉ trả lại URL gốc).
async fn fetch_oembed(client: &reqwest::Client, url: &str, platform: &str) -> Result<Output, AutodownError> {
    let api = match platform {
        "youtube" => format!("https://www.youtube.com/oembed?url={}&format=json", { let e: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect(); e }),
        "facebook" => format!("https://www.facebook.com/plugins/oembed?url={}", { let e: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect(); e }),
        _ => return Err(AutodownError::Api(format!("unsupported platform: {platform}"))),
    };
    let resp: serde_json::Value = client.get(&api).send().await?.json().await?;
    let title = match platform {
        "facebook" => as_str(resp.get("author_name")),
        _ => as_str(resp.get("title")),
    };
    Ok(Output {
        platform: platform.into(),
        media_url: url.to_string(),
        thumbnail_url: as_str(resp.get("thumbnail_url")),
        title,
        duration: as_i64(resp.get("duration")),
        width: 0,
        height: 0,
        error: None,
    })
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    let text = args.get(1).cloned().unwrap_or_default();
    let client = media::http_client::timed_client(15);

    let url = match extract_url(&text) {
        Some(u) => u,
        None => { println!("{}", json!({"platform":"","mediaUrl":"","thumbnailUrl":"","title":"","duration":0,"width":0,"height":0,"error":"no URL found"})); return; }
    };
    let platform = detect_platform(&url);

    let result = match platform.as_str() {
        "tiktok" => fetch_tiktok(&client, &url).await,
        "youtube" | "facebook" => fetch_oembed(&client, &url, &platform).await,
        _ => Err(AutodownError::Api(format!("unsupported platform: {}", platform))),
    };

    match result {
        Ok(out) => println!("{}", serde_json::to_string(&out).unwrap_or_else(|e| json!({"error": e.to_string()}).to_string())),
        Err(e) => println!("{}", json!({"platform":platform,"mediaUrl":"","thumbnailUrl":"","title":"","duration":0,"width":0,"height":0,"error": e.to_string()})),
    }
}
