//! commands — thư viện handler Rust in-process và metadata cho 77 lệnh.
//!
//! Các module bên dưới chứa logic theo nhóm (media, music, game, admin,
//! anti, hệ thống và tiện ích). Router dựng CmdCtx từ event Zalo, gọi
//! handler phù hợp rồi chuyển CmdReply / MediaOutcome sang Reply để gửi.
//! COMMAND_REGISTRY trong admin.rs là nguồn metadata dùng cho /menu,
//! /cmd và kiểm tra vai trò.
//!
//! Một số binary độc lập/compatibility vẫn nằm trong src/bin hoặc
//! crates/media/src/bin; router không còn dùng chúng làm tiến trình con
//! cho từng lệnh. Các dịch vụ runtime như bridge, message-cache và
//! supervisor vẫn là binary Rust riêng.

pub mod addcmds;
pub mod admin;
pub mod addword;
pub mod ask;
pub mod autocmds;
pub mod autodown_event;
pub mod checkapi;
pub mod daily_log;
pub mod dict;
pub mod eventcmds;
pub mod fun;
pub mod game_entry;
pub mod getdis;
pub mod getqr;
pub mod media;
pub mod metrics;
pub mod music;
pub mod mybank;
pub mod newcmds;
pub mod sent_registry;
pub mod stylecmd;
pub mod syscmds;
pub mod system;
pub mod themecmd;
pub mod tiktok;

// ── Quy ước gọi lệnh in-process (coordinator chốt — mọi module lệnh tuân theo) ──
// - Mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`.
// - Router (router) dựng CmdCtx từ dữ liệu nó có, gọi hàm lệnh, rồi chuyển
//   CmdReply sang Reply của nó để gửi đi. Không spawn binary cho mỗi lệnh.
// - `bot` là None khi router chưa được gắn ZaloBot đã login; lệnh nào cần gọi
//   API Zalo thì trả text lỗi rõ ràng khi bot là None (không panic, không unwrap).

use serde_json::Value;

// ── Dữ liệu trích từ event Zalo thô: mentions / quote (parseQuote) ──────────
// Port JS core/mediaReply.js (parseQuoteFallback) + core/mentions.js
// (extractMentions). listen.rs rút 1 lần từ event thô rồi truyền xuống
// router → CmdCtx; router KHÔNG parse lại từ text.
//   - Zalo gửi mentions dạng [{uid, pos, len, type}] hoặc object map
//     {uid: {...}}; pos/len tính bằng ĐƠN VỊ UTF-16 (JS string là UTF-16,
//     Rust String là UTF-8) nên tên hiển thị phải cắt bằng utf16_slice.
//   - quote nằm ở data.quote || data.dQuote || event.quote; attach có thể
//     là chuỗi JSON hoặc object; content là object (content thắng khi trùng key).
// LƯU Ý: `Mention`/`QuotedMedia` ở đây là bản đầy đủ, duy nhất trong
// crate — các bản rút gọn cũ ở syscmds.rs (Mention chỉ uid/name),
// media.rs (QuotedMedia chỉ video/image/file) và autocmds.rs (Mention
// chỉ pos/uid/len, dùng khi GỬI ĐI cho spam — Zalo chỉ cần pos/uid/len
// nên `name` để rỗng) đã gộp về đây; mọi lệnh dùng thẳng kiểu này,
// không chuyển đổi.

/// Một lượt tag/mention trong tin nhắn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mention {
    /// UID người được tag (đã lọc: 5+ chữ số, bỏ "0", bỏ trùng — như JS).
    pub uid: String,
    /// Tên hiển thị: displayName/name/dName trong event, nếu không có thì
    /// cắt từ nội dung tin tại [pos, pos+len] (đơn vị UTF-16), bỏ "@" đầu.
    pub name: String,
    /// Vị trí bắt đầu của "@Tên" trong nội dung, đơn vị UTF-16 (như JS).
    pub pos: usize,
    /// Độ dài của "@Tên", đơn vị UTF-16 (như JS).
    pub len: usize,
}

/// Sticker trong tin được reply (JS: sticker: {id, cateId, type}).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotedSticker {
    pub id: i64,
    pub cate_id: i64,
    pub sticker_type: i64,
}

/// Loại media chính của tin được reply — thứ tự ưu tiên như JS
/// `buildPlan` (getlink.js): video → ảnh → file; sticker khi không có
/// video/ảnh/file nhưng có sticker hợp lệ. GIF là cờ riêng `is_gif`
/// (như JS), không phải loại riêng.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuotedKind {
    #[default]
    None,
    Video,
    Image,
    File,
    Sticker,
}

/// Media của tin nhắn được reply — port đầy đủ JS `parseQuoteFallback`
/// (core/mediaReply.js). `None` = tin nhắn không reply gì.
#[derive(Debug, Clone, Default)]
pub struct QuotedMedia {
    pub video: Option<String>,
    pub image: Option<String>,
    pub file: Option<String>,
    pub thumb: Option<String>,
    /// URL WebP của sticker động (JS: webpUrl) — stk ưu tiên URL này.
    pub webp_url: Option<String>,
    pub sticker: Option<QuotedSticker>,
    pub is_sticker: bool,
    pub is_gif: bool,
    /// Nội dung tin được reply: quote.msg || content.title || quote.fromD.
    pub text: String,
    /// JS: pickUrl(merged, ["ext","fileExt","extension"]) — chỉ nhận khi
    /// giá trị là URL http(s) nên thực tế gần như luôn null (quirk của JS,
    /// giữ nguyên để khớp JS).
    pub ext: Option<String>,
    /// Tên file đính kèm nếu có (merged.fileName || merged.name ||
    /// merged.file_name). JS không giữ trường này (chỉ có content.title
    /// trong `text`) — thêm cho lệnh getvd/getlink hiển thị tên file.
    pub file_name: Option<String>,
}

