// Vòng listen — tách từ main.rs cũ sang file riêng theo sơ đồ §3.2.
//   1. Mở WebSocket listen, nhận ListenerEvent.
//   2. Dedup theo msgId (cap 5000 + hết hạn 30 phút); chỉ dùng cliMsgId
//      khi thiếu ID máy chủ.
//   3. Replay old_messages: KHÔNG thực thi lại lệnh cũ (bản cũ cũng
//      chỉ log) — gộp tin nhóm trong ngày từ 00:00 vào bảng đếm
//      topchat (backfill lịch sử, xem `ingest_topchat_history`),
//      kèm dấu coverage `topchatHistory*` để nhãn `/topchat` hiện
//      "ĐÃ QUÉT LỊCH SỬ TỪ 00:00" khi quét đủ.
//   4. Watchdog: nếu quá 30 phút không có event thì cảnh báo
//      (nhóm im lặng là bình thường, chỉ để phát hiện half-open).
//      Sơ đồ ghi watchdog 30s — bản cũ dùng 30 phút vì nhóm im lặng
//      là bình thường; giữ 30 phút như cũ, phase sau cân nhắc lại.
//   5. Mất kết nối → reconnect 5s → 60s (chưa cộng jitter 15% như sơ đồ;
//      phase sau bổ sung); 3 lần fail liên tiếp → thoát mã 2 (main exit 2).
//   6. Mọi tin đến: router xử lý lệnh → gửi lại qua zalo.
//   7. Nhóm mặc định TẮT bot: chỉ nhóm nào đã `/bot on` mới xử lý lệnh
//      — chốt nằm trong router (handle_command/handle_plain_message đọc
//      ThreadData.bot_enabled, chỉ /bot on và /bot status lọt khi OFF);
//      listen chỉ lọc tin riêng (allow_private_command=false) + tin self.
//   8. Anti (mức 1): tin nhóm đã qua dedup chạy pipeline thật
//      plan_anti_event (xóa/kick/cảnh cáo/khôi phục) thay vì chỉ ghi cờ
//      observe; state bền theo nhóm (store key anti_state:<thread_id>).
//   9. Sự kiện không lệnh: join/leave (welcome/bye + anti-join),
//      thu hồi (anti-recall), reaction, autodown link, autokick.
//  10. Cache tin nhắn: mọi tin đã qua dedup được upsert vào worker
//      message-cache (file data/message_cache.json, cùng file /delmsg
//      tra cứu) + map trong bộ nhớ cho anti-recall.
//  11. Lệnh phân loại bằng prefix riêng của nhóm (cache 60s), không
//      dùng prefix toàn cục lúc khởi động; mỗi handler chạy ở task riêng
//      nên lệnh API/media chậm không chặn vòng nhận event và nhóm khác.

use anti::handle::{
    render_join_notice, render_nude_notice, render_reaction_notice, render_violation_notice,
    DeleteReport, KickReport, NoticeMention,
};
use cache::MessageCacheClient;
use commands::autodown_event::{
    autodown_handle_event_concurrent, cleanup_temp_dir, AutodownEventCtx, AutodownEventState,
    AutodownStep,
};
use commands::eventcmds::{
    autokick_event_action, autokick_exempt, autokick_kick_failed_text, autokick_kick_text,
    autokick_warn_text, AutoKickConfig, AutoKickEventAction,
};
use commands::metrics::{
    flush_topchat_to_store, inspect_history_page, is_countable_topchat_message,
    is_history_coverage_complete, shared_metrics, TopchatHistoryMark,
    TOPCHAT_DEFAULT_MAX_HISTORY_PAGES, TOPCHAT_HISTORY_VERSION,
};
use commands::syscmds::{
    extract_group_name, group_name_of_info, make_personal_message, vietnam_date_key_now,
    vietnam_time_hms_from_unix, vietnam_time_hms_now, welcome_card_spec, CacheStat,
};
use commands::EventFields;
use media::cache::MediaCache;
use router::{Reply, Router};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{mpsc, Semaphore};
use zalo::{
    expand_group_messages, parse_message_event, parse_recall_event, SendMention, ZaloBot,
    ZaloEvent as ListenerEvent,
};

/// Dedup: nhớ tối đa 5000 tin (nhóm đông, tin cũ bị đẩy khỏi cap 1000 cũ
/// sẽ thực thi lại lệnh khi Zalo gửi lại).
const DEDUP_CAP: usize = 5000;
/// Dedup: entry hết hạn sau 30 phút (Zalo gửi lại tin cũ hơn thì coi như mới).
const DEDUP_TTL: Duration = Duration::from_secs(30 * 60);
/// Worker nhóm im lặng bao lâu thì dọn (đóng worker, xóa khỏi map).
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Chu kỳ kiểm tra dọn worker idle.
const WORKER_CLEANUP_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// TTL cache thiết lập nhóm (prefix/cờ anti/autokick/autodown/welcome).
const SETTINGS_TTL: Duration = Duration::from_secs(60);
/// TTL cache thông tin nhóm (role bot + adminIds) từ get_group_info.
const GROUP_INFO_TTL: Duration = Duration::from_secs(5 * 60);
/// Cooldown ngắn sau cache miss/lỗi get_group_info để tránh request lặp theo flood.
const GROUP_INFO_MISS_TTL: Duration = Duration::from_secs(3);
/// Số tin gốc giữ trong bộ nhớ cho anti-recall (tra theo cliMsgId).
const RECENT_CAP: usize = 5000;
/// Chu kỳ flush snapshot cache tin nhắn ra đĩa (để /delmsg tra được).
const CACHE_FLUSH_INTERVAL: Duration = Duration::from_secs(30);
/// Ghi log lỗi cache tối đa 1 lần/phút (tránh spam khi binary thiếu).
const CACHE_ERROR_LOG_INTERVAL: Duration = Duration::from_secs(60);
/// Timeout gửi file đính kèm (ảnh/video/sticker/lưới nhạc...): upload
/// video phải chờ event WS `file_done` của Zalo (tối đa 120s trong
/// upstream) nên 30s cũ cắt ngang giữa chừng — caption đã hiện trên
/// Zalo mà file chưa tới, nhóm nhìn như bot im lặng (/vdgirl).
/// 150s đủ cover 120s chờ `file_done` + thời gian upload.
const ATTACH_SEND_TIMEOUT: Duration = Duration::from_secs(150);
/// Không để thông báo quá tải hàng đợi giữ worker quá lâu nếu API Zalo đang chậm.
const OVERLOAD_NOTICE_TIMEOUT: Duration = Duration::from_millis(500);
/// Giới hạn số handler lệnh chạy đồng thời trên toàn bot để bảo vệ CPU/RAM
/// và pool kết nối; khi đầy bot trả thông báo bận ngay, không xếp hàng vô hạn.
const MAX_CONCURRENT_COMMANDS: usize = commands::metrics::RUNTIME_COMMAND_SLOTS;
/// Giới hạn queue theo nhóm; constants dùng chung với telemetry /jobs.
const THREAD_QUEUE_CAPACITY: usize = commands::metrics::RUNTIME_THREAD_QUEUE_CAPACITY;
const THREAD_PLAIN_QUEUE_CAPACITY: usize = commands::metrics::RUNTIME_PLAIN_QUEUE_CAPACITY;
/// Nhật ký chat ghi trên worker blocking riêng, không chặn vòng nhận WebSocket.
const CHAT_LOG_QUEUE_CAPACITY: usize = 2048;
/// Tối đa một thông báo quá tải cho mỗi nhóm trong khoảng thời gian này.
const QUEUE_OVERLOAD_NOTICE_INTERVAL: Duration = Duration::from_secs(1);
static COMMAND_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static QUEUE_OVERLOAD_NOTICES: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

fn command_slots() -> Arc<Semaphore> {
    COMMAND_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_COMMANDS)))
        .clone()
}

/// Giữ đúng số slot đang chạy cho /jobs; permit tự nhả khi task kết thúc
/// hoặc bị cancel, nên bộ đếm không bị kẹt khi handler gặp lỗi.
struct TrackedCommandPermit {
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl TrackedCommandPermit {
    fn new(permit: tokio::sync::OwnedSemaphorePermit) -> Self {
        shared_metrics().runtime_slot_acquired();
        Self {
            permit: Some(permit),
        }
    }
}

impl Drop for TrackedCommandPermit {
    fn drop(&mut self) {
        // Nhả semaphore trước, sau đó mới hạ counter để /jobs không thấy
        // slot rảnh sớm hơn trạng thái semaphore thật.
        drop(self.permit.take());
        shared_metrics().runtime_slot_released();
    }
}

/// Đếm số worker nhóm đang tồn tại; Drop chạy cả khi receiver task đóng.
struct GroupWorkerMetricsGuard;

impl GroupWorkerMetricsGuard {
    fn new() -> Self {
        shared_metrics().runtime_group_worker_started();
        Self
    }
}

impl Drop for GroupWorkerMetricsGuard {
    fn drop(&mut self) {
        shared_metrics().runtime_group_worker_stopped();
    }
}

/// Chặn thông báo quá tải lặp liên tục khi một nhóm flood hàng đợi.
fn should_notify_queue_overload(thread_id: &str, now: Instant) -> bool {
    let notices = QUEUE_OVERLOAD_NOTICES.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut guard) = notices.lock() else {
        return false;
    };
    if guard
        .get(thread_id)
        .is_some_and(|last| now.duration_since(*last) < QUEUE_OVERLOAD_NOTICE_INTERVAL)
    {
        return false;
    }
    guard.insert(thread_id.to_string(), now);
    if guard.len() > 4096 {
        guard.retain(|_, at| now.duration_since(*at) < QUEUE_OVERLOAD_NOTICE_INTERVAL * 4);
    }
    true
}

/// Báo rõ Job bị từ chối khi queue đã đầy. Có throttle theo nhóm để
/// flood không tạo hàng nghìn tác vụ gửi cảnh báo.
fn notify_queue_overload(bot: &Arc<ZaloBot>, job: Job, capacity: usize) {
    if !should_notify_queue_overload(&job.thread_id, Instant::now()) {
        return;
    }
    let bot = bot.clone();
    tokio::spawn(async move {
        let body = format!(
            "⚠️ Hàng đợi nhóm đang đầy ({capacity} tin chờ). Tin nhắn này chưa được xử lý; vui lòng gửi lại sau."
        );
        let (message, mentions) = if job.is_group {
            let name = job
                .sender_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&job.uid_from);
            let tag = format!("@{name}");
            (
                format!("{tag}\nJOHNTRAN\n{body}"),
                vec![SendMention {
                    uid: job.uid_from.clone(),
                    pos: 0,
                    len: tag.encode_utf16().count() as i64,
                }],
            )
        } else {
            (format!("JOHNTRAN\n{body}"), Vec::new())
        };
        let send = async {
            if job.is_group {
                bot.send_message_with_mentions_track(
                    &job.thread_id,
                    &message,
                    &mentions,
                    true,
                )
                .await
            } else {
                bot.send_message_track(&job.thread_id, &message, false)
                    .await
            }
        };
        match tokio::time::timeout(OVERLOAD_NOTICE_TIMEOUT, send).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => tracing::debug!(
                target: "latency",
                thread = %job.thread_id,
                "queue overload notice failed: {error}"
            ),
            Err(_) => tracing::debug!(
                target: "latency",
                thread = %job.thread_id,
                "queue overload notice timeout"
            ),
        }
    });
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

struct Job {
    thread_id: String,
    is_group: bool,
    /// Snapshot bot_enabled từ SettingsCache lúc ingest, tránh store lookup
    /// lần nữa khi Job chờ trong FIFO game.
    bot_enabled: bool,
    uid_from: String,
    sender_name: Option<String>,
    text_trim: String,
    event_fields: EventFields,
    msg_id: Option<String>,
    cli_msg_id: Option<String>,
    /// Unix ms lúc Zalo tạo tin nhắn (`data.ts`, 0 = không rõ) — dùng
    /// cho log latency để hiện giờ VN của TIN NHẮN (không phải giờ
    /// nhận/xử lý xong). Đặt lúc tạo Job trong ingest.
    msg_ts_ms: u64,
    /// Tuổi tin lúc bot nhận (`now_ms - msg_ts_ms`, ms) — chặng
    /// "recv" của pipeline timing (Zalo gửi chậm vs bot xử lý chậm).
    /// Tính 1 lần lúc tạo Job (ingest đã có `now_ms` + `msg_ts_ms`
    /// sẵn); 0 = không rõ. `record_message_delivery_age` vẫn ghi
    /// aggregate riêng như cũ.
    delivery_age_ms: u64,
    received: Instant,
    /// Lúc worker nhóm lấy job ra khỏi hàng đợi — để tách ms chờ hàng
    /// đợi (queue_ms) khỏi ms chạy lệnh + gửi trong log latency.
    dequeued_at: Instant,
}

/// Báo lỗi gửi file về nhóm (best-effort, 30s) thay vì chỉ ghi log:
/// caption có thể đã hiện trên Zalo trước khi upload rớt (tin nhắn
/// được tạo rồi mới upload file) nên nhóm cần một câu giải thích,
/// không thì nhìn như bot im lặng. Bản thân câu báo lỗi mà lỗi
/// cũng chỉ ghi log, không đệ quy báo nữa.
async fn report_attach_failure(
    bot: &ZaloBot,
    panel: &panel::PanelState,
    job: &Job,
    detail: &str,
) {
    let msg = format!("❌ Không gửi được file đính kèm: {detail}");
    let r = tokio::time::timeout(
        Duration::from_secs(30),
        bot.send_message_track(&job.thread_id, &msg, job.is_group),
    )
    .await;
    match r {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            println!("[send] báo lỗi gửi file cũng thất bại: {e}");
            panel.note_send_error();
        }
        Err(_) => {
            println!("[send] báo lỗi gửi file cũng thất bại: quá 30 giây");
            panel.note_send_error();
        }
    }
}

/// Gắn tag @tên người gọi cho 1 Reply (quy tắc tag 2026-11-27: mọi câu
/// trả lời của mọi lệnh đều @mention người gọi bằng mention thật qua API,
/// không chỉ gõ chữ @Tên) + chữ JOHNTRAN đứng ngay dưới tag (quyết định
/// 2026-11-27 ~19:00: "@Tên\nJOHNTRAN\n<nội dung>"). Dùng ở cả 3 điểm gửi
/// (đường lệnh, music-nav, tin thường) để không sót đường nào — thay cho
/// khối inline chỉ xử lý đường lệnh ở head (99441b4f).
/// - Text/Attachment: prepend `"@Tên\nJOHNTRAN\n"`, mention pos 0.
/// - TextWithMentions/AttachmentWithMentions: đã có uid người gọi thì giữ
///   nguyên, chỉ chèn JOHNTRAN dưới dòng tag nếu chưa có; chưa có thì
///   prepend tag + JOHNTRAN và DỜI các mention cũ theo độ dài UTF-16
///   của `"@Tên\nJOHNTRAN\n"` — giữ đúng span mention người đến lượt
///   (/tlmn) và người được hôn (/hon).
/// - Voice: điền mentions (text rỗng → text = tag + JOHNTRAN, như caption
///   rỗng của Attachment ở head); file voice tự nó không mang mention.
/// - StyledText: điền mentions (gửi styled kèm mention, xem send_reply).
/// - Attachments: điền mentions (caption file đầu mang tag thật).
/// - None: giữ nguyên. Text rỗng: giữ nguyên (không có gì để tag).
/// `display_name` rỗng thì dùng uid làm tên hiển thị (mention vẫn thật
/// vì uid mới là thứ Zalo cần; tên chỉ là chữ hiển thị).
fn tag_caller_reply(reply: Reply, uid_from: &str, display_name: &str) -> Reply {
    let name = if display_name.trim().is_empty() {
        uid_from
    } else {
        display_name.trim()
    };
    let tag = format!("@{name}");
    let tag_len = tag.encode_utf16().count() as i64;
    let caller = SendMention {
        uid: uid_from.to_string(),
        pos: 0,
        len: tag_len,
    };
    // Chèn "JOHNTRAN" ngay dưới dòng tag đầu ("@Tên\nJOHNTRAN\n...").
    // Idempotent: dòng 2 đã là JOHNTRAN, hoặc text không bắt đầu bằng
    // tag thì trả None. Chỉ chèn khi dòng đầu đúng là tag người gọi.
    fn insert_johntran(text: &str, tag: &str) -> Option<String> {
        if !text.starts_with(tag) {
            return None;
        }
        let mut lines = text.splitn(2, '\n');
        let first = lines.next().unwrap_or("");
        match lines.next() {
            Some(r) if r == "JOHNTRAN" || r.starts_with("JOHNTRAN\n") => None,
            Some(r) => Some(format!("{first}\nJOHNTRAN\n{r}")),
            None => Some(format!("{text}\nJOHNTRAN")),
        }
    }
    // Đảm bảo JOHNTRAN đã nằm dưới dòng tag; mention bắt đầu từ sau
    // dòng đầu thì dời +9 ("JOHNTRAN\n", đơn vị UTF-16), mention
    // trong dòng đầu không đổi.
    fn ensure_johntran(
        text: String,
        mut mentions: Vec<SendMention>,
        tag: &str,
    ) -> (String, Vec<SendMention>) {
        let Some(new_text) = insert_johntran(&text, tag) else {
            return (text, mentions);
        };
        let first_len = text
            .lines()
            .next()
            .map(|l| l.encode_utf16().count())
            .unwrap_or(0) as i64;
        let at = first_len + 1; // vị trí chèn: ngay sau "\n" dòng đầu
        for m in mentions.iter_mut() {
            if m.pos >= at {
                m.pos += 9; // "JOHNTRAN\n"
            }
        }
        (new_text, mentions)
    }
    // Prepend tag + JOHNTRAN, thêm mention người gọi, dời các mention cũ.
    fn merge_caller(
        text: String,
        mut mentions: Vec<SendMention>,
        tag: &str,
        tag_len: i64,
        caller: SendMention,
        uid_from: &str,
    ) -> (String, Vec<SendMention>) {
        if mentions.iter().any(|m| m.uid == uid_from) {
            return ensure_johntran(text, mentions, tag);
        }
        if text.starts_with(tag) {
            // Text đã có "@Tên" ở đầu nhưng thiếu mention thật (trạng thái
            // lệch) — chỉ thêm mention đúng span, không prepend nữa.
            mentions.insert(0, caller);
            return ensure_johntran(text, mentions, tag);
        }
        let shift = tag_len + 10; // "@Tên" + "\nJOHNTRAN\n", đơn vị UTF-16
        for m in mentions.iter_mut() {
            m.pos += shift;
        }
        mentions.insert(0, caller);
        (format!("{tag}\nJOHNTRAN\n{text}"), mentions)
    }
    match reply {
        Reply::None => Reply::None,
        Reply::Text(msg) => {
            if msg.trim().is_empty() {
                Reply::Text(msg)
            } else if msg.starts_with(&tag) {
                Reply::Text(insert_johntran(&msg, &tag).unwrap_or(msg))
            } else {
                Reply::TextWithMentions {
                    text: format!("{tag}\nJOHNTRAN\n{msg}"),
                    mentions: vec![caller],
                }
            }
        }
        Reply::Attachment { text, file } => {
            if text.starts_with(&tag) {
                Reply::Attachment {
                    text: insert_johntran(&text, &tag).unwrap_or(text),
                    file,
                }
            } else {
                let tagged = if text.trim().is_empty() {
                    format!("{tag}\nJOHNTRAN")
                } else {
                    format!("{tag}\nJOHNTRAN\n{text}")
                };
                Reply::AttachmentWithMentions {
                    text: tagged,
                    file,
                    mentions: vec![caller],
                }
            }
        }
        Reply::TextWithMentions { text, mentions } => {
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller, uid_from);
            Reply::TextWithMentions { text, mentions }
        }
        Reply::AttachmentWithMentions { text, file, mentions } => {
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller, uid_from);
            Reply::AttachmentWithMentions { text, file, mentions }
        }
        Reply::AttachmentWithFollowupText {
            text,
            file,
            mentions,
            followup,
            followup_mentions,
        } => {
            // Caption card tag như Attachment; tin link đã có sẵn dòng
            // "@Tên\nJOHNTRAN" nên merge_caller chỉ gắn mention thật
            // (không prepend thêm tag mới).
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller.clone(), uid_from);
            let (followup, followup_mentions) = merge_caller(
                followup,
                followup_mentions,
                &tag,
                tag_len,
                caller,
                uid_from,
            );
            Reply::AttachmentWithFollowupText {
                text,
                file,
                mentions,
                followup,
                followup_mentions,
            }
        }
        Reply::AttachmentWithFollowupAttachment {
            text,
            file,
            mentions,
            followup_text,
            followup_file,
            followup_mentions,
        } => {
            // Bare prefix: stk riêng (tin 1) + thẻ hướng dẫn (tin 2) —
            // tag người gọi lên CẢ 2 tin như AttachmentWithFollowupText.
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller.clone(), uid_from);
            let (followup_text, followup_mentions) = merge_caller(
                followup_text,
                followup_mentions,
                &tag,
                tag_len,
                caller,
                uid_from,
            );
            Reply::AttachmentWithFollowupAttachment {
                text,
                file,
                mentions,
                followup_text,
                followup_file,
                followup_mentions,
            }
        }
        Reply::AttachmentRecall { text, file, recall_secs } => {
            // tb 1 của /style: thẻ tự hủy — tag như Attachment, giữ số
            // giây để listen.rs hẹn thu hồi sau khi gửi.
            if text.starts_with(&tag) {
                Reply::AttachmentRecall {
                    text: insert_johntran(&text, &tag).unwrap_or(text),
                    file,
                    recall_secs,
                }
            } else {
                let tagged = if text.trim().is_empty() {
                    format!("{tag}\nJOHNTRAN")
                } else {
                    format!("{tag}\nJOHNTRAN\n{text}")
                };
                Reply::AttachmentWithMentionsRecall {
                    text: tagged,
                    file,
                    mentions: vec![caller],
                    recall_secs,
                }
            }
        }
        Reply::AttachmentWithMentionsRecall {
            text,
            file,
            mentions,
            recall_secs,
        } => {
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller, uid_from);
            Reply::AttachmentWithMentionsRecall { text, file, mentions, recall_secs }
        }
        Reply::Voice { text, file, mentions } => {
            if text.trim().is_empty() && !mentions.iter().any(|m| m.uid == uid_from) {
                // /getvoice: text rỗng → chỉ gửi tin tag trần rồi voice
                // note (như caption rỗng của Attachment ở head).
                let mut mentions = mentions;
                mentions.insert(0, caller);
                Reply::Voice {
                    text: format!("{tag}\nJOHNTRAN"),
                    file,
                    mentions,
                }
            } else {
                let (text, mentions) =
                    merge_caller(text, mentions, &tag, tag_len, caller, uid_from);
                Reply::Voice { text, file, mentions }
            }
        }
        Reply::StyledText { text, mentions } => {
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller, uid_from);
            Reply::StyledText { text, mentions }
        }
        Reply::Attachments { text, files, mentions } => {
            let (text, mentions) =
                merge_caller(text, mentions, &tag, tag_len, caller, uid_from);
            Reply::Attachments { text, files, mentions }
        }
    }
}
/// Gửi 1 tin text đứng riêng (thử styled màu ngẫu nhiên trước, Zalo
/// từ chối thì fallback text thường kèm mention — đúng hành vi arm
/// `StyledText` cũ).
/// Trả (gửi_ok, id đã gửi, mốc ms từ lúc nhận lệnh tới khi text gửi
/// xong — `None` khi gửi lỗi).
async fn send_text_only(
    bot: &ZaloBot,
    panel: &panel::PanelState,
    job: &Job,
    text: &str,
    mentions: &[SendMention],
) -> (bool, Option<(i64, i64)>, Option<u64>) {
    // Gửi styled kèm mention người gọi (đã gắn ở tag_caller_reply);
    // Zalo từ chối (styled + mention chưa hỗ trợ) thì fallback
    // text thường NHƯNG vẫn kèm mention thật, không mất tag.
    // ROOT CAUSE lỗi live 2026-12-03 14:42 ("[send] styled text
    // bị từ chối (timeout 30s)"): cờ AtomicBool cũ TẮT VĨNH VIỄN
    // sau đúng 1 lần lỗi — kể cả timeout nhất thời do mạng/Zalo
    // chậm — nên từ đó mọi text riêng đều gửi thường, user không
    // bao giờ thấy màu random nữa cho tới khi restart bot. Sửa:
    // chỉ cấm tạm (cooldown) rồi tự thử lại — lỗi server rõ ràng
    // cấm 5 phút, timeout nhất thời chỉ cấm 10 giây. Timeout lần
    // thử styled cũng rút 30s → 5s để fallback nhanh (tiêu chí
    // reply <1s: lần gửi styled bình thường về trong <1s, chỉ
    // khi Zalo treo mới chạm trần 5s này).
    // Hằng số (ms): cấm 5 phút khi server từ chối, 10 giây khi timeout.
    const STYLED_REJECT_COOLDOWN_MS: u64 = 5 * 60 * 1000;
    const STYLED_TIMEOUT_COOLDOWN_MS: u64 = 10 * 1000;
    static STYLED_WITH_MENTIONS_DISABLED_UNTIL_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static STYLED_PLAIN_DISABLED_UNTIL_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let now_ms = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    };
    let disabled_until = if mentions.is_empty() {
        &STYLED_PLAIN_DISABLED_UNTIL_MS
    } else {
        &STYLED_WITH_MENTIONS_DISABLED_UNTIL_MS
    };
    let try_styled =
        now_ms() >= disabled_until.load(std::sync::atomic::Ordering::Relaxed);
    let styled = if try_styled {
        Some(
            tokio::time::timeout(
                Duration::from_secs(5),
                api_timed(
                    "sendStyledMessage",
                    bot.send_styled_message_with_mentions_track(
                        &job.thread_id,
                        text,
                        mentions,
                        job.is_group,
                    ),
                ),
            )
            .await,
        )
    } else {
        None
    };
    match styled {
        Some(Ok(Ok(ids))) => (
            true,
            Some(ids),
            Some(job.received.elapsed().as_millis() as u64),
        ),
        styled_err => {
            if let Some(ref err_res) = styled_err {
                let reason = match err_res {
                    Ok(Err(e)) => {
                        // Server từ chối rõ ràng: cấm tạm 5 phút
                        // rồi tự thử lại (không tắt vĩnh viễn).
                        disabled_until.store(
                            now_ms().saturating_add(STYLED_REJECT_COOLDOWN_MS),
                            std::sync::atomic::Ordering::Relaxed,
                        );
                        e.as_str()
                    }
                    // Timeout là nhất thời (mạng/Zalo chậm), KHÔNG
                    // phải bằng chứng styled không hỗ trợ: chỉ cấm
                    // 10 giây để khỏi dồn lệnh khi server đang chậm.
                    Err(_) => {
                        disabled_until.store(
                            now_ms().saturating_add(STYLED_TIMEOUT_COOLDOWN_MS),
                            std::sync::atomic::Ordering::Relaxed,
                        );
                        "timeout 5s"
                    }
                    Ok(Ok(_)) => "",
                };
                eprintln!(
                    "[send] styled text bị từ chối ({reason}), fallback text thường"
                );
                commands::daily_log::append_daily_log(&format!(
                    "{} [send] styled text fallback: {}",
                    vietnam_time_hms_now(),
                    reason
                ));
            }
            let r = tokio::time::timeout(
                Duration::from_secs(30),
                api_timed(
                    "sendMessageWithMentions",
                    bot.send_message_with_mentions_track(
                        &job.thread_id,
                        text,
                        mentions,
                        job.is_group,
                    ),
                ),
            )
            .await;
            match r {
                Ok(Ok(ids)) => (
                    true,
                    Some(ids),
                    Some(job.received.elapsed().as_millis() as u64),
                ),
                Ok(Err(e)) => {
                    println!("[send] lỗi: {e}");
                    panel.note_send_error();
                    (false, None, None)
                }
                Err(_) => {
                    println!("[send] lỗi: gửi text quá 30 giây");
                    panel.note_send_error();
                    (false, None, None)
                }
            }
        }
    }
}

