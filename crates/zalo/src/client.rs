// Client Zalo: ZaloBot bao quanh ZaloApi upstream thật (crate `zalo-rs`,
// git DEVTRAN07/Zalo-rs). Không bịa API — chỉ dùng API đã kiểm chứng:
//   ZaloApi::send_message(msg, thread_id, thread_type: u8)
//   ZaloApi::send_message_options(SendMessageOptions)
//   ZaloApi::listen(Option<ListenOptions>) -> ListenResponse { rx }
//   ZaloApi::get_group_info / get_user_info / find_user / keep_alive
//   ZaloApi::add_user_to_group(member_ids: Vec<String>, group_id: &str)
//     -> AddUserToGroupResponse { error_members, error_data }
//   ZaloApi::remove_user_from_group(member_ids: Vec<String>, group_id: &str)
//     -> RemoveUserFromGroupResponse { error_members }
//   ZaloApi::delete_message(dest: DeleteMessageDestination, only_me: bool)
//     -> DeleteMessageResponse { status }
//     dest = DeleteMessageDestination { data: DeleteMessageData
//       { cli_msg_id, msg_id, uid_from }, thread_id, thread_type }
//     Upstream tự chặn: tin của chính bot + only_me=false -> lỗi
//     "use undo api instead"; chat riêng + only_me=false -> lỗi
//     "Can't delete message for everyone in a private chat".
//   ZaloApi::undo(payload: UndoPayload { msg_id: Value, cli_msg_id: Value },
//     thread_id, thread_type: ThreadType) -> UndoResponse { status }
//     Xóa tin của chính bot cho mọi người (nhóm: /api/group/undomsg,
//     riêng: /api/message/undo).
//   ZaloApi::get_all_groups() -> GetAllGroupsResponse { version, grid_ver_map }
//   ZaloApi::send_sticker(sticker: SendStickerPayload
//       { id, cate_id (cateId), sticker_type (type) },
//     thread_id, thread_type: ThreadType) -> SendStickerResponse { msg_id: Value }
//     Upstream tự chặn: id == 0 -> "Missing sticker id",
//     sticker_type == 0 -> "Missing sticker type".
//     JS gọi api.sendSticker({id, cateId, type}, threadId, type) — xem
//     plugins/commands/spamsticker.js:113.
//   ZaloApi::send_message_options(SendMessageOptions) với
//     mention_info: Option<Value> — nhóm + có mention -> /api/group/mention,
//     riêng thì bỏ qua mention. mentionInfo là CHUỖI JSON của mảng
//     [{pos, len, uid}] (client TS stringify; bằng chứng: plain
//     send_message gửi "mentionInfo": "" cho chat riêng, send_link.rs
//     cũng set Value::String rỗng).
//   ZaloApi::get_sticker_category_detail(cate_id: i64)
//     -> GetStickerCategoryDetailResponse = Value (thô, nhiều shape;
//     JS stickerStore.js chấp nhận [stickers|items|data|list|result]
//     hoặc data.items). Chỉ nhận i64 — cateId dạng hash-chuỗi không
//     gọi được qua API này (JS thử cả chuỗi lẫn số, Rust chỉ có số).
//   ZaloApi::send_card(options: SendCardOptions { user_id (userId),
//     phone_number (phoneNumber)?, ttl? }, thread_id, thread_type)
//     -> SendCardResponse { msg_id: serde_json::Value }. JS: api.sendCard(
//     {userId, phoneNumber}, threadId, type) — /id (SendContactCard)
//     và anti-recall khôi phục danh thiếp (chat.recommended user).
//   ZaloApi::send_video(options: SendVideoOptions { msg?, video_url
//     (videoUrl), thumbnail_url (thumbnailUrl), duration?, width?,
//     height?, ttl? }, thread_id, thread_type) -> SendVideoResponse
//     { msg_id: Value }. Video gửi bằng URL (không upload file) —
//     anti-recall khôi phục video đã thu hồi (JS anti.js sendVideo).
//     Upstream tự chặn video_url/thumbnail_url rỗng.
//   ZaloApi::send_link(options: SendLinkOptions { msg?, link,
//     ttl? }, thread_id, thread_type) -> SendLinkResponse
//     { msg_id: Value }. Upstream tự parse link (parse_link) lấy
//     title/desc/thumb trước khi gửi — anti-recall khôi phục link
//     (JS anti.js sendLink, chat.recommended link).
//   ZaloApi::add_reaction(icon: Value { rType, source, icon },
//     dest: AddReactionDestination { data: { msgId, cliMsgId },
//     threadId, type }) -> Result<Value>. JS: api.addReaction(
//     {rType: 0, source: 6, icon}, {data, threadId, type}) —
//     noitu (solo prompt), /stk (react tin người dùng), message.js
//     (👀 -> ✅/😢 trạng thái lệnh + đồng hồ đếm ngược recall).
//   Custom sticker (KHÔNG có sẵn trong upstream — là extension
//     `target.custom(...)` của JS core/stickerService.js, dùng
//     ApiClient công khai của upstream: encode_aes + service_url
//     ("file") + get_http (session client có cookie)):
//     upload_sticker_image: POST multipart chunkContent lên
//       /api/group|message/photo_original/upload
//       (?type=11|2&params=<AES>) — y hệt upload_attachment.rs
//       của upstream; trả Value thô, caller lấy CDN URL.
//     send_custom_sticker_url: POST form params=<AES> lên
//       /api/group|message/photo_url qua post_encrypted — y hệt
//       send_card.rs (service_url + make_url + post_encrypted).
//     send_gif: WORKAROUND bug upstream 404 (pin 20cd2bbd dựng URL
//       `.../api/api/group/gif`) — tự POST upthumb + gif với URL
//       đúng `.../api/group|message/gif` (helper `gif_*`); khi lib
//       sửa + bump pin thì xóa workaround, trả về gọi upstream.
//     fetch_zalo_media: GET có cookie qua ApiClient::request_get
//       (URL CDN Zalo: zdn.vn|dlfl.vn|zadn.vn|zaloapp.com|zalo.me|
//       zalo.ai), ≤20MB, ≥64 byte — JS fetchZaloMedia.
// Login (cookie/QR) nằm ở login.rs — cùng impl ZaloBot, khác file.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use zalo_rs::api::add_reaction::{AddReactionDestination, AddReactionMessageData};
use zalo_rs::api::delete_message::{DeleteMessageData, DeleteMessageDestination};
use zalo_rs::api::send_card::SendCardOptions;
use zalo_rs::api::send_link::SendLinkOptions;
use zalo_rs::api::send_message::SendMessageOptions;
use zalo_rs::api::send_sticker::SendStickerPayload;
use zalo_rs::api::send_video::SendVideoOptions;
use zalo_rs::api::send_voice::SendVoiceOptions;
use zalo_rs::api::undo::UndoPayload;
use zalo_rs::api::upload_attachment::{
    upload_attachment, AttachmentSource, UploadAttachmentImageResponse,
    UploadAttachmentResponse, UploadAttachmentType,
};
use zalo_rs::context::ContextBase;
use zalo_rs::models::r#enum::ThreadType;
use zalo_rs::ws::{Listener, ListenerEvent};
use zalo_rs::ZaloApi;

pub use zalo_rs::api::{
    AddUserToGroupResponse, DeleteMessageResponse, GetAllGroupsResponse,
    GetStickerCategoryDetailResponse, RemoveUserFromGroupResponse, ScanUrlResponse,
    SendCardResponse, SendLinkResponse, SendStickerResponse, SendVideoResponse, SendVoiceResponse,
    UndoResponse,
};
pub use zalo_rs::ws::ListenerEvent as ZaloEvent;

pub struct ZaloBot {
    pub(crate) api: ZaloApi,
    pub uid: String,
    /// Giữ `Listener` của upstream sống suốt vòng đời bot.
    ///
    /// Upstream `zalo-rs` (`ws/mod.rs`): `Listener` giữ `stop_tx`; khi
    /// `Listener` bị drop thì kênh stop đóng, nhánh stop trong
    /// `connect_and_run` (`_ = stop_rx.recv()`) bắt cả `None` nên trả
    /// `Ok(true)` → phát `Disconnected { code: 1000, reason: "stopped" }`
    /// ngay sau khi nối. `ZaloApi::listen()` tạo `Listener` cục bộ rồi
    /// drop ngay khi trả `rx` nên bot cũ cứ nối → ngắt → nối lại 5s
    /// một lần, không tin nào tới được router. Vì vậy `listen()` phải
    /// giữ `Listener` lại đây và chỉ `stop()` khi shutdown thật
    /// (xem `stop_listen`). `pub(crate)` như `api` vì `login.rs` tạo
    /// `ZaloBot` ở module khác.
    pub(crate) listener: std::sync::Mutex<Option<Listener>>,
}

fn thread_type_u8(is_group: bool) -> u8 {
    if is_group { 1 } else { 0 }
}

fn thread_type(is_group: bool) -> ThreadType {
    if is_group {
        ThreadType::Group
    } else {
        ThreadType::User
    }
}

/// Dựng `DeleteMessageDestination` upstream cho `delete_message`.
/// Hàm thuần (không gọi mạng) để test được mapping field mà không cần
/// đăng nhập Zalo thật. `thread_type` luôn set rõ (Group/User) thay vì
/// để None cho upstream tự mặc định User.
fn delete_destination(
    thread_id: &str,
    cli_msg_id: &str,
    msg_id: &str,
    uid_from: &str,
    is_group: bool,
) -> DeleteMessageDestination {
    DeleteMessageDestination {
        data: DeleteMessageData {
            cli_msg_id: cli_msg_id.to_string(),
            msg_id: msg_id.to_string(),
            uid_from: uid_from.to_string(),
        },
        thread_id: thread_id.to_string(),
        thread_type: Some(thread_type(is_group)),
    }
}

/// Dựng `UndoPayload` upstream cho `undo`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
/// Upstream nhận `Value` cho cả 2 id (có thể là chuỗi hoặc số);
/// wrapper này truyền chuỗi như `delete_message` (id Zalo dạng
/// chuỗi số) — upstream gửi lên `msgId` = msg_id,
/// `cliMsgIdUndo` = cli_msg_id.
fn undo_payload(msg_id: &str, cli_msg_id: &str) -> UndoPayload {
    UndoPayload {
        msg_id: Value::String(msg_id.to_string()),
        cli_msg_id: Value::String(cli_msg_id.to_string()),
    }
}

/// Một mention GỬI ĐI kèm tin nhắn (spam tag người dùng).
/// Zalo chỉ cần pos/uid/len (đơn vị UTF-16, đúng như JS
/// `build_spam_text` trong commands::autocmds tính) — không cần
/// tên hiển thị. Đây là kiểu gửi đi, khác `TMention` upstream
/// (nhận vào, có thêm `type_`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendMention {
    pub uid: String,
    pub pos: i64,
    pub len: i64,
}

/// Một sticker đã parse từ `get_sticker_category_detail` — khớp
/// đúng mapping của JS `core/stickerStore.js` (pool spamsticker):
/// id bắt buộc; cateId lấy từ entry hoặc fallback; type thiếu/0
/// -> 1 (JS `Number(st.type) || 1`); effectId thiếu -> 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerEntry {
    pub id: String,
    pub cate_id: String,
    pub sticker_type: i64,
    pub effect_id: i64,
}

/// Dựng `SendStickerPayload` upstream cho `send_sticker`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
/// `cate_id` là i64 — upstream chỉ nhận số (xem lưu ý ở
/// `get_sticker_category_detail`).
fn sticker_payload(id: i64, cate_id: i64, sticker_type: i64) -> SendStickerPayload {
    SendStickerPayload {
        id,
        cate_id,
        sticker_type,
    }
}

/// Dựng giá trị `mentionInfo` cho `SendMessageOptions`.
/// Hàm thuần để test được format mà không cần đăng nhập.
/// Upstream chèn Value này nguyên vẹn vào param `mentionInfo`;
/// client TS gửi dạng CHUỖI JSON của mảng [{pos, len, uid}]
/// (bằng chứng: plain `send_message` gửi `"mentionInfo": ""`
/// cho chat riêng) nên wrapper cũng serialize thành chuỗi, không
/// gửi mảng trần.
fn mention_info_value(mentions: &[SendMention]) -> Value {
    let wire: Vec<Value> = mentions
        .iter()
        .map(|m| {
            serde_json::json!({
                "uid": m.uid,
                "pos": m.pos,
                "len": m.len,
                "type": if m.uid == "-1" { 1 } else { 0 },
            })
        })
        .collect();
    Value::String(serde_json::to_string(&wire).unwrap_or_else(|_| "[]".to_string()))
}

/// Dựng `SendVoiceOptions` upstream cho `send_voice`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
fn send_voice_options(voice_url: &str, ttl: Option<i64>) -> SendVoiceOptions {
    SendVoiceOptions {
        voice_url: voice_url.to_string(),
        ttl,
    }
}

/// Áp đúng quy tắc của JS `utils/media.js::processAudio` cho voiceUrl:
/// URL đã kết thúc bằng `.aac` (kể cả kèm `?`/`#` sau) thì giữ
/// nguyên, còn lại thêm `.aac` vào cuối (Zalo chỉ nhận voice dạng
/// AAC; file upload lên là .aac nhưng fileUrl trả về có thể không
/// có đuôi).
fn voice_url_from_file_url(file_url: &str) -> String {
    let lower = file_url.to_ascii_lowercase();
    let has_aac = lower.ends_with(".aac")
        || lower.contains(".aac?")
        || lower.contains(".aac#");
    if has_aac {
        file_url.to_string()
    } else {
        format!("{file_url}.aac")
    }
}

/// Lấy URL file đầu tiên (không rỗng) từ kết quả `upload_attachment`.
/// Hàm thuần để test được mapping mà không cần đăng nhập.
/// Video/File -> `file_url`; Image -> `normal_url` (dự phòng;
/// voice dùng file .aac nên luôn rơi vào variant File).
fn uploaded_file_url(resp: &UploadAttachmentResponse) -> Option<String> {
    resp.iter().find_map(|entry| {
        let url = match entry {
            UploadAttachmentType::Video(v) => v.file_url.as_str(),
            UploadAttachmentType::File(f) => f.file_url.as_str(),
            UploadAttachmentType::Image(img) => img.normal_url.as_str(),
        };
        let url = url.trim();
        if url.is_empty() {
            None
        } else {
            Some(url.to_string())
        }
    })
}

/// Trích danh sách sticker thô từ response của
/// `get_sticker_category_detail` — port y hệt JS
/// `core/stickerStore.js::extractStickers` (API Zalo có thể trả
/// nhiều shape): response là mảng -> chính nó; nếu không, thử
/// lần lượt các key `stickers|items|data|list|result`, mỗi key
/// là mảng thì lấy, hoặc là object có `.items` là mảng thì lấy.
/// Trả về tham chiếu vào response (caller giữ response sống).
pub fn extract_sticker_entries(response: &Value) -> Vec<&Value> {
    if let Some(arr) = response.as_array() {
        return arr.iter().collect();
    }
    if !response.is_object() {
        return Vec::new();
    }
    for key in ["stickers", "items", "data", "list", "result"] {
        if let Some(value) = response.get(key) {
            if let Some(arr) = value.as_array() {
                return arr.iter().collect();
            }
            if let Some(items) = value.get("items").and_then(|v| v.as_array()) {
                return items.iter().collect();
            }
        }
    }
    Vec::new()
}