impl QuotedMedia {
    /// Loại media chính — thứ tự như JS buildPlan.
    pub fn kind(&self) -> QuotedKind {
        if self.video.is_some() {
            QuotedKind::Video
        } else if self.image.is_some() {
            QuotedKind::Image
        } else if self.file.is_some() {
            QuotedKind::File
        } else if self.is_sticker {
            QuotedKind::Sticker
        } else {
            QuotedKind::None
        }
    }

    /// URL dùng chung: video || image || file (như getlink buildPlan).
    pub fn primary_url(&self) -> Option<&str> {
        self.video
            .as_deref()
            .or(self.image.as_deref())
            .or(self.file.as_deref())
    }

    /// URL cho stk: webpUrl → video → image → file (getQuotedMediaUrl).
    pub fn url_for_sticker(&self) -> Option<&str> {
        self.webp_url
            .as_deref()
            .or(self.video.as_deref())
            .or(self.image.as_deref())
            .or(self.file.as_deref())
    }
}

/// Tất cả dữ liệu trích từ 1 event tin nhắn — listen.rs rút 1 lần rồi
/// truyền xuống router → CmdCtx (router không parse lại).
#[derive(Debug, Clone, Default)]
pub struct EventFields {
    pub mentions: Vec<Mention>,
    pub quoted: Option<QuotedMedia>,
    pub quoted_uid: Option<String>,
    /// msgId của chính tin nhắn lệnh (để react ⏳/✅ như Python).
    pub msg_id: Option<String>,
    /// cliMsgId của chính tin nhắn lệnh.
    pub cli_msg_id: Option<String>,
}

/// Lấy id tin nhắn (chuỗi hoặc số, bỏ "" và "0") từ 1 field của event.
fn event_msg_id(event: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let v = event.pointer(&format!("/data/{key}")).or_else(|| event.get(*key))?;
        match v {
            Value::String(s) if !s.trim().is_empty() && s.trim() != "0" => {
                return Some(s.trim().to_string());
            }
            Value::Number(n) => {
                let n = n.as_u64()?;
                if n != 0 {
                    return Some(n.to_string());
                }
            }
            _ => {}
        }
    }
    None
}

fn is_http_url(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// Port JS `pickUrl` (core/mediaReply.js): duyệt keys theo thứ tự; nhận
/// string http(s) đầu tiên, đệ quy vào object lồng nhau với cùng keys.
fn pick_url(obj: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(v) = obj.get(*key) else {
            continue;
        };
        match v {
            Value::String(s) if is_http_url(s) => return Some(s.clone()),
            Value::Object(_) | Value::Array(_) => {
                if let Some(u) = pick_url(v, keys) {
                    return Some(u);
                }
            }
            _ => {}
        }
    }
    None
}

/// Ép chuỗi sang i64 theo JS `Number(x)`: trim, thập phân/scientific.
/// (Không hỗ trợ hex "0x.." — JS Number chấp nhận, Zalo thực tế không gửi.)
fn js_number_to_i64(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(i) = t.parse::<i64>() {
        return Some(i);
    }
    t.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .map(|f| f as i64)
}

/// Port JS `pickNum`: giá trị đầu tiên khác null/"" rồi ép sang số.
/// Khác JS 1 điểm nhỏ có chủ ý: giá trị không ép được số thì thử key tiếp
/// theo (JS trả NaN và dừng — NaN đó chỉ làm hasSticker sai, không hơn).
fn pick_num(obj: &Value, keys: &[&str]) -> Option<i64> {
    for key in keys {
        let Some(v) = obj.get(*key) else {
            continue;
        };
        match v {
            Value::Null => continue,
            Value::String(s) if s.is_empty() => continue,
            Value::String(s) => {
                if let Some(n) = js_number_to_i64(s) {
                    return Some(n);
                }
            }
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return Some(i);
                }
                if let Some(f) = n.as_f64() {
                    return Some(f as i64);
                }
            }
            Value::Bool(b) => return Some(if *b { 1 } else { 0 }),
            _ => continue,
        }
    }
    None
}

/// Port đúng nhánh webp của JS parseQuoteFallback:
/// string → thử JSON.parse (chuỗi JSON / object JSON {"url"}) — parse
/// được mà không ra URL http thì DỪNG (không thử lại raw như chuỗi thường);
/// parse lỗi → raw là URL http thì nhận. Object → lấy .url.
fn parse_webp(webp: Option<&Value>) -> Option<String> {
    match webp {
        Some(Value::String(raw)) => {
            let raw = raw.trim();
            if raw.is_empty() {
                return None;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
                let candidate = match &parsed {
                    Value::String(s) => Some(s.clone()),
                    Value::Object(_) => parsed
                        .get("url")
                        .and_then(|u| u.as_str())
                        .map(|s| s.to_string()),
                    _ => None,
                };
                return candidate.filter(|c| is_http_url(c));
            }
            if is_http_url(raw) {
                Some(raw.to_string())
            } else {
                None
            }
        }
        Some(v @ Value::Object(_)) => v
            .get("url")
            .and_then(|u| u.as_str())
            .filter(|u| is_http_url(u))
            .map(|u| u.to_string()),
        _ => None,
    }
}

/// `\.gif(\?|$)` trên URL (JS kiểm tra trên video || image || file —
/// chỉ 1 URL đầu tiên có, không phải bất kỳ URL nào).
fn gif_url(u: &str) -> bool {
    let base = u.split('?').next().unwrap_or(u);
    base.to_ascii_lowercase().ends_with(".gif")
}

