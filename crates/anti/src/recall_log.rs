//! Lịch sử tin đã thu hồi theo nhóm — kho lưu của feature antirecall
//! (`anti_undo`).
//!
//! Trước đây `undo_flow` (`handle.rs`) chỉ khôi phục tin ngay lúc thu hồi
//! rồi quên: muốn xem lại sau thì không còn gì để đọc, và tin nào rơi
//! khỏi `RecentMap` (5000 tin gần nhất toàn bot, `listen.rs`) thì mất hẳn.
//! Module này giữ lại bản ghi nhỏ gọn của mỗi lần khôi phục thành công:
//!
//! - [`RecalledMessage`]: 1 tin đã thu hồi (ai gửi, lúc nào, loại gì,
//!   nội dung text + link media nếu có).
//! - [`RecallLog`]: hàng đợi theo nhóm, tối đa [`RECALL_LOG_MAX`] tin,
//!   tin quá [`RECALL_LOG_TTL_MS`] tự hết hạn khi ghi/đọc.
//! - Lưu bền qua JsonStore với key [`recall_log_key`]
//!   (`anti_recall_log:<thread_id>`, cùng mẫu `anti_state:<thread_id>`
//!   trong `state.rs`); router ghi sau mỗi lần ghi nhận, đọc lười khi
//!   `/antirecall xem` hỏi tới.
//!
//! Ghi nhận xảy ra trong `undo_flow` qua action mới
//! [`crate::handle::AntiAction::RecordRecall`] (đẩy ĐẦU danh sách action
//! để lịch sử được ghi ngay cả khi bước gửi khôi phục sau đó lỗi mạng).
//! Chỉ ghi khi anti thật sự khôi phục (các nhánh `Ignore` của `undo_flow`
//! không đẩy action này): tin thu hồi chủ động của chính bot
//! (`IntentionalRecall`) đã bị chặn trước đó nên không vào lịch sử.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;

/// Số tin đã thu hồi giữ lại tối đa cho 1 nhóm.
pub const RECALL_LOG_MAX: usize = 20;

/// Tin đã thu hồi hết hạn sau 7 ngày (lịch sử chỉ để xem lại gần đây;
/// link media Zalo cũng không sống lâu hơn thế bao nhiêu).
pub const RECALL_LOG_TTL_MS: u64 = 7 * 24 * 3600 * 1000;

/// Tiền tố key store cho lịch sử thu hồi của 1 nhóm.
pub const RECALL_LOG_KEY_PREFIX: &str = "anti_recall_log:";

/// Key store của nhóm `thread_id`: `anti_recall_log:<thread_id>`.
pub fn recall_log_key(thread_id: &str) -> String {
    format!("{RECALL_LOG_KEY_PREFIX}{thread_id}")
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

fn u64_field(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|x| x.as_u64())
}

/// Một tin nhắn đã bị thu hồi và được anti khôi phục.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecalledMessage {
    /// `cliMsgId` của tin gốc (khóa dedupe + tra worker cache).
    pub cli_msg_id: String,
    /// UID người gửi tin gốc.
    pub uid_from: String,
    /// Tên hiển thị người gửi lúc thu hồi (fallback uid).
    pub sender_name: String,
    /// Loại tin gốc (`webchat`, `chat.photo`, `chat.sticker`, ...).
    pub msg_type: String,
    /// Nội dung text (tiêu đề ảnh/file, nội dung text...). Rỗng với
    /// sticker/voice/video — xem [`RecalledMessage::display_text`].
    pub text: String,
    /// Link media gốc (ảnh/video/voice/file/gif/link) nếu có.
    pub media_url: Option<String>,
    /// Lúc tin gốc được gửi (ms).
    pub sent_ms: u64,
    /// Lúc tin bị thu hồi (ms).
    pub recalled_ms: u64,
}