/// Parse một entry sticker thô thành `StickerEntry` — port y hệt
/// JS `core/stickerStore.js` (hàm `build`: `id` bắt buộc, `type`
/// thiếu/0 -> 1, `effectId` thiếu -> 0; `cateId` thiếu thì dùng
/// fallback là cateId của category đang quét). `id`/`cateId`
/// chấp nhận cả số lẫn chuỗi (JSON Zalo trả cả hai dạng).
/// Trả None khi entry thiếu `id` (JS `isEffectSticker` cũng bỏ
/// qua sticker không có id).
pub fn parse_sticker_entry(entry: &Value, fallback_cate_id: &str) -> Option<StickerEntry> {
    fn as_str(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    fn as_i64_or(v: Option<&Value>, default: i64) -> i64 {
        match v {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
            Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
            _ => default,
        }
    }
    let id = entry.get("id").and_then(as_str).filter(|s| !s.is_empty())?;
    let cate_id = entry
        .get("cateId")
        .and_then(as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_cate_id.to_string());
    // JS: Number(st.type) || 1 — type 0 cũng rơi về 1 (upstream
    // send_sticker chặn type == 0 nên 1 là giá trị an toàn).
    let raw_type = as_i64_or(entry.get("type"), 1);
    let sticker_type = if raw_type == 0 { 1 } else { raw_type };
    let effect_id = as_i64_or(entry.get("effectId"), 0);
    Some(StickerEntry {
        id,
        cate_id,
        sticker_type,
        effect_id,
    })
}

/// Số ms hiện tại (Date.now() của JS) — dùng làm clientId cho
/// upload/gửi sticker (JS `now()` trong stickerService.js).
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Dựng `SendCardOptions` upstream cho `send_card`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
/// JS: api.sendCard({userId, phoneNumber}, threadId, type)
/// (plugins/commands/id.js:127; anti.js khôi phục danh thiếp).
fn send_card_options(user_id: &str, phone_number: Option<&str>) -> SendCardOptions {
    SendCardOptions {
        user_id: user_id.to_string(),
        phone_number: phone_number.map(|s| s.to_string()),
        ttl: None,
    }
}

/// Dựng `SendVideoOptions` upstream cho `send_video`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
/// JS: api.sendVideo({videoUrl, thumbnailUrl, duration, width,
/// height, msg}, threadId, type) (core/message.js:434; anti.js
/// khôi phục video). Upstream chặn video_url/thumbnail_url rỗng
/// ("Missing videoUrl"/"Missing thumbnailUrl") — wrapper truyền
/// nguyên giá trị, không tự bịa thumb.
fn send_video_options(
    msg: Option<&str>,
    video_url: &str,
    thumbnail_url: &str,
    duration: i64,
    width: i64,
    height: i64,
) -> SendVideoOptions {
    SendVideoOptions {
        msg: msg.map(|s| s.to_string()),
        video_url: video_url.to_string(),
        thumbnail_url: thumbnail_url.to_string(),
        duration: Some(duration),
        width: Some(width),
        height: Some(height),
        ttl: None,
    }
}

/// Dựng `SendLinkOptions` upstream cho `send_link`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
/// JS: api.sendLink({msg, link}, threadId, type) (anti.js khôi
/// phục link, chat.recommended link). Upstream tự parse link lấy
/// title/desc/thumb nên wrapper chỉ cần msg + link.
fn send_link_options(msg: Option<&str>, link: &str) -> SendLinkOptions {
    SendLinkOptions {
        msg: msg.map(|s| s.to_string()),
        link: link.to_string(),
        ttl: None,
    }
}

/// Dựng object icon cho `add_reaction` — đúng shape JS gửi:
/// `{ rType: 0, source: 6, icon }` (core/message.js:450,
/// core/stk/command.js:109, plugins/commands/noitu.js:123).
/// Hàm thuần để test được mapping mà không cần đăng nhập.
fn reaction_icon(icon: &str) -> Value {
    serde_json::json!({
        "rType": 0,
        "source": 6,
        "icon": icon,
    })
}

/// Dựng `AddReactionDestination` upstream cho `add_reaction`.
/// Hàm thuần để test được mapping field mà không cần đăng nhập.
fn reaction_destination(
    msg_id: &str,
    cli_msg_id: &str,
    thread_id: &str,
    is_group: bool,
) -> AddReactionDestination {
    AddReactionDestination {
        data: AddReactionMessageData {
            msg_id: msg_id.to_string(),
            cli_msg_id: cli_msg_id.to_string(),
        },
        thread_id: thread_id.to_string(),
        thread_type: thread_type(is_group),
    }
}

// ── Custom sticker (port JS core/stickerService.js) ────────────────
// Các hằng số đúng JS: kích thước sticker 512, file upload tối đa
// 512KB, nguồn media tối đa 20MB, host fallback khi service map
// không có "file".
const STICKER_SIZE: i64 = 512;
const MAX_STICKER_BYTES: u64 = 512 * 1024;
const MAX_SOURCE_BYTES: u64 = 20 * 1024 * 1024;

/// Kích thước 1 chunk upload file (`asyncfile/upload`) — đúng
/// `sharefile.chunk_size_file` mặc định của upstream (1 MiB).
const ASYNCFILE_CHUNK_SIZE: usize = 1_048_576;
/// Chờ event WS `file_done` tối đa 120s (đúng upstream
/// `upload_attachment`: file/video chờ tối đa 120s rồi lỗi).
const FILE_DONE_WAIT_SECS: u64 = 120;

/// Dựng JSON params cho `asyncfile/upload` — đúng từng field TS
/// `uploadAttachment` (zca-js, dùng chung cho mọi loại file, kể cả
/// ảnh khi gửi dạng tài liệu): totalChunk, fileName, clientId,
/// totalSize, imei, isE2EE 0, jxl 0, chunkId, nhóm -> grid, riêng ->
/// toid. Y hệt `sticker_upload_params` nhưng có thêm `totalChunk`
/// (sticker luôn 1 chunk nên hardcode 1 ở hàm kia). Hàm thuần để
/// test được mapping mà không cần đăng nhập.
fn asyncfile_upload_params(
    file_name: &str,
    total_size: u64,
    total_chunk: u64,
    imei: &str,
    thread_id: &str,
    is_group: bool,
    client_id: i64,
    chunk_id: i64,
) -> Value {
    let mut params = serde_json::json!({
        "totalChunk": total_chunk,
        "fileName": file_name,
        "clientId": client_id,
        "totalSize": total_size,
        "imei": imei,
        "isE2EE": 0,
        "jxl": 0,
        "chunkId": chunk_id,
    });
    if is_group {
        params["grid"] = Value::String(thread_id.to_string());
    } else {
        params["toid"] = Value::String(thread_id.to_string());
    }
    params
}

/// Dựng URL upload file — đúng cách upstream `upload_attachment.rs`
/// dựng: `{file_base}/{group|message}/asyncfile/upload?type=11|2&
/// params=<AES đã encode URL>&zpw_ver=<api_version>&zpw_type=<api_type>`.
/// `zpw_ver`/`zpw_type` BẮT BUỘC: thiếu là server trả 2xx kèm envelope
/// lỗi "zpw_type bị thiếu hoặc không đúng" (live 2026-12-05: mọi card
/// qua `send_file_original` rớt ở bước upload này, trong khi đường ảnh
/// `photo_original`, GIF và `asyncfile/msg` dùng `client.make_url(...,
/// true)` — tự gắn 2 param này — thì chạy). Thứ tự param y hệt
/// `make_url(..., true)`: type, params, zpw_ver, zpw_type. Hàm thuần.
fn asyncfile_upload_url(
    file_base: &str,
    is_group: bool,
    encrypted_params: &str,
    api_version: u32,
    api_type: u32,
) -> String {
    let path = if is_group {
        "group/asyncfile/upload"
    } else {
        "message/asyncfile/upload"
    };
    let type_param = if is_group { "11" } else { "2" };
    format!(
        "{}/{}?type={}&params={}&zpw_ver={}&zpw_type={}",
        file_base.trim_end_matches('/'),
        path,
        type_param,
        urlencoding::encode(encrypted_params),
        api_version,
        api_type
    )
}

/// Số chunk cần upload cho 1 file (ít nhất 1, kể cả file nhỏ hơn
/// chunk — card JPEG q88 thường ~100-300KB nên luôn 1 chunk).
fn asyncfile_chunk_count(total_size: u64, chunk_size: usize) -> u64 {
    let chunk_size = chunk_size.max(1) as u64;
    ((total_size + chunk_size - 1) / chunk_size).max(1)
}

/// Dựng JSON params cho `asyncfile/msg` — đúng từng field TS
/// `sendMessage` nhánh video/others (zca-js `handleAttachment`):
/// fileId, checksum (MD5 hex toàn file), checksumSha "", extention
/// (ĐÚNG chính tả lỗi của Zalo — thiếu "s"), totalSize, fileName,
/// clientId = clientFileId của upload, fType 1, fileCount 0,
/// fdata "{}", fileUrl, zsource -1, ttl 0, nhóm -> grid, riêng ->
/// toid. Hàm thuần để test được mapping mà không cần đăng nhập.
fn asyncfile_msg_params(
    file_id: &str,
    checksum_md5: &str,
    total_size: u64,
    file_name: &str,
    client_file_id: i64,
    file_url: &str,
    thread_id: &str,
    is_group: bool,
) -> Value {
    let ext = match file_name.rfind('.') {
        Some(dot) if dot + 1 < file_name.len() => file_name[dot + 1..].to_ascii_lowercase(),
        _ => String::new(),
    };
    let mut params = serde_json::json!({
        "fileId": file_id,
        "checksum": checksum_md5,
        "checksumSha": "",
        "extention": ext,
        "totalSize": total_size,
        "fileName": file_name,
        "clientId": client_file_id,
        "fType": 1,
        "fileCount": 0,
        "fdata": "{}",
        "fileUrl": file_url,
        "zsource": -1,
        "ttl": 0,
    });
    if is_group {
        params["grid"] = Value::String(thread_id.to_string());
    } else {
        params["toid"] = Value::String(thread_id.to_string());
    }
    params
}

/// Chọn URL file gốc để gửi: event WS `file_done` thắng, rồi
/// `fileUrl` của chunk response — đúng upstream `resolve_file_url`.
/// Cả hai đều rỗng thì Err to thay vì gửi URL rỗng (tin hỏng).
fn resolve_asyncfile_url(
    ws_data: Option<&Value>,
    raw_file_url: Option<&str>,
) -> Result<String, String> {
    let from_ws = ws_data
        .and_then(|d| d.get("fileUrl").or_else(|| d.get("file_url")))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !from_ws.is_empty() {
        return Ok(from_ws.to_string());
    }
    if let Some(url) = raw_file_url.filter(|u| !u.is_empty()) {
        return Ok(url.to_string());
    }
    Err("Upload finished without a fileUrl (file_done event never arrived)".to_string())
}

/// Lấy msgId từ response gửi file — đúng upstream `extract_msg_id`
/// (`msgId` hoặc `msg_id`, dạng số hoặc chuỗi số).
fn extract_asyncfile_msg_id(response: &Value) -> Option<i64> {
    response
        .get("msgId")
        .or_else(|| response.get("msg_id"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
}

/// Dựng JSON params cho `uploadStickerImage` — đúng từng field JS
/// (core/stickerService.js): totalChunk 1 (upload 1 chunk duy
/// nhất), fileName, clientId = now(), totalSize, imei, isE2EE 0,
/// jxl 0, chunkId 1, nhóm -> grid, riêng -> toid. Hàm thuần để
/// test được mapping mà không cần đăng nhập.
fn sticker_upload_params(
    file_name: &str,
    total_size: u64,
    imei: &str,
    thread_id: &str,
    is_group: bool,
    client_id: i64,
) -> Value {
    let mut params = serde_json::json!({
        "totalChunk": 1,
        "fileName": file_name,
        "clientId": client_id,
        "totalSize": total_size,
        "imei": imei,
        "isE2EE": 0,
        "jxl": 0,
        "chunkId": 1,
    });
    if is_group {
        params["grid"] = Value::String(thread_id.to_string());
    } else {
        params["toid"] = Value::String(thread_id.to_string());
    }
    params
}

/// Dựng URL upload sticker — đúng cách upstream
/// `upload_attachment.rs` dựng: `{file_base}/{group|message}/
/// photo_original/upload?type=11|2&params=<AES đã encode URL>`.
/// `file_base` là `service_url("file", "/api")` (host file từ
/// service map, đúng `resolveUploadHost` của JS). Hàm thuần.
#[allow(dead_code)]
fn sticker_upload_url(file_base: &str, is_group: bool, encrypted_params: &str) -> String {
    let path = if is_group {
        "group/photo_original/upload"
    } else {
        "message/photo_original/upload"
    };
    let type_param = if is_group { "11" } else { "2" };
    format!(
        "{}/{}?type={}&params={}",
        file_base.trim_end_matches('/'),
        path,
        type_param,
        urlencoding::encode(encrypted_params)
    )
}

/// Lấy URL file GỐC từ kết quả `uploadStickerImage` — theo đúng code
/// Python gốc của user (`uploaded.get("fileUrl")`): file gốc giữ
/// nguyên alpha + animation của WebP đã upload. Nhưng log live
/// 2026-11-28 chứng minh server KHÔNG BAO GIỜ trả `fileUrl`/`oriUrl`
/// trong response của `photo_original/upload` (chỉ có
/// normalUrl/hdUrl/thumbUrl) — và response cũng không có `fileId` nên
/// không thể chờ event WS `file_done` như đường upload file/video của
/// upstream (file_done chỉ dành cho `asyncfile/upload`). Vì vậy URL
/// gốc là không lấy được; trong các biến thể còn lại, `normalUrl` được
/// ưu tiên trước `hdUrl` — đúng thứ tự JS gốc `processSticker`
/// (`data.normalUrl || data.hdUrl || ...`, core/stickerService.js) mà
/// sticker động được ở thời JS. Giả thuyết hdUrl CHẾT theo log live
/// 19:04 ngày 2026-11-28: `pick=hdUrl` cho sticker TĨNH + NỀN TRẮNG
/// (hdUrl flatten cả animation lẫn alpha); trước đó pick normalUrl
/// thì tĩnh nhưng KHÔNG nền trắng. Animation thực sự được khôi phục
/// bởi `build_sticker_url(..., force_webp=true)` ở call site (ép
/// đuôi `.webp` + `?sticker.webp` đúng JS), không phải bởi field nào.
/// Log `[stk-upload-diag] pick=<tên field>` ở call site ghi lại field
/// đã chọn để lần test live sau chốt được.
pub fn pick_sticker_original_url(uploaded: &Value) -> Option<String> {
    pick_sticker_original_url_field(uploaded).map(|(_, u)| u)
}

/// Như `pick_sticker_original_url` nhưng trả kèm TÊN field đã chọn
/// (chỉ tên, không giá trị URL) để call site log chẩn đoán.
pub fn pick_sticker_original_url_field(uploaded: &Value) -> Option<(&'static str, String)> {
    fn non_empty(v: Option<&Value>) -> Option<String> {
        v.and_then(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    let data = uploaded.get("data");
    for key in ["fileUrl", "file_url", "url", "oriUrl"] {
        if let Some(u) = data.and_then(|d| non_empty(d.get(key))) {
            return Some((key, u));
        }
    }
    for key in ["fileUrl", "file_url", "url", "oriUrl"] {
        if let Some(u) = non_empty(uploaded.get(key)) {
            return Some((key, u));
        }
    }
    // Fallback cuối: biến thể đã xử lý — normalUrl trước hdUrl (đúng
    // JS `processSticker`; hdUrl đã chứng minh flatten nền trắng ở
    // live 19:04), thumbUrl cuối cùng.
    for key in ["normalUrl", "hdUrl", "thumbUrl"] {
        if let Some(u) = data.and_then(|d| non_empty(d.get(key))) {
            return Some((key, u));
        }
    }
    for key in ["normalUrl", "hdUrl", "thumbUrl"] {
        if let Some(u) = non_empty(uploaded.get(key)) {
            return Some((key, u));
        }
    }
    None
}

/// Lấy URL CDN từ kết quả `uploadStickerImage` — thứ tự ưu tiên
/// ORIGINAL trước (quyết định của user: mọi ảnh bot gửi đều dạng gốc,
/// không dùng HD, không dùng Thường):
/// data.oriUrl || data.fileUrl || data.file_url || data.url ||
/// data.normalUrl || data.hdUrl || data.thumbUrl || root.oriUrl ||
/// root.fileUrl || root.file_url || root.url || root.normalUrl ||
/// root.hdUrl || root.thumbUrl.
/// `oriUrl` là URL ảnh gốc Zalo trả về (không nén); `fileUrl` là
/// fallback khi chunk response tự mang URL file trực tiếp (upstream
/// `RawUploadResponse::file_url`: dùng khi event `file_done` không
/// tới — thiếu nó là mất URL oan); `url` cũng là URL trực tiếp có thể
/// mang file gốc nên đứng trong NHÓM GỐC, trước normalUrl/hdUrl (đúng
/// hàm anh em `pick_sticker_original_url_field`). `normalUrl` /
/// `hdUrl` / `thumbUrl` chỉ là fallback khi server không trả URL gốc —
/// trong đó normalUrl đứng trước hdUrl (đúng JS `processSticker`;
/// hdUrl đã chứng minh flatten nền trắng ở live 19:04 ngày 2026-11-28).
/// GIỚI HẠN TRUNG THỰC (verify 2026-12-03): "original-first" ở đây
/// chỉ có tác dụng KHI server trả URL gốc — mà log live
/// `[upload-diag]` từ 2026-11-28 chứng minh server KHÔNG BAO GIỜ trả
/// `oriUrl`/`fileUrl` cho `photo_original/upload` (type `RawResponse`
/// của zca-js gốc còn không có field này), nên thực tế hàm luôn rơi
/// về normalUrl/hdUrl. Đường ảnh KHÔNG THỂ ra ORIGINAL bằng cách
/// chọn URL — chỉ đường file (`send_file_original`, `asyncfile`
/// trả `fileUrl` trực tiếp) mới đưa được bytes gốc. Đừng "sửa" hàm
/// này thành ưu tiên khác mà không có log live mới chứng minh server
/// đã trả URL gốc.
pub fn pick_sticker_cdn_url(uploaded: &Value) -> Option<String> {
    fn non_empty(v: Option<&Value>) -> Option<String> {
        v.and_then(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    let data = uploaded.get("data");
    for key in [
        "oriUrl",
        "fileUrl",
        "file_url",
        "url",
        "normalUrl",
        "hdUrl",
        "thumbUrl",
    ] {
        if let Some(u) = data.and_then(|d| non_empty(d.get(key))) {
            return Some(u);
        }
    }
    for key in [
        "oriUrl",
        "fileUrl",
        "file_url",
        "url",
        "normalUrl",
        "hdUrl",
        "thumbUrl",
    ] {
        if let Some(u) = non_empty(uploaded.get(key)) {
            return Some(u);
        }
    }
    None
}

const STICKER_SUFFIX: &str = "?sticker.webp";

/// Áp đúng quy tắc JS `buildStickerUrl` (core/stickerService.js):
/// cắt mọi query (`?sticker.webp...`, `?Sticker_by_...`, `?...`
/// bất kỳ), trim; nếu force_webp thì đổi đuôi thành `.webp`;
/// cuối cùng thêm `?sticker.webp`. Public để router (luồng /stk
/// `ProcessStk`) dùng khi dựng URL gửi cho
/// `send_custom_sticker_url`.
pub fn build_sticker_url(cdn_url: &str, force_webp: bool) -> String {
    let mut url = cdn_url.split('?').next().unwrap_or("").trim().to_string();
    if force_webp {
        if let Some(dot) = url.rfind('.') {
            if let Some(slash) = url.rfind('/') {
                if dot > slash {
                    url.truncate(dot);
                    url.push_str(".webp");
                }
            }
        }
    }
    format!("{url}{STICKER_SUFFIX}")
}

/// Dựng JSON params cho `sendCustomStickerUrl` — đúng từng field
/// JS (core/stickerService.js): clientId = now()*6000 (lạ nhưng
/// đúng JS), oriUrl/thumbUrl/hdUrl = ảnh tĩnh, properties +
/// webp + jcp là CHUỖI JSON, nhóm -> grid + visibility 0, riêng
/// -> toId, reply -> refMessage. Trả kèm client_id để wrapper
/// điền cliMsgId fallback khi response thiếu (đúng JS).
/// `properties.is_original` GIỮ 0 — ĐÃ KIỂM CHỨNG 2026-12-03 nó
/// KHÔNG điều khiển chất lượng ảnh: không tồn tại trong zca-js
/// (search_code `is_original` = 0 hit) lẫn Zalo-RS, và nó nằm
/// trong `properties` của sticker (nguồn gốc sticker, cùng
/// `ext.sSrcStr=@NGH_STICKER`), không phải cờ chất lượng của
/// đường ảnh (đường ảnh vốn không có param chất lượng nào — xem
/// `send_file_original`). Đừng lật thành 1 khi chưa có bằng chứng.
/// Hàm thuần để test được mapping mà không cần đăng nhập.
#[allow(clippy::too_many_arguments)]
fn custom_sticker_params(
    static_img_url: &str,
    animation_img_url: Option<&str>,
    thread_id: &str,
    is_group: bool,
    reply_msg_id: Option<&str>,
    width: i64,
    height: i64,
    ttl: i64,
) -> (Value, i64) {
    let now = now_ms();
    let client_id = now * 6000;
    let webp_url = animation_img_url.unwrap_or(static_img_url);
    let properties = serde_json::json!({
        "subType": 0,
        "color": -1,
        "size": -1,
        "type": 3,
        "is_original": 0,
        "ext": serde_json::to_string(&serde_json::json!({
            "sSrcStr": "@NGH_STICKER",
            "sSrcType": 0,
        }))
        .unwrap_or_default(),
    });
    let webp = serde_json::json!({
        "width": width,
        "height": height,
        "url": webp_url,
    });
    let mut params = serde_json::json!({
        "clientId": client_id,
        "title": "",
        "oriUrl": static_img_url,
        "thumbUrl": static_img_url,
        "hdUrl": static_img_url,
        "width": width,
        "height": height,
        "properties": serde_json::to_string(&properties).unwrap_or_default(),
        "contentId": now,
        "thumb_width": width,
        "thumb_height": height,
        "webp": serde_json::to_string(&webp).unwrap_or_default(),
        "msgBubbleLayoutType": 3,
        "is_group_layout": 0,
        "zsource": -1,
        "jcp": serde_json::to_string(&serde_json::json!({ "pStickerType": 1 }))
            .unwrap_or_default(),
        "ttl": ttl,
    });
    if is_group {
        params["grid"] = Value::String(thread_id.to_string());
        params["visibility"] = Value::from(0);
    } else {
        params["toId"] = Value::String(thread_id.to_string());
    }
    if let Some(reply) = reply_msg_id {
        params["refMessage"] = Value::String(reply.to_string());
    }
    (params, client_id)
}

/// Kiểm tra URL có phải media CDN Zalo không — đúng regex JS
/// `ZALO_MEDIA_HOST_RE` (core/stickerService.js): host là hoặc
/// kết thúc bằng zdn.vn|dlfl.vn|zadn.vn|zaloapp.com|zalo.me|
/// zalo.ai. Hàm thuần.
pub fn is_zalo_media_url(url: &str) -> bool {
    let rest = match url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) {
        Some(r) => r,
        None => return false,
    };
    let host = rest
        .split(['/', '?', '#', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    ["zdn.vn", "dlfl.vn", "zadn.vn", "zaloapp.com", "zalo.me", "zalo.ai"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Parse response của `uploadStickerImage` — y hệt
/// `parse_upload_response` của upstream
/// `upload_attachment.rs::post_chunk` (kèm fallback giải mã AES):
/// - Body là JSON, `data` là chuỗi mã hóa → giải mã AES bằng secret key
///   của phiên rồi parse JSON đã giải mã (đúng
///   `factory::handle_zalo_response` với `is_encrypted=true` — mọi API
///   Zalo đều trả `data` dạng này; bản cũ chỉ parse JSON thường nên
///   response mã hóa rớt thành "không có URL" dù upload đã thành công —
///   đây là nguyên nhân /stk "không tạo được khung").
/// - Body không phải JSON → thử giải mã toàn bộ body như 1 chuỗi AES.
/// - Kiểm tra `error_code != 0` ở cả envelope và `data`, lấy `data`
///   nếu là object, còn lại lấy root. Hàm thuần (nhận secret key để
///   test được mà không cần đăng nhập).
fn sticker_upload_response_value(body: &[u8], secret_key: &str) -> Result<Value, String> {
    // 1. Body JSON thường; `data` là chuỗi mã hóa thì giải mã trước.
    if let Ok(value) = serde_json::from_slice::<Value>(body) {
        if let Some(decrypted) = try_decrypt_data_field(secret_key, &value) {
            return raw_from_upload_envelope(decrypted);
        }
        return raw_from_upload_envelope(value);
    }
    // 2. Body không phải JSON: có thể là chuỗi AES thô.
    if let Ok(text) = std::str::from_utf8(body) {
        let text = text.trim();
        if !text.is_empty() {
            if let Some(decoded) = zalo_rs::crypto::decode_aes(secret_key, text) {
                if let Ok(value) = serde_json::from_str::<Value>(&decoded) {
                    return raw_from_upload_envelope(value);
                }
            }
        }
    }
    Err("Failed to parse upload response".to_string())
}

/// Nếu `value.data` là chuỗi mã hóa thì giải mã AES rồi parse JSON
/// (như upstream `try_decrypt_data_field`); `data` không phải chuỗi
/// → None để caller đi đường parse thường.
fn try_decrypt_data_field(secret_key: &str, value: &Value) -> Option<Value> {
    let data_str = value.get("data")?.as_str()?;
    let decoded = zalo_rs::crypto::decode_aes(secret_key, data_str)?;
    serde_json::from_str::<Value>(&decoded).ok()
}

/// Kiểm tra error_code + unwrap `data` (như upstream
/// `raw_from_envelope`): `error_code != 0` ở envelope hoặc ở data →
/// Err đúng câu lỗi của server; `data` là object → lấy data; `data`
/// không phải object (vd chuỗi mã hóa giải mã thất bại) → Err rõ ràng
/// thay vì lặng lẽ trả struct rỗng rồi mất URL ở bước sau.
fn raw_from_upload_envelope(value: Value) -> Result<Value, String> {
    if let Some(code) = value.get("error_code").and_then(|v| v.as_i64()) {
        if code != 0 {
            let msg = value
                .get("error_message")
                .and_then(|v| v.as_str())
                .unwrap_or("Upload error")
                .to_string();
            return Err(msg);
        }
    }
    let data = value.get("data").cloned().unwrap_or(value);
    if let Some(code) = data.get("error_code").and_then(|v| v.as_i64()) {
        if code != 0 {
            let msg = data
                .get("error_message")
                .and_then(|v| v.as_str())
                .unwrap_or("Upload error")
                .to_string();
            return Err(msg);
        }
    }
    if !data.is_object() {
        return Err(
            "Failed to parse upload response: data is not an object (encrypted response?)"
                .to_string(),
        );
    }
    Ok(data)
}

/// Dựng `ContextBase` từ session đang đăng nhập — `ApiClient::
/// ctx_to_base` là pub(crate) nên không gọi được từ zalo;
/// dựng tay từ các field public của `ContextSession` (y hệt
/// nội dung ctx_to_base). Cần để lấy HTTP client có cookie cho
/// upload multipart.
fn session_base(api: &zalo_rs::api::ApiClient) -> ContextBase {
    let s = api.ctx();
    ContextBase {
        api_type: s.api_type,
        api_version: s.api_version,
        imei: Some(s.imei.clone()),
        user_agent: Some(s.user_agent.clone()),
        language: Some(s.language.clone()),
        secret_key: Some(s.secret_key.clone()),
        uid: Some(s.uid.clone()),
        options: s.options.clone(),
        http: s.http.clone(),
        login_info: Some(s.login_info.clone()),
        settings: s.settings.clone(),
        extra_ver: s.extra_ver.clone(),
        upload_callbacks: s.upload_callbacks.clone(),
        // Zalo-rs 9274d251 bắt buộc field mới (stash file_done sớm).
        file_done_stash: s.file_done_stash.clone(),
    }
}

// ── GIF riêng (workaround bug upstream `zalo_rs::send_gif` 404) ──
// Live 2026-12-03: /stk gif + /stk nhay đều 404 ở bước POST GIF
// ("Multipart POST failed with status 404 Not Found", 3/3 lần).
// Nguyên nhân (pin Zalo-RS 20cd2bbd, `send_message.rs::send_gif`):
// `file_base = service_url("file", "/api")` đã tận cùng bằng `/api`
// (vd `https://tt-files-wpa.chat.zalo.me/api`), nhưng path lại là
// `"/api/group/gif"` → URL cuối `.../api/api/group/gif` (thừa 1
// `/api`) → server 404. Mọi endpoint khác dùng 1 trong 2 cách đúng:
// `service_url("file", "/api/group/...")` HOẶC `file_base +
// "/group/..."` (vd photo upload: `file_base + "/group/
// photo_original/upload"` → `.../api/group/photo_original/upload`
// đúng, đã thấy trong log live). Riêng upthumb của chính `send_gif`
// lại đúng (`file_base + "/message/upthumb"`).
// Workaround này làm ĐÚNG Y HỆT upstream (upthumb + 1 chunk
// chunkContent + checksum MD5 + params AES, header Origin/Referer/
// UA, timeout theo retry policy) chỉ khác URL GIF đúng
// (`file_base + "/group|message/gif"`). KHI lib sửa (patch: bỏ
// tiền tố `/api` ở 2 path trong `send_gif` — xem báo cáo) + bump
// pin thì XÓA workaround, trả `send_gif` về gọi upstream như cũ.
// Hàm thuần (params/dims/checksum/URL/msgId) để test được mà
// không cần đăng nhập; 2 bước POST tách lỗi rõ (`upthumb GIF ...`
// vs `Multipart POST ...`) để log live phân biệt được bước nào lỗi.

/// clientId duy nhất, tăng nghiêm ngặt trong process (y hệt
/// `next_client_id` của upstream: millis wall-clock, bump +1 khi
/// clock chưa tiến — Zalo dedup theo clientId nên 2 lần gửi cùng
/// ms không được trùng id).
static LAST_GIF_CLIENT_ID: AtomicI64 = AtomicI64::new(0);

fn gif_next_client_id() -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut last = LAST_GIF_CLIENT_ID.load(Ordering::Relaxed);
    loop {
        let next = now.max(last.saturating_add(1));
        match LAST_GIF_CLIENT_ID.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => return next,
            Err(actual) => last = actual,
        }
    }
}

/// Kích thước GIF từ header (byte 6..10, LE u16) — y hệt
/// `image_dimensions` của upstream cho GIF. Không đọc được → (0, 0).
fn gif_dimensions(bytes: &[u8]) -> (u64, u64) {
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u64;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u64;
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    (0, 0)
}

/// MD5 hex của bytes (checksum param của endpoint gif) — y hệt
/// `checksum_bytes` của upstream.
fn gif_checksum_md5(bytes: &[u8]) -> String {
    use md5::{Digest, Md5};
    let mut hasher = Md5::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Đọc 1 setting số từ `settings` (features/sharefile) — y hệt
/// `sharefile_setting_u64` của upstream.
fn gif_sharefile_setting_u64(settings: &Option<Value>, key: &str, default: u64) -> u64 {
    settings
        .as_ref()
        .and_then(|s| s.get("features").or_else(|| s.get("sharefile")))
        .and_then(|s| {
            if s.get(key).is_some() {
                Some(s)
            } else {
                s.get("sharefile")
            }
        })
        .and_then(|s| s.get(key))
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
        .unwrap_or(default)
}

/// Params cho endpoint `gif?` — y hệt `gif_send_params` của
/// upstream (clientId string, `visibility`/`grid` chỉ nhóm,
/// `toid` chỉ chat riêng).
fn gif_send_params(
    client_id: i64,
    file_name: &str,
    total_size: u64,
    width: u64,
    height: u64,
    msg: &str,
    ttl: i64,
    is_group: bool,
    thread_id: &str,
    thumb: &str,
    checksum: &str,
) -> Value {
    let mut p = serde_json::json!({
        "clientId": client_id.to_string(),
        "fileName": file_name,
        "totalSize": total_size,
        "width": width,
        "height": height,
        "msg": msg,
        "type": 1,
        "ttl": ttl,
        "thumb": thumb,
        "checksum": checksum,
        "totalChunk": 1,
        "chunkId": 1,
    });
    if is_group {
        p["grid"] = Value::String(thread_id.to_string());
        p["visibility"] = Value::from(0);
    } else {
        p["toid"] = Value::String(thread_id.to_string());
    }
    p
}

/// Đường dẫn GIF dưới `file_base` (đã tận cùng `/api`): CHỈ
/// `"group/gif"` / `"message/gif"` — KHÔNG thêm `/api` nữa
/// (thêm là thành `.../api/api/group/gif` → 404, đúng bug upstream).
fn gif_api_path(is_group: bool) -> &'static str {
    if is_group {
        "group/gif"
    } else {
        "message/gif"
    }
}

/// URL đầy đủ của endpoint GIF: `{file_base}/{group|message}/gif`.
fn gif_file_url(file_base: &str, is_group: bool) -> String {
    format!(
        "{}/{}",
        file_base.trim_end_matches('/'),
        gif_api_path(is_group)
    )
}

/// Lấy msg_id từ response endpoint gif (msgId/msg_id, số hoặc chuỗi)
/// — y hệt `extract_msg_id` của upstream.
fn gif_extract_msg_id(response: &Value) -> Option<i64> {
    response
        .get("msgId")
        .or_else(|| response.get("msg_id"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
}

/// Header Origin/Referer/UA cho POST multipart GIF — y hệt
/// `post_multipart` của upstream.
fn gif_post_headers(user_agent: &str) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::ORIGIN,
        reqwest::header::HeaderValue::from_static("https://chat.zalo.me"),
    );
    headers.insert(
        reqwest::header::REFERER,
        reqwest::header::HeaderValue::from_static("https://chat.zalo.me/"),
    );
    if let Ok(ua) = reqwest::header::HeaderValue::from_str(user_agent) {
        headers.insert(reqwest::header::USER_AGENT, ua);
    }
    headers
}

/// Timeout 1 lần POST multipart GIF: theo retry policy, mặc định 60s
/// (y hệt `post_multipart` của upstream).
fn gif_post_timeout_ms(retry_timeout_ms: u64) -> Duration {
    if retry_timeout_ms > 0 {
        Duration::from_millis(retry_timeout_ms)
    } else {
        Duration::from_secs(60)
    }
}

/// Có nên thử lại toàn bộ lần gửi file khi gặp lỗi này không:
/// CHỈ đúng lỗi server 112 do upload rỗng (`"Lỗi không xác định
/// (code 112)"` — message rỗng + code 112). Mọi lỗi khác (mạng,
/// 404, hết hạn, ...) KHÔNG retry ở tầng này để tránh gửi trùng
/// hoặc retry vô ích. Hàm thuần để test được.
fn should_retry_empty_upload_112(err: &str) -> bool {
    err.contains("(code 112)")
}

/// Phân loại file đính kèm để chọn đường gửi: ảnh tĩnh → ORIGINAL
/// (card: `send_media_file_track` với cờ `is_original` ở bước
/// `photo_original/send`; chỗ khác: `send_file_original` dạng tài
/// liệu), GIF động → `send_gif`, video/audio/file khác →
/// `send_media_file_track`. Mọi phần mở rộng lạ/không có đuôi mặc
/// định về ảnh tĩnh (an toàn: ORIGINAL gửi được mọi file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaSendKind {
    StaticImage,
    Gif,
    Media,
}

/// Phân loại 1 đường dẫn file theo đuôi (không phân biệt hoa/thường).
/// Hàm thuần để test được (không chạm mạng).
pub fn media_send_kind(path: &Path) -> MediaSendKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "gif" => MediaSendKind::Gif,
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "mp3" | "m4a" | "aac" | "ogg"
        | "wav" | "flac" => MediaSendKind::Media,
        _ => MediaSendKind::StaticImage,
    }
}

/// File này có đi được đường ảnh ORIGINAL (`photo_original/send`
/// với cờ `is_original`, xem `photo_original_send_params`) không:
/// đúng tập đuôi mà upstream coi là ảnh mang được caption
/// (`can_carry_text_as_desc`: jpg/jpeg/png/webp — y hệt JS
/// `canBeDesc`). Đuôi lạ (bmp, không đuôi, ...) KHÔNG đi đường
/// này: upstream xếp chúng vào file thường (`asyncfile`), đổi
/// đường sẽ đổi dạng tin. Hàm thuần để test được.
fn is_photo_original_candidate(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
}

/// File video có gửi được dạng tin nhắn VIDEO inline (`send_video`,
/// msgType 5) không: đúng tập đuôi mà upstream coi là video
/// (`classify_extension` trong `upload_attachment.rs` của Zalo-RS pin
/// bac9cc71: mp4/mov/webm → FileKind::Video). mkv/avi upstream xếp
/// file thường nên giữ đường file đính kèm như cũ.
pub fn is_video_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(ext.as_str(), "mp4" | "mov" | "webm")
}

/// Đường dẫn binary ffmpeg — tôn trọng `FFMPEG_PATH` như
/// `commands::media` / `music::soundcloud` (máy user có thể đặt
/// ffmpeg-static / brew ffmpeg ngoài PATH).
fn ffmpeg_bin() -> String {
    std::env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string())
}

/// Đường dẫn binary ffprobe — tôn trọng `FFPROBE_PATH`, mặc định
/// "ffprobe" (đi kèm ffmpeg của Homebrew).
fn ffprobe_bin() -> String {
    std::env::var("FFPROBE_PATH").unwrap_or_else(|_| "ffprobe".to_string())
}

/// Parse JSON `ffprobe -show_format -show_streams` thành
/// (duration giây, width, height) của stream video đầu tiên.
/// Hàm thuần để test được. Parse lỗi / thiếu field → 0.
fn parse_ffprobe_json(text: &str) -> (i64, i64, i64) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return (0, 0, 0);
    };
    let mut width = 0i64;
    let mut height = 0i64;
    if let Some(streams) = v.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            if s.get("codec_type").and_then(|c| c.as_str()) == Some("video") {
                width = s.get("width").and_then(|x| x.as_i64()).unwrap_or(0);
                height = s.get("height").and_then(|x| x.as_i64()).unwrap_or(0);
                break;
            }
        }
    }
    let duration = v
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str())
        .and_then(|d| d.parse::<f64>().ok())
        .map(|d| d as i64)
        .unwrap_or(0);
    (duration, width, height)
}