/// Port JS `parseQuoteFallback` (core/mediaReply.js). Trả None khi event
/// không có quote (data.quote || data.dQuote || event.quote).
pub fn parse_quote(event: &Value) -> Option<QuotedMedia> {
    let data = event.get("data").unwrap_or(event);
    let quote = data
        .get("quote")
        .or_else(|| data.get("dQuote"))
        .or_else(|| event.get("quote"))?;
    if quote.is_null() {
        return None;
    }

    // attach: chuỗi JSON (lỗi parse → {} như JS) hoặc object.
    let attach: Value = match quote.get("attach") {
        Some(Value::String(s)) => {
            serde_json::from_str(s).unwrap_or(Value::Object(serde_json::Map::new()))
        }
        Some(v @ Value::Object(_)) => v.clone(),
        _ => Value::Object(serde_json::Map::new()),
    };
    let content: Value = match quote.get("content") {
        Some(v @ Value::Object(_)) => v.clone(),
        _ => Value::Object(serde_json::Map::new()),
    };
    // merged = {...attach, ...content} (content thắng khi trùng key).
    let mut merged_map = attach.as_object().cloned().unwrap_or_default();
    if let Some(c) = content.as_object() {
        for (k, v) in c {
            merged_map.insert(k.clone(), v.clone());
        }
    }
    let merged = Value::Object(merged_map);

    let video = pick_url(
        &merged,
        &["playUrl", "videoUrl", "videoUrlV2", "mp4Url", "src", "url", "href"],
    );
    let image = pick_url(
        &merged,
        &[
            // ORIGINAL trước: ảnh quote gửi lại phải lấy bản gốc, không
            // lấy bản Thường/HD đã nén (quyết định: mọi ảnh bot gửi đều
            // dạng gốc). normalUrl/hdUrl/thumbUrl chỉ là fallback.
            "photoUrl", "imageUrl", "oriUrl", "normalUrl", "hdUrl", "thumbUrl", "thumb", "url",
            "href",
        ],
    );
    // File đính kèm: fileUrl (URL file trực tiếp) rồi oriUrl (gốc),
    // normalUrl chỉ là fallback khi không có bản gốc.
    let file = pick_url(&merged, &["fileUrl", "oriUrl", "normalUrl", "file", "href", "url"]);
    let thumb = pick_url(&merged, &["thumbUrl", "thumbnailUrl", "thumb", "previewUrl"]);
    let webp_url = parse_webp(merged.get("webp"));

    let sticker_id = pick_num(&merged, &["stickerId", "id", "sId"]);
    let cate_id = pick_num(&merged, &["cateId", "cate", "catId"]);
    let sticker_type = pick_num(&merged, &["stickerType", "stype", "type"]);
    let has_sticker = sticker_id.is_some() && cate_id.map_or(false, |c| c > 0);
    let sticker = if has_sticker {
        Some(QuotedSticker {
            id: sticker_id.unwrap_or(0),
            cate_id: cate_id.unwrap_or(0),
            sticker_type: sticker_type.unwrap_or(0),
        })
    } else {
        None
    };

    // text = quote.msg || content.title || quote.fromD (trim như JS).
    // Chuỗi rỗng là falsy trong JS nên rơi xuống trường tiếp theo.
    let text = quote
        .get("msg")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            content
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            quote
                .get("fromD")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .trim()
        .to_string();

    // JS: ext = pickUrl(...) — chỉ nhận khi là URL http(s) (xem quirk ở struct).
    let ext = pick_url(&merged, &["ext", "fileExt", "extension"]);
    let is_gif = ext
        .as_deref()
        .map_or(false, |e| e.to_ascii_lowercase().contains("gif"))
        || video
            .as_deref()
            .or(image.as_deref())
            .or(file.as_deref())
            .map_or(false, gif_url);

    let file_name = ["fileName", "name", "file_name"]
        .iter()
        .find_map(|k| merged.get(*k))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string());

    Some(QuotedMedia {
        video,
        image,
        file,
        thumb,
        webp_url,
        sticker,
        is_sticker: has_sticker,
        is_gif,
        text,
        ext,
        file_name,
    })
}

/// UID người gửi tin được reply — port JS `getQuotedOwnerId`
/// (core/stk/command.js): quote.ownerId || quote.uidFrom || quote.uid.
/// Trả None khi quote không có 3 trường này (KHÔNG fallback về người gửi
/// lệnh như stk — lệnh nào cần fallback thì tự làm như JS của nó:
/// card.js fallback về chính mình, stk fallback về tác giả lệnh).
pub fn parse_quoted_uid(event: &Value) -> Option<String> {
    let data = event.get("data").unwrap_or(event);
    let quote = data
        .get("quote")
        .or_else(|| data.get("dQuote"))
        .or_else(|| event.get("quote"))?;
    for key in ["ownerId", "uidFrom", "uid"] {
        let Some(v) = quote.get(key) else {
            continue;
        };
        match v {
            Value::String(s) if !s.trim().is_empty() && s.trim() != "0" => {
                return Some(s.trim().to_string())
            }
            Value::Number(n) => {
                if let Some(i) = n.as_u64() {
                    if i != 0 {
                        return Some(i.to_string());
                    }
                }
            }
            _ => continue,
        }
    }
    None
}

/// Cắt chuỗi theo đơn vị UTF-16 như JS `String.slice` (Zalo gửi pos/len
/// theo UTF-16 code units; Rust String là UTF-8 nên phải đổi đơn vị).
/// Ngoài biên → clamp, không panic; surrogate lẻ → U+FFFD.
pub fn utf16_slice(text: &str, pos: usize, len: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = pos.min(units.len());
    let end = pos.saturating_add(len).min(units.len());
    if start >= end {
        return String::new();
    }
    String::from_utf16_lossy(&units[start..end])
}

