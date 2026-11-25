// Client Zalo: ZaloBot bao quanh ZaloApi upstream thật (crate `zalo-rs`,
// git DEVTRAN07/Zalo-rs). Không bịa API — chỉ dùng API đã kiểm chứng:
//   ZaloApi::send_message(msg, thread_id, thread_type: u8)
//   ZaloApi::send_message_options(SendMessageOptions)
//   ZaloApi::listen(Option<ListenOptions>) -> ListenResponse { rx }
//   ZaloApi::get_group_info / get_user_info / find_user / keep_alive
//   ZaloApi::add_user_to_group(member_ids: Vec<String>, group_id: &str)
//     -> AddUserToGroupResponse { error_members, error_data }
//   ZaloApi::get_all_groups() -> GetAllGroupsResponse { version, grid_ver_map }
// Login (cookie/QR) nằm ở login.rs — cùng impl ZaloBot, khác file.

use serde_json::Value;
use tokio::sync::mpsc;
use zalo_rs::api::send_message::SendMessageOptions;
use zalo_rs::api::upload_attachment::AttachmentSource;
use zalo_rs::api::{ListenOptions, ListenResponse};
use zalo_rs::models::r#enum::ThreadType;
use zalo_rs::ws::ListenerEvent;
use zalo_rs::ZaloApi;

pub use zalo_rs::api::{AddUserToGroupResponse, GetAllGroupsResponse};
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