impl RecalledMessage {
    /// Nhãn loại tin ngắn để hiện trên thẻ (`Ảnh`, `Video`, ...).
    pub fn kind_label(&self) -> &'static str {
        match self.msg_type.as_str() {
            "chat.photo" | "chat.image" => "Ảnh",
            "chat.video.msg" => "Video",
            "chat.sticker" => "Sticker",
            "chat.voice" => "Voice",
            "chat.recommended" => "Link",
            "chat.gif" | "share.file" => "Tệp",
            _ => "Tin nhắn",
        }
    }

    /// Text hiển thị: nội dung thật nếu có, còn không thì placeholder
    /// theo loại tin (để sticker/voice/video không hiện thẻ trống).
    pub fn display_text(&self) -> String {
        if !self.text.trim().is_empty() {
            return self.text.clone();
        }
        match self.msg_type.as_str() {
            "chat.photo" | "chat.image" => "[Ảnh]".to_string(),
            "chat.video.msg" => "[Video]".to_string(),
            "chat.sticker" => "[Sticker]".to_string(),
            "chat.voice" => "[Tin nhắn thoại]".to_string(),
            "chat.gif" | "share.file" => "[Tệp đính kèm]".to_string(),
            "chat.recommended" => "[Danh thiếp]".to_string(),
            _ => "[Tin nhắn]".to_string(),
        }
    }

    /// Dựng bản ghi từ giá trị tin gốc (`cached_undo` — shape mà
    /// `undo_flow` đọc: `threadId`/`uidFrom`/`dName`/`msgType`/`content`/
    /// `timestamp` ở top-level). Trả `None` khi không xác định được người
    /// gửi hoặc id tin (không ghi lịch sử mù).
    ///
    /// Cách trích nội dung bám đúng các nhánh của `undo_flow` để lịch sử
    /// khớp với thứ anti đã khôi phục.
    pub fn from_cached(cached: &Value, recalled_ms: u64) -> Option<RecalledMessage> {
        let content = cached.get("content").cloned().unwrap_or(Value::Null);
        let uid_from = str_field(cached, "uidFrom")
            .map(|s| s.to_string())
            .or_else(|| value_to_string(cached.get("uidFrom")?))?;
        if uid_from.is_empty() {
            return None;
        }
        let cli_msg_id = content
            .get("cliMsgId")
            .and_then(value_to_string)
            .or_else(|| str_field(cached, "cliMsgId").map(|s| s.to_string()))
            .or_else(|| content.get("msgId").and_then(value_to_string))
            .or_else(|| str_field(cached, "msgId").map(|s| s.to_string()))
            .filter(|s| !s.is_empty())?;
        let sender_name = ["dName", "displayName", "senderName"]
            .iter()
            .find_map(|k| str_field(cached, k))
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| uid_from.clone());
        let msg_type = str_field(cached, "msgType").unwrap_or("").to_string();
        let sent_ms = u64_field(cached, "timestamp")
            .or_else(|| u64_field(cached, "ts"))
            .unwrap_or(recalled_ms);
        let (text, media_url) = match msg_type.as_str() {
            "chat.photo" | "chat.image" => (
                str_field(&content, "title").unwrap_or("").to_string(),
                // URL ảnh không chỉ ở `href` (xem `handle::get_image_url`).
                crate::handle::image_url_from_content(&content),
            ),
            "chat.video.msg" | "chat.voice" => (
                String::new(),
                str_field(&content, "href").map(|s| s.to_string()),
            ),
            "chat.sticker" => (String::new(), None),
            "chat.recommended" => {
                let action = str_field(&content, "action").unwrap_or("");
                let href = str_field(&content, "href").unwrap_or("");
                if action == "recommended.link" {
                    (
                        str_field(&content, "title")
                            .unwrap_or("")
                            .replace(href, "")
                            .trim()
                            .to_string(),
                        if href.is_empty() {
                            None
                        } else {
                            Some(href.to_string())
                        },
                    )
                } else {
                    (String::new(), None)
                }
            }
            "chat.gif" | "share.file" => (
                str_field(&content, "title").unwrap_or("").to_string(),
                str_field(&content, "href").map(|s| s.to_string()),
            ),
            _ => match &content {
                Value::String(text) => (text.clone(), None),
                _ => (
                    str_field(&content, "title").unwrap_or("").to_string(),
                    None,
                ),
            },
        };
        Some(RecalledMessage {
            cli_msg_id,
            uid_from,
            sender_name,
            msg_type,
            text,
            media_url,
            sent_ms,
            recalled_ms,
        })
    }
}

/// Hàng đợi lịch sử thu hồi của 1 nhóm (mới nhất ở cuối).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallLog {
    pub entries: VecDeque<RecalledMessage>,
}

impl RecallLog {
    /// Ghi 1 tin vào lịch sử: tin cùng `cli_msg_id` cũ bị thay bằng bản
    /// mới (thu hồi lại sau khi khôi phục không tạo 2 dòng), cắt tin quá
    /// hạn rồi cắt về tối đa [`RECALL_LOG_MAX`] tin.
    pub fn record(&mut self, msg: RecalledMessage, now_ms: u64) {
        self.entries.retain(|e| e.cli_msg_id != msg.cli_msg_id);
        self.entries.push_back(msg);
        self.prune_expired(now_ms);
        while self.entries.len() > RECALL_LOG_MAX {
            self.entries.pop_front();
        }
    }