fn push_mention(
    out: &mut Vec<Mention>,
    text: &str,
    uid: &str,
    pos: usize,
    len: usize,
    name_hint: &str,
) {
    let id = uid.trim();
    // JS extractMentions: bỏ rỗng, "0", uid < 5 chữ số hoặc không phải số,
    // bỏ trùng (giữ thứ tự xuất hiện).
    if id.is_empty() || id == "0" || id.len() < 5 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return;
    }
    if out.iter().any(|m| m.uid == id) {
        return;
    }
    let name = if !name_hint.trim().is_empty() {
        name_hint.trim().to_string()
    } else if len > 0 {
        utf16_slice(text, pos, len)
            .trim_start_matches('@')
            .trim()
            .to_string()
    } else {
        String::new()
    };
    out.push(Mention {
        uid: id.to_string(),
        name,
        pos,
        len,
    });
}

/// Port JS `extractMentions` (core/mentions.js): nguồn data.mentions ||
/// data.quote.mentions; dạng mảng [{uid, pos, len, ...}] hoặc object map
/// {key: {uid, ...}} (uid lấy từ value.uid, nếu không có thì lấy key).
/// Tên hiển thị: displayName || name || dName trong object mention, nếu
/// không có thì cắt từ nội dung tin bằng pos/len (đơn vị UTF-16).
pub fn parse_mentions(event: &Value, text: &str) -> Vec<Mention> {
    let data = event.get("data").unwrap_or(event);
    let source = data
        .get("mentions")
        .or_else(|| data.get("quote").and_then(|q| q.get("mentions")));
    let Some(source) = source else {
        return Vec::new();
    };
    let source_owned;
    let source = match source {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(parsed) => {
                source_owned = parsed;
                &source_owned
            }
            Err(_) => return Vec::new(),
        },
        other => other,
    };
    let mut out: Vec<Mention> = Vec::new();
    match source {
        Value::Array(items) => {
            for m in items {
                let uid = match m.get("uid") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => continue,
                };
                let pos = m.get("pos").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let len = m.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let name_hint = m
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .or_else(|| m.get("name").and_then(|v| v.as_str()))
                    .or_else(|| m.get("dName").and_then(|v| v.as_str()))
                    .unwrap_or("");
                push_mention(&mut out, text, &uid, pos, len, name_hint);
            }
        }
        Value::Object(map) => {
            for (key, v) in map {
                let uid = v
                    .get("uid")
                    .and_then(|u| u.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| v.get("uid").and_then(|u| u.as_u64()).map(|n| n.to_string()))
                    .unwrap_or_else(|| key.clone());
                let (pos, len, name_hint) = if v.is_object() {
                    (
                        v.get("pos").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
                        v.get("len").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
                        v.get("displayName")
                            .and_then(|x| x.as_str())
                            .or_else(|| v.get("name").and_then(|x| x.as_str()))
                            .or_else(|| v.get("dName").and_then(|x| x.as_str()))
                            .unwrap_or(""),
                    )
                } else {
                    (0, 0, "")
                };
                push_mention(&mut out, text, &uid, pos, len, name_hint);
            }
        }
        _ => {}
    }
    out
}

/// Rút cả 3 field event 1 lần từ payload thô Message/GroupMessage.
/// `text` là nội dung tin đầy đủ (để cắt tên mention theo pos/len).
pub fn parse_event_fields(event: &Value, text: &str) -> EventFields {
    EventFields {
        mentions: parse_mentions(event, text),
        quoted: parse_quote(event),
        quoted_uid: parse_quoted_uid(event),
        msg_id: event_msg_id(event, &["msgId"]),
        cli_msg_id: event_msg_id(event, &["cliMsgId"]),
    }
}

/// Dữ liệu chung mọi lệnh in-process nhận được từ router.
pub struct CmdCtx<'a> {
    pub thread_id: &'a str,
    pub is_group: bool,
    pub uid_from: &'a str,
    /// Tên hiển thị của người gửi (dName — router điền từ
    /// `requester_profile`, xem ghi chú TÍCH HỢP ở cuối lib này).
    /// Rỗng = chưa có tên: các lệnh game dùng
    /// [`CmdCtx::sender_display_name`] để fallback về `uid_from`.
    pub sender_name: String,
    pub args: Vec<String>,
    pub config: &'a config::Config,
    pub thread_store: &'a store::ThreadStore,
    pub bot: Option<&'a zalo::ZaloBot>,
    pub started_at: std::time::Instant,
    /// Mentions trong tin nhắn (uid + tên + vị trí UTF-16) — listen rút sẵn.
    pub mentions: Vec<Mention>,
    /// Media của tin được reply (None = không reply gì).
    pub quoted: Option<QuotedMedia>,
    /// UID người gửi tin được reply (None = không reply / không rõ).
    pub quoted_uid: Option<String>,
    /// msgId của chính tin nhắn lệnh (để react ⏳/✅ như Python).
    pub msg_id: Option<String>,
    /// cliMsgId của chính tin nhắn lệnh.
    pub cli_msg_id: Option<String>,
    /// `true` khi ctx này tới từ nước đi bằng tin nhắn thường (router
    /// `handle_plain_message`, vd gõ "3b" để đánh bài) chứ không phải
    /// lệnh có prefix. Game đã lên web: các handler game trả
    /// `CmdReply::None` khi cờ này bật (không chơi trong chat nữa,
    /// cũng không spam card entry cho mỗi nước gõ).
    pub plain_game_move: bool,
}