/// Đo (duration, width, height) của 1 file video bằng ffprobe.
/// Best-effort, timeout 10s: thiếu binary / lỗi / timeout → (0, 0, 0),
/// caller dùng mặc định 1280x720 của upstream.
async fn probe_video_file(file: &str) -> (i64, i64, i64) {
    let path = file.to_string();
    let probe = ffprobe_bin();
    let run = tokio::task::spawn_blocking(move || {
        std::process::Command::new(probe)
            .args([
                "-v",
                "quiet",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                "-select_streams",
                "v:0",
                &path,
            ])
            .output()
    });
    match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(Ok(out))) if out.status.success() => {
            parse_ffprobe_json(&String::from_utf8_lossy(&out.stdout))
        }
        _ => (0, 0, 0),
    }
}

/// Cắt 1 frame thumbnail (jpg 640px) từ file video bằng ffmpeg
/// (giây thứ 1). Best-effort, timeout 20s: thiếu binary / lỗi /
/// timeout → Err, caller fallback đường file đính kèm như cũ.
async fn extract_video_thumb(file: &str) -> Result<PathBuf, String> {
    let input = file.to_string();
    let out = std::env::temp_dir().join(format!(
        "jt-thumb-{}-{}.jpg",
        std::process::id(),
        now_ms()
    ));
    let out_arg = out.clone();
    let ff = ffmpeg_bin();
    let run = tokio::task::spawn_blocking(move || {
        std::process::Command::new(ff)
            .args([
                "-y",
                "-ss",
                "1",
                "-i",
                &input,
                "-vframes",
                "1",
                "-vf",
                "scale=640:-2",
                &out_arg.to_string_lossy(),
            ])
            .output()
    });
    let done = tokio::time::timeout(Duration::from_secs(20), run).await;
    let ok = matches!(&done, Ok(Ok(Ok(o))) if o.status.success());
    if !ok {
        let _ = std::fs::remove_file(&out);
        return Err("ffmpeg cắt thumbnail lỗi/timeout".to_string());
    }
    match std::fs::metadata(&out) {
        Ok(md) if md.len() > 0 => Ok(out),
        _ => {
            let _ = std::fs::remove_file(&out);
            Err("ffmpeg cắt thumbnail ra file rỗng".to_string())
        }
    }
}

/// Dựng JSON params cho `photo_original/send` với chất lượng GỐC —
/// y hệt nhánh Image của upstream `send_uploaded_attachments`
/// (Zalo-RS pin bac9cc71) NGOẠI TRỪ 2 field chất lượng, lấy đúng
/// cơ chế bot JS cũ đã chạy (vendored zalo-client 3.0.0,
/// `vendor/zalo-client/dist/api/sendMessage.js`:
/// `photoQualityMetadata(true)` + `isCanvasImageAttachment` —
/// test `tests/canvasOriginalPhoto.test.js`):
/// - top-level `"is_original": 1`
/// - `"jcp": "{\"is_original\":1,\"isOriginal\":1}"`
/// thay cho `"jcp": "{\"convertible\":\"jxl\"}"` của upstream.
/// Mọi field khác giữ nguyên upstream: photoId, clientId (chuỗi),
/// desc = caption, width/height (bỏ khi 0), rawUrl/hdUrl
/// (= `original_url()`: oriUrl nếu server trả, không thì hdUrl,
/// cuối cùng normalUrl), hdSize, zsource -1, ttl 0, nhóm ->
/// grid + oriUrl, riêng -> toid + normalUrl, mentionInfo chỉ khi
/// nhóm + ảnh đơn mang desc (đúng TS `handleAttachment`).
/// RIÊNG `thumbUrl` KHÔNG giữ thumb server trả về: Zalo hiển thị
/// thumbUrl trong bong bóng chat, bấm vào mới tải rawUrl/oriUrl/
/// hdUrl — nên card 750px vẫn MỜ trong khung chat dù cờ ORIGINAL
/// đã bật và file gốc nét (user live 2026-12-05 18:57: "bấm vào
/// mới thấy rõ"). Thumb server sinh ra là ảnh nhỏ; gửi luôn URL
/// gốc (`original_url()`) làm thumbUrl để bong bóng chat tải
/// thẳng ảnh full-res, nét ngay không cần bấm. Server đã lưu các
/// URL này cho photoId này nên không thêm lượt upload nào; nếu
/// không có URL gốc nào thì giữ thumb server trả về. Nội dung/
/// format card không đổi; chỉ đổi URL xem trước trong params gửi.
/// Chưa có bằng chứng live rằng server giữ nguyên thumbUrl ta
/// gửi (thay vì thay bằng thumb nó tự sinh) — cần test live trên
/// Mac sau khi lên main: /menu trong nhóm, xem nét ngay trong
/// khung chat hay vẫn mờ.
/// LƯU Ý TRUNG THỰC: upload (`photo_original/upload`) KHÔNG có
/// param chất lượng và server không trả `oriUrl` — cờ gốc chỉ có
/// ở bước SEND này; server dùng photoId + cờ để chọn bản gốc nó
/// đã lưu lúc upload. Chưa có bằng chứng live dạng byte (so
/// sánh bytes tải về) rằng server tôn trọng cờ — cần test live
/// trên Mac sau khi lên main. Đừng nhầm với
/// `properties.is_original` của sticker (xem
/// `custom_sticker_params`): đó là field khác, không điều khiển
/// chất lượng ảnh.
/// Hàm thuần để test được mapping mà không cần đăng nhập.
fn photo_original_send_params(
    img: &UploadAttachmentImageResponse,
    client_id: i64,
    desc: &str,
    mention_info: Option<&Value>,
    thread_id: &str,
    is_group: bool,
) -> Value {
    let original_url = img.original_url();
    // Xem trước trong khung chat = thumbUrl (xem doc hàm): gửi URL
    // gốc làm thumb để bong bóng chat nét ngay, không cần bấm vào.
    let thumb_url = if original_url.is_empty() {
        img.thumb_url.as_str()
    } else {
        original_url
    };
    let mut p = serde_json::json!({
        "photoId": img.photo_id,
        "clientId": client_id.to_string(),
        "desc": desc,
        "width": img.width,
        "height": img.height,
        "rawUrl": original_url,
        "hdUrl": img.hd_url,
        "thumbUrl": thumb_url,
        "hdSize": img.total_size.to_string(),
        "zsource": -1,
        "ttl": 0,
        "is_original": 1,
        "jcp": "{\"is_original\":1,\"isOriginal\":1}",
    });
    if img.width == 0 || img.height == 0 {
        if let Some(o) = p.as_object_mut() {
            o.remove("width");
            o.remove("height");
        }
    }
    if is_group {
        p["grid"] = Value::String(thread_id.to_string());
        p["oriUrl"] = Value::String(original_url.to_string());
    } else {
        p["toid"] = Value::String(thread_id.to_string());
        p["normalUrl"] = Value::String(original_url.to_string());
    }
    if is_group {
        if let Some(m) = mention_info {
            p["mentionInfo"] = m.clone();
        }
    }
    p
}

impl ZaloBot {
    pub fn api(&self) -> &ZaloApi {
        &self.api
    }

    /// Mở WebSocket listen, trả receiver cho caller tự xử lý event.
    /// JS cũ tự reconnect/backfill/watchdog — caller (apps/john-tran/src/listen.rs) làm phần đó.
    ///
    /// GIỮ `Listener` trong `self.listener`: dùng `create_listener()`
    /// thay cho `api.listen()` — `api.listen()` tạo `Listener` cục bộ
    /// rồi drop ngay khi trả `rx`, mà drop `Listener` là đóng kênh stop
    /// → `Disconnected { code: 1000, reason: "stopped" }` ngay sau khi
    /// nối (xem comment ở field `listener`). Listener cũ được thay khi
    /// reconnect — task của nó đã kết thúc lúc vòng listen trước rớt
    /// nên drop `stop_tx` lúc này chỉ là dọn dẹp.
    pub async fn listen(&self) -> Result<mpsc::UnboundedReceiver<ListenerEvent>, String> {
        let mut listener = self.api.create_listener().with_retry_on_close(true);
        let rx = listener.start().map_err(|e| e.to_string())?;
        *self.listener.lock().unwrap() = Some(listener);
        Ok(rx)
    }

    /// Dừng listener đang giữ — chỉ gọi khi shutdown thật (SIGINT/SIGTERM
    /// hoặc thoát sau 3 lần fail). Sau khi gọi, `listen()` mở lại
    /// listener mới bình thường.
    pub async fn stop_listen(&self) {
        let listener = self.listener.lock().unwrap().take();
        if let Some(mut l) = listener {
            l.stop().await;
        }
    }