/// Gửi 1 file ảnh kèm caption (dùng chung cho Attachment /
/// AttachmentWithMentions / AttachmentRecall /
/// AttachmentWithMentionsRecall):
/// Lấy (msg_id, cli_msg_id) từ kết quả `send_gif` (Value dạng
/// `{"msgId": ..., "cliMsgId": ...}`): mỗi field chấp nhận số
/// nguyên hoặc chuỗi số. Trả None khi thiếu/sai kiểu — caller
/// coi như gửi ok nhưng không có id để hẹn thu hồi.
fn gif_reply_ids(v: &Value) -> Option<(i64, i64)> {
    fn as_i64(v: &Value) -> Option<i64> {
        match v {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    }
    let msg = as_i64(v.get("msgId")?)?;
    let cli = as_i64(v.get("cliMsgId")?)?;
    Some((msg, cli))
}

/// Gửi 1 card trong DUY NHẤT 1 tin nhắn (khôi phục format bot JS cũ,
/// user chốt 2026-12-05): ảnh card nằm trên, caption ĐẦY ĐỦ
/// (`@Tên\nJOHNTRAN\n<nội dung>`, mention thật) nằm dưới trong cùng
/// tin — qua `send_media_file_track` (upload `photo_original` +
/// tin ảnh kèm caption, đúng đường ảnh /stk chạy tốt live).
/// KHÔNG còn text-first: không tách caption gửi text riêng trước,
/// không còn tin text + tin file riêng. Hệ quả: tin đầu tiên tới
/// khi card render + upload xong (0.3–5.4s phía server), <1s KHÔNG
/// còn là mục tiêu cho tin đầu tiên.
/// Trả (gửi_ok, id tin CARD duy nhất đã gửi, mốc tin đầu = lúc card
/// gửi xong — card chính là tin đầu tiên).
/// Recall arm trên id tin card duy nhất này.
async fn send_single_attachment(
    bot: &ZaloBot,
    panel: &panel::PanelState,
    job: &Job,
    log_group_name: &str,
    text: &str,
    file: &std::path::Path,
    mentions: &[SendMention],
) -> (bool, Option<(i64, i64)>, Option<u64>) {
    let path = file.to_string_lossy().to_string();
    let r = tokio::time::timeout(
        ATTACH_SEND_TIMEOUT,
        api_timed(
            "sendMediaFile",
            bot.send_media_file_track(
                &job.thread_id,
                &path,
                text,
                mentions,
                job.is_group,
                Some(log_group_name),
            ),
        ),
    )
    .await;
    match r {
        Ok(Ok(ids)) => (
            true,
            Some(ids),
            Some(job.received.elapsed().as_millis() as u64),
        ),
        Ok(Err(e)) => {
            println!("[send] gửi card (ảnh + caption) lỗi: {e}");
            panel.note_send_error();
            shared_metrics().record_error();
            report_attach_failure(bot, panel, job, &e).await;
            (false, None, None)
        }
        Err(_) => {
            println!("[send] gửi card (ảnh + caption) lỗi: quá 150 giây");
            panel.note_send_error();
            shared_metrics().record_error();
            report_attach_failure(
                bot,
                panel,
                job,
                "quá thời gian chờ tải lên (150 giây), thử lại sau nhé",
            )
            .await;
            (false, None, None)
        }
    }
}

/// Gửi 1 Reply của router về đúng nhóm (dùng chung cho đường lệnh chạy
/// trong task con và đường tin thường chạy nối tiếp trong worker).
/// Trả về (gửi_ok, id đã gửi): id để hẹn tự thu hồi tin bot (tính năng
/// nhánh) — dùng bản `_track` để lấy (msg_id, cli_msg_id).
/// Mỗi lần gửi qua API Zalo chặn 30s (file đính kèm chặn 150s —
/// xem ATTACH_SEND_TIMEOUT): kết nối Zalo treo thì task này
/// vẫn thoát (báo lỗi) thay vì kẹt worker nhóm vô hạn.
/// Đo 1 call API Zalo rồi ghi vào `Metrics` (cho `/stats`: mục
/// "THỜI GIAN API ZALO" — khớp JS `trackZaloApiLatency` trong
/// `core/message.js`). Bọc future của call rồi mới đưa vào
/// `tokio::time::timeout` ở ngoài: đo đúng thời gian call, kể cả
/// khi timeout cắt (mẫu đó ghi ~30s/150s, đúng bản chất "call chậm").
async fn api_timed<Fut, T>(method: &'static str, fut: Fut) -> T
where
    Fut: std::future::Future<Output = T>,
{
    let started = Instant::now();
    let out = fut.await;
    shared_metrics()
        .record_api_call(method, started.elapsed().as_secs_f64() * 1000.0);
    out
}

/// Loại trả lời của bot cho log latency (user 2026-11-28: lệnh nào,
/// trả thẻ Canvas hay text, mất bao nhiêu ms): "card" = ảnh thẻ Canvas,
/// "text" = text thường, "voice" = voice note, "không" = không trả lời.
/// Ngưỡng log latency "Phản hồi chậm" (ms) — TÁCH theo loại trả lời
/// (user 07:46, "hết báo chậm oan"). Card cần 2 POST Zalo (upload rồi
/// send) nên ngưỡng 1s chung là sai: text 1000ms, card 2000ms. Voice
/// cũng đi qua upload + send_voice nên tính ngưỡng card.
const SLOW_TEXT_MS: u64 = 1000;
const SLOW_CARD_MS: u64 = 2000;

fn reply_kind(reply: &Reply) -> &'static str {
    match reply {
        Reply::Attachment { .. }
        | Reply::AttachmentWithMentions { .. }
        | Reply::Attachments { .. }
        | Reply::AttachmentRecall { .. }
        | Reply::AttachmentWithMentionsRecall { .. }
        | Reply::AttachmentWithFollowupAttachment { .. }
        | Reply::AttachmentWithFollowupText { .. } => "card",
        Reply::Voice { .. } => "voice",
        Reply::Text(_)
        | Reply::TextWithMentions { .. }
        | Reply::StyledText { .. } => "text",
        Reply::None => "không",
    }
}

/// Gửi 1 Reply của router về đúng nhóm (dùng chung cho đường lệnh chạy
/// trong task con và đường tin thường chạy nối tiếp trong worker).
/// Trả về (gửi_ok, id đã gửi, mốc tin đầu ms): id để hẹn tự thu
/// hồi tin bot (tính năng nhánh) — dùng bản `_track` để lấy
/// (msg_id, cli_msg_id) — LUÔN là id tin CARD duy nhất khi reply
/// là card (1 tin ảnh + caption đầy đủ, không còn tin text đi
/// trước — xem `send_single_attachment`); mốc tin đầu (ms từ lúc
/// nhận lệnh) = lúc tin đầu tiên gửi xong — card thì bằng lúc card
/// gửi xong, `None` khi không gửi gì (Reply::None).
/// Mỗi lần gửi qua API Zalo chặn 30s (file đính kèm chặn 150s —
/// xem ATTACH_SEND_TIMEOUT): kết nối Zalo treo thì task này
/// vẫn thoát (báo lỗi) thay vì kẹt worker nhóm vô hạn.
/// Đo 1 call API Zalo rồi ghi vào `Metrics` (cho `/stats`: mục
/// "THỜI GIAN API ZALO" — khớp JS `trackZaloApiLatency` trong
/// `core/message.js`). Bọc future của call rồi mới đưa vào
/// `tokio::time::timeout` ở ngoài: đo đúng thời gian call, kể cả
/// khi timeout cắt (mẫu đó ghi ~30s/150s, đúng bản chất "call chậm").
/// `dispatch`: breakdown route/handler/render của lệnh này (router trả
/// qua slot của `handle_command_timed`); `None` cho đường tin thường/
/// báo bận (không có dispatch). Khi có dispatch và reply thật sự được
/// gửi (không phải `Reply::None`), hàm ghi 1 dòng `[timing]` + 1 mẫu
/// pipeline đầy đủ vào `Metrics` (cho `/jobs`) — xem cuối hàm.
async fn send_reply(
    bot: &ZaloBot,
    panel: &panel::PanelState,
    router: &Router,
    job: &Job,
    reply: Reply,
    dispatch: Option<router::DispatchTiming>,
) -> (bool, Option<(i64, i64)>, Option<u64>) {
    let send_started = Instant::now();
    // Upload tách riêng (chỉ đường voice mới có: `send_voice_file`
    // upload rồi mới send; card đi chung 1 call upstream nên giữ 0 —
    // xem `PipelineTiming::upload_ms`).
    let mut send_upload_ms: u64 = 0;
    // Mốc tin đầu tiên tới tay user (ms từ lúc nhận lệnh) do
    // `match reply` dưới đây trả về cùng (gửi_ok, id đã gửi):
    // card thì chính tin card duy nhất (ảnh + caption đầy đủ),
    // text thường thì chính tin đó; `None` = không gửi gì
    // (Reply::None).
    // Chữ riêng random màu (user chốt 08:41: random ở ALL text riêng —
    // port tập trung kiểu wrapApi của JS): mọi text đứng riêng đều thử
    // gửi styled (màu ngẫu nhiên 1 trong 7 màu đậm) trước; `send_text_only`
    // fallback text thường khi Zalo từ chối nên tin vẫn tới nơi.
    let reply = match reply {
        Reply::Text(msg) => Reply::StyledText {
            text: msg,
            mentions: vec![],
        },
        Reply::TextWithMentions { text, mentions } => Reply::StyledText { text, mentions },
        other => other,
    };
    // Entry card game + tin link riêng (§2c) và bare prefix (stk + thẻ
    // hướng dẫn): tách followup ra trước để match gửi bên dưới dùng lại
    // arm AttachmentWithMentions; followup gửi SAU khi tin đầu đã gửi
    // xong (xem cuối hàm).
    enum Followup {
        Text(String, Vec<SendMention>),
        Attachment(String, std::path::PathBuf, Vec<SendMention>),
    }
    let (reply, followup) = match reply {
        Reply::AttachmentWithFollowupText {
            text,
            file,
            mentions,
            followup,
            followup_mentions,
        } => (
            Reply::AttachmentWithMentions { text, file, mentions },
            Some(Followup::Text(followup, followup_mentions)),
        ),
        Reply::AttachmentWithFollowupAttachment {
            text,
            file,
            mentions,
            followup_text,
            followup_file,
            followup_mentions,
        } => (
            Reply::AttachmentWithMentions { text, file, mentions },
            Some(Followup::Attachment(
                followup_text,
                followup_file,
                followup_mentions,
            )),
        ),
        other => (other, None),
    };
    // Context chi tiết cho log latency + [send-attach]: tên người gửi đã
    // có trong job, tên nhóm resolve cache-only (anti đã seed từ tin nhắn
    // — xem `seed_group_info` trong `enforce_anti`). Miss → fallback ID số.
    let log_sender = job
        .sender_name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| job.uid_from.clone());
    let log_group_name = router
        .cached_group_name(&job.thread_id)
        .await
        .unwrap_or_else(|| job.thread_id.clone());
    // Loại trả lời (card/text/voice/không) — tính TRƯỚC khi `match reply`
    // move reply đi (dùng cho log latency ở cuối hàm).
    let log_reply_kind = reply_kind(&reply);
    // Card (kèm voice — cũng upload rồi gửi) dùng ngưỡng 2s, text 1s.
    let is_card = matches!(
        reply,
        Reply::Attachment { .. }
            | Reply::AttachmentWithMentions { .. }
            | Reply::Attachments { .. }
            | Reply::AttachmentRecall { .. }
            | Reply::AttachmentWithMentionsRecall { .. }
            | Reply::AttachmentWithFollowupAttachment { .. }
            | Reply::AttachmentWithFollowupText { .. }
            | Reply::Voice { .. }
    );
    let log_content = commands::syscmds::log_snippet(&job.text_trim);
    let (send_ok, sent_ids, first_text_ms) = match reply {
        Reply::None => (true, None, None),
        // Không tới được: Text/TextWithMentions đã map sang StyledText ở
        // trên (giữ arm để match exhaustive — compiler không suy ra được).
        Reply::Text(_) | Reply::TextWithMentions { .. } => {
            unreachable!("text rieng da map sang StyledText")
        }
        // Chữ riêng (mọi text đứng riêng, không chỉ fallback render lỗi):
        // gửi qua textProperties với 1 màu ngẫu nhiên trong 7 màu đậm
        // (dạng chuỗi đã chứng minh live qua /stk SUCCESS); Zalo từ chối
        // thì fallback sang gửi text thường ngay trong `send_text_only`,
        // tin vẫn tới nơi.
        Reply::StyledText { text, mentions } => {
            send_text_only(bot, panel, job, &text, &mentions).await
        }

        Reply::Attachment { text, file } => {
            // 1 tin duy nhất: ảnh card + caption đầy đủ trong cùng tin
            // (xem `send_single_attachment`).
            send_single_attachment(
                bot,
                panel,
                job,
                &log_group_name,
                &text,
                &file,
                &[],
            )
            .await
        }
        Reply::Attachments {
            text,
            files,
            mentions,
        } => {
            // /tiktok: file đầu (video) kèm caption, các file sau
            // (nhạc gốc) gửi tiếp trong cùng luồng — JS gom cả hai
            // trong 1 tin (`attachments: [video, audio]`), Zalo Rust
            // chỉ nhận 1 file/tin nên gửi nối tiếp. Lỗi file nào thì
            // báo rõ tên file đó về nhóm, không lặng im; file còn
            // lại vẫn gửi tiếp. Trả id tin đầu (có caption) để hẹn
            // tự thu hồi như Attachment thường.
            if files.is_empty() {
                // Không có file: text chính là reply (đi qua đường
                // styled như StyledText, mốc tin đầu = lúc gửi xong).
                let (ok, ids, ms) =
                    send_text_only(bot, panel, job, &text, &mentions).await;
                if !ok {
                    shared_metrics().record_error();
                }
                (ok, ids, ms)
            } else {
                // 1 tin duy nhất cho file đầu (như Attachment đơn):
                // file đầu mang caption ĐẦY ĐỦ + mention thật trong
                // cùng tin; các file sau như cũ (caption rỗng).
                // Không còn text-first — xem `send_single_attachment`.
                let mut first_text_ms = None;
                let mut first_ids = None;
                let mut all_ok = true;
                for (i, file) in files.iter().enumerate() {
                    let path = file.to_string_lossy().to_string();
                    let fname = file
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.clone());
                    // Chỉ file đầu mang caption đầy đủ; file sau gửi
                    // kèm caption rỗng (đường media cũng dùng "").
                    let caption = if i == 0 { text.as_str() } else { "" };
                    // Chỉ file đầu mang mention người gọi (đã gắn ở
                    // tag_caller_reply); file sau không tag lại.
                    let caption_mentions: &[SendMention] =
                        if i == 0 { &mentions } else { &[] };
                    // Định tuyến theo loại file: ảnh tĩnh / video /
                    // audio → media track (ảnh kèm caption trong 1
                    // tin), GIF động → send_gif.
                    let send_one = async {
                        match zalo::media_send_kind(file) {
                            zalo::MediaSendKind::StaticImage => bot
                                .send_media_file_track(
                                    &job.thread_id,
                                    &path,
                                    caption,
                                    caption_mentions,
                                    job.is_group,
                                    Some(log_group_name.as_str()),
                                )
                                .await
                                .map(Some),
                            zalo::MediaSendKind::Gif => match bot
                                .send_gif(&job.thread_id, &path, caption, job.is_group)
                                .await
                            {
                                Ok(v) => Ok(gif_reply_ids(&v)),
                                Err(e) => Err(e),
                            },
                            zalo::MediaSendKind::Media => bot
                                .send_media_file_track(
                                    &job.thread_id,
                                    &path,
                                    caption,
                                    caption_mentions,
                                    job.is_group,
                                    Some(log_group_name.as_str()),
                                )
                                .await
                                .map(Some),
                        }
                    };
                    let r = tokio::time::timeout(ATTACH_SEND_TIMEOUT, send_one).await;
                    match r {
                        Ok(Ok(Some(ids))) => {
                            if i == 0 {
                                first_ids = Some(ids);
                                first_text_ms =
                                    Some(job.received.elapsed().as_millis() as u64);
                            }
                        }
                        Ok(Ok(None)) => {
                            // Gửi ok nhưng server không trả id để hẹn
                            // thu hồi (vd GIF) — không coi là lỗi.
                        }
                        Ok(Err(e)) => {
                            println!("[send] gửi file {fname} lỗi: {e}");
                            panel.note_send_error();
                            shared_metrics().record_error();
                            report_attach_failure(
                                bot,
                                panel,
                                job,
                                &format!("{fname}: {e}"),
                            )
                            .await;
                            all_ok = false;
                        }
                        Err(_) => {
                            println!("[send] gửi file {fname} lỗi: quá 150 giây");
                            panel.note_send_error();
                            shared_metrics().record_error();
                            report_attach_failure(
                                bot,
                                panel,
                                job,
                                &format!(
                                    "{fname}: quá thời gian chờ tải lên (150 giây), thử lại sau nhé"
                                ),
                            )
                            .await;
                            all_ok = false;
                        }
                    }
                }
                (all_ok, first_ids, first_text_ms)
            }
        }
        Reply::AttachmentWithMentions {
            text,
            file,
            mentions,
        } => {
            send_single_attachment(
                bot,
                panel,
                job,
                &log_group_name,
                &text,
                &file,
                &mentions,
            )
            .await
        }
        Reply::AttachmentRecall { text, file, .. } => {
            // Như Attachment, nhưng caller (sau send_reply) hẹn thu hồi
            // sau `recall_secs` giây (tb 1 của /style tự hủy 8s) thay vì
            // auto-recall chung — số giây đọc ở caller, arm này chỉ gửi.
            // Recall arm trên id tin card duy nhất trả về.
            send_single_attachment(
                bot,
                panel,
                job,
                &log_group_name,
                &text,
                &file,
                &[],
            )
            .await
        }
        Reply::AttachmentWithMentionsRecall {
            text,
            file,
            mentions,
            ..
        } => {
            // Như AttachmentWithMentions, nhưng caller hẹn thu hồi sau
            // `recall_secs` giây (tb 1 của /style tự hủy 8s).
            send_single_attachment(
                bot,
                panel,
                job,
                &log_group_name,
                &text,
                &file,
                &mentions,
            )
            .await
        }
        Reply::Voice { text, file, mentions } => {
            // Voice note: text gửi trước kèm mention người gọi (đã gắn ở
            // tag_caller_reply), file .aac đi qua upload + send_voice
            // (không gửi như file đính kèm). Upload đo tách riêng cho
            // pipeline timing (đường duy nhất tách được upload khỏi send).
            // Voice note: text đã đi trước kèm mention người gọi
            // (send_voice_file gửi text trước rồi mới upload voice),
            // nên mốc tin đầu ghi ở đây luôn.
            let (ok, upload_ms, text_ms) = send_voice_file(
                bot,
                panel,
                &job.thread_id,
                job.is_group,
                &text,
                &mentions,
                &file.to_string_lossy(),
                job.received,
            )
            .await;
            send_upload_ms = upload_ms;
            (ok, None, text_ms)
        }
        // Không tới được: followup đã tách ra trước match (xem đầu hàm).
        Reply::AttachmentWithFollowupText { .. } => {
            unreachable!("followup da tach ra truoc match")
        }
        Reply::AttachmentWithFollowupAttachment { .. } => {
            unreachable!("followup da tach ra truoc match")
        }
    };
    // Followup riêng: chỉ gửi khi tin đầu đã gửi xong (card trước,
    // followup sau). Text thì gửi tin nhắn thường; attachment (thẻ
    // hướng dẫn của bare prefix) thì gửi như 1 card độc lập (ảnh +
    // caption trong 1 tin). Lỗi/timeout thì log, không làm hỏng kết
    // quả tin đầu.
    if let Some(followup) = followup {
        if send_ok {
            match followup {
                Followup::Text(followup, followup_mentions) => {
                    let r = tokio::time::timeout(
                        Duration::from_secs(30),
                        api_timed(
                            "sendMessageWithMentions",
                            bot.send_message_with_mentions_track(
                                &job.thread_id,
                                &followup,
                                &followup_mentions,
                                job.is_group,
                            ),
                        ),
                    )
                    .await;
                    match r {
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => {
                            println!("[send] gui tin link game loi: {e}");
                            panel.note_send_error();
                        }
                        Err(_) => {
                            println!("[send] gui tin link game loi: qua 30 giay");
                            panel.note_send_error();
                        }
                    }
                }
                Followup::Attachment(followup_text, followup_file, followup_mentions) => {
                    let (ok, _, _) = send_single_attachment(
                        bot,
                        panel,
                        job,
                        &log_group_name,
                        &followup_text,
                        &followup_file,
                        &followup_mentions,
                    )
                    .await;
                    if !ok {
                        println!("[send] gui the huong dan bare prefix loi");
                    }
                }
            }
        }
    }
    // Tách latency thành 3 phần để lần sau soi được đúng khâu chậm:
    // queue_ms (chờ hàng đợi worker nhóm) + handle_ms (chạy lệnh, đã có
    // log [slow] riêng của router) + send_ms (gửi qua API Zalo).
    let ms = job.received.elapsed().as_millis() as u64;
    let queue_ms = job
        .dequeued_at
        .duration_since(job.received)
        .as_millis() as u64;
    let send_ms = send_started.elapsed().as_millis() as u64;
    let cmd = job
        .text_trim
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    // Giờ VN của TIN NHẮN (`data.ts` lúc tạo Job); 0 = không rõ → giờ hiện tại.
    let log_time_hms = if job.msg_ts_ms > 0 {
        vietnam_time_hms_from_unix(job.msg_ts_ms / 1000)
    } else {
        vietnam_time_hms_now()
    };
    // Dòng file log ngày (terminal vẫn in qua tracing như cũ) — cùng
    // field với 2 nhánh dưới, chỉ khác nhãn chậm/nhanh.
    let file_line = |slow: bool| {
        format!(
            "{} [latency] {} thread={} group_name=\"{}\" sender=\"{}\" cmd={} tra_loi={} ms={} queue_ms={} send_ms={} noi_dung=\"{}\"",
            log_time_hms,
            if slow { "Phản hồi chậm" } else { "Phản hồi" },
            job.thread_id,
            log_group_name,
            log_sender,
            cmd,
            log_reply_kind,
            ms,
            queue_ms,
            send_ms,
            log_content
        )
    };
    // Ngưỡng chậm tách theo loại trả lời: card 2s, text 1s.
    let slow_ms = if is_card { SLOW_CARD_MS } else { SLOW_TEXT_MS };
    if ms > slow_ms {
        tracing::warn!(
            target: "latency",
            thread = %job.thread_id,
            group_name = %log_group_name,
            sender = %log_sender,
            time = %log_time_hms,
            is_group = job.is_group,
            ms,
            queue_ms,
            send_ms,
            cmd = %cmd,
            tra_loi = %log_reply_kind,
            noi_dung = %log_content,
            "Phản hồi chậm"
        );
        commands::daily_log::append_daily_log(&file_line(true));
    } else {
        tracing::debug!(
            target: "latency",
            thread = %job.thread_id,
            group_name = %log_group_name,
            sender = %log_sender,
            time = %log_time_hms,
            is_group = job.is_group,
            ms,
            queue_ms,
            send_ms,
            cmd = %cmd,
            tra_loi = %log_reply_kind,
            noi_dung = %log_content,
            "Phản hồi"
        );
        commands::daily_log::append_daily_log(&file_line(false));
    }
    // Breakdown pipeline đầy đủ của 1 lệnh (1 dòng log + 1 mẫu cho
    // `/jobs`): chỉ khi có dispatch từ router (đường lệnh) VÀ reply
    // thật sự được gửi (không phải `Reply::None` — lúc đó không có
    // "gửi xong" để đo). Các chặng:
    // recv = tuổi tin lúc nhận (job.delivery_age_ms); queue = chờ
    // hàng đợi worker; route/handler/render = router trả qua slot;
    // send = gửi qua API Zalo (card: gồm cả upload trong cùng call
    // upstream — xem `PipelineTiming::upload_ms`); upload tách riêng
    // chỉ có ở đường voice (`send_upload_ms`), còn lại in "-".
    // total = nhận tin → gửi xong. Không đổi reply/behavior — chỉ
    // thêm đo lường (1 lock Mutex ngắn + 1 dòng log mỗi lệnh).
    if let Some(d) = dispatch {
        if log_reply_kind != "không" {
            let timing = commands::metrics::PipelineTiming {
                recv_ms: job.delivery_age_ms,
                queue_ms,
                route_ms: d.route_ms,
                handler_ms: d.handler_ms,
                render_ms: d.render_ms,
                upload_ms: send_upload_ms,
                send_ms,
                first_text_ms: first_text_ms.unwrap_or(0),
                total_ms: ms,
            };
            shared_metrics().record_pipeline(&cmd, timing);
            let upload_part = if send_upload_ms > 0 {
                send_upload_ms.to_string()
            } else {
                "-".to_string()
            };
            let first_text_part = first_text_ms
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            println!(
                "[timing] cmd=/{cmd} recv={} queue={queue_ms} route={} handler={} render={} upload={upload_part} send={send_ms} first_text={first_text_part} total={ms}",
                timing.recv_ms, d.route_ms, d.handler_ms, d.render_ms
            );
        }
    }
    (send_ok, sent_ids, first_text_ms)
}

/// Gửi voice note: upload file .aac rồi gửi bằng send_voice (wrapper đã
/// có trong crates/zalo). Được gọi từ arm `Reply::Voice` của `send_reply`
/// (router map `CmdReply::Voice` về `Reply::Voice`). Trả (gửi_ok, ms
/// upload riêng, mốc tin text đi trước) — upload là chặng duy nhất tách
/// được khỏi send (card đi chung 1 call upstream nên không tách).
/// Text kèm voice gửi trước (trong hàm này) nên mốc tin đầu có sẵn ở đây.
async fn send_voice_file(
    bot: &ZaloBot,
    panel: &panel::PanelState,
    thread_id: &str,
    is_group: bool,
    text: &str,
    mentions: &[SendMention],
    aac_path: &str,
    received: Instant,
) -> (bool, u64, Option<u64>) {
    // Mốc tin text kèm voice gửi xong (text đi trước upload voice) —
    // `None` khi text rỗng hoặc gửi text lỗi.
    let mut text_ms: Option<u64> = None;
    if !text.is_empty() {
        // Text kèm voice note gửi dạng mention thật (tag người gọi đã
        // gắn ở tag_caller_reply); mentions rỗng thì gửi như thường.
        let r = tokio::time::timeout(
            Duration::from_secs(30),
            api_timed(
                "sendMessageWithMentions",
                bot.send_message_with_mentions_track(thread_id, text, mentions, is_group),
            ),
        )
        .await;
        match r {
            Ok(Ok(_)) => {
                text_ms = Some(received.elapsed().as_millis() as u64);
            }
            Ok(Err(e)) => {
                println!("[send] lỗi: {e}");
                panel.note_send_error();
            }
            Err(_) => {
                println!("[send] lỗi: gửi text voice quá 30 giây");
                panel.note_send_error();
            }
        }
    }
    // Upload đo tách riêng: `Instant` ở đây đo đúng call upload
    // (gồm cả timeout 60s cắt — mẫu đó ghi ~60s, đúng bản chất).
    let upload_started = Instant::now();
    let upload_result = tokio::time::timeout(
        Duration::from_secs(60),
        api_timed(
            "uploadVoice",
            bot.upload_voice_url(aac_path, thread_id, is_group),
        ),
    )
    .await;
    let upload_ms = upload_started.elapsed().as_millis() as u64;
    match upload_result {
        Ok(Ok(voice_url)) => {
            let r = tokio::time::timeout(
                Duration::from_secs(30),
                api_timed(
                    "sendVoice",
                    bot.send_voice(thread_id, &voice_url, None, is_group),
                ),
            )
            .await;
            match r {
                Ok(Ok(_)) => (true, upload_ms, text_ms),
                Ok(Err(e)) => {
                    println!("[send] gửi voice lỗi: {e}");
                    panel.note_send_error();
                    (false, upload_ms, text_ms)
                }
                Err(_) => {
                    println!("[send] gửi voice lỗi: quá 30 giây");
                    panel.note_send_error();
                    (false, upload_ms, text_ms)
                }
            }
        }
        Ok(Err(e)) => {
            println!("[send] upload voice lỗi: {e}");
            panel.note_send_error();
            (false, upload_ms, text_ms)
        }
        Err(_) => {
            println!("[send] upload voice lỗi: quá 60 giây");
            panel.note_send_error();
            (false, upload_ms, text_ms)
        }
    }

}

/// Text có vẻ bắt đầu bằng prefix lệnh không (ký tự đầu là dấu, không phải
/// chữ/số/khoảng trắng)? Dùng làm lưới an toàn khi prefix cache lỗi thời:
/// tin thường trả None mà text mở đầu bằng dấu thì thử lại đường lệnh.
fn looks_like_prefixed(text: &str) -> bool {
    matches!(text.chars().next(), Some(c) if !c.is_alphanumeric() && !c.is_whitespace())
}

/// Lệnh này có thể đổi thiết lập nhóm trong `GroupSettings` không
/// (`/bot on|off`, hub/toggle anti, `/autokick`)? Sau khi router xử lý
/// xong lệnh đó, worker phải xóa entry `SettingsCache` của nhóm để lần
/// đọc sau thấy cờ mới ngay — nếu không `/bot on` rồi `/antilink on`
/// xong test link liền vẫn im lặng tới 60s (TTL cache) và user tưởng
/// anti "không hoạt động". Chỉ xét tên lệnh (không xét args): xóa cache
/// thừa (vd `/antilink` xem trạng thái) chỉ tốn 1 lần đọc lại store.
fn settings_changing_command(text: &str, prefix: &str) -> bool {
    let Some(rest) = text.strip_prefix(prefix) else {
        return false;
    };
    let name = rest.split_whitespace().next().unwrap_or("").to_lowercase();
    if matches!(
        name.as_str(),
        "bot" | "anti" | "autokick" | "kick" | "tucam" | "setprefix"
    ) {
        return true;
    }
    anti::feature(&name).is_some()
}

/// Số giây tự thu hồi tin bot trả lời (auto-recall chung).
/// Mặc định 60 = tự thu hồi sau 60s như bản JS cũ (user chốt
/// 2026-11-28 ~14:33: sau 60s không thu hồi tin nào là lỗi).
/// Set env `AUTO_RECALL_SECS` hoặc `JT_AUTO_RECALL_SECS=<số giây>`
/// để đổi; set 0 để tắt hẳn.
fn auto_recall_secs() -> u64 {
    parse_auto_recall_secs(
        std::env::var("AUTO_RECALL_SECS")
            .or_else(|_| std::env::var("JT_AUTO_RECALL_SECS"))
            .ok(),
    )
}

/// Parse giá trị env auto-recall: không set → mặc định 60; đã set thì
/// dùng đúng số giây đó (rỗng / không parse được / 0 → 0 = tắt).
fn parse_auto_recall_secs(var: Option<String>) -> u64 {
    match var {
        None => 60,
        Some(v) => v.trim().parse::<u64>().unwrap_or(0),
    }
}

fn schedule_auto_recall(
    bot: &Arc<ZaloBot>,
    thread_id: &str,
    is_group: bool,
    msg_id: i64,
    cli_msg_id: i64,
    cmd_msg_id: Option<String>,
    cmd_cli_msg_id: Option<String>,
) {
    schedule_recall_after(
        bot,
        thread_id,
        is_group,
        msg_id,
        cli_msg_id,
        cmd_msg_id,
        cmd_cli_msg_id,
        auto_recall_secs(),
    );
}

/// Hẹn thu hồi 1 tin bot đã gửi sau `secs` giây (dùng id tin đã gửi).
/// tb 1 của /style gọi với secs = 8 (thẻ RTF tự hủy 8s — user chốt
/// 2026-11-27 ~21:47); auto-recall chung gọi qua `schedule_auto_recall`
/// với số giây từ env `JT_AUTO_RECALL_SECS` (mặc định 60 — tự thu hồi
/// sau 60s như bản JS cũ; set env =0 để tắt).
fn schedule_recall_after(
    bot: &Arc<ZaloBot>,
    thread_id: &str,
    is_group: bool,
    msg_id: i64,
    cli_msg_id: i64,
    cmd_msg_id: Option<String>,
    cmd_cli_msg_id: Option<String>,
    secs: u64,
) {
    if secs == 0 || msg_id <= 0 || cli_msg_id <= 0 {
        return;
    }
    let bot = bot.clone();
    let thread_id = thread_id.to_string();
    let msg_id = msg_id.to_string();
    let cli_id = cli_msg_id.to_string();
    tokio::spawn(async move {
        if secs > 15 {
            tokio::time::sleep(Duration::from_secs(secs - 10)).await;
            fire_reaction(
                &bot,
                "⏰",
                cmd_msg_id.as_deref(),
                cmd_cli_msg_id.as_deref(),
                &thread_id,
                is_group,
            );
            tokio::time::sleep(Duration::from_secs(10)).await;
        } else {
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
        if let Err(e) = bot.undo_message(&thread_id, &cli_id, &msg_id, is_group).await {
            tracing::debug!(target: "recall", thread = %thread_id, "auto-recall lỗi: {e}");
        } else {
            fire_reaction(
                &bot,
                "✅",
                cmd_msg_id.as_deref(),
                cmd_cli_msg_id.as_deref(),
                &thread_id,
                is_group,
            );
        }
    });
}

fn fire_reaction(
    bot: &Arc<ZaloBot>,
    icon: &'static str,
    msg_id: Option<&str>,
    cli_msg_id: Option<&str>,
    thread_id: &str,
    is_group: bool,
) {
    let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) else {
        return;
    };
    if mid.is_empty() || cid.is_empty() {
        return;
    }
    let bot = bot.clone();
    let mid = mid.to_string();
    let cid = cid.to_string();
    let tid = thread_id.to_string();
    tokio::spawn(async move {
        let _ = api_timed(
            "addReaction",
            bot.add_reaction(icon, &mid, &cid, &tid, is_group),
        )
        .await;
    });
}

/// Lệnh có prefix có thể được trả lời không — mirror chốt bật/tắt bot
/// trong `router::handle_command_inner`: nhóm OFF thì im lặng hoàn toàn,
/// chỉ `/bot on`, `/bot status` và `/bot` trần lọt qua (để admin bật
/// bot / xem danh sách nhóm đang bật). Chat riêng không qua chốt này.
/// Dùng để quyết định có thả reaction 👀 "đã nhận lệnh" không: nhóm
/// OFF mà thả 👀 thì user tưởng lệnh đã chạy dù bot không trả gì.
fn prefix_command_may_reply(
    is_group: bool,
    bot_enabled: bool,
    cmd: &str,
    first_arg: &str,
) -> bool {
    if !is_group || bot_enabled {
        return true;
    }
    cmd == "bot" && matches!(first_arg, "" | "on" | "status")
}

/// Reaction cuối sau khi gửi reply: chỉ thả khi bot THỰC SỰ gửi reply.
/// `send_reply` với `Reply::None` trả `(true, None)` nên không được
/// dựa vào `send_ok` — trước đây bot OFF (không gửi gì) vẫn thả ✅.
/// Trả `None` = không thả reaction gì.
fn final_reaction(
    had_reply: bool,
    send_ok: bool,
    armed_recall: bool,
) -> Option<&'static str> {
    if !had_reply {
        return None;
    }
    Some(if !send_ok {
        "😢"
    } else if armed_recall {
        "⏳"
    } else {
        "✅"
    })
}

/// Text có phải điều hướng nhạc không prefix (số chọn bài / next / prev /
/// out...) — khớp điều kiện `handle_nav` của router: số thuần hoặc 1
/// trong các từ nav.
fn is_music_nav(text: &str) -> bool {
    let nav = text.trim().to_lowercase();
    (!nav.is_empty() && nav.chars().all(|c| c.is_ascii_digit()))
        || matches!(
            nav.as_str(),
            "next" | "prev" | "previous" | "back" | "out" | "exit" | "close"
        )

}

/// Xử lý tin thường/nước game trong consumer tuần tự riêng.
/// Nhờ vậy nước đi vẫn đúng thứ tự nhưng không giữ worker nhận lệnh có prefix.
async fn process_plain_job(
    router: &Arc<Router>,
    bot: &Arc<ZaloBot>,
    panel: &Arc<panel::PanelState>,
    settings: &Arc<SettingsCache>,
    prefix: &str,
    job: Job,
) {
    // Dùng chung 64 slot với lệnh có prefix: giới hạn cả game/render
    // plain trên toàn bot, không để nhiều nhóm cùng dồn CPU/RAM.
    let _plain_permit = match command_slots().try_acquire_owned() {
        Ok(permit) => TrackedCommandPermit::new(permit),
        Err(_) => {
            let name = job
                .text_trim
                .split_whitespace()
                .next()
                .unwrap_or("game")
                .to_string();
            let message = format!(
                "⚠️ Bot đang xử lý tối đa {MAX_CONCURRENT_COMMANDS} yêu cầu cùng lúc. Yêu cầu của bạn chưa chạy; vui lòng gửi lại sau vài giây."
            );
            let reply = if job.is_group {
                let display_name = job
                    .sender_name
                    .as_deref()
                    .unwrap_or(&job.uid_from);
                tag_caller_reply(
                    Reply::Text(message),
                    &job.uid_from,
                    display_name,
                )
            } else {
                Reply::Text(format!("JOHNTRAN\n{message}"))
            };
            let started_ms = job.received.elapsed().as_secs_f64() * 1000.0;
            shared_metrics().record_first_response_start(&name, started_ms);
            let (send_ok, _, _) = send_reply(bot, panel, router, &job, reply, None).await;
            if send_ok {
                let elapsed_ms = job.received.elapsed().as_secs_f64() * 1000.0;
                shared_metrics().record_first_response(&name, elapsed_ms);
                shared_metrics().record_final_response(&name, elapsed_ms);
            }
            return;
        }
    };
    shared_metrics().record_listener_stage(
        "dispatch",
        job.received.elapsed().as_secs_f64() * 1000.0,
    );
    let name = job
        .text_trim
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    let command_router = router.clone();
    let command_thread_id = job.thread_id.clone();
    let command_is_group = job.is_group;
    let command_uid = job.uid_from.clone();
    let command_text = job.text_trim.clone();
    let command_fields = job.event_fields.clone();
    let command_prefix = prefix.to_string();
    let handler_settings = settings.clone();
    let handler_panel = panel.clone();
    // Slot nhận breakdown dispatch từ router (dòng `[timing]` + mẫu
    // pipeline): chỉ đường fallback `/lệnh` mới điền (tin thường
    // không qua `handle_command` nên slot ở None).
    let timing_slot: std::sync::Arc<std::sync::Mutex<Option<router::DispatchTiming>>> =
        Default::default();
    let timing_slot_in = timing_slot.clone();
    let handler_task = tokio::spawn(async move {
        let reply = command_router
            .handle_plain_message(
                &command_thread_id,
                command_is_group,
                &command_uid,
                &command_text,
                &command_fields,
            )
            .await;
        // Prefix vừa đổi nhưng worker chưa refresh cache: fallback cũng
        // chạy trong task riêng, không chờ handler tới 25 giây.
        if matches!(reply, Reply::None) && looks_like_prefixed(&command_text) {
            let started = Instant::now();
            let command_reply = command_router
                .handle_command_timed(
                    &command_thread_id,
                    command_is_group,
                    &command_uid,
                    &command_text,
                    &command_fields,
                    timing_slot_in,
                )
                .await;
            if settings_changing_command(&command_text, &command_prefix) {
                handler_settings.invalidate(&command_thread_id);
            }
            let command_name = command_text
                .strip_prefix(&command_prefix)
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            shared_metrics().record_command(&command_name, elapsed_ms);
            handler_panel.note_command(&command_name, elapsed_ms);
            command_reply
        } else {
            reply
        }
    });
    // Tin thường/game vẫn được consumer xử lý FIFO; không gửi ACK text
    // "Đang xử lý..." nữa — chỉ gửi reply thật khi handler xong.
    let reply = match handler_task.await {
        Ok(reply) => reply,
        Err(error) => Reply::Text(format!("❌ Lỗi nội bộ khi xử lý yêu cầu: {error}")),
    };
    let reply = reply;
    let reply = if job.is_group && !matches!(reply, Reply::None) {
        let own_name = if let Some(ref name) = job.sender_name {
            name.clone()
        } else {
            router.cached_user_name(&job.uid_from).await.unwrap_or_else(|| job.uid_from.clone())
        };
        let display_name = own_name;
        tag_caller_reply(reply, &job.uid_from, &display_name)
    } else {
        reply
    };
    let had_reply = !matches!(reply, Reply::None);
    let send_started_ms = job.received.elapsed().as_secs_f64() * 1000.0;
    // Breakdown dispatch (nếu đường fallback `/lệnh` đã chạy — tin
    // thường thuần thì slot vẫn None, `send_reply` bỏ qua `[timing]`).
    let dispatch = timing_slot.lock().ok().and_then(|g| *g);
    let send_future = Box::pin(send_reply(bot, panel, router, &job, reply, dispatch));
    let (send_ok, _, _) = send_future.await;
    if had_reply {
        shared_metrics().record_first_response_start(&name, send_started_ms);
        if send_ok {
            shared_metrics().record_first_response(
                &name,
                job.received.elapsed().as_secs_f64() * 1000.0,
            );
        }
    }
    if had_reply && send_ok {
        shared_metrics().record_final_response(
            &name,
            job.received.elapsed().as_secs_f64() * 1000.0,
        );
    }
}

/// Prefix hiệu lực của nhóm lúc này: prefix riêng trong store, fallback
/// `keep` khi store trả rỗng (phòng thủ — thực tế không rỗng vì
/// `load_group_settings` mặc định về prefix toàn cục). Đọc qua
/// SettingsCache — hit map RAM nên rẻ, gọi mỗi tin được; sau
/// /setprefix thì cache đã invalidate nên lần đọc tới thấy prefix mới
/// ngay thay vì chờ TTL 60s.
async fn load_effective_prefix(
    settings: &SettingsCache,
    router: &Router,
    thread_id: &str,
    keep: &str,
) -> String {
    let fresh = settings.get(router, thread_id).await.prefix;
    if fresh.is_empty() {
        keep.to_string()
    } else {
        fresh
    }
}

