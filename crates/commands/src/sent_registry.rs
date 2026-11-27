//! Tin do chính bot gửi — map bộ nhớ để timer game tìm lại tin đếm ngược.
//!
//! Bối cảnh: `send_*_track` trả `(msg_id, cli_msg_id)` nhưng cli luôn = 0
//! vì upstream zalo-rs chưa trả clientId (xem TODO trong
//! `zalo::client::send_message_track`) — nên không thể react/thu hồi tin
//! bot gửi chỉ từ kết quả gửi. Nhưng Zalo echo lại tin của chính bot cho
//! listener (self_listen=true mặc định) kèm đủ msgId + cliMsgId thật —
//! listen.rs ghi lại vào đây ngay khi nhận echo (xem
//! `note_own_sent_message`). Timer đồng hồ game tra cứu theo
//! (nhóm, thời điểm) để react + thu hồi tin đếm ngược / card bàn.
//!
//! Chỉ giữ tin 10 phút gần nhất, tối đa 512 tin — đủ cho sảnh chờ Sâm
//! dài nhất (5 phút) + biên. Reaction/thu hồi là best-effort: tra cứu
//! rỗng (echo chưa về kịp) thì ticker/timer bỏ qua lặng lẽ, game vẫn
//! chạy như cũ (không có đồng hồ thì cũng chỉ như hiện tại).

use std::sync::Mutex;

fn lock_recover<'a, T>(m: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 1 tin do chính bot gửi (đã nhận echo từ Zalo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnSentMessage {
    pub thread_id: String,
    pub msg_id: String,
    pub cli_msg_id: String,
    /// Lúc nhận echo (ms epoch) — dùng để tìm "tin vừa gửi".
    pub sent_at_ms: u64,
}

const MAX_ENTRIES: usize = 512;
const RETAIN_MS: u64 = 10 * 60 * 1000;

static OWN_SENT: Mutex<Vec<OwnSentMessage>> = Mutex::new(Vec::new());

/// Ghi lại 1 tin do chính bot gửi (gọi từ vòng listen khi nhận echo).
/// Bỏ qua id rỗng / "0" (không react/thu hồi được bằng id đó).
pub fn note_own_sent_message(thread_id: &str, msg_id: &str, cli_msg_id: &str, sent_at_ms: u64) {
    if msg_id.is_empty()
        || msg_id == "0"
        || cli_msg_id.is_empty()
        || cli_msg_id == "0"
        || thread_id.is_empty()
    {
        return;
    }
    let mut all = lock_recover(&OWN_SENT);
    let cutoff = sent_at_ms.saturating_sub(RETAIN_MS);
    all.retain(|m| m.sent_at_ms >= cutoff);
    // Echo gửi lại thì cập nhật, không nhân đôi.
    if let Some(m) = all
        .iter_mut()
        .find(|m| m.thread_id == thread_id && m.msg_id == msg_id)
    {
        m.cli_msg_id = cli_msg_id.to_string();
        m.sent_at_ms = sent_at_ms;
        return;
    }
    all.push(OwnSentMessage {
        thread_id: thread_id.to_string(),
        msg_id: msg_id.to_string(),
        cli_msg_id: cli_msg_id.to_string(),
        sent_at_ms,
    });
    if all.len() > MAX_ENTRIES {
        let excess = all.len() - MAX_ENTRIES;
        all.drain(..excess);
    }
}

/// Tin bot gửi đầu tiên trong nhóm từ `after_ms` trở đi (thường là card
/// bàn / tin đếm ngược vừa gửi) — ticker đồng hồ dùng để react, timer
/// hết giờ dùng để thu hồi. Trả None khi echo chưa về kịp.
pub fn first_own_sent_after(thread_id: &str, after_ms: u64) -> Option<OwnSentMessage> {
    lock_recover(&OWN_SENT)
        .iter()
        .filter(|m| m.thread_id == thread_id && m.sent_at_ms >= after_ms)
        .min_by_key(|m| m.sent_at_ms)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clear() {
        lock_recover(&OWN_SENT).clear();
    }

    #[test]
    fn ghi_va_tim_tin_dau_tien_sau_moc() {
        clear();
        note_own_sent_message("g1", "111", "911", 1000);
        note_own_sent_message("g1", "222", "922", 2000);
        note_own_sent_message("g2", "333", "933", 1500);
        let found = first_own_sent_after("g1", 1500).unwrap();
        assert_eq!(found.msg_id, "222");
        assert_eq!(found.cli_msg_id, "922");
        assert!(first_own_sent_after("g1", 5000).is_none());
        assert!(first_own_sent_after("g2", 1000).unwrap().msg_id == "333");
        clear();
    }

    #[test]
    fn bo_qua_id_rong_va_0() {
        clear();
        note_own_sent_message("g1", "", "911", 1000);
        note_own_sent_message("g1", "0", "911", 1000);
        note_own_sent_message("g1", "111", "0", 1000);
        note_own_sent_message("g1", "111", "", 1000);
        assert!(first_own_sent_after("g1", 0).is_none());
        clear();
    }

    #[test]
    fn echo_gui_lai_cap_nhat_khong_nhan_doi() {
        clear();
        note_own_sent_message("g1", "111", "911", 1000);
        note_own_sent_message("g1", "111", "912", 1100);
        let found = first_own_sent_after("g1", 0).unwrap();
        assert_eq!(found.cli_msg_id, "912");
        assert_eq!(found.sent_at_ms, 1100);
        assert_eq!(lock_recover(&OWN_SENT).len(), 1);
        clear();
    }
}