impl<'a> CmdCtx<'a> {
    /// Dựng CmdCtx đầy đủ — router gọi 1 lần mỗi lệnh (điểm tích hợp:
    /// xem ghi chú TÍCH HỢP ở apps/john-tran/src/listen.rs).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        thread_id: &'a str,
        is_group: bool,
        uid_from: &'a str,
        args: Vec<String>,
        config: &'a config::Config,
        thread_store: &'a store::ThreadStore,
        bot: Option<&'a zalo::ZaloBot>,
        started_at: std::time::Instant,
        fields: EventFields,
    ) -> Self {
        Self {
            thread_id,
            is_group,
            uid_from,
            // Router Wave 2 điền sau bằng `with_sender_name` (giữ chữ ký
            // `new` ổn định để router hiện tại không phải sửa).
            sender_name: String::new(),
            args,
            config,
            thread_store,
            bot,
            started_at,
            mentions: fields.mentions,
            quoted: fields.quoted,
            quoted_uid: fields.quoted_uid,
            msg_id: fields.msg_id,
            cli_msg_id: fields.cli_msg_id,
            plain_game_move: false,
        }
    }

    /// Gắn dữ liệu trích từ event thô vào ctx đã dựng (builder).
    pub fn with_event_fields(mut self, fields: EventFields) -> Self {
        self.mentions = fields.mentions;
        self.quoted = fields.quoted;
        self.quoted_uid = fields.quoted_uid;
        self.msg_id = fields.msg_id;
        self.cli_msg_id = fields.cli_msg_id;
        self
    }

    /// Gắn tên hiển thị của người gửi (dName) vào ctx (builder — router
    /// gọi sau `new`, với tên lấy từ `requester_profile`; xem ghi chú
    /// TÍCH HỢP cho worker router Wave 2 ở cuối file).
    pub fn with_sender_name(mut self, name: impl Into<String>) -> Self {
        self.sender_name = name.into();
        self
    }

    /// Đánh dấu ctx tới từ nước đi bằng tin nhắn thường (router
    /// `handle_plain_message` gọi sau `new`).
    pub fn with_plain_game_move(mut self, value: bool) -> Self {
        self.plain_game_move = value;
        self
    }

    /// Tên hiển thị của người gửi cho các lệnh game: `sender_name` khi
    /// có, ngược lại fallback về UID (router chưa điền tên / tra cứu
    /// lỗi). Tên chỉ có khoảng trắng cũng coi như chưa có.
    pub fn sender_display_name(&self) -> &str {
        if self.sender_name.trim().is_empty() {
            self.uid_from
        } else {
            self.sender_name.trim()
        }
    }
}