    /// Lấy ID của My Documents (Cloud của tôi / Truyền File) từ session Zalo.
    pub fn send2me_id(&self) -> Option<String> {
        let client = self.api.api_client();
        client
            .ctx()
            .login_info
            .extra
            .get("send2me_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
    }

    pub async fn send_message(
        &self,
        thread_id: &str,
        msg: &str,
        is_group: bool,
    ) -> Result<i64, String> {
        let (msg_id, _) = self.send_message_track(thread_id, msg, is_group).await?;
        Ok(msg_id)
    }

    /// Gửi tin nhắn văn bản và trả về `(msg_id, cli_msg_id)` để có thể thu hồi sau.
    /// cli_msg_id do upstream trả (pin mới) — dùng để hẹn thu hồi.
    pub async fn send_message_track(
        &self,
        thread_id: &str,
        msg: &str,
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let resp = self
            .api
            .send_message(msg, thread_id, thread_type_u8(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok((resp.msg_id, resp.cli_msg_id))
    }

    /// Màu chữ ngẫu nhiên cho chữ riêng (styled text): 1 trong 7 màu hex
    /// đậm (cùng bảng RANDOM_TEXT_COLORS_DARK của canvas — đọc được trên
    /// nền chat trắng). Dạng chuỗi `c_RRGGBB` như `send_styled_text` dùng
    /// cho SUCCESS của /stk (đã chứng minh live: gửi thành công).
    fn random_chat_color() -> &'static str {
        const COLORS: [&str; 7] = [
            "1a56db", "b91c1c", "047857", "6d28d9", "b45309", "0e7490", "be185d",
        ];
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e3779b97f4a7c15);
        let mut x = n ^ 0x2545f4914f6cdd1d;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        COLORS[(x.wrapping_mul(0x2545f4914f6cdd1d) % 7) as usize]
    }

    /// Dựng `textProperties` cho tin styled text — ĐÚNG dạng đã chứng minh
    /// live qua `send_styled_text` (/stk SUCCESS: gửi thành công, không
    /// fallback): CHUỖI JSON `{"styles":[{"start":0,"len":N,"st":"c_hex"}],
    /// "ver":0}`, `len` tính bằng UTF-16 code units như bản JS.
    /// Dạng cũ (object `{"msg":...,"styles":[{"st":1..4}]}`) bị Zalo từ
    /// chối live (log "[send] styled text bị từ chối", user chưa bao giờ
    /// thấy màu random) nên mỗi câu StyledText tốn 2 POST (thử styled →
    /// lỗi → fallback text thường). Dạng chuỗi này giữ được màu ngẫu nhiên
    /// mà chỉ tốn 1 POST khi thành công; caller vẫn fallback như cũ nếu lỗi.
    fn styled_text_properties(msg: &str) -> Value {
        let len = msg.encode_utf16().count();
        let color = Self::random_chat_color();
        Value::String(format!(
            "{{\"styles\":[{{\"start\":0,\"len\":{len},\"st\":\"c_{color}\"}}],\"ver\":0}}"
        ))
    }

    /// Gửi tin text với 1 màu ngẫu nhiên qua `textProperties` (dạng chuỗi
    /// như `send_styled_text`, đã chứng minh live). Upstream
    /// `send_message_options` đã hỗ trợ field này (pin d3b2cda).
    /// Dùng cho chữ riêng chưa hoà vào card (fallback text khi render card lỗi).
    /// Caller (listen.rs) fallback sang gửi text thường khi Zalo từ chối,
    /// nên tin vẫn tới nơi, chỉ không có màu.
    pub async fn send_styled_message_track(
        &self,
        thread_id: &str,
        msg: &str,
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let text_properties = Self::styled_text_properties(msg);
        let opts = SendMessageOptions {
            message: msg.to_string(),
            thread_id: thread_id.to_string(),
            thread_type: thread_type(is_group),
            mention_info: None,
            quote_msg_id: None,
            quote_owner_id: None,
            quote_cli_id: None,
            quote_type: None,
            quote_ts: None,
            quote_data: None,
            quote_ttl: None,
            attachments: None,
            text_properties: Some(text_properties),
            urgency: None,
            meta_data: None,
            ttl: None,
            visibility: None,
        };
        let resp = self
            .api
            .send_message_options(opts)
            .await
            .map_err(|e| e.to_string())?;
        Ok((resp.msg_id, resp.cli_msg_id))
    }

    /// Như `send_styled_message_track` nhưng kèm mentions (tag người gọi):
    /// `mention_info` + `text_properties` (màu ngẫu nhiên, dạng chuỗi đã
    /// chứng minh live) gửi cùng trong 1 tin. Dùng cho chữ riêng fallback
    /// khi render card lỗi — vừa giữ màu ngẫu nhiên (quyết định 06:37),
    /// vừa tag thật người gọi (quy tắc tag 2026-11-27). `mentions` rỗng
    /// thì gửi như styled thường.
    pub async fn send_styled_message_with_mentions_track(
        &self,
        thread_id: &str,
        msg: &str,
        mentions: &[SendMention],
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let text_properties = Self::styled_text_properties(msg);
        let opts = SendMessageOptions {
            message: msg.to_string(),
            thread_id: thread_id.to_string(),
            thread_type: thread_type(is_group),
            mention_info: if mentions.is_empty() {
                None
            } else {
                Some(mention_info_value(mentions))
            },
            quote_msg_id: None,
            quote_owner_id: None,
            quote_cli_id: None,
            quote_type: None,
            quote_ts: None,
            quote_data: None,
            quote_ttl: None,
            attachments: None,
            text_properties: Some(text_properties),
            urgency: None,
            meta_data: None,
            ttl: None,
            visibility: None,
        };
        let resp = self
            .api
            .send_message_options(opts)
            .await
            .map_err(|e| e.to_string())?;
        Ok((resp.msg_id, resp.cli_msg_id))
    }

    /// Giờ VN HH:MM:SS lúc log — client crate không phụ thuộc crate
    /// `commands` (hướng phụ thuộc ngược) nên tính tại chỗ bằng
    /// SystemTime + offset UTC+7, cùng công thức với
    /// `commands::syscmds::vietnam_time_hms_from_unix`.
    fn vn_hms_now() -> String {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let s = (secs as i64 + 7 * 3600).rem_euclid(86400);
        format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    }

    /// Cắt caption cho log (1 dòng, ~200 ký tự) — cùng quy tắc với
    /// `commands::syscmds::log_snippet` (client không phụ thuộc commands).
    fn snippet_200(s: &str) -> String {
        let one_line: String = s
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let one_line = one_line.trim();
        if one_line.chars().count() <= 200 {
            return one_line.to_string();
        }
        let mut out: String = one_line.chars().take(200).collect();
        out.push('…');
        out
    }

    /// Gửi 1 ảnh tĩnh kèm caption qua `photo_original/send` với cờ
    /// ORIGINAL (`is_original: 1` + `jcp` is_original, xem
    /// `photo_original_send_params`): upload qua upstream
    /// `upload_attachment` (trả photoId + URL + kích thước), rồi
    /// tự POST `photo_original/send` qua `post_encrypted` như
    /// `send_custom_sticker_url` làm với `photo_url` — KHÔNG qua
    /// `send_message_options` của upstream vì lib pin bac9cc71
    /// hardcode `jcp: {"convertible":"jxl"}` và không bao giờ gửi
    /// `is_original` (đó là lý do mọi ảnh bot gửi từ lúc port Rust
    /// đều ra HD — cơ chế gốc của bot JS cũ bị rớt khi port).
    /// Giữ nguyên format 1 tin: ảnh trên + caption đầy đủ dưới +
    /// mention thật (nhóm). Retry lỗi 112 như đường cũ (tối đa 1
    /// lần, nghỉ 500ms); log `[send-media]` kèm `orig=1`.
    /// Trả `(msg_id, cli_msg_id)` như `send_media_file_track` —
    /// cli_msg_id = clientId đã gửi (Zalo chỉ trả `{msgId}`, đúng
    /// JS `sendMessage.js`: tự gắn cliMsgId = clientId).
    /// Mention ở chat riêng lỗi to như upstream ("Mentions are only
    /// supported in group threads") thay vì lặng lẽ bỏ.
    async fn send_photo_original_track(
        &self,
        thread_id: &str,
        file: &str,
        caption: &str,
        mentions: &[SendMention],
        is_group: bool,
        group_name: Option<&str>,
    ) -> Result<(i64, i64), String> {
        if !is_group && !mentions.is_empty() {
            return Err("Mentions are only supported in group threads".to_string());
        }
        let send_started = std::time::Instant::now();
        let mention_info = if mentions.is_empty() {
            None
        } else {
            Some(mention_info_value(mentions))
        };
        let mut last_err: Option<String> = None;
        for attempt in 0..2 {
            match self
                .send_photo_original_once(
                    thread_id,
                    file,
                    caption,
                    mention_info.as_ref(),
                    is_group,
                )
                .await
            {
                Ok(ids) => {
                    let file_kb = std::fs::metadata(file).map(|m| m.len() / 1024).unwrap_or(0);
                    let time_hms = Self::vn_hms_now();
                    let cap = Self::snippet_200(caption);
                    let cap_part = if cap.is_empty() {
                        String::new()
                    } else {
                        format!(" caption=\"{cap}\"")
                    };
                    match group_name.filter(|g| !g.is_empty() && *g != thread_id) {
                        Some(name) => println!(
                            "[send-media] orig=1 ms={} file_kb={file_kb} is_group={is_group} nhom=\"{name}\" ({thread_id}) time={time_hms}{cap_part}",
                            send_started.elapsed().as_millis()
                        ),
                        None => println!(
                            "[send-media] orig=1 ms={} file_kb={file_kb} is_group={is_group} nhom={thread_id} time={time_hms}{cap_part}",
                            send_started.elapsed().as_millis()
                        ),
                    }
                    return Ok(ids);
                }
                Err(e) => {
                    if should_retry_empty_upload_112(&e) && attempt == 0 {
                        eprintln!(
                            "[stk-send] gui anh ORIGINAL loi 112, thu lai toan bo lan 2 sau 500ms"
                        );
                        last_err = Some(e);
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| "Gửi ảnh gốc thất bại.".to_string()))
    }

    /// Một lần upload + gửi ảnh ORIGINAL (không retry): upload qua
    /// upstream rồi POST `photo_original/send` với params
    /// `photo_original_send_params`. Lỗi trả nguyên văn để caller
    /// quyết retry (chỉ lỗi 112 được thử lại).
    async fn send_photo_original_once(
        &self,
        thread_id: &str,
        file: &str,
        caption: &str,
        mention_info: Option<&Value>,
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let client = self.api.api_client();
        let uploaded = upload_attachment(
            client,
            vec![AttachmentSource::Path(file.to_string())],
            thread_id,
            thread_type(is_group),
        )
        .await
        .map_err(|e| e.to_string())?;
        let img = match uploaded.into_iter().next() {
            Some(UploadAttachmentType::Image(img)) => img,
            _ => {
                return Err(
                    "Upload ảnh không trả về ảnh (file không phải jpg/jpeg/png/webp)."
                        .to_string(),
                );
            }
        };
        let client_id = now_ms();
        let params = photo_original_send_params(
            &img,
            client_id,
            caption,
            mention_info,
            thread_id,
            is_group,
        );
        let path = if is_group {
            "/api/group/photo_original/send"
        } else {
            "/api/message/photo_original/send"
        };
        let base_url = client.service_url("file", path).map_err(|e| e.to_string())?;
        let url = client
            .make_url(&base_url, &[("nretry", "0".to_string())], true)
            .map_err(|e| e.to_string())?;
        let result: Value = client
            .post_encrypted(&url, &params)
            .await
            .map_err(|e| e.to_string())?;
        let msg_id = extract_asyncfile_msg_id(&result)
            .ok_or_else(|| "Gửi ảnh gốc: server không trả msgId.".to_string())?;
        Ok((msg_id, client_id))
    }

    /// Đường gửi media kèm caption + mention trong CÙNG 1 tin (ảnh
    /// tĩnh / GIF / video / audio): ảnh tĩnh jpg/jpeg/png/webp đi
    /// đường ORIGINAL mới (`send_photo_original_track`: upload
    /// `photo_original` + `photo_original/send` với cờ
    /// `is_original`, đúng cơ chế bot JS cũ); GIF / video / audio
    /// đi `send_message_options` + `AttachmentSource::Path` như cũ.
    /// Retry lỗi 112, log `[send-media]`. Trả `(msg_id,
    /// cli_msg_id)` để hỗ trợ tự thu hồi sau TTL.
    /// LỊCH SỬ: 2026-12-03 hàm này CHẶN ảnh tĩnh (user chốt xoá hẳn
    /// đường HD, ảnh tĩnh bắt đi `send_file_original` để giữ bytes
    /// gốc). 2026-12-05 user đổi lại: card phải về dạng cũ — 1 tin
    /// duy nhất, ảnh nằm trên, caption đầy đủ nằm dưới — nên chặn
    /// đó BỎ: ảnh tĩnh quay lại đường này. 2026-12-05 (fix
    /// ORIGINAL): kết luận cũ "đường ảnh KHÔNG THỂ ra ORIGINAL"
    /// SAI — đội trước chỉ kiểm tra `properties.is_original` của
    /// sticker + upstream zca-js, bỏ sót cờ top-level
    /// `is_original` trong `photo_original/send` mà bot JS cũ đã
    /// gửi (vendored zalo-client 3.0.0). Ảnh tĩnh nay gửi với cờ
    /// đó; `send_file_original` vẫn còn cho các chỗ gửi dạng tài
    /// liệu (không caption). CHƯA CHỨNG MINH LIVE dạng byte rằng
    /// server tôn trọng cờ — test trên Mac sau khi lên main.
    pub async fn send_media_file_track(
        &self,
        thread_id: &str,
        file: &str,
        caption: &str,
        mentions: &[SendMention],
        is_group: bool,
        group_name: Option<&str>,
    ) -> Result<(i64, i64), String> {
        self.send_media_file_track_thumb(
            thread_id, file, caption, None, mentions, is_group, group_name,
        )
        .await
    }

    /// Như `send_media_file_track` nhưng cho phép caller đưa thumbnail
    /// URL sẵn có (vd thumbnail trích từ trang của autodown) để đường
    /// video dùng luôn, khỏi cắt frame bằng ffmpeg.
    pub async fn send_media_file_track_thumb(
        &self,
        thread_id: &str,
        file: &str,
        caption: &str,
        thumbnail_url: Option<&str>,
        mentions: &[SendMention],
        is_group: bool,
        group_name: Option<&str>,
    ) -> Result<(i64, i64), String> {
        // Ảnh tĩnh mang được caption → đường ORIGINAL mới; GIF /
        // video / audio / đuôi lạ giữ nguyên đường upstream cũ.
        if is_photo_original_candidate(Path::new(file)) {
            return self
                .send_photo_original_track(
                    thread_id, file, caption, mentions, is_group, group_name,
                )
                .await;
        }
        // Video (mp4/mov/webm) → tin nhắn VIDEO inline (`send_video`,
        // msgType 5) thay vì file đính kèm `.mp4` (live 2026-12-05:
        // autodown/vdgirl đến dạng file). Chỉ khi không có mention
        // thật cần giữ (video message không mang mention_info — có
        // mention thì giữ đường file để không mất tag người gọi).
        // Lỗi đường video → fallback file đính kèm như cũ, không mất tin.
        if is_video_file(Path::new(file)) && mentions.is_empty() {
            match self
                .send_video_file(thread_id, file, caption, thumbnail_url, is_group)
                .await
            {
                Ok(ids) => return Ok(ids),
                Err(e) => println!(
                    "[send-video] gui video that bai ({e}), fallback gui file dinh kem"
                ),
            }
        }
        self.send_media_file_inner(thread_id, file, caption, mentions, is_group, group_name)
            .await
    }

    /// Thân cũ của `send_media_file_track`: gửi file đính kèm qua
    /// upstream `send_message_options` (retry lỗi 112, log [send-media]).
    async fn send_media_file_inner(
        &self,
        thread_id: &str,
        file: &str,
        caption: &str,
        mentions: &[SendMention],
        is_group: bool,
        group_name: Option<&str>,
    ) -> Result<(i64, i64), String> {
        // Lỗi 112 (live 2026-12-03, /stk dis): upload 1 chunk duy nhất
        // mà chunk đầu lỗi mạng rồi retry bị server trả Duplicated →
        // upstream chỉ còn response tổng hợp KHÔNG mang URL/id nào,
        // vẫn đẩy tiếp sang `photo_original/send` với URL rỗng →
        // server trả `error_code=112` không message ("Lỗi không xác
        // định (code 112)"). Đây là lỗi thoáng qua của 1 lần upload,
        // không phải lỗi hệ thống: thử lại TOÀN BỘ lần gửi (upload
        // mới với clientId mới — server không còn coi là trùng) thì
        // khỏi. Chỉ retry đúng lỗi 112, tối đa 1 lần, nghỉ 500ms
        // trước lần 2; lỗi khác trả ngay như cũ, không retry bừa
        // (tránh gửi trùng khi tin đã đi). Xem `should_retry_112`.
        let build_opts = || SendMessageOptions {
            message: caption.to_string(),
            thread_id: thread_id.to_string(),
            thread_type: thread_type(is_group),
            mention_info: if mentions.is_empty() {
                None
            } else {
                Some(mention_info_value(mentions))
            },
            quote_msg_id: None,
            quote_owner_id: None,
            quote_cli_id: None,
            quote_type: None,
            quote_ts: None,
            quote_data: None,
            quote_ttl: None,
            attachments: Some(vec![AttachmentSource::Path(file.to_string())]),
            text_properties: None,
            urgency: None,
            meta_data: None,
            ttl: None,
            visibility: None,
        };
        let send_started = std::time::Instant::now();
        let mut resp = None;
        let mut last_err: Option<String> = None;
        for attempt in 0..2 {
            match self.api.send_message_options(build_opts()).await {
                Ok(r) => {
                    resp = Some(r);
                    break;
                }
                Err(e) => {
                    let msg = e.to_string();
                    if should_retry_empty_upload_112(&msg) && attempt == 0 {
                        eprintln!(
                            "[stk-send] gui file loi 112 (upload rong sau Duplicated?), thu lai toan bo lan 2 sau 500ms"
                        );
                        last_err = Some(msg);
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                    last_err = Some(msg);
                    break;
                }
            }
        }
        let resp = match resp {
            Some(r) => r,
            None => {
                return Err(last_err
                    .unwrap_or_else(|| "Gửi file đính kèm thất bại.".to_string()))
            }
        };
        // Đo tách: upload chunk + POST photo send đều nằm TRONG upstream
        // `send_message_options` (Zalo-RS: `send_uploaded_attachments`
        // là private, bot không tách được ở tầng này) nên log tổng +
        // kích thước file để đối chiếu (file to có chậm hơn không).
        // Tách thật 2 bước phải làm ở Zalo-RS (log trong
        // `upload_attachment` + `send_uploaded_attachments`).
        // Log chi tiết (2026-11-28): thêm giờ VN lúc gửi xong + tên nhóm
        // (caller ở listen truyền tên đã resolve từ cache; tầng client
        // không có cache tên nên wrapper nội bộ truyền None → log ID số)
        // + caption đã cắt (~200 ký tự, 1 dòng). Caption là nội dung BOT
        // gửi (tag + JOHNTRAN + text); nội dung tin nhắn của NGƯỜI DÙNG
        // đã có trong dòng latency / `[slow]` cùng lệnh.
        let file_kb = std::fs::metadata(file).map(|m| m.len() / 1024).unwrap_or(0);
        let time_hms = Self::vn_hms_now();
        let cap = Self::snippet_200(caption);
        let cap_part = if cap.is_empty() {
            String::new()
        } else {
            format!(" caption=\"{cap}\"")
        };
        match group_name.filter(|g| !g.is_empty() && *g != thread_id) {
            Some(name) => println!(
                "[send-media] ms={} file_kb={file_kb} is_group={is_group} nhom=\"{name}\" ({thread_id}) time={time_hms}{cap_part}",
                send_started.elapsed().as_millis()
            ),
            None => println!(
                "[send-media] ms={} file_kb={file_kb} is_group={is_group} nhom={thread_id} time={time_hms}{cap_part}",
                send_started.elapsed().as_millis()
            ),
        }
        Ok((resp.msg_id, resp.cli_msg_id))
    }

    pub async fn get_group_info(
        &self,
        group_ids: Vec<String>,
    ) -> Result<serde_json::Value, String> {
        let client = self.api.api_client();
        let base_url = client
            .service_url("group", "/api/group/getmg-v2")
            .map_err(|e| e.to_string())?;
        let url = client
            .make_url(&base_url, &[("nretry", "0".to_string())], true)
            .map_err(|e| e.to_string())?;
        let mut grid_ver_map = serde_json::Map::new();
        for id in group_ids {
            grid_ver_map.insert(id, Value::from(0));
        }
        let params = serde_json::json!({
            "gridVerMap": Value::Object(grid_ver_map).to_string(),
        });
        client
            .post_encrypted::<Value>(&url, &params)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn get_user_info(&self, uids: &[&str]) -> Result<serde_json::Value, String> {
        let resp = self
            .api
            .get_user_info(uids)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(resp).map_err(|e| e.to_string())
    }

    pub async fn find_user(&self, phone: &str) -> Result<serde_json::Value, String> {
        let resp = self
            .api
            .find_user(phone, None)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(resp).map_err(|e| e.to_string())
    }

    /// Thêm thành viên vào nhóm — cần cho lệnh /adduser.
    /// Trả về nguyên `AddUserToGroupResponse` upstream để router dùng
    /// `resp.error_members` (rỗng = thành công, theo
    /// commands::admin::adduser_on_add_result).
    pub async fn add_user_to_group(
        &self,
        member_ids: Vec<String>,
        group_id: &str,
    ) -> Result<AddUserToGroupResponse, String> {
        let resp = self
            .api
            .add_user_to_group(member_ids, group_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Lấy tất cả nhóm bot đang tham gia — cần cho /bot status liệt kê
    /// nhóm đang bật. `resp.grid_ver_map` map grid -> version; key chính
    /// là danh sách group id, router đối chiếu với ThreadData.bot_enabled.
    pub async fn get_all_groups(&self) -> Result<GetAllGroupsResponse, String> {
        let resp = self
            .api
            .get_all_groups()
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Xóa tin nhắn của người khác trong nhóm, cho mọi người thấy —
    /// cần cho lệnh /delmsg (và anti-recall khi cần xóa tin vi phạm).
    /// Luôn gọi upstream với `only_me = false` (xóa cho mọi người).
    /// Upstream tự chặn 2 trường hợp và lỗi được trả về nguyên văn,
    /// không nuốt lặng: (1) tin của chính bot + only_me=false ->
    /// "To delete your message for everyone, use undo api instead"
    /// (xóa tin của mình cho mọi người phải dùng undo API — xem
    /// `undo_message` ngay dưới); (2) chat riêng + only_me=false ->
    /// "Can't delete message for everyone in a private chat". Router
    /// nhận lỗi đó thì báo đúng câu cho user, không giả vờ đã xóa.
    /// `resp.status`: mã trạng thái upstream trả về (0 = OK theo quy
    /// ước chung; lỗi HTTP/API đã thành Err từ trước).
    pub async fn delete_message(
        &self,
        thread_id: &str,
        cli_msg_id: &str,
        msg_id: &str,
        uid_from: &str,
        is_group: bool,
    ) -> Result<DeleteMessageResponse, String> {
        let dest = delete_destination(thread_id, cli_msg_id, msg_id, uid_from, is_group);
        let resp = self
            .api
            .delete_message(dest, false)
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Xóa tin nhắn CỦA CHÍNH BOT cho mọi người — cần cho /delmsg khi
    /// bot tự xóa tin mình gửi, và anti-recall khi cần thu hồi tin bot.
    /// `delete_message` upstream từ chối trường hợp này ("To delete
    /// your message for everyone, use undo api instead") nên phải dùng
    /// undo API: nhóm -> /api/group/undomsg, riêng ->
    /// /api/message/undo. Lỗi upstream trả nguyên văn, không nuốt.
    /// `resp.status`: mã trạng thái upstream (0 = OK theo quy ước
    /// chung; lỗi HTTP/API đã thành Err từ trước).
    pub async fn undo_message(
        &self,
        thread_id: &str,
        cli_msg_id: &str,
        msg_id: &str,
        is_group: bool,
    ) -> Result<UndoResponse, String> {
        let payload = undo_payload(msg_id, cli_msg_id);
        let resp = self
            .api
            .undo(payload, thread_id, thread_type(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Kick thành viên khỏi nhóm — cần cho lệnh /autokick và anti.
    /// Trả về nguyên `RemoveUserFromGroupResponse` upstream để router
    /// dùng `resp.error_members` (rỗng = thành công, giống hệt
    /// add_user_to_group; ai kick lỗi thì nằm trong danh sách đó).
    pub async fn remove_user_from_group(
        &self,
        member_ids: Vec<String>,
        group_id: &str,
    ) -> Result<RemoveUserFromGroupResponse, String> {
        let resp = self
            .api
            .remove_user_from_group(member_ids, group_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Gửi sticker — cần cho lệnh /spamsticker (job gửi sticker
    /// hiệu ứng mỗi 1200ms). Trả về nguyên `SendStickerResponse`
    /// upstream (`msg_id` dạng Value vì Zalo có thể trả chuỗi hoặc
    /// số). Lỗi upstream trả nguyên văn, không nuốt: id == 0 ->
    /// "Missing sticker id", sticker_type == 0 -> "Missing sticker
    /// type" (JS luôn mặc định type = 1 khi thiếu nên router cứ
    /// truyền type >= 1 là an toàn). `cate_id` là i64 — upstream
    /// chỉ nhận số.
    pub async fn send_sticker(
        &self,
        sticker_id: i64,
        cate_id: i64,
        sticker_type: i64,
        thread_id: &str,
        is_group: bool,
    ) -> Result<SendStickerResponse, String> {
        let payload = sticker_payload(sticker_id, cate_id, sticker_type);
        let resp = self
            .api
            .send_sticker(payload, thread_id, thread_type(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Gửi tin nhắn kèm mentions (tag người dùng) — cần cho lệnh
    /// /spam (mỗi tick tag 1 người). `mentions` là mảng
    /// `SendMention { uid, pos, len }` với pos/len tính theo đơn vị
    /// UTF-16 đúng như JS `build_spam_text` (commands::autocmds)
    /// đã tính. Upstream chỉ dùng mention ở NHÓM (đi endpoint
    /// /api/group/mention); chat riêng thì mention bị bỏ qua và
    /// tin gửi như thường. Trả msg_id (i64) như `send_message`.
    /// Lỗi upstream trả nguyên văn, không nuốt.
    pub async fn send_message_with_mentions(
        &self,
        thread_id: &str,
        msg: &str,
        mentions: &[SendMention],
        is_group: bool,
    ) -> Result<i64, String> {
        let (msg_id, _) = self
            .send_message_with_mentions_track(thread_id, msg, mentions, is_group)
            .await?;
        Ok(msg_id)
    }

    pub async fn send_message_with_mentions_track(
        &self,
        thread_id: &str,
        msg: &str,
        mentions: &[SendMention],
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let opts = SendMessageOptions {
            message: msg.to_string(),
            thread_id: thread_id.to_string(),
            thread_type: thread_type(is_group),
            mention_info: if mentions.is_empty() {
                None
            } else {
                Some(mention_info_value(mentions))
            },
            quote_msg_id: None,
            quote_owner_id: None,
            quote_cli_id: None,
            quote_type: None,
            quote_ts: None,
            quote_data: None,
            quote_ttl: None,
            attachments: None,
            text_properties: None,
            urgency: None,
            meta_data: None,
            ttl: None,
            visibility: None,
        };
        let resp = self
            .api
            .send_message_options(opts)
            .await
            .map_err(|e| e.to_string())?;
        Ok((resp.msg_id, resp.cli_msg_id))
    }

    /// Gửi tin nhắn văn bản kèm mention + textProperties (chữ styled
    /// của Zalo, vd tô màu/gạch chân 1 đoạn) — cần cho /stk báo SUCCESS
    /// ("SUCCESS" xanh lá đậm gạch chân như code Python gốc).
    /// `style_json` là CHUỖI JSON textProperties, vd
    /// `{"styles":[{"start":0,"len":7,"st":"c_15a85f,b,u"}],"ver":0}`
    /// (dạng chuỗi như zlapi Python `Message.style`).
    pub async fn send_styled_text(
        &self,
        thread_id: &str,
        msg: &str,
        mentions: &[SendMention],
        style_json: &str,
        is_group: bool,
    ) -> Result<i64, String> {
        let opts = SendMessageOptions {
            message: msg.to_string(),
            thread_id: thread_id.to_string(),
            thread_type: thread_type(is_group),
            mention_info: if mentions.is_empty() {
                None
            } else {
                Some(mention_info_value(mentions))
            },
            quote_msg_id: None,
            quote_owner_id: None,
            quote_cli_id: None,
            quote_type: None,
            quote_ts: None,
            quote_data: None,
            quote_ttl: None,
            attachments: None,
            text_properties: Some(Value::String(style_json.to_string())),
            urgency: None,
            meta_data: None,
            ttl: None,
            visibility: None,
        };
        let resp = self
            .api
            .send_message_options(opts)
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp.msg_id)
    }

    /// Lấy chi tiết một category sticker (danh sách sticker kèm
    /// effectId) — cần cho /spamsticker nạp kho sticker hiệu ứng.
    /// Trả về nguyên `Value` thô của upstream (shape thay đổi theo
    /// phiên bản Zalo) — router parse bằng helper thuần
    /// `extract_sticker_entries` + `parse_sticker_entry` trong file
    /// này (port đúng JS `core/stickerStore.js`), rồi lọc hiệu ứng
    /// bằng `commands::autocmds::is_effect_sticker`.
    /// GIỚI HẠN: upstream chỉ nhận `cate_id: i64`. JS thử cả cateId
    /// dạng chuỗi (hash) lẫn số; cateId nào không parse được thành
    /// số thì không gọi được qua wrapper này — router bỏ qua cate
    /// đó khi quét kho (giống JS: `Number(cateId)` ra NaN thì lần
    /// thử đó cũng rỗng). Lỗi upstream trả nguyên văn, không nuốt.
    pub async fn get_sticker_category_detail(
        &self,
        cate_id: i64,
    ) -> Result<GetStickerCategoryDetailResponse, String> {
        let resp = self
            .api
            .get_sticker_category_detail(cate_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Quét URL bằng Zalo scanURL — bọc `ZaloApi::scan_url` (POST
    /// `/api/scan-url`, params mã hóa `{"url": url}`).
    /// Trả JSON thô (`ScanUrlResponse = Value`, đã bóc envelope):
    /// `isSafe === false` nghĩa là không an toàn — xem
    /// `anti::url_scan::scan_result_is_unsafe`. Dùng cho anti_link /
    /// anti_danger_link (`NeedUrlScan`).
    pub async fn scan_url(&self, url: &str) -> Result<ScanUrlResponse, String> {
        let resp = self.api.scan_url(url).await.map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Gửi tin nhắn thoại — cần cho /noi (TTS) và /getvoice.
    /// `voice_url` phải là URL ĐÃ UPLOAD của file .aac (không phải
    /// đường dẫn local) — lấy bằng `upload_voice_url` ngay dưới
    /// (đúng luồng JS: ffmpeg mp3->aac rồi upload, xem
    /// `utils/media.js::processAudio`). Upstream tự đo `fileSize`
    /// bằng HEAD request (lỗi thì coi như 0, không chặn gửi).
    /// Trả về nguyên `SendVoiceResponse` upstream (`msg_id` dạng
    /// Value). Lỗi upstream trả nguyên văn, không nuốt: voice_url
    /// rỗng -> "Missing voiceUrl".
    pub async fn send_voice(
        &self,
        thread_id: &str,
        voice_url: &str,
        ttl: Option<i64>,
        is_group: bool,
    ) -> Result<SendVoiceResponse, String> {
        let opts = send_voice_options(voice_url, ttl);
        let resp = self
            .api
            .send_voice(opts, thread_id, thread_type(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Upload file .aac lên Zalo rồi trả về voiceUrl dùng cho
    /// `send_voice` — một nửa còn lại của luồng voice JS
    /// (`utils/media.js::processAudio`: upload -> fileUrl ->
    /// thêm ".aac" nếu thiếu). Caller PHẢI convert mp3->aac bằng
    /// ffmpeg TRƯỚC khi gọi (như JS; commands::media::getvoice
    /// đã làm bước này). File .aac đi vào loại upload File nên
    /// kết quả có `file_url`. Lỗi khi Zalo không trả URL thì trả
    /// đúng câu JS: "Zalo không trả URL file âm thanh sau upload."
    /// Lỗi upload upstream trả nguyên văn, không nuốt.
    pub async fn upload_voice_url(
        &self,
        aac_path: &str,
        thread_id: &str,
        is_group: bool,
    ) -> Result<String, String> {
        let resp = self
            .api
            .upload_attachment(
                vec![AttachmentSource::Path(aac_path.to_string())],
                thread_id,
                thread_type(is_group),
            )
            .await
            .map_err(|e| e.to_string())?;
        let file_url = uploaded_file_url(&resp)
            .ok_or_else(|| "Zalo không trả URL file âm thanh sau upload.".to_string())?;
        Ok(voice_url_from_file_url(&file_url))
    }

    /// Gửi danh thiếp (contact card) — cần cho /id (router map
    /// `IdOutcome::SendContactCard`, đúng JS plugins/commands/id.js
    /// `api.sendCard({userId, phoneNumber}, threadId, type)`) và
    /// anti-recall khôi phục danh thiếp (chat.recommended user).
    /// `phone_number` là None khi chỉ có userId (nhánh anti).
    /// Trả `SendCardResponse { msg_id: serde_json::Value }`. Lỗi upstream trả
    /// nguyên văn, không nuốt.
    pub async fn send_card(
        &self,
        user_id: &str,
        phone_number: Option<&str>,
        thread_id: &str,
        is_group: bool,
    ) -> Result<SendCardResponse, String> {
        let opts = send_card_options(user_id, phone_number);
        let resp = self
            .api
            .send_card(opts, thread_id, thread_type(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Gửi video bằng URL (không upload file) — cần cho anti-recall
    /// khôi phục video đã thu hồi (`AntiAction::SendRestoreVideo`,
    /// đúng JS anti.js `api.sendVideo({videoUrl, thumbnailUrl,
    /// duration, width, height, msg}, threadId, type)`).
    /// Upstream tự chặn video_url/thumbnail_url rỗng ("Missing
    /// videoUrl"/"Missing thumbnailUrl") và tự đo fileSize bằng
    /// HEAD (lỗi thì coi như 0). Trả `SendVideoResponse
    /// { msg_id: Value }`. Lỗi upstream trả nguyên văn, không nuốt.
    pub async fn send_video(
        &self,
        video_url: &str,
        thumbnail_url: &str,
        msg: Option<&str>,
        duration: i64,
        width: i64,
        height: i64,
        thread_id: &str,
        is_group: bool,
    ) -> Result<SendVideoResponse, String> {
        let opts = send_video_options(msg, video_url, thumbnail_url, duration, width, height);
        let resp = self
            .api
            .send_video(opts, thread_id, thread_type(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Gửi 1 file video local (mp4/mov/webm) dạng tin nhắn VIDEO inline
    /// (msgType 5) thay vì file đính kèm — user báo live 2026-12-05:
    /// video autodown/vdgirl đến dưới dạng file ".mp4" (tin text tên
    /// file) vì đường cũ (`send_message_options` + Path) đi
    /// `asyncfile/msg` (upstream `send_uploaded_attachments` gộp
    /// Video/File chung 1 shape). Đường này: upload file qua
    /// `upload_attachment` (upstream xếp mp4/mov/webm là Video, trả
    /// `file_url` CDN) rồi gọi `send_video` với URL đó + thumbnail +
    /// duration/width/height đo bằng ffprobe. Thumbnail: URL caller đưa
    /// (vd thumbnail trích từ trang) nếu có, không thì cắt 1 frame
    /// bằng ffmpeg rồi upload làm ảnh. Lỗi ở bất kỳ bước nào → Err để
    /// caller fallback đường file đính kèm như cũ (video vẫn tới tay
    /// user, chỉ không inline). Trả `(msg_id, 0)`: `send_video`
    /// upstream không trả cliMsgId (như các đường `_track` khác, echo
    /// tin tự gửi sẽ bổ sung id thật).
    pub async fn send_video_file(
        &self,
        thread_id: &str,
        file: &str,
        caption: &str,
        thumbnail_url: Option<&str>,
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let client = self.api.api_client();
        let uploaded = upload_attachment(
            client,
            vec![AttachmentSource::Path(file.to_string())],
            thread_id,
            thread_type(is_group),
        )
        .await
        .map_err(|e| e.to_string())?;
        let video_url = match uploaded.into_iter().next() {
            Some(UploadAttachmentType::Video(v)) => v.file_url,
            Some(UploadAttachmentType::File(f)) => f.file_url,
            _ => String::new(),
        };
        if video_url.trim().is_empty() {
            return Err("Upload video không trả về URL.".to_string());
        }
        // Thumbnail: URL caller đưa (thumbnail trích từ trang) → cắt
        // frame bằng ffmpeg rồi upload làm ảnh → lỗi thì không gửi
        // video (upstream chặn thumbnailUrl rỗng).
        let thumb_url = match thumbnail_url.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(u) => u.to_string(),
            None => {
                let thumb = extract_video_thumb(file).await?;
                let url = self.upload_image_url(&thumb, thread_id, is_group).await;
                let _ = std::fs::remove_file(&thumb);
                url?
            }
        };
        let (duration, width, height) = probe_video_file(file).await;
        let (width, height) = if width > 0 && height > 0 {
            (width, height)
        } else {
            (1280, 720)
        };
        let msg = if caption.trim().is_empty() {
            None
        } else {
            Some(caption)
        };
        let resp = self
            .send_video(
                &video_url,
                &thumb_url,
                msg,
                duration,
                width,
                height,
                thread_id,
                is_group,
            )
            .await?;
        let msg_id = resp
            .msg_id
            .as_i64()
            .or_else(|| resp.msg_id.as_str().and_then(|s| s.parse::<i64>().ok()))
            .unwrap_or(0);
        Ok((msg_id, 0))
    }

    /// Upload 1 file ảnh rồi trả URL CDN của nó (dùng làm thumbnail
    /// video): đúng đường `send_photo_original_once` nhưng chỉ lấy URL,
    /// không gửi tin. Lỗi trả nguyên văn.
    async fn upload_image_url(
        &self,
        file: &Path,
        thread_id: &str,
        is_group: bool,
    ) -> Result<String, String> {
        let client = self.api.api_client();
        let uploaded = upload_attachment(
            client,
            vec![AttachmentSource::Path(
                file.to_string_lossy().to_string(),
            )],
            thread_id,
            thread_type(is_group),
        )
        .await
        .map_err(|e| e.to_string())?;
        match uploaded.into_iter().next() {
            Some(UploadAttachmentType::Image(img)) => {
                let url = img.original_url();
                if url.trim().is_empty() {
                    return Err("Upload thumbnail không trả về URL.".to_string());
                }
                Ok(url.to_string())
            }
            _ => Err("Upload thumbnail không trả về ảnh.".to_string()),
        }
    }

    /// Gửi link (kèm preview) — cần cho anti-recall khôi phục link
    /// đã thu hồi (`AntiAction::SendRestoreLink`, đúng JS anti.js
    /// `api.sendLink({msg, link}, threadId, type)`, chat.recommended
    /// link). Upstream tự parse link lấy title/desc/thumb trước
    /// khi gửi. `msg` None thì upstream dùng chính link làm msg.
    /// Trả `SendLinkResponse { msg_id: Value }`. Lỗi upstream trả
    /// nguyên văn, không nuốt.
    pub async fn send_link(
        &self,
        msg: Option<&str>,
        link: &str,
        thread_id: &str,
        is_group: bool,
    ) -> Result<SendLinkResponse, String> {
        let opts = send_link_options(msg, link);
        let resp = self
            .api
            .send_link(opts, thread_id, thread_type(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Thêm reaction (cảm xúc) vào một tin nhắn — cần cho /noitu
    /// (solo prompt, đúng JS plugins/commands/noitu.js
    /// `api.addReaction(icon, {data, threadId, type})`), /stk
    /// (react tin người dùng, core/stk/command.js) và trạng thái
    /// lệnh 👀 -> ✅/😢 của core/message.js. `icon` là emoji (vd
    /// "👀", "✅", "😢"); upstream gửi `{rType: 0, source: 6,
    /// icon}`. Trả Value thô của upstream. Lỗi upstream trả
    /// nguyên văn, không nuốt.
    pub async fn add_reaction(
        &self,
        icon: &str,
        msg_id: &str,
        cli_msg_id: &str,
        thread_id: &str,
        is_group: bool,
    ) -> Result<Value, String> {
        let dest = reaction_destination(msg_id, cli_msg_id, thread_id, is_group);
        let resp = self
            .api
            .add_reaction(reaction_icon(icon), dest)
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp)
    }

    /// Upload ảnh sticker đã composite lên Zalo — một nửa của
    /// luồng /stk `ProcessStk` (đúng JS `api.uploadStickerImage(
    /// {filePath, threadId, threadType})` trong
    /// core/stickerService.js): file ≤512KB, upload 1 chunk
    /// multipart `chunkContent` lên file service
    /// (`/api/group|message/photo_original/upload`, params mã
    /// hóa AES, type 11 nhóm / 2 riêng) — y hệt pattern
    /// `upload_attachment.rs` của upstream. Trả Value thô đã
    /// resolve (object `data` nếu có); caller lấy URL CDN bằng
    /// helper thuần `pick_sticker_original_url_field` rồi gọi
    /// `send_custom_sticker_url`. Lỗi upstream/validation trả
    /// nguyên văn, không nuốt.
    pub async fn upload_sticker_image(
        &self,
        file_path: &str,
        thread_id: &str,
        is_group: bool,
    ) -> Result<Value, String> {
        let bytes = tokio::fs::read(file_path)
            .await
            .map_err(|e| format!("Không tìm thấy file sticker cần upload: {e}"))?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_STICKER_BYTES {
            return Err("File sticker rỗng hoặc vượt giới hạn 512 KB.".to_string());
        }
        let file_name = Path::new(file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let client = self.api.api_client();
        let params = sticker_upload_params(
            &file_name,
            bytes.len() as u64,
            &client.ctx().imei,
            thread_id,
            is_group,
            now_ms(),
        );
        let encrypted = client
            .encode_aes(&params.to_string())
            .ok_or_else(|| "Không mã hóa được thông tin upload sticker.".to_string())?;
        let file_base = client
            .service_url("file", "/api")
            .map_err(|e| e.to_string())?;
        let upload_path = format!(
            "{}/{}/{}",
            file_base.trim_end_matches('/'),
            if is_group { "group" } else { "message" },
            "photo_original/upload"
        );
        let type_param = if is_group { "11" } else { "2" };
        let url = client
            .make_url(
                &upload_path,
                &[("type", type_param.to_string()), ("params", encrypted)],
                true,
            )
            .map_err(|e| e.to_string())?;
        let base = session_base(client);
        let http = zalo_rs::http::get_http(&base)
            .await
            .map_err(|e| e.to_string())?;
        let form = reqwest::multipart::Form::new().part(
            "chunkContent",
            reqwest::multipart::Part::bytes(bytes)
                .file_name(file_name)
                .mime_str("application/octet-stream")
                .unwrap_or_else(|_| reqwest::multipart::Part::bytes(Vec::new())),
        );
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::ORIGIN,
            reqwest::header::HeaderValue::from_static("https://chat.zalo.me"),
        );
        headers.insert(
            reqwest::header::REFERER,
            reqwest::header::HeaderValue::from_static("https://chat.zalo.me/"),
        );
        if let Ok(ua) = reqwest::header::HeaderValue::from_str(&client.ctx().user_agent) {
            headers.insert(reqwest::header::USER_AGENT, ua);
        }
        let resp = http
            .client
            .post(&url)
            .headers(headers)
            .multipart(form)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("Upload failed with status {status}"));
        }
        let body = resp.bytes().await.map_err(|e| e.to_string())?;
        let value = sticker_upload_response_value(&body, &client.ctx().secret_key)?;
        // Chẩn đoán như [upload-diag] của Zalo-RS: chỉ ghi TÊN key +
        // key URL nào có (không ghi giá trị URL). Dùng để chốt xem
        // server có trả `fileUrl` không — `pick_sticker_original_url`
        // fallback sang `normalUrl` (bản flatten, mất animation/alpha)
        // là 1 nghi phạm khiến sticker /stk không xem được trên mobile.
        if let Some(obj) = value.as_object() {
            let keys: Vec<&str> = obj.keys().map(|k| k.as_str()).collect();
            println!(
                "[stk-upload-diag] keys=[{}] fileUrl={} file_url={} url={} oriUrl={} normalUrl={} hdUrl={} thumbUrl={}",
                keys.join(","),
                obj.contains_key("fileUrl"),
                obj.contains_key("file_url"),
                obj.contains_key("url"),
                obj.contains_key("oriUrl"),
                obj.contains_key("normalUrl"),
                obj.contains_key("hdUrl"),
                obj.contains_key("thumbUrl"),
            );
        }
        Ok(value)
    }

    /// Gửi sticker tùy chỉnh bằng URL CDN — nửa còn lại của luồng
    /// /stk `ProcessStk` (đúng JS `api.sendCustomStickerUrl(
    /// {staticImgUrl, animationImgUrl, threadId, threadType,
    /// reply, width, height})` trong core/stickerService.js):
    /// POST form `params=<AES>` lên `/api/group|message/photo_url`
    /// qua `post_encrypted` (y hệt send_card.rs). `width`/`height`
    /// mặc định 512 khi caller truyền 0 (đúng JS `Number(...) ||
    /// STICKER_SIZE`). `reply_msg_id` là msgId tin cần quote
    /// (None = không quote). Trả Value thô; thiếu cliMsgId thì
    /// điền clientId như JS. Lỗi upstream trả nguyên văn.
    pub async fn send_custom_sticker_url(
        &self,
        static_img_url: &str,
        animation_img_url: Option<&str>,
        thread_id: &str,
        is_group: bool,
        reply_msg_id: Option<&str>,
        width: i64,
        height: i64,
        ttl: i64,
    ) -> Result<Value, String> {
        if static_img_url.is_empty() || thread_id.is_empty() {
            return Err("Thiếu URL sticker hoặc threadId.".to_string());
        }
        let width = if width > 0 { width } else { STICKER_SIZE };
        let height = if height > 0 { height } else { STICKER_SIZE };
        let client = self.api.api_client();
        let (params, client_id) = custom_sticker_params(
            static_img_url,
            animation_img_url,
            thread_id,
            is_group,
            reply_msg_id,
            width,
            height,
            ttl,
        );
        let path = if is_group {
            "/api/group/photo_url"
        } else {
            "/api/message/photo_url"
        };
        let base_url = client.service_url("file", path).map_err(|e| e.to_string())?;
        let url = client.make_url(&base_url, &[], true).map_err(|e| e.to_string())?;
        let mut result: Value = client
            .post_encrypted(&url, &params)
            .await
            .map_err(|e| e.to_string())?;
        if result.get("cliMsgId").is_none() {
            if let Some(obj) = result.as_object_mut() {
                obj.insert("cliMsgId".to_string(), Value::String(client_id.to_string()));
            }
        }
        Ok(result)
    }

    /// Gửi 1 file BẰNG ĐÚNG BYTES GỐC qua luồng file/tài liệu của Zalo
    /// (`asyncfile/upload` + `asyncfile/msg`) — đường DUY NHẤT trong
    /// protocol web đưa được file gốc tới người nhận mà không qua biến
    /// thể nén của server (xem phân tích ở `pick_sticker_cdn_url`):
    /// đường ảnh `photo_original` KHÔNG BAO GIỜ trả `oriUrl` (log live
    /// `[upload-diag]` từ 2026-11-28; type `RawResponse` của zca-js
    /// gốc còn không có field này), và không có param chất lượng nào
    /// trong upload/send ảnh — chế độ Original là tính năng zCloud
    /// của client chính thức (help.zalo.me), không chọn được qua API
    /// web. Luồng file thì khác: `file_done` WS event (hoặc chunk
    /// response) trả `fileUrl` TRỰC TIẾP tới file đã upload, và tin
    /// `asyncfile/msg` gửi đúng URL đó — người nhận tải về đúng bytes
    /// bot đã gửi (đây cũng là cách Zalo hướng dẫn để giữ ảnh gốc:
    /// gửi dưới dạng Tài liệu).
    ///
    /// ĐÃ TỪNG NỐI VÀO MỌI CALLER ẢNH TĨNH (2026-12-03, user chốt
    /// xoá hẳn đường HD): mọi ảnh tĩnh trong bot đều qua đây — đường
    /// duy nhất cho ảnh tĩnh. 2026-12-05 user đổi lại: card lệnh
    /// quay về đường ảnh kèm caption (`send_media_file_track`, 1
    /// tin duy nhất, ảnh trên + caption dưới như bot JS cũ) nên
    /// đường này KHÔNG còn là đường card. Tin hiện dạng bong bóng
    /// file (tên + dung lượng + xem trước) thay vì ảnh inline, và
    /// caption/mention KHÔNG đi kèm được trong tin file (protocol
    /// file không có `desc`/`mentionInfo` như ảnh — caller phải gửi
    /// text riêng trước). Còn dùng ở: thẻ notice anti, thẻ chào
    /// mừng, ảnh khôi phục anti-recall, media autodown — các chỗ
    /// gửi dạng tài liệu, không phải reply lệnh.
    /// Trả `(msg_id, cli_msg_id)` như `send_media_file_track` — client_file_id
    /// == cli_msg_id, dùng để hẹn thu hồi như đường card cũ.
    pub async fn send_file_original(
        &self,
        thread_id: &str,
        file_path: &str,
        is_group: bool,
    ) -> Result<(i64, i64), String> {
        let send_started = std::time::Instant::now();
        let bytes = tokio::fs::read(file_path)
            .await
            .map_err(|e| format!("Không tìm thấy file cần gửi gốc: {e}"))?;
        if bytes.is_empty() {
            return Err("File rỗng.".to_string());
        }
        let file_name = Path::new(file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let total_size = bytes.len() as u64;
        let checksum = zalo_rs::crypto::md5_hex(&bytes);
        let client = self.api.api_client();
        let file_base = client
            .service_url("file", "/api")
            .map_err(|e| e.to_string())?;
        let client_id = now_ms();
        let total_chunk = asyncfile_chunk_count(total_size, ASYNCFILE_CHUNK_SIZE);

        // Upload từng chunk nối tiếp (card thường 1 chunk; giữ đơn giản
        // như `upload_sticker_image`, không song song như upstream —
        // file card nhỏ, song song không đáng thêm rủi ro race).
        // Mỗi chunk: params AES + POST multipart `chunkContent`, y hệt
        // pattern upload sticker / `upload_attachment` của upstream.
        let base = session_base(client);
        let http = zalo_rs::http::get_http(&base)
            .await
            .map_err(|e| e.to_string())?;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::ORIGIN,
            reqwest::header::HeaderValue::from_static("https://chat.zalo.me"),
        );
        headers.insert(
            reqwest::header::REFERER,
            reqwest::header::HeaderValue::from_static("https://chat.zalo.me/"),
        );
        if let Ok(ua) = reqwest::header::HeaderValue::from_str(&client.ctx().user_agent) {
            headers.insert(reqwest::header::USER_AGENT, ua);
        }
        let mut last_data: Option<Value> = None;
        let mut last_file_id: Option<String> = None;
        for (idx, chunk) in bytes.chunks(ASYNCFILE_CHUNK_SIZE).enumerate() {
            let chunk_id = (idx + 1) as i64;
            let params = asyncfile_upload_params(
                &file_name,
                total_size,
                total_chunk,
                &client.ctx().imei,
                thread_id,
                is_group,
                client_id,
                chunk_id,
            );
            let encrypted = client
                .encode_aes(&params.to_string())
                .ok_or_else(|| "Không mã hóa được thông tin upload file.".to_string())?;
            let url = asyncfile_upload_url(
                &file_base,
                is_group,
                &encrypted,
                client.ctx().api_version,
                client.ctx().api_type,
            );
            let form = reqwest::multipart::Form::new().part(
                "chunkContent",
                reqwest::multipart::Part::bytes(chunk.to_vec())
                    .file_name(file_name.clone())
                    .mime_str("application/octet-stream")
                    .unwrap_or_else(|_| reqwest::multipart::Part::bytes(Vec::new())),
            );
            let resp = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                http.client
                    .post(&url)
                    .headers(headers.clone())
                    .multipart(form)
                    .send(),
            )
            .await
            .map_err(|_| format!("Upload chunk {chunk_id} quá 30 giây"))?
            .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("Upload failed with status {}", resp.status()));
            }
            let body = resp.bytes().await.map_err(|e| e.to_string())?;
            let data = sticker_upload_response_value(&body, &client.ctx().secret_key)?;
            // fileId "-1" = chunk server đã nhận từ lần POST trước
            // (không mang id thật) — giữ id thật đã thấy ở chunk trước.
            if let Some(fid) = data
                .get("fileId")
                .and_then(|v| {
                    v.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .filter(|s| !s.is_empty() && s != "-1")
            {
                last_file_id = Some(fid);
            }
            last_data = Some(data);
        }
        let file_id = last_file_id
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Upload xong nhưng server không trả fileId.".to_string())?;

        // Chờ event WS `file_done` cho file này: dispatcher của
        // upstream stash event khi chưa có callback đăng ký (xem
        // `ws/mod.rs::dispatch_file_done_callback`), nên poll stash
        // là đủ — không cần đăng ký callback. Event có thể đã về
        // trước khi vòng poll bắt đầu (stash giữ 300s). Hết 120s
        // (như upstream) mà không có thì rơi về `fileUrl` của chunk
        // response; cả hai đều rỗng thì lỗi to thay vì gửi URL rỗng.
        let stash = client.ctx().file_done_stash.clone();
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(FILE_DONE_WAIT_SECS);
        let mut ws_data: Option<Value> = None;
        loop {
            if let Some(d) = stash.take(&file_id) {
                ws_data = Some(d);
                break;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let raw_url = last_data.as_ref().and_then(|d| {
            d.get("fileUrl")
                .or_else(|| d.get("file_url"))
                .and_then(|v| v.as_str())
        });
        let file_url = resolve_asyncfile_url(ws_data.as_ref(), raw_url)?;
        // fileId từ event WS thắng (đúng upstream `resolve_file_url`).
        let resolved_file_id = ws_data
            .as_ref()
            .and_then(|d| d.get("fileId").or_else(|| d.get("file_id")))
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .filter(|s| !s.is_empty())
            .unwrap_or(file_id);
        let client_file_id = last_data
            .as_ref()
            .and_then(|d| d.get("clientFileId"))
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(client_id);

        // Gửi tin file: đúng shape TS `handleAttachment` nhánh
        // video/others (`/api/group|message/asyncfile/msg`, params
        // mã hóa AES, `nretry=0`) — xem `asyncfile_msg_params`.
        let params = asyncfile_msg_params(
            &resolved_file_id,
            &checksum,
            total_size,
            &file_name,
            client_file_id,
            &file_url,
            thread_id,
            is_group,
        );
        let path = if is_group {
            "/api/group/asyncfile/msg"
        } else {
            "/api/message/asyncfile/msg"
        };
        let base_url = client.service_url("file", path).map_err(|e| e.to_string())?;
        let url = client
            .make_url(&base_url, &[("nretry", "0".to_string())], true)
            .map_err(|e| e.to_string())?;
        let response: Value = client
            .post_encrypted(&url, &params)
            .await
            .map_err(|e| e.to_string())?;
        let msg_id = extract_asyncfile_msg_id(&response)
            .ok_or_else(|| "Thiếu msg_id trong response gửi file.".to_string())?;
        let file_kb = total_size / 1024;
        println!(
            "[send-fileorig] ms={} file_kb={file_kb} is_group={is_group} thread={thread_id}",
            send_started.elapsed().as_millis()
        );
        Ok((msg_id, client_file_id))
    }

    /// Gửi 1 file GIF ĐỘNG qua endpoint GIF riêng của Zalo
    /// (`/api/group|message/gif?`).
    ///
    /// WORKAROUND bug upstream (pin Zalo-RS 20cd2bbd): `zalo_rs::
    /// send_gif` dựng URL sai `.../api/api/group/gif` (thừa `/api`)
    /// nên mọi GIF đều 404 live 2026-12-03. Hàm này tự làm đúng y
    /// hệt upstream (upthumb + 1 chunk + checksum MD5 + params AES)
    /// chỉ khác URL GIF đúng — xem khối helper `gif_*` trên
    /// `impl ZaloBot` (đường dẫn, params, header, timeout, msgId).
    /// Khi lib sửa + bump pin thì xóa workaround, trả về gọi
    /// upstream như cũ. Chữ ký giữ nguyên (`Result<Value, String>`)
    /// để caller (`/tt dk`, autosend, /stk gif/nhay) không đổi;
    /// `Value` trả về là `{"msgId", "cliMsgId"}` thật.
    pub async fn send_gif(
        &self,
        thread_id: &str,
        file_path: &str,
        msg: &str,
        is_group: bool,
    ) -> Result<Value, String> {
        if thread_id.is_empty() {
            return Err("Missing thread_id".to_string());
        }
        let bytes = tokio::fs::read(file_path)
            .await
            .map_err(|e| format!("Không đọc được file GIF: {e}"))?;
        if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
            return Err("File is not a GIF (expected GIF87a/GIF89a header)".to_string());
        }
        let file_name = Path::new(file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let client = self.api.api_client();
        let max_size_mb = gif_sharefile_setting_u64(
            &client.ctx().settings,
            "max_size_share_file_v3",
            100,
        );
        let max_size_bytes = max_size_mb.saturating_mul(1024 * 1024);
        if max_size_bytes > 0 && (bytes.len() as u64) > max_size_bytes {
            return Err(format!(
                "File {file_name} size exceed maximum size of {max_size_mb}MB"
            ));
        }
        let (width, height) = gif_dimensions(&bytes);
        let file_base = client
            .service_url("file", "/api")
            .map_err(|e| e.to_string())?;
        let timeout = gif_post_timeout_ms(client.ctx().options.retry.timeout_ms);
        let headers = gif_post_headers(&client.ctx().user_agent);
        let base = session_base(client);
        let http = zalo_rs::http::get_http(&base)
            .await
            .map_err(|e| e.to_string())?;
        // Bước 1 — upthumb (đúng JS `upthumb`): POST bytes GIF làm
        // `fileContent` (filename `blob`, `image/png`) tới
        // `{file}/api/message/upthumb?params=<AES {clientId, imei}>`.
        let thumb = {
            let params = serde_json::json!({
                "clientId": gif_next_client_id(),
                "imei": client.ctx().imei,
            });
            let encrypted = client
                .encode_aes(&params.to_string())
                .ok_or_else(|| "Không mã hóa được thông tin upthumb GIF.".to_string())?;
            let url_path = format!(
                "{}/message/upthumb",
                file_base.trim_end_matches('/')
            );
            let url = client
                .make_url(&url_path, &[("params", encrypted)], true)
                .map_err(|e| e.to_string())?;
            let form = reqwest::multipart::Form::new().part(
                "fileContent",
                reqwest::multipart::Part::bytes(bytes.clone())
                    .file_name("blob".to_string())
                    .mime_str("image/png")
                    .unwrap_or_else(|_| reqwest::multipart::Part::bytes(Vec::new())),
            );
            let resp = http
                .client
                .post(&url)
                .headers(headers.clone())
                .multipart(form)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("upthumb GIF lỗi mạng: {e}"))?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("upthumb GIF lỗi HTTP {status}"));
            }
            let data: Value = client.resolve(resp).await.map_err(|e| e.to_string())?;
            data.get("url")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .ok_or_else(|| "upthumb GIF không trả thumb url".to_string())?
        };
        // Bước 2 — POST 1 chunk `chunkContent` (toàn bộ file) tới
        // `{file}/api/{group|message}/gif?nretry=0&params=<AES>&type=1`.
        // URL ĐÚNG: `file_base` đã tận cùng `/api` nên chỉ thêm
        // `group/gif` / `message/gif` (thêm `/api` nữa là 404).
        let client_id = gif_next_client_id();
        let checksum = gif_checksum_md5(&bytes);
        let params = gif_send_params(
            client_id,
            &file_name,
            bytes.len() as u64,
            width,
            height,
            msg,
            0,
            is_group,
            thread_id,
            &thumb,
            &checksum,
        );
        let encrypted = client
            .encode_aes(&params.to_string())
            .ok_or_else(|| "Không mã hóa được thông tin gửi GIF.".to_string())?;
        let url_path = gif_file_url(&file_base, is_group);
        let url = client
            .make_url(
                &url_path,
                &[
                    ("nretry", "0".to_string()),
                    ("params", encrypted),
                    ("type", "1".to_string()),
                ],
                true,
            )
            .map_err(|e| e.to_string())?;
        let form = reqwest::multipart::Form::new().part(
            "chunkContent",
            reqwest::multipart::Part::bytes(bytes)
                .file_name(file_name)
                .mime_str("application/octet-stream")
                .unwrap_or_else(|_| reqwest::multipart::Part::bytes(Vec::new())),
        );
        let resp = http
            .client
            .post(&url)
            .headers(headers)
            .multipart(form)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("Multipart POST failed with status {status}"));
        }
        let data: Value = client.resolve(resp).await.map_err(|e| e.to_string())?;
        let msg_id = gif_extract_msg_id(&data)
            .ok_or_else(|| "Missing msg_id in response".to_string())?;
        Ok(serde_json::json!({
            "msgId": msg_id,
            "cliMsgId": client_id,
        }))
    }

    /// Tải media từ CDN Zalo bằng phiên đăng nhập — đúng JS
    /// `api.fetchZaloMedia({url})` (core/stickerService.js):
    /// chỉ nhận URL host CDN Zalo, ≤20MB, ≥64 byte, trả
    /// (bytes, content-type). Dùng cho /stk `ProcessStk` khi
    /// nguồn là link media Zalo (fetchSource). Lỗi trả đúng
    /// câu JS, không nuốt.
    pub async fn fetch_zalo_media(&self, url: &str) -> Result<(Vec<u8>, String), String> {
        if !is_zalo_media_url(url) {
            return Err("Chỉ được tải media từ CDN Zalo hợp lệ.".to_string());
        }
        let client = self.api.api_client();
        let resp = client.request_get(url).await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Tải media lỗi HTTP {}", resp.status()));
        }
        let content_length = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if content_length > MAX_SOURCE_BYTES {
            return Err("Media vượt giới hạn 20 MB.".to_string());
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() < 64 {
            return Err("Media Zalo rỗng hoặc quá nhỏ.".to_string());
        }
        if bytes.len() as u64 > MAX_SOURCE_BYTES {
            return Err("Media vượt giới hạn 20 MB.".to_string());
        }
        Ok((bytes.to_vec(), content_type))
    }

    pub async fn keep_alive(&self) -> Result<(), String> {
        self.api.keep_alive().await.map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// SDK trả nguyên frame 521; mỗi phần tử `groupMsgs` có nhóm riêng ở `idTo`.
pub fn expand_group_messages(event: ListenerEvent, bot_id: &str) -> Vec<ListenerEvent> {
    let ListenerEvent::GroupMessage(mut raw) = event else { return vec![event] };
    // Batch 521: groupMsgs là mảng — ở top-level hoặc lồng dưới data.
    // groupMsgs có nhưng KHÔNG phải mảng (vd null) thì không phải batch:
    // xử lý như 1 tin đơn bên dưới, KHÔNG vứt cả event (trước đây trả
    // vec![] làm tin nhóm "biến mất" lặng lẽ, panel đếm 0).
    let has_batch = matches!(
        raw.get("groupMsgs")
            .or_else(|| raw.pointer("/data/groupMsgs")),
        Some(Value::Array(_))
    );
    let rows: Vec<Value> = if has_batch {
        let batch = if raw.get("groupMsgs").is_some() {
            raw.get_mut("groupMsgs")
        } else {
            raw.pointer_mut("/data/groupMsgs")
        };
        match batch {
            Some(Value::Array(rows)) => std::mem::take(rows),
            _ => vec![],
        }
    } else if raw.get("idTo").is_none() || raw.get("threadId").is_some() {
        return vec![ListenerEvent::GroupMessage(raw)];
    } else {
        vec![raw]
    };
    fn id(value: &Value) -> Option<String> {
        match value {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) if n.is_u64() => Some(n.to_string()),
            _ => None,
        }
    }
    rows.into_iter().filter_map(|mut data| {
        if data.get("content").and_then(|v| v.get("deleteMsg")).is_some() {
            // Thu hồi (anti-recall): KHÔNG vứt như trước — giữ lại thành
            // event recall (đánh dấu "recall": true) để listen.rs đưa vào
            // pipeline anti-undo. parse_message_event() bỏ qua dạng này
            // (không phải tin nhắn mới); xem parse_recall_event().
            // Cần idTo + uidFrom để định tuyến (như tin thường); thiếu
            // thì không định tuyến được nên vẫn bỏ.
            let thread_id = id(data.get("idTo")?)?;
            let sender = id(data.get("uidFrom")?)?;
            let is_self = sender == "0";
            data["uidFrom"] = Value::String(if is_self { bot_id.to_owned() } else { sender });
            // Dẹt cliMsgId/msgId từ content.deleteMsg lên content để
            // undo_cli_msg_id() của pipeline anti-recall đọc được, rồi
            // chuẩn hóa id dạng số về chuỗi (như tin thường bên dưới).
            if let Some(del) = data
                .get("content")
                .and_then(|v| v.get("deleteMsg"))
                .cloned()
            {
                if let Some(content) = data.get_mut("content").and_then(|v| v.as_object_mut()) {
                    for key in ["cliMsgId", "msgId"] {
                        if content.get(key).is_none() {
                            if let Some(v) = del.get(key).cloned() {
                                content.insert(key.to_string(), v);
                            }
                        }
                        if let Some(n) = content.get(key).and_then(Value::as_u64) {
                            content.insert(key.to_string(), Value::String(n.to_string()));
                        }
                    }
                }
            }
            for key in ["cliMsgId", "msgId"] {
                if let Some(n) = data.get(key).and_then(Value::as_u64) {
                    data[key] = Value::String(n.to_string());
                }
            }
            return Some(ListenerEvent::GroupMessage(serde_json::json!({
                "threadId": thread_id, "isSelf": is_self, "recall": true, "data": data
            })));
        }
        let thread_id = id(data.get("idTo")?)?;
        let sender = id(data.get("uidFrom")?)?;
        let is_self = sender == "0";
        data["uidFrom"] = Value::String(if is_self { bot_id.to_owned() } else { sender });
        for key in ["cliMsgId", "msgId"] {
            if let Some(n) = data.get(key).and_then(Value::as_u64) {
                data[key] = Value::String(n.to_string());
            }
        }
        Some(ListenerEvent::GroupMessage(serde_json::json!({
            "threadId": thread_id, "isSelf": is_self, "data": data
        })))
    }).collect()
}

/// Thông tin một lần thu hồi tin nhắn (event recall do
/// [`expand_group_messages`] giữ lại từ row `deleteMsg`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallInfo {
    /// ID nhóm nơi tin bị thu hồi.
    pub thread_id: String,
    /// Người thu hồi (uidFrom của row; "" nếu không rõ).
    pub uid_from: String,
    /// ID client của tin gốc (để tra nội dung trong cache tin nhắn).
    pub cli_msg_id: Option<String>,
    /// ID máy chủ của tin gốc.
    pub msg_id: Option<String>,
}

/// Trích thông tin thu hồi từ event recall (đánh dấu `"recall": true`).
/// Trả `None` cho mọi event không phải recall.
pub fn parse_recall_event(event: &ListenerEvent) -> Option<RecallInfo> {
    let v = match event {
        ListenerEvent::Message(v) | ListenerEvent::GroupMessage(v) => v,
        _ => return None,
    };
    if v.get("recall").and_then(|x| x.as_bool()) != Some(true) {
        return None;
    }
    fn id_str(x: &Value) -> Option<String> {
        match x {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) if n.is_u64() => Some(n.to_string()),
            _ => None,
        }
    }
    let thread_id = v
        .get("threadId")
        .and_then(id_str)
        .or_else(|| v.get("data").and_then(|d| d.get("threadId")).and_then(id_str))
        .or_else(|| v.get("idTo").and_then(id_str))
        .or_else(|| v.get("data").and_then(|d| d.get("idTo")).and_then(id_str))?;
    let data = v.get("data").unwrap_or(v);
    let uid_from = data
        .get("uidFrom")
        .and_then(id_str)
        .or_else(|| v.get("uidFrom").and_then(id_str))
        .unwrap_or_default();
    let content = data.get("content");
    let cli_msg_id = content
        .and_then(|c| c.get("cliMsgId"))
        .and_then(id_str)
        .or_else(|| data.get("cliMsgId").and_then(id_str));
    let msg_id = content
        .and_then(|c| c.get("msgId"))
        .and_then(id_str)
        .or_else(|| data.get("msgId").and_then(id_str));
    Some(RecallInfo {
        thread_id,
        uid_from,
        cli_msg_id,
        msg_id,
    })
}

/// Trích thread_id và text từ event Message/GroupMessage (payload thô Value).
/// Trả (thread_id, uid_from, text, is_group, cli_msg_id) nếu parse được.
/// Event recall (`"recall": true`) KHÔNG phải tin nhắn mới → trả `None`
/// (dùng [`parse_recall_event`] cho dạng đó).
pub fn parse_message_event(event: &ListenerEvent) -> Option<(String, String, String, bool, Option<String>)> {
    let value = match event {
        ListenerEvent::Message(v) => (v, false),
        ListenerEvent::GroupMessage(v) => (v, true),
        _ => return None,
    };
    let (v, is_group) = value;
    if v.get("recall").and_then(|x| x.as_bool()) == Some(true) {
        return None;
    }
    // ID Zalo có thể là chuỗi hoặc số (u64) tùy frame — nhận cả hai.
    fn id_str(x: &Value) -> Option<String> {
        match x {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) if n.is_u64() => Some(n.to_string()),
            _ => None,
        }
    }
    // Payload có thể là { threadId, data: { content, uidFrom, cliMsgId, ... } }
    // hoặc phẳng hơn; thử cả hai dạng.
    // Nhóm: id nhóm nằm ở `idTo` (zca-js GroupMessage: threadId = data.idTo).
    // Tin nhóm không qua expand (frame đơn/mixed, chỉ có idTo mà không có
    // threadId) trước đây rớt ở đây vì parse chỉ tìm threadId.
    let thread_id = v
        .get("threadId")
        .and_then(id_str)
        .or_else(|| v.get("thread_id").and_then(id_str))
        .or_else(|| {
            v.get("data")
                .and_then(|d| d.get("threadId"))
                .and_then(id_str)
        })
        .or_else(|| v.get("idTo").and_then(id_str))
        .or_else(|| v.get("data").and_then(|d| d.get("idTo")).and_then(id_str))
        .unwrap_or_default();
    let data = v.get("data").unwrap_or(v);
    let uid_from = data
        .get("uidFrom")
        .and_then(id_str)
        .or_else(|| data.get("uid_from").and_then(id_str))
        .or_else(|| v.get("uidFrom").and_then(id_str))
        .unwrap_or_default();
    let content = data.get("content");
    let text = match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => o
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    };
    let cli_msg_id = data.get("cliMsgId").and_then(id_str);
    if thread_id.is_empty() {
        return None;
    }
    Some((thread_id, uid_from, text, is_group, cli_msg_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    // delete_message: mapping field -> DeleteMessageDestination upstream.
    // Không gọi Zalo thật: chỉ kiểm tra struct/helper dựng đúng payload.

    #[test]
    fn delete_destination_group_fields() {
        let dest = delete_destination("555", "cli-1", "msg-2", "uid-9", true);
        assert_eq!(dest.thread_id, "555");
        assert_eq!(dest.data.cli_msg_id, "cli-1");
        assert_eq!(dest.data.msg_id, "msg-2");
        assert_eq!(dest.data.uid_from, "uid-9");
        assert_eq!(dest.thread_type, Some(ThreadType::Group));
        // JSON đúng tên field upstream dùng (rename serde).
        let v = serde_json::to_value(&dest).unwrap();
        assert_eq!(v["data"]["cliMsgId"], "cli-1");
        assert_eq!(v["data"]["msgId"], "msg-2");
        assert_eq!(v["data"]["uidFrom"], "uid-9");
        assert_eq!(v["threadId"], "555");
        assert_eq!(v["type"], "Group");
    }

    #[test]
    fn delete_destination_private_is_user() {
        let dest = delete_destination("777", "c", "m", "u", false);
        assert_eq!(dest.thread_type, Some(ThreadType::User));
        let v = serde_json::to_value(&dest).unwrap();
        assert_eq!(v["type"], "User");
    }

    #[test]
    fn media_send_kind_anh_tinh_di_original() {
        assert_eq!(
            media_send_kind(Path::new("card.jpg")),
            MediaSendKind::StaticImage
        );
        assert_eq!(
            media_send_kind(Path::new("a/b/menu-1.png")),
            MediaSendKind::StaticImage
        );
        assert_eq!(
            media_send_kind(Path::new("x.webp")),
            MediaSendKind::StaticImage
        );
    }

    #[test]
    fn media_send_kind_gif_di_endpoint_gif() {
        assert_eq!(media_send_kind(Path::new("nhay.gif")), MediaSendKind::Gif);
        assert_eq!(media_send_kind(Path::new("a.GIF")), MediaSendKind::Gif);
    }

    #[test]
    fn media_send_kind_khong_duoi_ve_original_an_toan() {
        assert_eq!(
            media_send_kind(Path::new("file-khong-duoi")),
            MediaSendKind::StaticImage
        );
        assert_eq!(
            media_send_kind(Path::new("la.xyz")),
            MediaSendKind::StaticImage
        );
    }

    #[test]
    fn is_video_file_chi_mp4_mov_webm() {
        // Đúng tập upstream coi là Video (upload_attachment.rs):
        // mp4/mov/webm đi đường video inline; mkv/avi/mp3/jpg giữ
        // đường cũ (file đính kèm / audio / ORIGINAL).
        assert!(is_video_file(Path::new("a.mp4")));
        assert!(is_video_file(Path::new("a.MOV")));
        assert!(is_video_file(Path::new("a.webm")));
        assert!(!is_video_file(Path::new("a.mkv")));
        assert!(!is_video_file(Path::new("a.avi")));
        assert!(!is_video_file(Path::new("a.mp3")));
        assert!(!is_video_file(Path::new("a.jpg")));
        assert!(!is_video_file(Path::new("noext")));
    }

    #[test]
    fn parse_ffprobe_json_lay_dung_kich_thuoc_va_thoi_luong() {
        let json = r#"{
            "streams": [
                {"index": 0, "codec_type": "video", "width": 720, "height": 1280},
                {"index": 1, "codec_type": "audio"}
            ],
            "format": {"duration": "26.400000"}
        }"#;
        assert_eq!(parse_ffprobe_json(json), (26, 720, 1280));
        // Thiếu stream video / JSON hỏng → 0, không panic.
        assert_eq!(
            parse_ffprobe_json(r#"{"streams": [], "format": {}}"#),
            (0, 0, 0)
        );
        assert_eq!(parse_ffprobe_json("khong phai json"), (0, 0, 0));
    }

    #[test]
    fn send_video_options_giu_nguyen_video_thumb_kich_thuoc() {
        let opts = send_video_options(
            Some("caption"),
            "https://cdn/v.mp4",
            "https://cdn/t.jpg",
            26,
            720,
            1280,
        );
        assert_eq!(opts.video_url, "https://cdn/v.mp4");
        assert_eq!(opts.thumbnail_url, "https://cdn/t.jpg");
        assert_eq!(opts.duration, Some(26));
        assert_eq!(opts.width, Some(720));
        assert_eq!(opts.height, Some(1280));
        assert_eq!(opts.msg.as_deref(), Some("caption"));
    }

    #[test]
    fn media_send_kind_video_audio_giu_duong_media() {
        assert_eq!(media_send_kind(Path::new("clip.mp4")), MediaSendKind::Media);
        assert_eq!(media_send_kind(Path::new("nhac.mp3")), MediaSendKind::Media);
        assert_eq!(media_send_kind(Path::new("voice.m4a")), MediaSendKind::Media);
        assert_eq!(media_send_kind(Path::new("film.MOV")), MediaSendKind::Media);
    }

    #[test]
    fn delete_response_status_roundtrip() {
        let ok: DeleteMessageResponse = serde_json::from_str(r#"{"status": 0}"#).unwrap();
        assert_eq!(ok.status, 0);
        let other: DeleteMessageResponse =
            serde_json::from_str(r#"{"status": 1}"#).unwrap();
        assert_eq!(other.status, 1);
        // Thiếu status -> mặc định 0 (derive Default + serde default).
        let missing: DeleteMessageResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(missing.status, 0);
    }

    // undo_message: mapping field -> UndoPayload upstream.
    // Không gọi Zalo thật: chỉ kiểm tra struct/helper dựng đúng payload.

    #[test]
    fn undo_payload_fields() {
        let p = undo_payload("msg-2", "cli-1");
        // JSON đúng tên field upstream dùng (rename serde).
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["msgId"], "msg-2");
        assert_eq!(v["cliMsgId"], "cli-1");
    }

    #[test]
    fn undo_response_status_roundtrip() {
        let ok: UndoResponse = serde_json::from_str(r#"{"status": 0}"#).unwrap();
        assert_eq!(ok.status, 0);
        let other: UndoResponse = serde_json::from_str(r#"{"status": 1}"#).unwrap();
        assert_eq!(other.status, 1);
        // Thiếu status -> mặc định 0 (derive Default + serde default).
        let missing: UndoResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(missing.status, 0);
    }

    // Re-export dùng được từ zalo::client::* và từ crate root
    // (lib.rs) — router import 3 type response này, không cần mò
    // đường dẫn upstream.
    #[test]
    fn reexports_usable_from_client_and_root() {
        let _: crate::client::UndoResponse =
            serde_json::from_str(r#"{"status": 0}"#).unwrap();
        let _: crate::client::DeleteMessageResponse =
            serde_json::from_str(r#"{"status": 0}"#).unwrap();
        let _: crate::client::RemoveUserFromGroupResponse =
            serde_json::from_str(r#"{}"#).unwrap();
        let _: crate::UndoResponse = serde_json::from_str(r#"{"status": 0}"#).unwrap();
        let _: crate::DeleteMessageResponse =
            serde_json::from_str(r#"{"status": 0}"#).unwrap();
        let _: crate::RemoveUserFromGroupResponse =
            serde_json::from_str(r#"{}"#).unwrap();
    }

    // remove_user_from_group: mapping error_members -> thành công/thất bại.
    // Upstream: errorMembers rỗng = kick thành công hết.

    #[test]
    fn remove_response_error_members_present() {
        let resp: RemoveUserFromGroupResponse =
            serde_json::from_str(r#"{"errorMembers": ["111", "222"]}"#).unwrap();
        assert_eq!(resp.error_members, vec!["111".to_string(), "222".to_string()]);
    }

    #[test]
    fn remove_response_missing_error_members_means_success() {
        // Upstream có thể trả {} khi kick hết thành công.
        let resp: RemoveUserFromGroupResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert!(resp.error_members.is_empty());
    }

    #[test]
    fn remove_response_empty_list_means_success() {
        let resp: RemoveUserFromGroupResponse =
            serde_json::from_str(r#"{"errorMembers": []}"#).unwrap();
        assert!(resp.error_members.is_empty());
    }

    // send_sticker: mapping field -> SendStickerPayload upstream.
    // Không gọi Zalo thật: chỉ kiểm tra struct/helper dựng đúng payload.

    #[test]
    fn sticker_payload_fields() {
        let p = sticker_payload(123, 456, 1);
        // JSON đúng tên field upstream dùng (rename serde).
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["id"], 123);
        assert_eq!(v["cateId"], 456);
        assert_eq!(v["type"], 1);
    }

    #[test]
    fn sticker_response_msg_id_roundtrip() {
        // msg_id upstream là Value (chuỗi hoặc số đều được).
        let s: SendStickerResponse = serde_json::from_str(r#"{"msgId": "987"}"#).unwrap();
        assert_eq!(s.msg_id, Value::String("987".to_string()));
        let n: SendStickerResponse = serde_json::from_str(r#"{"msgId": 987}"#).unwrap();
        assert_eq!(n.msg_id, Value::from(987));
        let missing: SendStickerResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(missing.msg_id, Value::Null);
    }

    // send_message_with_mentions: mentionInfo là CHUỖI JSON, không
    // phải mảng trần (đúng client TS; xem comment ở mention_info_value).

    #[test]
    fn mention_info_value_is_json_string() {
        let mentions = vec![
            SendMention { uid: "111".to_string(), pos: 0, len: 5 },
            SendMention { uid: "222".to_string(), pos: 6, len: 5 },
        ];
        let v = mention_info_value(&mentions);
        // Phải là chuỗi (Value::String), không phải Value::Array.
        let s = v.as_str().expect("mentionInfo phải là chuỗi JSON");
        let parsed: Value = serde_json::from_str(s).unwrap();
        assert_eq!(parsed[0]["uid"], "111");
        assert_eq!(parsed[0]["pos"], 0);
        assert_eq!(parsed[0]["len"], 5);
        assert_eq!(parsed[1]["uid"], "222");
        assert_eq!(parsed[1]["pos"], 6);
        assert_eq!(parsed[1]["len"], 5);
    }

    #[test]
    fn mention_info_value_empty_is_empty_array_string() {
        let v = mention_info_value(&[]);
        assert_eq!(v, Value::String("[]".to_string()));
    }

    // send_voice / upload_voice_url: mapping field + quy tắc ".aac"
    // của JS processAudio. Không gọi Zalo thật.

    #[test]
    fn send_voice_options_fields() {
        let o = send_voice_options("https://example.com/a.aac", Some(60));
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["voiceUrl"], "https://example.com/a.aac");
        assert_eq!(v["ttl"], 60);
        let no_ttl = send_voice_options("https://example.com/a.aac", None);
        assert_eq!(no_ttl.voice_url, "https://example.com/a.aac");
        assert!(no_ttl.ttl.is_none());
    }

    #[test]
    fn send_voice_response_msg_id_roundtrip() {
        let s: SendVoiceResponse = serde_json::from_str(r#"{"msgId": "555"}"#).unwrap();
        assert_eq!(s.msg_id, Value::String("555".to_string()));
        let missing: SendVoiceResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(missing.msg_id, Value::Null);
    }

    #[test]
    fn voice_url_from_file_url_keeps_aac() {
        assert_eq!(
            voice_url_from_file_url("https://cdn.zalo.me/f/abc.aac"),
            "https://cdn.zalo.me/f/abc.aac"
        );
        // Đuôi .AAC viết hoa cũng giữ (regex JS có cờ i).
        assert_eq!(
            voice_url_from_file_url("https://cdn.zalo.me/f/abc.AAC"),
            "https://cdn.zalo.me/f/abc.AAC"
        );
        // .aac kèm query/fragment vẫn giữ nguyên.
        assert_eq!(
            voice_url_from_file_url("https://cdn.zalo.me/f/abc.aac?sig=1"),
            "https://cdn.zalo.me/f/abc.aac?sig=1"
        );
    }

    #[test]
    fn voice_url_from_file_url_appends_aac() {
        assert_eq!(
            voice_url_from_file_url("https://cdn.zalo.me/f/abc"),
            "https://cdn.zalo.me/f/abc.aac"
        );
        assert_eq!(
            voice_url_from_file_url("https://cdn.zalo.me/f/abc.mp3"),
            "https://cdn.zalo.me/f/abc.mp3.aac"
        );
    }

    #[test]
    fn uploaded_file_url_picks_first_nonempty() {
        use zalo_rs::api::upload_attachment::{
            UploadAttachmentFileResponse, UploadAttachmentImageResponse,
            UploadAttachmentVideoResponse,
        };
        // File variant -> file_url.
        let file: UploadAttachmentResponse = vec![UploadAttachmentType::File(
            UploadAttachmentFileResponse {
                file_url: "https://cdn.zalo.me/f/1".to_string(),
                ..Default::default()
            },
        )];
        assert_eq!(
            uploaded_file_url(&file).as_deref(),
            Some("https://cdn.zalo.me/f/1")
        );
        // Video variant -> file_url.
        let video: UploadAttachmentResponse = vec![UploadAttachmentType::Video(
            UploadAttachmentVideoResponse {
                file_url: "https://cdn.zalo.me/v/2".to_string(),
                ..Default::default()
            },
        )];
        assert_eq!(
            uploaded_file_url(&video).as_deref(),
            Some("https://cdn.zalo.me/v/2")
        );
        // Image variant -> normal_url (dự phòng).
        let image: UploadAttachmentResponse = vec![UploadAttachmentType::Image(
            UploadAttachmentImageResponse {
                normal_url: "https://cdn.zalo.me/p/3".to_string(),
                ..Default::default()
            },
        )];
        assert_eq!(
            uploaded_file_url(&image).as_deref(),
            Some("https://cdn.zalo.me/p/3")
        );
        // file_url rỗng thì bỏ qua, lấy entry sau.
        let mixed: UploadAttachmentResponse = vec![
            UploadAttachmentType::File(UploadAttachmentFileResponse {
                file_url: "".to_string(),
                ..Default::default()
            }),
            UploadAttachmentType::File(UploadAttachmentFileResponse {
                file_url: "https://cdn.zalo.me/f/9".to_string(),
                ..Default::default()
            }),
        ];
        assert_eq!(
            uploaded_file_url(&mixed).as_deref(),
            Some("https://cdn.zalo.me/f/9")
        );
        // Rỗng -> None.
        let empty: UploadAttachmentResponse = Vec::new();
        assert!(uploaded_file_url(&empty).is_none());
    }

    // get_sticker_category_detail: extract + parse đúng JS stickerStore.js.
    // Không gọi Zalo thật.

    #[test]
    fn extract_sticker_entries_shapes() {
        // Response là mảng -> chính nó.
        let arr: Value = serde_json::from_str(r#"[{"id": 1}, {"id": 2}]"#).unwrap();
        assert_eq!(extract_sticker_entries(&arr).len(), 2);
        // Key "stickers".
        let obj: Value =
            serde_json::from_str(r#"{"stickers": [{"id": 1}, {"id": 2}, {"id": 3}]}"#)
                .unwrap();
        assert_eq!(extract_sticker_entries(&obj).len(), 3);
        // Key "data" chứa object có "items" (đúng thứ tự JS: thử
        // mảng trước, rồi .items — "data" là object nên rơi vào
        // nhánh .items).
        let nested: Value =
            serde_json::from_str(r#"{"data": {"items": [{"id": 7}]}}"#).unwrap();
        assert_eq!(extract_sticker_entries(&nested).len(), 1);
        // Key "data" là mảng thẳng.
        let data_arr: Value = serde_json::from_str(r#"{"data": [{"id": 5}]}"#).unwrap();
        assert_eq!(extract_sticker_entries(&data_arr).len(), 1);
        // Không có key nào -> rỗng.
        let none: Value = serde_json::from_str(r#"{"foo": 1}"#).unwrap();
        assert!(extract_sticker_entries(&none).is_empty());
        // Không phải object/mảng -> rỗng.
        assert!(extract_sticker_entries(&Value::String("x".into())).is_empty());
    }

    #[test]
    fn parse_sticker_entry_full() {
        let e: Value = serde_json::from_str(
            r#"{"id": 123, "cateId": "456", "type": 2, "effectId": 5}"#,
        )
        .unwrap();
        let st = parse_sticker_entry(&e, "999").unwrap();
        assert_eq!(st.id, "123");
        assert_eq!(st.cate_id, "456");
        assert_eq!(st.sticker_type, 2);
        assert_eq!(st.effect_id, 5);
    }

    #[test]
    fn parse_sticker_entry_defaults_like_js() {
        // Thiếu type -> 1 (JS Number(undefined) || 1); thiếu
        // effectId -> 0; thiếu cateId -> fallback.
        let e: Value = serde_json::from_str(r#"{"id": "77"}"#).unwrap();
        let st = parse_sticker_entry(&e, "999").unwrap();
        assert_eq!(st.id, "77");
        assert_eq!(st.cate_id, "999");
        assert_eq!(st.sticker_type, 1);
        assert_eq!(st.effect_id, 0);
        // type = 0 cũng về 1 (JS: 0 || 1).
        let zero: Value = serde_json::from_str(r#"{"id": 1, "type": 0}"#).unwrap();
        assert_eq!(parse_sticker_entry(&zero, "1").unwrap().sticker_type, 1);
    }

    #[test]
    fn parse_sticker_entry_missing_id_is_none() {
        let e: Value = serde_json::from_str(r#"{"cateId": "1", "type": 1}"#).unwrap();
        assert!(parse_sticker_entry(&e, "1").is_none());
        let empty: Value = serde_json::from_str(r#"{"id": ""}"#).unwrap();
        assert!(parse_sticker_entry(&empty, "1").is_none());
    }

    // Re-export mới dùng được từ zalo::client::* và từ crate root.
    #[test]
    fn new_reexports_usable_from_client_and_root() {
        let _: crate::client::SendStickerResponse =
            serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::client::SendVoiceResponse =
            serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::client::GetStickerCategoryDetailResponse =
            serde_json::from_str(r#"{"stickers": []}"#).unwrap();
        let _: crate::SendStickerResponse = serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::SendVoiceResponse = serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::GetStickerCategoryDetailResponse =
            serde_json::from_str(r#"{"stickers": []}"#).unwrap();
        let _: crate::SendMention = SendMention {
            uid: "1".to_string(),
            pos: 0,
            len: 3,
        };
        let _: crate::StickerEntry = StickerEntry {
            id: "1".to_string(),
            cate_id: "2".to_string(),
            sticker_type: 1,
            effect_id: 0,
        };
    }

    // send_card: mapping field -> SendCardOptions upstream.
    #[test]
    fn send_card_options_fields() {
        let o = send_card_options("123", Some("0901234567"));
        assert_eq!(o.user_id, "123");
        assert_eq!(o.phone_number.as_deref(), Some("0901234567"));
        assert_eq!(o.ttl, None);
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["userId"], "123");
        assert_eq!(v["phoneNumber"], "0901234567");
        // Anti restore chỉ có userId, không có phone.
        let o2 = send_card_options("456", None);
        assert_eq!(o2.phone_number, None);
        let v2 = serde_json::to_value(&o2).unwrap();
        assert!(v2.get("phoneNumber").is_none() || v2["phoneNumber"].is_null());
    }

    #[test]
    fn send_card_response_roundtrip() {
        // Upstream zalo-rs (pin d3b2cda) đổi msg_id sang serde_json::Value
        // vì Zalo có khi trả msgId dạng chuỗi, không còn là i64.
        let ok: SendCardResponse = serde_json::from_str(r#"{"msgId": 42}"#).unwrap();
        assert_eq!(ok.msg_id, Value::from(42));
        let missing: SendCardResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert!(missing.msg_id.is_null());
        // Re-export mới dùng được từ client::* và crate root.
        let _: crate::client::SendCardResponse =
            serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::SendCardResponse = serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
    }

    // send_video: mapping field -> SendVideoOptions upstream.
    #[test]
    fn send_video_options_fields() {
        let o = send_video_options(
            Some("tin đã thu hồi"),
            "https://x/v.mp4",
            "https://x/t.jpg",
            12,
            1280,
            720,
        );
        assert_eq!(o.video_url, "https://x/v.mp4");
        assert_eq!(o.thumbnail_url, "https://x/t.jpg");
        assert_eq!(o.msg.as_deref(), Some("tin đã thu hồi"));
        assert_eq!(o.duration, Some(12));
        assert_eq!(o.width, Some(1280));
        assert_eq!(o.height, Some(720));
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["videoUrl"], "https://x/v.mp4");
        assert_eq!(v["thumbnailUrl"], "https://x/t.jpg");
        // Không có msg -> None.
        let o2 = send_video_options(None, "https://x/v.mp4", "https://x/t.jpg", 0, 0, 0);
        assert_eq!(o2.msg, None);
    }

    #[test]
    fn send_video_response_roundtrip() {
        let ok: SendVideoResponse =
            serde_json::from_str(r#"{"msgId": "123"}"#).unwrap();
        assert_eq!(ok.msg_id, Value::String("123".to_string()));
        let missing: SendVideoResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert!(missing.msg_id.is_null());
        let _: crate::client::SendVideoResponse =
            serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::SendVideoResponse = serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
    }

    // send_link: mapping field -> SendLinkOptions upstream.
    #[test]
    fn send_link_options_fields() {
        let o = send_link_options(Some("xem link này"), "https://example.com/a");
        assert_eq!(o.link, "https://example.com/a");
        assert_eq!(o.msg.as_deref(), Some("xem link này"));
        assert_eq!(o.ttl, None);
        let o2 = send_link_options(None, "https://example.com/a");
        assert_eq!(o2.msg, None);
    }

    #[test]
    fn send_link_response_roundtrip() {
        let ok: SendLinkResponse = serde_json::from_str(r#"{"msgId": 7}"#).unwrap();
        assert_eq!(ok.msg_id, Value::from(7));
        let missing: SendLinkResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert!(missing.msg_id.is_null());
        let _: crate::client::SendLinkResponse =
            serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
        let _: crate::SendLinkResponse = serde_json::from_str(r#"{"msgId": 1}"#).unwrap();
    }

    // add_reaction: icon + destination đúng shape JS gửi.
    #[test]
    fn reaction_icon_fields() {
        let v = reaction_icon("👀");
        assert_eq!(v["rType"], 0);
        assert_eq!(v["source"], 6);
        assert_eq!(v["icon"], "👀");
    }

    #[test]
    fn reaction_destination_fields() {
        let d = reaction_destination("m1", "c1", "t1", true);
        assert_eq!(d.data.msg_id, "m1");
        assert_eq!(d.data.cli_msg_id, "c1");
        assert_eq!(d.thread_id, "t1");
        assert_eq!(d.thread_type, ThreadType::Group);
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["data"]["msgId"], "m1");
        assert_eq!(v["data"]["cliMsgId"], "c1");
        assert_eq!(v["threadId"], "t1");
        assert_eq!(v["type"], "Group");
        let d2 = reaction_destination("m1", "c1", "t1", false);
        assert_eq!(d2.thread_type, ThreadType::User);
    }

    // upload_sticker_image: params JSON đúng JS.
    #[test]
    fn sticker_upload_params_group_vs_private() {
        let p = sticker_upload_params("stk.webp", 1024, "imei-1", "g1", true, 111);
        assert_eq!(p["totalChunk"], 1);
        assert_eq!(p["fileName"], "stk.webp");
        assert_eq!(p["clientId"], 111);
        assert_eq!(p["totalSize"], 1024);
        assert_eq!(p["imei"], "imei-1");
        assert_eq!(p["isE2EE"], 0);
        assert_eq!(p["jxl"], 0);
        assert_eq!(p["chunkId"], 1);
        assert_eq!(p["grid"], "g1");
        assert!(p.get("toid").is_none());
        let p2 = sticker_upload_params("stk.webp", 10, "imei-1", "u1", false, 222);
        assert_eq!(p2["toid"], "u1");
        assert!(p2.get("grid").is_none());
    }

    #[test]
    fn sticker_upload_url_group_vs_private() {
        let u = sticker_upload_url("https://tt-files-wpa.chat.zalo.me/api", true, "ENC+1/2");
        assert!(u.starts_with(
            "https://tt-files-wpa.chat.zalo.me/api/group/photo_original/upload?type=11&params="
        ));
        // params đã encode URL (dấu + / thành %2B %2F).
        assert!(u.contains("ENC%2B1%2F2"));
        let u2 = sticker_upload_url("https://h/api/", false, "E");
        assert_eq!(u2, "https://h/api/message/photo_original/upload?type=2&params=E");
    }

    // send_gif (workaround bug upstream 404): URL GIF đúng chỉ có
    // 1 `/api` — hồi quy lỗi live 2026-12-03 (`.../api/api/group/gif`).
    #[test]
    fn gif_file_url_chi_mot_api() {
        let base = "https://tt-files-wpa.chat.zalo.me/api";
        assert_eq!(
            gif_file_url(base, true),
            "https://tt-files-wpa.chat.zalo.me/api/group/gif"
        );
        assert_eq!(
            gif_file_url(base, false),
            "https://tt-files-wpa.chat.zalo.me/api/message/gif"
        );
        // Base thừa `/` cuối vẫn ra URL đúng, không `//`.
        assert_eq!(
            gif_file_url("https://h/api/", true),
            "https://h/api/group/gif"
        );
        // Khẳng định KHÔNG chứa `/api/api/` (đúng bug upstream).
        assert!(!gif_file_url(base, true).contains("/api/api/"));
        assert!(!gif_file_url(base, false).contains("/api/api/"));
    }

    #[test]
    fn gif_send_params_group_vs_private() {
        let p = gif_send_params(111, "stk.gif", 1000, 288, 288, "", 0, true, "g1", "thumb", "abc");
        assert_eq!(p["clientId"], "111");
        assert_eq!(p["fileName"], "stk.gif");
        assert_eq!(p["totalSize"], 1000);
        assert_eq!(p["width"], 288);
        assert_eq!(p["height"], 288);
        assert_eq!(p["type"], 1);
        assert_eq!(p["ttl"], 0);
        assert_eq!(p["thumb"], "thumb");
        assert_eq!(p["checksum"], "abc");
        assert_eq!(p["totalChunk"], 1);
        assert_eq!(p["chunkId"], 1);
        assert_eq!(p["grid"], "g1");
        assert_eq!(p["visibility"], 0);
        assert!(p.get("toid").is_none());
        let p2 = gif_send_params(222, "a.gif", 10, 0, 0, "hi", 0, false, "u1", "t", "c");
        assert_eq!(p2["toid"], "u1");
        assert_eq!(p2["msg"], "hi");
        assert!(p2.get("grid").is_none());
    }

    #[test]
    fn gif_dimensions_va_checksum_md5() {
        // Header GIF89a + width/height LE u16 ở byte 6..10.
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&[0x20, 0x01, 0x20, 0x01]); // 288x288
        bytes.extend_from_slice(&[0u8; 10]);
        assert_eq!(gif_dimensions(&bytes), (288, 288));
        assert_eq!(gif_dimensions(b"GIF87a"), (0, 0));
        assert_eq!(gif_dimensions(b"not a gif"), (0, 0));
        // Vector kiểm MD5 đã biết.
        assert_eq!(
            gif_checksum_md5(b""),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            gif_checksum_md5(b"abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        // clientId tăng nghiêm ngặt, không trùng khi gọi dồn.
        let mut ids = Vec::new();
        for _ in 0..100 {
            ids.push(gif_next_client_id());
        }
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn gif_extract_msg_id_ca_dang() {
        let n: Value = serde_json::from_str(r#"{"msgId": 123}"#).unwrap();
        assert_eq!(gif_extract_msg_id(&n), Some(123));
        let s: Value = serde_json::from_str(r#"{"msgId": "456"}"#).unwrap();
        assert_eq!(gif_extract_msg_id(&s), Some(456));
        let u: Value = serde_json::from_str(r#"{"msg_id": "789"}"#).unwrap();
        assert_eq!(gif_extract_msg_id(&u), Some(789));
        let none: Value = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(gif_extract_msg_id(&none), None);
    }

    #[test]
    fn gif_post_timeout_theo_policy_mac_dinh_60s() {
        assert_eq!(
            gif_post_timeout_ms(5000),
            Duration::from_millis(5000)
        );
        assert_eq!(gif_post_timeout_ms(0), Duration::from_secs(60));
    }

    // Lỗi 112: chỉ retry đúng lỗi upload rỗng code 112.
    #[test]
    fn should_retry_empty_upload_112_chi_dung_112() {
        assert!(should_retry_empty_upload_112(
            "Lỗi không xác định (code 112)"
        ));
        assert!(!should_retry_empty_upload_112(
            "Multipart POST failed with status 404 Not Found"
        ));
        assert!(!should_retry_empty_upload_112(
            "Upload failed with status 500"
        ));
        assert!(!should_retry_empty_upload_112("Lỗi không xác định (code 1)"));
        assert!(!should_retry_empty_upload_112(""));
    }

    fn fake_uploaded_image() -> UploadAttachmentImageResponse {
        UploadAttachmentImageResponse {
            normal_url: "https://cdn/n.jpg".to_string(),
            ori_url: String::new(),
            photo_id: "123".to_string(),
            finished: Value::Null,
            hd_url: "https://cdn/h.jpg".to_string(),
            thumb_url: "https://cdn/t.jpg".to_string(),
            client_file_id: 7,
            chunk_id: 1,
            file_type: "image".to_string(),
            width: 800,
            height: 600,
            total_size: 123456,
            hd_size: 123456,
        }
    }

    #[test]
    fn photo_original_send_params_gui_co_original_thay_vi_jxl() {
        // Nhóm: cờ gốc + jcp is_original (đúng JS fork), KHÔNG còn
        // jcp convertible:jxl của upstream; desc + oriUrl + grid +
        // mentionInfo đầy đủ, không có toid/normalUrl.
        let img = fake_uploaded_image();
        let mention = mention_info_value(&[SendMention {
            uid: "1".to_string(),
            pos: 0,
            len: 5,
        }]);
        let p = photo_original_send_params(&img, 99, "@A\nJOHNTRAN\nx", Some(&mention), "555", true);
        assert_eq!(p["is_original"], 1);
        assert_eq!(p["jcp"], "{\"is_original\":1,\"isOriginal\":1}");
        assert_eq!(p["photoId"], "123");
        assert_eq!(p["clientId"], "99");
        assert_eq!(p["desc"], "@A\nJOHNTRAN\nx");
        assert_eq!(p["grid"], "555");
        assert!(p.get("toid").is_none());
        // Server không trả oriUrl -> original_url() = hdUrl.
        assert_eq!(p["rawUrl"], "https://cdn/h.jpg");
        assert_eq!(p["oriUrl"], "https://cdn/h.jpg");
        assert!(p.get("normalUrl").is_none());
        assert_eq!(p["hdUrl"], "https://cdn/h.jpg");
        // Thumb xem trước trong khung chat = URL gốc (hdUrl), KHÔNG
        // phải thumb nhỏ server trả (https://cdn/t.jpg) — nếu không
        // card mờ trong chat dù file gốc nét (user live 2026-12-05).
        assert_eq!(p["thumbUrl"], "https://cdn/h.jpg");
        assert_eq!(p["hdSize"], "123456");
        assert_eq!(p["width"], 800);
        assert_eq!(p["height"], 600);
        assert_eq!(p["mentionInfo"], mention);
        assert_eq!(p["zsource"], -1);
        assert_eq!(p["ttl"], 0);
    }

    #[test]
    fn photo_original_send_params_chat_rieng_khong_mention_khong_oriurl() {
        // Riêng: toid + normalUrl, không grid/oriUrl/mentionInfo kể
        // cả khi caller truyền mention (upstream cũng chỉ gắn
        // mentionInfo ở nhóm).
        let img = fake_uploaded_image();
        let mention = mention_info_value(&[SendMention {
            uid: "1".to_string(),
            pos: 0,
            len: 5,
        }]);
        let p = photo_original_send_params(&img, 100, "cap", Some(&mention), "777", false);
        assert_eq!(p["is_original"], 1);
        assert_eq!(p["jcp"], "{\"is_original\":1,\"isOriginal\":1}");
        assert_eq!(p["toid"], "777");
        assert!(p.get("grid").is_none());
        assert_eq!(p["normalUrl"], "https://cdn/h.jpg");
        assert!(p.get("oriUrl").is_none());
        assert!(p.get("mentionInfo").is_none());
    }

    #[test]
    fn photo_original_send_params_thumb_theo_url_goc_va_fallback() {
        // Server trả oriUrl: thumb = oriUrl (bản gốc thật), không
        // phải thumb nhỏ server sinh.
        let mut img = fake_uploaded_image();
        img.ori_url = "https://cdn/o.jpg".to_string();
        let p = photo_original_send_params(&img, 1, "", None, "555", true);
        assert_eq!(p["thumbUrl"], "https://cdn/o.jpg");
        assert_eq!(p["rawUrl"], "https://cdn/o.jpg");
        assert_eq!(p["oriUrl"], "https://cdn/o.jpg");
        // Không có URL gốc nào (ori/hd/normal đều rỗng): giữ thumb
        // server trả về thay vì gửi thumb rỗng.
        let mut img2 = fake_uploaded_image();
        img2.ori_url = String::new();
        img2.hd_url = String::new();
        img2.normal_url = String::new();
        let p2 = photo_original_send_params(&img2, 1, "", None, "555", true);
        assert_eq!(p2["thumbUrl"], "https://cdn/t.jpg");
        assert_eq!(p2["rawUrl"], "");
    }

    #[test]
    fn photo_original_send_params_bo_kich_thuoc_khi_0() {
        // Upload không đo được kích thước: bỏ width/height thay vì
        // gửi 0x0 (y hệt upstream).
        let mut img = fake_uploaded_image();
        img.width = 0;
        img.height = 0;
        let p = photo_original_send_params(&img, 1, "", None, "555", true);
        assert!(p.get("width").is_none());
        assert!(p.get("height").is_none());
        assert!(p.get("mentionInfo").is_none());
        assert_eq!(p["is_original"], 1);
    }

    #[test]
    fn is_photo_original_candidate_chi_anh_tinh_mang_caption() {
        assert!(is_photo_original_candidate(Path::new("/tmp/card.png")));
        assert!(is_photo_original_candidate(Path::new("/tmp/photo.JPG")));
        assert!(is_photo_original_candidate(Path::new("/tmp/a.jpeg")));
        assert!(is_photo_original_candidate(Path::new("/tmp/a.webp")));
        assert!(!is_photo_original_candidate(Path::new("/tmp/a.gif")));
        assert!(!is_photo_original_candidate(Path::new("/tmp/a.mp4")));
        assert!(!is_photo_original_candidate(Path::new("/tmp/a.bmp")));
        assert!(!is_photo_original_candidate(Path::new("/tmp/noext")));
    }

    #[test]
    fn pick_sticker_original_url_prefers_file_url() {
        // Ưu tiên fileUrl gốc trước normalUrl đã qua xử lý (nền
        // trắng / mất animation nếu lấy nhầm biến thể).
        let v: Value = serde_json::from_str(
            r#"{"data": {"normalUrl": "https://n", "fileUrl": "https://f"}}"#,
        )
        .unwrap();
        assert_eq!(
            pick_sticker_original_url(&v).as_deref(),
            Some("https://f")
        );
        // Không có fileUrl thì lấy url gốc, rồi mới tới biến thể.
        let v2: Value = serde_json::from_str(
            r#"{"data": {"url": "https://du"}, "thumbUrl": "https://rt"}"#,
        )
        .unwrap();
        assert_eq!(
            pick_sticker_original_url(&v2).as_deref(),
            Some("https://du")
        );
        let v3: Value = serde_json::from_str(r#"{"hdUrl": "https://rh"}"#).unwrap();
        assert_eq!(
            pick_sticker_original_url(&v3).as_deref(),
            Some("https://rh")
        );
        // Shape live thật 2026-11-28 ([stk-upload-diag]: chỉ có
        // normalUrl/hdUrl/thumbUrl, không fileUrl/oriUrl) -> normalUrl
        // thắng hdUrl (đúng JS `processSticker`; hdUrl flatten nền
        // trắng ở live 19:04).
        let live: Value = serde_json::from_str(
            r#"{"normalUrl": "https://n", "hdUrl": "https://h", "thumbUrl": "https://t", "photoId": "1", "clientFileId": 7, "chunkId": 1}"#,
        )
        .unwrap();
        assert_eq!(
            pick_sticker_original_url(&live).as_deref(),
            Some("https://n")
        );
        assert_eq!(
            pick_sticker_original_url_field(&live),
            Some(("normalUrl", "https://n".to_string()))
        );
        // Cùng shape đó nhưng bọc trong `data` -> cũng lấy normalUrl.
        let live_data: Value = serde_json::from_str(
            r#"{"data": {"normalUrl": "https://n", "hdUrl": "https://h", "thumbUrl": "https://t"}}"#,
        )
        .unwrap();
        assert_eq!(
            pick_sticker_original_url(&live_data).as_deref(),
            Some("https://n")
        );
        // fileUrl có mặt thì vẫn thắng hdUrl (URL gốc trước biến thể).
        let v5: Value = serde_json::from_str(
            r#"{"fileUrl": "https://f", "hdUrl": "https://h", "normalUrl": "https://n"}"#,
        )
        .unwrap();
        assert_eq!(
            pick_sticker_original_url_field(&v5),
            Some(("fileUrl", "https://f".to_string()))
        );
        // Không có gì -> None (caller báo lỗi).
        let v4: Value = serde_json::from_str(r#"{"data": {}}"#).unwrap();
        assert_eq!(pick_sticker_original_url(&v4), None);
    }

    #[test]
    fn build_sticker_url_force_webp_dung_dang_js() {
        // Đúng JS `buildStickerUrl(url, true)` (core/stickerService.js):
        // cắt mọi query cũ, ép đuôi thành `.webp`, cuối cùng thêm
        // `?sticker.webp` — URL kết thúc ĐÚNG bằng `?sticker.webp`
        // (không gắn thêm watermark sau nó như bản cũ).
        assert_eq!(
            build_sticker_url("https://cdn/x.jpg?foo=1&bar=2", true),
            "https://cdn/x.webp?sticker.webp"
        );
        assert_eq!(
            build_sticker_url("https://cdn/x.webp?sticker.webp", true),
            "https://cdn/x.webp?sticker.webp"
        );
        // force_webp=false giữ nguyên đuôi gốc (hành vi cũ — KHÔNG
        // dùng cho /stk nữa vì đuôi .jpg khiến client decode tĩnh).
        assert_eq!(
            build_sticker_url("https://cdn/x.jpg", false),
            "https://cdn/x.jpg?sticker.webp"
        );
    }

    #[test]
    fn pick_sticker_cdn_url_priority() {
        // Ưu tiên URL GỐC trước: data.oriUrl thắng normalUrl/hdUrl.
        let v: Value = serde_json::from_str(
            r#"{"data": {"oriUrl": "https://o", "normalUrl": "https://n", "hdUrl": "https://h"}}"#,
        )
        .unwrap();
        assert_eq!(pick_sticker_cdn_url(&v).as_deref(), Some("https://o"));
        // Không có oriUrl thì fileUrl (URL gốc trực tiếp) thắng normalUrl.
        let v: Value = serde_json::from_str(
            r#"{"data": {"fileUrl": "https://f", "normalUrl": "https://n"}}"#,
        )
        .unwrap();
        assert_eq!(pick_sticker_cdn_url(&v).as_deref(), Some("https://f"));
        // Chỉ có normalUrl/hdUrl -> lấy normalUrl (đúng JS
        // `processSticker`; hdUrl flatten nền trắng ở live 19:04).
        let v: Value = serde_json::from_str(
            r#"{"data": {"normalUrl": "https://n", "hdUrl": "https://h"}}"#,
        )
        .unwrap();
        assert_eq!(pick_sticker_cdn_url(&v).as_deref(), Some("https://n"));
        // `url` trong data thuộc nhóm gốc (trước normalUrl — xem doc
        // hàm); vòng data chạy trước vòng root nên data.url thắng
        // cả root.thumbUrl.
        let v2: Value = serde_json::from_str(
            r#"{"data": {"url": "https://du"}, "thumbUrl": "https://rt"}"#,
        )
        .unwrap();
        assert_eq!(pick_sticker_cdn_url(&v2).as_deref(), Some("https://du"));
        // `url` (URL gốc trực tiếp) thắng normalUrl/hdUrl.
        let vu: Value = serde_json::from_str(
            r#"{"data": {"url": "https://u", "normalUrl": "https://n", "hdUrl": "https://h"}}"#,
        )
        .unwrap();
        assert_eq!(pick_sticker_cdn_url(&vu).as_deref(), Some("https://u"));
        let v3: Value = serde_json::from_str(r#"{"hdUrl": "https://rh"}"#).unwrap();
        assert_eq!(pick_sticker_cdn_url(&v3).as_deref(), Some("https://rh"));
        // Không có gì -> None (caller báo lỗi như JS).
        let v4: Value = serde_json::from_str(r#"{"data": {}}"#).unwrap();
        assert_eq!(pick_sticker_cdn_url(&v4), None);
    }

    #[test]
    fn sticker_upload_response_value_ok_and_error() {
        let key = "AAAAAAAAAAAAAAAAAAAAAA=="; // AES-128 toàn 0, chỉ dùng cho test.
        // data object -> lấy data.
        let ok = sticker_upload_response_value(
            br#"{"error_code": 0, "data": {"normalUrl": "https://n"}}"#,
            key,
        )
        .unwrap();
        assert_eq!(ok["normalUrl"], "https://n");
        // Root không có data -> lấy root.
        let ok2 = sticker_upload_response_value(br#"{"normalUrl": "https://n"}"#, key).unwrap();
        assert_eq!(ok2["normalUrl"], "https://n");
        // error_code != 0 -> đúng câu lỗi.
        let err = sticker_upload_response_value(
            br#"{"data": {"error_code": 5, "error_message": "het han"}}"#,
            key,
        );
        assert_eq!(err.unwrap_err(), "het han");
        // JSON hỏng -> lỗi parse như upstream.
        assert!(sticker_upload_response_value(b"not json", key).is_err());
        // `data` là chuỗi mã hóa AES (dạng Zalo trả về thật) -> giải mã
        // rồi lấy URL bên trong; không giải mã thì mất URL oan (/stk
        // "không tạo được khung" dù upload đã thành công).
        let payload = r#"{"error_code": 0, "data": {"normalUrl": "https://cdn/stk.webp"}}"#;
        let cipher = zalo_rs::crypto::encode_aes(key, payload).expect("mã hóa fixture");
        let body = format!(r#"{{"error_code": 0, "data": "{cipher}"}}"#);
        let dec = sticker_upload_response_value(body.as_bytes(), key).unwrap();
        assert_eq!(dec["normalUrl"], "https://cdn/stk.webp");
        // Toàn bộ body là chuỗi AES thô -> cũng giải mã được.
        let dec2 = sticker_upload_response_value(cipher.as_bytes(), key).unwrap();
        assert_eq!(dec2["normalUrl"], "https://cdn/stk.webp");
        // error_code nằm trong payload đã giải mã -> đúng câu lỗi.
        let bad = r#"{"error_code": 7, "error_message": "het han upload"}"#;
        let cipher_bad = zalo_rs::crypto::encode_aes(key, bad).expect("mã hóa fixture");
        let body_bad = format!(r#"{{"data": "{cipher_bad}"}}"#);
        assert_eq!(
            sticker_upload_response_value(body_bad.as_bytes(), key).unwrap_err(),
            "het han upload"
        );
        // `data` là chuỗi nhưng giải mã thất bại (sai key) -> lỗi rõ ràng
        // thay vì lặng lẽ trả object rỗng rồi mất URL ở bước sau.
        assert!(
            sticker_upload_response_value(body.as_bytes(), "BBBBBBBBBBBBBBBBBBBBBB==").is_err()
        );
    }

    #[test]
    fn pick_sticker_cdn_url_prefers_file_url_fallback() {
        // Chỉ có fileUrl (chunk response tự mang URL, không có normalUrl)
        // -> vẫn lấy được, như JS extractUploadedUrl.
        let v: Value = serde_json::from_str(r#"{"data": {"fileUrl": "https://f"}}"#).unwrap();
        assert_eq!(pick_sticker_cdn_url(&v).as_deref(), Some("https://f"));
        // fileUrl (URL gốc) đứng trước thumbUrl và url.
        let v2: Value = serde_json::from_str(
            r#"{"data": {"fileUrl": "https://f", "url": "https://u", "thumbUrl": "https://t"}}"#,
        )
        .unwrap();
        assert_eq!(pick_sticker_cdn_url(&v2).as_deref(), Some("https://f"));
        let v3: Value =
            serde_json::from_str(r#"{"data": {"fileUrl": "https://f", "url": "https://u"}}"#)
                .unwrap();
        assert_eq!(pick_sticker_cdn_url(&v3).as_deref(), Some("https://f"));
    }

    // Đường file gốc (`send_file_original`): params đúng protocol
    // (TS zca-js `uploadAttachment` + `handleAttachment` nhánh
    // video/others). Chỉ test phần thuần; phần mạng chỉ chạy live.
    #[test]
    fn asyncfile_upload_params_group_vs_private() {
        let p = asyncfile_upload_params("menu-1.jpg", 300_000, 1, "imei-1", "g1", true, 111, 1);
        assert_eq!(p["totalChunk"], 1);
        assert_eq!(p["fileName"], "menu-1.jpg");
        assert_eq!(p["clientId"], 111);
        assert_eq!(p["totalSize"], 300_000);
        assert_eq!(p["imei"], "imei-1");
        assert_eq!(p["isE2EE"], 0);
        assert_eq!(p["jxl"], 0);
        assert_eq!(p["chunkId"], 1);
        assert_eq!(p["grid"], "g1");
        assert!(p.get("toid").is_none());
        // File 2.5 chunk -> 3 chunk, chunkId theo từng chunk.
        let p2 = asyncfile_upload_params("a.jpg", 2_500_000, 3, "i", "u1", false, 222, 3);
        assert_eq!(p2["totalChunk"], 3);
        assert_eq!(p2["chunkId"], 3);
        assert_eq!(p2["toid"], "u1");
        assert!(p2.get("grid").is_none());
    }

    #[test]
    fn asyncfile_upload_url_group_vs_private() {
        // URL upload PHẢI có zpw_ver/zpw_type (y hệt `make_url(..., true)`):
        // thiếu là server trả "zpw_type bị thiếu hoặc không đúng" (live 2026-12-05).
        assert_eq!(
            asyncfile_upload_url("https://f/api", true, "E", 685, 30),
            "https://f/api/group/asyncfile/upload?type=11&params=E&zpw_ver=685&zpw_type=30"
        );
        assert_eq!(
            asyncfile_upload_url("https://f/api/", false, "E", 685, 30),
            "https://f/api/message/asyncfile/upload?type=2&params=E&zpw_ver=685&zpw_type=30"
        );
    }

    #[test]
    fn asyncfile_chunk_count_ceil_min_1() {
        assert_eq!(asyncfile_chunk_count(0, ASYNCFILE_CHUNK_SIZE), 1);
        assert_eq!(asyncfile_chunk_count(1, ASYNCFILE_CHUNK_SIZE), 1);
        assert_eq!(asyncfile_chunk_count(1_048_576, ASYNCFILE_CHUNK_SIZE), 1);
        assert_eq!(asyncfile_chunk_count(1_048_577, ASYNCFILE_CHUNK_SIZE), 2);
        assert_eq!(asyncfile_chunk_count(300_000, ASYNCFILE_CHUNK_SIZE), 1);
    }

    #[test]
    fn asyncfile_msg_params_dung_shape_ts() {
        // Đúng từng field TS nhánh video/others, kể cả chính tả lỗi
        // `extention` và `checksumSha` rỗng.
        let p = asyncfile_msg_params(
            "fid-9",
            "900150983cd24fb0d6963f7d28e17f72",
            300_000,
            "menu-1.JPG",
            777,
            "https://cdn/f/menu-1.jpg",
            "g1",
            true,
        );
        assert_eq!(p["fileId"], "fid-9");
        assert_eq!(p["checksum"], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(p["checksumSha"], "");
        assert_eq!(p["extention"], "jpg"); // Đuôi viết hoa -> thường.
        assert_eq!(p["totalSize"], 300_000);
        assert_eq!(p["fileName"], "menu-1.JPG");
        assert_eq!(p["clientId"], 777);
        assert_eq!(p["fType"], 1);
        assert_eq!(p["fileCount"], 0);
        assert_eq!(p["fdata"], "{}");
        assert_eq!(p["fileUrl"], "https://cdn/f/menu-1.jpg");
        assert_eq!(p["zsource"], -1);
        assert_eq!(p["ttl"], 0);
        assert_eq!(p["grid"], "g1");
        assert!(p.get("toid").is_none());
        // Riêng -> toid; file không đuôi -> extention rỗng.
        let p2 = asyncfile_msg_params("f", "c", 10, "card", 1, "https://u", "u1", false);
        assert_eq!(p2["toid"], "u1");
        assert_eq!(p2["extention"], "");
    }

    #[test]
    fn resolve_asyncfile_url_uu_tien_ws_event() {
        let ws = serde_json::json!({"fileUrl": "https://ws/f.jpg", "fileId": "9"});
        assert_eq!(
            resolve_asyncfile_url(Some(&ws), Some("https://chunk/f.jpg")).unwrap(),
            "https://ws/f.jpg"
        );
        // Không có event -> fileUrl của chunk response.
        assert_eq!(
            resolve_asyncfile_url(None, Some("https://chunk/f.jpg")).unwrap(),
            "https://chunk/f.jpg"
        );
        // Cả hai rỗng -> lỗi to, không gửi URL rỗng.
        assert!(resolve_asyncfile_url(None, Some("")).is_err());
        assert!(resolve_asyncfile_url(None, None).is_err());
    }

    #[test]
    fn extract_asyncfile_msg_id_chap_chuoi_va_so() {
        assert_eq!(
            extract_asyncfile_msg_id(&serde_json::json!({"msgId": "9"})).unwrap(),
            9
        );
        assert_eq!(
            extract_asyncfile_msg_id(&serde_json::json!({"msg_id": 42})).unwrap(),
            42
        );
        assert!(extract_asyncfile_msg_id(&serde_json::json!({})).is_none());
    }

    #[test]
    fn md5_hex_khop_vector_chuan() {
        // md5("abc") — cùng vector upstream dùng trong test checksum.
        assert_eq!(
            zalo_rs::crypto::md5_hex(b"abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            zalo_rs::crypto::md5_hex(b""),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
    }

    // send_custom_sticker_url: params JSON đúng JS.
    #[test]
    fn custom_sticker_params_group_vs_private() {
        let (p, client_id) = custom_sticker_params(
            "https://cdn/s.webp",
            Some("https://cdn/a.webp"),
            "g1",
            true,
            Some("m9"),
            512,
            512,
            0,
        );
        assert!(client_id > 0);
        // clientId = now() * 6000 đúng JS — phải chia hết cho 6000.
        assert_eq!(client_id % 6000, 0);
        assert_eq!(p["clientId"], client_id);
        assert_eq!(p["oriUrl"], "https://cdn/s.webp");
        assert_eq!(p["thumbUrl"], "https://cdn/s.webp");
        assert_eq!(p["hdUrl"], "https://cdn/s.webp");
        assert_eq!(p["width"], 512);
        assert_eq!(p["height"], 512);
        assert_eq!(p["grid"], "g1");
        assert_eq!(p["visibility"], 0);
        assert_eq!(p["refMessage"], "m9");
        assert_eq!(p["ttl"], 0);
        // webp dùng animation URL khi có.
        let webp: Value = serde_json::from_str(p["webp"].as_str().unwrap()).unwrap();
        assert_eq!(webp["url"], "https://cdn/a.webp");
        // properties là chuỗi JSON chứa type 3 + ext @NGH_STICKER.
        let props: Value =
            serde_json::from_str(p["properties"].as_str().unwrap()).unwrap();
        assert_eq!(props["type"], 3);
        // `is_original` GIỮ 0 — đã kiểm chứng không phải cờ chất
        // lượng (không có trong zca-js/Zalo-RS; xem doc
        // `custom_sticker_params`): khóa lại để worker sau khỏi
        // "sửa" mù thành 1.
        assert_eq!(props["is_original"], 0);
        assert!(props["ext"].as_str().unwrap().contains("@NGH_STICKER"));
        // Chat riêng -> toId, không có grid/visibility/refMessage.
        let (p2, _) = custom_sticker_params(
            "https://cdn/s.webp",
            None,
            "u1",
            false,
            None,
            300,
            200,
            5,
        );
        assert_eq!(p2["toId"], "u1");
        assert!(p2.get("grid").is_none());
        assert!(p2.get("refMessage").is_none());
        // webp fallback về ảnh tĩnh khi không có animation.
        let webp2: Value = serde_json::from_str(p2["webp"].as_str().unwrap()).unwrap();
        assert_eq!(webp2["url"], "https://cdn/s.webp");
        assert_eq!(p2["ttl"], 5);
    }

    // fetch_zalo_media: chỉ nhận host CDN Zalo.
    #[test]
    fn is_zalo_media_url_hosts() {
        assert!(is_zalo_media_url("https://cdn.zdn.vn/a.jpg"));
        assert!(is_zalo_media_url("http://dlfl.vn/a.png?x=1"));
        assert!(is_zalo_media_url("https://foo.zalo.me/a"));
        assert!(is_zalo_media_url("https://zaloapp.com/a"));
        assert!(is_zalo_media_url("https://zadn.vn:8080/a"));
        assert!(!is_zalo_media_url("https://example.com/a.jpg"));
        assert!(!is_zalo_media_url("https://notzdn.vn/a.jpg"));
        assert!(!is_zalo_media_url("https://zdn.vn.evil.com/a.jpg"));
        assert!(!is_zalo_media_url("ftp://cdn.zdn.vn/a.jpg"));
        assert!(!is_zalo_media_url(""));
    }

    // Hồi quy: tin nhóm của chính acc bot (uidFrom "0") trong frame 521
    // batch lồng dưới data phải đi qua expand + parse đầy đủ (đây là
    // đường tin /bot on thật đi qua khi user gõ lệnh bằng acc bot).
    #[test]
    fn group_self_message_in_nested_batch_parses() {
        let batch = ListenerEvent::GroupMessage(serde_json::json!({"data": {"groupMsgs": [
            {"idTo": "group-1", "uidFrom": "0", "content": "/bot on", "cliMsgId": "7", "msgId": "9"}
        ]}}));
        let expanded = expand_group_messages(batch, "bot-uid");
        assert_eq!(expanded.len(), 1);
        let (thread, sender, text, is_group, cli) =
            parse_message_event(&expanded[0]).expect("tin self batch phải parse được");
        assert_eq!(thread, "group-1");
        assert_eq!(sender, "bot-uid");
        assert_eq!(text, "/bot on");
        assert!(is_group);
        assert_eq!(cli.as_deref(), Some("7"));
    }

    // Hồi quy: frame nhóm đơn/mixed chỉ có idTo (không có threadId) vẫn
    // phải parse được — zca-js GroupMessage lấy threadId = data.idTo.
    // Trước đây parse chỉ tìm threadId nên tin dạng này rớt lặng lẽ.
    #[test]
    fn group_single_message_with_only_id_to_parses() {
        let single = ListenerEvent::GroupMessage(serde_json::json!({"data": {
            "idTo": "group-2", "uidFrom": "0", "content": "/bot on"
        }}));
        let expanded = expand_group_messages(single, "bot-uid");
        assert_eq!(expanded.len(), 1);
        let (thread, sender, text, is_group, _) =
            parse_message_event(&expanded[0]).expect("tin đơn có idTo phải parse được");
        assert_eq!(thread, "group-2");
        assert_eq!(sender, "0");
        assert_eq!(text, "/bot on");
        assert!(is_group);
    }

    // Hồi quy: groupMsgs có nhưng không phải mảng (vd null) thì frame
    // không bị vứt cả — expand trả lại event gốc để parse xử lý tiếp.
    #[test]
    fn group_msgs_non_array_falls_through_instead_of_dropping() {
        let event = ListenerEvent::GroupMessage(serde_json::json!({
            "threadId": "group-3",
            "data": {"groupMsgs": null, "uidFrom": "user-1", "content": "hi"}
        }));
        let expanded = expand_group_messages(event, "bot-uid");
        assert_eq!(expanded.len(), 1);
        let (thread, sender, text, is_group, _) =
            parse_message_event(&expanded[0]).expect("tin sau groupMsgs null phải parse được");
        assert_eq!(thread, "group-3");
        assert_eq!(sender, "user-1");
        assert_eq!(text, "hi");
        assert!(is_group);
    }

    // Hồi quy: khung tin nhóm mã hóa (wire frame {encrypt, data,
    // error_message, error_code}) sau khi WS layer giải mã (Zalo-rs
    // decode_event_data) phải parse ra đúng tin — đây chính là dạng khung
    // làm /bot on rớt lặng ở bản 7331df4: frame thô không có groupMsgs,
    // chỉ payload đã giải mã mới có. Payload giải mã có dạng
    // {data: {groupMsgs: [...]}} (như zca-js đọc .data.groupMsgs).
    #[test]
    fn encrypted_group_frame_after_decode_parses_to_bot_on() {
        let decoded = ListenerEvent::GroupMessage(serde_json::json!({"data": {"groupMsgs": [
            {"idTo": 123456789012345678u64, "uidFrom": 418669971689260834u64,
             "content": "/bot on", "cliMsgId": 7u64, "msgId": 9u64}
        ]}}));
        let expanded = expand_group_messages(decoded, "418669971689260834");
        assert_eq!(expanded.len(), 1);
        let (thread, sender, text, is_group, cli) =
            parse_message_event(&expanded[0]).expect("tin nhóm đã giải mã phải parse được");
        assert_eq!(thread, "123456789012345678");
        assert_eq!(sender, "418669971689260834");
        assert_eq!(text, "/bot on");
        assert!(is_group);
        assert_eq!(cli.as_deref(), Some("7"));
    }

    // Hồi quy (anti-recall): row deleteMsg trong batch KHÔNG bị vứt nữa
    // mà thành event recall — parse_message_event bỏ qua, còn
    // parse_recall_event trích đủ id để tra tin gốc trong cache.
    #[test]
    fn delete_msg_row_becomes_recall_event() {
        let batch = ListenerEvent::GroupMessage(serde_json::json!({"groupMsgs": [
            {"idTo": "555", "uidFrom": "7", "content": "hello", "cliMsgId": "c1", "msgId": "m1"},
            {"idTo": "555", "uidFrom": "7", "content": {"deleteMsg": {"cliMsgId": "c1", "msgId": "m1"}}},
            {"idTo": "555", "uidFrom": "9", "content": "sau thu hồi", "cliMsgId": "c2", "msgId": "m2"}
        ]}));
        let expanded = expand_group_messages(batch, "bot");
        assert_eq!(expanded.len(), 3);
        // Tin thường vẫn parse như cũ.
        assert_eq!(parse_message_event(&expanded[0]).unwrap().2, "hello");
        assert_eq!(parse_message_event(&expanded[2]).unwrap().2, "sau thu hồi");
        // Row thu hồi: không phải tin nhắn mới, nhưng trích được id gốc.
        assert!(parse_message_event(&expanded[1]).is_none());
        let recall = parse_recall_event(&expanded[1]).expect("row deleteMsg phải thành recall");
        assert_eq!(recall.thread_id, "555");
        assert_eq!(recall.uid_from, "7");
        assert_eq!(recall.cli_msg_id.as_deref(), Some("c1"));
        assert_eq!(recall.msg_id.as_deref(), Some("m1"));
        assert!(parse_recall_event(&expanded[0]).is_none());
    }

    // Hồi quy: id trong deleteMsg dạng số (u64) cũng chuẩn hóa về chuỗi.
    #[test]
    fn delete_msg_row_numeric_ids_parse() {
        let batch = ListenerEvent::GroupMessage(serde_json::json!({"groupMsgs": [
            {"idTo": 555u64, "uidFrom": 7u64,
             "content": {"deleteMsg": {"cliMsgId": 11u64, "msgId": 22u64}}}
        ]}));
        let expanded = expand_group_messages(batch, "bot");
        assert_eq!(expanded.len(), 1);
        let recall = parse_recall_event(&expanded[0]).expect("recall id số phải parse được");
        assert_eq!(recall.thread_id, "555");
        assert_eq!(recall.uid_from, "7");
        assert_eq!(recall.cli_msg_id.as_deref(), Some("11"));
        assert_eq!(recall.msg_id.as_deref(), Some("22"));
    }

    // Hồi quy: id nhóm / người gửi dạng số (u64) cũng parse được.
    #[test]
    fn group_message_numeric_ids_parse() {
        let event = ListenerEvent::GroupMessage(serde_json::json!({
            "threadId": 123456789012345678u64,
            "data": {"uidFrom": 418669971689260834u64, "content": "/bot on"}
        }));
        let (thread, sender, text, is_group, _) =
            parse_message_event(&event).expect("id dạng số phải parse được");
        assert_eq!(thread, "123456789012345678");
        assert_eq!(sender, "418669971689260834");
        assert_eq!(text, "/bot on");
        assert!(is_group);
    }

    // Chữ riêng styled text: textProperties ĐÚNG dạng chuỗi đã chứng
    // minh live qua send_styled_text (/stk SUCCESS) — Value::String
    // '{"styles":[{"start":0,"len":N,"st":"c_hex"}],"ver":0}', len tính
    // bằng UTF-16 code units (ký tự tiếng Việt có dấu + emoji đếm khác
    // byte len). Dạng object cũ {"msg":...,"st":1..4} bị Zalo từ chối live.
    #[test]
    fn styled_text_properties_shape_va_utf16_len() {
        let msg = "🎵 Nhạc hay quá";
        let v = ZaloBot::styled_text_properties(msg);
        let s = v.as_str().expect("textProperties là chuỗi JSON");
        let parsed: Value = serde_json::from_str(s).expect("chuỗi JSON hợp lệ");
        assert_eq!(parsed["ver"].as_u64(), Some(0));
        assert!(parsed.get("msg").is_none(), "dạng chuỗi không có field msg");
        let styles = parsed["styles"].as_array().expect("styles là mảng");
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0]["start"].as_u64(), Some(0));
        assert_eq!(
            styles[0]["len"].as_u64(),
            Some(msg.encode_utf16().count() as u64)
        );
        let st = styles[0]["st"].as_str().expect("st là chuỗi c_hex");
        assert!(st.starts_with("c_"), "st phải dạng c_hex, được {st}");
        assert_eq!(st.len(), 8, "c_ + 6 ký tự hex, được {st}");
    }

    // Màu styled text ngẫu nhiên luôn là 1 trong 7 màu hex đậm (đọc được
    // trên nền chat trắng).
    #[test]
    fn random_chat_color_luon_trong_bang_mau() {
        const EXPECTED: [&str; 7] = [
            "1a56db", "b91c1c", "047857", "6d28d9", "b45309", "0e7490", "be185d",
        ];
        for _ in 0..200 {
            let c = ZaloBot::random_chat_color();
            assert!(EXPECTED.contains(&c), "màu {c} ngoài bảng");
        }
    }

    // Hồi quy lỗi live 2026-12-03 15:28 (text ngoài chat chưa bao giờ
    // thấy màu random): `styled_text_properties` sinh ra cho MỌI tin
    // phải là 1 trong 7 màu đậm trong bảng (đủ tương phản trên nền
    // trắng) — không chỉ 1 mẫu cố định. Kiểm tra qua chuỗi properties
    // thật (parse `st` = "c_hex"), 200 lần gửi.
    #[test]
    fn styled_text_properties_mau_nam_trong_bang_7_mau_dam() {
        const EXPECTED: [&str; 7] = [
            "1a56db", "b91c1c", "047857", "6d28d9", "b45309", "0e7490", "be185d",
        ];
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for _ in 0..200 {
            let v = ZaloBot::styled_text_properties("@Tên\nJOHNTRAN\nNội dung test 🎵");
            let s = v.as_str().expect("textProperties là chuỗi JSON");
            let parsed: Value = serde_json::from_str(s).expect("chuỗi JSON hợp lệ");
            let st = parsed["styles"][0]["st"]
                .as_str()
                .expect("st là chuỗi c_hex");
            let hex = st.strip_prefix("c_").expect("st dạng c_hex");
            assert!(
                EXPECTED.contains(&hex),
                "màu styled {hex} ngoài bảng 7 màu đậm"
            );
            // Đủ đậm để đọc trên nền chat trắng (độ sáng tương đối < 128).
            let (r, g, b) = (
                u32::from_str_radix(&hex[0..2], 16).unwrap(),
                u32::from_str_radix(&hex[2..4], 16).unwrap(),
                u32::from_str_radix(&hex[4..6], 16).unwrap(),
            );
            let lum = (r * 299 + g * 587 + b * 114) / 1000;
            assert!(lum < 128, "màu {hex} quá sáng cho nền trắng (lum {lum})");
            seen.insert(hex.to_string());
        }
        assert!(
            seen.len() >= 2,
            "200 lần sinh properties phải thấy >= 2 màu khác nhau, got {seen:?}"
        );
    }
}