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
//   ZaloApi::send_voice(options: SendVoiceOptions
//       { voice_url (voiceUrl), ttl }, thread_id, thread_type)
//     -> SendVoiceResponse { msg_id: Value }. voiceUrl phải là URL
//     ĐÃ UPLOAD (JS processAudio: ffmpeg mp3->aac, upload lấy
//     fileUrl, thêm ".aac" nếu thiếu, rồi mới sendVoice).
//   ZaloApi::upload_attachment(sources: Vec<AttachmentSource>,
//     thread_id, thread_type) -> UploadAttachmentResponse
//     = Vec<UploadAttachmentType::{Image|Video|File}>.
//     File .aac -> FileKind::Other -> variant File { file_url }.
// Login (cookie/QR) nằm ở login.rs — cùng impl ZaloBot, khác file.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;
use zalo_rs::api::delete_message::{DeleteMessageData, DeleteMessageDestination};
use zalo_rs::api::send_message::SendMessageOptions;
use zalo_rs::api::send_sticker::SendStickerPayload;
use zalo_rs::api::send_voice::SendVoiceOptions;
use zalo_rs::api::undo::UndoPayload;
use zalo_rs::api::upload_attachment::{
    AttachmentSource, UploadAttachmentResponse, UploadAttachmentType,
};
use zalo_rs::api::{ListenOptions, ListenResponse};
use zalo_rs::models::r#enum::ThreadType;
use zalo_rs::ws::ListenerEvent;
use zalo_rs::ZaloApi;

pub use zalo_rs::api::{
    AddUserToGroupResponse, DeleteMessageResponse, GetAllGroupsResponse,
    GetStickerCategoryDetailResponse, RemoveUserFromGroupResponse, SendStickerResponse,
    SendVoiceResponse, UndoResponse,
};
pub use zalo_rs::ws::ListenerEvent as ZaloEvent;

pub struct ZaloBot {
    pub(crate) api: ZaloApi,
    pub uid: String,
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
/// `build_spam_text` trong jt-commands::autocmds tính) — không cần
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
    Value::String(serde_json::to_string(mentions).unwrap_or_else(|_| "[]".to_string()))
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

impl ZaloBot {
    pub fn api(&self) -> &ZaloApi {
        &self.api
    }

    /// Mở WebSocket listen, trả receiver cho caller tự xử lý event.
    /// JS cũ tự reconnect/backfill/watchdog — caller (apps/john-tran/src/listen.rs) làm phần đó.
    pub async fn listen(&self) -> Result<mpsc::UnboundedReceiver<ListenerEvent>, String> {
        let resp: ListenResponse = self
            .api
            .listen(Some(ListenOptions {
                retry_on_close: true,
            }))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp.rx)
    }

    pub async fn send_message(
        &self,
        thread_id: &str,
        msg: &str,
        is_group: bool,
    ) -> Result<i64, String> {
        let resp = self
            .api
            .send_message(msg, thread_id, thread_type_u8(is_group))
            .await
            .map_err(|e| e.to_string())?;
        Ok(resp.msg_id)
    }

    pub async fn send_attachment(
        &self,
        thread_id: &str,
        file: &str,
        is_group: bool,
    ) -> Result<i64, String> {
        let opts = SendMessageOptions {
            message: String::new(),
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
            attachments: Some(vec![AttachmentSource::Path(file.to_string())]),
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
        Ok(resp.msg_id)
    }

    pub async fn get_group_info(
        &self,
        group_ids: Vec<String>,
    ) -> Result<serde_json::Value, String> {
        let resp = self
            .api
            .get_group_info(group_ids)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(resp).map_err(|e| e.to_string())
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
    /// jt-commands::admin::adduser_on_add_result).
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
    /// UTF-16 đúng như JS `build_spam_text` (jt-commands::autocmds)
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
        Ok(resp.msg_id)
    }

    /// Lấy chi tiết một category sticker (danh sách sticker kèm
    /// effectId) — cần cho /spamsticker nạp kho sticker hiệu ứng.
    /// Trả về nguyên `Value` thô của upstream (shape thay đổi theo
    /// phiên bản Zalo) — router parse bằng helper thuần
    /// `extract_sticker_entries` + `parse_sticker_entry` trong file
    /// này (port đúng JS `core/stickerStore.js`), rồi lọc hiệu ứng
    /// bằng `jt_commands::autocmds::is_effect_sticker`.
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
    /// ffmpeg TRƯỚC khi gọi (như JS; jt-commands::media::getvoice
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

    pub async fn keep_alive(&self) -> Result<(), String> {
        self.api.keep_alive().await.map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Trích thread_id và text từ event Message/GroupMessage (payload thô Value).
/// Trả (thread_id, uid_from, text, is_group, cli_msg_id) nếu parse được.
pub fn parse_message_event(event: &ListenerEvent) -> Option<(String, String, String, bool, Option<String>)> {
    let value = match event {
        ListenerEvent::Message(v) => (v, false),
        ListenerEvent::GroupMessage(v) => (v, true),
        _ => return None,
    };
    let (v, is_group) = value;
    // Payload có thể là { threadId, data: { content, uidFrom, cliMsgId, ... } }
    // hoặc phẳng hơn; thử cả hai dạng.
    let thread_id = v
        .get("threadId")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("thread_id").and_then(|x| x.as_str()))
        .or_else(|| {
            v.get("data")
                .and_then(|d| d.get("threadId"))
                .and_then(|x| x.as_str())
        })
        .unwrap_or("")
        .to_string();
    let data = v.get("data").unwrap_or(v);
    let uid_from = data
        .get("uidFrom")
        .and_then(|x| x.as_str())
        .or_else(|| data.get("uid_from").and_then(|x| x.as_str()))
        .unwrap_or("")
        .to_string();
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
    let cli_msg_id = data
        .get("cliMsgId")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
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

    // Re-export dùng được từ jt_zalo::client::* và từ crate root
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

    // Re-export mới dùng được từ jt_zalo::client::* và từ crate root.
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
}