/// Kết quả trả về của một lệnh in-process; router chuyển thẳng sang Reply.
pub enum CmdReply {
    Text(String),
    Attachment {
        text: String,
        file: std::path::PathBuf,
    },
    /// File ảnh kèm caption + tag người đến lượt (vd card bàn Tiến Lên
    /// kèm mention người tới lượt — JS `buildTurnMentionCaption`).
    /// Router chuyển sang `Reply::AttachmentWithMentions`.
    AttachmentWithMentions {
        text: String,
        file: std::path::PathBuf,
        mentions: Vec<zalo::SendMention>,
    },
    /// File ảnh kèm caption, tự thu hồi sau `recall_secs` giây (tb 1 của
    /// /style: thẻ RTF tự hủy 8s — user chốt 2026-11-27 ~21:47).
    /// Router chuyển sang `Reply::AttachmentRecall` (listen.rs hẹn
    /// `undo_message` sau khi gửi xong, dùng id tin đã gửi).
    AttachmentRecall {
        text: String,
        file: std::path::PathBuf,
        recall_secs: u64,
    },
    /// File ảnh kèm caption + 1 tin text gửi RIÊNG ngay sau card
    /// (DESIGN.md §2c — link game Funnel gửi riêng dạng xem trước
    /// link, không nhét vào card). `followup` là nội dung tin text
    /// riêng (đã gồm tag người gọi + JOHNTRAN + URL trần).
    /// Router chuyển sang `Reply::AttachmentWithFollowupText`;
    /// listen.rs gửi card trước, tin link sau, đúng thứ tự.
    AttachmentWithFollowupText {
        text: String,
        file: std::path::PathBuf,
        followup: String,
    },
    /// File voice (AAC, chuẩn voice Zalo — JS gửi qua api.sendVoice).
    /// Router chuyển sang Reply: hiện tại router map Voice → Attachment
    /// như /noi (xem router, nhánh NoiOutcome::Voice); Reply::Voice
    /// riêng + ZaloBot::send_voice (zalo) là phase sau.
    Voice {
        text: String,
        file: std::path::PathBuf,
    },
    None,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx_for_test() -> CmdCtx<'static> {
        let config = Box::leak(Box::new(config::Config::default()));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/jt-lib-test-store.json"),
        }));
        CmdCtx::new(
            "123",
            true,
            "100",
            vec![],
            config,
            thread_store,
            None,
            std::time::Instant::now(),
            EventFields::default(),
        )
    }

    // ── parse_quote ──

    #[test]
    fn quote_anh_tu_attach_chuoi_json() {
        let ev = json!({"data": {"quote": {
            "attach": "{\"photoUrl\": \"https://cdn.example/a.jpg\", \"thumbUrl\": \"https://cdn.example/t.jpg\"}",
            "msg": "ảnh này"
        }}});
        let q = parse_quote(&ev).expect("phải parse được quote");
        assert_eq!(q.image.as_deref(), Some("https://cdn.example/a.jpg"));
        assert_eq!(q.thumb.as_deref(), Some("https://cdn.example/t.jpg"));
        assert_eq!(q.kind(), QuotedKind::Image);
        assert_eq!(q.primary_url(), Some("https://cdn.example/a.jpg"));
        assert_eq!(q.text, "ảnh này");
        assert!(!q.is_gif);
        assert!(!q.is_sticker);
    }

    #[test]
    fn quote_video_uu_tien_play_url() {
        // attach dạng object (không phải chuỗi JSON) + cả video lẫn ảnh.
        let ev = json!({"data": {"quote": {"attach": {
            "playUrl": "https://cdn.example/v.mp4",
            "photoUrl": "https://cdn.example/a.jpg"
        }}}});
        let q = parse_quote(&ev).unwrap();
        assert_eq!(q.video.as_deref(), Some("https://cdn.example/v.mp4"));
        assert_eq!(q.kind(), QuotedKind::Video);
        assert_eq!(q.primary_url(), Some("https://cdn.example/v.mp4"));
    }

    #[test]
    fn quote_file_va_ten_file() {
        let ev = json!({"data": {"quote": {"attach": {
            "fileUrl": "https://cdn.example/doc.zip",
            "fileName": "doc.zip"
        }}}});
        let q = parse_quote(&ev).unwrap();
        assert_eq!(q.file.as_deref(), Some("https://cdn.example/doc.zip"));
        assert_eq!(q.kind(), QuotedKind::File);
        assert_eq!(q.file_name.as_deref(), Some("doc.zip"));
    }

    #[test]
    fn quote_khong_co_tra_none() {
        assert!(parse_quote(&json!({"data": {}})).is_none());
        assert!(parse_quote(&json!({"data": {"quote": null}})).is_none());
        assert!(parse_quote(&json!({})).is_none());
    }

    #[test]
    fn quote_dquote_fallback() {
        let ev = json!({"data": {"dQuote": {"attach": {"videoUrl": "https://cdn.example/v.mp4"}}}});
        assert_eq!(
            parse_quote(&ev).unwrap().video.as_deref(),
            Some("https://cdn.example/v.mp4")
        );
    }

    #[test]
    fn quote_webp_ba_dang_nhu_js() {
        let url = "https://files.zdn.vn/stickers/direct.webp?token=x";
        // 1) webp là URL thẳng.
        let attach = serde_json::json!({"webp": url}).to_string();
        let ev = json!({"data": {"quote": {"attach": attach}}});
        assert_eq!(parse_quote(&ev).unwrap().webp_url.as_deref(), Some(url));
        // 2) webp là chuỗi JSON {"url": ...}.
        let attach = serde_json::json!({"webp": serde_json::json!({"url": url}).to_string()}).to_string();
        let ev = json!({"data": {"quote": {"attach": attach}}});
        assert_eq!(parse_quote(&ev).unwrap().webp_url.as_deref(), Some(url));
        // 3) webp là object {url}.
        let ev = json!({"data": {"quote": {"attach": {"webp": {"url": url}}}}});
        assert_eq!(parse_quote(&ev).unwrap().webp_url.as_deref(), Some(url));
        // 4) webp hỏng vẫn giữ fallback ảnh (như tests/mediaReply.test.js).
        let image = "https://files.zdn.vn/images/photo.png";
        let ev = json!({"data": {"quote": {"attach": {"webp": "not-json-or-url", "photoUrl": image}}}});
        let q = parse_quote(&ev).unwrap();
        assert_eq!(q.webp_url, None);
        assert_eq!(q.image.as_deref(), Some(image));
    }

    #[test]
    fn quote_sticker_va_gif() {
        let ev = json!({"data": {"quote": {"attach": {
            "stickerId": 123, "cateId": 5, "stickerType": 1,
            "webp": "https://cdn.example/s.webp"
        }}}});
        let q = parse_quote(&ev).unwrap();
        assert!(q.is_sticker);
        assert_eq!(
            q.sticker,
            Some(QuotedSticker { id: 123, cate_id: 5, sticker_type: 1 })
        );
        assert_eq!(q.kind(), QuotedKind::Sticker);
        assert_eq!(
            q.url_for_sticker(),
            Some("https://cdn.example/s.webp")
        );
        // cateId = 0 → không phải sticker (như JS: cateId > 0).
        let ev = json!({"data": {"quote": {"attach": {"stickerId": 1, "cateId": 0}}}});
        assert!(!parse_quote(&ev).unwrap().is_sticker);
        // GIF qua đuôi .gif trong URL (video vẫn là loại Video như buildPlan).
        let ev = json!({"data": {"quote": {"attach": {"videoUrl": "https://cdn.example/a.gif?x=1"}}}});
        let q = parse_quote(&ev).unwrap();
        assert!(q.is_gif);
        assert_eq!(q.kind(), QuotedKind::Video);
    }

    #[test]
    fn quote_text_msg_title_fromd() {
        let ev = json!({"data": {"quote": {
            "content": {"title": "Tiêu đề"}, "msg": "  Tin gốc  "
        }}});
        assert_eq!(parse_quote(&ev).unwrap().text, "Tin gốc");
        let ev = json!({"data": {"quote": {"content": {"title": "Tiêu đề"}}}});
        assert_eq!(parse_quote(&ev).unwrap().text, "Tiêu đề");
        let ev = json!({"data": {"quote": {"fromD": "Người gửi"}}});
        assert_eq!(parse_quote(&ev).unwrap().text, "Người gửi");
    }

    #[test]
    fn quote_pick_url_de_quy_object_long() {
        // pickUrl đệ quy khi giá trị của 1 key là object (như JS).
        let ev = json!({"data": {"quote": {"attach": {
            "photoUrl": {"normalUrl": "https://cdn.example/n.jpg"}
        }}}});
        assert_eq!(
            parse_quote(&ev).unwrap().image.as_deref(),
            Some("https://cdn.example/n.jpg")
        );
    }

    // ── quoted_uid ──

    #[test]
    fn quoted_uid_thu_tu_uu_tien() {
        let ev = json!({"data": {"quote": {"ownerId": "111", "uidFrom": "222", "uid": "333"}}});
        assert_eq!(parse_quoted_uid(&ev).as_deref(), Some("111"));
        let ev = json!({"data": {"quote": {"uidFrom": "222", "uid": "333"}}});
        assert_eq!(parse_quoted_uid(&ev).as_deref(), Some("222"));
        let ev = json!({"data": {"quote": {"uid": "333"}}});
        assert_eq!(parse_quoted_uid(&ev).as_deref(), Some("333"));
        assert_eq!(parse_quoted_uid(&json!({"data": {}})), None);
    }

    // ── mentions + UTF-16 ──

    #[test]
    fn mentions_mang_pos_len_cat_ten() {
        let text = "Chào @An nhé";
        let ev = json!({"data": {"mentions": [{"uid": "123456", "pos": 5, "len": 3, "type": 0}]}});
        let ms = parse_mentions(&ev, text);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].uid, "123456");
        assert_eq!(ms[0].name, "An");
        assert_eq!(ms[0].pos, 5);
        assert_eq!(ms[0].len, 3);
    }

    #[test]
    fn mentions_utf16_voi_emoji_truoc_tag() {
        // "Hi 😀 @An chào": 😀 chiếm 2 đơn vị UTF-16, 1 char Rust, 4 byte.
        // UTF-16: H0 i1 ' '2 😀3-4 ' '5 @6 A7 n8 → "@An" ở [6..9].
        let text = "Hi 😀 @An chào";
        assert_eq!(utf16_slice(text, 6, 3), "@An");
        // Cắt theo char (sai): char[6] là 'A' → "An ".
        let by_chars: String = text.chars().skip(6).take(3).collect();
        assert_eq!(by_chars, "An ");
        // Cắt theo byte (sai): byte[6] nằm giữa emoji.
        let by_bytes = String::from_utf8_lossy(&text.as_bytes()[6..9]).into_owned();
        assert_ne!(by_bytes, "@An");

        let ev = json!({"data": {"mentions": [{"uid": "654321", "pos": 6, "len": 3}]}});
        let ms = parse_mentions(&ev, text);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].name, "An");
    }

    #[test]
    fn mentions_dang_object_map_bo_trung_va_uid_sai() {
        let text = "@An và @Bình";
        let ev = json!({"data": {"mentions": {
            "123456": {"uid": "123456", "pos": 0, "len": 3},
            "654321": {"uid": "654321", "pos": 7, "len": 5},
            "dup": {"uid": "123456"},
            "bad": {"uid": "0"},
            "short": {"uid": "123"},
            "nondigit": {"uid": "abcde"}
        }}});
        let ms = parse_mentions(&ev, text);
        let uids: Vec<&str> = ms.iter().map(|m| m.uid.as_str()).collect();
        assert_eq!(uids.len(), 2);
        assert!(uids.contains(&"123456"));
        assert!(uids.contains(&"654321"));
        let by_uid = |u: &str| ms.iter().find(|m| m.uid == u).unwrap();
        assert_eq!(by_uid("123456").name, "An");
        assert_eq!(by_uid("654321").name, "Bình");
    }

    #[test]
    fn mentions_tu_quote_va_display_name_uu_tien() {
        let ev = json!({"data": {"quote": {"mentions": [{"uid": "777777", "pos": 0, "len": 2}]}}});
        let ms = parse_mentions(&ev, "@X");
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].uid, "777777");
        assert_eq!(ms[0].name, "X");

        let ev = json!({"data": {"mentions": [{"uid": "123456", "pos": 0, "len": 3, "displayName": "An Nguyễn"}]}});
        assert_eq!(parse_mentions(&ev, "@An")[0].name, "An Nguyễn");
    }

    #[test]
    fn utf16_slice_ngoai_bien() {
        assert_eq!(utf16_slice("abc", 10, 5), "");
        assert_eq!(utf16_slice("abc", 1, 99), "bc");
        assert_eq!(utf16_slice("", 0, 1), "");
        assert_eq!(utf16_slice("abc", 3, 0), "");
    }

    // ── parse_event_fields + CmdCtx + chuyển đổi ──

    #[test]
    fn parse_event_fields_day_du() {
        let ev = json!({
            "threadId": "t1",
            "data": {
                "uidFrom": "999",
                "content": "Chào @An nhé",
                "mentions": [{"uid": "123456", "pos": 5, "len": 3}],
                "quote": {"ownerId": "555", "attach": {"photoUrl": "https://cdn.example/a.jpg"}, "msg": "gốc"}
            }
        });
        let f = parse_event_fields(&ev, "Chào @An nhé");
        assert_eq!(f.mentions.len(), 1);
        assert_eq!(f.mentions[0].name, "An");
        assert_eq!(
            f.quoted.as_ref().unwrap().image.as_deref(),
            Some("https://cdn.example/a.jpg")
        );
        assert_eq!(f.quoted_uid.as_deref(), Some("555"));
        // Ảnh quote có cả oriUrl (gốc) lẫn normalUrl (Thường) -> lấy gốc.
        let ev2 = json!({
            "threadId": "t1",
            "data": {
                "uidFrom": "999",
                "content": "x",
                "quote": {"ownerId": "555", "attach": {"normalUrl": "https://cdn.example/n.jpg", "oriUrl": "https://cdn.example/o.jpg", "hdUrl": "https://cdn.example/h.jpg"}, "msg": "gốc"}
            }
        });
        let f2 = parse_event_fields(&ev2, "x");
        assert_eq!(
            f2.quoted.as_ref().unwrap().image.as_deref(),
            Some("https://cdn.example/o.jpg")
        );
    }

    #[test]
    fn ctx_new_va_with_event_fields() {
        let fields = EventFields {
            mentions: vec![Mention {
                uid: "1".into(),
                name: "An".into(),
                pos: 0,
                len: 3,
            }],
            quoted: Some(QuotedMedia {
                image: Some("https://x/y.jpg".into()),
                ..Default::default()
            }),
            quoted_uid: Some("9".into()),
            msg_id: None,
            cli_msg_id: None,
        };
        let ctx = CmdCtx::new(
            "t",
            true,
            "100",
            vec!["a".into()],
            Box::leak(Box::new(config::Config::default())),
            Box::leak(Box::new(store::ThreadStore {
                store: store::Store::new_json("/tmp/jt-lib-test-store.json"),
            })),
            None,
            std::time::Instant::now(),
            fields,
        );
        assert_eq!(ctx.mentions.len(), 1);
        assert_eq!(ctx.quoted.as_ref().unwrap().kind(), QuotedKind::Image);
        assert_eq!(ctx.quoted_uid.as_deref(), Some("9"));

        // with_event_fields ghi đè field mặc định.
        let ctx2 = ctx_for_test().with_event_fields(EventFields {
            mentions: vec![Mention {
                uid: "2".into(),
                name: "Bình".into(),
                pos: 0,
                len: 5,
            }],
            quoted: None,
            quoted_uid: Some("8".into()),
            msg_id: None,
            cli_msg_id: None,
        });
        assert_eq!(ctx2.mentions[0].name, "Bình");
        assert_eq!(ctx2.quoted_uid.as_deref(), Some("8"));
        assert!(ctx2.quoted.is_none());
    }

    #[test]
    fn sender_display_name_fallback_uid_khi_chua_co_ten() {
        // Router chưa điền tên (new() mặc định rỗng) → dùng UID.
        let ctx = ctx_for_test();
        assert_eq!(ctx.sender_display_name(), "100");
        // with_sender_name điền tên → dùng tên; tên toàn khoảng trắng
        // vẫn fallback về UID.
        let ctx = ctx.with_sender_name("  An  ");
        assert_eq!(ctx.sender_display_name(), "An");
        let ctx = ctx_for_test().with_sender_name("   ");
        assert_eq!(ctx.sender_display_name(), "100");
    }

    #[test]
    fn kieu_day_du_dung_chung_khong_can_chuyen_doi() {
        // Sau khi gộp kiểu: media/syscmds dùng thẳng kiểu đầy đủ ở lib.rs,
        // không còn bản rút gọn hay hàm chuyển đổi.
        let q = QuotedMedia {
            video: Some("https://x/v.mp4".into()),
            image: Some("https://x/a.jpg".into()),
            file: Some("https://x/f.zip".into()),
            ..Default::default()
        };
        assert_eq!(q.primary_url(), Some("https://x/v.mp4"));

        let out = syscmds::plan_id_mentions(&[Mention {
            uid: "1".into(),
            name: "An".into(),
            pos: 0,
            len: 3,
        }]);
        assert!(
            matches!(out, Some(syscmds::IdOutcome::Text(ref t)) if t.contains("An — 1"))
        );

        let r = CmdReply::Voice {
            text: "voice".into(),
            file: std::path::PathBuf::from("/tmp/a.aac"),
        };
        assert!(matches!(r, CmdReply::Voice { .. }));
    }
}