/// Tin này có đi nhánh lệnh (kèm reaction 👀/✅) không: chỉ khi text
/// bắt đầu bằng prefix HIỆN TẠI của nhóm. Dùng chung cho worker
/// (phân loại) và test hồi quy.
fn is_prefixed_command(text: &str, prefix: &str) -> bool {
    !prefix.is_empty() && text.starts_with(prefix)
}

fn spawn_thread_worker(
    router: Arc<Router>,
    bot: Arc<ZaloBot>,
    panel: Arc<panel::PanelState>,
    thread_id: String,
    settings: Arc<SettingsCache>,
    fallback_prefix: String,
) -> mpsc::Sender<Job> {
    let (tx, mut rx) = mpsc::channel::<Job>(THREAD_QUEUE_CAPACITY);
    tokio::spawn(async move {
        // Một group worker sở hữu cả command queue và plain/game FIFO.
        // Giữ counter cho tới khi cả hai consumer đều kết thúc.
        let worker_metrics_guard = Arc::new(GroupWorkerMetricsGuard::new());
        // Prefix riêng của nhóm (SettingsCache refresh tối đa 60s/lần).
        // Không dùng prefix toàn cục lúc khởi động nữa: nhóm đổi prefix
        // riêng hoặc /reloadconfig đổi prefix toàn cục đều có hiệu lực
        // mà không cần restart bot.
        // Prefix hiệu lực đọc qua load_effective_prefix (SettingsCache):
        // sau /setprefix thì cache đã invalidate nên tin tiếp theo thấy
        // prefix mới ngay, không chờ TTL 60s.
        let mut prefix =
            load_effective_prefix(&settings, &router, &thread_id, &fallback_prefix).await;

        // Consumer tin thường chạy tách khỏi worker dispatch lệnh có prefix.
        // Queue riêng vẫn là FIFO để nước đi Caro/Nối Từ/Sâm/Tiến Lên không đảo.
        let (plain_tx, mut plain_rx) =
            mpsc::channel::<(Job, String)>(THREAD_PLAIN_QUEUE_CAPACITY);
        let plain_router = router.clone();
        let plain_bot = bot.clone();
        let plain_panel = panel.clone();
        let plain_settings = settings.clone();
        let plain_worker_metrics_guard = worker_metrics_guard.clone();
        tokio::spawn(async move {
            let _worker_metrics_guard = plain_worker_metrics_guard;
            while let Some((job, job_prefix)) = plain_rx.recv().await {
                shared_metrics().runtime_plain_job_dequeued();
                process_plain_job(
                    &plain_router,
                    &plain_bot,
                    &plain_panel,
                    &plain_settings,
                    &job_prefix,
                    job,
                )
                .await;
            }
        });

        let _worker_metrics_guard = worker_metrics_guard;
        while let Some(mut job) = rx.recv().await {
            shared_metrics().runtime_command_job_dequeued();
            // Ghi dấu lúc lấy ra khỏi hàng đợi (log latency tách queue_ms).
            job.dequeued_at = Instant::now();
            // Đọc lại prefix mỗi tin (rẻ: hit map RAM của SettingsCache
            // khi TTL chưa hết). Nếu chỉ refresh theo TTL 60s thì trong
            // 60s sau /setprefix, lệnh prefix CŨ vẫn vào nhánh lệnh (thả
            // 👀 rồi router từ chối vì prefix mới) còn lệnh prefix MỚI
            // rớt sang đường tin thường — chạy nhưng KHÔNG có reaction
            // (đường đó không thả reaction).
            prefix = load_effective_prefix(&settings, &router, &thread_id, &prefix).await;
            if is_prefixed_command(&job.text_trim, &prefix) {
                // Handler chạy ở task riêng: lệnh API/media chậm không
                // chặn vòng nhận event. Thứ tự trả lời giữa các lệnh độc lập
                // có thể đảo — game/nav vẫn giữ thứ tự vì chạy nối tiếp.
                let router2 = router.clone();
                let bot2 = bot.clone();
                let panel2 = panel.clone();
                let prefix2 = prefix.clone();
                let settings2 = settings.clone();
                tokio::spawn(async move {
                    // 👀: báo đã nhận lệnh — CHỈ khi lệnh có thể được trả lời.
                    // Nhóm OFF thì handle_command trả Reply::None (im lặng
                    // hoàn toàn, chỉ /bot on|status|trần lọt). Dùng settings
                    // cache đã nạp khi worker tạo; mọi lệnh /bot và thao tác
                    // panel invalidate cache ngay khi thay đổi thiết lập.
                    let cmd_rest = job
                        .text_trim
                        .strip_prefix(prefix2.as_str())
                        .unwrap_or("");
                    let mut cmd_parts = cmd_rest.split_whitespace();
                    let cmd_word = cmd_parts.next().unwrap_or("").to_lowercase();
                    let first_arg = cmd_parts.next().unwrap_or("");
                    // Dùng SettingsCache đã nạp ở đầu worker thay vì đọc Store
                    // thêm lần nữa cho từng lệnh. /bot on|off và thao tác từ
                    // panel đều invalidate cache ngay sau khi thay đổi.
                    let bot_enabled = settings2.get(&router2, &job.thread_id).await.bot_enabled;
                    let may_reply = prefix_command_may_reply(
                        job.is_group,
                        bot_enabled,
                        &cmd_word,
                        first_arg,
                    );
                    if may_reply {
                        fire_reaction(
                            &bot2,
                            "👀",
                            job.msg_id.as_deref(),
                            job.cli_msg_id.as_deref(),
                            &job.thread_id,
                            job.is_group,
                        );
                    }
                    // Không tạo thêm handler vô hạn khi nhiều người spam lệnh
                    // cùng lúc. 64 slot dùng chung toàn bot; đầy thì trả báo bận
                    // ngay, không bỏ tin trong im lặng và không giữ queue tăng mãi.
                    let command_permit = if may_reply {
                        match command_slots().try_acquire_owned() {
                            Ok(permit) => Some(TrackedCommandPermit::new(permit)),
                            Err(_) => {
                                let started = Instant::now();
                                let message = format!(
                                    "⚠️ Bot đang xử lý tối đa {MAX_CONCURRENT_COMMANDS} lệnh cùng lúc. Lệnh /{cmd_word} chưa được chạy; vui lòng thử lại sau vài giây."
                                );
                                let reply = if job.is_group {
                                    let display_name = job
                                        .sender_name
                                        .as_deref()
                                        .unwrap_or(&job.uid_from);
                                    tag_caller_reply(
                                        Reply::Text(message),
                                        &job.uid_from,
                                        display_name,
                                    )
                                } else {
                                    Reply::Text(message)
                                };
                                let first_response_started_ms =
                                    job.received.elapsed().as_secs_f64() * 1000.0;
                                shared_metrics().record_first_response_start(
                                    &cmd_word,
                                    first_response_started_ms,
                                );
                                let (send_ok, _, _) =
                                    send_reply(&bot2, &panel2, &router2, &job, reply, None).await;
                                if send_ok {
                                    let elapsed_ms =
                                        job.received.elapsed().as_secs_f64() * 1000.0;
                                    shared_metrics().record_first_response(&cmd_word, elapsed_ms);
                                    shared_metrics().record_final_response(&cmd_word, elapsed_ms);
                                }
                                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                                shared_metrics().record_command(&cmd_word, elapsed_ms);
                                panel2.note_command(&cmd_word, elapsed_ms);
                                if let Some(react) = final_reaction(true, send_ok, false) {
                                    fire_reaction(
                                        &bot2,
                                        react,
                                        job.msg_id.as_deref(),
                                        job.cli_msg_id.as_deref(),
                                        &job.thread_id,
                                        job.is_group,
                                    );
                                }
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    // Chặng listener "dispatch": event tới → worker bắt đầu
                    // chạy lệnh (gồm thời gian chờ trong hàng đợi của
                    // worker nhóm). Ghi vào Metrics dùng chung để `/stats`
                    // có số liệu chặng thật (xem `metrics::shared_metrics`).
                    shared_metrics().record_listener_stage(
                        "dispatch",
                        job.received.elapsed().as_secs_f64() * 1000.0,
                    );
                    let name = job
                        .text_trim
                        .strip_prefix(prefix2.as_str())
                        .unwrap_or("")
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    let started = Instant::now();
                    // Chạy handler trong task riêng; không gửi ACK text
                    // "Đang xử lý..." nữa — chỉ gửi reply thật khi xong.
                    let command_router = router2.clone();
                    let command_thread_id = job.thread_id.clone();
                    let command_is_group = job.is_group;
                    let command_uid = job.uid_from.clone();
                    let command_text = job.text_trim.clone();
                    let command_fields = job.event_fields.clone();
                    // Giữ slot tới khi cả handler + gửi reply/upload kết thúc,
                    // không nhả ngay khi handler vừa tạo xong Attachment.
                    let _command_permit = command_permit;
                    // Slot nhận breakdown dispatch từ router (dòng `[timing]`
                    // + mẫu pipeline): tạo ngoài task để đọc được sau khi
                    // task xong.
                    let timing_slot: std::sync::Arc<
                        std::sync::Mutex<Option<router::DispatchTiming>>,
                    > = Default::default();
                    let timing_slot_in = timing_slot.clone();
                    let command_task = tokio::spawn(async move {
                        command_router
                            .handle_command_timed(
                                &command_thread_id,
                                command_is_group,
                                &command_uid,
                                &command_text,
                                &command_fields,
                                timing_slot_in,
                            )
                            .await
                    });
                    let reply = match command_task.await {
                        Ok(reply) => reply,
                        Err(error) => Reply::Text(format!("❌ Lỗi nội bộ khi xử lý lệnh: {error}")),
                    };
                    // Lệnh đổi thiết lập nhóm (/bot, /anti*, /autokick):
                    // xóa cache thiết lập ngay để cờ mới có hiệu lực ở
                    // đường thực thi anti từ tin tiếp theo, không chờ
                    // TTL 60s của SettingsCache.
                    if settings_changing_command(&job.text_trim, &prefix2) {
                        settings2.invalidate(&job.thread_id);
                    }
                    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                    shared_metrics().record_command(&name, elapsed_ms);
                    panel2.note_command(&name, elapsed_ms);
                    // Lưới an toàn: prefix vừa đổi mà cache chưa kịp
                    // refresh → handle_command trả None, thử đường tin
                    // thường (nav/game) thay vì im lặng.
                    let reply = if matches!(reply, Reply::None) {
                        router2
                            .handle_plain_message(
                                &job.thread_id,
                                job.is_group,
                                &job.uid_from,
                                &job.text_trim,
                                &job.event_fields,
                            )
                            .await
                    } else {
                        reply
                    };
                    // Gắn tag @tên người gọi cho mọi phản hồi lệnh trong
                    // nhóm (quy tắc tag 2026-11-27).
                    let reply = if job.is_group && !matches!(reply, Reply::None) {
                        let own_name = if let Some(ref name) = job.sender_name {
                            name.clone()
                        } else {
                            router2.cached_user_name(&job.uid_from).await.unwrap_or_else(|| job.uid_from.clone())
                        };
                        let display_name = own_name.clone();
                        tag_caller_reply(reply, &job.uid_from, &display_name)
                    } else {
                        reply
                    };
                    // tb 1 của /style: thẻ tự hủy sau N giây (mặc định 8s)
                    // — ưu tiên hẹn riêng, không dùng auto-recall chung.
                    // Đọc trước khi `reply` move vào send_reply.
                    let recall_override = match &reply {
                        Reply::AttachmentRecall { recall_secs, .. }
                        | Reply::AttachmentWithMentionsRecall { recall_secs, .. } => {
                            Some(*recall_secs)
                        }
                        _ => None,
                    };
                    // Gửi qua send_reply (bản _track) để lấy id tin đã
                    // gửi, rồi hẹn tự thu hồi (tính năng nhánh).
                    // Reaction cuối chỉ khi bot THỰC SỰ gửi reply (xem
                    // `final_reaction`): Reply::None → không thả gì.
                    let had_reply = !matches!(reply, Reply::None);
                    // Breakdown dispatch của lệnh này (task handler đã
                    // xong ở mọi nhánh select trên nên slot đã điền).
                    let dispatch = timing_slot.lock().ok().and_then(|g| *g);
                    let send_future =
                        Box::pin(send_reply(&bot2, &panel2, &router2, &job, reply, dispatch));
                    let send_started_ms =
                        job.received.elapsed().as_secs_f64() * 1000.0;
                    let (send_ok, sent_ids, first_text_ms) = send_future.await;
                    if had_reply {
                        shared_metrics()
                            .record_first_response_start(&name, send_started_ms);
                        if send_ok {
                            // Tin đầu tiên tới tay user mới là "phản
                            // hồi đầu" — card thì chính tin card duy
                            // nhất (ảnh + caption), lúc card gửi xong.
                            let first_ms = first_text_ms.map(|v| v as f64).unwrap_or_else(
                                || job.received.elapsed().as_secs_f64() * 1000.0,
                            );
                            shared_metrics().record_first_response(&name, first_ms);
                        }
                    }
                    if had_reply && send_ok {
                        shared_metrics().record_final_response(
                            &name,
                            job.received.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                    let armed_recall = if let Some((mid, cid)) = sent_ids {
                        if let Some(secs) = recall_override {
                            if secs > 0 && mid > 0 && cid > 0 {
                                schedule_recall_after(
                                    &bot2,
                                    &job.thread_id,
                                    job.is_group,
                                    mid,
                                    cid,
                                    job.msg_id.clone(),
                                    job.cli_msg_id.clone(),
                                    secs,
                                );
                                true
                            } else {
                                false
                            }
                        } else if auto_recall_secs() > 0 && mid > 0 && cid > 0 {
                            schedule_auto_recall(
                                &bot2,
                                &job.thread_id,
                                job.is_group,
                                mid,
                                cid,
                                job.msg_id.clone(),
                                job.cli_msg_id.clone(),
                            );
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if let Some(react) = final_reaction(had_reply, send_ok, armed_recall) {
                        fire_reaction(
                            &bot2,
                            react,
                            job.msg_id.as_deref(),
                            job.cli_msg_id.as_deref(),
                            &job.thread_id,
                            job.is_group,
                        );
                    }
                });
            } else if is_music_nav(&job.text_trim)
                && router.has_pending_music(&job.thread_id, &job.uid_from).await
            {
                // Chọn nhạc bằng số/next sau /scl chạy riêng để không chặn
                // game; vẫn dùng semaphore chung và ACK sớm nếu tải/convert lâu.
                let permit = match command_slots().try_acquire_owned() {
                    Ok(permit) => TrackedCommandPermit::new(permit),
                    Err(_) => {
                        let router2 = router.clone();
                        let bot2 = bot.clone();
                        let panel2 = panel.clone();
                        tokio::spawn(async move {
                            let name = job
                                .text_trim
                                .split_whitespace()
                                .next()
                                .unwrap_or("music")
                                .to_string();
                            let message = format!(
                                "⚠️ Bot đang xử lý tối đa {MAX_CONCURRENT_COMMANDS} yêu cầu cùng lúc. Yêu cầu nhạc chưa chạy; vui lòng chọn lại sau vài giây."
                            );
                            let reply = if job.is_group {
                                let display_name = job
                                    .sender_name
                                    .as_deref()
                                    .unwrap_or(&job.uid_from);
                                tag_caller_reply(
                                    Reply::Text(message),
                                    &job.uid_from,
                                    display_name,
                                )
                            } else {
                                Reply::Text(format!("JOHNTRAN\n{message}"))
                            };
                            let started_ms =
                                job.received.elapsed().as_secs_f64() * 1000.0;
                            shared_metrics()
                                .record_first_response_start(&name, started_ms);
                            let (send_ok, _, _) =
                                send_reply(&bot2, &panel2, &router2, &job, reply, None).await;
                            if send_ok {
                                let elapsed_ms = job.received.elapsed().as_secs_f64() * 1000.0;
                                shared_metrics().record_first_response(&name, elapsed_ms);
                                shared_metrics().record_final_response(&name, elapsed_ms);
                            }
                        });
                        continue;
                    }
                };
                let router2 = router.clone();
                let bot2 = bot.clone();
                let panel2 = panel.clone();
                tokio::spawn(async move {
                    // Slot giữ tới khi handler + tải/convert + gửi xong.
                    let _music_permit = permit;
                    let name = job
                        .text_trim
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    let handler_router = router2.clone();
                    let thread_id = job.thread_id.clone();
                    let is_group = job.is_group;
                    let uid = job.uid_from.clone();
                    let text = job.text_trim.clone();
                    let fields = job.event_fields.clone();
                    let handler_task = tokio::spawn(async move {
                        handler_router
                            .handle_plain_message(
                                &thread_id,
                                is_group,
                                &uid,
                                &text,
                                &fields,
                            )
                            .await
                    });
                    let reply = match handler_task.await {
                        Ok(reply) => reply,
                        Err(error) => Reply::Text(format!("❌ Lỗi nội bộ khi chọn nhạc: {error}")),
                    };
                    let reply = if job.is_group && !matches!(reply, Reply::None) {
                        let own_name = if let Some(ref name) = job.sender_name {
                            name.clone()
                        } else {
                            router2
                                .cached_user_name(&job.uid_from)
                                .await
                                .unwrap_or_else(|| job.uid_from.clone())
                        };
                        let display_name = own_name.clone();
                        tag_caller_reply(reply, &job.uid_from, &display_name)
                    } else {
                        reply
                    };
                    let had_reply = !matches!(reply, Reply::None);
                    let send_started_ms =
                        job.received.elapsed().as_secs_f64() * 1000.0;
                    let send_future = Box::pin(
                        send_reply(&bot2, &panel2, &router2, &job, reply, None),
                    );
                    let (send_ok, _, _) = send_future.await;
                    if had_reply {
                        shared_metrics()
                            .record_first_response_start(&name, send_started_ms);
                        if send_ok {
                            shared_metrics().record_first_response(
                                &name,
                                job.received.elapsed().as_secs_f64() * 1000.0,
                            );
                        }
                    }
                    if had_reply && send_ok {
                        shared_metrics().record_final_response(
                            &name,
                            job.received.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                });
            } else {
                // Đưa tin thường vào FIFO riêng; worker chính tiếp tục nhận
                // lệnh có prefix, không phải chờ game hoặc nav xử lý xong.
                shared_metrics().runtime_plain_job_enqueued();
                match plain_tx.try_send((job, prefix.clone())) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full((rejected, _)))
                    | Err(mpsc::error::TrySendError::Closed((rejected, _))) => {
                        shared_metrics().runtime_plain_job_dequeued();
                        tracing::warn!(
                            target: "latency",
                            thread = %rejected.thread_id,
                            capacity = THREAD_PLAIN_QUEUE_CAPACITY,
                            "plain-message queue full; reject newest job"
                        );
                        notify_queue_overload(&bot, rejected, THREAD_PLAIN_QUEUE_CAPACITY);
                    }
                }
            }
        }
    });
    tx
}

fn enqueue_on_thread<J>(
    workers: &mut HashMap<String, mpsc::Sender<J>>,
    thread_id: String,
    job: J,
    spawn: impl Fn() -> mpsc::Sender<J>,
) -> Result<(), J> {
    let mut job = job;
    if let Some(sender) = workers.get(&thread_id) {
        match sender.try_send(job) {
            Ok(()) => return Ok(()),
            Err(mpsc::error::TrySendError::Full(returned)) => return Err(returned),
            Err(mpsc::error::TrySendError::Closed(returned)) => {
                workers.remove(&thread_id);
                job = returned;
            }
        }
    }

    let sender = spawn();
    match sender.try_send(job) {
        Ok(()) => {
            workers.insert(thread_id, sender);
            Ok(())
        }
        Err(mpsc::error::TrySendError::Full(returned))
        | Err(mpsc::error::TrySendError::Closed(returned)) => Err(returned),
    }
}

fn enqueue_job(
    workers: &mut HashMap<String, mpsc::Sender<Job>>,
    last_seen: &mut HashMap<String, Instant>,
    job: Job,
    router: &Arc<Router>,
    bot: &Arc<ZaloBot>,
    panel: &Arc<panel::PanelState>,
    settings: &Arc<SettingsCache>,
    fallback_prefix: &str,
) {
    let thread_id = job.thread_id.clone();
    last_seen.insert(thread_id.clone(), Instant::now());
    let settings = settings.clone();
    let fallback_prefix = fallback_prefix.to_string();
    // Tăng trước try_send để receiver có thể dequeue ngay mà bộ đếm
    // không bị âm; nhánh Full/Closed bên dưới hoàn lại đúng một đơn vị.
    shared_metrics().runtime_command_job_enqueued();
    if let Err(rejected) = enqueue_on_thread(workers, thread_id.clone(), job, || {
        spawn_thread_worker(
            router.clone(),
            bot.clone(),
            panel.clone(),
            thread_id.clone(),
            settings.clone(),
            fallback_prefix.clone(),
        )
    }) {
        shared_metrics().runtime_command_job_dequeued();
        tracing::warn!(
            target: "latency",
            thread = %thread_id,
            capacity = THREAD_QUEUE_CAPACITY,
            "thread queue full; reject newest job"
        );
        notify_queue_overload(bot, rejected, THREAD_QUEUE_CAPACITY);
    }
}

/// Dọn worker của nhóm đã im lặng quá hạn: xóa khỏi map (drop Sender →
/// kênh đóng → task worker kết thúc sau khi xử lý hết job đang chờ).
fn prune_idle_workers(
    workers: &mut HashMap<String, mpsc::Sender<Job>>,
    last_seen: &mut HashMap<String, Instant>,
    now: Instant,
) -> usize {
    let idle: Vec<String> = last_seen
        .iter()
        .filter(|(_, at)| now.duration_since(**at) > WORKER_IDLE_TIMEOUT)
        .map(|(id, _)| id.clone())
        .collect();
    let mut removed = 0;
    for id in idle {
        if workers.remove(&id).is_some() {
            removed += 1;
        }
        last_seen.remove(&id);
    }
    removed
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum MessageId {
    Server(String),
    Client { sender: String, id: String, kind: String },
}

/// Timestamp tin nhắn (ms) từ event thô — thử `data.timestamp` /
/// `data.ts` / `timestamp` / `ts` (cả dạng chuỗi số). Giá trị giây
/// (10 chữ số) thì *1000; giá trị ms (13 chữ số) giữ nguyên. Không có
/// hoặc không parse được → `None` (người gọi coi như tin vừa nhận).
fn message_timestamp_ms(raw: &serde_json::Value) -> Option<u64> {
    let data = raw.get("data").unwrap_or(raw);
    let v = ["timestamp", "ts"]
        .into_iter()
        .find_map(|k| data.get(k).or_else(|| raw.get(k)))?;
    let n = match v {
        serde_json::Value::Number(n) => n.as_u64()?,
        serde_json::Value::String(s) => s.parse::<u64>().ok()?,
        _ => return None,
    };
    if n == 0 {
        return None;
    }
    // Giây (~1.7e9) hay ms (~1.7e12)? Ngưỡng 1e11 tách 2 trường hợp.
    Some(if n < 100_000_000_000 { n * 1000 } else { n })
}

/// `msgType` của tin (`data.msgType`) — "" nếu không có.
fn message_type_of(raw: &serde_json::Value) -> &str {
    raw.get("data")
        .and_then(|d| d.get("msgType"))
        .or_else(|| raw.get("msgType"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

/// Tin có "nội dung" theo nghĩa JS `isCountableMessage`: text khác rỗng,
/// hoặc có `msgType`, hoặc `content` là object (sticker/ảnh/file/voice...
/// có `content.title` rỗng nên `text` rỗng nhưng vẫn là tin đếm được).
fn has_topchat_content(raw: &serde_json::Value, text: &str) -> bool {
    if !text.trim().is_empty() {
        return true;
    }
    if !message_type_of(raw).is_empty() {
        return true;
    }
    let data = raw.get("data").unwrap_or(raw);
    matches!(data.get("content"), Some(serde_json::Value::Object(o)) if !o.is_empty())
}

fn message_id(raw: &serde_json::Value, sender: &str, cli: Option<String>) -> Option<MessageId> {
    let data = raw.get("data").unwrap_or(raw);
    let server = data.get("msgId").and_then(|v| match v {
        serde_json::Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
        _ => v.as_u64().filter(|&n| n != 0).map(|n| n.to_string()),
    });
    server.map(MessageId::Server).or_else(|| {
        cli.filter(|s| !s.is_empty() && s != "0").map(|id| MessageId::Client {
            sender: sender.to_owned(),
            id,
            kind: data.get("msgType").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
        })
    })
}

fn is_self_message(raw: &serde_json::Value, sender: &str, bot: &str) -> bool {
    sender == bot || sender == "0"
        || [raw.get("isSelf"), raw.pointer("/data/isSelf")]
            .into_iter().flatten().any(|v| v.as_bool() == Some(true))
}

/// Dedup có giới hạn + hết hạn theo thời gian: nhớ tối đa [`DEDUP_CAP`]
/// tin, entry cũ hơn [`DEDUP_TTL`] tự hết hạn (Zalo gửi lại tin cũ hơn
/// thì coi như mới — cửa sổ 30 phút đủ cho các lần gửi lại do mạng).
struct DedupCache {
    seen: HashMap<(bool, String, MessageId), Instant>,
    order: VecDeque<((bool, String, MessageId), Instant)>,
}

impl DedupCache {
    fn new() -> Self {
        Self {
            seen: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Ghi nhận 1 tin. Trả `true` nếu là tin mới, `false` nếu trùng.
    fn insert(&mut self, key: (bool, String, MessageId), now: Instant) -> bool {
        self.prune(now);
        if self.seen.contains_key(&key) {
            return false;
        }
        self.seen.insert(key.clone(), now);
        self.order.push_back((key, now));
        if self.order.len() > DEDUP_CAP {
            if let Some((old, _)) = self.order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }

    fn prune(&mut self, now: Instant) {
        while let Some((_, at)) = self.order.front() {
            if now.duration_since(*at) > DEDUP_TTL {
                let (old, _) = self.order.pop_front().unwrap();
                self.seen.remove(&old);
            } else {
                break;
            }
        }
    }
}

/// Tóm tắt 1 dòng shape của event (keys top-level + có groupMsgs không)
/// để log khi parse rớt — chỉ dùng cho chẩn đoán, không in nội dung tin.
fn event_keys_summary(event: &ListenerEvent) -> String {
    let raw = match event {
        ListenerEvent::Message(v) | ListenerEvent::GroupMessage(v) => v,
        _ => return "event không phải tin nhắn".to_string(),
    };
    let mut keys: Vec<&str> = raw
        .as_object()
        .map(|o| o.keys().map(|k| k.as_str()).collect())
        .unwrap_or_default();
    keys.truncate(8);
    // Khung mã hóa chưa giải mã được (vd {encrypt, data, ...}) chỉ có
    // keys thì không đủ chẩn đoán — ghi thêm giá trị encrypt + kiểu/độ
    // dài của data để biết nó rớt ở bước giải mã nào (xem Zalo-rs
    // decode_event_data: thiếu key, sai độ dài key, base64, AES, zlib).
    let encrypt = match raw.get("encrypt") {
        Some(v) if v.is_i64() => format!("{}", v.as_i64().unwrap()),
        Some(v) => format!("kiểu {}", if v.is_string() { "string" } else { "khác" }),
        None => "không có".to_string(),
    };
    let data_info = match raw.get("data") {
        Some(serde_json::Value::String(s)) => format!("string:{}", s.len()),
        Some(serde_json::Value::Object(_)) => "object".to_string(),
        Some(_) => "kiểu khác".to_string(),
        None => "không có".to_string(),
    };
    let batch = match raw
        .get("groupMsgs")
        .or_else(|| raw.pointer("/data/groupMsgs"))
    {
        Some(v) if v.is_array() => {
            format!("groupMsgs[{}]", v.as_array().map(|a| a.len()).unwrap_or(0))
        }
        Some(v) => format!(
            "groupMsgs={}",
            if v.is_null() { "null" } else { "không phải mảng" }
        ),
        None => "không có groupMsgs".to_string(),
    };
    format!("keys=[{}] encrypt={encrypt} data={data_info} {batch}", keys.join(","))
}

/// Chu kỳ flush đếm topchat (ms) — khớp JS `DEFAULT_FLUSH_DELAY_MS`
/// trong `plugins/events/topchatCounter.js` (2.5s, env
/// `TOPCHAT_FLUSH_MS` ghi đè, kẹp 100–10000ms).
fn topchat_flush_ms() -> u64 {
    std::env::var("TOPCHAT_FLUSH_MS").or_else(|_| std::env::var("JT_TOPCHAT_FLUSH_MS"))
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|ms| ms.clamp(100, 10_000))
        .unwrap_or(2500)
}

// (Flush đếm topchat: xem `commands::metrics::flush_topchat_to_store` —
// listen gọi hàm public đó ở tick flush, router gọi trước khi đọc ở arm
// `"topchat"`.)

/// Số trang lịch sử tối đa cho 1 đợt đồng bộ topchat — khớp JS
/// `maxHistoryPages()` trong `core/topchat/wsBackfill.js` (mặc định
/// 120, env `JT_TOPCHAT_MAX_HISTORY_PAGES` ghi đè, kẹp 1–500).
fn topchat_max_history_pages() -> u64 {
    std::env::var("JT_TOPCHAT_MAX_HISTORY_PAGES")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|n| n.clamp(1, 500))
        .unwrap_or(TOPCHAT_DEFAULT_MAX_HISTORY_PAGES)
}

/// Trạng thái đợt đồng bộ lịch sử topchat trong ngày (chỉ sống trong
/// bộ nhớ — restart bot thì đợt mới bắt đầu lại từ trang 1, đúng như
/// JS: `topchatHistorySync` trong `core/listen.js` cũng chỉ sống trong
/// tiến trình). `pages`: số trang `old_messages` đã xử lý trong ngày;
/// `groups`: các nhóm đã thấy trong các trang đó — khi 1 trang chứng
/// minh đã quét đủ tới 00:00 thì TẤT CẢ nhóm này được đánh dấu đủ
/// (như JS `markHistoryCoverage([...state.groups], ...)`), không chỉ
/// nhóm trong trang cuối.
#[derive(Default)]
struct TopchatHistorySync {
    date: String,
    pages: u64,
    groups: HashSet<String>,
}

/// Trích các row tin nhóm từ payload `OldMessages` (cmd 511 sub 1):
/// server trả `{groupMsgs: [...]}` (như batch `GroupMessage` 521).
/// Chỉ lấy `groupMsgs` — `msgs` (cmd 510, tin riêng) không thuộc
/// topchat nhóm. Payload đã là mảng thì dùng trực tiếp (phòng hờ
/// dạng decode khác nhau giữa các bản zalo-rs).
fn old_message_group_rows(payload: &Value) -> Vec<Value> {
    if let Some(rows) = payload.get("groupMsgs").and_then(|v| v.as_array()) {
        return rows.clone();
    }
    if let Some(rows) = payload
        .pointer("/data/groupMsgs")
        .and_then(|v| v.as_array())
    {
        return rows.clone();
    }
    if let Some(rows) = payload.as_array() {
        return rows.clone();
    }
    Vec::new()
}

/// ID tin của 1 row lịch sử — ưu tiên cliMsgId rồi msgId (như JS
/// `rememberMessage`: `cliMsgId || msgId`); số hay chuỗi đều nhận.
fn history_row_id(data: &Value) -> Option<String> {
    let id_str = |v: &Value| match v {
        Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
        Value::Number(n) if n.as_u64().is_some_and(|n| n != 0) => Some(n.to_string()),
        _ => None,
    };
    data.get("content")
        .and_then(|c| c.get("cliMsgId"))
        .and_then(id_str)
        .or_else(|| data.get("cliMsgId").and_then(id_str))
        .or_else(|| {
            data.get("content")
                .and_then(|c| c.get("msgId"))
                .and_then(id_str)
        })
        .or_else(|| data.get("msgId").and_then(id_str))
}

/// Cursor phân trang của 1 row lịch sử — port JS
/// `inspectGroupHistoryPage`: `actionId || msgId`.
fn history_row_cursor(data: &Value) -> String {
    let cursor_str = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let action = data
        .get("actionId")
        .map(cursor_str)
        .unwrap_or_default();
    if !action.is_empty() {
        return action;
    }
    data.get("msgId").map(cursor_str).unwrap_or_default()
}

/// Gộp 1 trang lịch sử `old_messages` vào bảng đếm topchat — port
/// `recordHistoryMessages` + `ingestTopchatHistoryPage` của JS
/// (`plugins/events/topchatCounter.js`, `core/listen.js`).
///
/// Chạy trong task riêng (caller spawn): đọc `ThreadData` theo nhóm
/// (để bỏ qua tin đã đếm — `topchat_seen_message_ids`), gom đếm
/// theo đúng luật countable realtime (`is_countable_topchat_message`
/// + prefix riêng của nhóm), rồi đẩy delta vào `TopchatPending`
/// qua `note_history` — tick flush 2.5s ghi vào store như đếm
/// realtime (1 writer duy nhất, không thêm đường ghi song song).
/// Lệnh cũ trong trang lịch sử KHÔNG được thực thi lại (như JS:
/// `old_messages` chỉ vào counter, `handleIncoming` replay bỏ qua
/// lệnh — ở Rust, hàm này không chạm router).
///
/// Giới hạn đã biết (ghi rõ, không giấu): zalo-rs pin hiện tại không
/// có API gửi `requestOldMessages` (cmd 511) như JS, nên Rust chỉ
/// gộp được các trang do server tự đẩy lúc (re)connect — không tự
/// phân trang ngược tới 00:00. Vì vậy 1 trang chỉ được đánh dấu
/// `complete=true` khi chính nó chứng minh đã quét đủ
/// (`day-boundary-reached` / `history-exhausted` theo đúng luật
/// `inspect_history_page` của JS); trang còn dở thì chỉ gộp đếm,
/// nhãn vẫn "ĐANG ĐỒNG BỘ LỊCH SỬ" cho tới khi có trang đủ.
async fn ingest_topchat_history(
    payload: Value,
    router: &Router,
    settings: &SettingsCache,
    pending: &Arc<Mutex<commands::metrics::TopchatPending>>,
    bot_uid: &str,
    sync: &Arc<Mutex<TopchatHistorySync>>,
) {
    let rows = old_message_group_rows(&payload);
    if rows.is_empty() {
        println!("[topchat] backfill old_messages: trang rỗng, bỏ qua");
        return;
    }
    let today = vietnam_date_key_now();
    let max_pages = topchat_max_history_pages();

    // Chuẩn hóa từng row về dạng event đã wrap như tin realtime
    // (`{threadId, isSelf, data: row}`) để tái dùng
    // `parse_message_event` / `message_timestamp_ms` /
    // `has_topchat_content` — row gốc là object phẳng (`idTo`,
    // `uidFrom`, `content`, `ts`, ...), có thể đã bọc `data`.
    struct HistoryRow {
        thread_id: String,
        uid: String,
        text: String,
        ts_ms: Option<u64>,
        msg_id: Option<String>,
        cursor: String,
        wrapped: Value,
    }
    let mut parsed: Vec<HistoryRow> = Vec::new();
    for row in &rows {
        let data = match row.get("data") {
            Some(Value::Object(_)) => row.get("data").unwrap().clone(),
            _ => row.clone(),
        };
        // Thu hồi (deleteMsg) không phải tin nhắn mới — bỏ qua như
        // `expand_group_messages` giữ lại dạng recall cho anti (ở đây
        // chỉ đếm topchat nên bỏ hẳn).
        if data
            .get("content")
            .and_then(|c| c.get("deleteMsg"))
            .is_some()
        {
            continue;
        }
        let wrapped = serde_json::json!({
            "threadId": data.get("idTo").cloned().unwrap_or(Value::Null),
            "isSelf": false,
            "data": data,
        });
        let Some((thread_id, uid_from, text, _is_group, cli_msg_id)) =
            parse_message_event(&ListenerEvent::GroupMessage(wrapped.clone()))
        else {
            continue;
        };
        if thread_id.is_empty() {
            continue;
        }
        // uidFrom "0" là chính tài khoản bot (JS: GroupMessage chuẩn
        // hóa "0" -> UID thật; tin self vẫn đếm như mọi thành viên).
        let uid = if uid_from.is_empty() || uid_from == "0" {
            bot_uid.to_string()
        } else {
            uid_from
        };
        if uid.is_empty() {
            continue;
        }
        let data_ref = wrapped.get("data").unwrap_or(&wrapped);
        let msg_id = cli_msg_id.or_else(|| history_row_id(data_ref));
        parsed.push(HistoryRow {
            thread_id,
            uid,
            text,
            ts_ms: message_timestamp_ms(&wrapped),
            msg_id,
            cursor: history_row_cursor(data_ref),
            wrapped,
        });
    }
    if parsed.is_empty() {
        println!(
            "[topchat] backfill old_messages: {} row nhưng không có tin nhóm nào parse được, bỏ qua",
            rows.len()
        );
        return;
    }

    // Kiểm tra trang (luật JS — xét toàn bộ trang, không theo nhóm):
    // tin cũ nhất chạm 00:00 hoặc trang < 50 tin mới tính là quét đủ.
    let inspect_rows: Vec<(u64, String)> = parsed
        .iter()
        .map(|r| (r.ts_ms.unwrap_or(0), r.cursor.clone()))
        .collect();
    // Số trang đã xử lý trong ngày (reset khi sang ngày mới).
    let page_number = {
        let mut state = sync.lock().unwrap();
        if state.date != today {
            state.date = today.clone();
            state.pages = 0;
            state.groups.clear();
        }
        state.pages + 1
    };
    let inspection = inspect_history_page(&inspect_rows, parsed.len(), &today, page_number, max_pages);

    // Gom đếm theo nhóm: bỏ tin trùng (đã đếm — seen-ids bền vững),
    // bỏ tin ngoài ngày VN (lịch sử bắt buộc có timestamp trong ngày
    // — khác realtime được fallback "vừa nhận"), bỏ tin lệnh.
    let mut by_group: HashMap<String, Vec<&HistoryRow>> = HashMap::new();
    for row in &parsed {
        by_group.entry(row.thread_id.clone()).or_default().push(row);
    }
    let mut total_added = 0usize;
    let mut mark_groups: Vec<String> = Vec::new();
    {
        let mut state = sync.lock().unwrap();
        for thread_id in by_group.keys() {
            state.groups.insert(thread_id.clone());
        }
        if !inspection.continue_next {
            // Trang dừng đợt -> đánh dấu TẤT CẢ nhóm đã thấy trong đợt
            // (như JS markHistoryCoverage([...state.groups])).
            mark_groups = state.groups.iter().cloned().collect();
        }
        state.pages = page_number;
    }
    let mark = if inspection.continue_next {
        None
    } else {
        Some(TopchatHistoryMark {
            date: today.clone(),
            complete: is_history_coverage_complete(&inspection.reason),
            version: TOPCHAT_HISTORY_VERSION,
            pages: page_number,
            reason: inspection.reason.clone(),
        })
    };

    // Gom đếm theo nhóm trước (phần async: đọc settings + store),
    // rồi mới khóa pending 1 lần để đẩy tất cả — KHÔNG giữ std
    // MutexGuard qua `.await` (sẽ chặn thread khác).
    struct GroupBackfill {
        thread_id: String,
        counts: HashMap<String, u64>,
        new_ids: Vec<String>,
        mark: Option<TopchatHistoryMark>,
    }
    let mut results: Vec<GroupBackfill> = Vec::new();
    for (thread_id, group_rows) in &by_group {
        let group_settings = settings.get(router, thread_id).await;
        let prefix = group_settings.prefix.as_str();
        // Seen-ids bền vững của nhóm (chỉ tính khi đúng ngày hôm nay;
        // ngày lưu khác hôm nay nghĩa là seen-ids của hôm qua — flush
        // sẽ reset qua rollover, ở đây coi như rỗng).
        let stored_seen: HashSet<String> = match router.thread_store.get_data(thread_id).await {
            Ok(data) if data.topchat_date.as_deref() == Some(today.as_str()) => data
                .topchat_seen_message_ids
                .unwrap_or_default()
                .into_iter()
                .collect(),
            Ok(_) => HashSet::new(),
            Err(e) => {
                println!(
                    "[topchat] backfill: đọc dữ liệu nhóm {thread_id} lỗi: {e} — vẫn gộp đếm, bỏ qua dedup bền vững"
                );
                HashSet::new()
            }
        };
        let mut batch_seen: HashSet<String> = HashSet::new();
        let mut counts: HashMap<String, u64> = HashMap::new();
        let mut new_ids: Vec<String> = Vec::new();
        for row in group_rows {
            // Tin không có timestamp không chứng minh được là tin hôm
            // nay -> không đếm (JS history dùng receivedAt=0 nên bắt
            // buộc phải có timestamp trong ngày).
            let Some(ts_ms) = row.ts_ms else { continue };
            if let Some(id) = &row.msg_id {
                if stored_seen.contains(id) || !batch_seen.insert(id.clone()) {
                    continue;
                }
            }
            let countable = is_countable_topchat_message(
                &row.text,
                prefix,
                &row.uid,
                Some(ts_ms),
                has_topchat_content(&row.wrapped, &row.text),
                &today,
            );
            if !countable {
                continue;
            }
            *counts.entry(row.uid.clone()).or_insert(0) += 1;
            total_added += 1;
            if let Some(id) = &row.msg_id {
                new_ids.push(id.clone());
            }
        }
        let group_mark = if mark_groups.contains(thread_id) {
            mark.clone()
        } else {
            None
        };
        results.push(GroupBackfill {
            thread_id: thread_id.clone(),
            counts,
            new_ids,
            mark: group_mark,
        });
    }
    // Nhóm đã thấy ở trang trước nhưng không có trong trang này vẫn
    // phải nhận dấu coverage (đợt đã dừng) — note_history chỉ-dấu
    // (không đếm) để flush persist dấu cho nhóm đó.
    for thread_id in &mark_groups {
        if !by_group.contains_key(thread_id) {
            results.push(GroupBackfill {
                thread_id: thread_id.clone(),
                counts: HashMap::new(),
                new_ids: Vec::new(),
                mark: mark.clone(),
            });
        }
    }
    {
        let mut pending_guard = pending.lock().unwrap();
        for r in results {
            pending_guard.note_history(&r.thread_id, &today, r.counts, r.new_ids, r.mark);
        }
    }
    println!(
        "[topchat] backfill old_messages: +{total_added} tin, {} nhóm, trang {page_number}, lý do {}",
        by_group.len(),
        inspection.reason
    );
}


// ---------------------------------------------------------------------------
// Thiết lập nhóm (cache 60s) — prefix riêng, cờ anti, autokick, autodown,
// welcome/bye, bot_enabled. Đọc 1 lần rồi dùng chung cho phân loại lệnh,
// anti, autodown, autokick, welcome — thay cho việc mỗi đường tự đọc
// store (JSON store cache RAM nên rẻ, Supabase thì đỡ 1 GET/tin).
// ---------------------------------------------------------------------------

/// Thiết lập của 1 nhóm đã rút gọn cho vòng listen.
#[derive(Clone)]
struct GroupSettings {
    /// Prefix hiệu lực: prefix riêng của nhóm, fallback prefix toàn cục.
    prefix: String,
    bot_enabled: bool,
    flags: anti::AntiFlags,
    auto_kick: AutoKickConfig,
    autodown_enabled: bool,
    welcome: bool,
    bye: bool,
}

impl Default for GroupSettings {
    fn default() -> Self {
        Self {
            prefix: "/".to_string(),
            bot_enabled: false,
            flags: anti::AntiFlags::default(),
            auto_kick: AutoKickConfig::default(),
            autodown_enabled: false,
            welcome: false,
            bye: false,
        }
    }
}

/// Đọc cờ anti trong ThreadData theo key (21 key trong anti::ALL_KEYS) —
/// bản sao của `anti_flag` trong router (hàm đó không public).
fn anti_flag(data: &store::ThreadData, key: &str) -> bool {
    match key {
        "anti_card" => data.anti_card.unwrap_or(false),
        "anti_doodle" => data.anti_doodle.unwrap_or(false),
        "anti_file" => data.anti_file.unwrap_or(false),
        "anti_gif" => data.anti_gif.unwrap_or(false),
        "anti_danger_link" => data.anti_danger_link.unwrap_or(false),
        "anti_join" => data.anti_join.unwrap_or(false),
        "anti_link" => data.anti_link.unwrap_or(false),
        "anti_location" => data.anti_location.unwrap_or(false),
        "anti_nude" => data.anti_nude.unwrap_or(false),
        "anti_other" => data.anti_other.unwrap_or(false),
        "anti_photo" => data.anti_photo.unwrap_or(false),
        "anti_qr" => data.anti_qr.unwrap_or(false),
        "anti_reaction" => data.anti_reaction.unwrap_or(false),
        "anti_spam" => data.anti_spam.unwrap_or(false),
        "anti_undo" => data.anti_undo.unwrap_or(false),
        "anti_sticker" => data.anti_sticker.unwrap_or(false),
        "anti_sticker_spam" => data.anti_sticker_spam.unwrap_or(false),
        "anti_taghide" => data.anti_taghide.unwrap_or(false),
        "anti_video" => data.anti_video.unwrap_or(false),
        "anti_voice" => data.anti_voice.unwrap_or(false),
        "anti_word" => data.anti_word.unwrap_or(false),
        _ => data
            .anti_flags
            .as_ref()
            .and_then(|m| m.get(key).copied())
            .unwrap_or(false),
    }
}

async fn load_group_settings(
    router: &Router,
    thread_id: &str,
    global_prefix: &str,
) -> GroupSettings {
    // Một lần đọc duy nhất cho cả ThreadData và các key thô
    // (auto_kick/autodown...). Seed cache dùng chung để router/lệnh
    // phía sau không phải GET lại cùng record.
    let (raw, data) = match router.thread_store.store.get(thread_id).await {
        Ok(raw_text) => {
            let raw = raw_text
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or(Value::Null);
            let data = match raw_text
                .as_deref()
                .map(serde_json::from_str::<store::ThreadData>)
            {
                Some(Ok(data)) => {
                    store::threads::cache_data(
                        &router.thread_store.store,
                        thread_id,
                        data.clone(),
                    );
                    data
                }
                // Record không tồn tại: ThreadStore::get_data vốn trả
                // default và cache nó; JSON hỏng/parse lỗi thì không seed.
                None => {
                    let data = store::ThreadData::default();
                    store::threads::cache_data(
                        &router.thread_store.store,
                        thread_id,
                        data.clone(),
                    );
                    data
                }
                Some(Err(_)) => store::ThreadData::default(),
            };
            (raw, Some(data))
        }
        // GET lỗi: giữ fail behavior cũ và tuyệt đối không cache default.
        Err(_) => (Value::Null, None),
    };
    let mut settings = GroupSettings::default();
    settings.prefix = global_prefix.to_string();
    if let Some(d) = data.as_ref() {
        if let Some(p) = d.prefix.clone().filter(|p| !p.is_empty()) {
            settings.prefix = p;
        }
        settings.bot_enabled = d.bot_enabled.unwrap_or(false);
        for key in anti::ALL_KEYS {
            settings.flags.set(key, anti_flag(d, key));
        }
        settings.welcome =
            d.event_welcome.unwrap_or(false) || d.welcome.unwrap_or(false);
        // event_bye chưa từng được ghi (nhóm bật welcome trước bản fix
        // ghi đủ 3 cờ ở `run_welcome`) thì mặc định theo công tắc master
        // welcome — như JS `/welcome on|off` bật cả JOIN lẫn OUT. Không
        // có fallback này thì goodbye event của các nhóm cũ không bao giờ
        // chạy dù welcome đang bật.
        settings.bye = d
            .event_bye
            .unwrap_or_else(|| d.event_welcome.or(d.welcome).unwrap_or(false));
    }
    settings.auto_kick = AutoKickConfig::from_thread_json(&raw);
    settings.autodown_enabled = match raw.get("autodown") {
        Some(Value::Bool(b)) => *b,
        Some(o) => o
            .get("enabled")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        None => false,
    };
    settings
}

struct SettingsCache {
    map: Mutex<HashMap<String, (GroupSettings, Instant)>>,
    /// Một loader cho mỗi nhóm: burst đầu tiên không phát nhiều GET trùng
    /// lên JSON/Supabase khi tất cả event cùng gặp cache miss.
    load_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    global_prefix: String,
}

impl SettingsCache {
    fn new(global_prefix: String) -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            load_locks: Mutex::new(HashMap::new()),
            global_prefix,
        }
    }

    async fn get(&self, router: &Router, thread_id: &str) -> GroupSettings {
        {
            let map = self.map.lock().unwrap();
            if let Some((s, at)) = map.get(thread_id) {
                if at.elapsed() < SETTINGS_TTL {
                    return s.clone();
                }
            }
        }

        // Coalesce các lần cache miss cùng nhóm; nhóm khác vẫn nạp song song.
        let load_lock = {
            let mut locks = self.load_locks.lock().unwrap();
            if locks.len() > 4096 {
                // Bỏ lock không còn waiter/holder để map không tăng vô hạn.
                locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            }
            locks
                .entry(thread_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _load_guard = load_lock.lock().await;

        // Double-check sau khi lấy lock: event trước có thể vừa nạp xong.
        {
            let map = self.map.lock().unwrap();
            if let Some((s, at)) = map.get(thread_id) {
                if at.elapsed() < SETTINGS_TTL {
                    return s.clone();
                }
            }
        }

        let fresh = load_group_settings(router, thread_id, &self.global_prefix).await;
        self.map
            .lock()
            .unwrap()
            .insert(thread_id.to_string(), (fresh.clone(), Instant::now()));
        fresh
    }

    /// Xóa entry của 1 nhóm để lần `get` tới đọc lại từ store ngay
    /// thay vì chờ TTL 60s — panel gọi qua hook sau mỗi lần toggle
    /// anti/bot, và worker lệnh gọi sau mỗi lệnh đổi thiết lập nhóm
    /// (/bot on/off, /anti* on/off, /autokick...), nếu không toggle
    /// xong phải chờ tới 60s mới có hiệu lực ở đường thực thi
    /// (anti/autodown/autokick/welcome).
    fn invalidate(&self, thread_id: &str) {
        self.map.lock().unwrap().remove(thread_id);
    }
}

/// Ghi 1 key vào record thread (merge vào JSON cũ, giữ nguyên các key
/// khác) — bản sao của `set_raw_thread_key` trong router (hàm đó private).
async fn save_raw_thread_key(
    router: &Router,
    thread_id: &str,
    key: &str,
    value: Value,
) -> Result<(), String> {
    let raw = router
        .thread_store
        .store
        .get(thread_id)
        .await
        .map_err(|e| e.to_string())?;
    let mut v: Value = raw
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Object(Default::default()));
    let Some(obj) = v.as_object_mut() else {
        return Err("dữ liệu nhóm không phải object".to_string());
    };
    obj.insert(key.to_string(), value);
    let text = serde_json::to_string(&v).map_err(|e| e.to_string())?;
    router
        .thread_store
        .store
        .set(thread_id, &text)
        .await
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Anti runtime — state bền theo nhóm + cửa sổ tốc độ + echo/recall dùng
// chung cho cả tiến trình listen (thay cho MessageObserver chỉ-ghi-cờ
// của router: observer đó giữ rates/badwords riêng và không bao giờ thi
// hành gì).
// ---------------------------------------------------------------------------

struct AntiRuntimeInner {
    states: HashMap<String, anti::AntiState>,
    rates: anti::AntiRates,
    echo: anti::AntiSelfEcho,
    recall: anti::IntentionalRecall,
    /// Role bot trong nhóm (cache theo get_group_info).
    roles: HashMap<String, (anti::BotRole, Instant)>,
    /// Kết quả get_group_info đã bóc gridInfoMap (cache để khỏi gọi lại
    /// mỗi tin: dùng chung cho role bot + kiểm tra QTV nhóm).
    group_info: HashMap<String, (Value, Instant)>,
    /// Cache miss/lỗi ngắn hạn và single-flight khi nhiều pipeline cùng cần role.
    group_info_misses: HashMap<String, Instant>,
    group_info_locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Single-flight nạp anti_state: tránh nhiều event cùng đọc rồi ghi đè snapshot cũ.
    anti_state_load_locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Khóa tuần tự theo nhóm cho autokick (tương đương `runThreadQueue`
    /// của JS): 2 tin vi phạm liên tiếp trong 1 nhóm phải đọc violations
    /// nối tiếp nhau, không cùng đọc map cũ rồi cùng cảnh cáo lần 1/3.
    /// Map chỉ tăng theo số nhóm từng vi phạm; khóa lấy ra rồi giữ ngoài
    /// lock inner nên không chặn nhóm khác.
    autokick_locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

struct AntiRuntime {
    inner: tokio::sync::Mutex<AntiRuntimeInner>,
    badwords: Vec<String>,
}

impl AntiRuntime {
    fn new() -> Self {
        Self {
            inner: tokio::sync::Mutex::new(AntiRuntimeInner {
                states: HashMap::new(),
                rates: anti::AntiRates::default(),
                echo: anti::AntiSelfEcho::default(),
                recall: anti::IntentionalRecall::default(),
                roles: HashMap::new(),
                group_info: HashMap::new(),
                group_info_misses: HashMap::new(),
                group_info_locks: HashMap::new(),
                anti_state_load_locks: HashMap::new(),
                autokick_locks: HashMap::new(),
            }),
            badwords: anti::handle::load_badwords_file("assets/spam/badwords.txt"),
        }
    }

    /// Lấy (hoặc tạo) khóa tuần tự autokick của 1 nhóm. Chỉ giữ lock
    /// inner lúc lấy handle; task gọi mới giữ khóa nhóm qua await mạng.
    async fn autokick_lock(&self, thread_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.inner
            .lock()
            .await
            .autokick_locks
            .entry(thread_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Chạy 1 lần pipeline với state/rates/echo/recall của nhóm (giữ lock
    /// runtime chỉ trong lúc chạy logic thuần — không giữ qua await mạng).
    async fn with_input<O>(
        &self,
        thread_id: &str,
        event_type: anti::AntiEventType,
        event: &Value,
        is_group: bool,
        flags: &anti::AntiFlags,
        bot_role: anti::BotRole,
        bot_id: &str,
        allow_self_anti: bool,
        cached_undo: Option<&Value>,
        now_ms: u64,
        f: impl FnOnce(anti::AntiInput<'_>) -> O,
    ) -> O {
        let mut guard = self.inner.lock().await;
        let AntiRuntimeInner {
            states,
            rates,
            echo,
            recall,
            ..
        } = &mut *guard;
        let state = states.entry(thread_id.to_string()).or_default();
        f(anti::AntiInput {
            event_type,
            event,
            is_group,
            flags,
            state,
            rates,
            echo,
            recall,
            bot_role,
            bot_own_id: bot_id,
            allow_self_anti,
            cached_undo,
            badwords: &self.badwords,
            now_ms,
        })
    }
}

/// Nạp state Anti của nhóm từ store vào bộ nhớ (lần đầu gặp nhóm).
/// Key store `anti_state:<thread_id>` (xem anti::state).
async fn ensure_anti_state(rt: &AntiRuntime, router: &Router, thread_id: &str) {
    let load_lock = {
        let mut guard = rt.inner.lock().await;
        if guard.states.contains_key(thread_id) {
            return;
        }
        if guard.anti_state_load_locks.len() > 4096 {
            guard
                .anti_state_load_locks
                .retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        guard
            .anti_state_load_locks
            .entry(thread_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _load_guard = load_lock.lock().await;

    // Double-check sau lock: event khác có thể đã nạp state trong lúc chờ.
    if rt.inner.lock().await.states.contains_key(thread_id) {
        return;
    }
    let loaded = match router
        .thread_store
        .store
        .get(&anti::anti_state_key(thread_id))
        .await
    {
        Ok(Some(value)) => anti::from_json_str(&value),
        _ => anti::AntiState::default(),
    };
    let mut guard = rt.inner.lock().await;
    // Entry chỉ có thể được thêm trong task này hoặc qua nạp song song;
    // không ghi đè state đã có bất kể thứ tự hoàn tất request.
    guard.states.entry(thread_id.to_string()).or_insert(loaded);
}

async fn save_anti_state(
    rt: &AntiRuntime,
    router: &Router,
    thread_id: &str,
) -> Result<(), String> {
    let json = {
        let guard = rt.inner.lock().await;
        match guard.states.get(thread_id) {
            Some(state) => anti::to_json_string(state),
            None => return Ok(()),
        }
    };
    router
        .thread_store
        .store
        .set(&anti::anti_state_key(thread_id), &json)
        .await
        .map_err(|e| e.to_string())
}

/// Đọc gridInfoMap[gid] từ kết quả get_group_info của zalo (bản sao của
/// `group_info_of` trong router).
fn group_info_of(value: &Value, gid: &str) -> Option<Value> {
    value.get("gridInfoMap")?.get(gid).cloned()
}

/// Admin/support bot theo config — bản sao `Router::is_admin` /
/// `is_support` trong router (hai hàm đó private). Uid rỗng không bao
/// giờ là admin (config ship sẵn "" trong admin_bot).
fn is_privileged_uid(cfg: &config::Config, uid: &str) -> bool {
    !uid.is_empty()
        && (cfg.admin_bot.iter().any(|x| x == uid) || cfg.support_bot.iter().any(|x| x == uid))
}

/// So khớp id Zalo (chuỗi hoặc số) — bản sao `json_id_matches` trong router.
fn json_id_matches(v: &Value, target: &str) -> bool {
    if v.as_str() == Some(target) {
        return true;
    }
    if let Some(n) = v.as_u64() {
        return n.to_string() == target;
    }
    if let Some(n) = v.as_i64() {
        return n.to_string() == target;
    }
    false
}

/// Id có giá trị rỗng không — bản sao `json_id_nonempty` trong router.
fn json_id_nonempty(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(_)) => true,
        _ => false,
    }
}

/// Trạng thái QTV box của một uid — bản sao `group_admin_state` trong
/// router (port core/runtime/groupAdmin.js getGroupAdminState): creator
/// hoặc trong adminIds/admins → true; creator + danh sách admin đều có
/// mà không khớp → false (thành viên thường); thiếu dữ liệu → None
/// (không xác minh được; autokick theo JS `!== false` nên bỏ qua).
fn group_admin_state_of(info: Option<&Value>, uid: &str) -> Option<bool> {
    let info = info?;
    let creator = info.get("creatorId");
    let admins = info.get("adminIds").and_then(|v| v.as_array());
    let admins_obj = info.get("admins").and_then(|v| v.as_array());
    if let Some(c) = creator {
        if json_id_nonempty(Some(c)) && json_id_matches(c, uid) {
            return Some(true);
        }
    }
    if let Some(list) = admins {
        if list.iter().any(|x| json_id_matches(x, uid)) {
            return Some(true);
        }
    }
    if let Some(list) = admins_obj {
        if list.iter().any(|x| {
            json_id_matches(x, uid)
                || x.get("id").is_some_and(|id| json_id_matches(id, uid))
                || x.get("uid").is_some_and(|id| json_id_matches(id, uid))
        }) {
            return Some(true);
        }
    }
    if json_id_nonempty(creator) && (admins.is_some() || admins_obj.is_some()) {
        return Some(false);
    }
    None
}

/// Quyết định call-site autokick (đường chạy thật trong listen.rs, sau
/// khi tin đã khớp từ cấm): chỉ xử lý khi `action` khác NoAction VÀ
/// người gửi không được miễn trừ (xem [`autokick_exempt`]). Tách riêng
/// thành hàm thuần để test hồi quy được: QTV/admin/bot → false (bỏ qua,
/// không cảnh cáo, không kick); thành viên thường đã xác minh chắc chắn
/// không phải QTV → true.
fn autokick_should_process(
    is_self: bool,
    is_privileged: bool,
    group_admin: Option<bool>,
    action: &AutoKickEventAction,
) -> bool {
    !matches!(action, AutoKickEventAction::NoAction)
        && !autokick_exempt(is_self, is_privileged, group_admin)
}

/// Thông tin nhóm đã cache (5 phút); lỗi thì trả None (caller fail-closed:
/// không xác minh được role thì pipeline tự bỏ qua bước cần QTV).
async fn cached_group_info(
    rt: &AntiRuntime,
    bot: &ZaloBot,
    thread_id: &str,
) -> Option<Value> {
    // Cache hit/miss nhanh và lấy single-flight lock theo nhóm. Nhóm khác
    // vẫn fetch song song, Anti + autokick cùng nhóm chỉ tạo một request.
    let load_lock = {
        let mut guard = rt.inner.lock().await;
        if let Some((value, at)) = guard.group_info.get(thread_id) {
            if at.elapsed() < GROUP_INFO_TTL {
                return Some(value.clone());
            }
        }
        if guard
            .group_info_misses
            .get(thread_id)
            .is_some_and(|at| at.elapsed() < GROUP_INFO_MISS_TTL)
        {
            return None;
        }
        if guard.group_info_locks.len() > 4096 {
            guard
                .group_info_locks
                .retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        if guard.group_info_misses.len() > 4096 {
            guard
                .group_info_misses
                .retain(|_, at| at.elapsed() < GROUP_INFO_MISS_TTL);
        }
        guard
            .group_info_locks
            .entry(thread_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _load_guard = load_lock.lock().await;

    // Double-check sau khi lấy khóa: pipeline khác có thể vừa nạp xong.
    {
        let guard = rt.inner.lock().await;
        if let Some((value, at)) = guard.group_info.get(thread_id) {
            if at.elapsed() < GROUP_INFO_TTL {
                return Some(value.clone());
            }
        }
        if guard
            .group_info_misses
            .get(thread_id)
            .is_some_and(|at| at.elapsed() < GROUP_INFO_MISS_TTL)
        {
            return None;
        }
    }

    let info = match bot.get_group_info(vec![thread_id.to_string()]).await {
        Ok(value) => group_info_of(&value, thread_id),
        Err(error) => {
            tracing::warn!(
                target: "anti",
                group = %thread_id,
                error = %error,
                "get_group_info lỗi — cooldown ngắn, không kick khi chưa xác minh role"
            );
            None
        }
    };
    let mut guard = rt.inner.lock().await;
    match &info {
        Some(value) => {
            guard
                .group_info
                .insert(thread_id.to_string(), (value.clone(), Instant::now()));
            guard.group_info_misses.remove(thread_id);
        }
        None => {
            guard.group_info.remove(thread_id);
            guard
                .group_info_misses
                .insert(thread_id.to_string(), Instant::now());
        }
    }
    info
}

/// Giá trị `group_info` đã cache của 1 nhóm (CHỈ đọc, không fetch —
/// khác `cached_group_info` ở trên, hàm đó FETCH khi miss). Dùng cho
/// log chi tiết + seed tên nhóm sang cache router.
async fn cached_group_info_value(rt: &AntiRuntime, thread_id: &str) -> Option<Value> {
    let guard = rt.inner.lock().await;
    let (v, at) = guard.group_info.get(thread_id)?;
    if at.elapsed() >= GROUP_INFO_TTL {
        return None;
    }
    Some(v.clone())
}

/// Tên nhóm, CHỈ đọc cache `group_info` của anti runtime (đã nạp bởi
/// `resolve_bot_role` trên đường tin nhắn). Miss/hết TTL → None.
async fn cached_group_name(rt: &AntiRuntime, thread_id: &str) -> Option<String> {
    let v = cached_group_info_value(rt, thread_id).await?;
    let name = group_name_of_info(&v);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Tên nhóm cho log (khung chat/latency): thử cache anti trước rồi
/// cache router, đều miss → trả ID số. Chỉ đọc cache, KHÔNG fetch.
async fn group_name_for_log(
    rt: &AntiRuntime,
    router: &Router,
    thread_id: &str,
) -> String {
    if let Some(name) = cached_group_name(rt, thread_id).await {
        return name;
    }
    if let Some(name) = router.cached_group_name(thread_id).await {
        return name;
    }
    thread_id.to_string()
}

/// Uid người gửi trích từ event thô (`data.uidFrom` / `uidFrom`).
fn uid_of_event(event: &Value) -> String {
    let data = event.get("data").unwrap_or(event);
    data.get("uidFrom")
        .or_else(|| data.get("uid_from"))
        .or_else(|| event.get("uidFrom"))
        .and_then(value_to_string)
        .unwrap_or_default()
}

/// Context chi tiết cho log anti (đã resolve 1 lần trong enforce_anti,
/// truyền xuống execute_anti_actions để log tóm tắt khi xử lý xong).
/// Tất cả đều trích từ event / đọc cache, KHÔNG gọi API.
struct AntiLogCtx {
    sender: String,
    group_name: String,
    time_hms: String,
    content: String,
}

/// Nội dung text của tin nhắn trích từ event thô — cùng cách
/// `parse_message_event` lấy text (`data.content` là chuỗi, hoặc
/// object thì lấy `title`). Tin không có text (ảnh/sticker/voice)
/// trả "".
fn event_text(event: &Value) -> String {
    let data = event.get("data").unwrap_or(event);
    match data.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => o
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

/// Context chi tiết cho log anti: tên người gửi, tên nhóm, giờ VN của
/// tin nhắn, nội dung (~200 ký tự, 1 dòng). Tên gửi fallback về uid
/// ("" → "-"); tên nhóm fallback về ID số; giờ fallback về `now_ms`
/// khi event không có timestamp.
async fn anti_log_ctx(
    rt: &AntiRuntime,
    thread_id: &str,
    event: &Value,
    now_ms: u64,
) -> AntiLogCtx {
    let uid = uid_of_event(event);
    let sender = display_name_of(event, &uid);
    let sender = if sender.trim().is_empty() {
        "-".to_string()
    } else {
        sender
    };
    let group_name = cached_group_name(rt, thread_id)
        .await
        .unwrap_or_else(|| thread_id.to_string());
    let time_hms = message_timestamp_ms(event)
        .map(|ts| vietnam_time_hms_from_unix(ts / 1000))
        .unwrap_or_else(|| vietnam_time_hms_from_unix(now_ms / 1000));
    let content = commands::syscmds::log_snippet(&event_text(event));
    AntiLogCtx {
        sender,
        group_name,
        time_hms,
        content,
    }
}

async fn resolve_bot_role(rt: &AntiRuntime, bot: &ZaloBot, thread_id: &str) -> anti::BotRole {
    {
        let guard = rt.inner.lock().await;
        if let Some((role, at)) = guard.roles.get(thread_id) {
            if at.elapsed() < GROUP_INFO_TTL {
                return *role;
            }
        }
    }
    // get_group_info lỗi / không có info: KHÔNG cache role Unknown
    // (cache 5 phút sẽ làm anti chết sau 1 lần lỗi mạng) — lần gọi sau
    // fetch lại ngay.
    let Some(info) = cached_group_info(rt, bot, thread_id).await else {
        return anti::BotRole::Unknown;
    };
    let role = anti::bot_role_of(Some(&info), &bot.uid);
    rt.inner
        .lock()
        .await
        .roles
        .insert(thread_id.to_string(), (role, Instant::now()));
    role
}

fn to_send_mentions(mentions: &[NoticeMention]) -> Vec<SendMention> {
    mentions
        .iter()
        .map(|m| SendMention {
            uid: m.uid.clone(),
            pos: m.pos as i64,
            len: m.len as i64,
        })
        .collect()
}

/// Ghi nhớ echo key của tin Anti vừa gửi để khi tin đó dội về qua
/// self_listen thì pipeline không xử lý lại chính tin của mình.
async fn remember_echo(rt: &AntiRuntime, thread_id: &str, text: &str, now_ms: u64) {
    let mut guard = rt.inner.lock().await;
    guard
        .echo
        .remember(thread_id, &serde_json::json!({"content": text}), now_ms);
}

/// Đuôi file cho file tạm khôi phục: GIF thật (magic GIF87a/GIF89a)
/// phải giữ đuôi `.gif` để upstream `send_message_options` tách sang
/// đường `gif?` riêng — file tạm khôi phục GIF đã thu hồi trước đây
/// tên `...anti_undo_<ts>.dat` (không đuôi) nên GIF bị gửi qua đường
/// ảnh và flatten thành tĩnh. Chỉ sniff magic bytes, không tin
/// URL/header (tránh gắn nhầm `.gif` cho file khác).
fn restore_temp_gif_suffix(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        ".gif"
    } else {
        ""
    }
}

/// Tải 1 URL về file tạm (cho khôi phục ảnh/file đã thu hồi). Trả đường
/// dẫn file tạm; caller gửi xong thì xóa.
async fn download_to_temp(url: &str, hint: &str) -> Result<PathBuf, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("không tạo được HTTP client: {e}"))?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("không tải được {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("tải {url} trả HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("không đọc được {url}: {e}"))?;
    if bytes.len() > 50_000_000 {
        return Err(format!("file {url} quá lớn ({} bytes)", bytes.len()));
    }
    let safe_hint: String = hint
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .take(40)
        .collect();
    let path = std::env::temp_dir().join(format!(
        "restore-{}-{}-{}{}",
        std::process::id(),
        now_ms(),
        if safe_hint.is_empty() { "file" } else { &safe_hint },
        restore_temp_gif_suffix(&bytes)
    ));
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| format!("không ghi được file tạm {}: {e}", path.display()))?;
    Ok(path)
}

enum CollectedNotice {
    Violation(anti::handle::ViolationNoticeData),
    Nude(anti::handle::NudeNoticeData),
    Join(anti::handle::JoinNoticeData),
    Reaction(anti::handle::ReactionNoticeData),
}

/// Spec thẻ Canvas cho 1 notice Anti — thuần, test được (cùng shape với
/// `send_anti_notice` của router: card Aurora, chip ANTI, footer JOHNTRAN).
fn anti_notice_card_spec(
    title: &str,
    subtitle: &str,
    chip: &str,
    member_line: &str,
    status_line: &str,
) -> Value {
    serde_json::json!({
        "type": "card",
        "title": title,
        "subtitle": subtitle,
        "theme": "Aurora Cyber",
        "brand": "JOHNTRAN",
        "chip": chip,
        "rows": [{
            "label": "THÀNH VIÊN VI PHẠM",
            "lines": [member_line, status_line]
        }],
        "footer": "JOHNTRAN • GROUP SECURITY"
    })
}

/// Dòng trạng thái cảnh cáo/kick trên thẻ notice — thuần, test được.
fn anti_warning_status(
    warned_count: Option<u8>,
    should_kick: bool,
    kick: &KickReport,
    bot_authored: bool,
) -> String {
    if bot_authored {
        return "Tin do bot gửi — chỉ thu hồi, không cảnh cáo.".to_string();
    }
    if should_kick {
        if kick.attempted && !kick.succeeded {
            return "Đã đủ 3 lần cảnh cáo — kick chưa thành công, sẽ thử lại lần sau."
                .to_string();
        }
        return "Đã đủ 3 lần cảnh cáo — đã kick khỏi nhóm.".to_string();
    }
    match warned_count {
        Some(n) => format!("Cảnh cáo lần {n}/3 — tái phạm lần 4 sẽ bị kick."),
        None => "Đã xử lý vi phạm.".to_string(),
    }
}

/// Gửi 1 notice Anti bằng thẻ Canvas Aurora + caption tag thật
/// (`@Tên\nJOHNTRAN\n<nội dung>` qua `tag_caller_reply`, cùng luật tag
/// như mọi reply lệnh — trước đây notice vi phạm chỉ là text thuần, trái
/// luật bot thuần card Canvas). Trả `true` khi thẻ đã gửi; `false` khi
/// vẽ/ghi/gửi lỗi để caller rơi về text cũ (không bao giờ mất notice
/// vì Canvas lỗi). `caption_text` là text notice đầy đủ; `member_uid`
/// rỗng thì gửi card không tag (như text cũ).
async fn send_anti_notice_card(
    rt: &AntiRuntime,
    bot: &ZaloBot,
    thread_id: &str,
    title: &str,
    subtitle: &str,
    chip: &str,
    member_name: &str,
    member_uid: &str,
    status_line: &str,
    caption_text: &str,
    now_ms: u64,
) -> bool {
    let spec = anti_notice_card_spec(title, subtitle, chip, member_name, status_line);
    let jpg = match canvas::render_jpeg(&spec) {
        Ok(jpg) => jpg,
        Err(e) => {
            println!("[anti] vẽ thẻ notice lỗi: {e}");
            return false;
        }
    };
    let path = std::env::temp_dir().join(format!(
        "anti-notice-{thread_id}-{}.jpg",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    if let Err(e) = std::fs::write(&path, &jpg) {
        println!("[anti] ghi thẻ notice lỗi: {e}");
        return false;
    }
    // Caption qua tag_caller_reply để có `@Tên\nJOHNTRAN\n...` + mention
    // thật như mọi reply lệnh; uid rỗng thì giữ caption gốc, không tag.
    let (caption, mentions) = if member_uid.is_empty() {
        (caption_text.to_string(), Vec::new())
    } else {
        match tag_caller_reply(
            Reply::Attachment {
                text: caption_text.to_string(),
                file: path.clone(),
            },
            member_uid,
            member_name,
        ) {
            Reply::Attachment { text, .. } => (text, Vec::new()),
            Reply::AttachmentWithMentions {
                text, mentions, ..
            } => (text, mentions),
            _ => (caption_text.to_string(), Vec::new()),
        }
    };
    // Text-first như mọi reply lệnh: caption đầy đủ (tag + JOHNTRAN +
    // nội dung) gửi trước bằng text, thẻ ảnh gửi sau bằng file gốc
    // ORIGINAL (đường HD `send_attachment_with_caption` đã xóa).
    // Text gửi được thì notice đã tới tay — trả true dù ảnh lỗi để
    // caller không gửi text trùng; text lỗi mới trả false để caller
    // fallback text cũ.
    if bot
        .send_message_with_mentions(thread_id, &caption, &mentions, true)
        .await
        .is_err()
    {
        println!("[anti] gửi text notice lỗi");
        return false;
    }
    if bot
        .send_file_original(thread_id, &path.to_string_lossy(), true)
        .await
        .is_err()
    {
        println!("[anti] gửi thẻ notice lỗi (text đã gửi)");
    }
    // JS xóa ảnh Canvas sau 60s.
    let cleanup_path = path.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let _ = std::fs::remove_file(&cleanup_path);
    });
    remember_echo(rt, thread_id, &caption, now_ms).await;
    true
}

/// Thi hành các [`anti::AntiAction`] theo đúng thứ tự pipeline trả về:
/// xóa/kick trước (gom report), áp dụng bước dọn state chỉ khi kick ngay
/// trước đó thành công, rồi mới lưu state + render/gửi notice (notice cần
/// biết kết quả xóa/kick + lỗi lưu state).
async fn execute_anti_actions(
    rt: &AntiRuntime,
    router: &Router,
    bot: &ZaloBot,
    thread_id: &str,
    actions: Vec<anti::AntiAction>,
    plan_state_changed: bool,
    now_ms: u64,
    log_ctx: &AntiLogCtx,
) -> HashSet<String> {
    // Lý do vi phạm lấy từ notice trong actions (violation có `reason`,
    // nude thì chỉ có điểm số) — dùng cho dòng tóm tắt cuối hàm.
    let reason = actions
        .iter()
        .find_map(|a| match a {
            anti::AntiAction::SendViolationNotice { data, .. } => Some(data.reason.clone()),
            anti::AntiAction::SendNudeNotice { data, .. } => {
                Some(format!("ảnh nhạy cảm ({}%)", data.score_pct))
            }
            _ => None,
        })
        .unwrap_or_else(|| "-".to_string());
    let mut delete = DeleteReport::default();
    let mut kick = KickReport::default();
    let mut kicked: HashSet<String> = HashSet::new();
    let mut last_kick_ok = false;
    let mut clear_changed = false;
    let mut notices: Vec<CollectedNotice> = Vec::new();
    for action in actions {
        match action {
            anti::AntiAction::DeleteMessage {
                thread_id: tid,
                target,
                bot_authored,
            } => {
                if target.cli_msg_id.is_empty() && target.msg_id.is_empty() {
                    delete.attempted += 1;
                    if delete.first_error.is_none() {
                        delete.first_error = Some("thiếu id tin nhắn để xóa".to_string());
                    }
                    continue;
                }
                delete.attempted += 1;
                let res = if bot_authored {
                    // Tin do bot gửi phải dùng endpoint undo (delete
                    // upstream từ chối trường hợp này).
                    bot.undo_message(&tid, &target.cli_msg_id, &target.msg_id, true)
                        .await
                        .map(|_| ())
                } else {
                    bot.delete_message(
                        &tid,
                        &target.cli_msg_id,
                        &target.msg_id,
                        &target.uid_from,
                        true,
                    )
                    .await
                    .map(|_| ())
                };
                match res {
                    Ok(()) => {
                        delete.deleted += 1;
                        if bot_authored {
                            // Đăng ký thu hồi chủ động để anti-recall
                            // không khôi phục lại chính tin bot vừa thu hồi.
                            let mut guard = rt.inner.lock().await;
                            guard
                                .recall
                                .remember(&tid, &target.cli_msg_id, now_ms);
                        }
                    }
                    Err(e) => {
                        if delete.first_error.is_none() {
                            delete.first_error = Some(e);
                        }
                    }
                }
            }
            anti::AntiAction::KickMember {
                thread_id: tid,
                user_id,
            } => {
                kick.attempted = true;
                match bot
                    .remove_user_from_group(vec![user_id.clone()], &tid)
                    .await
                {
                    Ok(resp) if resp.error_members.is_empty() => {
                        kick.succeeded = true;
                        last_kick_ok = true;
                        kicked.insert(user_id.clone());
                    }
                    Ok(resp) => {
                        kick.succeeded = false;
                        last_kick_ok = false;
                        kick.error = Some(format!(
                            "kick lỗi: {}",
                            resp.error_members.join(", ")
                        ));
                    }
                    Err(e) => {
                        kick.succeeded = false;
                        last_kick_ok = false;
                        kick.error = Some(e);
                    }
                }
            }
            anti::AntiAction::ClearWarning {
                warnings_key,
                user_id,
            } => {
                // Chỉ dọn counter khi kick ngay trước đó thành công
                // (kick lỗi thì giữ counter = 3 để thử lại lần sau).
                if last_kick_ok {
                    let mut guard = rt.inner.lock().await;
                    if let Some(state) = guard.states.get_mut(thread_id) {
                        anti::clear_warning(state, &warnings_key, &user_id);
                        clear_changed = true;
                    }
                }
            }
            anti::AntiAction::ClearJoinRecord { user_id } => {
                if last_kick_ok {
                    let mut guard = rt.inner.lock().await;
                    if let Some(state) = guard.states.get_mut(thread_id) {
                        anti::clear_join(state, &user_id);
                        clear_changed = true;
                    }
                }
            }
            anti::AntiAction::SendText {
                thread_id: tid,
                text,
                mentions,
            } => {
                if let Err(e) = bot
                    .send_message_with_mentions(&tid, &text, &to_send_mentions(&mentions), true)
                    .await
                {
                    println!("[anti] gửi text lỗi: {e}");
                }
            }
            anti::AntiAction::SendViolationNotice { data, .. } => {
                notices.push(CollectedNotice::Violation(data));
            }
            anti::AntiAction::SendNudeNotice { data, .. } => {
                notices.push(CollectedNotice::Nude(data));
            }
            anti::AntiAction::SendJoinNotice { data, .. } => {
                notices.push(CollectedNotice::Join(data));
            }
            anti::AntiAction::SendReactionNotice { data, .. } => {
                notices.push(CollectedNotice::Reaction(data));
            }
            anti::AntiAction::RecordRecall { msg } => {
                // Ghi lịch sử thu hồi của nhóm (để `/antirecall xem` đọc
                // lại). Không gửi gì về nhóm; lỗi ghi chỉ log trong
                // record_recall, không chặn các action khôi phục sau đó.
                router.record_recall(thread_id, msg).await;
            }
            anti::AntiAction::SendRestoreText {
                thread_id: tid,
                text,
            } => match bot.send_message(&tid, &text, true).await {
                Ok(_) => remember_echo(rt, &tid, &text, now_ms).await,
                Err(e) => println!("[anti-recall] gửi text khôi phục lỗi: {e}"),
            },
            anti::AntiAction::SendRestorePhoto {
                thread_id: tid,
                text,
                image_url,
            } => match download_to_temp(&image_url, "photo").await {
                Ok(path) => {
                    let p = path.to_string_lossy().to_string();
                    // Text giải thích (ai thu hồi/lúc nào) gửi TRƯỚC
                    // dạng text riêng, ảnh khôi phục gửi sau qua
                    // ORIGINAL (GIF động giữ send_gif).
                    if let Err(e) = bot.send_message(&tid, &text, true).await {
                        println!("[anti-recall] gửi text khôi phục lỗi: {e}");
                    }
                    let r = match zalo::media_send_kind(&path) {
                        zalo::MediaSendKind::Gif => bot
                            .send_gif(&tid, &p, "", true)
                            .await
                            .map(|_| ()),
                        _ => bot
                            .send_file_original(&tid, &p, true)
                            .await
                            .map(|_| ()),
                    };
                    if let Err(e) = r {
                        println!("[anti-recall] gửi ảnh khôi phục lỗi: {e}");
                    }
                    let _ = tokio::fs::remove_file(&path).await;
                }
                Err(e) => println!("[anti-recall] tải ảnh khôi phục lỗi: {e}"),
            },
            anti::AntiAction::SendRestoreVideo {
                thread_id: tid,
                video_url,
                thumbnail_url,
                duration,
                width,
                height,
            } => {
                if let Err(e) = bot
                    .send_video(
                        &video_url,
                        thumbnail_url.as_deref().unwrap_or(""),
                        None,
                        duration as i64,
                        width as i64,
                        height as i64,
                        &tid,
                        true,
                    )
                    .await
                {
                    println!("[anti-recall] gửi video khôi phục lỗi: {e}");
                }
            }
            anti::AntiAction::SendRestoreSticker {
                thread_id: tid,
                sticker_id,
                cate_id,
                sticker_type,
            } => {
                let sid = sticker_id.parse::<i64>().unwrap_or(0);
                if let Err(e) = bot
                    .send_sticker(sid, cate_id, sticker_type, &tid, true)
                    .await
                {
                    println!("[anti-recall] gửi sticker khôi phục lỗi: {e}");
                }
            }
            anti::AntiAction::SendRestoreVoice {
                thread_id: tid,
                voice_url,
            } => {
                if let Err(e) = bot.send_voice(&tid, &voice_url, None, true).await {
                    println!("[anti-recall] gửi voice khôi phục lỗi: {e}");
                }
            }
            anti::AntiAction::SendRestoreLink {
                thread_id: tid,
                text,
                link,
            } => {
                if let Err(e) = bot.send_link(Some(text.as_str()), &link, &tid, true).await {
                    println!("[anti-recall] gửi link khôi phục lỗi: {e}");
                }
            }
            anti::AntiAction::SendRestoreCard {
                thread_id: tid,
                user_id,
            } => {
                if let Err(e) = bot.send_card(&user_id, None, &tid, true).await {
                    println!("[anti-recall] gửi danh thiếp khôi phục lỗi: {e}");
                }
            }
            anti::AntiAction::SendRestoreFile {
                thread_id: tid,
                text: _,
                file_url,
                file_name_hint,
            } => match download_to_temp(&file_url, &file_name_hint).await {
                Ok(path) => {
                    let p = path.to_string_lossy().to_string();
                    let r = match zalo::media_send_kind(&path) {
                        zalo::MediaSendKind::Gif => bot
                            .send_gif(&tid, &p, "", true)
                            .await
                            .map(|_| ()),
                        _ => bot
                            .send_file_original(&tid, &p, true)
                            .await
                            .map(|_| ()),
                    };
                    if let Err(e) = r {
                        println!("[anti-recall] gửi file khôi phục lỗi: {e}");
                    }
                    let _ = tokio::fs::remove_file(&path).await;
                }
                Err(e) => println!("[anti-recall] tải file khôi phục lỗi: {e}"),
            },
        }
    }
    // Lưu state TRƯỚC khi gửi notice (đúng JS: counter lưu trước khi báo).
    // Lỗi lưu được đưa vào notice để người dùng biết bot chưa kick vì
    // chưa lưu được cảnh cáo.
    let persist_error = if plan_state_changed || clear_changed {
        save_anti_state(rt, router, thread_id).await.err()
    } else {
        None
    };
    if let Some(e) = &persist_error {
        println!("[anti] lưu state nhóm {thread_id} lỗi: {e}");
    }
    for notice in notices {
        match notice {
            CollectedNotice::Violation(mut data) => {
                data.persist_error = persist_error.clone();
                let (text, mentions) = render_violation_notice(&data, &delete, &kick);
                let chip = if data.should_kick {
                    "ANTI / KICK"
                } else {
                    "ANTI / CẢNH CÁO"
                };
                let status =
                    anti_warning_status(data.warned_count, data.should_kick, &kick, data.bot_authored);
                // Thẻ Canvas trước, text cũ làm fallback (không mất notice).
                let sent_card = send_anti_notice_card(
                    rt,
                    bot,
                    thread_id,
                    "CẢNH BÁO ANTI",
                    &data.reason,
                    chip,
                    &data.member_name,
                    &data.member_uid,
                    &status,
                    &text,
                    now_ms,
                )
                .await;
                if sent_card {
                    continue;
                }
                if let Err(e) = bot
                    .send_message_with_mentions(
                        thread_id,
                        &text,
                        &to_send_mentions(&mentions),
                        true,
                    )
                    .await
                {
                    println!("[anti] gửi notice vi phạm lỗi: {e}");
                } else {
                    remember_echo(rt, thread_id, &text, now_ms).await;
                }
            }
            CollectedNotice::Nude(mut data) => {
                data.persist_error = persist_error.clone();
                data.cleanup_error = persist_error.clone();
                let (text, mentions) = render_nude_notice(&data, &delete, &kick);
                let chip = if data.should_kick {
                    "ANTI / KICK"
                } else {
                    "ANTI / CẢNH CÁO"
                };
                let subtitle = format!(
                    "AI phát hiện ảnh vi phạm (điểm sexual {}%).",
                    data.score_pct
                );
                let status =
                    anti_warning_status(data.warned_count, data.should_kick, &kick, data.bot_authored);
                let sent_card = send_anti_notice_card(
                    rt,
                    bot,
                    thread_id,
                    "CẢNH BÁO ANTI",
                    &subtitle,
                    chip,
                    &data.member_name,
                    &data.member_uid,
                    &status,
                    &text,
                    now_ms,
                )
                .await;
                if sent_card {
                    continue;
                }
                if let Err(e) = bot
                    .send_message_with_mentions(
                        thread_id,
                        &text,
                        &to_send_mentions(&mentions),
                        true,
                    )
                    .await
                {
                    println!("[anti] gửi notice nude lỗi: {e}");
                } else {
                    remember_echo(rt, thread_id, &text, now_ms).await;
                }
            }
            CollectedNotice::Join(data) => {
                let text = render_join_notice(&data, &kick);
                if text.is_empty() {
                    continue;
                }
                let chip = if data.should_kick {
                    "ANTI / KICK"
                } else {
                    "ANTI / CẢNH CÁO"
                };
                let status = anti_warning_status(
                    data.warned_count,
                    data.should_kick,
                    &kick,
                    false,
                );
                let sent_card = send_anti_notice_card(
                    rt,
                    bot,
                    thread_id,
                    "CẢNH BÁO ANTI",
                    &text,
                    chip,
                    &data.member_name,
                    &data.member_uid,
                    &status,
                    &text,
                    now_ms,
                )
                .await;
                if sent_card {
                    continue;
                }
                if let Err(e) = bot
                    .send_message_with_mentions(
                        thread_id,
                        &text,
                        &[],
                        true,
                    )
                    .await
                {
                    println!("[anti] gửi notice join lỗi: {e}");
                } else {
                    remember_echo(rt, thread_id, &text, now_ms).await;
                }
            }
            CollectedNotice::Reaction(data) => {
                let (text, mentions) = render_reaction_notice(&data, &kick);
                if text.is_empty() {
                    continue;
                }
                let chip = if data.should_kick {
                    "ANTI / KICK"
                } else {
                    "ANTI / CẢNH CÁO"
                };
                let status =
                    anti_warning_status(data.warned_count, data.should_kick, &kick, false);
                let sent_card = send_anti_notice_card(
                    rt,
                    bot,
                    thread_id,
                    "CẢNH BÁO ANTI",
                    "Phát hiện spam cảm xúc (hơn 5 reaction trong 10 giây).",
                    chip,
                    &data.member_name,
                    &data.member_uid,
                    &status,
                    &text,
                    now_ms,
                )
                .await;
                if sent_card {
                    continue;
                }
                if let Err(e) = bot
                    .send_message_with_mentions(
                        thread_id,
                        &text,
                        &to_send_mentions(&mentions),
                        true,
                    )
                    .await
                {
                    println!("[anti] gửi notice reaction lỗi: {e}");
                } else {
                    remember_echo(rt, thread_id, &text, now_ms).await;
                }
            }
        }
    }
    // Tóm tắt xử lý (user 2026-11-28: log anti phải thấy tin bị xóa/chặn
    // + lý do): chỉ log khi thật sự đã xóa hoặc kick (cảnh cáo đơn lẻ
    // đã có notice gửi về nhóm). Giữ nguyên field cũ không có — dòng
    // này mới hoàn toàn nên dùng đúng field đã chốt (group/group_name/
    // sender/time/noi_dung) + kết quả xử lý; ghi thêm vào file ngày.
    if delete.attempted > 0 || kick.attempted {
        let err = delete
            .first_error
            .clone()
            .or_else(|| kick.error.clone())
            .unwrap_or_default();
        tracing::warn!(target: "anti", group = %thread_id, group_name = %log_ctx.group_name, sender = %log_ctx.sender, time = %log_ctx.time_hms, noi_dung = %log_ctx.content, xoa = format!("{}/{}", delete.deleted, delete.attempted), kick = kick.succeeded, ly_do = %reason, loi = %err, "Anti đã xử lý tin vi phạm");
        commands::daily_log::append_daily_log(&format!(
            "{} [anti] Anti đã xử lý tin vi phạm group={} group_name=\"{}\" sender=\"{}\" xoa={}/{} kick={} ly_do=\"{}\" noi_dung=\"{}\"{}",
            log_ctx.time_hms,
            thread_id,
            log_ctx.group_name,
            log_ctx.sender,
            delete.deleted,
            delete.attempted,
            kick.succeeded,
            reason,
            log_ctx.content,
            if err.is_empty() { String::new() } else { format!(" loi=\"{err}\"") }
        ));
    }
    kicked
}

enum AntiContinuation {
    Url(anti::PendingUrlScan),
    Ai(anti::PendingAiCheck),
    Qr(anti::PendingQrDecode),
}

/// Chạy pipeline Anti thật cho 1 sự kiện (tin nhắn / reaction / join /
/// undo): plan → các bước tiếp tục (quét URL bằng Zalo scanURL, kiểm duyệt
/// ảnh bằng OpenAI Moderations, giải mã QR) → thi hành actions.
/// Chỉ gọi khi nhóm đã bật bot; cờ liên quan tắt hết thì trả ngay.
#[allow(clippy::too_many_arguments)]
async fn enforce_anti(
    rt: &AntiRuntime,
    router: &Router,
    bot: &ZaloBot,
    thread_id: &str,
    event_type: anti::AntiEventType,
    event: Value,
    flags: &anti::AntiFlags,
    allow_self_anti: bool,
    cached_undo: Option<Value>,
    now_ms: u64,
) -> HashSet<String> {
    if !flags.any_relevant(event_type) {
        return HashSet::new();
    }
    let bot_role = resolve_bot_role(rt, bot, thread_id).await;
    // Seed tên nhóm sang cache router để log [slow]/latency của lệnh sau
    // trong nhóm hiện tên (chỉ đọc lại cache anti vừa nạp, KHÔNG fetch).
    if let Some(info) = cached_group_info_value(rt, thread_id).await {
        router.seed_group_info(thread_id, &info).await;
    }
    ensure_anti_state(rt, router, thread_id).await;
    let mut outcome = rt
        .with_input(
            thread_id,
            event_type,
            &event,
            true,
            flags,
            bot_role,
            &bot.uid,
            allow_self_anti,
            cached_undo.as_ref(),
            now_ms,
            anti::plan_anti_event,
        )
        .await;
    // Vòng tiếp tục: plan có thể dừng ở bước cần dịch vụ ngoài (tối đa 4
    // vòng; bước nào lỗi thì đi tiếp như JS khi AI/QR lỗi — không chặn
    // các bước sau).
    for _ in 0..4 {
        let cont = match &outcome {
            anti::AntiOutcome::NeedUrlScan(p) => Some(AntiContinuation::Url(p.clone())),
            anti::AntiOutcome::NeedAiCheck(p) => Some(AntiContinuation::Ai(p.clone())),
            anti::AntiOutcome::NeedQrDecode(p) => Some(AntiContinuation::Qr(p.clone())),
            _ => None,
        };
        let Some(cont) = cont else {
            break;
        };
        outcome = match cont {
            AntiContinuation::Url(pending) => {
                let mut unsafe_url: Option<String> = None;
                for url in &pending.urls {
                    match bot.scan_url(url).await {
                        Ok(resp) => {
                            if anti::url_scan::scan_result_is_unsafe(&resp) {
                                unsafe_url = Some(url.clone());
                                break;
                            }
                        }
                        Err(e) => {
                            println!(
                                "[anti] scanURL lỗi cho {url}: {e} — coi như an toàn để pipeline tiếp tục"
                            );
                        }
                    }
                }
                rt.with_input(
                    thread_id,
                    event_type,
                    &event,
                    true,
                    flags,
                    bot_role,
                    &bot.uid,
                    allow_self_anti,
                    cached_undo.as_ref(),
                    now_ms,
                    |input| anti::apply_url_scan(input, pending, unsafe_url),
                )
                .await
            }
            AntiContinuation::Ai(pending) => {
                let (explicit, score) = match anti::AiCheckConfig::from_env() {
                    Ok(ai_cfg) => {
                        // Ghi nhận 1 lần gọi AI cho /stats (hàng AI) — mỗi
                        // lần gọi OpenAI Moderations để kiểm duyệt ảnh
                        // anti-nude. JS không tăng bộ đếm này ở đâu nên bản
                        // JS luôn 0; Rust đếm đúng số lần gọi thật.
                        shared_metrics().record_ai_request();
                        match anti::moderate_image_url(&pending.image_url, &ai_cfg)
                            .await
                        {
                            Ok(v) => (v.explicit, v.score),
                            Err(e) => {
                                println!(
                                    "[anti] kiểm duyệt ảnh lỗi: {e} — coi như không vi phạm để pipeline tiếp tục"
                                );
                                (false, 0.0)
                            }
                        }
                    },
                    // Không có key AI: như JS khi AI lỗi — đi tiếp.
                    Err(_) => (false, 0.0),
                };
                rt.with_input(
                    thread_id,
                    event_type,
                    &event,
                    true,
                    flags,
                    bot_role,
                    &bot.uid,
                    allow_self_anti,
                    cached_undo.as_ref(),
                    now_ms,
                    |input| anti::apply_ai_verdict(input, pending, explicit, score),
                )
                .await
            }
            AntiContinuation::Qr(pending) => {
                // Tải ảnh rồi giải mã QR. LỖI PHẢI LOG RÕ (trước đây
                // `.unwrap_or(false)` nuốt hết: HTTP 403/timeout/
                // content-type không phải ảnh/ảnh hỏng đều biến thành
                // "không có QR" khiến antiqr test live im lặng dù cờ
                // đã bật và ảnh đã tới pipeline). Decode rqrr là CPU
                // thuần nên chạy trong spawn_blocking, không chặn
                // executor async của vòng nhận tin.
                let image_url = pending.image_url.clone();
                let found = match anti::download_image_bytes(
                    &pending.image_url,
                    &anti::QrScanConfig::default(),
                )
                .await
                {
                    Ok(downloaded) => {
                        let bytes = downloaded.bytes;
                        match tokio::task::spawn_blocking(move || {
                            anti::decode_qr_from_bytes(&bytes)
                        })
                        .await
                        {
                            Ok(Ok(found)) => found.is_some(),
                            Ok(Err(e)) => {
                                println!(
                                    "[anti-qr] giải mã QR lỗi ({image_url}): {e} — coi như không có QR"
                                );
                                false
                            }
                            Err(e) => {
                                println!(
                                    "[anti-qr] task giải mã QR lỗi ({image_url}): {e} — coi như không có QR"
                                );
                                false
                            }
                        }
                    }
                    Err(e) => {
                        println!(
                            "[anti-qr] tải ảnh QR lỗi ({image_url}): {e} — coi như không có QR"
                        );
                        false
                    }
                };
                rt.with_input(
                    thread_id,
                    event_type,
                    &event,
                    true,
                    flags,
                    bot_role,
                    &bot.uid,
                    allow_self_anti,
                    cached_undo.as_ref(),
                    now_ms,
                    |input| anti::apply_qr_verdict(input, pending, found),
                )
                .await
            }
        };
    }
    // Context chi tiết cho log (tính 1 lần, dùng chung các nhánh dưới):
    // tên người gửi + tên nhóm + giờ VN + nội dung tin nhắn (cache/event only).
    let log_ctx = anti_log_ctx(rt, thread_id, &event, now_ms).await;
    match outcome {
        anti::AntiOutcome::Ignore {
            reason,
            state_changed,
        } => {
            // Log lý do bỏ qua để chẩn đoán từ xa (vd bot-chua-co-qtv,
            // khong-co-co-bat, tin-do-bot-gui): trước đây Ignore mất hút.
            // Giữ nguyên field cũ (group, reason), append tên nhóm +
            // tên người gửi + giờ VN + nội dung vào cuối; ghi thêm vào
            // file log ngày (terminal vẫn in qua tracing như cũ).
            tracing::warn!(target: "anti", group = %thread_id, %reason, group_name = %log_ctx.group_name, sender = %log_ctx.sender, time = %log_ctx.time_hms, noi_dung = %log_ctx.content, "Anti bỏ qua tin nhắn");
            commands::daily_log::append_daily_log(&format!(
                "{} [anti] Anti bỏ qua tin nhắn group={} group_name=\"{}\" sender=\"{}\" reason={} noi_dung=\"{}\"",
                log_ctx.time_hms,
                thread_id,
                log_ctx.group_name,
                log_ctx.sender,
                reason,
                log_ctx.content
            ));
            if state_changed {
                if let Err(e) = save_anti_state(rt, router, thread_id).await {
                    println!("[anti] lưu state nhóm {thread_id} lỗi: {e}");
                }
            }
            HashSet::new()
        }
        anti::AntiOutcome::Actions {
            actions,
            state_changed,
        } => {
            execute_anti_actions(
                rt,
                router,
                bot,
                thread_id,
                actions,
                state_changed,
                now_ms,
                &log_ctx,
            )
            .await
        }
        anti::AntiOutcome::Observed { rule } => {
            tracing::info!(target: "anti", group = %thread_id, %rule, group_name = %log_ctx.group_name, sender = %log_ctx.sender, time = %log_ctx.time_hms, noi_dung = %log_ctx.content, "Tin nhắn khớp quy tắc Anti (observe)");
            commands::daily_log::append_daily_log(&format!(
                "{} [anti] Tin nhắn khớp quy tắc Anti (observe) group={} group_name=\"{}\" sender=\"{}\" rule={} noi_dung=\"{}\"",
                log_ctx.time_hms,
                thread_id,
                log_ctx.group_name,
                log_ctx.sender,
                rule,
                log_ctx.content
            ));
            HashSet::new()
        }
        anti::AntiOutcome::NeedUrlScan(_)
        | anti::AntiOutcome::NeedAiCheck(_)
        | anti::AntiOutcome::NeedQrDecode(_) => {
            println!(
                "[anti] pipeline nhóm {thread_id} còn dở dang sau nhiều vòng tiếp tục — bỏ qua"
            );
            HashSet::new()
        }
    }
}

/// Tin gốc giữ trong bộ nhớ cho anti-recall: tra theo (nhóm, cliMsgId),
/// giới hạn [`RECENT_CAP`] tin (FIFO).
struct RecentMap {
    map: HashMap<(String, String), Value>,
    order: VecDeque<(String, String)>,
}

impl RecentMap {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn insert(&mut self, thread_id: &str, cli_msg_id: &str, value: Value) {
        let key = (thread_id.to_string(), cli_msg_id.to_string());
        if !self.map.contains_key(&key) {
            self.order.push_back(key.clone());
        }
        self.map.insert(key, value);
        while self.order.len() > RECENT_CAP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    fn get(&self, thread_id: &str, cli_msg_id: &str) -> Option<&Value> {
        self.map
            .get(&(thread_id.to_string(), cli_msg_id.to_string()))
    }
}

/// Sự kiện nhóm join/leave: event có `data.updateMembers` (mảng) và
/// `type` là "join"/"leave" (ở top-level hoặc trong data, như shape mà
/// pipeline anti-join dùng: `{threadId, type: "join", data:
/// {updateMembers: [{id, dName}]}}`). Trả (thread_id, kind, members).
fn parse_group_event(raw: &Value) -> Option<(String, String, Vec<(String, String)>)> {
    let data = raw.get("data").unwrap_or(raw);
    let members = data.get("updateMembers")?.as_array()?;
    if members.is_empty() {
        return None;
    }
    let kind = raw
        .get("type")
        .and_then(|v| v.as_str())
        .or_else(|| data.get("type").and_then(|v| v.as_str()))
        .unwrap_or("join")
        .to_ascii_lowercase();
    if kind != "join" && kind != "leave" {
        return None;
    }
    let thread_id = raw
        .get("threadId")
        .and_then(value_to_string)
        .or_else(|| data.get("threadId").and_then(value_to_string))
        .or_else(|| data.get("idTo").and_then(value_to_string))?;
    let members = members
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(value_to_string)?;
            let name = m
                .get("dName")
                .and_then(|v| v.as_str())
                .or_else(|| m.get("name").and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            Some((id, name))
        })
        .collect::<Vec<_>>();
    if members.is_empty() {
        return None;
    }
    Some((thread_id, kind, members))
}

/// Xử lý 1 sự kiện join/leave: anti-join trước (kick khi tái tham gia
/// nhiều lần), rồi chào/tạm biệt từng thành viên (trừ bot và người vừa
/// bị anti-join kick).
#[allow(clippy::too_many_arguments)]
async fn handle_group_event(
    rt: &AntiRuntime,
    router: &Router,
    bot: &ZaloBot,
    thread_id: &str,
    kind: &str,
    members: &[(String, String)],
    settings: GroupSettings,
    allow_self_anti: bool,
    now_ms: u64,
) {
    if !settings.bot_enabled {
        return;
    }
    let mut kicked: HashSet<String> = HashSet::new();
    if kind == "join" {
        let event = serde_json::json!({
            "threadId": thread_id,
            "type": "join",
            "data": { "updateMembers": members.iter().map(|(id, name)| serde_json::json!({"id": id, "dName": name})).collect::<Vec<_>>() },
        });
        let kicked_now = enforce_anti(
            rt,
            router,
            bot,
            thread_id,
            anti::AntiEventType::GroupJoin,
            event,
            &settings.flags,
            allow_self_anti,
            None,
            now_ms,
        )
        .await;
        kicked.extend(kicked_now);
    }
    let goodbye = kind == "leave";
    let enabled = if goodbye { settings.bye } else { settings.welcome };
    if !enabled {
        return;
    }
    // Thẻ chào/tạm biệt Canvas (JS gửi thẻ welcome/goodbye khi có
    // người vào/ra): tên nhóm tra 1 lần, avatar thành viên tra 1 lần
    // qua get_user_info rồi tải về file local qua cache (renderer chỉ
    // đọc file local). Vẽ/gửi lỗi thì rơi về text như trước (không
    // để event mất chào chỉ vì Canvas lỗi).
    let mode = if goodbye { "goodbye" } else { "welcome" };
    let mut group_name = String::new();
    if let Ok(resp) = bot.get_group_info(vec![thread_id.to_string()]).await {
        group_name = extract_group_name(&resp, thread_id);
    }
    let uids: Vec<&str> = members
        .iter()
        .filter(|(uid, _)| !uid.is_empty() && uid != &bot.uid && !kicked.contains(uid))
        .map(|(uid, _)| uid.as_str())
        .collect();
    let mut avatars: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    if !uids.is_empty() {
        if let Ok(raw) = bot.get_user_info(&uids).await {
            for uid in &uids {
                if let Some(u) = commands::syscmds::pick_user_profile(&raw, uid) {
                    let url = u.avatar_url.clone();
                    let path = if url.is_empty() {
                        String::new()
                    } else {
                        tokio::task::spawn_blocking(move || {
                            canvas::avatar_cache::avatar_path_for_url(&url)
                        })
                        .await
                        .ok()
                        .flatten()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default()
                    };
                    avatars.insert(uid.to_string(), (u.avatar_url, path));
                }
            }
        }
    }
    for (uid, name) in members {
        if uid.is_empty() || uid == &bot.uid || kicked.contains(uid) {
            continue;
        }
        let (avatar_url, avatar_path) = avatars
            .get(uid)
            .cloned()
            .unwrap_or_default();
        let (text, mention) = make_personal_message(uid, name, goodbye);
        let mentions: Vec<SendMention> = match &mention {
            Some((pos, u)) => vec![SendMention {
                uid: u.clone(),
                pos: *pos as i64,
                len: 2,
            }],
            None => vec![],
        };
        let spec = welcome_card_spec(
            &settings.prefix,
            &group_name,
            &router.config.name_bot,
            uid,
            name,
            &avatar_url,
            &avatar_path,
            mode,
        );
        let sent_card = match canvas::render_jpeg(&spec) {
            Ok(jpg) => {
                let path = std::env::temp_dir().join(format!(
                    "welcome-{mode}-{thread_id}-{uid}-{}.jpg",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &jpg) {
                    Ok(()) => {
                        // Text (mention thật) gửi TRƯỚC, file ORIGINAL
                        // gửi sau. Chỉ fallback text khi text chưa đi.
                        let text_sent = bot
                            .send_message_with_mentions(thread_id, &text, &mentions, true)
                            .await
                            .is_ok();
                        let file_sent = bot
                            .send_file_original(thread_id, &path.to_string_lossy(), true)
                            .await
                            .is_ok();
                        let sent = text_sent || file_sent;
                        // JS xóa ảnh Canvas sau 60s.
                        let cleanup_path = path.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(60));
                            let _ = std::fs::remove_file(&cleanup_path);
                        });
                        sent
                    }
                    Err(e) => {
                        println!("[welcome] ghi thẻ {mode} lỗi: {e}");
                        false
                    }
                }
            }
            Err(e) => {
                println!("[welcome] vẽ thẻ {mode} lỗi: {e}");
                false
            }
        };
        if sent_card {
            continue;
        }
        if let Err(e) = bot
            .send_message_with_mentions(thread_id, &text, &mentions, true)
            .await
        {
            println!(
                "[welcome] gửi {} lỗi: {e}",
                if goodbye { "bye" } else { "welcome" }
            );
        }
    }
}

/// Xử lý 1 lần thu hồi tin nhắn: tra tin gốc trong map bộ nhớ rồi chạy
/// pipeline anti-undo (khôi phục nội dung nếu anti_undo đang bật).
async fn handle_recall(
    rt: &AntiRuntime,
    router: &Router,
    bot: &ZaloBot,
    recent: &Arc<Mutex<RecentMap>>,
    recall: zalo::RecallInfo,
    settings: GroupSettings,
    allow_self_anti: bool,
    now_ms: u64,
) {
    if !settings.bot_enabled || !settings.flags.anti_undo {
        return;
    }
    let Some(cli) = recall.cli_msg_id.clone() else {
        return;
    };
    // Tin gốc: ưu tiên RecentMap (RAM, ~ms). Miss thì tra worker
    // message-cache (50k tin + snapshot đĩa) — RecentMap chỉ giữ 5000
    // tin gần nhất TOÀN BOT nên tin cũ hơn vẫn còn trong worker mà
    // trước đây bị bỏ qua ("undo-khong-tim-thay-cache").
    let cached = recent
        .lock()
        .unwrap()
        .get(&recall.thread_id, &cli)
        .cloned();
    let cached = match cached {
        Some(cached) => Some(cached),
        None => {
            let raw = router
                .lookup_cached_message_by_cli(&recall.thread_id, &cli)
                .await;
            match raw {
                Some(raw) => {
                    println!(
                        "[anti-recall] RecentMap miss {}/{} — lấy tin gốc từ worker cache",
                        recall.thread_id, cli
                    );
                    cached_undo_value(&raw, &recall.thread_id, now_ms as i64)
                }
                None => None,
            }
        }
    };
    let event = serde_json::json!({
        "threadId": recall.thread_id,
        "isSelf": recall.uid_from == bot.uid,
        "data": {
            "uidFrom": recall.uid_from,
            "content": {"cliMsgId": cli, "msgId": recall.msg_id.clone().unwrap_or_default()},
            "ts": now_ms,
        },
    });
    enforce_anti(
        rt,
        router,
        bot,
        &recall.thread_id,
        anti::AntiEventType::Undo,
        event,
        &settings.flags,
        allow_self_anti,
        cached,
        now_ms,
    )
    .await;
}

// ---------------------------------------------------------------------------
// Autodown — pipeline tải link trong tin thường (state sống xuyên suốt
// tiến trình, như doc của AutodownEventState).
// ---------------------------------------------------------------------------

struct AutodownHandle {
    /// State dùng chung với Router (`Router::autodown_state`, như
    /// `topchat_pending`): một instance duy nhất cho cả tiến trình —
    /// pipeline tải link ở đây và arm `/autodown status` đọc cùng
    /// config `[autodown]` + stats live.
    state: Arc<tokio::sync::Mutex<AutodownEventState>>,
    http: reqwest::Client,
    media_cache: Arc<MediaCache>,
    allowed_hosts: Vec<String>,
    facebook_cookies: String,
    /// Đường dẫn binary yt-dlp (`config.autodown.yt_dlp_path`).
    yt_dlp_path: String,
}

async fn run_autodown(
    handle: &AutodownHandle,
    bot: &Arc<ZaloBot>,
    thread_id: &str,
    text: &str,
    prefix: &str,
    msg_id: Option<&str>,
    cli_msg_id: Option<&str>,
) {
    // Reaction 👀 ngay khi link được NHẬN (khớp pattern nền tảng hỗ
    // trợ) để user biết bot đang tải — trước đây link tải 30–48s mà
    // không có tín hiệu gì (live 2026-12-05, 2 link TikTok đều không
    // có reaction). Chỉ react khi link khớp; link không khớp / tin
    // lệnh thì không react gì. Dùng đúng cơ chế reaction clock có sẵn
    // (1 reaction/tin, đổi mặt theo trạng thái).
    let accepted = !commands::autodown_event::plan_supported_urls(text, prefix).is_empty();
    if accepted {
        fire_reaction(bot, "👀", msg_id, cli_msg_id, thread_id, true);
    }
    // Đường concurrent: chỉ khóa state lúc đọc/ghi bảng nhỏ, KHÔNG giữ
    // lock xuyên suốt extract + tải file — trước đây 1 link đang tải
    // là autodown của MỌI nhóm đều đứng chờ (xem
    // autodown_handle_event_concurrent).
    let ctx = AutodownEventCtx {
        http: &handle.http,
        media_cache: &handle.media_cache,
        allowed_hosts: &handle.allowed_hosts,
        facebook_cookies: &handle.facebook_cookies,
        yt_dlp_path: &handle.yt_dlp_path,
        prefix,
    };
    let steps =
        autodown_handle_event_concurrent(handle.state.as_ref(), &ctx, text, thread_id, true, true)
            .await;
    // Kết quả để thả reaction cuối: ✅ khi có media gửi xong, 😢 khi
    // lỗi (trích xuất/tải/gửi). Link trùng (dedup) → handler không
    // trả bước nào, giữ nguyên 👀 ("đã thấy").
    let mut media_ok = false;
    let mut had_error = false;
    for step in steps {
        match step {
            AutodownStep::Ignore => {}
            AutodownStep::Reply(text) => {
                had_error = true;
                if let Err(e) = bot.send_message(thread_id, &text, true).await {
                    println!("[autodown] gửi lỗi: {e}");
                }
            }
            AutodownStep::SendMedia {
                text,
                file,
                temp_dir,
                thumbnail,
            } => {
                if !text.is_empty() {
                    if let Err(e) = bot.send_message(thread_id, &text, true).await {
                        println!("[autodown] gửi caption lỗi: {e}");
                    }
                }
                let path = file.to_string_lossy().to_string();
                // Gửi media có timeout 150s (upload video chờ event
                // file_done của Zalo có thể tới 120s): quá giờ hoặc lỗi
                // thì báo rõ về nhóm thay vì treo mãi im lặng như trước
                // (caption đã gửi, media không bao giờ tới).
                // Định tuyến theo loại file: ảnh tĩnh → ORIGINAL,
                // GIF động → send_gif, video/audio → media track
                // (video mp4/mov/webm đi tin nhắn VIDEO inline, kèm
                // thumbnail trích từ trang nếu có).
                let thumb = if thumbnail.trim().is_empty() {
                    None
                } else {
                    Some(thumbnail.as_str())
                };
                let send_one = async {
                    match zalo::media_send_kind(&file) {
                        zalo::MediaSendKind::StaticImage => bot
                            .send_file_original(thread_id, &path, true)
                            .await
                            .map(|_| ()),
                        zalo::MediaSendKind::Gif => bot
                            .send_gif(thread_id, &path, "", true)
                            .await
                            .map(|_| ()),
                        zalo::MediaSendKind::Media => bot
                            .send_media_file_track_thumb(
                                thread_id, &path, "", thumb, &[], true, None,
                            )
                            .await
                            .map(|_| ()),
                    }
                };
                match tokio::time::timeout(Duration::from_secs(150), send_one).await
                {
                    Ok(Ok(_)) => {
                        media_ok = true;
                    }
                    Ok(Err(e)) => {
                        had_error = true;
                        println!("[autodown] gửi media lỗi: {e}");
                        let _ = tokio::time::timeout(
                            Duration::from_secs(10),
                            bot.send_message(
                                thread_id,
                                &format!("❌ AutoDown: gửi media lỗi: {e}"),
                                true,
                            ),
                        )
                        .await;
                    }
                    Err(_) => {
                        had_error = true;
                        println!("[autodown] gửi media lỗi: quá 150 giây");
                        let _ = tokio::time::timeout(
                            Duration::from_secs(10),
                            bot.send_message(
                                thread_id,
                                "❌ AutoDown: gửi media quá 150 giây, thử lại sau nhé.",
                                true,
                            ),
                        )
                        .await;
                    }
                }
                cleanup_temp_dir(&temp_dir);
            }
        }
    }
    if accepted {
        if media_ok && !had_error {
            fire_reaction(bot, "✅", msg_id, cli_msg_id, thread_id, true);
        } else if had_error {
            fire_reaction(bot, "😢", msg_id, cli_msg_id, thread_id, true);
        }
        // media_ok && had_error (1 link xong + 1 link lỗi trong cùng
        // tin) → 😢: đã có media tới tay user nhưng tin lỗi đã giải
        // thích link còn lại — mặt 😢 báo user biết có link lỗi.
    }
}

// ---------------------------------------------------------------------------
// Autokick — kiểm tra từ cấm cho tin thường.
// ---------------------------------------------------------------------------

fn autokick_persist_value(
    config: &AutoKickConfig,
    violations: &HashMap<String, u32>,
) -> Value {
    let mut cfg = config.clone();
    cfg.violations = violations.clone();
    cfg.to_value()
}

async fn run_autokick(
    router: &Router,
    bot: &ZaloBot,
    thread_id: &str,
    uid_from: &str,
    display_name: &str,
    config: AutoKickConfig,
    action: AutoKickEventAction,
) {
    match action {
        AutoKickEventAction::NoAction => {}
        AutoKickEventAction::Warn {
            word,
            warnings,
            violations,
        } => {
            let text = autokick_warn_text(display_name, &word, warnings);
            if let Err(e) = bot.send_message(thread_id, &text, true).await {
                println!("[autokick] gửi cảnh cáo lỗi: {e}");
            }
            if let Err(e) = save_raw_thread_key(
                router,
                thread_id,
                "auto_kick",
                autokick_persist_value(&config, &violations),
            )
            .await
            {
                println!("[autokick] lưu violations lỗi: {e}");
            }
        }
        AutoKickEventAction::Kick { word, violations } => {
            // JS: kick thành công → xóa violations của uid (được add lại thì
            // đếm lại từ 0); kick lỗi → giữ 3 lần, thử lại khi tái phạm.
            let mut kicked = false;
            match bot
                .remove_user_from_group(vec![uid_from.to_string()], thread_id)
                .await
            {
                Ok(resp) if resp.error_members.is_empty() => {
                    kicked = true;
                    let text = autokick_kick_text(display_name, &word);
                    if let Err(e) = bot.send_message(thread_id, &text, true).await {
                        println!("[autokick] gửi thông báo kick lỗi: {e}");
                    }
                }
                Ok(resp) => {
                    let text = autokick_kick_failed_text(
                        display_name,
                        &format!("kick lỗi: {}", resp.error_members.join(", ")),
                    );
                    if let Err(e) = bot.send_message(thread_id, &text, true).await {
                        println!("[autokick] gửi thông báo kick lỗi: {e}");
                    }
                }
                Err(e) => {
                    let text = autokick_kick_failed_text(display_name, &e);
                    if let Err(e) = bot.send_message(thread_id, &text, true).await {
                        println!("[autokick] gửi thông báo kick lỗi: {e}");
                    }
                }
            }
            let mut persist = violations.clone();
            if kicked {
                persist.remove(uid_from);
            }
            if let Err(e) = save_raw_thread_key(
                router,
                thread_id,
                "auto_kick",
                autokick_persist_value(&config, &persist),
            )
            .await
            {
                println!("[autokick] lưu violations lỗi: {e}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Cache tin nhắn — worker message-cache (binary riêng) + map bộ nhớ.
// ---------------------------------------------------------------------------

/// Đường dẫn binary message-cache: env MESSAGE_CACHE_BIN → cạnh binary
/// john-tran (Docker build copy kèm, xem Dockerfile) → thư mục target
/// (`$CARGO_TARGET_DIR`, `../johntran-target/`, `target/` — release rồi
/// debug) → tên trên PATH. Chỉ nhận ứng viên nào tồn tại trên đĩa.
fn resolve_message_cache_bin() -> PathBuf {
    if let Ok(v) = std::env::var("MESSAGE_CACHE_BIN").or_else(|_| std::env::var("JT_MESSAGE_CACHE_BIN")) {
        if !v.trim().is_empty() {
            return PathBuf::from(v.trim());
        }
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let cands = message_cache_candidates(exe_dir);
    if let Some(found) = first_existing(&cands) {
        return found;
    }
    eprintln!(
        "[cache] không tìm thấy binary message-cache (đã thử: {}); dùng tên trên PATH",
        cands
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    PathBuf::from("message-cache")
}

/// Danh sách ứng viên cho binary message-cache, theo thứ tự ưu tiên:
/// cạnh binary john-tran đang chạy, rồi `$CARGO_TARGET_DIR`,
/// `../johntran-target/` (theo `.cargo/config.toml`), `target/` trong repo
/// — mỗi thư mục target thử `release` trước rồi `debug`.
fn message_cache_candidates(exe_dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Some(dir) = exe_dir {
        cands.push(dir.join("message-cache"));
    }
    let mut target_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(v) = std::env::var("CARGO_TARGET_DIR") {
        if !v.trim().is_empty() {
            target_dirs.push(PathBuf::from(v.trim()));
        }
    }
    target_dirs.push(PathBuf::from("../johntran-target"));
    target_dirs.push(PathBuf::from("target"));
    for dir in target_dirs {
        for profile in ["release", "debug"] {
            cands.push(dir.join(profile).join("message-cache"));
        }
    }
    cands
}

/// Ứng viên đầu tiên tồn tại trên đĩa (theo đúng thứ tự đã cho).
fn first_existing(cands: &[PathBuf]) -> Option<PathBuf> {
    cands.iter().find(|p| p.exists()).cloned()
}

/// Giá trị upsert cho 1 tin: event đã expand (đủ msgId/cliMsgId/uidFrom/
/// threadId/timestamp để query của /delmsg lọc được). Key duy nhất theo
/// (nhóm, cliMsgId/msgId). Tin không có id nào thì bỏ qua (không tra cứu
/// được cũng không xóa được).
fn cache_value_for(
    event: &ListenerEvent,
    thread_id: &str,
    now_ms: i64,
) -> Option<(String, Value)> {
    let raw = match event {
        ListenerEvent::Message(v) | ListenerEvent::GroupMessage(v) => v,
        _ => return None,
    };
    let data = raw.get("data")?;
    if !data.is_object() {
        return None;
    }
    let cli = data.get("cliMsgId").and_then(value_to_string);
    let msg = data.get("msgId").and_then(value_to_string);
    let key_id = cli.as_ref().or(msg.as_ref())?;
    let mut value = raw.clone();
    // Query của /delmsg lọc theo cửa sổ [since, now] — tin không có
    // timestamp sẽ có timestamp_ms = 0 và bị loại, nên bù timestamp lúc
    // nhận khi frame không mang theo.
    if value.pointer("/data/timestamp").is_none() && value.pointer("/data/ts").is_none() {
        value["data"]["timestamp"] = serde_json::json!(now_ms);
    }
    Some((format!("{thread_id}:{key_id}"), value))
}

/// Giá trị tin gốc cho anti-recall (cached_undo): data của tin + threadId
/// (shape mà undo_flow đọc: threadId/uidFrom/dName/msgType/content/
/// timestamp ở top-level).
fn cached_undo_value(raw: &Value, thread_id: &str, now_ms: i64) -> Option<Value> {
    let data = raw.get("data")?;
    if !data.is_object() {
        return None;
    }
    let mut cached = data.clone();
    cached["threadId"] = serde_json::json!(thread_id);
    if cached.get("timestamp").is_none() && cached.get("ts").is_none() {
        cached["timestamp"] = serde_json::json!(now_ms);
    }
    Some(cached)
}

// ---------------------------------------------------------------------------
// Vòng listen chính
// ---------------------------------------------------------------------------

/// Tên hiển thị của người gửi (cho autokick) — lấy từ data.dName /
/// displayName / senderName, fallback uid.
fn display_name_of(raw: &Value, uid_from: &str) -> String {
    let data = raw.get("data").unwrap_or(raw);
    data.get("dName")
        .or_else(|| data.get("displayName"))
        .or_else(|| data.get("senderName"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(uid_from)
        .to_string()
}

/// Loại tin cho khung log chat (user 2026-11-28: lệnh / tin thường /
/// ảnh / sticker / voice). Text bắt đầu bằng prefix nhóm → "lệnh";
/// còn lại theo `msgType` (`chat.sticker`, `chat.photo`/`chat.image`/
/// `chat.gif`, `chat.voice`/`voice`/`audio`, `chat.video`); không rõ
/// thì "tin thường". Chỉ đọc event, không gọi API.
fn message_kind(raw: &Value, text: &str, prefix: &str) -> &'static str {
    if !prefix.is_empty() && text.trim_start().starts_with(prefix) {
        return "lệnh";
    }
    let mt = message_type_of(raw).to_ascii_lowercase();
    if mt.contains("sticker") {
        "sticker"
    } else if mt.contains("photo") || mt.contains("image") || mt.contains("gif") || mt.contains("doodle") {
        "ảnh"
    } else if mt.contains("voice") || mt.contains("audio") {
        "voice"
    } else if mt.contains("video") {
        "video"
    } else {
        "tin thường"
    }
}

/// Vẽ 1 khung log cho 1 tin nhắn đến (box viền Unicode): mỗi chat 1 khung
/// riêng để dễ nhìn/quản lý (user 2026-11-28). Trả String nhiều dòng
/// (không in trực tiếp để test được + ghi file được). Nội dung đã cắt
/// ~200 ký tự, 1 dòng (caller cắt trước bằng `log_snippet`).
/// Các dòng: người gửi (+ vai trò + uid), nhóm, loại tin, nội dung.
fn chat_frame(
    time_hms: &str,
    sender: &str,
    role_label: &str,
    uid: &str,
    group: &str,
    kind: &str,
    content: &str,
) -> String {
    let sender_line = if uid.is_empty() {
        format!("Người gửi: {sender} ({role_label})")
    } else {
        format!("Người gửi: {sender} ({role_label}) · {uid}")
    };
    let lines = vec![
        sender_line,
        format!("Nhóm: {group}"),
        format!("Loại: {kind}"),
        format!("Nội dung: {content}"),
    ];
    let inner = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
        .max(20);
    let dash = |n: usize| "─".repeat(n);
    let mut out = String::new();
    let head_fill = (inner + 4).saturating_sub(time_hms.len() + 5);
    out.push_str(&format!("┌─ {time_hms} {}┐\n", dash(head_fill)));
    for line in &lines {
        let pad = inner.saturating_sub(line.chars().count());
        out.push_str(&format!("│ {}{} │\n", line, " ".repeat(pad)));
    }
    out.push_str(&format!("└{}┘", dash(inner + 2)));
    out
}

/// Bảng 6 màu ANSI sáng cho viền khung log chat (user 2026-11-28: mỗi
/// tin 1 khung, viền tô 1 màu ngẫu nhiên — cyan / green / yellow /
/// magenta / blue / white-bright). Chỉ dùng cho TERMINAL — file log
/// ngày giữ text thuần (không mã ANSI) để đọc/grep được. Màu theo
/// level của tracing (WARN/ERROR...) và banner boot giữ nguyên, không
/// đổi.
const FRAME_BORDER_COLORS: [&str; 6] = ["96", "92", "93", "95", "94", "97"];

/// Chọn 1 màu viền khung từ seed — trộn xorshift64* y hệt
/// `random_text_colors` trong canvas/theme.rs (seed lấy từ
/// `canvas::theme::render_seed()` ở điểm gọi), rồi lấy `seed % 6`.
fn frame_border_color(seed: u64) -> &'static str {
    let mut x = seed ^ 0x2545f4914f6cdd1d;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    let mixed = x.wrapping_mul(0x2545f4914f6cdd1d);
    FRAME_BORDER_COLORS[(mixed % FRAME_BORDER_COLORS.len() as u64) as usize]
}

/// Tô màu CHỈ ký tự viền của khung (┌─┐│└─┘): dòng đầu/cuối tô toàn bộ
/// ký tự viền; các dòng giữa chỉ tô ký tự │ ở đầu/cuối dòng — nội dung
/// người dùng có chứa `─` cũng không bị tô. Các ký tự viền kề nhau gom
/// thành 1 span ANSI (`\x1b[<mã>m...\x1b[0m`) cho gọn. Khung không có
/// viền thì trả nguyên.
fn colorize_frame_border(frame: &str, color_code: &str) -> String {
    const BORDER: [char; 6] = ['┌', '─', '┐', '│', '└', '┘'];
    let lines: Vec<&str> = frame.lines().collect();
    let total = lines.len();
    let mut out = String::with_capacity(frame.len() + 64);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let chars: Vec<char> = line.chars().collect();
        let n = chars.len();
        let mut open = false;
        for (j, c) in chars.iter().enumerate() {
            let is_border = if i == 0 || i + 1 == total {
                BORDER.contains(c)
            } else {
                (j == 0 || j + 1 == n) && *c == '│'
            };
            if is_border && !open {
                out.push_str(&format!("\x1b[{color_code}m"));
                open = true;
            } else if !is_border && open {
                out.push_str("\x1b[0m");
                open = false;
            }
            out.push(*c);
        }
        if open {
            out.push_str("\x1b[0m");
        }
    }
    out
}

/// Chạy vòng listen cho tới khi cần thoát (SIGINT/SIGTERM hoặc
/// 3 lần fail liên tiếp). Caller (main) dọn dẹp rồi exit(2) như cũ.
/// `panel` nhận số liệu tin/lệnh/lỗi + tin gần đây + log cho panel
/// (chỉ đếm trong bộ nhớ, không chặn đường trả lời).
///
/// Nối dây các pipeline mới (audit batch listen):
/// - dedup 5000 tin / 30 phút (1.1), worker theo nhóm + prefix riêng
///   cache 60s (1.4), pipeline anti thật (1.5), cache tin nhắn cho
///   /delmsg + anti-recall (2.3), autodown (2.6-phần listen), autokick
///   (2.12), join/leave/recall (3.1/3.2/3.3).
/// Anti/autodown/autokick/recall/join chạy trong task con (spawn) để
/// vòng nhận event không bị chặn bởi gọi mạng (scan URL, kiểm duyệt
/// AI, tải file); state dùng chung qua Arc + Mutex trong AntiRuntime.
pub async fn serve(bot: Arc<ZaloBot>, router: Arc<Router>, panel: Arc<panel::PanelState>) {
    let cfg = router.config.clone();
    if router.load_observation_settings().await.is_err() {
        tracing::warn!("Không nạp được cấu hình quan sát Anti của các nhóm");
    }
    let audit_clock = Instant::now();
    let mut consecutive_failures = 0u32;
    let mut last_event = Instant::now();
    let mut dedup = DedupCache::new();
    // Đếm topchat trong bộ nhớ (port phần "pending" của JS
    // topchatCounter): tin nhóm đã qua dedup chỉ cộng vào RAM, tick
    // dưới đây flush gộp vào ThreadStore — KHÔNG ghi store theo từng
    // tin (Json viết lại cả file, Supabase là 1 HTTP call) để khỏi
    // chặn đường trả lời. Handle dùng chung với Router (một instance
    // duy nhất — arm `/topchat` flush + đọc chẩn đoán qua cùng handle;
    // xem `Router::topchat_pending`). Sống qua reconnect (lấy 1 lần
    // ở đây, Router giữ Arc gốc).
    let topchat_pending = router.topchat_pending();
    // Trạng thái đợt đồng bộ lịch sử topchat trong ngày (xem
    // `TopchatHistorySync`): sống qua reconnect, reset khi sang ngày
    // mới — dùng chung cho mọi task ingestion `old_messages`.
    let topchat_history_sync = Arc::new(Mutex::new(TopchatHistorySync::default()));
    // Ghi terminal + file log trên một worker blocking để giữ thứ tự
    // nhưng không đưa disk/stdout I/O vào đường nhận event.
    let (chat_log_tx, mut chat_log_rx) =
        mpsc::channel::<(String, String)>(CHAT_LOG_QUEUE_CAPACITY);
    tokio::task::spawn_blocking(move || {
        while let Some((colored, plain)) = chat_log_rx.blocking_recv() {
            println!("{colored}");
            commands::daily_log::append_daily_log(&plain);
        }
    });
    let mut workers: HashMap<String, mpsc::Sender<Job>> = HashMap::new();
    let mut last_seen: HashMap<String, Instant> = HashMap::new();
    let settings = Arc::new(SettingsCache::new(cfg.prefix.clone()));
    // Panel toggle anti/bot ghi thẳng store nên phải xóa cache thiết
    // lập nhóm ngay, nếu không listen dùng cờ cũ tới 60s (TTL). Hook
    // này khác `refresh_hook` của main: hook đó chỉ refresh observer
    // của router (phục vụ log `mode="observe"`), còn đây mới là cache
    // mà đường thực thi anti đọc. Đăng ký ở đây vì cache được tạo
    // trong `serve` (main không cầm nó để đăng ký từ trước); panel
    // chưa có hook thì `set_anti` tự trả cảnh báo "tối đa 60s".
    {
        let settings_for_panel = settings.clone();
        panel.set_settings_invalidate_hook(Arc::new(move |thread_id: &str| {
            settings_for_panel.invalidate(thread_id);
        }));
    }
    let anti_rt = Arc::new(AntiRuntime::new());
    let recent: Arc<Mutex<RecentMap>> = Arc::new(Mutex::new(RecentMap::new()));
    let cache_client: Arc<Mutex<MessageCacheClient>> = Arc::new(Mutex::new(
        MessageCacheClient::new(resolve_message_cache_bin(), "data/message_cache.json"),
    ));
    // Mục 4 tối ưu: nối client cache thường trực vào Router để /delmsg
    // tra tin qua worker đã giữ 50k tin trong RAM, thay vì spawn
    // process message-cache mới (nạp lại snapshot ~1.1s) mỗi truy vấn.
    router
        .set_message_cache_client(cache_client.clone())
        .await;
    let mut cache_pending: Vec<(String, Value)> = Vec::new();
    let last_cache_error: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    // State autodown dùng chung với Router (một instance duy nhất —
    // xem `Router::autodown_state`): pipeline tải link ở đây và arm
    // `/autodown status` đọc cùng config `[autodown]` + stats live.
    // Sống qua reconnect (lấy 1 lần ở đây, Router giữ Arc gốc).
    let autodown = Arc::new(AutodownHandle {
        state: router.autodown_state(),
        http: reqwest::Client::new(),
        media_cache: Arc::new(MediaCache::new(MediaCache::default_root())),
        allowed_hosts: cfg.privacy.allowed_hosts.clone(),
        facebook_cookies: cfg.media.facebook_cookies.clone(),
        yt_dlp_path: cfg.autodown.yt_dlp_path.clone(),
    });
    let allow_self_anti = cfg.allow_self_anti;
    let mut flush_tick = tokio::time::interval(Duration::from_millis(topchat_flush_ms()));
    let mut cache_flush_tick = tokio::time::interval(CACHE_FLUSH_INTERVAL);
    let mut cleanup_tick = tokio::time::interval(WORKER_CLEANUP_INTERVAL);
    // Tick autosend mỗi phút (JS: TICK_INTERVAL 60s trong onLoad
    // autosend.js) — quét nhóm bật autosend rồi gửi tin theo giờ.
    let mut autosend_tick = tokio::time::interval(Duration::from_secs(60));

    // Sampler độ trễ vòng lặp (tương đương event-loop lag của Node —
    // JS `core/health.js` dùng histogram `perf_hooks`, Rust/tokio
    // không có sẵn nên đo bằng timer drift): ngủ 100ms rồi đo thời
    // gian thực trôi qua, phần vượt là lag. Chạy 1 task nền duy nhất
    // cho cả tiến trình (serve chỉ gọi 1 lần); ghi vào Metrics dùng
    // chung để `/stats` đọc P95/P99. Không `await` ở đây nên không
    // chặn đường nhận event.
    tokio::spawn(async move {
        let mut last = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let now = Instant::now();
            let elapsed_ms = now.duration_since(last).as_secs_f64() * 1000.0;
            last = now;
            shared_metrics().record_event_loop_lag((elapsed_ms - 100.0).max(0.0));
        }
    });

    'outer: loop {
        // Giai đoạn SDK "ws_listen": thời gian mở WebSocket listen
        // (mỗi lần nối lại đều đo 1 mẫu, kể cả lần lỗi).
        let ws_started = Instant::now();
        let listen_result = bot.listen().await;
        shared_metrics().record_sdk_phase(
            "ws_listen",
            ws_started.elapsed().as_secs_f64() * 1000.0,
        );
        let mut rx = match listen_result {
            Ok(rx) => {
                // LƯU Ý: KHÔNG reset consecutive_failures ở đây — nối thành
                // công rồi ngắt ngay (chưa event nào) vẫn tính là 1 failure
                // (xem cuối vòng lặp). Reset sớm làm dao động 0→1→0→1 mãi,
                // không bao giờ đủ 3 để thoát cho supervisor restart.
                rx
            }
            Err(e) => {
                consecutive_failures += 1;
                println!("[listen] mở WebSocket thất bại lần {consecutive_failures}: {e}");
                if consecutive_failures >= 3 {
                    println!("[listen] Thất bại 3 lần liên tiếp, thoát để supervisor restart");
                    break 'outer;
                }
                let delay = std::cmp::min(5000u64 * consecutive_failures as u64, 60000);
                tokio::time::sleep(Duration::from_millis(delay)).await;
                continue 'outer;
            }
        };
        // Mốc để tính "kết nối đã sống thật": nhận được event thật
        // (không tính Connected/Disconnected) hoặc sống > 5s thì mới
        // reset số lần fail — xem cuối vòng lặp.
        let connected_at = Instant::now();
        let mut got_event = false;
        println!("[listen] Đang lắng nghe tin nhắn...");
        loop {
            tokio::select! {
                _ = async {
                    signal(SignalKind::interrupt()).expect("SIGINT handler").recv().await;
                } => {
                    println!("[rust] Nhận SIGINT, đang dừng...");
                    break 'outer;
                }
                _ = async {
                    signal(SignalKind::terminate()).expect("SIGTERM handler").recv().await;
                } => {
                    println!("[rust] Nhận SIGTERM, đang dừng...");
                    break 'outer;
                }
                _ = flush_tick.tick() => {
                    // Flush đếm topchat: drain đếm chờ (nhanh, chỉ khóa
                    // RAM) rồi ghi store trong task riêng — không chặn
                    // vòng nhận event. Kỳ nào không có đếm chờ thì thôi.
                    if !topchat_pending.lock().unwrap().is_empty() {
                        let router2 = router.clone();
                        let pending2 = topchat_pending.clone();
                        tokio::spawn(async move {
                            flush_topchat_to_store(&router2.thread_store, &pending2).await;
                        });
                    }
                }
                _ = cache_flush_tick.tick() => {
                    // 2.3: đẩy batch tin chờ vào worker message-cache
                    // rồi flush snapshot ra đĩa — chạy trong
                    // spawn_blocking vì client IPC là blocking; lỗi
                    // log tối đa 1 lần/phút.
                    if !cache_pending.is_empty() {
                        let batch = std::mem::take(&mut cache_pending);
                        let client2 = cache_client.clone();
                        let last_err2 = last_cache_error.clone();
                        tokio::task::spawn_blocking(move || {
                            let mut client = client2.lock().unwrap();
                            let res = client
                                .upsert(&batch)
                                .and_then(|()| client.flush().map(|_| ()));
                            if let Err(e) = res {
                                let mut slot = last_err2.lock().unwrap();
                                let now = Instant::now();
                                let due = slot
                                    .map(|at| now.duration_since(at) >= CACHE_ERROR_LOG_INTERVAL)
                                    .unwrap_or(true);
                                if due {
                                    println!("[cache] upsert/flush tin nhắn lỗi: {e}");
                                    *slot = Some(now);
                                }
                            }
                        });
                    }
                    // Số liệu cache thật cho /stats: 1 IPC `stats()` mỗi
                    // tick 30s (rẻ, chạy blocking riêng, không chặn vòng
                    // nhận event) — entries + cap 50k của worker (khớp
                    // `MAX_ENTRIES` trong `crates/cache/src/main.rs`).
                    // Worker không đếm hit/miss nên `hit_rate` để "—",
                    // KHÔNG bịa tỉ lệ (xem `record_cache_stats`).
                    // Lỗi stats thì thôi — giữ số lần trước.
                    let client2 = cache_client.clone();
                    tokio::task::spawn_blocking(move || {
                        let mut client = client2.lock().unwrap();
                        if let Ok(st) = client.stats() {
                            shared_metrics().record_cache_stats(vec![CacheStat {
                                name: "Tin nhắn".to_string(),
                                size: st.entries as u64,
                                max: 50_000,
                                hit_rate: "—".to_string(),
                            }]);
                        }
                    });
                }
                _ = cleanup_tick.tick() => {
                    let removed = prune_idle_workers(&mut workers, &mut last_seen, Instant::now());
                    if removed > 0 {
                        println!("[listen] dọn {removed} worker nhóm im lặng");
                    }
                }
                _ = autosend_tick.tick() => {
                    // Tick autosend: quét nhóm bật autosend rồi gửi tin
                    // theo giờ — chạy task nền, không chặn vòng nhận
                    // event; tick chồng nhau bị chặn trong router.
                    let router2 = router.clone();
                    tokio::spawn(async move {
                        router2.run_autosend_tick().await;
                    });
                    // GĐ5 Tu Tiên: cùng nhịp 60s, cùng mẫu spawn task
                    // nền + try_lock chống chồng trong router
                    // (run_tutien_tick: boss tự động + đại chiến tông
                    // môn) — không chế scheduler mới.
                    let router3 = router.clone();
                    tokio::spawn(async move {
                        router3.run_tutien_tick().await;
                    });
                }
                event = rx.recv() => {
                    let Some(event) = event else {
                        println!("[listen] WebSocket đóng, kết nối lại...");
                        break;
                    };
                    // Watchdog: nếu đã quá 30 phút không có event thì cảnh báo
                    // (nhóm im lặng là bình thường, chỉ để phát hiện half-open).
                    if last_event.elapsed() > Duration::from_secs(1800) {
                        println!("[listen] Cảnh báo: 30 phút không có event mới (có thể half-open)");
                    }
                    last_event = Instant::now();
                    match event {
                        ListenerEvent::Connected => {
                            println!("[listen] WebSocket connected");
                            panel.push_log("[listen] WebSocket connected");
                        }
                        ListenerEvent::Disconnected { code, reason } => {
                            println!("[listen] WebSocket disconnected {code}: {reason}");
                            panel.push_log(&format!(
                                "[listen] WebSocket disconnected {code}: {reason}"
                            ));
                            break;
                        }
                        ListenerEvent::Error(msg) => {
                            println!("[listen] Lỗi: {msg}");
                            panel.push_log(&format!("[listen] Lỗi: {msg}"));
                        }
                        ListenerEvent::Reaction(v) => {
                            got_event = true;
                            // 1.5 (anti-reaction): event reaction mang
                            // threadId ở top-level hoặc trong data —
                            // trích best-effort; thiếu thì bỏ qua.
                            if let Some(tid) = v
                                .get("threadId")
                                .and_then(value_to_string)
                                .or_else(|| v.pointer("/data/threadId").and_then(value_to_string))
                            {
                                let rt2 = anti_rt.clone();
                                let router2 = router.clone();
                                let bot2 = bot.clone();
                                let settings2 = settings.clone();
                                let mut event_value = v.clone();
                                if event_value.is_object()
                                    && event_value.get("threadId").is_none()
                                {
                                    event_value["threadId"] =
                                        serde_json::json!(tid.clone());
                                }
                                tokio::spawn(async move {
                                    let gs = settings2.get(&router2, &tid).await;
                                    if !gs.bot_enabled || !gs.flags.anti_reaction {
                                        return;
                                    }
                                    enforce_anti(
                                        &rt2,
                                        &router2,
                                        &bot2,
                                        &tid,
                                        anti::AntiEventType::Reaction,
                                        event_value,
                                        &gs.flags,
                                        allow_self_anti,
                                        None,
                                        now_ms(),
                                    )
                                    .await;
                                });
                            }
                        }
                        message @ (ListenerEvent::Message(_)
                        | ListenerEvent::GroupMessage(_)) => {
                            got_event = true;
                            let received = Instant::now();
                            let is_empty_batch = match &message {
                                ListenerEvent::GroupMessage(v) => v
                                    .get("groupMsgs")
                                    .or_else(|| v.pointer("/data/groupMsgs"))
                                    .and_then(|g| g.as_array())
                                    .is_some_and(|a| a.is_empty()),
                                _ => false,
                            };
                            let expanded = expand_group_messages(message, &bot.uid);
                            if expanded.is_empty() && !is_empty_batch {
                                tracing::debug!(target: "listen", "event tới nhưng không tách được tin mới (có thể là thu hồi)");
                            }
                            for event in expanded {
                                // 3.3 (recall): event thu hồi không phải
                                // tin mới — parse_message_event trả None
                                // cho dạng này nên kiểm tra TRƯỚC khi
                                // parse tin thường.
                                if let Some(recall) = parse_recall_event(&event) {
                                    let rt2 = anti_rt.clone();
                                    let router2 = router.clone();
                                    let bot2 = bot.clone();
                                    let recent2 = recent.clone();
                                    let settings2 = settings.clone();
                                    let thread_id = recall.thread_id.clone();
                                    tokio::spawn(async move {
                                        let gs =
                                            settings2.get(&router2, &thread_id).await;
                                        handle_recall(
                                            &rt2,
                                            &router2,
                                            &bot2,
                                            &recent2,
                                            recall,
                                            gs,
                                            allow_self_anti,
                                            now_ms(),
                                        )
                                        .await;
                                    });
                                    continue;
                                }
                                let raw = match &event {
                                    ListenerEvent::Message(v) | ListenerEvent::GroupMessage(v) => v,
                                    _ => continue,
                                };
                                // 3.1 (join/leave): event cập nhật thành
                                // viên cũng không phải tin nhắn — kiểm
                                // tra trước khi parse tin thường.
                                if let Some((gid, kind, members)) = parse_group_event(raw) {
                                    let rt2 = anti_rt.clone();
                                    let router2 = router.clone();
                                    let bot2 = bot.clone();
                                    let settings2 = settings.clone();
                                    tokio::spawn(async move {
                                        let gs = settings2.get(&router2, &gid).await;
                                        handle_group_event(
                                            &rt2,
                                            &router2,
                                            &bot2,
                                            &gid,
                                            &kind,
                                            &members,
                                            gs,
                                            allow_self_anti,
                                            now_ms(),
                                        )
                                        .await;
                                    });
                                    continue;
                                }
                                let Some((thread_id, mut uid_from, text, is_group, cli_msg_id)) =
                                    parse_message_event(&event) else {
                                    // Parse rớt = shape frame lạ — in keys để
                                    // biết dạng frame nào đang tới.
                                    println!(
                                        "[listen] bỏ qua event không parse được: {}",
                                        event_keys_summary(&event)
                                    );
                                    continue;
                                };
                                let raw = match &event {
                                    ListenerEvent::Message(v) | ListenerEvent::GroupMessage(v) => v,
                                    _ => continue,
                                };
                                // ID máy chủ của tin (dùng cho Job + seen-ids
                                // topchat): rút sớm để điểm đếm topchat ở
                                // dưới dùng chung (cliMsgId trước, msgId sau).
                                let raw_msg_id = raw
                                    .pointer("/data/msgId")
                                    .or_else(|| raw.get("msgId"))
                                    .and_then(|v| {
                                        v.as_str()
                                            .map(|s| s.to_string())
                                            .or_else(|| v.as_u64().map(|n| n.to_string()))
                                    });
                                let is_self = is_self_message(raw, &uid_from, &bot.uid);
                                if is_self && (uid_from == "0" || uid_from.is_empty()) {
                                    uid_from = bot.uid.clone();
                                }
                                if is_self && !cfg.zalo_client_config.self_listen {
                                    println!(
                                        "[listen] bỏ qua tin self (self_listen=false) từ {uid_from} trong nhóm {thread_id}"
                                    );
                                    continue;
                                }
                                // 1.1 (dedup 5000 tin / 30 phút).
                                if let Some(id) = message_id(raw, &uid_from, cli_msg_id.clone()) {
                                    if !dedup.insert((is_group, thread_id.clone(), id), Instant::now()) {
                                        tracing::debug!(target: "listen", thread = %thread_id, "bỏ qua tin trùng (dedup)");
                                        if is_group {
                                            topchat_pending.lock().unwrap().note_duplicate();
                                        }
                                        continue;
                                    }
                                }
                                // 2.3 (cache tin nhắn): upsert vào worker
                                // message-cache (flush gộp mỗi 30s) +
                                // map bộ nhớ cho anti-recall.
                                let now_ms_now = now_ms();
                                if let Some((key, value)) =
                                    cache_value_for(&event, &thread_id, now_ms_now as i64)
                                {
                                    cache_pending.push((key, value));
                                }
                                if is_group {
                                    if let Some(cli) = &cli_msg_id {
                                        if let Some(cached) = cached_undo_value(
                                            raw,
                                            &thread_id,
                                            now_ms_now as i64,
                                        ) {
                                            recent.lock().unwrap().insert(&thread_id, cli, cached);
                                        }
                                    }
                                }
                                // Reaction đồng hồ game: ghi lại tin do chính bot
                                // gửi — echo có đủ msgId + cliMsgId thật
                                // (send_*_track trả cli = 0 vì upstream chưa
                                // trả clientId) để ticker đồng hồ tìm được
                                // tin đếm ngược / card bàn mà react + thu hồi
                                // (xem commands::sent_registry).
                                if is_self && is_group {
                                    if let Some(MessageId::Server(mid)) =
                                        message_id(raw, &uid_from, None)
                                    {
                                        if let Some(cli) = &cli_msg_id {
                                            if !cli.is_empty() && cli != "0" {
                                                commands::sent_registry::note_own_sent_message(
                                                    &thread_id,
                                                    &mid,
                                                    cli,
                                                    now_ms_now,
                                                );
                                            }
                                        }
                                    }
                                }
                                // Đếm cho panel + Metrics: mọi tin đã qua dedup
                                // (kể cả tin riêng/tin self bị bỏ qua ở
                                // dưới — panel đếm "tin đã nhận").
                                panel.note_message();
                                shared_metrics().record_message();
                                // Tuổi tin lúc nhận (JS `trackIncomingMessage`):
                                // `data.ts` là lúc Zalo tạo tin; so với lúc
                                // bot nhận để tách "Zalo gửi chậm" khỏi
                                // "bot xử lý chậm". Cửa sổ hợp lệ + kẹp
                                // tuổi âm nhẹ về 0 nằm trong
                                // `record_message_delivery_age`.
                                if let Some(ts_ms) = message_timestamp_ms(raw) {
                                    shared_metrics().record_message_delivery_age(
                                        (now_ms_now as i64 - ts_ms as i64) as f64,
                                    );
                                }
                                if !text.trim().is_empty() {
                                    panel.note_recent(&thread_id, is_group, &uid_from, &text);
                                }
                                if is_group {
                                    let router_obs = router.clone();
                                    let thread_obs = thread_id.clone();
                                    let raw_obs = raw.clone();
                                    let bot_uid_obs = bot.uid.clone();
                                    let now_obs = audit_clock.elapsed().as_millis() as u64;
                                    tokio::spawn(async move {
                                        if let Some(rule) = router_obs
                                            .observe_group_message(&thread_obs, &raw_obs, &bot_uid_obs, now_obs)
                                            .await
                                        {
                                            // Chi tiết cho log (cache/event only):
                                            // tên người gửi từ event, tên nhóm
                                            // từ cache router, giờ VN của tin.
                                            let obs_uid = uid_of_event(&raw_obs);
                                            let obs_sender = display_name_of(&raw_obs, &obs_uid);
                                            let obs_sender = if obs_sender.trim().is_empty() {
                                                "-".to_string()
                                            } else {
                                                obs_sender
                                            };
                                            let obs_group = router_obs
                                                .cached_group_name(&thread_obs)
                                                .await
                                                .unwrap_or_else(|| thread_obs.clone());
                                            let obs_time = message_timestamp_ms(&raw_obs)
                                                .map(|ts| vietnam_time_hms_from_unix(ts / 1000))
                                                .unwrap_or_else(vietnam_time_hms_now);
                                            let obs_content =
                                                commands::syscmds::log_snippet(&event_text(
                                                    &raw_obs,
                                                ));
                                            tracing::info!(target: "anti", mode = "observe", group = %thread_obs, %rule, group_name = %obs_group, sender = %obs_sender, time = %obs_time, noi_dung = %obs_content, "Tin nhắn khớp quy tắc Anti");
                                            commands::daily_log::append_daily_log(&format!(
                                                "{} [anti] Tin nhắn khớp quy tắc Anti group={} group_name=\"{}\" sender=\"{}\" rule={} noi_dung=\"{}\"",
                                                obs_time, thread_obs, obs_group, obs_sender, rule, obs_content
                                            ));
                                        }
                                    });
                                }
                                // Thiết lập nhóm (cache 60s) — dùng chung
                                // cho anti, autodown, autokick; nhóm chưa
                                // bật bot thì các pipeline đó tự bỏ qua.
                                let group_settings = if is_group {
                                    Some(settings.get(&router, &thread_id).await)
                                } else {
                                    None
                                };
                                // Đếm topchat (realtime) — chỉ tin "countable"
                                // theo JS `isCountableMessage`
                                // (`plugins/events/topchatCounter.js`): LOẠI tin
                                // mở đầu bằng prefix lệnh của nhóm, LOẠI uid
                                // "0", yêu cầu timestamp trong ngày VN, yêu cầu
                                // có nội dung/msgType/attachment. Tin của chính
                                // bot vẫn đếm như mọi thành viên (JS: "Count
                                // that account like any other member"). Chỉ tăng
                                // trong bộ nhớ (TopchatPending); tick flush
                                // dưới đây ghi gộp vào ThreadStore. Sang ngày
                                // mới: `merge_topchat_counts` reset bảng đếm khi
                                // ghi (rollover theo ngày giờ VN). Đặt SAU khi
                                // nạp group_settings để dùng đúng prefix riêng
                                // của nhóm (không dùng prefix toàn cục), và
                                // TRƯỚC các `continue` bỏ tin self/tin riêng/
                                // tin rỗng ở dưới — tin self (đã qua cổng
                                // self_listen) và tin attachment không text
                                // vẫn đếm như JS.
                                if is_group {
                                    let today = vietnam_date_key_now();
                                    let prefix = group_settings
                                        .as_ref()
                                        .map(|gs| gs.prefix.as_str())
                                        .unwrap_or("/");
                                    let countable = is_countable_topchat_message(
                                        &text,
                                        prefix,
                                        &uid_from,
                                        message_timestamp_ms(raw),
                                        has_topchat_content(raw, &text),
                                        &today,
                                    );
                                    let mut pending = topchat_pending.lock().unwrap();
                                    pending.note_event(&thread_id, is_self, message_type_of(raw));
                                    if countable {
                                        // Ghi cả ID tin (cliMsgId trước,
                                        // msgId sau — cùng thứ tự ưu tiên
                                        // với backfill lịch sử) để flush
                                        // lưu vào `topchat_seen_message_ids`:
                                        // replay `old_messages` sau đó sẽ
                                        // không đếm trùng tin này.
                                        pending.note_message(
                                            &thread_id,
                                            &uid_from,
                                            &today,
                                            cli_msg_id
                                                .as_deref()
                                                .or(raw_msg_id.as_deref()),
                                        );
                                    } else {
                                        pending.note_rejected();
                                    }
                                }
                                // 1.5 (pipeline anti thật): chạy trong
                                // task con để vòng nhận event không chờ
                                // scan URL / kiểm duyệt AI / giải mã QR.
                                if is_group {
                                    if let Some(gs) = &group_settings {
                                        if gs.bot_enabled {
                                            let rt2 = anti_rt.clone();
                                            let router2 = router.clone();
                                            let bot2 = bot.clone();
                                            let event2 = raw.clone();
                                            let flags2 = gs.flags.clone();
                                            let tid2 = thread_id.clone();
                                            tokio::spawn(async move {
                                                enforce_anti(
                                                    &rt2,
                                                    &router2,
                                                    &bot2,
                                                    &tid2,
                                                    anti::AntiEventType::Message,
                                                    event2,
                                                    &flags2,
                                                    allow_self_anti,
                                                    None,
                                                    now_ms(),
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                }
                                // Khung log chat (user 2026-11-28: 1 chat = 1
                                // khung riêng để dễ nhìn/quản lý): in cho MỌI
                                // tin đã parse + qua dedup — kể cả nhóm đang
                                // tắt bot, chat riêng, tin không text (ảnh/
                                // sticker/voice) — vì khung là nhật ký tin
                                // đến, không phải log xử lý lệnh. Đặt sau
                                // spawn anti (đã có group_settings để biết
                                // prefix nhóm) và TRƯỚC các `continue` bỏ
                                // tin riêng/self/rỗng ở dưới. Ghi thêm vào
                                // file log ngày; terminal vẫn in như cũ.
                                {
                                    let frame_time = message_timestamp_ms(raw)
                                        .map(|ts| {
                                            vietnam_time_hms_from_unix(ts / 1000)
                                        })
                                        .unwrap_or_else(vietnam_time_hms_now);
                                    let frame_sender = display_name_of(raw, &uid_from);
                                    let frame_role = match commands::syscmds::requester_role(
                                        &uid_from, &cfg,
                                    ) {
                                        "owner" => "Chủ",
                                        "admin" => "Admin",
                                        "support" => "Hỗ trợ",
                                        _ => "Thường",
                                    };
                                    let frame_group = if is_group {
                                        let name = group_name_for_log(
                                            &anti_rt, &router, &thread_id,
                                        )
                                        .await;
                                        if name == thread_id {
                                            name
                                        } else {
                                            format!("{name} ({thread_id})")
                                        }
                                    } else {
                                        "Chat riêng".to_string()
                                    };
                                    let frame_prefix = group_settings
                                        .as_ref()
                                        .map(|gs| gs.prefix.as_str())
                                        .unwrap_or(cfg.prefix.as_str());
                                    let frame_kind =
                                        message_kind(raw, &text, frame_prefix);
                                    let frame_content = if text.trim().is_empty() {
                                        match frame_kind {
                                            "sticker" => "[Sticker]".to_string(),
                                            "ảnh" => "[Ảnh]".to_string(),
                                            "voice" => "[Voice]".to_string(),
                                            "video" => "[Video]".to_string(),
                                            _ => "[Tin nhắn]".to_string(),
                                        }
                                    } else {
                                        commands::syscmds::log_snippet(&text)
                                    };
                                    let frame = chat_frame(
                                        &frame_time,
                                        &frame_sender,
                                        frame_role,
                                        &uid_from,
                                        &frame_group,
                                        frame_kind,
                                        &frame_content,
                                    );
                                    // Terminal: viền khung tô 1 màu ANSI
                                    // ngẫu nhiên (mỗi tin 1 màu); file log
                                    // ngày giữ text thuần, KHÔNG mã ANSI.
                                    let colored = colorize_frame_border(
                                        &frame,
                                        frame_border_color(canvas::theme::render_seed()),
                                    );
                                    // Không chờ terminal/file log; queue đầy chỉ
                                    // bỏ bản ghi log, tuyệt đối không chặn/mất lệnh.
                                    if chat_log_tx.try_send((colored, frame)).is_err() {
                                        tracing::debug!(
                                            target: "latency",
                                            capacity = CHAT_LOG_QUEUE_CAPACITY,
                                            "chat log queue full/closed; drop log frame"
                                        );
                                    }
                                }
                                // Bỏ qua chat riêng nếu tắt.
                                if !is_group && !cfg.allow_private_command {
                                    continue;
                                }
                                // Tin self chỉ chạy khi bật allow_self_command.
                                if is_self && !cfg.allow_self_command {
                                    println!("[listen] bỏ qua tin của chính bot (allow_self_command=false)");
                                    continue;
                                }
                                let text_trim = text.trim().to_string();
                                // 2.6 (autodown): link dạng thẻ/attachment
                                // có thể không có text — URL nằm trong
                                // `content.href`/`quote`/`msg` của event
                                // thô. Trích thêm để autodown vẫn bắt được.
                                let autodown_extra = if is_group {
                                    commands::autodown_event::extra_urls_text(raw)
                                } else {
                                    String::new()
                                };
                                let autodown_may_run = is_group
                                    && group_settings
                                        .as_ref()
                                        .map(|gs| gs.bot_enabled && gs.autodown_enabled)
                                        .unwrap_or(false);
                                if text_trim.is_empty()
                                    && (autodown_extra.is_empty() || !autodown_may_run)
                                {
                                    continue;
                                }
                                // 2.6 (autodown) + 2.12 (autokick): chỉ
                                // tin thường trong nhóm đã bật bot; chạy
                                // trong task con (autodown tải file).
                                if is_group {
                                    if let Some(gs) = &group_settings {
                                        if gs.bot_enabled {
                                            if gs.autodown_enabled {
                                                let ad2 = autodown.clone();
                                                let bot2 = bot.clone();
                                                let tid2 = thread_id.clone();
                                                // Gộp thêm URL trích từ event
                                                // thô (link dạng thẻ không
                                                // có text) để autodown xử
                                                // lý cùng lúc với text.
                                                let text2 = if autodown_extra.is_empty() {
                                                    text_trim.clone()
                                                } else {
                                                    format!("{text_trim} {autodown_extra}")
                                                };
                                                let prefix2 = gs.prefix.clone();
                                                // Truyền id tin link để thả
                                                // reaction 👀/✅/😢 lên đúng
                                                // tin đó (user 2026-12-05
                                                // 19:01).
                                                let mid2 = raw_msg_id.clone();
                                                let cid2 = cli_msg_id.clone();
                                                tokio::spawn(async move {
                                                    run_autodown(
                                                        &ad2,
                                                        &bot2,
                                                        &tid2,
                                                        &text2,
                                                        &prefix2,
                                                        mid2.as_deref(),
                                                        cid2.as_deref(),
                                                    )
                                                    .await;
                                                });
                                            }
                                            if gs.auto_kick.enabled {
                                                // Lọc nhanh bằng config cache: chỉ tin
                                                // khớp từ cấm mới spawn pipeline (đúng
                                                // thứ tự JS). Không gọi get_group_info
                                                // trong vòng nhận event.
                                                let action = autokick_event_action(
                                                    &gs.auto_kick,
                                                    &uid_from,
                                                    &text_trim,
                                                );
                                                if !matches!(action, AutoKickEventAction::NoAction) {
                                                    let router2 = router.clone();
                                                    let bot2 = bot.clone();
                                                    let tid2 = thread_id.clone();
                                                    let uid2 = uid_from.clone();
                                                    let name2 = display_name_of(raw, &uid_from);
                                                    let text2 = text_trim.clone();
                                                    let prefix2 = gs.prefix.clone();
                                                    let rt2 = anti_rt.clone();
                                                    let is_self2 = is_self;
                                                    let privileged2 =
                                                        is_privileged_uid(&cfg, &uid_from);
                                                    tokio::spawn(async move {
                                                        // Tuần tự theo thread: giữ lock xuyên
                                                        // suốt refresh config → xác minh role
                                                        // → warn/kick → lưu. Mọi API group
                                                        // chạy trong task này, không chặn ingest.
                                                        let lock = rt2.autokick_lock(&tid2).await;
                                                        let _guard = lock.lock().await;
                                                        let fresh = load_group_settings(
                                                            &router2, &tid2, &prefix2,
                                                        )
                                                        .await;
                                                        let fresh_action = autokick_event_action(
                                                            &fresh.auto_kick,
                                                            &uid2,
                                                            &text2,
                                                        );
                                                        if matches!(
                                                            fresh_action,
                                                            AutoKickEventAction::NoAction
                                                        ) {
                                                            return;
                                                        }
                                                        // Role QTV được xác minh trong
                                                        // consumer nền; lỗi/miss giữ
                                                        // fail-closed để không kick nhầm.
                                                        let group_admin =
                                                            if is_self2 || privileged2 {
                                                                None
                                                            } else {
                                                                group_admin_state_of(
                                                                    cached_group_info(
                                                                        &rt2, &bot2, &tid2,
                                                                    )
                                                                    .await
                                                                    .as_ref(),
                                                                    &uid2,
                                                                )
                                                            };
                                                        if !autokick_should_process(
                                                            is_self2,
                                                            privileged2,
                                                            group_admin,
                                                            &fresh_action,
                                                        ) {
                                                            return;
                                                        }
                                                        run_autokick(
                                                            &router2,
                                                            &bot2,
                                                            &tid2,
                                                            &uid2,
                                                            &name2,
                                                            fresh.auto_kick,
                                                            fresh_action,
                                                        )
                                                        .await;
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                                // Tin không text (chỉ có link dạng thẻ) đã
                                // cho autodown chạy ở trên thì dừng ở đây —
                                // không đưa vào hàng đợi lệnh.
                                if text_trim.is_empty() {
                                    continue;
                                }
                                // Rút mentions / quote / quoted_uid 1 lần từ
                                // event thô (parseQuote + extractMentions của
                                // JS: commands::parse_event_fields).
                                let event_fields: EventFields = commands::parse_event_fields(raw, &text);
                                let sender_name = raw
                                    .pointer("/data/dName")
                                    .or_else(|| raw.get("dName"))
                                    .or_else(|| raw.pointer("/data/displayName"))
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.trim().is_empty())
                                    .map(|s| s.trim().to_string());
                                if let Some(ref name) = sender_name {
                                    router.seed_user_name(&uid_from, name).await;
                                }
                                // Chặng listener "ingest": nhận event → parse/
                                // dedup/cache/anti-observe → đưa vào worker
                                // nhóm (tính từ lúc nhận event).
                                shared_metrics().record_listener_stage(
                                    "ingest",
                                    received.elapsed().as_secs_f64() * 1000.0,
                                );
                                // Tuổi tin lúc nhận (chặng "recv" của
                                // pipeline): `now_ms` lúc này ≈ lúc nhận
                                // event (ingest đã xong ngay trước đó).
                                let msg_ts_ms =
                                    message_timestamp_ms(raw).unwrap_or_else(now_ms);
                                let delivery_age_ms = now_ms().saturating_sub(msg_ts_ms);
                                enqueue_job(
                                    &mut workers,
                                    &mut last_seen,
                                    Job {
                                        thread_id,
                                        is_group,
                                        bot_enabled: group_settings
                                            .as_ref()
                                            .map(|gs| gs.bot_enabled)
                                            .unwrap_or(false),
                                        uid_from,
                                        sender_name,
                                        text_trim,
                                        event_fields,
                                        msg_id: raw_msg_id,
                                        cli_msg_id,
                                        msg_ts_ms,
                                        delivery_age_ms,
                                        received,
                                        dequeued_at: received,
                                    },
                                    &router,
                                    &bot,
                                    &panel,
                                    &settings,
                                    &cfg.prefix,
                                );
                            }
                        }
                        ListenerEvent::OldMessages(v) => {
                            got_event = true;
                            // Backfill lịch sử topchat: gộp tin nhóm
                            // trong ngày từ 00:00 vào bảng đếm (xem
                            // `ingest_topchat_history`). KHÔNG thực thi
                            // lại lệnh cũ — chỉ đếm. Chạy trong task
                            // riêng để vòng nhận event không chờ đọc
                            // store theo nhóm.
                            let router_h = router.clone();
                            let settings_h = settings.clone();
                            let pending_h = topchat_pending.clone();
                            let bot_uid_h = bot.uid.clone();
                            let sync_h = topchat_history_sync.clone();
                            tokio::spawn(async move {
                                ingest_topchat_history(
                                    v,
                                    &router_h,
                                    &settings_h,
                                    &pending_h,
                                    &bot_uid_h,
                                    &sync_h,
                                )
                                .await;
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
        // Rớt khỏi vòng listen trong -> reconnect sau delay. Chỉ reset
        // số lần fail khi đã nhận event thật hoặc kết nối sống > 5s;
        // "nối xong ngắt ngay" vẫn tính là 1 failure.
        if got_event || connected_at.elapsed() > Duration::from_secs(5) {
            consecutive_failures = 0;
        } else {
            consecutive_failures += 1;
        }
        if consecutive_failures >= 3 {
            println!("[listen] Thất bại 3 lần liên tiếp, thoát để supervisor restart");
            break 'outer;
        }
        let delay = std::cmp::min(5000u64 * consecutive_failures as u64, 60000);
        println!("[listen] Kết nối lại sau {delay}ms...");
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    // Flush nốt tin nhắn chờ vào cache trước khi dừng (best-effort).
    if !cache_pending.is_empty() {
        let batch = std::mem::take(&mut cache_pending);
        let client2 = cache_client.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let mut client = client2.lock().unwrap();
            let _ = client.upsert(&batch);
            let _ = client.flush();
        })
        .await;
    }
    // Batch persist (mục 9): flush nốt đếm topchat chờ trong RAM rồi
    // ghi store JSON ra đĩa trước khi dừng — set() đã debounce nên dữ
    // liệu mới nhất có thể còn chưa ghi. Best-effort: lỗi chỉ log.
    if !topchat_pending.lock().unwrap().is_empty() {
        flush_topchat_to_store(&router.thread_store, &topchat_pending).await;
    }
    if let Err(e) = router.thread_store.store.flush().await {
        println!("[store] flush cuối khi shutdown lỗi: {e}");
    }
    // Dừng listener đang giữ — chỉ gọi khi shutdown thật (vòng lặp đã
    // thoát do SIGINT/SIGTERM hoặc 3 lần fail liên tiếp).
    bot.stop_listen().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::sync::oneshot;

    #[test]
    fn caption_and_photo_can_share_client_id_but_replays_match() {
        let key = |msg, kind| {
            message_id(&json!({"data":{"msgId":msg, "msgType":kind}}), "user", Some("1".into()))
        };
        assert!(key(42, "text") != key(43, "photo"));
        assert!(key(43, "photo") == key(43, "photo"));
        assert!(key(0, "text") != key(0, "photo"));
    }

    #[test]
    fn restore_temp_gif_suffix_chi_gif_that_moi_co_duoi() {
        assert_eq!(restore_temp_gif_suffix(b"GIF89a\x01\x02"), ".gif");
        assert_eq!(restore_temp_gif_suffix(b"GIF87a\x01\x02"), ".gif");
        assert_eq!(restore_temp_gif_suffix(b"\x89PNG\r\n\x1a\n"), "");
        assert_eq!(restore_temp_gif_suffix(b""), "");
        assert_eq!(restore_temp_gif_suffix(b"GIF89"), "");
    }

    #[test]
    fn gif_reply_ids_lay_duoc_ca_hai_id() {
        let v = json!({"msgId": 123, "cliMsgId": 456});
        assert_eq!(gif_reply_ids(&v), Some((123, 456)));
        let v2 = json!({"msgId": "789", "cliMsgId": "101"});
        assert_eq!(gif_reply_ids(&v2), Some((789, 101)));
        let v3 = json!({"msgId": 1});
        assert_eq!(gif_reply_ids(&v3), None);
    }

    #[test]
    fn chat_frame_du_4_dong_va_can_le() {
        let frame = chat_frame(
            "07:39:12",
            "Trần Đình Quang",
            "Chủ",
            "418669971689260834",
            "Nhóm test (1071396243319512371)",
            "lệnh",
            "/stk 1",
        );
        let lines: Vec<&str> = frame.lines().collect();
        assert_eq!(lines.len(), 6); // header + 4 dòng + footer
        assert!(lines[0].starts_with("┌─ 07:39:12 "));
        assert!(lines[0].ends_with('┐'));
        assert!(lines[5].starts_with('└') && lines[5].ends_with('┘'));
        // Mọi dòng cùng độ rộng (tính theo char) để khung không lệch.
        let widths: Vec<usize> = lines.iter().map(|l| l.chars().count()).collect();
        assert!(
            widths.iter().all(|w| *w == widths[0]),
            "dòng lệch: {widths:?}\n{frame}"
        );
        assert!(frame.contains("Người gửi: Trần Đình Quang (Chủ) · 418669971689260834"));
        assert!(frame.contains("Nhóm: Nhóm test (1071396243319512371)"));
        assert!(frame.contains("Loại: lệnh"));
        assert!(frame.contains("Nội dung: /stk 1"));
    }

    #[test]
    fn message_kind_phan_loai_dung() {
        let cmd = json!({"data": {"msgType": "chat.text", "content": "/menu"}});
        assert_eq!(message_kind(&cmd, "/menu", "/"), "lệnh");
        let plain = json!({"data": {"msgType": "chat.text", "content": "hello"}});
        assert_eq!(message_kind(&plain, "hello", "/"), "tin thường");
        let sticker = json!({"data": {"msgType": "chat.sticker"}});
        assert_eq!(message_kind(&sticker, "", "/"), "sticker");
        let photo = json!({"data": {"msgType": "chat.photo"}});
        assert_eq!(message_kind(&photo, "", "/"), "ảnh");
        let voice = json!({"data": {"msgType": "chat.voice"}});
        assert_eq!(message_kind(&voice, "", "/"), "voice");
        // Text không bắt đầu bằng prefix nhóm thì không phải lệnh.
        let other_prefix = json!({"data": {"msgType": "chat.text"}});
        assert_eq!(message_kind(&other_prefix, "/menu", "!"), "tin thường");
    }

    #[test]
    fn colorize_frame_border_chi_to_vien() {
        let frame = chat_frame(
            "07:39:12",
            "Trần Đình Quang",
            "Chủ",
            "418669971689260834",
            "Nhóm test (1071396243319512371)",
            "lệnh",
            "/stk 1 ─ test",
        );
        assert!(!frame.contains('\x1b')); // khung thuần không có ANSI
        let colored = colorize_frame_border(&frame, "96");
        // Viền được tô: góc trái trên + góc phải dưới nằm trong span màu.
        assert!(colored.contains("\x1b[96m┌"));
        assert!(colored.contains("┘\x1b[0m"));
        // Nội dung KHÔNG bị tô: tên/người gửi, lệnh và ký tự ─ trong
        // nội dung đứng ngoài mọi span ANSI (không có escape ngay trước).
        assert!(!colored.contains("\x1b[96mTrần"));
        assert!(!colored.contains("\x1b[96m/stk"));
        assert!(!colored.contains("\x1b[96m─ test"));
        // Bỏ mã ANSI thì về đúng khung thuần (file log dùng bản này).
        let stripped: String = colored.replace("\x1b[96m", "").replace("\x1b[0m", "");
        assert_eq!(stripped, frame);
    }

    #[test]
    fn frame_border_color_nam_trong_bang_6_mau() {
        let mut seen = std::collections::HashSet::new();
        for seed in 0..1000u64 {
            let c = frame_border_color(seed);
            assert!(FRAME_BORDER_COLORS.contains(&c), "mã lạ: {c}");
            seen.insert(c);
        }
        // Trộn đều: 1000 seed phải ra nhiều màu khác nhau, không dồn 1 màu.
        assert!(seen.len() >= 4, "chỉ ra {} màu: {seen:?}", seen.len());
    }

    #[test]
    fn self_filter_distinguishes_senders_within_same_batch() {
        let batch = ListenerEvent::GroupMessage(json!({"data": {"groupMsgs": [
            {"idTo":"group", "uidFrom":"0"}, {"idTo":"group", "uidFrom":"user"}
        ]}}));
        let senders: Vec<_> = expand_group_messages(batch, "bot").into_iter().filter_map(|e| {
            let (_, sender, _, _, _) = parse_message_event(&e)?;
            let ListenerEvent::GroupMessage(raw) = e else { return None };
            (!is_self_message(&raw, &sender, "bot")).then_some(sender)
        }).collect();
        assert_eq!(senders, ["user"]);
    }

    #[test]
    fn dedup_rejects_replay_within_ttl() {
        let mut cache = DedupCache::new();
        let now = Instant::now();
        let key = (
            true,
            "g1".to_string(),
            MessageId::Server("m1".to_string()),
        );
        assert!(cache.insert(key.clone(), now));
        assert!(!cache.insert(key.clone(), now));
        // Tin khác nhóm / khác id vẫn là tin mới.
        assert!(cache.insert(
            (true, "g2".to_string(), MessageId::Server("m1".to_string())),
            now
        ));
    }

    #[test]
    fn dedup_evicts_oldest_after_cap() {
        let mut cache = DedupCache::new();
        let now = Instant::now();
        for i in 0..DEDUP_CAP {
            assert!(cache.insert(
                (true, "g1".to_string(), MessageId::Server(format!("m{i}"))),
                now
            ));
        }
        // Vượt cap: tin cũ nhất bị đẩy ra, gửi lại thì coi như mới.
        assert!(cache.insert(
            (true, "g1".to_string(), MessageId::Server("m-new".to_string())),
            now
        ));
        assert!(cache.insert(
            (true, "g1".to_string(), MessageId::Server("m0".to_string())),
            now
        ));
    }

    #[test]
    fn dedup_expires_after_ttl() {
        let mut cache = DedupCache::new();
        let now = Instant::now();
        let key = (
            false,
            "dm".to_string(),
            MessageId::Server("m1".to_string()),
        );
        assert!(cache.insert(key.clone(), now));
        assert!(!cache.insert(key.clone(), now));
        // Quá 30 phút: entry hết hạn, tin gửi lại coi như mới.
        assert!(cache.insert(key, now + DEDUP_TTL + Duration::from_secs(1)));
    }

    #[test]
    fn parse_group_event_join_and_leave() {
        let raw = json!({
            "threadId": "g1",
            "type": "join",
            "data": { "updateMembers": [
                {"id": "u1", "dName": "An"},
                {"id": "u2", "dName": "Bình"},
            ]},
        });
        let (tid, kind, members) = parse_group_event(&raw).unwrap();
        assert_eq!(tid, "g1");
        assert_eq!(kind, "join");
        assert_eq!(
            members,
            vec![
                ("u1".to_string(), "An".to_string()),
                ("u2".to_string(), "Bình".to_string()),
            ]
        );
        let raw = json!({
            "threadId": "g1",
            "type": "leave",
            "data": { "updateMembers": [{"id": "u1", "dName": "An"}] },
        });
        let (_, kind, _) = parse_group_event(&raw).unwrap();
        assert_eq!(kind, "leave");
        // Tin thường không có updateMembers thì không phải event nhóm.
        assert!(parse_group_event(&json!({"data": {"content": "hello"}})).is_none());
        // updateMembers rỗng thì bỏ.
        assert!(parse_group_event(
            &json!({"threadId": "g1", "type": "join", "data": {"updateMembers": []}})
        )
        .is_none());
    }

    #[test]
    fn cache_value_for_uses_cli_id_and_backfills_timestamp() {
        let event = ListenerEvent::GroupMessage(json!({
            "threadId": "g1",
            "data": {"cliMsgId": "c1", "msgId": "m1", "uidFrom": "u1"},
        }));
        let (key, value) = cache_value_for(&event, "g1", 1_700_000_000_000).unwrap();
        assert_eq!(key, "g1:c1");
        // Frame không mang timestamp thì bù lúc nhận (để /delmsg lọc được).
        assert_eq!(value["data"]["timestamp"], json!(1_700_000_000_000i64));
        // Tin không có id nào thì bỏ qua (không tra cứu được).
        let event = ListenerEvent::GroupMessage(json!({
            "threadId": "g1",
            "data": {"uidFrom": "u1"},
        }));
        assert!(cache_value_for(&event, "g1", 1_700_000_000_000).is_none());
    }

    #[test]
    fn cached_undo_value_carries_thread_and_timestamp() {
        let raw = json!({
            "threadId": "g1",
            "data": {
                "uidFrom": "u1",
                "msgType": "text",
                "content": {"title": "hello"},
            },
        });
        let cached = cached_undo_value(&raw, "g1", 1_700_000_000_000).unwrap();
        assert_eq!(cached["threadId"], "g1");
        assert_eq!(cached["timestamp"], json!(1_700_000_000_000i64));
        assert_eq!(cached["uidFrom"], "u1");
    }

    #[test]
    fn looks_like_prefixed_cases() {
        assert!(looks_like_prefixed("/menu"));
        assert!(looks_like_prefixed("!help"));
        assert!(!looks_like_prefixed("hello"));
        assert!(!looks_like_prefixed(""));
        assert!(!looks_like_prefixed("  /menu"));
    }

    #[test]
    fn topchat_timestamp_va_content_trich_tu_event_tho() {
        // ms giữ nguyên; giây *1000; chuỗi số cũng parse; 0/vắng -> None.
        let raw = json!({"data": {"timestamp": 1_700_000_000_000i64}});
        assert_eq!(message_timestamp_ms(&raw), Some(1_700_000_000_000));
        let raw = json!({"data": {"ts": 1_700_000_000i64}});
        assert_eq!(message_timestamp_ms(&raw), Some(1_700_000_000_000));
        let raw = json!({"timestamp": "1700000000"});
        assert_eq!(message_timestamp_ms(&raw), Some(1_700_000_000_000));
        let raw = json!({"data": {"timestamp": 0}});
        assert_eq!(message_timestamp_ms(&raw), None);
        let raw = json!({"data": {}});
        assert_eq!(message_timestamp_ms(&raw), None);
        // msgType lấy từ data.
        let raw = json!({"data": {"msgType": "sticker"}});
        assert_eq!(message_type_of(&raw), "sticker");
        assert_eq!(message_type_of(&json!({"data": {}})), "");
        // Content: text rỗng nhưng có msgType / content object thì đếm được
        // (sticker/ảnh); không có gì cả thì không đếm.
        assert!(has_topchat_content(&json!({"data": {"msgType": "sticker"}}), ""));
        assert!(has_topchat_content(
            &json!({"data": {"content": {"title": ""}}}),
            ""
        ));
        assert!(!has_topchat_content(&json!({"data": {}}), ""));
        assert!(!has_topchat_content(&json!({"data": {"content": {}}}), ""));
        assert!(has_topchat_content(&json!({"data": {}}), "hello"));
    }

    struct TestJob {
        name: &'static str,
        delay: Duration,
        hold: Option<oneshot::Receiver<()>>,
        started: Option<oneshot::Sender<()>>,
        done: Option<oneshot::Sender<()>>,
    }

    #[tokio::test]
    async fn thread_queue_rejects_new_job_when_full() {
        let mut workers = HashMap::new();
        let (tx, mut rx) = mpsc::channel::<&'static str>(1);
        tx.try_send("already-queued").unwrap();
        workers.insert("group-a".to_string(), tx);

        let result = enqueue_on_thread(
            &mut workers,
            "group-a".to_string(),
            "new-job",
            || panic!("queue đã tồn tại, không được tạo worker khác"),
        );
        assert_eq!(result, Err("new-job"));
        assert_eq!(rx.recv().await, Some("already-queued"));

        let accepted = enqueue_on_thread(
            &mut workers,
            "group-a".to_string(),
            "after-drain",
            || panic!("phải dùng worker cũ"),
        );
        assert_eq!(accepted, Ok(()));
        assert_eq!(rx.recv().await, Some("after-drain"));
    }

    #[tokio::test]
    async fn thread_workers_preserve_order_without_blocking_other_threads() {
        let mut workers = HashMap::new();
        let completed = Arc::new(Mutex::new(Vec::new()));
        let (b_done, b_done_rx) = oneshot::channel();
        let (a_started, a_started_rx) = oneshot::channel();
        let (a_release, a_release_rx) = oneshot::channel();
        let (a_last_done, a_last_done_rx) = oneshot::channel();

        let spawn = {
            let completed = completed.clone();
            move || {
                let (tx, mut rx) = mpsc::channel::<TestJob>(THREAD_QUEUE_CAPACITY);
                let completed = completed.clone();
                tokio::spawn(async move {
                    while let Some(job) = rx.recv().await {
                        if let Some(started) = job.started {
                            let _ = started.send(());
                        }
                        if let Some(hold) = job.hold {
                            let _ = hold.await;
                        }
                        tokio::time::sleep(job.delay).await;
                        completed.lock().unwrap().push(job.name);
                        if let Some(done) = job.done {
                            let _ = done.send(());
                        }
                    }
                });
                tx
            }
        };

        enqueue_on_thread(
            &mut workers,
            "group-a".to_string(),
            TestJob {
                name: "a-slow",
                delay: Duration::from_millis(20),
                hold: Some(a_release_rx),
                started: Some(a_started),
                done: None,
            },
            &spawn,
        )
        .unwrap_or_else(|_| panic!("queue group-a còn chỗ"));
        enqueue_on_thread(
            &mut workers,
            "group-a".to_string(),
            TestJob {
                name: "a-last",
                delay: Duration::ZERO,
                hold: None,
                started: None,
                done: Some(a_last_done),
            },
            &spawn,
        )
        .unwrap_or_else(|_| panic!("queue group-a còn chỗ"));
        enqueue_on_thread(
            &mut workers,
            "group-b".to_string(),
            TestJob {
                name: "b-fast",
                delay: Duration::ZERO,
                hold: None,
                started: None,
                done: Some(b_done),
            },
            &spawn,
        )
        .unwrap_or_else(|_| panic!("queue group-b còn chỗ"));

        tokio::time::timeout(Duration::from_secs(2), a_started_rx)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), b_done_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*completed.lock().unwrap(), vec!["b-fast"]);

        let _ = a_release.send(());
        tokio::time::timeout(Duration::from_secs(2), a_last_done_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*completed.lock().unwrap(), vec!["b-fast", "a-slow", "a-last"]);
    }

    /// Spec thẻ notice Anti: card Aurora, chip ANTI, footer JOHNTRAN —
    /// cùng shape với thẻ toggle của router; caption tag qua
    /// `tag_caller_reply` nên thẻ nào cũng có `@Tên\nJOHNTRAN\n...`.
    #[test]
    fn anti_notice_card_spec_dung_shape_aurora() {
        let spec = anti_notice_card_spec(
            "CẢNH BÁO ANTI",
            "nhóm không cho phép gửi mã QR.",
            "ANTI / CẢNH CÁO",
            "An",
            "Cảnh cáo lần 1/3 — tái phạm lần 4 sẽ bị kick.",
        );
        assert_eq!(spec["type"], "card");
        assert_eq!(spec["title"], "CẢNH BÁO ANTI");
        assert_eq!(spec["subtitle"], "nhóm không cho phép gửi mã QR.");
        assert_eq!(spec["theme"], "Aurora Cyber");
        assert_eq!(spec["brand"], "JOHNTRAN");
        assert_eq!(spec["chip"], "ANTI / CẢNH CÁO");
        assert_eq!(spec["footer"], "JOHNTRAN • GROUP SECURITY");
        assert_eq!(spec["rows"][0]["label"], "THÀNH VIÊN VI PHẠM");
        assert_eq!(spec["rows"][0]["lines"][0], "An");
        assert!(spec["rows"][0]["lines"][1]
            .as_str()
            .unwrap()
            .contains("Cảnh cáo lần 1/3"));
    }

    #[test]
    fn anti_warning_status_canh_cao_kick_bot() {
        let no_kick = KickReport::default();
        assert!(anti_warning_status(Some(1), false, &no_kick, false).contains("Cảnh cáo lần 1/3"));
        let kicked = KickReport {
            attempted: true,
            succeeded: true,
            error: None,
        };
        assert!(anti_warning_status(None, true, &kicked, false).contains("đã kick khỏi nhóm"));
        let kick_failed = KickReport {
            attempted: true,
            succeeded: false,
            error: Some("Zalo từ chối".to_string()),
        };
        assert!(anti_warning_status(None, true, &kick_failed, false)
            .contains("kick chưa thành công"));
        assert!(anti_warning_status(None, false, &no_kick, true).contains("chỉ thu hồi"));
    }

    #[test]
    fn settings_changing_command_nhan_dung_lenh_doi_thiet_lap() {
        // Đổi thiết lập nhóm: /bot, hub anti, 22 toggle, /autokick + alias.
        assert!(settings_changing_command("/bot on", "/"));
        assert!(settings_changing_command("/bot off", "/"));
        assert!(settings_changing_command("/anti link on", "/"));
        assert!(settings_changing_command("/antilink on", "/"));
        assert!(settings_changing_command("/antilink", "/"));
        assert!(settings_changing_command("/antispam off", "/"));
        assert!(settings_changing_command("/autokick on", "/"));
        assert!(settings_changing_command("/kick add xxx", "/"));
        assert!(settings_changing_command("/AntiLink ON", "/"));
        // Không đổi thiết lập: lệnh thường, tin thường, prefix khác.
        assert!(!settings_changing_command("/menu", "/"));
        assert!(!settings_changing_command("/status", "/"));
        assert!(!settings_changing_command("/stk 5", "/"));
        assert!(!settings_changing_command("hello", "/"));
        assert!(!settings_changing_command("!bot on", "/"));
        assert!(!settings_changing_command("/mybot", "/"));
    }

    /// Invalidate xong thì `get` đọc lại store ngay thay vì trả cờ cũ
    /// tới 60s — hồi quy cho lỗi "/bot on + /antilink on xong test
    /// liền vẫn im lặng" (cache TTL 60s).
    #[tokio::test]
    async fn settings_cache_invalidate_doc_lai_store_ngay() {
        let dir = std::env::temp_dir().join(format!(
            "listen-settings-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = store::ThreadData::default();
        data.bot_enabled = Some(true);
        data.anti_link = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi ThreadData");
        let cache = SettingsCache::new("/".to_string());
        let first = cache.get(&router, "g1").await;
        assert!(first.bot_enabled);
        assert!(first.flags.anti_link);
        // Đổi thẳng store (như lệnh toggle/panel vừa làm): chưa
        // invalidate thì get vẫn trả cờ cũ (cache TTL 60s).
        let mut data2 = store::ThreadData::default();
        data2.bot_enabled = Some(false);
        data2.anti_link = Some(false);
        router
            .thread_store
            .set_data("g1", &data2)
            .await
            .expect("ghi ThreadData moi");
        let stale = cache.get(&router, "g1").await;
        assert!(stale.bot_enabled, "chua invalidate: cache cu phai con");
        cache.invalidate("g1");
        let fresh = cache.get(&router, "g1").await;
        assert!(!fresh.bot_enabled);
        assert!(!fresh.flags.anti_link);
        let _ = std::fs::remove_file(db);
    }

    #[test]
    fn group_admin_state_of_creator_admin_member_va_thieu_du_lieu() {
        let info = json!({"creatorId": "111", "adminIds": ["222", "333"]});
        // Trưởng nhóm + QTV → true.
        assert_eq!(group_admin_state_of(Some(&info), "111"), Some(true));
        assert_eq!(group_admin_state_of(Some(&info), "222"), Some(true));
        // Thành viên thường, đủ dữ liệu → false (chắc chắn không phải QTV).
        assert_eq!(group_admin_state_of(Some(&info), "999"), Some(false));
        // Không có info → None (không xác minh được → autokick bỏ qua).
        assert_eq!(group_admin_state_of(None, "111"), None);
        // Chỉ có creator, không có danh sách admin → không kết luận được.
        let no_admins = json!({"creatorId": "111"});
        assert_eq!(group_admin_state_of(Some(&no_admins), "111"), Some(true));
        assert_eq!(group_admin_state_of(Some(&no_admins), "999"), None);
        // Dạng admins object {id}/{uid} + id số.
        let obj_admins = json!({"creatorId": "111", "admins": [{"id": "444"}, {"uid": 555}]});
        assert_eq!(group_admin_state_of(Some(&obj_admins), "444"), Some(true));
        assert_eq!(group_admin_state_of(Some(&obj_admins), "555"), Some(true));
        assert_eq!(group_admin_state_of(Some(&obj_admins), "999"), Some(false));
    }

    #[test]
    fn is_privileged_uid_chi_admin_support_bot() {
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["111".to_string()];
        cfg.support_bot = vec!["222".to_string()];
        assert!(is_privileged_uid(&cfg, "111"));
        assert!(is_privileged_uid(&cfg, "222"));
        assert!(!is_privileged_uid(&cfg, "999"));
        // Uid rỗng không bao giờ là admin (tránh "" trong config lọt qua).
        assert!(!is_privileged_uid(&cfg, ""));
    }

    #[test]
    fn autokick_should_process_mien_tru_qtv_admin_bot() {
        // Hồi quy call-site: quyết định xử lý = khớp từ cấm + không miễn trừ.
        let cfg = AutoKickConfig {
            enabled: true,
            words: vec!["ngu".to_string()],
            ..Default::default()
        };
        let warn = autokick_event_action(&cfg, "u1", "ngu");
        assert!(matches!(warn, AutoKickEventAction::Warn { .. }));
        let none = autokick_event_action(&cfg, "u1", "chào mọi người");
        assert!(matches!(none, AutoKickEventAction::NoAction));
        // Tin của chính bot / admin-support bot / QTV → bỏ qua, dù khớp từ cấm.
        assert!(!autokick_should_process(true, false, Some(false), &warn));
        assert!(!autokick_should_process(false, true, Some(false), &warn));
        assert!(!autokick_should_process(false, false, Some(true), &warn));
        // Không xác minh được QTV → theo JS (`!== false`) cũng bỏ qua.
        assert!(!autokick_should_process(false, false, None, &warn));
        // Thành viên thường, xác minh chắc chắn không phải QTV → xử lý.
        assert!(autokick_should_process(false, false, Some(false), &warn));
        // Không khớp từ cấm → không xử lý, kể cả thành viên thường.
        assert!(!autokick_should_process(false, false, Some(false), &none));
    }

    #[tokio::test]
    async fn autokick_lock_chan_task_thu_hai_den_khi_task_dau_xong() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let rt = AntiRuntime::new();
        // Cùng nhóm → cùng 1 khóa.
        let lock = rt.autokick_lock("g1").await;
        assert!(Arc::ptr_eq(&lock, &rt.autokick_lock("g1").await));
        // Nhóm khác → khóa khác, không bị chặn.
        let other = rt.autokick_lock("g2").await;
        assert!(!Arc::ptr_eq(&lock, &other));
        assert!(other.try_lock().is_ok());
        // Giữ khóa nhóm g1: task thứ 2 cùng nhóm không vào được.
        let guard = lock.lock().await;
        let done = Arc::new(AtomicBool::new(false));
        let done2 = done.clone();
        let lock2 = rt.autokick_lock("g1").await;
        let h = tokio::spawn(async move {
            let _g = lock2.lock().await;
            done2.store(true, Ordering::SeqCst);
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!done.load(Ordering::SeqCst), "task 2 phai cho khoa g1");
        drop(guard);
        h.await.expect("task 2 phai xong sau khi nha khoa");
        assert!(done.load(Ordering::SeqCst));
    }

    // tag_caller_reply (quy tắc tag 2026-11-27): mọi Reply đều phải
    // mang mention thật của người gọi.
    fn caller_mention(r: &Reply) -> Vec<SendMention> {
        match r {
            Reply::TextWithMentions { mentions, .. }
            | Reply::AttachmentWithMentions { mentions, .. }
            | Reply::AttachmentWithFollowupText { mentions, .. }
            | Reply::AttachmentWithFollowupAttachment { mentions, .. }
            | Reply::Voice { mentions, .. }
            | Reply::StyledText { mentions, .. }
            | Reply::Attachments { mentions, .. } => mentions.clone(),
            _ => vec![],
        }
    }

    fn reply_text(r: &Reply) -> String {
        match r {
            Reply::Text(t)
            | Reply::TextWithMentions { text: t, .. }
            | Reply::Attachment { text: t, .. }
            | Reply::AttachmentWithMentions { text: t, .. }
            | Reply::AttachmentWithFollowupText { text: t, .. }
            | Reply::AttachmentWithFollowupAttachment { text: t, .. }
            | Reply::Voice { text: t, .. }
            | Reply::StyledText { text: t, .. }
            | Reply::Attachments { text: t, .. }
            | Reply::AttachmentRecall { text: t, .. }
            | Reply::AttachmentWithMentionsRecall { text: t, .. } => t.clone(),
            Reply::None => String::new(),
        }
    }

    #[test]
    fn tag_text_prepends_caller_tag() {
        let r = tag_caller_reply(Reply::Text("xin chào".to_string()), "u1", "Quang");
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\nxin chào");
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
        );
    }

    #[test]
    fn tag_followup_text_gan_mention_ca_card_lan_link() {
        // Entry card game (§2c): caption chưa có tag -> prepend tag +
        // JOHNTRAN; tin link đã có "@Tên\nJOHNTRAN" -> chỉ gắn mention
        // thật, không prepend thêm dòng tag mới.
        let r = tag_caller_reply(
            Reply::AttachmentWithFollowupText {
                text: "Chơi Tu Tiên trên web.".to_string(),
                file: PathBuf::from("/tmp/a.png"),
                mentions: vec![],
                followup: "@Quang\nJOHNTRAN\nChơi Tu Tiên tại đây:\nhttps://x/game/tt?t=abc".to_string(),
                followup_mentions: vec![],
            },
            "u1",
            "Quang",
        );
        assert_eq!(
            reply_text(&r),
            "@Quang\nJOHNTRAN\nChơi Tu Tiên trên web."
        );
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
        );
        match r {
            Reply::AttachmentWithFollowupText { followup, followup_mentions, .. } => {
                assert_eq!(
                    followup,
                    "@Quang\nJOHNTRAN\nChơi Tu Tiên tại đây:\nhttps://x/game/tt?t=abc"
                );
                assert_eq!(
                    followup_mentions,
                    vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
                );
            }
            other => panic!("mong doi AttachmentWithFollowupText, nhan {:?}", other),
        }
    }

    #[test]
    fn tag_followup_attachment_gan_mention_ca_stk_lan_the_huong_dan() {
        // Bare prefix (gui stk rieng): tin 1 stk caption ngan chua co
        // tag -> prepend tag + JOHNTRAN; tin 2 the huong dan cung chua
        // co tag -> prepend tag + JOHNTRAN (khong chi gan mention).
        let r = tag_caller_reply(
            Reply::AttachmentWithFollowupAttachment {
                text: "🎲 Khung ngẫu nhiên #12".to_string(),
                file: PathBuf::from("/tmp/stk.webp"),
                mentions: vec![],
                followup_text: "Dấu lệnh của nhóm này là `/`".to_string(),
                followup_file: PathBuf::from("/tmp/card.jpg"),
                followup_mentions: vec![],
            },
            "u1",
            "Quang",
        );
        assert_eq!(
            reply_text(&r),
            "@Quang\nJOHNTRAN\n🎲 Khung ngẫu nhiên #12"
        );
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
        );
        match r {
            Reply::AttachmentWithFollowupAttachment {
                followup_text,
                followup_mentions,
                ..
            } => {
                assert_eq!(
                    followup_text,
                    "@Quang\nJOHNTRAN\nDấu lệnh của nhóm này là `/`"
                );
                assert_eq!(
                    followup_mentions,
                    vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
                );
            }
            other => panic!(
                "mong doi AttachmentWithFollowupAttachment, nhan {:?}",
                other
            ),
        }
    }

    #[test]
    fn tag_attachments_prepends_caller_tag() {
        // /tiktok trả Attachments (video + nhạc): caption file đầu phải
        // mang tag + mention thật của người gọi.
        let r = tag_caller_reply(
            Reply::Attachments {
                text: "cap".to_string(),
                files: vec![PathBuf::from("v.mp4")],
                mentions: vec![],
            },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\ncap");
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
        );
    }

    #[test]
    fn tag_text_empty_and_already_tagged_stay_text() {
        let r = tag_caller_reply(Reply::Text(String::new()), "u1", "Quang");
        assert!(matches!(r, Reply::Text(ref t) if t.is_empty()));
        let r = tag_caller_reply(
            Reply::Text("@Quang\nxin chào".to_string()),
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\nxin chào");
    }

    #[test]
    fn tag_attachment_empty_caption_becomes_tag_only() {
        let r = tag_caller_reply(
            Reply::Attachment { text: String::new(), file: PathBuf::from("/tmp/a.png") },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN");
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
        );
    }

    #[test]
    fn tag_with_mentions_keeps_caller_when_present() {
        // /menu, /anti đã tự tag người gọi — giữ nguyên, không tag đúp.
        let r = tag_caller_reply(
            Reply::AttachmentWithMentions {
                text: "@Quang\n🛡️ Bảo vệ nhóm".to_string(),
                file: PathBuf::from("/tmp/a.png"),
                mentions: vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }],
            },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\n🛡️ Bảo vệ nhóm");
        assert_eq!(caller_mention(&r).len(), 1);
    }

    #[test]
    fn tag_johntran_not_duplicated_when_present() {
        // Text đã có "@Tên\nJOHNTRAN" + mention người gọi thì giữ nguyên,
        // không chèn JOHNTRAN lần nữa.
        let r = tag_caller_reply(
            Reply::TextWithMentions {
                text: "@Quang\nJOHNTRAN\n🛡️ Bảo vệ nhóm".to_string(),
                mentions: vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }],
            },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\n🛡️ Bảo vệ nhóm");
        assert_eq!(caller_mention(&r).len(), 1);
    }

    #[test]
    fn tag_with_mentions_merges_caller_and_shifts_turn_mention() {
        // /tlmn: mention người đến lượt phải giữ đúng span sau khi
        // prepend "@Quang\n" (dời theo UTF-16).
        let caption = "BÀN 1\n\n🎯 @An — tới lượt bạn, hãy đánh bài!".to_string();
        let turn_pos = "BÀN 1\n\n🎯 ".encode_utf16().count() as i64;
        let r = tag_caller_reply(
            Reply::AttachmentWithMentions {
                text: caption,
                file: PathBuf::from("/tmp/a.png"),
                mentions: vec![SendMention { uid: "u2".to_string(), pos: turn_pos, len: 3 }],
            },
            "u1",
            "Quang",
        );
        assert!(reply_text(&r).starts_with("@Quang\nJOHNTRAN\nBÀN 1"));
        assert_eq!(
            caller_mention(&r),
            vec![
                SendMention { uid: "u1".to_string(), pos: 0, len: 6 },
                SendMention { uid: "u2".to_string(), pos: turn_pos + 16, len: 3 },
            ]
        );
    }

    #[test]
    fn tag_hon_shifts_target_mention_after_caller() {
        // /hon: mention người được hôn ở pos 0 phải dời xuống sau tag
        // người gọi, giữ nguyên len (UTF-16 của tên).
        let r = tag_caller_reply(
            Reply::AttachmentWithMentions {
                text: "Nguyễn Văn A 𝗕𝗮𝗲 𝗰𝗵𝗼 𝗮𝗻𝗵 𝘁𝗵𝗼̛𝗺 𝗺𝗼̣̂𝘁 𝗰𝗮́𝗶 𝗻𝗲̀ 💞".to_string(),
                file: PathBuf::from("/tmp/hon.gif"),
                mentions: vec![SendMention { uid: "u3".to_string(), pos: 0, len: 12 }],
            },
            "u1",
            "Quang",
        );
        assert!(reply_text(&r).starts_with("@Quang\nJOHNTRAN\nNguyễn Văn A"));
        assert_eq!(
            caller_mention(&r),
            vec![
                SendMention { uid: "u1".to_string(), pos: 0, len: 6 },
                SendMention { uid: "u3".to_string(), pos: 16, len: 12 },
            ]
        );
    }

    #[test]
    fn tag_voice_empty_text_becomes_tag_only() {
        // /getvoice: text rỗng → chỉ gửi tin tag trần rồi voice note.
        let r = tag_caller_reply(
            Reply::Voice { text: String::new(), file: PathBuf::from("/tmp/g.aac"), mentions: vec![] },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN");
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 6 }]
        );
    }

    #[test]
    fn tag_voice_and_styled_prepend_caller_tag() {
        let r = tag_caller_reply(
            Reply::Voice { text: "xin chào".to_string(), file: PathBuf::from("/tmp/n.aac"), mentions: vec![] },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\nxin chào");
        assert_eq!(caller_mention(&r).len(), 1);
        let r = tag_caller_reply(
            Reply::StyledText { text: "danh sách nhạc".to_string(), mentions: vec![] },
            "u1",
            "Quang",
        );
        assert_eq!(reply_text(&r), "@Quang\nJOHNTRAN\ndanh sách nhạc");
        assert_eq!(caller_mention(&r).len(), 1);
    }

    #[test]
    fn tag_empty_display_name_falls_back_to_uid() {
        let r = tag_caller_reply(Reply::Text("hi".to_string()), "u1", "");
        assert_eq!(reply_text(&r), "@u1\nJOHNTRAN\nhi");
        assert_eq!(
            caller_mention(&r),
            vec![SendMention { uid: "u1".to_string(), pos: 0, len: 3 }]
        );
    }

    #[test]
    fn message_cache_candidates_thu_release_truoc_debug() {
        // Gỡ CARGO_TARGET_DIR để danh sách mặc định không bị chen thêm.
        let prev = std::env::var_os("CARGO_TARGET_DIR");
        std::env::remove_var("CARGO_TARGET_DIR");
        let cands = message_cache_candidates(Some(PathBuf::from("/x/bin")));
        if let Some(v) = prev {
            std::env::set_var("CARGO_TARGET_DIR", v);
        }
        assert_eq!(cands[0], PathBuf::from("/x/bin/message-cache"));
        assert_eq!(
            cands[1],
            PathBuf::from("../johntran-target/release/message-cache")
        );
        assert_eq!(
            cands[2],
            PathBuf::from("../johntran-target/debug/message-cache")
        );
        assert_eq!(cands[3], PathBuf::from("target/release/message-cache"));
        assert_eq!(cands[4], PathBuf::from("target/debug/message-cache"));
        assert_eq!(cands.len(), 5);
    }

    #[test]
    fn message_cache_first_existing_bo_qua_file_thieu() {
        let dir = std::env::temp_dir().join(format!("jt-msgcache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("release")).unwrap();
        std::fs::create_dir_all(dir.join("debug")).unwrap();
        // Chỉ có bản debug → chọn debug.
        std::fs::write(dir.join("debug/message-cache"), b"").unwrap();
        let cands = vec![
            dir.join("release/message-cache"),
            dir.join("debug/message-cache"),
        ];
        assert_eq!(
            first_existing(&cands),
            Some(dir.join("debug/message-cache"))
        );
        // Thêm bản release → chọn release (ưu tiên hơn).
        std::fs::write(dir.join("release/message-cache"), b"").unwrap();
        assert_eq!(
            first_existing(&cands),
            Some(dir.join("release/message-cache"))
        );
        // Không có file nào → None.
        assert_eq!(first_existing(&[dir.join("khong-co")]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_recall_mac_dinh_60s() {
        // Không set env → mặc định 60 (tự thu hồi sau 60s như bản JS
        // cũ); đã set thì dùng đúng số đó — rỗng / không parse được /
        // 0 → 0 (tắt), nên đường lệnh không hẹn thu hồi và reaction
        // là ✅ thay vì ⏳.
        assert_eq!(parse_auto_recall_secs(None), 60);
        assert_eq!(parse_auto_recall_secs(Some("".into())), 0);
        assert_eq!(parse_auto_recall_secs(Some("abc".into())), 0);
        assert_eq!(parse_auto_recall_secs(Some("0".into())), 0);
    }

    #[test]
    fn auto_recall_env_tra_dung_so_giay() {
        assert_eq!(parse_auto_recall_secs(Some("60".into())), 60);
        assert_eq!(parse_auto_recall_secs(Some("8".into())), 8);
        assert_eq!(parse_auto_recall_secs(Some("  30  ".into())), 30);
    }

    #[test]
    fn prefix_command_may_reply_chi_bot_on_status_khi_off() {
        // Nhóm đang bật: lệnh nào cũng có thể được trả lời.
        assert!(prefix_command_may_reply(true, true, "menu", ""));
        assert!(prefix_command_may_reply(true, true, "bot", "off"));
        // Nhóm OFF: chỉ /bot on|status|trần lọt, còn lại im lặng.
        assert!(!prefix_command_may_reply(true, false, "menu", ""));
        assert!(!prefix_command_may_reply(true, false, "stk", "1"));
        assert!(!prefix_command_may_reply(true, false, "bot", "off"));
        assert!(!prefix_command_may_reply(true, false, "bot", "xyz"));
        assert!(prefix_command_may_reply(true, false, "bot", "on"));
        assert!(prefix_command_may_reply(true, false, "bot", "status"));
        assert!(prefix_command_may_reply(true, false, "bot", ""));
        // Chat riêng không qua chốt OFF.
        assert!(prefix_command_may_reply(false, false, "menu", ""));
    }

    #[test]
    fn final_reaction_khong_tha_khi_khong_co_reply() {
        // Regression: bot OFF trả Reply::None nhưng send_reply trả
        // (true, None, None) nên reaction cuối thành ✅. Cổng phải dựa vào
        // Reply, không dựa vào send_ok.
        assert_eq!(final_reaction(false, true, false), None);
        assert_eq!(final_reaction(false, false, false), None);
        // Reply thật: giữ nguyên ✅/😢/⏳ như cũ.
        assert_eq!(final_reaction(true, true, false), Some("✅"));
        assert_eq!(final_reaction(true, false, false), Some("😢"));
        assert_eq!(final_reaction(true, true, true), Some("⏳"));
        assert_eq!(final_reaction(true, false, true), Some("😢"));
    }

    #[tokio::test]
    async fn reaction_theo_prefix_moi_sau_setprefix() {
        // Regression (user 2026-12-05 19:13): sau /setprefix, lệnh
        // prefix CŨ vẫn được thả reaction còn lệnh prefix MỚI thì
        // không. Nguyên nhân: worker giữ biến `prefix` cục bộ chỉ
        // refresh theo TTL 60s, trong khi SettingsCache đã invalidate
        // ngay sau setprefix — nhánh lệnh (nơi duy nhất thả reaction)
        // phân loại sai trong 60s đó: `/menu` vào nhánh lệnh (thả 👀
        // rồi router từ chối vì prefix mới), `!menu` rớt sang đường
        // tin thường (chạy nhưng không có reaction). Fix: worker đọc
        // lại prefix mỗi tin qua `load_effective_prefix`. Test mô
        // phỏng đúng vòng đời đó: seed "/" → setprefix "!" →
        // invalidate như nhánh lệnh làm → refresh → phân loại lại.
        let dir = std::env::temp_dir().join(format!(
            "listen-reactprefix-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Router::new(cfg, store);
        let mut data = store::ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
        let fields = commands::EventFields::default();
        let settings = SettingsCache::new("/".to_string());

        // Ban đầu prefix "/" — chỉ lệnh "/" vào nhánh lệnh.
        let mut prefix = load_effective_prefix(&settings, &router, "g1", "/").await;
        assert_eq!(prefix, "/");
        assert!(is_prefixed_command("/menu", &prefix));
        assert!(!is_prefixed_command("!menu", &prefix));

        // Admin đổi prefix sang "!" (router lưu vào store).
        let r = router
            .handle_command("g1", true, "admin1", "/setprefix !", &fields)
            .await;
        assert!(
            matches!(&r, Reply::Text(t) | Reply::Attachment { text: t, .. } if t.contains("Đã đổi prefix thành `!`")),
            "setprefix: {r:?}"
        );
        // Nhánh lệnh invalidate cache ngay sau lệnh đổi thiết lập.
        settings.invalidate("g1");

        // Tin tiếp theo phải thấy prefix mới ngay (không chờ TTL 60s):
        // lệnh mới vào nhánh lệnh (có reaction), lệnh cũ không vào
        // nhánh lệnh nữa (không reaction) và router cũng không chạy nó.
        prefix = load_effective_prefix(&settings, &router, "g1", &prefix).await;
        assert_eq!(prefix, "!");
        assert!(is_prefixed_command("!menu", &prefix));
        assert!(!is_prefixed_command("/menu", &prefix));
        let r = router
            .handle_command("g1", true, "u1", "!prefix", &fields)
            .await;
        assert!(
            matches!(&r, Reply::Text(t) | Reply::Attachment { text: t, .. } if t.contains("Prefix hiện tại là `!`")),
            "!prefix: {r:?}"
        );
        assert!(matches!(
            router
                .handle_command("g1", true, "u1", "/prefix", &fields)
                .await,
            Reply::None
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}