    /// Bỏ các tin đã quá [`RECALL_LOG_TTL_MS`] so với `now_ms`.
    pub fn prune_expired(&mut self, now_ms: u64) {
        self.entries
            .retain(|e| e.recalled_ms.saturating_add(RECALL_LOG_TTL_MS) > now_ms);
    }

    /// Tin thứ `n` gần nhất (`n = 1` → mới nhất). `n = 0` → `None`.
    pub fn nth_recent(&self, n: usize) -> Option<&RecalledMessage> {
        if n == 0 || n > self.entries.len() {
            return None;
        }
        self.entries.get(self.entries.len() - n)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Serialize thành chuỗi JSON để lưu vào store (store thật lưu chuỗi).
    /// Không bao giờ fail: lỗi serialize thì trả `{}`.
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Deserialize từ chuỗi JSON. Chuỗi hỏng/rỗng → log rỗng, không panic.
    /// Tolerant theo từng entry: entry nào hỏng thì bỏ entry đó, giữ các
    /// entry còn tốt (tránh mất toàn bộ lịch sử vì 1 entry hỏng).
    pub fn from_json_str(s: &str) -> RecallLog {
        if s.trim().is_empty() {
            return RecallLog::default();
        }
        match serde_json::from_str::<Value>(s) {
            Ok(v) => Self::from_json(&v),
            Err(_) => RecallLog::default(),
        }
    }

    /// Deserialize từ JSON. Shape đúng là `{"entries": [...]}`; thiếu
    /// field → rỗng; entry hỏng → bỏ qua entry đó.
    pub fn from_json(value: &Value) -> RecallLog {
        let entries = value
            .get("entries")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| serde_json::from_value::<RecalledMessage>(e.clone()).ok())
                    .collect::<VecDeque<_>>()
            })
            .unwrap_or_default();
        RecallLog { entries }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(cli: &str, recalled_ms: u64) -> RecalledMessage {
        RecalledMessage {
            cli_msg_id: cli.to_string(),
            uid_from: "U1".to_string(),
            sender_name: "An".to_string(),
            msg_type: "webchat".to_string(),
            text: format!("tin {cli}"),
            media_url: None,
            sent_ms: recalled_ms - 1000,
            recalled_ms,
        }
    }

    #[test]
    fn nth_recent_moi_nhat_la_1() {
        let mut log = RecallLog::default();
        log.record(msg("c1", 1000), 1000);
        log.record(msg("c2", 2000), 2000);
        log.record(msg("c3", 3000), 3000);
        assert_eq!(log.nth_recent(1).unwrap().cli_msg_id, "c3");
        assert_eq!(log.nth_recent(2).unwrap().cli_msg_id, "c2");
        assert_eq!(log.nth_recent(3).unwrap().cli_msg_id, "c1");
        assert!(log.nth_recent(0).is_none());
        assert!(log.nth_recent(4).is_none());
        assert_eq!(log.len(), 3);
    }

    #[test]
    fn record_gioi_han_20_tin() {
        let mut log = RecallLog::default();
        for i in 0..25 {
            log.record(msg(&format!("c{i}"), 1000 + i as u64), 1000 + i as u64);
        }
        assert_eq!(log.len(), RECALL_LOG_MAX);
        assert_eq!(log.nth_recent(1).unwrap().cli_msg_id, "c24");
        // Tin cũ nhất còn lại là c5 (c0..c4 đã bị cắt).
        assert_eq!(log.nth_recent(20).unwrap().cli_msg_id, "c5");
    }

    #[test]
    fn record_trung_cli_thay_ban_moi() {
        let mut log = RecallLog::default();
        log.record(msg("c1", 1000), 1000);
        log.record(msg("c2", 2000), 2000);
        let mut again = msg("c1", 5000);
        again.text = "tin c1 moi".to_string();
        log.record(again, 5000);
        assert_eq!(log.len(), 2);
        assert_eq!(log.nth_recent(1).unwrap().text, "tin c1 moi");
        assert_eq!(log.nth_recent(2).unwrap().cli_msg_id, "c2");
    }

    #[test]
    fn het_han_7_ngay_bi_cat() {
        let mut log = RecallLog::default();
        log.record(msg("cu", 1000), 1000);
        log.record(msg("moi", RECALL_LOG_TTL_MS + 2000), RECALL_LOG_TTL_MS + 2000);
        // Ở thời điểm TTL+2000: tin "cu" (recalled 1000) đã quá 7 ngày.
        assert_eq!(log.len(), 1);
        assert_eq!(log.nth_recent(1).unwrap().cli_msg_id, "moi");
        log.prune_expired(RECALL_LOG_TTL_MS + 2000 + RECALL_LOG_TTL_MS + 1);
        assert!(log.is_empty());
    }

    #[test]
    fn from_cached_tin_chu() {
        // Shape thực tế: content là chuỗi text, cliMsgId nằm ở top-level
        // của data tin gốc (xem `cached_undo_value` trong listen.rs).
        let cached = json!({"threadId": "G1", "uidFrom": "U9", "dName": "Bình", "msgType": "webchat", "cliMsgId": "c1", "content": "hello world", "timestamp": 1700000000000i64});
        let m = RecalledMessage::from_cached(&cached, 1700000005000).unwrap();
        assert_eq!(m.cli_msg_id, "c1");
        assert_eq!(m.sender_name, "Bình");
        assert_eq!(m.text, "hello world");
        assert_eq!(m.display_text(), "hello world");
        assert_eq!(m.kind_label(), "Tin nhắn");
        assert_eq!(m.sent_ms, 1700000000000);
        assert_eq!(m.recalled_ms, 1700000005000);
    }

    #[test]
    fn from_cached_can_cli_va_ten() {
        let cached = json!({"threadId": "G1", "uidFrom": "U9", "dName": "Bình", "msgType": "webchat", "content": {"cliMsgId": "c42", "title": "x"}, "timestamp": 1700000000000i64});
        // content là object có cliMsgId + title (dạng webchat lạ) → text lấy title.
        let m = RecalledMessage::from_cached(&cached, 1700000005000).unwrap();
        assert_eq!(m.cli_msg_id, "c42");
        assert_eq!(m.sender_name, "Bình");
        assert_eq!(m.text, "x");
        assert_eq!(m.sent_ms, 1700000000000);
        assert_eq!(m.recalled_ms, 1700000005000);
    }

    #[test]
    fn from_cached_anh_va_sticker() {
        let photo = json!({"uidFrom": "U1", "dName": "An", "msgType": "chat.photo", "content": {"cliMsgId": "p1", "title": "anh", "href": "https://example.com/a.jpg"}, "timestamp": 1000});
        let m = RecalledMessage::from_cached(&photo, 2000).unwrap();
        assert_eq!(m.text, "anh");
        assert_eq!(m.media_url.as_deref(), Some("https://example.com/a.jpg"));
        assert_eq!(m.display_text(), "anh");
        assert_eq!(m.kind_label(), "Ảnh");

        let sticker = json!({"uidFrom": "U1", "msgType": "chat.sticker", "content": {"cliMsgId": "s1", "id": "123"}, "timestamp": 1000});
        let m = RecalledMessage::from_cached(&sticker, 2000).unwrap();
        assert_eq!(m.sender_name, "U1");
        assert_eq!(m.display_text(), "[Sticker]");
        assert_eq!(m.kind_label(), "Sticker");
        // Ảnh chỉ có photoUrl (không href) vẫn giữ được media_url.
        let photo2 = json!({"uidFrom": "U1", "dName": "An", "msgType": "chat.image", "content": {"cliMsgId": "p2", "title": "", "photoUrl": "https://example.com/b.jpg"}, "timestamp": 1000});
        let m2 = RecalledMessage::from_cached(&photo2, 2000).unwrap();
        assert_eq!(m2.media_url.as_deref(), Some("https://example.com/b.jpg"));
        assert_eq!(m2.kind_label(), "Ảnh");
    }

    #[test]
    fn from_cached_thieu_uid_hoac_cli_thi_none() {
        let no_uid = json!({"msgType": "webchat", "content": "x"});
        assert!(RecalledMessage::from_cached(&no_uid, 1).is_none());
        let no_cli = json!({"uidFrom": "U1", "msgType": "webchat", "content": "x"});
        assert!(RecalledMessage::from_cached(&no_cli, 1).is_none());
    }

    #[test]
    fn json_round_trip_va_chuoi_hong() {
        let mut log = RecallLog::default();
        log.record(msg("c1", 1000), 1000);
        log.record(msg("c2", 2000), 2000);
        let s = log.to_json_string();
        let back = RecallLog::from_json_str(&s);
        assert_eq!(back, log);
        assert_eq!(RecallLog::from_json_str("khong-phai-json"), RecallLog::default());
        assert_eq!(RecallLog::from_json_str(""), RecallLog::default());
        // Entry hỏng bị bỏ, entry tốt còn lại.
        let mixed = json!({"entries": [{"cli_msg_id": "tot", "uid_from": "U1", "sender_name": "An", "msg_type": "webchat", "text": "ok", "media_url": null, "sent_ms": 1, "recalled_ms": 2}, {"x": 1}]});
        let parsed = RecallLog::from_json(&mixed);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed.nth_recent(1).unwrap().cli_msg_id, "tot");
        assert_eq!(recall_log_key("G1"), "anti_recall_log:G1");
    }
}