// ── GHI CHÚ TÍCH HỢP cho worker router (Wave 2) ─────────────────────
// Lệch 1.10 đã sửa phía commands/store; còn 2 việc phải làm ở router
// (crates/router/src/lib.rs — KHÔNG thuộc đợt này):
//
// (a) Điền tên người gửi vào CmdCtx: ngay sau khi dựng `ctx` bằng
//     `CmdCtx::new(...)` (router/src/lib.rs, hiện ~dòng 439, trước
//     `match cmd.as_str()`), thêm:
//         let (name_opt, _) = self.requester_profile(uid_from).await;
//         let ctx = ctx.with_sender_name(name_opt.unwrap_or_default());
//     `with_sender_name` nhận cả tên rỗng — khi đó các lệnh game tự
//     fallback về UID qua `sender_display_name()`. Các arm game dùng
//     chung `ctx` này: "caro" / "noitu" / "sam" / "tlmn" (cả 2 đường
//     dispatch: `handle_command` ~dòng 1089-1092 và tin nhắn thường
//     ~dòng 1244-1247). Không cần gọi `requester_profile` riêng cho
//     từng arm game — 1 lần cho cả `ctx` là đủ; các arm /menu, /id đã
//     có câu gọi riêng thì giữ nguyên.
//     LƯU Ý: đừng điền tên từ `event.data.dName` thô — router hiện
//     lấy tên qua `requester_profile` (get_user_info) cho /menu, /id;
//     game dùng chung nguồn đó để nhất quán.
//
// (b) Kiểm tra quyền admin bot cho `/caro on|off`, `/nt on|off`,
//     `/tlmn on|off`: HIỆN ĐÃ CÓ trong engine + adapter —
//     `caro_cmd`/`noitu_cmd`/`tlmn_cmd` từ chối người không phải admin
//     (so với `config.admin_bot`) và adapter `fun.rs` truyền
//     `is_admin` từ cùng config đó. Vì vậy Wave 2 KHÔNG cần thêm cổng
//     chặn mới ở router; chỉ cần xác nhận khi nối rằng không có đường
//     nào gọi thẳng `fun::caro`/`fun::noitu`/`fun::tlmn` mà bỏ qua
//     `config.admin_bot` (vd ctx dựng tay với config khác), và rằng
//     `admin_bot` trong config.toml trên máy chạy đã gồm đúng các UID
//     admin. Nếu router muốn chặn sớm để khỏi tốn 1 lần đọc store thì
//     chặn bằng cùng điều kiện `config.admin_bot.contains(uid_from)`
//     (KHÔNG dùng role nhóm Zalo — JS gốc chỉ kiểm tra admin bot).
//     Sâm (`/sam`) không có on/off nên không có gì để chặn.
