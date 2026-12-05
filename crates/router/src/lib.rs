// Router lệnh Rust — port logic từ core/handle/handleCommand.js và
// core/listen.js, nhưng dùng code Rust đã có thay vì plugin JS.
// (Đã dời từ apps cũ john-tran sang crates/router; chỉ đổi tên crate.)
//
// - Lệnh thư viện (dùng trực tiếp, in-process): /scl qua music,
//   /lyric + /noi qua commands::music, /status qua
//   commands::system + canvas, thread data qua store.
// - Lệnh admin (role 2, commands::admin): restart, adduser, bot,
//   update, reloadconfig — map AdminStep sang Reply + hiệu ứng.
// - Lệnh anti (anti): hub `anti` + 22 toggle ghi cờ vào ThreadData.
// - Các lệnh media/tiện ích trước đây chạy bằng binary riêng đã được
//   chuyển sang handler Rust in-process trong commands/media/music/game.
// - Worker `message-cache` vẫn là dịch vụ Rust riêng (IPC qua stdin/stdout)
//   để tách I/O cache khỏi listener; đây không phải đường chạy lệnh.
// - Các lệnh in-process: spam, spamsticker, stk, delmsg, autokick,
//   autodown, autosend — chạy qua AutoStep/EventStep; spam/sticker giữ
//   một job nền cho mỗi nhóm (port core/serialJob.js).
// - Lệnh tự có trong router: menu, id, upt, stats, help.
// - Chống spam như JS: tối đa 12 lệnh / 10 giây / user / nhóm.
// - Thoát process (restart exit 2, update exit 3): router KHÔNG exit ngay
//   trong handle_command vì listen.rs gửi Reply sau đó — router hẹn
//   thoát sau 1.5s (schedule_exit) để tin nhắn kịp gửi đi như JS.
// - ZaloBot gắn sau khi login (set_bot, main gọi sau login); trước đó
//   lệnh cần API Zalo trả text lỗi rõ ràng, không panic.

mod anti_observe;

use config::Config;
use music::command::{parse_args, parse_options, MusicAction};
use music::models::{format_duration, now_playing_card, pick_prompt, track_card, track_header};
use music::{MusicEngine, Pending};
use zalo::{SendMention, ZaloBot};
use rand::seq::SliceRandom;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use store::{Store, ThreadData, ThreadStore};
use tokio::sync::{Mutex, RwLock};

#[derive(Debug)]
pub enum Reply {
    Text(String),
    TextWithMentions {
        text: String,
        mentions: Vec<SendMention>,
    },
    Attachment { text: String, file: PathBuf },
    AttachmentWithMentions {
        text: String,
        file: PathBuf,
        mentions: Vec<SendMention>,
    },
    /// Nhiều file đính kèm (vd /tiktok: video + nhạc gốc) — listen.rs
    /// gửi file đầu kèm caption, các file sau gửi tiếp trong cùng
    /// luồng (Zalo Rust chỉ nhận 1 file/tin, không gom được như
    /// `attachments: [video, audio]` của JS).
    /// `mentions`: như Voice — listen.rs gắn tag người gọi (caption file
    /// đầu mang mention thật, xem tag_caller_reply).
    Attachments {
        text: String,
        files: Vec<PathBuf>,
        mentions: Vec<SendMention>,
    },
    /// File ảnh kèm caption, tự thu hồi sau `recall_secs` giây (tb 1 của
    /// /style: thẻ RTF tự hủy 8s — user chốt 2026-11-27 ~21:47).
    /// listen.rs hẹn `undo_message` sau khi gửi xong (dùng id tin đã
    /// gửi); tag @người gọi gắn ở listen.rs → thành
    /// `AttachmentWithMentionsRecall` trước khi gửi.
    AttachmentRecall {
        text: String,
        file: PathBuf,
        recall_secs: u64,
    },
    /// Như `AttachmentRecall` nhưng đã gắn mentions (listen.rs chuyển từ
    /// `AttachmentRecall` khi thêm tag @người gọi).
    AttachmentWithMentionsRecall {
        text: String,
        file: PathBuf,
        mentions: Vec<SendMention>,
        recall_secs: u64,
    },
    /// File ảnh kèm caption + 1 tin text riêng gửi ngay sau (entry
    /// card game web + tin link Funnel riêng, DESIGN §2c — card
    /// trước, link sau). `mentions` là tag người gọi trên caption;
    /// `followup_mentions` là tag người gọi trên tin link (tin link
    /// đã có sẵn dòng `@Tên\nJOHNTRAN` nên chỉ cần gắn mention).
    AttachmentWithFollowupText {
        text: String,
        file: PathBuf,
        mentions: Vec<SendMention>,
        followup: String,
        followup_mentions: Vec<SendMention>,
    },
    /// Ảnh stk khung chủ nhân (tin 1) + thẻ Canvas hướng dẫn chi tiết
    /// (tin 2) — reply của tin chỉ có mỗi dấu lệnh (bare prefix).
    /// listen.rs gửi stk trước, thẻ hướng dẫn sau (như
    /// AttachmentWithFollowupText nhưng followup cũng là ảnh + caption
    /// đầy đủ trong 1 tin, đúng format card 1 tin nhắn). `mentions` /
    /// `followup_mentions`: tag người gọi trên từng tin.
    AttachmentWithFollowupAttachment {
        text: String,
        file: PathBuf,
        mentions: Vec<SendMention>,
        followup_text: String,
        followup_file: PathBuf,
        followup_mentions: Vec<SendMention>,
    },
    /// Voice note (file AAC) — listen.rs gửi qua ZaloBot::send_voice
    /// (+ upload_voice_url), không gửi như file đính kèm như trước.
    /// `mentions`: mention người gọi do listen.rs gắn (tag G1–G2, quy tắc
    /// tag 2026-11-27) — router để rỗng, text kèm gửi qua
    /// send_message_with_mentions (voice note tự nó không mang mention).
    Voice {
        text: String,
        file: PathBuf,
        mentions: Vec<SendMention>,
    },
    /// Chữ riêng chưa hoà vào card (fallback text khi render card lỗi):
    /// listen.rs gửi qua textProperties với 1 màu Zalo ngẫu nhiên (1-4);
    /// Zalo từ chối thì fallback text thường. Caption đính kèm ảnh card
    /// KHÔNG dùng variant này (giữ 1 tin, text thuần — user chốt 06:37).
    /// `mentions`: như Voice — listen.rs gắn tag người gọi.
    StyledText {
        text: String,
        mentions: Vec<SendMention>,
    },
    None,
}

/// Chèn dòng `JOHNTRAN` ngay dưới dòng tag đầu tiên của `text`
/// ("@Tên\nJOHNTRAN\n...") — user chốt 2026-11-27: mọi câu bot gửi
/// đi đều có chữ JOHNTRAN đứng dưới tag. Tin không bắt đầu bằng dòng
/// tag (`@...` ở dòng đầu) thì trả nguyên — không tự thêm tag mới.
pub fn insert_johntran_under_tag(text: &str) -> String {
    if !text.starts_with('@') {
        return text.to_string();
    }
    match text.find('\n') {
        Some(idx) => {
            let (first, rest) = text.split_at(idx);
            format!("{first}\nJOHNTRAN{rest}")
        }
        None => format!("{text}\nJOHNTRAN"),
    }
}

/// Mọi mention có nằm gọn trong dòng đầu của `text` không (pos/len
/// tính theo UTF-16 như Zalo) — dùng để quyết định có chèn
/// "JOHNTRAN" dưới dòng tag mà không làm lệch span mention nào
/// không (chèn sau dòng đầu thì span nằm trong dòng đầu giữ nguyên).
pub fn mentions_within_first_line(text: &str, mentions: &[SendMention]) -> bool {
    let first_len = text
        .lines()
        .next()
        .map(|l| l.encode_utf16().count())
        .unwrap_or(0) as i64;
    mentions
        .iter()
        .all(|m| m.pos >= 0 && m.pos + m.len <= first_len)
}

pub struct Router {
    /// Config lúc khởi động (listen.rs đọc trực tiếp field này).
    pub config: Config,
    pub thread_store: ThreadStore,
    anti_observer: Mutex<anti_observe::GroupObserver>,
    music: Arc<Mutex<MusicEngine>>,
    pending_music: Mutex<HashMap<String, Pending>>,
    /// Khóa đang phát nhạc theo nhóm (JS: `sendingLock` trong
    /// `core/music/command.js`, key `{threadId}:scl`): chỉ 1 bài
    /// /scl được phát mỗi nhóm tại 1 thời điểm.
    /// Bọc Arc để task nền pick nhạc (spawn từ `handle_nav`) giữ
    /// được khóa/engine sau khi dispatcher đã trả — gỡ khóa mọi
    /// đường (kể cả panic) nên không bao giờ kẹt như trước.
    sending_music: Arc<Mutex<HashSet<String>>>,
    /// Cache voiceUrl prefetch cho /scl (user 2026-12-03 15:45): gõ tên
    /// bài → prefetch top 3 trang 1 (resolve → tải → convert → upload
    /// voice trước), gõ số → pick lấy URL sẵn có, chỉ còn send_voice
    /// (~50ms) + thẻ. Bọc Arc để task nền prefetch (spawn từ
    /// `handle_music`) và task nền pick (spawn từ `handle_nav`) dùng
    /// chung sau khi dispatcher đã trả. Key xem `scl_prefetch_key`.
    scl_prefetch: SclPrefetchSlot,
    spam: Mutex<HashMap<(String, String), Vec<Instant>>>,
    started_at: Instant,
    /// ZaloBot đã login — main gắn bằng set_bot() sau khi login xong.
    /// None cho tới lúc đó; lệnh cần API Zalo trả text lỗi rõ ràng.
    bot: Mutex<Option<Arc<ZaloBot>>>,
    /// HTTP client dùng chung cho lyric/noi (LRCLIB, Google TTS).
    http: reqwest::Client,
    /// Đường dẫn config.toml để /reloadconfig đọc lại (mặc định
    /// "config.toml"; main có thể đổi qua set_config_path theo CONFIG).
    config_path: Mutex<String>,
    /// Cờ chống /update chạy chồng (JS: biến `requested` trong update.js).
    update_requested: Mutex<bool>,
    /// Config sau /reloadconfig (ưu tiên hơn `config` khi có).
    config_override: RwLock<Option<Config>>,
    /// Job spam tin nhắn đang chạy, 1 job/nhóm (JS: `running` trong
    /// spam.js, port core/serialJob.js). Bọc Arc để task nền tự dọn
    /// job khỏi map khi kết thúc.
    spam_jobs: Arc<Mutex<HashMap<String, Arc<SpamJobState>>>>,
    /// Job spam sticker đang chạy, 1 job/nhóm (JS: `running` trong
    /// spamsticker.js).
    sticker_jobs: Arc<Mutex<HashMap<String, Arc<SpamJobState>>>>,
    /// Kho sticker hiệu ứng đã nạp (TTL 30 phút như JS stickerStore.js).
    sticker_pool: Mutex<Option<StickerPoolCache>>,
    /// URL GIF autosend (assets/autosend.json) — nạp lười 1 lần.
    autosend_gifs: Mutex<Option<Vec<String>>>,
    /// Khóa chống tick autosend chạy chồng nhau (JS: biến `sending`
    /// trong `onLoad` autosend.js): tick trước chưa xong thì tick sau
    /// bỏ qua — tick chạy trong task nền, `try_lock` không bao giờ
    /// chặn đường nhận event.
    autosend_tick_lock: Mutex<()>,
    /// Khóa chống tick Tu Tiên GĐ5 chạy chồng nhau (cùng mẫu
    /// autosend_tick_lock): tick trước chưa xong thì tick sau bỏ qua.
    tutien_tick_lock: Mutex<()>,
    /// Cache hồ sơ + đường dẫn avatar local của người dùng (TTL 15 phút)
    /// để không gọi `get_user_info` + tải ảnh lặp lại mỗi lệnh (<1s).
    user_cache: Mutex<HashMap<String, CachedProfile>>,
    /// Cache BYTES avatar theo uid (TTL 15 phút = USER_CACHE_TTL) cho /stk
    /// (slow3): trước đây mỗi lần /stk đều tải lại avatar từ CDN — CDN
    /// lỗi thì Zalo-RS retry 4 lần × connect-timeout 5s ≈ 18s rồi lệnh
    /// timeout 25s (log live dis 260 fetch 18060ms). Key là uid vì URL
    /// avatar có ký `key`+`time` hết hạn liên tục, không dùng làm key được.
    /// Chỉ /stk dùng (đường render thẻ dùng cache file riêng).
    avatar_bytes_cache: Mutex<HashMap<String, (Vec<u8>, Instant)>>,
    /// Cache thông tin nhóm (`gridInfoMap[gid]`, TTL 60 giây) để
    /// `/anti`, `/delmsg` không phải gọi `get_group_info` mỗi lần (<1s).
    group_info_cache: Mutex<HashMap<String, (Instant, serde_json::Value)>>,
    /// Cache danh sách nhóm + info nhóm cho /bot status (TTL 5 phút,
    /// xem `BotStatusCache`): /bot status cũ gọi `get_all_groups` rồi
    /// `get_group_info` theo từng batch 20 nhóm nối tiếp mỗi lần
    /// (~950ms handle). Hết TTL mới gọi lại.
    bot_status_cache: Mutex<Option<BotStatusCache>>,
    /// Đếm topchat đang chờ flush, dùng chung với listen.rs (Wave 2):
    /// listen tạo đếm trong `serve()` từ handle này (xem
    /// `topchat_pending()`), arm `"topchat"` flush + đọc chẩn đoán
    /// realtime qua cùng handle — không tạo instance riêng.
    topchat_pending: Arc<std::sync::Mutex<commands::metrics::TopchatPending>>,
    /// State pipeline autodown dùng chung với listen.rs: listen tải link
    /// trong tin thường qua cùng instance; arm `"/autodown" status` đọc
    /// config `[autodown]` thật + stats live (`active_downloads`,
    /// circuit OPEN) qua cùng handle thay vì
    /// `AutodownConfig::default()` / `AutodownStats::default()` (trước
    /// đây status luôn in số mặc định). Một instance duy nhất cho cả
    /// tiến trình — không tạo state riêng ở listen hay router.
    autodown_state: Arc<Mutex<commands::autodown_event::AutodownEventState>>,
    /// Cooldown từng lệnh theo user (JS: `command.config.cooldowns`,
    /// `core/runtime/middleware/cooldown.js`): key `(lệnh, uid)` →
    /// lần chạy gần nhất. Kiểm tra sau rate-limit, trước dispatch.
    cooldowns: Mutex<HashMap<(String, String), Instant>>,
    /// Client cache tin nhắn thường trực dùng chung với listen.rs
    /// (mục 4 tối ưu): worker `message-cache` đã giữ 50k tin trong RAM
    /// (listen upsert vào đó). /delmsg tra qua client này thay vì
    /// spawn process mới mỗi truy vấn — process mới phải nạp lại
    /// snapshot `data/message_cache.json` (~1.1s với 50k tin, đo trên
    /// VM) rồi mới trả. None khi Router chạy độc lập (test) — khi đó
    /// /delmsg fallback đường spawn cũ (`query_message_cache`).
    message_cache_client: Mutex<Option<Arc<std::sync::Mutex<cache::MessageCacheClient>>>>,
    /// Lịch sử tin đã thu hồi theo nhóm (antirecall mạnh): `undo_flow`
    /// ghi qua [`Router::record_recall`] mỗi khi khôi phục thành công;
    /// `/antirecall xem [n]` đọc qua [`Router::recall_nth`]. Map RAM
    /// là bản chính; bản bền nằm ở JsonStore key
    /// `anti_recall_log:<thread_id>` (nạp lười khi nhóm chưa có trong
    /// map, ghi sau mỗi lần ghi nhận).
    recall_logs: Mutex<HashMap<String, anti::RecallLog>>,
}

#[derive(Clone)]
struct CachedProfile {
    name: Option<String>,
    /// URL avatar gốc (để `requester_profile` trả đủ bộ 3 khi đọc cache).
    avatar_url: String,
    avatar_local_or_url: String,
    fetched_at: Instant,
}

/// TTL cache hồ sơ người dùng: 15 phút (như ghi ở `user_cache`).
const USER_CACHE_TTL: Duration = Duration::from_secs(900);

/// Cache kết quả `get_all_groups` + `get_group_info` cho /bot status:
/// danh sách group id + info từng nhóm (`gridInfoMap[gid]`). TTL 5 phút
/// — danh sách nhóm + info nhóm ít đổi; cờ bật/tắt bot KHÔNG nằm trong
/// cache này (đọc tươi từ store mỗi lần) nên /bot on/off có hiệu lực ngay.
struct BotStatusCache {
    fetched_at: Instant,
    all_ids: Vec<String>,
    info_by_id: HashMap<String, serde_json::Value>,
}

/// TTL cache /bot status: 5 phút.
const BOT_STATUS_CACHE_TTL: Duration = Duration::from_secs(300);

/// Trạng thái 1 job spam/spamsticker đang chạy (port `job` trong
/// spam.js/spamsticker.js + core/serialJob.js): đếm số tin đã gửi,
/// text "X/Y" để báo dừng, cờ dừng (off chỉ đặt cờ + xóa khỏi map,
/// task nền tự thoát lặng như JS `stopSerialJob`).
struct SpamJobState {
    count: Mutex<i64>,
    times_text: String,
    cancelled: AtomicBool,
}

/// Kho sticker hiệu ứng đã nạp — router giữ để /spamsticker list/test
/// không phải tải lại, hết hạn 30 phút thì nạp lại (JS stickerStore.js).
struct StickerPoolCache {
    stickers: Vec<commands::autocmds::StickerRef>,
    fetched_at: Instant,
    log: Vec<String>,
}

const SPAM_WINDOW: Duration = Duration::from_secs(10);
const SPAM_MAX: usize = 12;

/// Ngưỡng log lệnh chậm trong handle_command (ms) — TÁCH theo loại trả
/// lời (user 07:46, "hết báo chậm oan"). Card cần 2 POST Zalo (upload
/// rồi send) nên ngưỡng 1s chung là sai: text 1000ms, card 2000ms.
/// Log latency của listen (ms sau khi gửi xong) gộp cả chờ hàng đợi +
/// chạy lệnh + gửi nên không tách được khâu nào chậm — timer này đo
/// riêng phần router. Timer chỉ biết loại card khi handler đánh dấu
/// qua `mark_card()` (đường stk render card); lệnh thường dùng ngưỡng text.
const SLOW_TEXT_MS: u128 = 1000;
const SLOW_CARD_MS: u128 = 2000;

/// Timeout chống treo cho toàn bộ dispatch lệnh: lệnh nào cũng phải
/// trả lời (kể cả câu báo quá giờ) thay vì treo mãi khi mạng đứng.
/// 25s là lưới an toàn chống treo, KHÔNG phải mục tiêu trễ — lệnh
/// nhanh vẫn phải < 1s nhờ các sửa khác; lệnh tải/convert nhạc hợp lệ
/// có thể mất nhiều giây nhưng đã chạy task riêng nên không chặn lệnh khác.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(25);
/// Timeout cho đường tin thường (nav/game): bằng trần ffmpeg của nhạc
/// (pick nhạc HLS hợp lệ có thể convert tới 90s); quá thì trả câu quá
/// giờ để worker nhóm được giải phóng.
const PLAIN_TIMEOUT: Duration = Duration::from_secs(90);

/// Breakdown thời gian 1 lần dispatch, router trả ra cho listen.rs
/// qua slot `Arc<std::sync::Mutex<Option<DispatchTiming>>>` (xem
/// `handle_command_timed`): listen cần route/handler/render để ghép
/// với queue/gửi thành 1 dòng `[timing]` + 1 mẫu pipeline sau khi
/// gửi xong. Điền bởi 2 guard drop theo đúng thứ tự ngược khai báo
/// trong `handle_command_inner`: `HandlerTimer` (khai sau) drop
/// trước, ghi `handler_ms`; `DispatchTimer` drop sau, đọc lại rồi
/// ghi bản đầy đủ (route/total/render). Đường return sớm trước khi
/// `HandlerTimer` được tạo (chốt bot/spam/cooldown) thì
/// `handler_ms`/`render_ms` = 0 — đúng bản chất "handler chưa chạy".
/// Đơn vị ms nguyên.
#[derive(Debug, Clone, Copy, Default)]
pub struct DispatchTiming {
    /// Cổng vào: config + store + chốt bot + spam + cooldown.
    pub route_ms: u64,
    /// Chỉ phần chạy handler (từ `match cmd`).
    pub handler_ms: u64,
    /// Tổng thời gian vẽ Canvas trong lệnh (đã gồm trong handler_ms).
    pub render_ms: u64,
    /// Tổng dispatch (từ lúc vào router tới lúc có Reply).
    pub total_ms: u64,
}

/// Đo thời gian dispatch theo khâu, chỉ in khi tổng > ngưỡng (text 1s,
/// card 2s — xem SLOW_TEXT_MS/SLOW_CARD_MS). Dùng Drop nên mọi đường
/// `return` sớm trong handle_command đều vẫn log được (ghi tên
/// lệnh + ms cổng vào + ms từng khâu đã đánh dấu).
/// Log chi tiết (2026-11-28): kèm tên người gửi + tên nhóm + giờ VN lúc
/// bắt đầu — resolve TRƯỚC ở `new()` (call site đang ở async context)
/// vì `drop()` là sync, không await cache được. Tên lấy từ cache-only
/// (`cached_user_name`/`cached_group_name`), miss → fallback uid/ID số.
struct DispatchTimer {
    cmd: String,
    thread_id: String,
    sender: String,
    group: String,
    /// Nội dung tin nhắn đã cắt (~200 ký tự, 1 dòng) — "" khi không có
    /// (vd bảng mục stk không gắn với 1 câu chat cụ thể).
    content: String,
    started: Instant,
    started_wall_ms: u64,
    gate_ms: Option<u128>,
    stages: Vec<(&'static str, u128)>,
    /// true khi handler trả thẻ Canvas (đánh dấu qua `mark_card()`) —
    /// ngưỡng log chậm là `SLOW_CARD_MS` (2s) thay vì `SLOW_TEXT_MS` (1s).
    card: bool,
    /// Slot trả breakdown về cho listen.rs (chỉ timer của
    /// `handle_command_inner` mới gắn — các timer khác để None).
    finish: Option<std::sync::Arc<std::sync::Mutex<Option<DispatchTiming>>>>,
}

impl DispatchTimer {
    fn new(cmd: &str, thread_id: &str, sender: String, group: String, content: String) -> Self {
        Self {
            cmd: cmd.to_string(),
            thread_id: thread_id.to_string(),
            sender,
            group,
            content,
            started: Instant::now(),
            started_wall_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            gate_ms: None,
            stages: Vec::new(),
            card: false,
            finish: None,
        }
    }

    /// Gắn slot trả breakdown về cho listen.rs (chỉ timer của
    /// `handle_command_inner` gọi — các timer khác không gắn nên
    /// drop không làm gì thêm). Slot là `std::sync::Mutex` (sync)
    /// vì `drop()` không await được.
    fn set_finish_slot(
        &mut self,
        slot: std::sync::Arc<std::sync::Mutex<Option<DispatchTiming>>>,
    ) {
        self.finish = Some(slot);
    }

    /// Đánh dấu handler trả thẻ Canvas — ngưỡng log chậm là `SLOW_CARD_MS`
    /// (2s). Gọi ngay sau `DispatchTimer::new` ở đường render card (stk).
    fn mark_card(&mut self) {
        self.card = true;
    }

    /// Đánh dấu hết phần cổng vào: effective_config + get_data nhóm +
    /// chốt bot + check_spam + kiểm tra lệnh tắt/admin-only.
    fn mark_gate(&mut self) {
        self.gate_ms = Some(self.started.elapsed().as_millis());
    }

    /// Đánh dấu 1 khâu nóng đã xong (vd "profile", "menu-render").
    fn stage(&mut self, name: &'static str) {
        self.stages.push((name, self.started.elapsed().as_millis()));
    }
}

impl Drop for DispatchTimer {
    fn drop(&mut self) {
        let total = self.started.elapsed().as_millis();
        // Trả breakdown về cho listen.rs (nếu có slot): `HandlerTimer`
        // drop trước (khai sau) nên `handler_ms` đã nằm trong slot.
        // `render_ms` đọc từ đồng hồ render task-local — drop chạy
        // trong đúng task lệnh nên scope vẫn còn hiệu lực.
        if let Some(slot) = &self.finish {
            if let Ok(mut guard) = slot.lock() {
                let handler_ms = guard.as_ref().map(|t| t.handler_ms).unwrap_or(0);
                *guard = Some(DispatchTiming {
                    route_ms: self.gate_ms.map(|v| v as u64).unwrap_or(0),
                    handler_ms,
                    render_ms: commands::metrics::render_clock_ms(),
                    total_ms: total as u64,
                });
            }
        }
        let slow_ms = if self.card { SLOW_CARD_MS } else { SLOW_TEXT_MS };
        if total > slow_ms {
            // Giữ nguyên token cũ (`/cmd`, `nhóm <id>`, `tổng Nms`,
            // `gate=`, `stages=`) để grep cũ không vỡ; tên nhóm (nếu
            // resolve được) nằm trong ngoặc sau ID, tên người gửi + giờ
            // VN lúc bắt đầu + nội dung tin nhắn sau dấu `|` (nội dung
            // rỗng thì bỏ đoạn đó). Ghi thêm vào file log ngày.
            let time_hms = commands::syscmds::vietnam_time_hms_from_unix(
                self.started_wall_ms / 1000,
            );
            let gate = self
                .gate_ms
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            let group_part = if self.group == self.thread_id {
                self.thread_id.clone()
            } else {
                format!("{} ({})", self.thread_id, self.group)
            };
            let content_part = if self.content.is_empty() {
                String::new()
            } else {
                format!(" | \"{}\"", self.content)
            };
            let line = format!(
                "[slow] /{} nhóm {} | {} {}{} | tổng {}ms gate={}ms stages={:?}",
                self.cmd, group_part, self.sender, time_hms, content_part, total, gate,
                self.stages,
            );
            println!("{line}");
            commands::daily_log::append_daily_log(&line);
        }
    }
}

/// Đo thời gian chỉ phần chạy lệnh (handler) rồi ghi vào `Metrics` khi
/// drop — khớp JS `trackCommandExecutionLatency` (dispatcher đo quanh
/// `run()` của lệnh). Đặt ngay trước `match cmd` trong
/// `handle_command_inner` (đã qua chốt bật/tắt, cooldown, đọc store)
/// nên không gồm các khâu đó; drop chạy trên mọi đường return của
/// match (kể cả lệnh lỗi/timeout — future bị drop khi quá 25s cũng
/// ghi 1 mẫu). KHÔNG thêm field `Metrics` vào `Router` — ghi vào
/// instance dùng chung `shared_metrics()` (xem TÍCH HỢP trong
/// `commands::metrics`).
struct HandlerTimer<'a> {
    name: &'a str,
    started: Instant,
    /// Slot trả `handler_ms` về cho listen.rs qua `DispatchTimer`
    /// (xem `DispatchTiming`): chỉ timer của `handle_command_inner`
    /// mới gắn; không gắn thì drop chỉ ghi aggregate như cũ.
    finish: Option<std::sync::Arc<std::sync::Mutex<Option<DispatchTiming>>>>,
}

impl<'a> HandlerTimer<'a> {
    fn new(name: &'a str) -> Self {
        Self {
            name,
            started: Instant::now(),
            finish: None,
        }
    }

    /// Gắn slot trả `handler_ms` (xem `DispatchTimer::set_finish_slot`).
    fn set_finish_slot(
        &mut self,
        slot: std::sync::Arc<std::sync::Mutex<Option<DispatchTiming>>>,
    ) {
        self.finish = Some(slot);
    }
}

impl Drop for HandlerTimer<'_> {
    fn drop(&mut self) {
        let ms = self.started.elapsed().as_secs_f64() * 1000.0;
        commands::metrics::shared_metrics().record_handler_latency(self.name, ms);
        if let Some(slot) = &self.finish {
            if let Ok(mut guard) = slot.lock() {
                let mut timing = guard.take().unwrap_or_default();
                timing.handler_ms = ms as u64;
                *guard = Some(timing);
            }
        }
    }
}

/// Số bài nhạc mỗi trang (JS `core/music/command.js`: `perPage = 7`).
const MUSIC_PAGE_SIZE: usize = 7;

/// Câu từ chối khi không đủ quyền admin bot — y hệt JS
/// (core/runtime/middleware/permissions.js: ROLE_DENIED_MESSAGE).
const ROLE_DENIED: &str = "🚫 Bạn không có quyền sử dụng lệnh này.";

/// Đường dẫn tới worker Rust cạnh binary bot (hiện chỉ `message-cache`).
/// Không dùng để dispatch lệnh; các lệnh được xử lý in-process.
fn binary_path(name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join(name);
            if cand.exists() {
                return cand;
            }
        }
    }
    PathBuf::from(name)
}

/// Bảng alias của JS (plugins/commands/*/config.aliases), đối chiếu trực tiếp
/// từ file JS. Trả về tên lệnh gốc; lệnh không có alias thì trả lại chính nó.
/// Áp dụng ngay sau khi tách lệnh, trước mọi kiểm tra (disabled/admin/spam),
/// để /tik chạy y như /tiktok kể cả khi nhóm tắt "tiktok" (alias "tt" đã
/// nhường cho game Tu Tiên /tt từ GĐ1).
fn resolve_alias(cmd: &str) -> &str {
    match cmd {
        "getcode" | "upcode" => "adc",
        "addtheme" => "add",
        "autodl" => "autodown",
        "kick" | "tucam" => "autokick",
        "cardinfo" | "userinfo" | "info" => "card",
        "command" => "cmd",
        "event" | "sk" => "events",
        "avt" | "avatar" => "getavt",
        "link" | "gl" => "getlink",
        "vd" | "getvideo" => "getvd",
        "gvo" | "voice" => "getvoice",
        "gai" => "girl",
        "getdis" => "get",
        "kiss" | "hôn" => "hon",
        "uid" => "id",
        "fbinfo" | "fb" => "infofb",
        "pinterest" => "pin",
        "queue" | "jobstatus" => "jobs",
        "loibaihat" | "lrc" => "lyric",
        "tts" | "doc" => "noi",
        "nt" => "noitu",
        "reset" | "reboot" => "reloadconfig",
        "rs" => "restart",
        "saml" | "samloc" => "sam",
        "sp" | "chui" | "tag" => "spam",
        "sst" | "sticker" => "spamsticker",
        "thongke" | "metrics" => "stats",
        "tinhtrang" | "system" => "status",
        "menutheme" | "doimau" | "wallpaper" => "theme",
        "tik" => "tiktok",
        "tienlen" | "tienlenmiennam" => "tlmn",
        "topmsg" => "topchat",
        "up" | "capnhat" => "update",
        "vdgai" => "vdgirl",
        "wel" => "welcome",
        _ => cmd,
    }
}

fn format_duration_sec(secs: i64) -> String {
    if secs <= 0 {
        return "0:00".to_string();
    }
    let m = secs / 60;
    let s = secs % 60;
    format!("{m}:{s:02}")
}

fn format_plays_short(plays: i64) -> String {
    if plays >= 1_000_000 {
        format!("{:.1}M", plays as f64 / 1_000_000.0)
    } else if plays >= 1_000 {
        format!("{:.1}K", plays as f64 / 1_000.0)
    } else {
        plays.to_string()
    }
}

/// Cooldown từng lệnh (giây) theo JS `command.config.cooldowns` —
/// tra từ `plugins/commands/*.js` (bản JS cuối, commit c3e94d38^):
/// status 8, stats/topchat/lyric/noi/spam/spamsticker/scl 5, card 5,
/// ask 5 (lệnh mới — gọi API AI, không cho spam), checkapi 5 (gọi API ngoài),
/// jobs/delmsg/events/autodown 3, adc/adduser/admin/anti/autokick/
/// autosend/cmd/girl/hon/id/reloadconfig/restart/theme/vdgirl/welcome/style
/// 2, bot + 22 toggle anti 1, getvd/getvoice/infofb/tiktok 10,
/// update 30, menu/caro/noitu/sam/tlmn/stk 0.
fn command_cooldown_secs(cmd: &str) -> u64 {
    // Lưu ý: `resolve_alias` đã chuẩn hóa alias về tên gốc trước khi
    // tới đây (vd "tik" → "tiktok", "wel" → "welcome") nên bảng chỉ cần
    // tên gốc + 2 bí danh "music"/"nhac" mà resolve_alias không map
    // (arm "scl" | "music" | "nhac" trong dispatch).
    match cmd {
        "status" => 8,
        "stats" | "topchat" | "lyric" | "noi" | "spam" | "spamsticker" | "scl"
        | "music" | "nhac" | "card" | "ask" | "checkapi" => 5,
        "jobs" | "delmsg" | "events" | "autodown" | "getavt" | "getlink" => 3,
        "adc" | "adduser" | "admin" | "anti" | "autokick" | "autosend" | "cmd"
        | "girl" | "hon" | "id" | "reloadconfig" | "restart" | "theme" | "vdgirl"
        | "welcome" | "style" | "gif" | "pin" | "meme" | "afk" | "mybank" | "add" | "get"
        | "setprefix" => 2,
        "bot" => 1,
        "getvd" | "getvoice" | "infofb" | "tiktok" => 10,
        "update" => 30,
        _ => {
            // 22 toggle anti cooldown 1s; còn lại (menu, caro, noitu,
            // ghepchu, sam, tlmn, stk, upt, lệnh lạ) cooldown 0.
            if anti::feature(cmd).is_some() {
                1
            } else {
                0
            }
        }
    }
}

/// Role của lệnh đã resolve (0/1/2) theo `COMMAND_REGISTRY` (port
/// `config.role` của JS, tra cả alias: `cmd` là alias của `command`
/// role 2). Lệnh không có trong registry (thư mục/lệnh lạ) → 0.
fn command_role(cmd: &str) -> u8 {
    commands::admin::COMMAND_REGISTRY
        .iter()
        .find(|c| c.name == cmd || c.aliases.contains(&cmd))
        .map(|c| c.role)
        .unwrap_or(0)
}

/// Danh sách nhóm quản trị đã đăng ký qua Panel — file
/// `data/bot_admin_groups.json` (mảng thread id, như JS
/// `core/runtime/adminGroups.js`). File thiếu/hỏng/không phải mảng →
/// rỗng (kiểm tra admin-group fail-closed).
fn read_admin_groups() -> Vec<String> {
    let raw = std::fs::read_to_string("data/bot_admin_groups.json")
        .unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// Điều hướng nhạc không bị cooldown chặn (JS `handleCommandNav`):
/// `/scl <số|next|prev|out>` — số chọn bài hoặc từ điều hướng.
fn is_music_nav(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    let first = first.to_lowercase();
    first.chars().all(|c| c.is_ascii_digit())
        || matches!(
            first.as_str(),
            "next" | "prev" | "previous" | "back" | "out" | "exit" | "close"
        )
}

/// Tải avatar từ URL về file local qua cache (xem
/// `canvas::avatar_cache::avatar_path_for_url`): trả đường dẫn file
/// hoặc "" khi không tải được (renderer fallback monogram). Chạy
/// blocking (curl sync, tối đa 8s) để khỏi giữ executor.
async fn resolve_avatar_path(url: &str) -> String {
    if url.trim().is_empty() {
        return String::new();
    }
    let url = url.to_string();
    tokio::task::spawn_blocking(move || canvas::avatar_cache::avatar_path_for_url(&url))
        .await
        .ok()
        .flatten()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Thư mục lưu khung Discord local (quyết định user 2026-11-27 ~07:52:
/// "Lưu khung local, tải 1 lần rồi dùng lại"). Đúng DECOR_DIR trong
/// code Python gốc (`../data/discord_decor`); override bằng env
/// `STK_DECOR_DIR` nếu đặt (tên cũ `JT_STK_DECOR_DIR` vẫn được chấp nhận). `data/*` đã chặn trong .gitignore nên
/// 168 khung không bao giờ lọt vào commit.
fn decor_cache_dir() -> std::path::PathBuf {
    std::env::var("STK_DECOR_DIR").or_else(|_| std::env::var("JT_STK_DECOR_DIR"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("data/discord_decor"))
}

/// Khung Discord phải là PNG (APNG) hợp lệ: magic PNG + đủ lớn.
/// File tải dở/hỏng không qua được kiểm tra này.
fn is_valid_decor_bytes(bytes: &[u8]) -> bool {
    bytes.len() > 100 && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Đọc khung từ ổ cứng (local cache). Trả None khi chưa có hoặc hỏng
/// → caller tải lại từ GitHub. "Hỏng" ở đây gồm cả file PNG decode
/// được nhưng TRẮNG/TRONG SUỐT (không có pixel trang trí nào — tải
/// dở, ghi nhầm tên, cache cũ thời JS): chỉ kiểm tra magic PNG +
/// kích thước thì file đó vẫn qua, ghép ra sticker không có hiệu ứng
/// (user báo 2026-11-28). Kiểm tra nội dung qua
/// `media::sticker_composite::decor_frame_is_usable` (decode frame
/// đầu, đếm pixel nhìn thấy được).
fn read_local_decor_frame(dir: &std::path::Path, file: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(dir.join(file)).ok()?;
    (is_valid_decor_bytes(&bytes)
        && media::sticker_composite::decor_frame_is_usable(&bytes))
    .then_some(bytes)
}

/// Lưu khung xuống ổ cứng (ghi file tạm rồi rename để không ai đọc
/// phải file tải dở). Lỗi ghi chỉ bỏ qua, không chặn gửi sticker.
/// Tên file tạm riêng cho từng writer STK. PID tránh trùng giữa process,
/// sequence nguyên tử tránh trùng giữa task cùng key / cùng mili-giây.
static STK_CACHE_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn unique_stk_cache_temp_path(dir: &std::path::Path, key: &str) -> PathBuf {
    let sequence = STK_CACHE_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{key}-{}-{sequence}.tmp", std::process::id()))
}

/// Lưu khung xuống ổ cứng bằng file tạm riêng rồi rename atomically.
/// Writer thua race chỉ xóa file tạm của chính nó.
fn save_local_decor_frame(dir: &std::path::Path, file: &str, bytes: &[u8]) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = unique_stk_cache_temp_path(dir, file);
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(file));
    }
    let _ = std::fs::remove_file(&tmp);
}

/// Lỗi 1 lần tải khung: `Retryable` (mạng chập chờn/timeout/CDN 5xx
/// — thử lại 1 lần có thể khỏi), `Fatal` (HTTP 4xx, dữ liệu tải về
/// hỏng/trắng — thử lại cũng vậy, đừng phí thêm 1 request).
enum DecorFetchError {
    Retryable(String),
    Fatal(String),
}

impl DecorFetchError {
    fn message(self) -> String {
        match self {
            DecorFetchError::Retryable(m) | DecorFetchError::Fatal(m) => m,
        }
    }
}

/// 1 lần tải khung từ `url` (không đọc cache, không retry): tải →
/// kiểm tra PNG hợp lệ + có pixel trang trí → lưu local. Lỗi trả về
/// kèm mức retry được để caller quyết định thử lại hay không.
async fn fetch_decor_frame_bytes_once(
    http: &reqwest::Client,
    dir: &std::path::Path,
    file: &str,
    url: &str,
    decoration_id: u32,
) -> Result<Vec<u8>, DecorFetchError> {
    use DecorFetchError::{Fatal, Retryable};
    let downloaded = match http
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match resp.bytes().await {
            Ok(b) => b.to_vec(),
            Err(e) => {
                return Err(Retryable(format!("Đọc khung #{decoration_id} lỗi: {e}")));
            }
        },
        Ok(resp) => {
            let status = resp.status();
            let msg = format!("Tải khung #{decoration_id} lỗi HTTP {status}.");
            // 5xx CDN chập chờn thì thử lại; 4xx (vd 404 khung đã gỡ)
            // thì thử lại cũng vậy.
            return Err(if status.is_server_error() {
                Retryable(msg)
            } else {
                Fatal(msg)
            });
        }
        Err(e) => {
            return Err(Retryable(format!(
                "Tải khung #{decoration_id} lỗi: {e}"
            )));
        }
    };
    if !is_valid_decor_bytes(&downloaded)
        || !media::sticker_composite::decor_frame_is_usable(&downloaded)
    {
        return Err(Fatal(format!(
            "Tải khung #{decoration_id} lỗi: dữ liệu tải về không phải file PNG hợp lệ hoặc khung trống (không có pixel trang trí nào)."
        )));
    }
    save_local_decor_frame(dir, file, &downloaded);
    Ok(downloaded)
}

/// Lấy bytes khung Discord: có file local thì đọc từ ổ cứng luôn;
/// chưa có/hỏng thì tải 1 lần từ `url` rồi lưu local (ghi đè file hỏng).
/// Nội dung khung ghim theo commit cố định (STK_RAW_BASE_URL) nên
/// cache không bao giờ cũ. Tải lỗi → báo lỗi rõ; tải về mà vẫn hỏng
/// (không phải PNG) → báo lỗi, không đưa bytes hỏng đi ghép.
///
/// Lỗi thoáng qua (mạng chập chờn, CDN 5xx/timeout — log live
/// 2026-12-03: /stk premium 10s, /stk dis 202 cold 3.7s) trước đây
/// rớt luôn sau 1 lần: cache không được lấp đầy nên lần chạy sau
/// vẫn tải lại từ đầu, còn caller kiểu JoinSet (xem
/// `send_stk_category_detail`) thì nuốt luôn lỗi không 1 dòng log.
/// Nay thử lại 1 lần sau 300ms (giữa 2 lần thử kiểm tra lại cache
/// local — task khác có thể đã lấp đầy), và MỌI lần lỗi đều log rõ
/// id + URL + lỗi (`[stk-fetch]`) để log live chẩn đoán được.
async fn fetch_decor_frame_bytes(
    http: &reqwest::Client,
    dir: &std::path::Path,
    file: &str,
    url: &str,
    decoration_id: u32,
) -> Result<Vec<u8>, String> {
    if let Some(bytes) = read_local_decor_frame(dir, file) {
        return Ok(bytes);
    }
    if dir.join(file).exists() {
        eprintln!("[stk] khung local hỏng, tải lại: {}", dir.join(file).display());
    }
    let mut last_err = String::new();
    for attempt in 1..=2u32 {
        match fetch_decor_frame_bytes_once(http, dir, file, url, decoration_id).await {
            Ok(bytes) => return Ok(bytes),
            Err(DecorFetchError::Fatal(msg)) => {
                eprintln!("[stk-fetch] khung #{decoration_id} lỗi ({url}): {msg}");
                return Err(msg);
            }
            Err(DecorFetchError::Retryable(e)) => {
                last_err = e;
                if attempt == 1 {
                    eprintln!(
                        "[stk-fetch] khung #{decoration_id} lần 1 lỗi ({url}): {last_err} — thử lại sau 300ms"
                    );
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    if let Some(bytes) = read_local_decor_frame(dir, file) {
                        return Ok(bytes);
                    }
                }
            }
        }
    }
    eprintln!("[stk-fetch] khung #{decoration_id} lỗi sau 2 lần ({url}): {last_err}");
    Err(last_err)
}

/// Preview PNG hợp lệ: magic PNG + đủ lớn (cùng chuẩn với cache
/// read ở `send_stk_category_detail`).
fn stk_preview_png_is_valid(bytes: &[u8]) -> bool {
    bytes.len() > 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Đảm bảo có preview PNG cho 1 khung: đã có preview hợp lệ thì bỏ
/// qua (Ok(false), không chạm mạng); chưa có thì tải khung (lấp cache
/// raw `data/discord_decor` — có retry trong
/// `fetch_decor_frame_bytes`), decode frame đầu rồi ghi preview
/// atomically. Trả Ok(true) khi vừa tạo mới, Err kèm id khung khi lỗi.
async fn stk_ensure_preview_png(
    http: &reqwest::Client,
    decor_dir: &std::path::Path,
    preview_dir: &std::path::Path,
    frame_id: u32,
    file: &str,
    url: &str,
) -> Result<bool, String> {
    let preview_path = preview_dir.join(format!("{frame_id}.png"));
    if std::fs::read(&preview_path)
        .map(|b| stk_preview_png_is_valid(&b))
        .unwrap_or(false)
    {
        return Ok(false);
    }
    let bytes = fetch_decor_frame_bytes(http, decor_dir, file, url, frame_id).await?;
    let png = media::sticker_composite::first_frame_png(&bytes)
        .map_err(|e| format!("decode preview khung #{frame_id} lỗi: {e}"))?;
    let _ = std::fs::create_dir_all(preview_dir);
    let tmp = unique_stk_cache_temp_path(preview_dir, &format!("{frame_id}"));
    if std::fs::write(&tmp, &png).is_ok() {
        let installed = std::fs::rename(&tmp, &preview_path).is_ok()
            || std::fs::read(&preview_path)
                .map(|b| stk_preview_png_is_valid(&b))
                .unwrap_or(false);
        let _ = std::fs::remove_file(&tmp);
        if installed {
            return Ok(true);
        }
    }
    Err(format!("ghi preview khung #{frame_id} lỗi"))
}

/// Làm ấm cache preview khung Premium (mục 11, id 201–220) trong
/// `decor_dir` cho trước (test chích dir tạm; chạy thật dùng
/// `decor_cache_dir()`): tối đa 4 fetch song song, lỗi từng khung
/// chỉ log, không chặn nhau. Dùng chung `stk_ensure_preview_png`
/// với warmup boot nên khung đã có preview thì bỏ qua — warmup rẻ
/// khi cache đầy.
async fn stk_preview_warmup_in_dir(http: &reqwest::Client, decor_dir: &std::path::Path) {
    let frames = commands::autocmds::stk_frames_in_category(11);
    if frames.is_empty() {
        return;
    }
    let preview_dir = decor_dir.join(".previews");
    let _ = std::fs::create_dir_all(&preview_dir);
    let mut cached = 0usize;
    let mut fetched = 0usize;
    let mut failed = 0usize;
    for chunk in frames.chunks(4) {
        let mut set = tokio::task::JoinSet::new();
        for d in chunk {
            let http = http.clone();
            let dir = decor_dir.to_path_buf();
            let pdir = preview_dir.clone();
            let file = d.file.to_string();
            let url = commands::autocmds::stk_frame_url(d.id).unwrap_or_default();
            let id = d.id;
            set.spawn(async move {
                (id, stk_ensure_preview_png(&http, &dir, &pdir, id, &file, &url).await)
            });
        }
        while let Some(result) = set.join_next().await {
            match result {
                Ok((_, Ok(true))) => fetched += 1,
                Ok((_, Ok(false))) => cached += 1,
                Ok((id, Err(e))) => {
                    failed += 1;
                    eprintln!("[stk-warmup] khung #{id} lỗi: {e}");
                }
                Err(e) => {
                    failed += 1;
                    eprintln!("[stk-warmup] preview task lỗi join: {e}");
                }
            }
        }
    }
    eprintln!("[stk-warmup] premium xong: {cached} có sẵn, {fetched} tải mới, {failed} lỗi");
}

/// Làm ấm cache preview khung Premium ở nền (gọi 1 lần sau login
/// ở main, cạnh `spawn_music_warmup`): lần `/stk premium` đầu tiên
/// sau restart không phải tải 20 preview (~10s trên log live
/// 2026-12-03 15:38). Best-effort, không chặn boot hay lệnh đầu
/// tiên — xem `stk_preview_warmup_in_dir`.
async fn stk_preview_warmup(http: &reqwest::Client) {
    stk_preview_warmup_in_dir(http, &decor_cache_dir()).await;
}

impl Router {
    pub fn new(config: Config, store: Arc<Store>) -> Self {
        let thread_store = ThreadStore {
            store: Store {
                backend: match &store.backend {
                    store::StoreBackend::Json(p) => store::StoreBackend::Json(p.clone()),
                    store::StoreBackend::Supabase(c) => {
                        store::StoreBackend::Supabase(c.clone())
                    }
                },
            },
        };
        // ThreadStore cần Store riêng; dùng chung backend qua clone ở trên.
        // Lưu ý: Store không Clone, nên thread_store giữ một Store mới
        // cùng backend — mirror Supabase là Arc nên vẫn chung dữ liệu.
        // State autodown sống xuyên suốt đời bot, config lấy từ
        // `[autodown]` trong config.toml lúc khởi động (không phải
        // default) — listen.rs dùng chung qua `autodown_state()`.
        let autodown_state = Arc::new(Mutex::new(
            commands::autodown_event::AutodownEventState::new(
                commands::autocmds::AutodownConfig {
                    enabled: config.autodown.enabled,
                    rate_limit_max: config.autodown.rate_limit_max,
                    rate_limit_window_ms: config.autodown.rate_limit_window_ms,
                    circuit_fail_threshold: config.autodown.circuit_fail_threshold,
                    circuit_cooldown_ms: config.autodown.circuit_cooldown_ms,
                    url_dedup_ttl_ms: config.autodown.url_dedup_ttl_ms,
                    cache_ttl_ms: config.autodown.cache_ttl_ms,
                    max_concurrent_downloads: config.autodown.max_concurrent_downloads,
                    max_video_mb: config.autodown.max_video_mb,
                    yt_dlp_path: config.autodown.yt_dlp_path.clone(),
                },
            ),
        ));
        // /scl: id SoundCloud đã cấu hình ([music] soundcloud_client_id
        // trong config.toml, hoặc SOUNDCLOUD_CLIENT_ID trong .env / env
        // — config load đã resolve xong) đăng ký cho crate music TRƯỚC
        // khi warmup/discovery chạy: id này thắng discovery, khỏi quét
        // trang chủ. Trước đây không ai chuyền cfg này cho music nên cả
        // config.toml lẫn .env đều chết, chỉ còn discovery (rác 401).
        if !config.music.soundcloud_client_id.trim().is_empty() {
            music::soundcloud::set_configured_client_id(
                config.music.soundcloud_client_id.trim(),
            );
        }
        Self {
            config,
            thread_store,
            anti_observer: Mutex::new(anti_observe::GroupObserver::new()),
            music: Arc::new(Mutex::new(MusicEngine::new(vec![]))),
            pending_music: Mutex::new(HashMap::new()),
            sending_music: Arc::new(Mutex::new(HashSet::new())),
            scl_prefetch: Arc::new(Mutex::new(HashMap::new())),
            spam: Mutex::new(HashMap::new()),
            started_at: Instant::now(),
            bot: Mutex::new(None),
            // Client dùng chung: 1 pool/TLS tái dùng + timeout tổng để
            // không có request nào treo vô hạn khi mạng đứng (trước đây
            // `Client::new()` không timeout, không giới hạn pool).
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .connect_timeout(Duration::from_secs(10))
                .pool_max_idle_per_host(8)
                .tcp_keepalive(Duration::from_secs(60))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            config_path: Mutex::new("config.toml".to_string()),
            update_requested: Mutex::new(false),
            config_override: RwLock::new(None),
            spam_jobs: Arc::new(Mutex::new(HashMap::new())),
            sticker_jobs: Arc::new(Mutex::new(HashMap::new())),
            sticker_pool: Mutex::new(None),
            autosend_gifs: Mutex::new(None),
            autosend_tick_lock: Mutex::new(()),
            tutien_tick_lock: Mutex::new(()),
            user_cache: Mutex::new(HashMap::new()),
            avatar_bytes_cache: Mutex::new(HashMap::new()),
            group_info_cache: Mutex::new(HashMap::new()),
            bot_status_cache: Mutex::new(None),
            topchat_pending: Arc::new(std::sync::Mutex::new(
                commands::metrics::TopchatPending::new(),
            )),
            autodown_state,
            cooldowns: Mutex::new(HashMap::new()),
            message_cache_client: Mutex::new(None),
            recall_logs: Mutex::new(HashMap::new()),
        }
    }

    /// Handle đếm topchat dùng chung với listen.rs: `serve()` lấy handle
    /// này để đếm tin nhắn + flush gộp 2.5s; arm `"topchat"` flush + đọc
    /// chẩn đoán qua cùng handle. Một instance duy nhất cho cả tiến
    /// trình (không tạo `TopchatPending` riêng ở listen hay router).
    pub fn topchat_pending(
        &self,
    ) -> Arc<std::sync::Mutex<commands::metrics::TopchatPending>> {
        self.topchat_pending.clone()
    }

    /// Handle state autodown dùng chung với listen.rs: `serve()` lấy
    /// handle này cho pipeline tải link trong tin thường; arm
    /// `"/autodown" status` đọc config + stats live qua cùng handle.
    /// Một instance duy nhất cho cả tiến trình (không tạo
    /// `AutodownEventState` riêng ở listen hay router).
    pub fn autodown_state(
        &self,
    ) -> Arc<Mutex<commands::autodown_event::AutodownEventState>> {
        self.autodown_state.clone()
    }

    /// Gắn ZaloBot đã login để các lệnh cần API Zalo (adduser, anti,
    /// /bot status) hoạt động. Main gọi sau khi login xong; trước đó
    /// các lệnh đó trả text lỗi rõ ràng thay vì panic.
    pub async fn set_bot(&self, bot: Arc<ZaloBot>) {
        // Timer game nền gửi thông báo hết giờ NGAY qua bot này
        // (xem `commands::fun::register_game_bot`).
        commands::fun::register_game_bot(bot.clone());
        *self.bot.lock().await = Some(bot);
    }

    /// Nối client cache tin nhắn thường trực của listen.rs vào Router
    /// (mục 4): /delmsg tra tin qua worker đã chạy sẵn thay vì spawn
    /// process mới mỗi lần. Gọi 1 lần ở `listen::serve` sau khi tạo
    /// client; Router không tự spawn worker riêng — worker riêng sẽ
    /// không nhận upsert của listen nên dữ liệu trong RAM cũ dần.
    pub async fn set_message_cache_client(
        &self,
        client: Arc<std::sync::Mutex<cache::MessageCacheClient>>,
    ) {
        *self.message_cache_client.lock().await = Some(client);
    }

    /// Nạp lịch sử thu hồi của 1 nhóm từ JsonStore (fail-open: thiếu key
    /// hoặc JSON hỏng → log rỗng, không panic — mất lịch sử còn hơn crash
    /// lệnh `/antirecall xem`).
    async fn load_recall_log(&self, thread_id: &str) -> anti::RecallLog {
        match self
            .thread_store
            .store
            .get(&anti::recall_log_key(thread_id))
            .await
        {
            Ok(Some(raw)) => anti::RecallLog::from_json_str(&raw),
            _ => anti::RecallLog::default(),
        }
    }

    /// Ghi 1 tin đã thu hồi vào lịch sử nhóm (gọi từ listen khi
    /// `undo_flow` trả action `RecordRecall`): cập nhật map RAM rồi ghi
    /// bền vào JsonStore. Lỗi ghi chỉ log — lịch sử RAM vẫn đúng, lần
    /// ghi sau sẽ ghi đè lại toàn bộ log của nhóm.
    pub async fn record_recall(&self, thread_id: &str, msg: anti::RecalledMessage) {
        let now_ms = _now_ms() as u64;
        let json = {
            let mut guard = self.recall_logs.lock().await;
            if !guard.contains_key(thread_id) {
                let loaded = self.load_recall_log(thread_id).await;
                guard.insert(thread_id.to_string(), loaded);
            }
            let log = guard.get_mut(thread_id).expect("vua chen log nhom");
            log.record(msg, now_ms);
            log.to_json_string()
        };
        if let Err(e) = self
            .thread_store
            .store
            .set(&anti::recall_log_key(thread_id), &json)
            .await
        {
            println!("[anti-recall] luu lich su thu hoi nhom {thread_id} loi: {e}");
        }
    }

    /// Tin thu hồi thứ `n` gần nhất của nhóm (`n = 1` → mới nhất).
    /// Nạp lười từ store khi nhóm chưa có trong map RAM, cắt tin quá hạn
    /// (7 ngày) trước khi đọc.
    pub async fn recall_nth(
        &self,
        thread_id: &str,
        n: usize,
    ) -> Option<anti::RecalledMessage> {
        let now_ms = _now_ms() as u64;
        let mut guard = self.recall_logs.lock().await;
        if !guard.contains_key(thread_id) {
            let loaded = self.load_recall_log(thread_id).await;
            guard.insert(thread_id.to_string(), loaded);
        }
        let log = guard.get_mut(thread_id).expect("vua chen log nhom");
        log.prune_expired(now_ms);
        log.nth_recent(n).cloned()
    }

    /// Số tin đã thu hồi còn trong lịch sử nhóm (sau khi cắt quá hạn).
    pub async fn recall_count(&self, thread_id: &str) -> usize {
        let now_ms = _now_ms() as u64;
        let mut guard = self.recall_logs.lock().await;
        if !guard.contains_key(thread_id) {
            let loaded = self.load_recall_log(thread_id).await;
            guard.insert(thread_id.to_string(), loaded);
        }
        let log = guard.get_mut(thread_id).expect("vua chen log nhom");
        log.prune_expired(now_ms);
        log.len()
    }

    /// Tra 1 tin gốc theo `cliMsgId` qua worker message-cache thường trực
    /// (op `get` mới — trả NGUYÊN VẸN raw event đã upsert, khác `query`
    /// chỉ trả metadata). Dùng khi `RecentMap` miss: RecentMap chỉ giữ
    /// 5000 tin gần nhất toàn bot, worker giữ 50k tin + snapshot đĩa
    /// nên tin cũ vẫn khôi phục được. Chưa nối client thì fallback spawn
    /// process 1 lần như `/delmsg`. Mọi lỗi → `None` (fail-open: coi như
    /// không tìm thấy cache, như trước đây).
    pub async fn lookup_cached_message_by_cli(
        &self,
        thread_id: &str,
        cli_msg_id: &str,
    ) -> Option<serde_json::Value> {
        let key = format!("{thread_id}:{cli_msg_id}");
        let shared = self.message_cache_client.lock().await.clone();
        if let Some(client) = shared {
            let k = key.clone();
            let found = tokio::task::spawn_blocking(move || {
                let mut guard = client.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.get(&k)
            })
            .await
            .ok()?
            .ok()?;
            return found;
        }
        get_message_cache_entry(&key).await.ok().flatten()
    }

    /// Đổi đường dẫn config.toml cho /reloadconfig (mặc định "config.toml";
    /// main nên gọi với giá trị CONFIG nếu có).
    pub async fn set_config_path(&self, path: String) {
        *self.config_path.lock().await = path;
    }

    /// Đồng bộ lại observer anti trong RAM cho 1 nhóm sau khi panel
    /// (hoặc ai đó) ghi thẳng store.set_data mà không qua
    /// Router::save_observation_settings — panel gọi method này sau khi
    /// toggle để GroupObserver.groups cập nhật ngay, không đợi restart.
    /// Đọc lại state hiện tại từ store rồi ghi lại y nguyên qua
    /// save_observation_settings (vừa cập nhật observer vừa giữ
    /// nguyên mọi key thô nhờ set_data merge).
    pub async fn refresh_observation(
        &self,
        thread_id: &str,
    ) -> Result<(), store::StoreError> {
        let data = self.thread_store.get_data(thread_id).await?;
        self.save_observation_settings(thread_id, &data).await
    }

    /// Config đang có hiệu lực: bản /reloadconfig (nếu có) ưu tiên hơn
    /// config lúc khởi động. Lưu ý listen.rs vẫn đọc `router.config`
    /// trực tiếp (config lúc khởi động) cho prefix/allow ở vòng ngoài —
    /// đổi listen.rs để đọc effective config là việc của phase sau.
    async fn effective_config(&self) -> Config {
        if let Some(c) = self.config_override.read().await.clone() {
            return c;
        }
        self.config.clone()
    }

    fn is_admin(cfg: &Config, uid: &str) -> bool {
        // uid rỗng không bao giờ là admin: config.toml ship sẵn "" trong
        // admin_bot và tin thiếu uidFrom fallback "" — so sánh bằng
        // thuần sẽ cho "" lọt qua is_admin.
        !uid.is_empty() && cfg.admin_bot.iter().any(|x| x == uid)
    }

    fn is_support(cfg: &Config, uid: &str) -> bool {
        !uid.is_empty()
            && (Self::is_admin(cfg, uid)
                || cfg.support_bot.iter().any(|x| x == uid))
    }

    async fn check_spam(&self, uid: &str, thread_id: &str) -> bool {
        let now = Instant::now();
        let mut map = self.spam.lock().await;
        // Key theo (uid, nhóm): spam ở nhóm A không chặn lệnh ở nhóm B.
        let hist = map
            .entry((uid.to_string(), thread_id.to_string()))
            .or_default();
        hist.retain(|t| now.duration_since(*t) <= SPAM_WINDOW);
        hist.push(now);
        hist.len() <= SPAM_MAX
    }

    /// Cooldown từng lệnh theo JS (`command.config.cooldowns`, giây) —
    /// tra đúng số trong `plugins/commands/*.js` (bản JS cuối trước khi
    /// xóa, commit c3e94d38^). Lệnh không có trong bảng (lệnh lạ / lệnh
    /// chỉ có ở Rust như `upt`) thì cooldown 0.
    /// Trả số giây còn phải chờ (> 0) hoặc None (được chạy + đã ghi
    /// nhận lần chạy này). Key theo (lệnh, uid) như JS `consumeCooldown`
    /// (không theo nhóm). Điều hướng nhạc (số/next/prev/out) không bị
    /// cooldown chặn như JS `handleCommandNav` — caller tự bỏ qua khi
    /// là nav (xem `is_music_nav`).
    async fn consume_cooldown(&self, cmd: &str, uid: &str) -> Option<f64> {
        let secs = command_cooldown_secs(cmd);
        if secs == 0 {
            return None;
        }
        let now = Instant::now();
        let mut map = self.cooldowns.lock().await;
        // Dọn entry hết hạn để map không phình (chỉ giữ trong cửa sổ
        // cooldown dài nhất 30s).
        map.retain(|_, t| now.duration_since(*t) <= Duration::from_secs(30));
        let key = (cmd.to_string(), uid.to_string());
        if let Some(last) = map.get(&key) {
            let elapsed = now.duration_since(*last).as_secs_f64();
            if elapsed < secs as f64 {
                return Some(secs as f64 - elapsed);
            }
        }
        map.insert(key, now);
        None
    }

    /// Lệnh nhạy cảm (role 2) chỉ chạy trong nhóm quản trị đã đăng ký
    /// qua Panel (JS: `config.admin.require_admin_group_for_sensitive`
    /// — field phẳng `require_admin_group_for_sensitive` trong Rust —
    /// + `readAdminGroups()` đọc `data/bot_admin_groups.json`, kiểm tra
    /// trong `runCommandPipeline` trước cooldown). Cờ mặc định tắt
    /// (config `require_admin_group_for_sensitive: false`) — khi
    /// tắt thì không chặn gì thêm. File thiếu/hỏng → danh sách rỗng →
    /// chặn (fail-closed, như JS khi `readAdminGroups` trả []).
    async fn check_admin_group(
        &self,
        cfg: &Config,
        cmd: &str,
        thread_id: &str,
    ) -> Option<Reply> {
        if !cfg.require_admin_group_for_sensitive {
            return None;
        }
        if command_role(cmd) != 2 {
            return None;
        }
        let groups = read_admin_groups();
        if groups.iter().any(|g| g == thread_id) {
            return None;
        }
        Some(Reply::Text(
            "🚫 Lệnh này chỉ được dùng trong nhóm quản trị (admin group) đã đăng ký qua Panel."
                .to_string(),
        ))
    }


    /// Xử lý tin nhắn đã có prefix. Trả Reply để main gửi đi.
    /// `event_fields` là mentions/quote đã rút sẵn ở listen.rs — router
    /// dựng CmdCtx từ đó để các lệnh id/card/admin/spam/delmsg/autokick
    /// có mentions/quoted/quoted_uid thật (không parse lại từ text).
    /// Wrapper timeout chống treo cho toàn bộ dispatch (xem
    /// COMMAND_TIMEOUT): quá 25s thì trả câu báo quá giờ thay vì treo
    /// mãi — task lệnh không bao giờ đọng lại vô hạn. Router không tự
    /// gửi ACK; listener có thể gửi ACK có điều kiện sau 450ms trong khi
    /// handler tiếp tục chạy ở task riêng, tránh ACK với lệnh hoàn tất nhanh.
    pub async fn handle_command(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
        event_fields: &commands::EventFields,
    ) -> Reply {
        // Slot bỏ đi: caller không cần breakdown (vd test) — vẫn đo
        // như thường nhưng không ai đọc.
        self.handle_command_timed(
            thread_id,
            is_group,
            uid_from,
            text,
            event_fields,
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        )
        .await
    }

    /// Như `handle_command` nhưng trả breakdown dispatch qua
    /// `timing_out` (listen.rs tạo 1 slot mỗi lệnh, đọc sau khi task
    /// handler xong để ghép dòng `[timing]` + mẫu pipeline).
    /// Không đổi reply/behavior — chỉ thêm đo lường:
    /// - Đồng hồ render task-local (`RENDER_CLOCK_MS`) bọc toàn bộ
    ///   inner future (kể cả 2 lần timeout 2s/23s) để mọi helper
    ///   render cộng dồn vào `render_ms` của đúng lệnh này.
    /// - Slot `timing_out` được đưa xuống `handle_command_inner`
    ///   để 2 guard `DispatchTimer`/`HandlerTimer` điền lúc drop.
    pub async fn handle_command_timed(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
        event_fields: &commands::EventFields,
        timing_out: std::sync::Arc<std::sync::Mutex<Option<DispatchTiming>>>,
    ) -> Reply {
        let render_acc = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut inner = Box::pin(commands::metrics::RENDER_CLOCK_MS.scope(
            render_acc,
            self.handle_command_inner(
                thread_id,
                is_group,
                uid_from,
                text,
                event_fields,
                Some(timing_out),
            ),
        ));
        let reply = match tokio::time::timeout(Duration::from_secs(2), inner.as_mut()).await {
            Ok(reply) => reply,
            Err(_) => {
                match tokio::time::timeout(
                    COMMAND_TIMEOUT.saturating_sub(Duration::from_secs(2)),
                    inner,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(_) => Reply::Text(
                        "⏱️ Lệnh chạy quá 25 giây nên bot đã dừng chờ để không nghẽn các lệnh khác. Thử lại sau ít phút.".to_string(),
                    ),
                }
            }
        };
        reply
    }

    async fn handle_command_inner(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
        event_fields: &commands::EventFields,
        timing_slot: Option<std::sync::Arc<std::sync::Mutex<Option<DispatchTiming>>>>,
    ) -> Reply {
        // Config đang có hiệu lực (bản /reloadconfig nếu có).
        let cfg = self.effective_config().await;
        let prefix = cfg.prefix.clone();
        // Dữ liệu nhóm — đọc 1 lần, dùng chung cho prefix riêng, chốt
        // bật/tắt bot và kiểm tra lệnh bị tắt/chỉ admin bên dưới.
        let thread_data = self.thread_store.get_data(thread_id).await.ok();
        // Prefix riêng của nhóm (lưu trong storage) nếu có.
        let thread_prefix = thread_data
            .as_ref()
            .and_then(|d| d.prefix.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| prefix.clone());
        if !text.starts_with(&thread_prefix) {
            return Reply::None;
        }
        let rest = text[thread_prefix.len()..].trim().to_string();
        if rest.is_empty() {
            // Tin chỉ có mỗi dấu lệnh (vd `/`): trả ảnh stk khung của
            // chủ nhân bot + hướng dẫn dùng bot (user chốt 18:53–18:55).
            // Nhóm OFF thì im lặng hoàn toàn — chỉ chữ `prefix` trần
            // (không dấu) mới lọt khi OFF, xem handle_plain_message_inner.
            if is_group
                && !commands::admin::is_group_bot_enabled(
                    thread_data.as_ref().and_then(|d| d.bot_enabled),
                )
            {
                return Reply::None;
            }
            return self
                .handle_bare_prefix(thread_id, is_group, uid_from, &thread_prefix, &cfg)
                .await;
        }
        let mut parts = rest.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_lowercase();
        // Alias JS → tên lệnh gốc (vd /tik chạy y như /tiktok, kể cả kiểm tra
        // lệnh bị tắt trong nhóm và quyền admin).
        let cmd = resolve_alias(&cmd).to_string();
        let args: Vec<String> = parts.map(|s| s.to_string()).collect();
        let _args_str = args.join(" ");
        // Đo latency từng khâu của riêng router (drop ở cuối hàm sẽ log
        // nếu tổng > 1s — xem DispatchTimer).
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            &cmd,
            thread_id,
            slow_sender,
            slow_group,
            commands::syscmds::log_snippet(text),
        );
        // Trả breakdown về cho listen.rs (dòng `[timing]` + mẫu
        // pipeline): gắn slot để guard drop điền route/total/render.
        if let Some(slot) = &timing_slot {
            timer.set_finish_slot(slot.clone());
        }


        // Chốt bật/tắt bot (JS: nhóm mặc định TẮT — bot_enabled=false).
        // Nhóm chưa bật thì im lặng HOÀN TOÀN: không trả lệnh, không cảnh
        // báo spam, không chạy event/anti. Chỉ `/bot on`, `/bot status`
        // và `/bot` trần (JS: không args = "status", bot.js
        // `args[0] || "status"`) lọt qua (để admin bật bot / xem danh
        // sách nhóm đang bật); nhánh "bot" bên dưới vẫn kiểm tra role
        // admin bot (role 2). Đặt trước check_spam để cảnh báo spam cũng
        // không lọt ra khi bot đang tắt.
        // Chat riêng không qua chốt này (JS: riêng luôn bật; tin riêng đã
        // bị bỏ qua ở listen.rs khi allow_private_command=false).
        if is_group
            && !commands::admin::is_group_bot_enabled(
                thread_data.as_ref().and_then(|d| d.bot_enabled),
            )
        {
            let first_arg = args.first().map(|s| s.as_str()).unwrap_or("");
            if !(cmd == "bot" && matches!(first_arg, "" | "on" | "status")) {
                return Reply::None;
            }
        }
        // Thứ tự pipeline theo JS `core/handle/handleCommand.js`
        // (`runCommandPipeline`): chốt bật/tắt → folder-shortcut →
        // lệnh-bị-tắt → rate-limit → role-2 admin-group → role admission
        // (từng arm bên dưới) → cooldown từng lệnh → dispatch.
        // - Folder-shortcut chạy TRƯỚC rate-limit/role-check (JS: nhánh
        //   folder trả về trước cả `isCommandDisabled` lẫn
        //   `commandLimiter`); lệnh lạ không thuộc thư mục nào thì rơi
        //   xuống match bên dưới và nhận "Lệnh không tồn tại!".
        // - Lệnh-bị-tắt chạy TRƯỚC spam-check (JS: `isCommandDisabled`
        //   trước `commandLimiter`) để nhóm tắt lệnh không bị cảnh báo
        //   spam lấn át.
        // - Cooldown sau admission theo JS — nhưng trong Rust, kiểm tra
        //   role nằm rải trong từng arm của match nên không thể đặt
        //   cooldown đúng sau admission mà không sửa ~30 arm: cooldown
        //   ghi nhận TRƯỚC dispatch, lệnh bị từ chối role vẫn tiêu 1
        //   lượt cooldown — lệch nhỏ so với JS, chấp nhận.
        if matches!(
            cmd.as_str(),
            "info" | "public" | "utility" | "game" | "tools" | "manager" | "group"
                | "hidden" | "special" | "test" | "mybot"
        ) {
            let (name_opt, avatar_url, avatar_path) =
                self.requester_profile(uid_from).await;
            let name = name_opt.unwrap_or_else(|| uid_from.to_string());
            return render_folder_menu(thread_id, &cmd, uid_from, &name, &avatar_url, &avatar_path, &cfg)
                .await
                .unwrap_or_else(|| {
                    Reply::Text("⚠️ Không có lệnh nào trong thư mục này.".to_string())
                });
        }

        // Kiểm tra lệnh bị tắt trong nhóm / chỉ admin — TRƯỚC spam-check.
        if let Some(td) = thread_data.as_ref() {
            if let Some(disabled) = &td.disabled_commands {
                if disabled.iter().any(|c| c == &cmd) {
                    return Reply::Text(format!("🚫 Lệnh '{cmd}' đã bị tắt trong nhóm này."));
                }
            }
            if td.admin_only.unwrap_or(false) && !Self::is_admin(&cfg, uid_from) {
                return Reply::Text(
                    "❌ Nhóm đã bật chế độ chỉ admin bot được dùng lệnh.".to_string(),
                );
            }
            if td.support_only.unwrap_or(false) && !Self::is_support(&cfg, uid_from) {
                return Reply::Text(
                    "❌ Nhóm đã bật chế độ chỉ support bot hoặc admin bot được dùng lệnh."
                        .to_string(),
                );
            }
        }

        if !self.check_spam(uid_from, thread_id).await {
            return Reply::Text(
                "⚠️ Bạn gửi lệnh quá nhanh, chờ 10 giây rồi thử lại.".to_string(),
            );
        }

        // Lệnh nhạy cảm role 2 chỉ chạy trong nhóm quản trị đã đăng ký
        // (khi cờ `require_admin_group_for_sensitive` bật).
        if let Some(denied) = self.check_admin_group(&cfg, &cmd, thread_id).await {
            return denied;
        }

        // Cooldown từng lệnh (JS: `consumeCooldown`, sau admission).
        // Điều hướng nhạc (số/next/prev/out) và lệnh cooldown 0 được
        // miễn như JS (`isNavigation`).
        let is_nav = matches!(cmd.as_str(), "scl" | "music" | "nhac") && is_music_nav(&args);
        if !is_nav {
            if let Some(remaining) = self.consume_cooldown(&cmd, uid_from).await {
                return Reply::Text(format!(
                    "⏳ Vui lòng chờ {remaining:.1}s để dùng lại lệnh '{cmd}'"
                ));
            }
        }

        // Hết phần cổng vào (config + get_data + chốt bot + spam +
        // lệnh tắt/admin-only) — mọi khâu sau đó là chạy lệnh thật.
        timer.mark_gate();
        // `/antirecall xem [n]`: xem lại tin đã thu hồi — không qua
        // plan_toggle (args "xem" không phải on/off).
        if cmd == "antirecall" && args.first().map(|s| s.as_str()) == Some("xem") {
            return self
                .handle_antirecall_view(thread_id, is_group, &args)
                .await;
        }
        // 22 lệnh toggle anti: tên lệnh tra trong bảng FEATURES của anti
        // (không qua match bên dưới để khỏi liệt kê 22 nhánh). Hub `anti`
        // không nằm trong FEATURES nên không đụng nhánh "anti" ở dưới.
        if anti::feature(&cmd).is_some() {
            return self
                .handle_anti_toggle(thread_id, is_group, uid_from, &cmd, &args, &cfg)
                .await;
        }

        // CmdCtx cho các lệnh in-process (commands): bot đã login
        // (None khi chưa login — lệnh cần API Zalo trả text lỗi rõ ràng,
        // không panic). Dựng 1 lần, mọi arm dùng chung.
        let bot = self.bot.lock().await.clone();
        let mut ctx = commands::CmdCtx::new(
            thread_id,
            is_group,
            uid_from,
            args.clone(),
            &cfg,
            &self.thread_store,
            bot.as_deref(),
            self.started_at,
            event_fields.clone(),
        );
        // Tên người gửi cho game (1.10): chỉ tra cứu khi lệnh là game
        // (caro/noitu/sam/tlmn) để lệnh khác không phải trả thêm 1 lượt
        // `get_user_info` — `fun::*` chỉ dùng `sender_name` cho game.
        // Đường tin thường (`handle_plain_message`) điền tương tự.
        if matches!(cmd.as_str(), "caro" | "noitu" | "ghepchu" | "sam" | "tlmn" | "tt") {
            let (name_opt, _, _) = self.requester_profile(uid_from).await;
            ctx = ctx.with_sender_name(name_opt.unwrap_or_default());
        }

        // Đo thời gian chỉ phần chạy lệnh (xem `HandlerTimer`): từ đây
        // trở đi mới là handler thật, các khâu cổng vào đã xong.
        // Gắn slot như `DispatchTimer` để drop điền `handler_ms`.
        let mut _handler_timer = HandlerTimer::new(&cmd);
        if let Some(slot) = &timing_slot {
            _handler_timer.set_finish_slot(slot.clone());
        }

        match cmd.as_str() {
            "menu" | "help" => {
                let (name_opt, avatar_url, avatar_path) =
                    self.requester_profile(uid_from).await;
                timer.stage("profile");
                let name = name_opt.unwrap_or_else(|| uid_from.to_string());
                if let Some(target) = args.first() {
                    if let Some(reply) = render_folder_menu(
                        thread_id, target, uid_from, &name, &avatar_url, &avatar_path, &cfg,
                    )
                    .await
                    {
                        return reply;
                    }
                }
                // Menu mới: lưới 10 thẻ danh mục kính mờ Aurora
                // (core/canvas/menu.js) — nhóm + tổng đếm từ registry thật.
                let groups = menu_groups();
                let total = menu_total();
                match cmd_reply_to_reply(
                    commands::syscmds::run_menu(
                        &ctx,
                        Some(&groups),
                        total,
                        &name,
                        &avatar_url,
                        &avatar_path,
                    )
                    .await,
                ) {
                    Reply::Attachment { text, file } if !name.is_empty() => {
                        let tag = format!("@{name}");
                        Reply::AttachmentWithMentions {
                            text,
                            file,
                            mentions: vec![SendMention {
                                uid: uid_from.to_string(),
                                pos: 0,
                                len: tag.encode_utf16().count() as i64,
                            }],
                        }
                    }
                    other => other,
                }
            }
            // /prefix — báo dấu lệnh hiện tại của nhóm (thẻ Canvas).
            // Cùng reply với tin nhắn trần chữ `prefix` (không dấu).
            "prefix" => self.prefix_info_reply(thread_id, &thread_prefix).await,
            // /setprefix <ký tự> — đổi dấu lệnh của NHÓM, chỉ admin
            // bot (role 2 như các công tắc on/off). Prefix lưu theo
            // nhóm trong ThreadData (`prefix`), mặc định `/`.
            "setprefix" => {
                self.handle_setprefix(thread_id, uid_from, &args, &thread_prefix, &cfg)
                    .await
            }
            "id" => {
                let (sender_name, _, _) = self.requester_profile(uid_from).await;
                timer.stage("profile");
                let sender_name = sender_name.unwrap_or_default();
                match commands::syscmds::run_id(&ctx, &ctx.mentions, &sender_name).await {
                    commands::syscmds::IdOutcome::Text(t) => Reply::Text(t),
                    // JS gửi text `message` TRƯỚC rồi mới gọi
                    // api.sendCard (plugins/commands/id.js: `await
                    // reply.success(phoneResult.message)` rồi
                    // `api.sendCard(...)`) — text đi trước, thẻ đi sau.
                    // Router gửi text trực tiếp rồi mới send_card rồi
                    // trả None (listen gửi Reply sau khi handle_command
                    // trả về nên không thể "trả text rồi mới gửi thẻ"
                    // bằng 1 Reply duy nhất). Không có bot hoặc gửi
                    // text lỗi thì trả text để listen gửi như cũ.
                    commands::syscmds::IdOutcome::SendContactCard {
                        user_id,
                        phone,
                        message,
                    } => {
                        let phone_opt =
                            if phone.trim().is_empty() { None } else { Some(phone.as_str()) };
                        match &bot {
                            Some(bot) => {
                                // Tag @tên người gọi + JOHNTRAN như mọi
                                // câu trả lời lệnh khác (quy tắc tag
                                // 2026-11-27) — trước đây text này gửi
                                // trần rồi trả None nên không qua lớp tag
                                // ở listen. Tên rỗng/"—" thì
                                // `requester_name` trả uid.
                                let mut display_name = sender_name.clone();
                                if !Self::usable_display_name(&display_name) {
                                    display_name = self.requester_name(uid_from).await;
                                }
                                let (header, mention) =
                                    Self::direct_tag_header(&display_name, uid_from);
                                let tagged = format!("{header}{message}");
                                match bot
                                    .send_message_with_mentions(
                                        thread_id,
                                        &tagged,
                                        &[mention],
                                        is_group,
                                    )
                                    .await
                                {
                                    Ok(_) => {
                                        if let Err(e) = bot
                                            .send_card(&user_id, phone_opt, thread_id, is_group)
                                            .await
                                        {
                                            // Text đã tới nhóm; chỉ log
                                            // lỗi thẻ, không gửi thêm
                                            // text lỗi gây nhiễu.
                                            println!(
                                                "[id] gửi thẻ liên hệ sau text lỗi: {e}"
                                            );
                                        }
                                        Reply::None
                                    }
                                    Err(_) => Reply::Text(message),
                                }
                            }
                            None => Reply::Text(message),
                        }
                    }
                }
            }
            "upt" => {
                let secs = self.started_at.elapsed().as_secs();
                let h = secs / 3600;
                let m = (secs % 3600) / 60;
                let s = secs % 60;
                Reply::Text(format!(
                    "⏱️ Bot đã chạy {h}h {m}m {s}s\n🤖 {} 1.0.0",
                    cfg.name_bot
                ))
            }
            "stats" => {
                // Số liệu thật từ instance Metrics dùng chung cả tiến
                // trình (listen ghi, arm này đọc — KHÔNG tạo Metrics
                // riêng, sẽ tách số liệu làm đôi).
                let snap =
                    commands::metrics::build_stats_snapshot(commands::metrics::shared_metrics());
                cmd_reply_to_reply(commands::syscmds::run_stats(&ctx, &snap).await)
            }
            "welcome" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let first = cmd_reply_to_reply(commands::syscmds::run_welcome(&ctx).await);
                // /welcome test: JS gửi 2 thẻ (welcome + goodbye).
                // CmdReply chỉ mang 1 tin nên thẻ welcome đi qua Reply
                // trả về; thẻ goodbye gửi trực tiếp ngay sau đó.
                if welcome_test_needs_goodbye(&args, &first) {
                    self.send_welcome_test_goodbye(
                        thread_id,
                        is_group,
                        uid_from,
                        &cfg,
                        &bot,
                    )
                    .await;
                }
                first
            }
            "status" | "tinhtrang" | "system" => {
                // Như status.js: chat riêng luôn bật; nhóm chỉ bật khi
                // bot_enabled=true trong ThreadData (mặc định tắt).
                // Tên nhóm: tra thật qua get_group_info như
                // handle_bot_status; không lấy được thì fallback
                // "Nhóm hiện tại" như trước. Độ trễ đo luôn từ lượt
                // gọi này (RTT thật tới Zalo); không gọi thì lấy độ
                // trễ lệnh gần nhất từ Metrics, chưa có mẫu thì để
                // trống (renderer hiện "—", không bịa số).
                let mut latency_ms: Option<i64> = None;
                let group_name = if is_group {
                    let mut name = "Nhóm hiện tại".to_string();
                    if let Some(bot) = &bot {
                        let t0 = Instant::now();
                        // Fail-fast 5s: API Zalo chậm thì vẫn trả thẻ với
                        // tên fallback, không để /status chờ vô hạn.
                        if let Ok(Ok(resp)) = tokio::time::timeout(
                            Duration::from_secs(5),
                            bot.get_group_info(vec![thread_id.to_string()]),
                        )
                        .await
                        {
                            latency_ms = Some(t0.elapsed().as_millis() as i64);
                            let real =
                                commands::syscmds::extract_group_name(&resp, thread_id);
                            if !real.is_empty() {
                                name = real;
                            }
                        }
                    }
                    name
                } else {
                    "Tin nhắn riêng".to_string()
                };
                // Dùng thread_data đã đọc ở đầu hàm, không đọc store lại.
                let group_enabled = if is_group {
                    thread_data
                        .as_ref()
                        .and_then(|td| td.bot_enabled)
                        .unwrap_or(false)
                } else {
                    true
                };
                if latency_ms.is_none() {
                    let agg = commands::metrics::shared_metrics().command_latency_ms();
                    if agg.count > 0 {
                        latency_ms = Some(agg.last_ms as i64);
                    }
                }
                // Avatar thật của bot: profile của chính acc bot qua
                // get_user_info rồi tải về file local qua cache avatar
                // (renderer chỉ đọc file local; "" thì giữ icon bot).
                let mut bot_avatar_path = String::new();
                if let Some(bot) = &bot {
                    if let Ok(raw) = bot.get_user_info(&[bot.uid.as_str()]).await {
                        if let Some(u) =
                            commands::syscmds::pick_user_profile(&raw, &bot.uid)
                        {
                            bot_avatar_path = resolve_avatar_path(&u.avatar_url).await;
                        }
                    }
                }
                let device = commands::system::collect_device_metrics();
                let mut spec = commands::system::status_spec(
                    &cfg.name_bot,
                    &bot_avatar_path,
                    "1.0.0",
                    self.started_at.elapsed().as_secs(),
                    &group_name,
                    group_enabled,
                    &device,
                );
                // Các field spec còn thiếu (renderer đọc, thiếu thì "—"):
                // prefix hiệu lực của nhóm, số nhóm đã lưu trong store
                // (`Store::all` đọc cache RAM / mirror, không gọi mạng),
                // độ trễ đo được ở trên.
                spec["prefix"] = serde_json::json!(thread_prefix);
                if let Ok(all) = self.thread_store.store.all().await {
                    spec["threads"] = serde_json::json!(all.len() as i64);
                }
                if let Some(ms) = latency_ms {
                    spec["latencyMs"] = serde_json::json!(ms);
                }
                // Áp dụng bộ card đã chọn của nhóm trước khi render.
                let spec = commands::stylecmd::with_flat_for_group(spec, thread_id);
                // Render trên blocking pool (không chặn executor async).
                match Self::render_jpeg_to_temp_for_group(
                    format!(
                        "status-{thread_id}-{}.jpg",
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis())
                            .unwrap_or(0)
                    ),
                    spec, thread_id
                )
                .await
                {
                    Ok(path) => {
                        // JS xóa ảnh Canvas sau 60s (bot.js/antiToggle.js
                        // đều hẹn 60s) — dọn file tạm tương tự.
                        schedule_cleanup(path.clone());
                        Reply::Attachment {
                            text: String::new(),
                            file: path,
                        }
                    }
                    Err(e) => Reply::Text(commands::system::status_error_text(&e)),
                }
            }
            "scl" | "music" | "nhac" => {
                if cmd == "music" && args.is_empty() {
                    let (name_opt, avatar_url, avatar_path) =
                        self.requester_profile(uid_from).await;
                    let name = name_opt.unwrap_or_else(|| uid_from.to_string());
                    if let Some(reply) = render_folder_menu(
                        thread_id, "music", uid_from, &name, &avatar_url, &avatar_path, &cfg,
                    )
                    .await
                    {
                        return reply;
                    }
                }
                self.handle_music(thread_id, is_group, uid_from, &args, &cfg).await
            }
            "lyric" => {
                // In-process qua commands::music (không spawn binary nữa).
                // Không nhập tên bài thì lấy bài SoundCloud vừa tìm gần nhất
                // của chính người gọi (pending key theo người); không có
                // thì run_lyric trả đúng câu lỗi của JS.
                let pending_track = {
                    let pending = self.pending_music.lock().await;
                    pending
                        .get(&Self::music_pending_key(thread_id, uid_from))
                        .and_then(|p| p.tracks.first().cloned())
                };
                // Checkout engine ra khỏi Mutex: run_lyric fetch mạng dưới
                // lock cũ sẽ chặn mọi lệnh nhạc toàn bot — checkout rồi
                // checkin sau, không giữ lock khi await.
                let mut engine = self.checkout_music().await;
                let lyric = commands::music::run_lyric(
                    &self.http,
                    &mut engine,
                    pending_track.as_ref(),
                    &args,
                )
                .await;
                self.checkin_music(engine).await;
                match lyric
                {
                    Ok(text) => Reply::Text(text),
                    // Err đã là câu lỗi y hệt bản JS, trả nguyên văn.
                    Err(e) => Reply::Text(e),
                }
            }
            "tiktok" => tiktok_outcome_to_reply(
                commands::tiktok::run_tiktok(&self.http, &args, &cfg.autodown.yt_dlp_path).await,
            ),
            "infofb" => media_outcome_to_reply(thread_id, 
                commands::media::infofb_run(&self.http, &cfg.prefix, &args).await,
            )
            .await,
            "noi" => {
                // In-process qua commands::music (không spawn binary nữa).
                // quoted_text: nội dung tin được reply (nếu có) — /noi đọc
                // cả text đó như JS (run_noi dùng khi args rỗng).
                let quoted_text = ctx
                    .quoted
                    .as_ref()
                    .map(|q| q.text.as_str())
                    .filter(|s| !s.is_empty());
                match commands::music::run_noi(
                    &self.http,
                    &args,
                    quoted_text,
                    cfg.ai.tts_enabled,
                    &cfg.prefix,
                )
                .await
                {
                    commands::music::NoiOutcome::Text(text) => Reply::Text(text),
                    commands::music::NoiOutcome::Voice { audio_path, text } => {
                        // Ghi nhận 1 lần TTS cho /stats (hàng TTS) — như
                        // JS noi.js `metrics.track("ttsRequest")`: chỉ đếm
                        // khi tổng hợp giọng thành công (ra voice).
                        commands::metrics::shared_metrics().record_tts_request();
                        // Đổi mp3 TTS sang AAC (voice note Zalo) bằng
                        // ffmpeg, như /scl: chạy blocking trong
                        // spawn_blocking, tối đa 180s. Lỗi từng bước
                        // báo rõ về nhóm, không im lặng, không gửi
                        // file mp3 dạng đính kèm như trước (user chỉ
                        // thấy text + file, không thấy voice note).
                        let mp3_path = audio_path.clone();
                        let converted = tokio::time::timeout(
                            Duration::from_secs(180),
                            tokio::task::spawn_blocking(move || {
                                commands::media::mp3_to_aac(&mp3_path)
                            }),
                        )
                        .await;
                        match converted {
                            Ok(Ok(r)) => noi_voice_reply(audio_path, text, r),
                            Ok(Err(e)) => {
                                schedule_cleanup(audio_path);
                                Reply::Text(format!(
                                    "❌ Không đổi được mp3 sang AAC: chuyển đổi lỗi: {e}"
                                ))
                            }
                            Err(_) => {
                                schedule_cleanup(audio_path);
                                Reply::Text(
                                    "❌ Không đổi được mp3 sang AAC: quá thời gian"
                                        .to_string(),
                                )
                            }
                        }
                    }
                }
            }
            "getavt" => {
                let mention_uid = ctx.mentions.first().map(|m| m.uid.as_str());
                let bot_ref = self.bot.lock().await.clone();
                let out = commands::media::getavt_run(
                    &self.http,
                    &args,
                    uid_from,
                    mention_uid,
                    |u| {
                        let uid = u.to_string();
                        let b = bot_ref.clone();
                        async move {
                            let b = b?;
                            let raw = b.get_user_info(&[uid.as_str()]).await.ok()?;
                            commands::media::parse_user_profile(&uid, &raw)
                        }
                    },
                )
                .await;
                media_outcome_to_reply(thread_id, out).await
            }
            "getvd" => {
                media_outcome_to_reply(thread_id, 
                    commands::media::getvd_run(&self.http, ctx.quoted.as_ref()).await,
                )
                .await
            }
            "getvoice" => {
                media_outcome_to_reply(thread_id, 
                    commands::media::getvoice_run(&self.http, ctx.quoted.as_ref()).await,
                )
                .await
            }
            "vdgirl" => {
                media_outcome_to_reply(thread_id, 
                    commands::media::vdgirl_run(
                        &self.http,
                        &commands::media::MediaAssets::embedded(),
                    )
                    .await,
                )
                .await
            }
            "girl" => {
                media_outcome_to_reply(thread_id, 
                    commands::media::girl_run(
                        &self.http,
                        &commands::media::MediaAssets::embedded(),
                    )
                    .await,
                )
                .await
            }
            // Lệnh mới (gif/pin/meme/afk): đều trả thẻ Canvas Aurora
            // (media-card). /gif trả thẻ GIF động (giữ animation);
            // /afk chỉ admin bot (role 2) như /theme, /adc.
            "gif" => {
                media_outcome_to_reply(thread_id, commands::newcmds::gif_run(&self.http, &args, &cfg.ai.klipy_api_key).await)
                    .await
            }
            "pin" => {
                media_outcome_to_reply(thread_id, commands::newcmds::pin_run(&self.http, &args).await)
                    .await
            }
            "meme" => {
                media_outcome_to_reply(thread_id, commands::newcmds::meme_run(&self.http).await).await
            }
            "afk" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let (name_opt, _, _) = self.requester_profile(uid_from).await;
                let name = name_opt.unwrap_or_else(|| uid_from.to_string());
                let mut data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let (spec, changed) =
                    commands::newcmds::afk_handle(&mut data, uid_from, &name, &args);
                if changed {
                    if let Err(e) = self.thread_store.set_data(thread_id, &data).await {
                        return Reply::Text(format!(
                            "❌ Không lưu được trạng thái AFK: {e}"
                        ));
                    }
                }
                // /style: nhóm chọn mẫu 7 "Aurora Flat" → thẻ AFK
                // (media-card) vẽ bản phẳng.
                let spec = commands::stylecmd::with_flat_for_group(spec, thread_id);
                render_card_or_fallback(thread_id, &spec, "Không thể tạo thẻ AFK.".to_string()).await
            }
            "ask" => {
                // /ask — chat với AI (GPT + Gemini đua song song, bên
                // nhanh nhất thắng — xem commands::ask). Role 0: mọi
                // người trong nhóm đã bật bot đều dùng được. Lời chào
                // theo vai trò do CODE gắn (không để AI tự nghĩ):
                // caption = lời chào, listen.rs gắn tag + JOHNTRAN lên
                // đầu; thẻ Canvas mang câu hỏi + câu trả lời AI.
                let role = commands::syscmds::requester_role(uid_from, &cfg);
                let greeting = commands::syscmds::requester_greeting(role);
                match commands::ask::ask_run(&self.http, &cfg.ai, &args, greeting).await {
                    commands::ask::AskOutcome::Text(t) => Reply::Text(t),
                    commands::ask::AskOutcome::Card { spec, caption } => {
                        render_card_with_caption(thread_id, 
                            &spec,
                            caption,
                            "Không thể tạo thẻ hỏi AI.".to_string(),
                        )
                        .await
                    }
                }
            }
            "checkapi" => {
                // /checkapi — kiểm tra sức khỏe API ngoài (xem
                // commands::checkapi: 20 check + provider thêm, song
                // song, timeout 5s/check). Role 0, cooldown 5s.
                // Caption đầy đủ gửi kèm thẻ trong cùng 1 tin
                // (listen.rs: ảnh + caption, không tách text-first).
                match commands::checkapi::checkapi_run(
                    &self.http,
                    &cfg.ai,
                    &commands::game_entry::game_base_url(&cfg),
                    &cfg.services.jt_api_base_url,
                    &args,
                    bot.as_deref(),
                )
                .await
                {
                    commands::checkapi::CheckApiOutcome::Text(t) => Reply::Text(t),
                    commands::checkapi::CheckApiOutcome::Card { spec, caption } => {
                        render_card_with_caption(thread_id, 
                            &spec,
                            caption,
                            "Không thể tạo thẻ kiểm tra API.".to_string(),
                        )
                        .await
                    }
                }
            }
            "mybank" => {
                // /mybank — thẻ QR ngân hàng (nền theo mẫu + QR BIDV ghép
                // lên bảng trắng, thông tin NH/chủ TK/STK decode từ QR
                // thật). Role 0: mọi người trong nhóm đã bật bot đều dùng
                // được; /mybank <1-3> đổi mẫu nền (chỉ admin bot role 2 +
                // QTV nhóm). Caption do listen.rs gắn tag + JOHNTRAN lên đầu.
                let mut caption = commands::mybank::MYBANK_CAPTION.to_string();
                let template = if args.is_empty() {
                    // Trần: vẽ theo mẫu đang chọn (mặc định 1).
                    commands::mybank::load_mybank_template_default()
                } else {
                    match args[0].parse::<u8>() {
                        Ok(n) if (1..=commands::mybank::MYBANK_TEMPLATE_COUNT).contains(&n) => {
                            let allowed = Self::is_admin(&cfg, uid_from)
                                || self
                                    .bot_and_group_info(thread_id)
                                    .await
                                    .and_then(|(_, info)| {
                                        group_admin_state(info.as_ref(), uid_from)
                                    })
                                    .unwrap_or(false);
                            if !allowed {
                                return Reply::Text(ROLE_DENIED.to_string());
                            }
                            if let Err(e) = commands::mybank::save_mybank_template_default(n) {
                                return Reply::Text(e);
                            }
                            caption = format!("✅ Đã chọn mẫu {n}. {caption}");
                            n
                        }
                        _ => {
                            // Số sai / không phải số: 1 dòng hướng dẫn.
                            return Reply::Text(commands::mybank::MYBANK_USAGE.to_string());
                        }
                    }
                };
                render_card_with_caption(thread_id, 
                    &commands::stylecmd::with_flat_for_group(
                        commands::mybank::mybank_spec_for(template),
                        thread_id,
                    ),
                    caption,
                    commands::mybank::MYBANK_RENDER_FALLBACK.to_string(),
                )
                .await
            }
            "hon" => {
                let mention_uid = ctx.mentions.first().map(|m| m.uid.as_str());
                let bot_ref = self.bot.lock().await.clone();
                let out = commands::media::hon_run(
                    &self.http,
                    &commands::media::MediaAssets::embedded(),
                    mention_uid,
                    |u| {
                        let uid = u.to_string();
                        let b = bot_ref.clone();
                        async move {
                            let b = b?;
                            let raw = b.get_user_info(&[uid.as_str()]).await.ok()?;
                            commands::media::parse_user_profile(&uid, &raw)
                        }
                    },
                )
                .await;
                media_outcome_to_reply(thread_id, out).await
            }
            "adc" => {
                // Role 2 như JS `adc.js` (registry role 2) — trước đây
                // arm này không kiểm tra quyền, ai cũng dùng được.
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let quoted_text = ctx
                    .quoted
                    .as_ref()
                    .map(|q| q.text.as_str())
                    .filter(|s| !s.is_empty());
                let assets = commands::media::MediaAssets::embedded();
                let env = commands::media::MediaEnv {
                    http: &self.http,
                    assets: &assets,
                    paste_base_url: &commands::game_entry::game_base_url(&cfg),
                    plugin_dir: std::path::Path::new("plugins/commands"),
                };
                media_outcome_to_reply(thread_id, 
                    commands::media::adc_run(&env, &args, quoted_text).await,
                )
                .await
            }
            "getlink" => {
                media_outcome_to_reply(thread_id, 
                    commands::media::getlink_run(&self.http, ctx.quoted.as_ref()).await,
                )
                .await
            }
            "card" => {
                // Thẻ hồ sơ Kenne400k (plugins/commands/card.js):
                // chọn uid theo thứ tự mention → arg số → reply → mình,
                // rồi lấy hồ sơ qua get_user_info + vẽ profile_card.
                // LƯU Ý: canvas chưa có renderer "profile_card" nên
                // run_card hiện trả text lỗi render — cần worker Canvas
                // bổ sung renderer (đúng spec card_spec trong syscmds).
                cmd_reply_to_reply(
                    commands::syscmds::run_card(
                        &ctx,
                        &ctx.mentions,
                        ctx.quoted_uid.as_deref(),
                    )
                    .await,
                )
            }
            // /theme — chọn ảnh nền Canvas (themecmd::run_theme).
            // Role 2 (JS `theme.js` role 2; `run_theme` cũng ghi rõ
            // "role 2 do router kiểm tra").
            "theme" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                cmd_reply_to_reply(commands::themecmd::run_theme(&ctx).await)
            }
            // /add — thêm nội dung vào kho của bot: `word` thêm từ cấm
            // cho anti, `gif` thêm GIF vào kho autosend, `theme` thêm
            // ảnh nền mới vào thư viện theme (themecmd::run_add_theme).
            // Role 2 (chỉ admin bot, như /theme).
            "add" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let sub = args.first().map(|s| s.as_str()).unwrap_or("");
                match sub {
                    "word" => {
                        let raw = match commands::addword::parse_word_arg(&args[1..]) {
                            Ok(w) => w,
                            Err(e) => return Reply::Text(e),
                        };
                        match anti::extra_words::add_extra_word(&raw) {
                            Ok(anti::extra_words::AddWordResult::Added { total, .. }) => {
                                // Tải lại danh sách vào observer đang chạy
                                // (không cần restart bot) rồi vẽ thẻ xác nhận.
                                self.reload_anti_badwords().await;
                                render_card_with_caption(thread_id, 
                                    &commands::addword::add_word_spec(&raw, total),
                                    commands::addword::ADD_WORD_CAPTION.to_string(),
                                    commands::addword::ADD_WORD_RENDER_FALLBACK.to_string(),
                                )
                                .await
                            }
                            Ok(anti::extra_words::AddWordResult::AlreadyExists {
                                total, ..
                            }) => Reply::Text(format!(
                                "Từ \"{raw}\" đã có trong danh sách cấm rồi (tổng {total} từ)."
                            )),
                            Err(e) => Reply::Text(e),
                        }
                    }
                    "gif" => {
                        match commands::addcmds::run_add_gif(&self.http, &args[1..]).await {
                            commands::addcmds::AddGifOutcome::Text(t) => Reply::Text(t),
                            commands::addcmds::AddGifOutcome::Card {
                                spec,
                                caption,
                                preview,
                            } => {
                                let reply = render_card_with_caption(thread_id, 
                                    &spec,
                                    caption,
                                    "✅ Đã thêm GIF vào kho autosend.".to_string(),
                                )
                                .await;
                                let _ = std::fs::remove_file(&preview);
                                // GIF mới phải xoay ngay trong tin theo giờ
                                // kế tiếp: xóa cache danh sách đã nạp.
                                self.invalidate_autosend_gifs().await;
                                reply
                            }
                        }
                    }
                    "theme" => {
                        cmd_reply_to_reply(commands::themecmd::run_add_theme(&ctx).await)
                    }
                    _ => Reply::Text(
                        "Dùng: /add theme <tên> | /add word <từ> | /add gif <url>"
                            .to_string(),
                    ),
                }
            }
            // /style — chọn mẫu menu + mẫu tb theo nhóm
            // (stylecmd::run_style). KHÔNG chặn role ở đây như /theme:
            // câu báo không có quyền phải format theo mẫu tb đang chọn
            // của nhóm nên `run_style` tự kiểm tra owner/admin và trả
            // câu chặn đã format (router chặn trước sẽ ra ROLE_DENIED
            // trơn). Không có alias (lệnh mới, không có trong JS cũ).
            "style" => cmd_reply_to_reply(commands::stylecmd::run_style(&ctx).await),
            // /welcome — xem / bật tắt chào mừng (syscmds::run_welcome).
            // /topchat — bảng xếp hạng nhắn nhiều nhất hôm nay.
            // Flush đếm chờ TRƯỚC khi đọc ThreadData (khớp JS
            // `topchat.js:140 flushGroup` — số liệu không trễ 2.5s),
            // rồi đọc lại dữ liệu mới; chẩn đoán realtime lấy từ
            // handle dùng chung với listen (không dùng Default).
            // Tên/avatar top 10 tra thật qua get_user_info (như JS
            // `hydrateRankingAvatars`); avatar đổi sang đường dẫn
            // file local qua cache để renderer vẽ ảnh thật.
            "topchat" => {
                commands::metrics::flush_topchat_to_store(
                    &self.thread_store,
                    &self.topchat_pending,
                )
                .await;
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let diagnostics = self
                    .topchat_pending
                    .lock()
                    .unwrap()
                    .snapshot_diagnostics();
                // Lịch sử đọc từ ThreadData đã persist (pipeline
                // backfill `old_messages` ghi `topchat_history_*` qua
                // flush — xem `metrics::apply_history_mark`); KHÔNG
                // truyền `TopchatHistory::default()` nữa (đó là lý do
                // nhãn luôn "ĐANG ĐỒNG BỘ LỊCH SỬ"). Chẩn đoán realtime
                // vẫn lấy từ handle dùng chung với listen.
                let mut state = commands::metrics::build_topchat_state(&data);
                state.diagnostics = diagnostics;
                if !state.counts.is_empty() {
                    if let Some(bot) = &bot {
                        let mut top: Vec<&commands::syscmds::TopchatMember> =
                            state.counts.values().collect();
                        top.sort_by(|a, b| b.count.cmp(&a.count));
                        let uids: Vec<&str> = top
                            .iter()
                            .take(10)
                            .map(|m| m.uid.as_str())
                            .collect();
                        // Fail-fast 5s: Zalo chậm thì topchat vẫn trả bảng
                        // (chỉ mất tên/avatar), không chờ vô hạn.
                        if let Ok(Ok(raw)) = tokio::time::timeout(
                            Duration::from_secs(5),
                            bot.get_user_info(&uids),
                        )
                        .await
                        {
                            for member in state.counts.values_mut() {
                                if let Some(u) = commands::syscmds::pick_user_profile(
                                    &raw, &member.uid,
                                ) {
                                    if !u.name.is_empty() {
                                        member.name = u.name;
                                    }
                                    member.avatar = u.avatar_url;
                                }
                            }
                        }
                        timer.stage("topchat-profiles");
                        // Avatar local: tải song song (mỗi ảnh tối đa
                        // 8s trong thread blocking riêng, cache hit thì
                        // trả ngay); tải lỗi thì giữ URL (renderer
                        // fallback monogram như trước).
                        let urls: Vec<(String, String)> = state
                            .counts
                            .values()
                            .filter(|m| !m.avatar.trim().is_empty())
                            .map(|m| (m.uid.clone(), m.avatar.clone()))
                            .collect();
                        let mut tasks = tokio::task::JoinSet::new();
                        for (uid, url) in urls {
                            tasks.spawn(async move {
                                let path = resolve_avatar_path(&url).await;
                                (uid, path)
                            });
                        }
                        while let Some(done) = tasks.join_next().await {
                            if let Ok((uid, path)) = done {
                                if !path.is_empty() {
                                    if let Some(m) = state.counts.get_mut(&uid) {
                                        m.avatar = path;
                                    }
                                }
                            }
                        }
                    }
                }
                cmd_reply_to_reply(commands::syscmds::run_topchat(&ctx, &state).await)
            }
            // /jobs — role 1 (support trở lên). Snapshot dùng atomic
            // counters của listener, tách hàng chờ lệnh có prefix khỏi
            // FIFO tin thường/game; handler slots là pool concurrency chung.
            "jobs" => {
                if !Self::is_support(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let metrics = commands::metrics::shared_metrics();
                let (active, command_pending, plain_pending, group_workers) =
                    metrics.runtime_queue_stats();
                let command_capacity = group_workers
                    .saturating_mul(commands::metrics::RUNTIME_THREAD_QUEUE_CAPACITY as u64);
                let plain_capacity = group_workers
                    .saturating_mul(commands::metrics::RUNTIME_PLAIN_QUEUE_CAPACITY as u64);
                let total_pending = command_pending.saturating_add(plain_pending);
                let total_capacity = command_capacity.saturating_add(plain_capacity);

                // Queue capacity được tính theo số group worker hiện sống:
                // mỗi nhóm sở hữu đúng một command queue và một plain/game FIFO.
                let command_lane = commands::syscmds::LaneStat {
                    pending: command_pending,
                    max_pending: command_capacity,
                    ..Default::default()
                };
                let plain_lane = commands::syscmds::LaneStat {
                    pending: plain_pending,
                    max_pending: plain_capacity,
                    ..Default::default()
                };
                let handler_lane = commands::syscmds::LaneStat {
                    active,
                    concurrency: commands::metrics::RUNTIME_COMMAND_SLOTS as u64,
                    ..Default::default()
                };
                let handler_pool = commands::syscmds::WorkerPoolStat {
                    name: "handler-slots".to_string(),
                    busy: active,
                    workers: commands::metrics::RUNTIME_COMMAND_SLOTS as u64,
                    pending: total_pending,
                    max_pending: total_capacity,
                    failed: 0,
                };
                let snapshot = commands::syscmds::build_jobs_snapshot_with(
                    self.started_at.elapsed().as_secs() / 60,
                    vec![
                        ("command".to_string(), command_lane),
                        ("plain/game".to_string(), plain_lane),
                        ("handler-slots".to_string(), handler_lane),
                    ],
                    vec![handler_pool],
                    metrics.cache_stats(),
                    commands::syscmds::MediaCacheStat::default(),
                )
                // Breakdown pipeline thật (nhận/queue/route/handler/
                // vẽ/gửi — TB/P95/gần nhất từng chặng + vài lệnh gần
                // nhất), thay cho "chưa có số liệu" trước đây.
                .with_pipeline(metrics.pipeline_stats());
                cmd_reply_to_reply(commands::syscmds::run_jobs(&ctx, &snapshot).await)
            }
            // /admin quản lý danh sách admin/support (plugins/commands/admin.js).
            // Không args → thẻ hướng dẫn (RenderAdminHelpCard), đúng JS.
            "admin" => {
                // Kiểm tra role 2 TRƯỚC mọi hiển thị: người thường không
                // được xem cả menu nhóm admin (trước đây nhánh
                // args.is_empty() → render_folder_menu chạy trước check).
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                // mention_uids: UID được tag trong tin nhắn (listen rút
                // sẵn qua EventFields) — parse_admin_targets dùng tag
                // trước, args[1..] làm dự phòng như JS.
                let mention_uids: Vec<String> =
                    ctx.mentions.iter().map(|m| m.uid.clone()).collect();
                // Dùng thread_data đã đọc ở đầu hàm, không đọc store lại.
                let data = thread_data.clone().unwrap_or_default();
                let step = commands::admin::admin_cmd_step(
                    &args,
                    &mention_uids,
                    &cfg.admin_bot,
                    &cfg.support_bot,
                    thread_id,
                    &data,
                    &cfg.name_bot,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // ── Lệnh admin role 2 (commands::admin) ──
            // Role 2 kiểm tra TRƯỚC khi gọi, câu từ chối y hệt JS
            // (ROLE_DENIED). AdminStep quyết định hiệu ứng tiếp theo.
            "restart" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                self.apply_admin_step(
                    thread_id,
                    is_group,
                    commands::admin::restart(),
                    &cfg,
                )
                .await
            }
            "adduser" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let step = commands::admin::adduser_start(is_group, &args);
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            "bot" => {
                // Không args = "status" như JS (bot.js `args[0] ||
                // "status"`): /bot trần ra thẻ bot-groups, KHÔNG ra thẻ
                // thư mục BOT. Thư mục Bot vẫn mở được qua shortcut riêng
                // /mybot (nhánh folder-shortcut ở đầu hàm). Không kiểm
                // tra quyền ở đây: body dưới đã xử lý ROLE_DENIED và
                // im lặng hoàn toàn khi nhóm OFF + /bot status.
                // Dùng thread_data đã đọc ở đầu hàm, không đọc store lại.
                let data = thread_data.clone().unwrap_or_default();

                let currently =
                    commands::admin::is_group_bot_enabled(data.bot_enabled);
                // Nhóm đang OFF: /bot status (kể cả /bot trần — JS coi
                // không args là "status") của người thường im lặng hoàn
                // toàn (không trả ROLE_DENIED) — đúng quy tắc user
                // "OFF thì im lặng HOÀN TOÀN". Riêng /bot on của người
                // thường vẫn giữ câu báo không có quyền như trước.
                let first_arg = args.first().map(|s| s.as_str()).unwrap_or("");
                if is_group
                    && !currently
                    && !Self::is_admin(&cfg, uid_from)
                    && matches!(first_arg, "" | "status")
                {
                    return Reply::None;
                }
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let step = commands::admin::bot_step(
                    is_group,
                    thread_id,
                    &args,
                    &cfg.prefix,
                    currently,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            "update" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let already = *self.update_requested.lock().await;
                // JS: UPDATE_SUPERVISOR=1 hoặc PANEL_CHILD=1 (kèm
                // process.send). Rust không có IPC tới giám sát nên chỉ
                // kiểm tra được biến môi trường; file update-request.json
                // là kênh thật để giám sát đọc (xem apply_admin_step).
                // Không có supervisor cũng KHÔNG còn bị từ chối: update_start
                // trả bước trực tiếp — router spawn updater tách riêng
                // (john-tran --jt-self-update) rồi thoát code 0.
                let supervisor_managed = std::env::var("UPDATE_SUPERVISOR").or_else(|_| std::env::var("JT_UPDATE_SUPERVISOR"))
                    .map(|v| v == "1")
                    .unwrap_or(false)
                    || std::env::var("PANEL_CHILD").or_else(|_| std::env::var("JT_PANEL_CHILD"))
                        .map(|v| v == "1")
                        .unwrap_or(false);
                // `.git` phải xét theo repo_dir() (JT_REPO_DIR rồi cwd),
                // không chỉ cwd — bot có thể chạy từ thư mục khác repo.
                let git_dir_exists = repo_dir().join(".git").exists()
                    || std::path::Path::new(".git").exists();
                let step = commands::admin::update_start(
                    already,
                    supervisor_managed,
                    git_dir_exists,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            "reloadconfig" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text("❌ Chỉ admin bot mới reload được config.".to_string());
                }
                let path = self.config_path.lock().await.clone();
                let step = commands::admin::reloadconfig(&path);
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // /events bật/tắt sự kiện tự động (plugins/commands/events.js).
            "events" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                // Dùng thread_data đã đọc ở đầu hàm, không đọc store lại.
                let data = thread_data.clone().unwrap_or_default();
                let step = commands::admin::events_step(
                    is_group,
                    thread_id,
                    &data,
                    &args,
                    &cfg.prefix,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // /cmd trung tâm lệnh (plugins/commands/cmd.js) — chỉ đọc danh
            // sách (list/folders/info); load/reload/unload bản Rust biên
            // dịch sẵn không hỗ trợ (cmd_step trả câu rõ ràng).
            "cmd" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let step = commands::admin::cmd_step(
                    &args,
                    &cfg.prefix,
                    &cfg.name_bot,
                    "1.0.0",
                    Self::is_admin(&cfg, uid_from),
                    Self::is_support(&cfg, uid_from),
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // Hub anti: action link|undo|spam + on|off; không có args thì
            // vẽ ảnh bảng Bảo vệ nhóm (Canvas anti-panel) theo ảnh mẫu.
            // Args sai (vd `/anti on`) thì handle_anti_hub trả text hướng
            // dẫn ngắn — không hiện ảnh, không hiện menu cũ.
            "anti" => {
                if args.is_empty() {
                    let (name_opt, _avatar_url, avatar_path) =
                        self.requester_profile(uid_from).await;
                    let name = name_opt.unwrap_or_else(|| uid_from.to_string());
                    return self
                        .render_anti_panel(thread_id, uid_from, &name, &avatar_path, &cfg)
                        .await;
                }
                self.handle_anti_hub(thread_id, is_group, uid_from, &args, &cfg)
                    .await
            }
            // /spam — role 2 (plugins/commands/spam.js).
            "spam" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let mention_uids: Vec<String> =
                    ctx.mentions.iter().map(|m| m.uid.clone()).collect();
                let is_running =
                    self.spam_jobs.lock().await.contains_key(thread_id);
                let step = commands::autocmds::spam_plan(
                    &args,
                    &mention_uids,
                    &cfg.prefix,
                    std::path::Path::new("assets/spam"),
                    is_running,
                );
                self.apply_auto_step(thread_id, is_group, step, &cfg).await
            }
            // /spamsticker — role 2 (plugins/commands/spamsticker.js).
            "spamsticker" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let is_running =
                    self.sticker_jobs.lock().await.contains_key(thread_id);
                let pool_info = {
                    let guard = self.sticker_pool.lock().await;
                    guard.as_ref().map(|c| {
                        commands::autocmds::StickerPoolInfo {
                            total: c.stickers.len(),
                            fresh: c.fetched_at.elapsed()
                                < Duration::from_secs(30 * 60),
                            log: c.log.clone(),
                        }
                    })
                };
                let step = commands::autocmds::spamsticker_plan(
                    &args,
                    &cfg.prefix,
                    is_running,
                    pool_info.as_ref(),
                );
                self.apply_auto_step(thread_id, is_group, step, &cfg).await
            }
            // /stk — role 0 (plugins/commands/stk.js → core/stk/command.js).
            "stk" => {
                return self
                    .run_stk(
                        thread_id,
                        is_group,
                        uid_from,
                        ctx.quoted.as_ref(),
                        &args,
                        ctx.msg_id.as_deref(),
                        ctx.cli_msg_id.as_deref(),
                        &ctx.mentions,
                        &cfg,
                        ctx.mentions.first().map(|m| m.uid.as_str()),
                    )
                    .await;
            }
            // /get — lệnh nhóm: `dis` lấy khung Discord mới từ web Dis,
            // `qr` tạo mã QR.
            "get" => {
                return self
                    .run_get(thread_id, is_group, uid_from, &args, &cfg)
                    .await;
            }
            // /delmsg — role 0 (plugins/commands/delmsg.js).
            "delmsg" => {
                let step = commands::eventcmds::delmsg_plan(&ctx);
                self.apply_event_step(thread_id, is_group, step).await
            }
            // /autokick — on/off chỉ admin bot (role 2); add/del/list
            // giữ support (role 1) như trước.
            "autokick" => {
                let first = args.first().map(|s| s.to_lowercase()).unwrap_or_default();
                if (first == "on" || first == "off") && !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                if !Self::is_support(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let step = commands::eventcmds::autokick_plan(&ctx);
                self.apply_event_step(thread_id, is_group, step).await
            }
            // /autodown — on/off chỉ admin bot (role 2); xem status
            // (trần/status/sai cú pháp) vẫn mở cho mọi người như trước.
            "autodown" => {
                let first = args.first().map(|s| s.to_lowercase()).unwrap_or_default();
                if (first == "on" || first == "off") && !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let group_enabled = self.raw_autodown_enabled(thread_id).await;
                // Số liệu thật: config `[autodown]` mà pipeline đang chạy
                // + stats live (tải đang chạy, circuit OPEN) từ state
                // dùng chung với listen.rs — không dùng default nữa.
                let (ad_cfg, ad_stats) = {
                    let state = self.autodown_state.lock().await;
                    (state.config.clone(), state.stats())
                };
                let step = commands::autocmds::autodown_plan(
                    &args,
                    &cfg.prefix,
                    is_group,
                    group_enabled,
                    &ad_cfg,
                    &ad_stats,
                );
                self.apply_auto_step(thread_id, is_group, step, &cfg).await
            }
            // /autosend — on/off (kể cả trần = đảo trạng thái, và mọi
            // action lạ đều đảo trạng thái trong autosend_plan) chỉ admin
            // bot (role 2); status/test giữ support (role 1) như trước.
            "autosend" => {
                let first = args.first().map(|s| s.to_lowercase()).unwrap_or_default();
                let is_toggle = !matches!(
                    first.as_str(),
                    "test" | "thu" | "all" | "status" | "stt"
                );
                if is_toggle && !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                if !Self::is_support(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let state = self.raw_autosend_state(thread_id).await;
                let gifs = self.autosend_gif_urls().await;
                let step = commands::autocmds::autosend_plan(
                    &args,
                    is_group,
                    &state,
                    &gifs,
                    commands::autocmds::vn_now_unix_secs(),
                );
                self.apply_auto_step(thread_id, is_group, step, &cfg).await
            }
            // 6 lệnh game — role 0, cooldown 0 theo JS. Adapter mỏng ở
            // commands::fun tự định tuyến lệnh/tin nhắn thường bên trong
            // (nước đi bằng tin nhắn thường đi qua handle_plain_message).
            "caro" => cmd_reply_to_reply(commands::fun::caro(&ctx).await),
            "noitu" => cmd_reply_to_reply(commands::fun::noitu(&ctx).await),
            "ghepchu" => cmd_reply_to_reply(commands::fun::ghepchu(&ctx).await),
            "sam" => cmd_reply_to_reply(commands::fun::sam(&ctx).await),
            "tlmn" => cmd_reply_to_reply(commands::fun::tlmn(&ctx).await),
            "tt" => cmd_reply_to_reply(commands::fun::tutien(&ctx).await),
            "" => Reply::None,
            // Lệnh không tồn tại — đúng câu JS (`handleCommand.js`:
            // "⚠️ Lệnh không tồn tại!", không kèm hậu tố gợi ý).
            _ => Reply::Text("⚠️ Lệnh không tồn tại!".to_string()),
        }
    }

    /// Điều hướng không cần prefix: số / next / prev / out cho nhạc đang chờ.
    /// Chọn số theo JS `core/music/command.js` (`runMusic` + `sendTrack`):
    /// số là số thứ tự THEO TRANG (badge trên thẻ lưới cũng vẽ theo
    /// trang, 1–8): trang 2 gõ `1` là bài thứ 9 trong danh sách
    /// (`pageOffset + n - 1`), không phải bài thứ 1. Ack
    /// "⏳ Đã nhận lựa chọn..." trước, tải mp3 → convert AAC → gửi
    /// VOICE message rồi mới gửi thẻ now-playing (không gửi file mp3
    /// đính kèm); 1 nhóm chỉ phát 1 bài/lần (`sendingLock`).
    /// `quality` (128/320) chỉ áp dụng khi Pick: ưu tiên quality gõ
    /// kèm lệnh chọn, rồi tới quality lúc tìm kiếm (`pending.quality`).
    pub async fn handle_nav(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
        quality: Option<i64>,
    ) -> Reply {
        let nav = text.trim().to_lowercase();
        let is_number = !nav.is_empty() && nav.chars().all(|c| c.is_ascii_digit());
        let is_word = matches!(nav.as_str(), "next" | "prev" | "previous" | "back" | "out" | "exit" | "close");
        if !is_number && !is_word {
            return Reply::None;
        }
        enum NavAction {
            Pick(music::Track, usize, usize, Option<i64>),
            Page { query: String, tracks: Vec<music::Track>, page: i64 },
            OutOfRange(usize, i64),
            Closed,
        }
        let key = Self::music_pending_key(thread_id, uid_from);
        let nav_action = {
            let mut pending = self.pending_music.lock().await;
            let Some(p) = pending.get_mut(&key) else {
                return Reply::None;
            };
            let per_page = 8usize;
            let total_pages = ((p.tracks.len() + per_page - 1) / per_page).max(1) as i64;
            match parse_args(&[nav.clone()]) {
                MusicAction::Pick(idx) => {
                    // Số theo trang (như JS `pageOffset + n - 1`):
                    // badge trên thẻ lưới vẽ 1..=số bài của trang.
                    let page_offset =
                        ((p.page - 1).max(0) as usize) * per_page;
                    let page_len = p
                        .tracks
                        .len()
                        .saturating_sub(page_offset)
                        .min(per_page);
                    if idx == 0 || idx > page_len {
                        NavAction::OutOfRange(page_len, p.page)
                    } else {
                        let global_idx = page_offset + idx;
                        let track = p.tracks[global_idx - 1].clone();
                        let total = p.tracks.len();
                        let pick_quality = quality.or(p.quality);
                        pending.remove(&key);
                        NavAction::Pick(track, global_idx, total, pick_quality)
                    }
                }
                MusicAction::Next => {
                    if p.page < total_pages {
                        p.page += 1;
                    }
                    NavAction::Page {
                        query: p.query.clone(),
                        tracks: p.tracks.clone(),
                        page: p.page,
                    }
                }
                MusicAction::Prev => {
                    if p.page > 1 {
                        p.page -= 1;
                    }
                    NavAction::Page {
                        query: p.query.clone(),
                        tracks: p.tracks.clone(),
                        page: p.page,
                    }
                }
                MusicAction::Close => {
                    pending.remove(&key);
                    NavAction::Closed
                }
                _ => return Reply::None,
            }
        };
        let cfg = self.effective_config().await;
        match nav_action {
            NavAction::OutOfRange(page_len, page) => {
                Reply::Text(format!(
                    "⚠️ Số thứ tự không hợp lệ (1 - {page_len}) ở trang {page}."
                ))
            }
            NavAction::Closed => Reply::Text("👋 Đã đóng kết quả nhạc.".to_string()),
            NavAction::Page { query, tracks, page } => {
                self.render_music_grid_reply(thread_id, &query, &tracks, page, &cfg.prefix).await
            }
            NavAction::Pick(track, idx, total, pick_quality) => {
                // sendingLock (JS): 1 nhóm chỉ phát 1 bài/lần.
                let lock_key = format!("{thread_id}:scl");
                {
                    let mut sending = self.sending_music.lock().await;
                    if !sending.insert(lock_key.clone()) {
                        return Reply::Text(
                            "Đang phát bài khác, vui lòng chờ hoặc dùng `out`".to_string(),
                        );
                    }
                }
                // Chưa login thì báo lỗi ngay như cũ (không spawn task
                // nền, không giữ khóa) — test pick khi chưa login dựa
                // vào câu này trả đồng bộ từ handle_nav.
                let Some(bot) = self.bot.lock().await.clone() else {
                    self.sending_music.lock().await.remove(&lock_key);
                    commands::metrics::shared_metrics().record_error();
                    return Reply::Text(
                        "❌ Chưa đăng nhập Zalo nên không phát được nhạc.".to_string(),
                    );
                };
                // Pick chạy NỀN: pipeline resolve→tải→convert→upload
                // thường mất 10–40s+, vượt COMMAND_TIMEOUT 25s của đường
                // lệnh (và 90s của đường tin thường khi mạng chậm) nên
                // await tại chỗ gần như luôn chết giữa chừng, voice không
                // bao giờ gửi. Spawn task riêng thì handle_nav trả ngay,
                // không bị drop; task tự gửi voice + thẻ now-playing
                // (hoặc câu lỗi) qua bot khi xong, kèm tag người gọi như
                // listen.rs vẫn làm ở đường đồng bộ.
                // Tên người gọi lấy trước khi spawn (cache-first, tối đa
                // 800ms khi chưa cache) để task nền gắn tag được.
                let caller_name = self.requester_name(uid_from).await;
                let music_slot = Arc::clone(&self.music);
                let prefetch_slot = Arc::clone(&self.scl_prefetch);
                let lock_slot = Arc::clone(&self.sending_music);
                let http = self.http.clone();
                let thread_id_owned = thread_id.to_string();
                let uid_owned = uid_from.to_string();
                let bot_for_panic = Arc::clone(&bot);
                tokio::spawn(async move {
                    // Task trong: chạy pipeline; task ngoài await
                    // JoinHandle để gỡ khóa MỌI đường — kể cả khi
                    // pipeline panic (JoinHandle trả Err) hay bị hủy —
                    // khóa kẹt là nguyên nhân mọi pick sau đều báo
                    // "Đang phát bài khác..." tới khi restart bot.
                    let pick = tokio::spawn(Self::run_scl_pick(
                        bot,
                        http,
                        music_slot,
                        prefetch_slot,
                        thread_id_owned.clone(),
                        is_group,
                        track,
                        idx,
                        total,
                        pick_quality,
                        uid_owned,
                        caller_name,
                    ));
                    let outcome = pick.await;
                    lock_slot.lock().await.remove(&lock_key);
                    if let Err(e) = outcome {
                        if e.is_panic() {
                            println!("[scl-pick] task panic ở nhóm {thread_id_owned}");
                            let _ = bot_for_panic
                                .send_message(
                                    &thread_id_owned,
                                    "❌ Phát nhạc lỗi không xác định, thử lại sau.",
                                    is_group,
                                )
                                .await;
                        }
                    }
                });
                Reply::None
            }
        }
    }

    /// Upload voice thiếu `fileUrl` có đáng thử lại không: upstream
    /// (Zalo-RS `resolve_file_url`) trả đúng câu
    /// "Upload finished without a fileUrl (file_done event never
    /// arrived)" khi server không trả `fileUrl` trong chunk response
    /// và event `file_done` cũng không về trong 120s. Mỗi lần upload
    /// là độc lập nên thử lại 1 lần thường qua được; các lỗi upload
    /// khác (mạng rớt, file lỗi, hết dung lượng...) thì KHÔNG retry.
    ///
    /// GIỮ retry này (quyết 2026-11-30, soát lại sau commit `be4afe5b`):
    /// các fix sau đó chỉ sửa phía CLIENT — zalo-rs `f9d0f71a` (đăng ký
    /// callback `file_done` trước khi POST chunk cuối + stash event về
    /// sớm) và `9039b52c` (upload chunk song song + đăng ký ngay khi
    /// chunk đầu về) — còn lỗi này vẫn xảy ra khi phía SERVER không
    /// phát `file_done` trong 120s VÀ chunk response cũng không có
    /// `fileUrl`; `resolve_file_url` ở zalo-rs pin `9039b52c` vẫn trả
    /// đúng câu lỗi này trong trường hợp đó, và không có code nào
    /// phía bot sửa được server. Prefetch + cache media (mục 10,
    /// head `d097ad3d`) chỉ cache search/resolve/audio/thumb, KHÔNG
    /// chạm bước upload nên không làm retry này thừa. Retry chỉ
    /// chạy đúng 1 lần, đúng 1 câu lỗi này, nên chi phí ~0 khi
    /// upload bình thường; bỏ nó sẽ biến lỗi server thỉnh thoảng
    /// thành lỗi user thấy được sau 120s chờ.
    fn scl_upload_thieu_file_url(e: &str) -> bool {
        e.contains("without a fileUrl") || e.contains("file_done event never arrived")
    }

    /// Chuẩn bị voiceUrl cho 1 bài đã pick: prefetch hit → trả ngay URL
    /// đã upload sẵn (không resolve/tải/convert/upload lại); chưa hit →
    /// đường cũ (resolve → tải mp3 → convert AAC → upload voice, thử lại
    /// 1 lần khi thiếu fileUrl). Tách từ `scl_pick_pipeline` để prefetch
    /// và pick dùng chung 1 đường chuẩn bị; lỗi trả đúng Reply như cũ
    /// (pipeline chỉ việc `return` nó).
    ///
    /// Trả `(url, tu_cache_dia)`: `tu_cache_dia = true` khi URL lấy từ
    /// cache voiceUrl trên đĩa — caller (pipeline) biết để thử lại
    /// đường tươi 1 lần nếu `send_voice` lỗi (URL đĩa có thể đã hết
    /// hạn phía Zalo). `use_disk = false` thì bỏ qua cache đĩa (đường
    /// thử lại sau khi URL đĩa lỗi).
    async fn scl_pick_voice_url(
        bot: &Arc<ZaloBot>,
        http: &reqwest::Client,
        engine: &mut MusicEngine,
        prefetch: &SclPrefetchSlot,
        thread_id: &str,
        is_group: bool,
        track: &music::Track,
        quality: Option<i64>,
        ack_id: Option<i64>,
        use_disk: bool,
    ) -> Result<(String, bool), Reply> {
        // Prefetch hit: voice đã upload sẵn từ lúc search — khỏi
        // resolve/tải/convert/upload, chỉ còn send_voice ở caller.
        if let Some(url) =
            Self::scl_prefetch_take_ready(prefetch, thread_id, &track.id, quality).await
        {
            println!("[scl-pick] prefetch hit id={}", track.id);
            return Ok((url, false));
        }
        // VoiceUrl đã upload từ lần pick/search trước (cache đĩa,
        // sống qua restart bot — xem `scl_voiceurl_cache_lookup`):
        // pick lại cùng bài thì gửi ngay, khỏi resolve/tải/convert/
        // upload. Hết hạn 24h (`SCL_VOICEURL_TTL`) thì coi như chưa có.
        // `use_disk = false` (đường thử lại sau khi URL đĩa lỗi) thì
        // bỏ qua cache đĩa.
        if use_disk {
            if let Some(url) = scl_voiceurl_cache_lookup(
                media::cache::default_cache(),
                &track.id,
                quality,
            ) {
                println!("[scl-pick] voiceurl cache hit id={}", track.id);
                return Ok((url, true));
            }
        }
        // Prefetch đang chạy (Pending) thì CHỜ nó xong thay vì làm
        // lại cùng việc song song (log live 2026-12-05 23:52: pick
        // tải + convert + upload trùng với 3 prefetch, 4 ffmpeg
        // chạy cùng lúc, pick xong sau 26.9s trong khi prefetch
        // xong sau 19.5s). Hết chờ / prefetch lỗi thì rơi xuống
        // đường cũ như chưa prefetch.
        if let Some(url) = Self::scl_prefetch_wait_ready(
            prefetch,
            thread_id,
            &track.id,
            quality,
            SCL_PREFETCH_WAIT_TIMEOUT,
        )
        .await
        {
            println!("[scl-pick] prefetch wait hit id={}", track.id);
            return Ok((url, false));
        }
        let link = track.source_url.clone().unwrap_or_default();
        // Cache audio trên đĩa (mục 10b): chọn lại cùng bài + cùng chất
        // lượng thì khỏi resolve/tải/convert — xem `scl_audio_cache_key`.
        // Trúng cache AAC thì đi thẳng tới bước upload voice.
        let cache = media::cache::default_cache();
        let aac_key = scl_audio_cache_key("aac", &track.id, quality);
        let mp3_key = scl_audio_cache_key("mp3", &track.id, quality);
        let mut mp3_to_clean: Option<PathBuf> = None;
        let aac_path = match aac_key
            .as_ref()
            .and_then(|k| media_cache_copy_to_temp(cache, k, "aac"))
        {
            Some(p) => {
                println!("[scl] audio cache hit aac id={}", track.id);
                p
            }
            None => {
                // Resolve stream URL: engine đã checkout sẵn bởi
                // `run_scl_pick` (giữ khóa `music` xuyên suốt sẽ chặn
                // mọi lệnh nhạc khác toàn bot trong lúc chờ mạng —
                // checkout rồi checkin sau, không giữ lock khi await).
                let stream_url = engine.resolve("scl", track).await;
                if stream_url.is_ok() {
                    Self::scl_progress(bot, ack_id, thread_id, is_group, "⬇️").await;
                }
                // Trúng cache MP3 thì khỏi tải/transcode HLS (tới 90s),
                // chỉ còn convert sang AAC. Cache MP3 còn cứu được cả
                // khi resolve lỗi (link stream xoay/hết hạn) — bài đã
                // tải rồi thì phát lại không cần resolve mới.
                let mut downloaded_fresh = false;
                let downloaded: Result<PathBuf, music::MusicError> = match mp3_key
                    .as_ref()
                    .and_then(|k| media_cache_copy_to_temp(cache, k, "mp3"))
                {
                    Some(p) => {
                        println!("[scl] audio cache hit mp3 id={}", track.id);
                        Ok(p)
                    }
                    None => match stream_url {
                        // Quality đã tách từ lệnh (128/320, mặc định
                        // 128k ở HLS nếu None) — trước đây luôn truyền
                        // None nên `/scl ... 320` không bao giờ có tác dụng.
                        Ok(url) => {
                            let r = music::soundcloud::download_to_file(
                                http, &url, "mp3", &link, quality,
                            )
                            .await
                            .map(PathBuf::from);
                            if r.is_ok() {
                                downloaded_fresh = true;
                                // Ghi MP3 vừa tải vào cache để lần chọn
                                // sau khỏi tải lại (lỗi ghi cache không
                                // chặn đường phát — `store` nuốt lỗi).
                                if let (Ok(p), Some(key)) = (&r, &mp3_key) {
                                    if let Ok(bytes) = std::fs::read(p) {
                                        cache.store(key, &bytes, "audio/mpeg");
                                        println!(
                                            "[scl] audio cache store mp3 id={} {}B",
                                            track.id,
                                            bytes.len()
                                        );
                                    }
                                }
                            }
                            r
                        }
                        Err(e) => Err(e),
                    },
                };
                let mp3_path = match downloaded {
                    Ok(p) => {
                        // Chỉ ghi nhận 1 lần tải nhạc cho /stats (hàng
                        // NHẠC TẢI) khi tải thật từ mạng; trúng cache
                        // MP3 thì không đếm (không tốn băng thông).
                        if downloaded_fresh {
                            commands::metrics::shared_metrics().record_music_download();
                        }
                        p
                    }
                    Err(e) => {
                        Self::scl_progress(bot, ack_id, thread_id, is_group, "❌").await;
                        commands::metrics::shared_metrics().record_error();
                        return Err(Reply::Text(format!(
                            "❌ Không tải được bài \"{title}\": {e}\nLink: {link}",
                            title = track.title,
                        )));
                    }
                };
                Self::scl_progress(bot, ack_id, thread_id, is_group, "🎵").await;
        // Convert MP3 → AAC bằng ffmpeg (blocking, tối đa 180s như JS
        // `processAudio`).
        let mp3_for_convert = mp3_path.clone();
        let converted = tokio::time::timeout(
            Duration::from_secs(180),
            tokio::task::spawn_blocking(move || {
                commands::media::mp3_to_aac(&mp3_for_convert)
            }),
        )
        .await;
        let converted_aac = match converted {
            Ok(Ok(Ok(p))) => {
                // Ghi AAC vừa convert vào cache: lần chọn sau trúng
                // cache AAC thì khỏi cả resolve + tải + convert.
                if let (Some(key), Ok(bytes)) = (&aac_key, std::fs::read(&p)) {
                    cache.store(key, &bytes, "audio/aac");
                    println!(
                        "[scl] audio cache store aac id={} {}B",
                        track.id,
                        bytes.len()
                    );
                }
                p
            }
            Ok(Ok(Err(e))) => {
                schedule_cleanup(mp3_path);
                Self::scl_progress(bot, ack_id, thread_id, is_group, "❌").await;
                commands::metrics::shared_metrics().record_error();
                return Err(Reply::Text(format!(
                    "❌ Không phát được bài \"{title}\": {e}",
                    title = track.title,
                )));
            }
            Ok(Err(e)) => {
                schedule_cleanup(mp3_path);
                Self::scl_progress(bot, ack_id, thread_id, is_group, "❌").await;
                commands::metrics::shared_metrics().record_error();
                return Err(Reply::Text(format!(
                    "❌ Không phát được bài \"{title}\": chuyển AAC lỗi: {e}",
                    title = track.title,
                )));
            }
            Err(_) => {
                schedule_cleanup(mp3_path);
                Self::scl_progress(bot, ack_id, thread_id, is_group, "❌").await;
                commands::metrics::shared_metrics().record_error();
                return Err(Reply::Text(format!(
                    "❌ Không phát được bài \"{title}\": chuyển AAC quá thời gian",
                    title = track.title,
                )));
            }
        };
                mp3_to_clean = Some(mp3_path);
                converted_aac
            }
        };
        if let Some(m) = mp3_to_clean {
            schedule_cleanup(m);
        }
        schedule_cleanup(aac_path.clone());
        Self::scl_progress(bot, ack_id, thread_id, is_group, "📤").await;
        // Upload AAC rồi gửi voice (không gửi file mp3 đính kèm).
        // Server thỉnh thoảng không trả `fileUrl` (chunk không có +
        // event `file_done` không về trong 120s) — lỗi này thử lại
        // 1 lần sau 3s, mỗi lần upload là độc lập nên thường qua
        // được; các lỗi khác báo luôn, không retry.
        // GIỮ retry (soát 2026-11-30): đây là BƯỚC UPLOAD voice,
        // không phải search/resolve/tải/transcode (mấy bước đó đã
        // có cache ở mục 10) — lỗi còn lại là server không phát
        // `file_done` + chunk không có `fileUrl`, upstream pin
        // `9039b52c` vẫn trả câu lỗi này; chỉ 1 lần retry nên
        // không che lỗi khác, không lặp vô hạn.
        let mut lan_thu = 0;
        let voice_url = loop {
            match bot
                .upload_voice_url(&aac_path.to_string_lossy(), thread_id, is_group)
                .await
            {
                Ok(url) => break Ok(url),
                Err(e) => {
                    lan_thu += 1;
                    if lan_thu == 1 && Self::scl_upload_thieu_file_url(&e) {
                        println!(
                            "[scl-pick] upload voice thiếu fileUrl, thử lại lần 2 sau 3s: {e}"
                        );
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    }
                    break Err(e);
                }
            }
        };
        match voice_url {
            Ok(url) => {
                // Ghi voiceUrl vừa upload vào cache đĩa để lần pick
                // sau cùng bài gửi ngay (khỏi upload lại).
                scl_voiceurl_cache_store(
                    media::cache::default_cache(),
                    &track.id,
                    quality,
                    &url,
                );
                Ok((url, false))
            }
            Err(e) => {
                Self::scl_progress(bot, ack_id, thread_id, is_group, "❌").await;
                commands::metrics::shared_metrics().record_error();
                Err(Reply::Text(format!(
                    "❌ Không tải được voice bài \"{title}\": {e}",
                    title = track.title,
                )))
            }
        }
    }


    /// Pipeline phát 1 bài đã chọn: ack → resolve → tải mp3 → convert
    /// AAC → gửi voice → thẻ now-playing (JS `sendTrack` trong
    /// `core/music/command.js`). Voice là kết quả chính; thẻ chỉ trang
    /// trí nên gửi sau voice. Lỗi ở bước nào thì trả đúng câu lỗi đó +
    /// ghi `record_error` (router biết chắc lệnh lỗi — không gọi
    /// `record_command_error` để khỏi đếm trùng với `record_command`
    /// của listen). Hàm thuần (không `&self`): chạy trong task nền
    /// spawn từ `handle_nav` nên không giữ được `&Router`; mọi thứ
    /// cần thiết (bot/http/engine) được truyền vào rõ ràng. Tiến trình
    /// hiện bằng 1 reaction duy nhất đổi mặt trên tin ACK
    /// (🔍→⬇️→🎵→📤→✅/❌, best-effort) thay vì spam thêm tin mới.
    async fn scl_pick_pipeline(
        bot: &Arc<ZaloBot>,
        http: &reqwest::Client,
        engine: &mut MusicEngine,
        prefetch_slot: &SclPrefetchSlot,
        thread_id: &str,
        is_group: bool,
        track: &music::Track,
        idx: usize,
        total: usize,
        quality: Option<i64>,
    ) -> Reply {
        let title_short: String = track.title.chars().take(100).collect();
        // Ack trước khi tải/chuyển đổi (chọn bài có thể mất nhiều giây);
        // giữ lại msg_id để reaction tiến trình bám vào đúng tin này.
        let ack_id = match bot
            .send_message(
                thread_id,
                &format!(
                    "⏳ Đã nhận lựa chọn \"{title_short}\" trên SoundCloud. Bot đang chuẩn bị âm thanh..."
                ),
                is_group,
            )
            .await
        {
            Ok(id) => Some(id),
            Err(e) => {
                println!("[music] gửi ack chọn bài lỗi: {e}");
                None
            }
        };
        Self::scl_progress(bot, ack_id, thread_id, is_group, "🔍").await;
        let (mut voice_url, tu_cache_dia) = match Self::scl_pick_voice_url(
            bot,
            http,
            engine,
            prefetch_slot,
            thread_id,
            is_group,
            track,
            quality,
            ack_id,
            true,
        )
        .await
        {
            Ok((url, from_disk)) => (url, from_disk),
            Err(reply) => return reply,
        };
        // Gửi voice 1 lần; URL lấy từ đĩa có thể đã hết hạn phía Zalo
        // nên gửi lỗi thì chạy lại đường tươi 1 lần (bỏ qua cache đĩa)
        // thay vì báo lỗi ngay — đường tươi trúng cache AAC nên chỉ tốn
        // bước upload lại.
        let mut send_err = bot
            .send_voice(thread_id, &voice_url, None, is_group)
            .await
            .err();
        if send_err.is_some() && tu_cache_dia {
            println!(
                "[scl-pick] send_voice bằng URL đĩa lỗi id={}, chạy lại đường tươi",
                track.id
            );
            match Self::scl_pick_voice_url(
                bot,
                http,
                engine,
                prefetch_slot,
                thread_id,
                is_group,
                track,
                quality,
                ack_id,
                false,
            )
            .await
            {
                Ok((fresh_url, _)) => {
                    voice_url = fresh_url;
                    send_err = bot
                        .send_voice(thread_id, &voice_url, None, is_group)
                        .await
                        .err();
                }
                Err(reply) => return reply,
            }
        }
        if let Some(e) = send_err {
            Self::scl_progress(bot, ack_id, thread_id, is_group, "❌").await;
            commands::metrics::shared_metrics().record_error();
            return Reply::Text(format!(
                "❌ Không gửi được voice bài \"{title}\": {e}",
                title = track.title,
            ));
        }
        // Voice đã tới tay — đánh dấu xong ngay trước khi render
        // thẻ (render có thể chậm, không để user chờ mới thấy ✅).
        Self::scl_progress(bot, ack_id, thread_id, is_group, "✅").await;
        // Thẻ now-playing SAU voice; render lỗi thì trả text. Ảnh bìa
        // tải trước khi render — lỗi/timeout thì bỏ qua, renderer tự
        // vẽ cover fallback; lỗi ảnh không được làm hỏng voice đã gửi.
        let thumb_path = match &track.thumbnail {
            Some(url) => download_thumbnail(http, url).await,
            None => None,
        };
        let card_text = format!(
            "{}\n({}/{})",
            now_playing_card(track),
            idx,
            total
        );
        // /style: như lưới nhạc ở trên — nhét "flat": true khi nhóm chọn
        // mẫu 7; cây Flat hiện chưa có renderer flat cho "music-nowplaying"
        // (render_now_playing không đọc flat_enabled) nên token này hôm
        // nay chưa đổi hình.
        let mut spec = commands::stylecmd::with_flat_for_group(
            serde_json::json!({
                "type": "music-nowplaying",
                "title": track.title,
                "artist": track.artist,
                "duration": music::models::format_duration(track.duration),
                "source": "SoundCloud",
            }),
            thread_id,
        );
        // Hàng stats nhỏ trên thẻ (mẫu NDQ music-canvas): chỉ nhét stat
        // nào API có số (> 0) — renderer nối bằng " • ", thiếu thì ẩn.
        if track.plays > 0 {
            spec["plays"] = serde_json::json!(format!(
                "{} lượt nghe",
                format_plays_short(track.plays)
            ));
        }
        if track.likes > 0 {
            spec["likes"] = serde_json::json!(format!(
                "{} thích",
                format_plays_short(track.likes)
            ));
        }
        if let Some(thumb) = &thumb_path {
            spec["thumbnailPath"] = serde_json::json!(thumb.to_string_lossy());
        }
        // Render thẻ now-playing trên thread blocking (decode ảnh nền +
        // resize + encode PNG là việc CPU nặng): render đồng bộ ở đây
        // sẽ chặn thread async, làm chậm mọi lệnh khác đang chờ.
        // Đo thời gian vẽ (xem `note_render_ms`).
        let spec_for_render = spec.clone();
        let render_kind = spec
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let render_started = Instant::now();
        let rendered =
            tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec_for_render)).await;
        commands::metrics::note_render_ms(
            &render_kind,
            render_started.elapsed().as_millis() as u64,
        );
        match rendered {
            Ok(Ok(jpg)) => {
                let path = std::env::temp_dir().join(format!(
                    "nowplaying-{thread_id}-{}.jpg",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &jpg) {
                    Ok(()) => {
                        schedule_cleanup(path.clone());
                        if let Some(thumb) = thumb_path {
                            schedule_cleanup(thumb);
                        }
                        Reply::Attachment {
                            text: card_text,
                            file: path,
                        }
                    }
                    Err(_) => Reply::StyledText {
                        text: card_text,
                        mentions: vec![],
                    },
                }
            }
            Ok(Err(_)) => Reply::StyledText {
                text: card_text,
                mentions: vec![],
            },
            Err(_) => Reply::StyledText {
                text: card_text,
                mentions: vec![],
            },
        }
    }

    /// Chạy pipeline pick nhạc trong task nền (spawn từ `handle_nav`):
    /// checkout engine, chạy pipeline, checkin engine, gắn tag người
    /// gọi rồi tự gửi Reply cuối qua bot. Không trả Reply về cho
    /// dispatcher nữa — dispatcher đã trả `Reply::None` ngay lúc spawn
    /// nên không còn bị `COMMAND_TIMEOUT` 25s drop giữa chừng.
    async fn run_scl_pick(
        bot: Arc<ZaloBot>,
        http: reqwest::Client,
        music_slot: Arc<Mutex<MusicEngine>>,
        prefetch_slot: SclPrefetchSlot,
        thread_id: String,
        is_group: bool,
        track: music::Track,
        idx: usize,
        total: usize,
        quality: Option<i64>,
        uid_from: String,
        caller_name: String,
    ) {
        let mut engine = {
            let mut guard = music_slot.lock().await;
            std::mem::replace(&mut *guard, MusicEngine::new(vec![]))
        };
        let started = Instant::now();
        let reply = Self::scl_pick_pipeline(
            &bot,
            &http,
            &mut engine,
            &prefetch_slot,
            &thread_id,
            is_group,
            &track,
            idx,
            total,
            quality,
        )
        .await;
        let reply = Self::tag_scl_reply(reply, &uid_from, &caller_name);
        // Checkin engine trước khi gửi reply cuối (gửi có thể mất vài
        // giây do upload ảnh; không giữ engine trong lúc đó). Pipeline
        // luôn trả Reply nên checkin chạy mọi đường; chỉ panic thật mới
        // thoát sớm — khi đó slot giữ engine rỗng, vẫn chạy được, chỉ
        // mất cache resolve như `checkout_music` đã ghi chú.
        *music_slot.lock().await = engine;
        println!(
            "[scl-pick] nhóm {thread_id} xong sau {}ms",
            started.elapsed().as_millis()
        );
        Self::send_scl_reply(&bot, &thread_id, is_group, reply).await;
    }


    /// Reaction tiến trình trên tin ACK (best-effort, lỗi thì thôi):
    /// Zalo chỉ cho 1 reaction/tin nên mặt reaction ĐỔI theo bước, tin
    /// ACK giữ nguyên 1 tin, không spam thêm. `cli_msg_id` luôn "0"
    /// vì `send_message_track` chưa nhận được clientId thật từ
    /// upstream — nếu Zalo đòi cli id thật thì reaction lặng lẽ không
    /// hiện, voice + thẻ vẫn gửi bình thường.
    async fn scl_progress(
        bot: &ZaloBot,
        ack_id: Option<i64>,
        thread_id: &str,
        is_group: bool,
        icon: &str,
    ) {
        if let Some(id) = ack_id {
            let _ = bot
                .add_reaction(icon, &id.to_string(), "0", thread_id, is_group)
                .await;
        }
    }

    /// Gửi Reply cuối của pipeline pick nền qua bot (thay cho listen.rs
    /// gửi hộ ở đường đồng bộ). Chỉ các variant pipeline có thể trả mới
    /// được gửi; `Voice`/`None` không xảy ra ở đây.
    async fn send_scl_reply(bot: &ZaloBot, thread_id: &str, is_group: bool, reply: Reply) {
        match reply {
            Reply::Text(t) => {
                let _ = bot.send_message(thread_id, &t, is_group).await;
            }
            Reply::TextWithMentions { text, mentions } => {
                let _ = bot
                    .send_message_with_mentions(thread_id, &text, &mentions, is_group)
                    .await;
            }
            Reply::Attachment { text, file } => {
                // Text trước, file sau. Video (mp4/mov/webm) → tin nhắn
                // VIDEO inline thay vì file đính kèm .mp4 (live
                // 2026-12-05: /vdgirl đến dạng file); ảnh tĩnh → file
                // ORIGINAL như cũ.
                let _ = bot.send_message(thread_id, &text, is_group).await;
                let p = file.to_string_lossy();
                if zalo::is_video_file(&file) {
                    let _ = bot
                        .send_media_file_track(thread_id, &p, "", &[], is_group, None)
                        .await;
                } else {
                    let _ = bot
                        .send_file_original(thread_id, &p, is_group)
                        .await;
                }
            }
            Reply::AttachmentWithMentions { text, file, mentions } => {
                // Text (mention thật) trước, file sau. Video → VIDEO
                // inline (mention đã gửi kèm text, file gửi không
                // mention); ảnh tĩnh → file ORIGINAL như cũ.
                let _ = bot
                    .send_message_with_mentions(thread_id, &text, &mentions, is_group)
                    .await;
                let p = file.to_string_lossy();
                if zalo::is_video_file(&file) {
                    let _ = bot
                        .send_media_file_track(thread_id, &p, "", &[], is_group, None)
                        .await;
                } else {
                    let _ = bot
                        .send_file_original(thread_id, &p, is_group)
                        .await;
                }
            }
            Reply::AttachmentWithFollowupText {
                text,
                file,
                mentions,
                followup,
                followup_mentions,
            } => {
                // Đường nền không dùng variant này (chỉ /game entry qua
                // listen.rs); phòng khi có: text trước, file ORIGINAL
                // sau, rồi tin followup (link web game) cuối cùng.
                let _ = bot
                    .send_message_with_mentions(thread_id, &text, &mentions, is_group)
                    .await;
                let _ = bot
                    .send_file_original(thread_id, &file.to_string_lossy(), is_group)
                    .await;
                let _ = bot
                    .send_message_with_mentions(thread_id, &followup, &followup_mentions, is_group)
                    .await;
            }
            Reply::AttachmentWithFollowupAttachment {
                text,
                file,
                mentions,
                followup_text,
                followup_file,
                followup_mentions,
            } => {
                // Đường nền không dùng variant này (chỉ bare prefix qua
                // listen.rs); phòng khi có: stk trước, thẻ hướng dẫn
                // (text + file ORIGINAL) sau.
                let _ = bot
                    .send_message_with_mentions(thread_id, &text, &mentions, is_group)
                    .await;
                let _ = bot
                    .send_file_original(thread_id, &file.to_string_lossy(), is_group)
                    .await;
                let _ = bot
                    .send_message_with_mentions(thread_id, &followup_text, &followup_mentions, is_group)
                    .await;
                let _ = bot
                    .send_file_original(thread_id, &followup_file.to_string_lossy(), is_group)
                    .await;
            }
            Reply::Attachments { text, files, mentions } => {
                // Text (mention thật) trước, từng file sau định tuyến
                // theo loại: ảnh tĩnh → ORIGINAL, GIF → send_gif,
                // video/audio → media track.
                let _ = bot
                    .send_message_with_mentions(thread_id, &text, &mentions, is_group)
                    .await;
                for file in &files {
                    let p = file.to_string_lossy();
                    match zalo::media_send_kind(file) {
                        zalo::MediaSendKind::StaticImage => {
                            let _ = bot.send_file_original(thread_id, &p, is_group).await;
                        }
                        zalo::MediaSendKind::Gif => {
                            let _ = bot.send_gif(thread_id, &p, "", is_group).await;
                        }
                        zalo::MediaSendKind::Media => {
                            let _ = bot
                                .send_media_file_track(thread_id, &p, "", &[], is_group, None)
                                .await;
                        }
                    }
                }
            }
            Reply::AttachmentRecall { text, file, .. }
            | Reply::AttachmentWithMentionsRecall { text, file, .. } => {
                // Đường nền không hẹn thu hồi (recall sống ở listen.rs)
                // nên gửi như ảnh thường — thẻ now-playing không dùng
                // các variant này. Text trước, file ORIGINAL sau.
                let _ = bot.send_message(thread_id, &text, is_group).await;
                let _ = bot
                    .send_file_original(thread_id, &file.to_string_lossy(), is_group)
                    .await;
            }
            Reply::StyledText { text, .. } => {
                let _ = bot.send_message(thread_id, &text, is_group).await;
            }
            Reply::Voice { .. } | Reply::None => {}
        }
    }

    /// Gắn tag người gọi vào Reply cuối của pipeline nền — tương đương
    /// `tag_caller_reply` của listen.rs ở đường đồng bộ (listen gắn tag
    /// trước khi gửi; đường nền tự gửi nên phải tự gắn): "@Tên" +
    /// "JOHNTRAN" + mention thật ở đầu. Pipeline chỉ trả Text /
    /// Attachment / StyledText (chưa có mention) nên chủ yếu là
    /// prepend; variant đã có mention thì dời span cũ theo.
    fn tag_scl_reply(reply: Reply, uid_from: &str, display_name: &str) -> Reply {
        let name = if display_name.trim().is_empty() {
            uid_from
        } else {
            display_name.trim()
        };
        let tag = format!("@{name}");
        let tag_len = tag.encode_utf16().count() as i64;
        let mk_caller = || SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag_len,
        };
        // Prepend "@Tên\nJOHNTRAN\n" + dời mention cũ (đơn vị UTF-16).
        let prepend = |text: String, mut mentions: Vec<SendMention>| -> (String, Vec<SendMention>) {
            if mentions.iter().any(|m| m.uid == uid_from) {
                // Đã mention người gọi rồi — chỉ đảm bảo có JOHNTRAN
                // dưới dòng tag của chính người gọi.
                if text.starts_with(&tag) {
                    return (insert_johntran_under_tag(&text), mentions);
                }
                return (text, mentions);
            }
            if text.starts_with(&tag) {
                // Text đã có "@Tên" ở đầu nhưng thiếu mention thật —
                // chỉ thêm mention đúng span, không prepend nữa.
                mentions.insert(0, mk_caller());
                return (insert_johntran_under_tag(&text), mentions);
            }
            let shift = tag_len + 10; // "@Tên" + "\nJOHNTRAN\n"
            for m in mentions.iter_mut() {
                m.pos += shift;
            }
            mentions.insert(0, mk_caller());
            (
                insert_johntran_under_tag(&format!("{tag}\n{text}")),
                mentions,
            )
        };
        match reply {
            Reply::None => Reply::None,
            Reply::Text(t) => {
                let (text, mentions) = prepend(t, vec![]);
                Reply::TextWithMentions { text, mentions }
            }
            Reply::TextWithMentions { text, mentions } => {
                let (text, mentions) = prepend(text, mentions);
                Reply::TextWithMentions { text, mentions }
            }
            Reply::Attachment { text, file } => {
                let (text, mentions) = prepend(text, vec![]);
                Reply::AttachmentWithMentions { text, file, mentions }
            }
            Reply::AttachmentWithMentions { text, file, mentions } => {
                let (text, mentions) = prepend(text, mentions);
                Reply::AttachmentWithMentions { text, file, mentions }
            }
            Reply::Attachments { text, files, mentions } => {
                let (text, mentions) = prepend(text, mentions);
                Reply::Attachments { text, files, mentions }
            }
            Reply::AttachmentRecall { text, file, recall_secs } => {
                let (text, mentions) = prepend(text, vec![]);
                Reply::AttachmentWithMentionsRecall { text, file, mentions, recall_secs }
            }
            Reply::AttachmentWithMentionsRecall { text, file, mentions, recall_secs } => {
                let (text, mentions) = prepend(text, mentions);
                Reply::AttachmentWithMentionsRecall { text, file, mentions, recall_secs }
            }
            Reply::AttachmentWithFollowupText {
                text,
                file,
                mentions,
                followup,
                followup_mentions,
            } => {
                // Huy hiệu chỉ gắn lên caption card; tin link giữ nguyên.
                let (text, mentions) = prepend(text, mentions);
                Reply::AttachmentWithFollowupText { text, file, mentions, followup, followup_mentions }
            }
            Reply::AttachmentWithFollowupAttachment {
                text,
                file,
                mentions,
                followup_text,
                followup_file,
                followup_mentions,
            } => {
                // Bare prefix: tag gắn lên CẢ caption stk lẫn thẻ hướng
                // dẫn (khác tin link game chỉ gắn caption card).
                let (text, mentions) = prepend(text, mentions);
                let (followup_text, followup_mentions) =
                    prepend(followup_text, followup_mentions);
                Reply::AttachmentWithFollowupAttachment {
                    text,
                    file,
                    mentions,
                    followup_text,
                    followup_file,
                    followup_mentions,
                }
            }
            Reply::Voice { text, file, mentions } => {
                let (text, mentions) = prepend(text, mentions);
                Reply::Voice { text, file, mentions }
            }
            Reply::StyledText { text, mentions } => {
                // Đường nền gửi text thường nên đổi sang TextWithMentions
                // (giữ tag), không giữ variant styled của listen.
                let (text, mentions) = prepend(text, mentions);
                Reply::TextWithMentions { text, mentions }
            }
        }
    }

    // =======================================================================
    // Rank/EXP — port plugins/events/rank.js (sự kiện tự động, không phải
    // lệnh gõ). JS cộng EXP cho mỗi tin thường trong nhóm khi `event_rank`
    // bật; toggle `/events rank on|off` đã có từ trước, nhưng Rust chưa
    // hề cộng EXP — đây là phần còn sót duy nhất bên JS.
    // =======================================================================

    /// EXP cần để lên level tiếp theo — `expForLevel` của rank.js:
    /// `round(100 * level^1.4)`.
    fn exp_for_level(level: i64) -> i64 {
        let level = level.max(1) as f64;
        (100.0 * level.powf(1.4)).round() as i64
    }

    /// EXP cộng cho 1 tin — rank.js: `min(round(5 + len*0.5), 30)`,
    /// `len` là độ dài UTF-16 của nội dung đã trim (như `String.length`).
    fn rank_gain(len_utf16: usize) -> i64 {
        ((5.0 + len_utf16 as f64 * 0.5).round() as i64).min(30)
    }

    /// Trạng thái sau khi cộng EXP — đúng 1 lần lên level mỗi tin như JS
    /// (khối `if`, không vòng lặp): đủ ngưỡng thì level+1, EXP dư giữ lại.
    /// Trả (level_mới, exp_mới, có_lên_level).
    fn rank_next_state(level: i64, xp: i64, gained: i64) -> (i64, i64, bool) {
        let exp = xp + gained;
        let need = Self::exp_for_level(level);
        if exp >= need {
            (level + 1, exp - need, true)
        } else {
            (level, exp, false)
        }
    }

    /// Đọc số từ JSON thô của thread — dữ liệu cũ do JS ghi là số JSON
    /// (i64 hoặc f64 đều nhận); thiếu/không phải số → 0.
    fn raw_i64(value: Option<&serde_json::Value>) -> i64 {
        match value {
            Some(serde_json::Value::Number(n)) => n
                .as_i64()
                .or_else(|| n.as_f64().map(|f| f as i64))
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// Hằng call-site chọn palette thẻ rank (xem `RankPalette` trong
    /// canvas/menu_style.rs): Cyan mặc định live; đổi thành
    /// `RankPalette::Orange` để live dùng biến thể cam của mẫu 1 — cùng
    /// 1 bố cục, chỉ đổi màu accent. Chưa nối vào /style hay cờ nhóm
    /// (GroupStyle chỉ có menu_style/tb_style, không có cơ chế chọn
    /// palette sẵn sạch) — đổi 1 hằng này là đổi cả 2 đường render.
    const RANK_CARD_PALETTE: canvas::menu_style::RankPalette =
        canvas::menu_style::RankPalette::Cyan;

    /// Spec thẻ rank / level-up — mẫu 1 (discord-card-canvas): avatar +
    /// viền accent, tên màu accent, số LVL/RANK lớn, thanh XP. Nội dung
    /// giữ đúng dữ liệu rank.js cũ (level mới + EXP hiện tại/ngưỡng);
    /// thêm hạng trong nhóm + avatar người lên level ("" = monogram).
    fn rank_levelup_spec(
        name: &str,
        new_level: i64,
        new_xp: i64,
        rank: i64,
        avatar_path: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "type": "rank-card",
            "name": name,
            "level": new_level,
            "xp": new_xp,
            "xpNeeded": Self::exp_for_level(new_level),
            "rank": rank,
            "avatarPath": avatar_path,
            "levelUp": true,
            "palette": Self::RANK_CARD_PALETTE.as_spec_str(),
        })
    }

    /// Vị trí xếp hạng trong nhóm theo (level, xp): 1 + số người có
    /// level cao hơn, hoặc cùng level nhưng xp cao hơn. Tính trên JSON
    /// thô đã đọc (`rankLv_`/`rankXp_`), dùng level/xp MỚI của người
    /// vừa lên level cho chính mình.
    fn rank_position(raw: &serde_json::Value, uid: &str, level: i64, xp: i64) -> i64 {
        let Some(obj) = raw.as_object() else {
            return 1;
        };
        let mut ahead = 0i64;
        for (k, v) in obj {
            let Some(other_uid) = k.strip_prefix("rankLv_") else {
                continue;
            };
            if other_uid == uid {
                continue;
            }
            let other_lv = Self::raw_i64(Some(v)).max(1);
            let other_xp =
                Self::raw_i64(raw.get(format!("rankXp_{other_uid}").as_str())).max(0);
            if other_lv > level || (other_lv == level && other_xp > xp) {
                ahead += 1;
            }
        }
        ahead + 1
    }

    /// Gửi thẻ level-up (chạy nền, không chặn đường tin thường).
    /// Caption = tag @tên + JOHNTRAN như mọi câu bot gửi; lỗi render/ghi
    /// file thì gửi text thay thế để người dùng vẫn biết mình lên level.
    async fn send_rank_levelup(
        bot: std::sync::Arc<ZaloBot>,
        thread_id: String,
        uid: String,
        name: String,
        new_level: i64,
        new_xp: i64,
        rank: i64,
        avatar_path: String,
    ) {
        let (header, mention) = Self::direct_tag_header(&name, &uid);
        let caption = format!("{header}🎉 Chúc mừng bạn đã lên level {new_level}!");
        let mentions = vec![mention];
        let spec = Self::rank_levelup_spec(&name, new_level, new_xp, rank, &avatar_path);
        // Thẻ level-up gửi ở task nền (không nằm trong task lệnh nên
        // đồng hồ render không cộng vào lệnh nào — chỉ ghi aggregate
        // theo loại thẻ, xem `note_render_ms`).
        let render_started = Instant::now();
        // perf3: JPEG thay PNG Best — thẻ rank tổng encode+upload thắng
        // ở cả 2 mức upload đã đo (như menu 750x527: 403ms vs 718ms
        // @4.7ms/KB, 1110ms vs 1764ms @13.3ms/KB), cùng q88 như mọi
        // thẻ JPEG khác (gửi ở task nền nên không chặn lệnh).
        let rendered_jpg = canvas::render_jpeg(&spec);
        commands::metrics::note_render_ms("rank-card", render_started.elapsed().as_millis() as u64);
        match rendered_jpg {
            Ok(jpg) => {
                let path = std::env::temp_dir().join(format!(
                    "rank-levelup-{thread_id}-{}.jpg",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &jpg) {
                    Ok(()) => {
                        schedule_cleanup(path.clone());
                        // Text (mention thật) gửi TRƯỚC, file ORIGINAL sau.
                        if let Err(e) = bot
                            .send_message_with_mentions(&thread_id, &caption, &mentions, true)
                            .await
                        {
                            println!("[rank] gửi text level-up lỗi: {e}");
                        }
                        if let Err(e) = bot
                            .send_file_original(&thread_id, &path.to_string_lossy(), true)
                            .await
                        {
                            println!("[rank] gửi thẻ level-up lỗi: {e}");
                        }
                    }
                    Err(e) => {
                        println!("[rank] ghi thẻ level-up lỗi: {e}");
                        let _ = bot
                            .send_message_with_mentions(&thread_id, &caption, &mentions, true)
                            .await;
                    }
                }
            }
            Err(e) => {
                println!("[rank] vẽ thẻ level-up lỗi: {e}");
                let _ = bot
                    .send_message_with_mentions(&thread_id, &caption, &mentions, true)
                    .await;
            }
        }
    }

    /// Cộng EXP cho 1 tin thường — port `plugins/events/rank.js`.
    /// Điều kiện y hệt JS: nhóm bật `event_rank`, nội dung đã trim ≥3
    /// ký tự (độ dài UTF-16), không bắt đầu bằng prefix nhóm, không phải
    /// tin của chính acc bot, mỗi người 30s mới được cộng 1 lần.
    /// Lưu đúng key JS (`rankExp_<uid>` / `rankLv_<uid>` / `rankXp_<uid>`)
    /// để dữ liệu rank cũ của nhóm dùng tiếp được.
    /// Side effect — không đổi reply; lên level thì thẻ rank gửi nền.
    /// Mọi lỗi đều nuốt lặng để không bao giờ làm hỏng đường tin thường.
    async fn rank_award(&self, thread_id: &str, uid_from: &str, text: &str, prefix: &str) {
        let content = text.trim();
        if content.is_empty() {
            return;
        }
        let len_utf16 = content.encode_utf16().count();
        if len_utf16 < 3 {
            return;
        }
        if !prefix.is_empty() && content.starts_with(prefix) {
            return;
        }
        if uid_from.is_empty() {
            return;
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            return;
        };
        if uid_from == bot.uid {
            return;
        }
        let raw = self.raw_thread_json(thread_id).await;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let exp_key = format!("rankExp_{uid_from}");
        let last = Self::raw_i64(raw.get(exp_key.as_str()));
        if now_ms - last < 30_000 {
            return;
        }
        let lv_key = format!("rankLv_{uid_from}");
        let xp_key = format!("rankXp_{uid_from}");
        let level = Self::raw_i64(raw.get(lv_key.as_str())).max(1);
        let xp = Self::raw_i64(raw.get(xp_key.as_str())).max(0);
        let gained = Self::rank_gain(len_utf16);
        let (new_level, new_xp, leveled_up) = Self::rank_next_state(level, xp, gained);
        let mut keys: Vec<(&str, serde_json::Value)> = vec![
            (exp_key.as_str(), serde_json::json!(now_ms)),
            (xp_key.as_str(), serde_json::json!(new_xp)),
        ];
        if leveled_up {
            keys.push((lv_key.as_str(), serde_json::json!(new_level)));
        }
        if let Err(e) = self.set_raw_thread_keys(thread_id, &keys).await {
            println!("[rank] ghi EXP lỗi: {e}");
            return;
        }
        if leveled_up {
            // Lên level là dữ liệu quan trọng (mục 9): ghi đĩa ngay thay
            // vì đợi chu kỳ debounce — best-effort, lỗi thì flusher nền
            // ghi lại kỳ sau.
            if let Err(e) = self.thread_store.store.flush().await {
                println!("[rank] flush sau khi lên level lỗi: {e}");
            }
            // Avatar lấy qua requester_profile (cache 15 phút; hàm này
            // đã gọi sẵn ở nhánh này từ trước — không thêm round-trip
            // mới; trống → thẻ rank vẽ monogram).
            let (name_opt, _, avatar_path) = self.requester_profile(uid_from).await;
            let mut name = name_opt.unwrap_or_default();
            if !Self::usable_display_name(&name) {
                name = self.requester_name(uid_from).await;
            }
            let rank = Self::rank_position(&raw, uid_from, new_level, new_xp);
            let thread_id = thread_id.to_string();
            let uid = uid_from.to_string();
            tokio::spawn(Self::send_rank_levelup(
                bot, thread_id, uid, name, new_level, new_xp, rank, avatar_path,
            ));
        }
    }

    /// Tin nhắn thường (không prefix) cho game: số ô Caro, cụm Nối Từ,
    /// mã lá bài Sâm/Tiến Lên... — gọi SAU handle_nav (nhạc đang chờ
    /// ưu tiên số/next/prev/out) và CHỈ khi đang có ván game active
    /// trong nhóm (xem active_game_for_message). Không phải nước đi
    /// thì trả Reply::None — tin chat thường không bị trả lời bậy.
    /// Không áp dụng chống spam lệnh / lệnh tắt trong nhóm ở đường này
    /// (như handleEvent game của JS); bật/tắt game theo nhóm là cờ
    /// riêng trong ThreadData (chưa có field — adapter trả câu báo).
    /// Wrapper timeout cho đường tin thường (xem PLAIN_TIMEOUT): pick
    /// nhạc hợp lệ có thể convert tới 90s; quá thì trả câu quá giờ để
    /// worker nhóm được giải phóng thay vì kẹt vô hạn.
    pub async fn handle_plain_message(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
        event_fields: &commands::EventFields,
    ) -> Reply {
        let reply = match tokio::time::timeout(
            PLAIN_TIMEOUT,
            self.handle_plain_message_inner(thread_id, is_group, uid_from, text, event_fields),
        )
        .await
        {
            Ok(reply) => reply,
            Err(_) => Reply::Text(
                "⏱️ Tin này xử lý quá 90 giây nên bot đã dừng chờ để không nghẽn các tin khác. Thử lại sau ít phút.".to_string(),
            ),
        };
        reply
    }

    async fn handle_plain_message_inner(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
        event_fields: &commands::EventFields,
    ) -> Reply {
        // Đo latency riêng đường tin thường (log khi > 1s).
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            "plain",
            thread_id,
            slow_sender,
            slow_group,
            commands::syscmds::log_snippet(text),
        );
        // Tin chỉ có đúng chữ `prefix` (không phân biệt hoa/thường,
        // KHÔNG cần dấu prefix): báo prefix hiện tại của nhóm. Đây là
        // lệnh "khám phá" cho người không biết prefix là gì nên PHẢI
        // lọt cả khi nhóm đang OFF (nhóm OFF mà không biết prefix thì
        // không ai bật lại được) — đặt TRƯỚC chốt bật/tắt bên dưới.
        // Chỉ khớp khi tin trim xong đúng 1 từ `prefix`.
        if text.trim().eq_ignore_ascii_case("prefix") {
            let data = self.thread_store.get_data(thread_id).await.ok();
            let prefix = match data.and_then(|d| d.prefix).filter(|p| !p.is_empty()) {
                Some(p) => p,
                None => self.effective_config().await.prefix.clone(),
            };
            return self.prefix_info_reply(thread_id, &prefix).await;
        }
        // Chốt bật/tắt bot (JS: nhóm mặc định TẮT): nhóm chưa bật thì tin
        // thường không chạy điều hướng nhạc / nước đi game — im lặng.
        // (JSON store cache cả file trong RAM nên get_data ở đây rẻ sau
        // lần đọc đầu; Supabase thì 1 GET như đường lệnh vẫn làm.)
        if is_group {
            let data = self.thread_store.get_data(thread_id).await.ok();
            let enabled = data
                .as_ref()
                .and_then(|d| d.bot_enabled)
                .unwrap_or(false);
            if !enabled {
                return Reply::None;
            }
            // Rank/EXP (plugins/events/rank.js): tin thường đủ dài trong
            // nhóm bật event_rank được cộng EXP; lên level thì thẻ rank
            // gửi nền. Side effect — không đổi reply; chạy trước AFK /
            // game / nav để cả nước đi game cũng được cộng EXP như JS
            // (chỉ lệnh mới bị trừ).
            if data
                .as_ref()
                .and_then(|d| d.event_rank)
                .unwrap_or(false)
            {
                let prefix = match data
                    .as_ref()
                    .and_then(|d| d.prefix.clone())
                    .filter(|p| !p.is_empty())
                {
                    Some(p) => p,
                    None => self.effective_config().await.prefix.clone(),
                };
                self.rank_award(thread_id, uid_from, text, &prefix).await;
            }
            // AFK (/afk): admin nhắn lại tin thường → gỡ AFK + thẻ "đã
            // quay lại"; ai tag admin đang AFK → thẻ báo AFK (tên + lý
            // do + thời gian). Chỉ chạy khi bot đang BẬT (chốt trên).
            // Tag chỉ bắt được khi Zalo gửi kèm mentions (xem newcmds).
            if let Some(mut d) = data {
                if commands::newcmds::afk_is_sender(&d, uid_from) {
                    let st = d.afk.clone();
                    commands::newcmds::afk_clear(&mut d);
                    let _ = self.thread_store.set_data(thread_id, &d).await;
                    let spec = commands::newcmds::afk_card_spec(st.as_ref(), "back");
                    let reply =
                        render_card_or_fallback(thread_id, &spec, "Bạn đã quay lại.".to_string()).await;
                    // Đường tin thường không qua lớp gắn tag trung tâm của
                    // listen.rs (chỉ đường lệnh mới có) nên tag ngay đây.
                    let (name_opt, _, _) = self.requester_profile(uid_from).await;
                    return tag_reply_with_sender(
                        reply,
                        uid_from,
                        &name_opt.unwrap_or_default(),
                    );
                }
                if let Some(st) =
                    commands::newcmds::afk_mentioned(&d, &event_fields.mentions)
                {
                    let spec = commands::newcmds::afk_card_spec(Some(st), "notify");
                    let reply =
                        render_card_or_fallback(thread_id, &spec, "Admin đang AFK.".to_string()).await;
                    let (name_opt, _, _) = self.requester_profile(uid_from).await;
                    return tag_reply_with_sender(
                        reply,
                        uid_from,
                        &name_opt.unwrap_or_default(),
                    );
                }
            }
        }
        timer.mark_gate();
        // 1) Điều hướng nhạc không prefix — giữ nguyên hành vi cũ.
        let nav = self.handle_nav(thread_id, is_group, uid_from, text, None).await;
        if !matches!(nav, Reply::None) {
            timer.stage("nav");
            return nav;
        }
        timer.stage("nav-none");
        // 1b) Lệnh stk không prefix ("stk", "stk dis 12",
        // "stk dis muc 1") — chạy y như /stk. Token đầu phải đúng
        // là "stk" (không phân biệt hoa/thường).
        if let Some(stk_args) = Self::bare_stk_args(text) {
            let cfg = self.effective_config().await;
            return self
                .run_stk(
                    thread_id,
                    is_group,
                    uid_from,
                    event_fields.quoted.as_ref(),
                    &stk_args,
                    event_fields.msg_id.as_deref(),
                    event_fields.cli_msg_id.as_deref(),
                    &event_fields.mentions,
                    &cfg,
                    event_fields.mentions.first().map(|m| m.uid.as_str()),
                )
                .await;
        }
        // 2) Nước đi game bằng tin nhắn thường.
        let Some(game) = Self::active_game_for_message(thread_id, uid_from, text) else {
            return Reply::None;
        };
        let cfg = self.effective_config().await;
        let bot = self.bot.lock().await.clone();
        let args: Vec<String> = text.split_whitespace().map(|s| s.to_string()).collect();
        let mut ctx = commands::CmdCtx::new(
            thread_id,
            is_group,
            uid_from,
            args,
            &cfg,
            &self.thread_store,
            bot.as_deref(),
            self.started_at,
            event_fields.clone(),
        );
        // Tên người gửi cho game (1.10) — như đường lệnh ở trên.
        let (name_opt, _, _) = self.requester_profile(uid_from).await;
        ctx = ctx
            .with_sender_name(name_opt.unwrap_or_default())
            // Nước đi bằng tin nhắn thường: game đã lên web nên các
            // handler game im lặng (không chơi trong chat, không spam
            // card entry cho mỗi nước gõ).
            .with_plain_game_move(true);
        match game {
            "caro" => cmd_reply_to_reply(commands::fun::caro(&ctx).await),
            "noitu" => cmd_reply_to_reply(commands::fun::noitu(&ctx).await),
            "sam" => cmd_reply_to_reply(commands::fun::sam(&ctx).await),
            "tutien" => cmd_reply_to_reply(commands::fun::tutien(&ctx).await),
            _ => cmd_reply_to_reply(commands::fun::tlmn(&ctx).await),
        }
    }

    /// Tin thường có phải lệnh stk không prefix ("stk", "stk dis 12",
    /// "stk dis muc 1")? Trả args sau từ "stk" (rỗng = bảng mục).
    /// Chỉ khớp khi token đầu đúng là "stk" — không chạm nước đi
    /// game (số ô Caro, từ Nối Từ, mã lá bài) hay điều hướng nhạc.
    /// Số trần không dấu (`stk 1`) KHÔNG phải lệnh (user chốt
    /// 2026-11-28): không chứa prefix nên coi như câu thường —
    /// trả None để tin rơi xuống xử lý thường, không báo lỗi.
    fn bare_stk_args(text: &str) -> Option<Vec<String>> {
        let mut parts = text.split_whitespace();
        let first = parts.next()?;
        if !first.eq_ignore_ascii_case("stk") {
            return None;
        }
        let args: Vec<String> = parts.map(|s| s.to_string()).collect();
        if args.len() == 1
            && !args[0].is_empty()
            && args[0].chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        Some(args)
    }

    /// Tin nhắn thường có phải nước đi của 1 ván game đang active không.
    /// Trả tên game ("caro"/"noitu"/"sam"/"tlmn"/"tutien"), None nếu không.
    /// Thứ tự cố định caro → noitu → sam → tlmn → tutien (1 tin chỉ đi
    /// 1 game;
    /// vd "pass"/"bo" vừa khớp Sâm vừa khớp Tiến Lên thì Sâm thắng
    /// khi người gửi đang ở cả 2 bàn — JS cấm mở 2 game cùng lúc nên
    /// thực tế không xảy ra khi cờ other_game_busy được nối).
    /// - noitu/sam/tlmn: `is_*_message` đã kiểm tra ván active + người
    ///   chơi + hình dạng tin (nghiêm ngặt), dùng thẳng.
    /// - caro: `is_caro_message` chỉ kiểm tra hình dạng (số ô / "join
    ///   caro" / stop...) mà không kiểm tra ván, nên cần thêm "đang
    ///   có ván/phòng Caro (Waiting/Active) trong nhóm" — không thì
    ///   số "5" lẻ trong chat thường cũng bị nhận là nước Caro
    ///   (handle_command của Caro trả help khi không có ván).
    /// Chỉ khóa std Mutex để kiểm tra (không await khi đang giữ khóa);
    /// khóa theo thứ tự handler → games như adapter trong fun.rs.
    /// Mutex poisoned → None (fail-closed: tin thường bị bỏ qua).
    /// Nước đi tin thường có khớp một ván đang hoạt động hay không.
    /// Listener dùng để ACK sớm cho Job đã xếp sau một lượt game chậm;
    /// trả false cho chat thường để tránh gửi ACK không cần thiết.
    pub fn is_active_game_message(
        &self,
        thread_id: &str,
        uid_from: &str,
        text: &str,
    ) -> bool {
        Self::active_game_for_message(thread_id, uid_from, text).is_some()
    }

    fn active_game_for_message(
        thread_id: &str,
        uid_from: &str,
        text: &str,
    ) -> Option<&'static str> {
        // Caro.
        {
            let mut handler = games::caro_cmd::caro_handler().lock().ok()?;
            if handler.is_caro_message(thread_id, uid_from, text, games::now_ms()) {
                let g = games::games().lock().ok()?;
                if g.caro
                    .get(thread_id)
                    .is_some_and(|s| matches!(s.status, games::caro::Status::Waiting | games::caro::Status::Active))
                {
                    return Some("caro");
                }
            }
        }
        // Nối Từ.
        {
            let handler = games::noitu_cmd::noitu_handler().lock().ok()?;
            let g = games::games().lock().ok()?;
            if handler.is_noitu_message(&g, thread_id, uid_from) {
                return Some("noitu");
            }
        }
        // Sâm.
        {
            let handler = games::sam_cmd::sam_handler().lock().ok()?;
            let g = games::games().lock().ok()?;
            if handler.is_sam_message(&g, thread_id, uid_from, text) {
                return Some("sam");
            }
        }
        // Tiến Lên (game_enabled=true: cờ tlmn_enabled chưa có trong
        // ThreadData, giống adapter trong fun.rs).
        {
            let handler = games::tlmn_cmd::tlmn_handler().lock().ok()?;
            let g = games::games().lock().ok()?;
            if handler.is_tlmn_message(&g, thread_id, uid_from, text, true) {
                return Some("tlmn");
            }
        }
        // Tu Tiên gõ ngắn (GĐ1): game BẬT + đã `tt join` + khớp từ khóa
        // GĐ1 (hoặc `tt join`/`tt out`). Đặt SAU 4 game kia để không
        // nuốt nước đi game (vd "hoso" không trùng nước nào, nhưng thứ
        // tự này giữ bất biến "1 tin chỉ đi 1 game").
        {
            let store = games::tutien_cmd::tutien_store().lock().ok()?;
            if games::tutien_cmd::is_tutien_short_message(store.state(), thread_id, uid_from, text) {
                return Some("tutien");
            }
        }
        None
    }

    /// Render PNG + ghi file tạm trên blocking pool thay vì trên executor
    /// async: `canvas::render_png` decode ảnh nền + resize + encode PNG
    /// đồng bộ (vài trăm ms với canvas 1280px), giữ trên executor sẽ làm
    /// chậm mọi task khác trên cùng worker thread. Trả đường dẫn file tạm;
    /// caller giữ nguyên câu fallback khi Err.
    /// Đo thời gian vẽ (xem `note_render_ms`): wall time để có file
    /// thẻ, gồm cả cache hit (≈ 0ms — đúng bản chất "lệnh không phải
    /// trả chi phí vẽ"). Ghi cả khi lỗi (mẫu lỗi vẫn là thời gian thật).
    /// Render card theo lựa chọn bộ/style của nhóm, trước khi tạo cache key.
    async fn render_jpeg_to_temp_for_group(
        file_name: String,
        spec: serde_json::Value,
        thread_id: &str,
    ) -> Result<PathBuf, String> {
        let spec = commands::stylecmd::with_flat_for_group(spec, thread_id);
        Self::render_jpeg_to_temp(file_name, spec).await
    }

    async fn render_jpeg_to_temp(
        file_name: String,
        spec: serde_json::Value,
    ) -> Result<PathBuf, String> {
        static CACHE: std::sync::OnceLock<
            std::sync::Mutex<HashMap<String, (Instant, Vec<u8>)>>,
        > = std::sync::OnceLock::new();
        let kind = spec
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let render_started = Instant::now();
        let out = tokio::task::spawn_blocking(move || {
            let kind = spec.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let cacheable = matches!(
                kind,
                "mybank"
                    | "noitu-guide"
                    | "noitu_guide"
                    | "stk-categories"
                    | "stk_categories"
                    | "stk-category"
                    | "stk_category"
                    | "anti-panel"
                    | "anti_panel"
                    | "events"
                    | "admin"
                    | "menu-folder"
                    | "menu_folder"
            );
            let cache_key = if cacheable {
                serde_json::to_string(&spec).ok()
            } else {
                None
            };
            if let Some(ref key) = cache_key {
                let map = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
                if let Ok(guard) = map.lock() {
                    if let Some((ts, bytes)) = guard.get(key) {
                        if ts.elapsed() < Duration::from_secs(30) {
                            let path = std::env::temp_dir().join(&file_name);
                            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                            return Ok(path);
                        }
                    }
                }
            }
            let jpg = canvas::render_jpeg(&spec)?;
            if let Some(key) = cache_key {
                let map = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
                if let Ok(mut guard) = map.lock() {
                    if guard.len() >= 32 {
                        guard.clear();
                    }
                    guard.insert(key, (Instant::now(), jpg.clone()));
                }
            }
            let path = std::env::temp_dir().join(file_name);
            std::fs::write(&path, &jpg).map_err(|e| e.to_string())?;
            Ok(path)
        })
        .await
        .map_err(|e| format!("render task lỗi: {e}"))?;
        commands::metrics::note_render_ms(&kind, render_started.elapsed().as_millis() as u64);
        out
    }

    /// Render thẻ GIF động + ghi file tạm trên blocking pool (như
    /// render_jpeg_to_temp): `canvas::render_media_gif` decode GIF gốc +
    /// vẽ khung Aurora lên từng frame + encode lại (đồng bộ, nặng) nên
    /// phải chạy trên blocking pool. Trả đường dẫn file tạm; caller giữ
    /// nguyên câu fallback khi Err.
    /// Đo thời gian vẽ như `render_jpeg_to_temp` (xem `note_render_ms`).
    async fn render_gif_to_temp(
        file_name: String,
        spec: serde_json::Value,
        gif_path: PathBuf,
    ) -> Result<PathBuf, String> {
        let kind = spec
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let render_started = Instant::now();
        let out = tokio::task::spawn_blocking(move || {
            let gif = canvas::render_media_gif(&spec, &gif_path)?;
            let path = std::env::temp_dir().join(file_name);
            std::fs::write(&path, &gif).map_err(|e| e.to_string())?;
            Ok(path)
        })
        .await
        .map_err(|e| format!("render task lỗi: {e}"))?;
        commands::metrics::note_render_ms(&kind, render_started.elapsed().as_millis() as u64);
        out
    }

    /// Lấy `MusicEngine` ra khỏi Mutex để chạy await mạng mà KHÔNG giữ khóa.
    /// `search`/`resolve` nhận `&mut self` chỉ vì `resolve_cache` (cache
    /// thuần túy); `download_to_file` đã là `&self`. Trong lúc 1 task giữ
    /// engine, task khác checkout sẽ nhận engine mới rỗng
    /// (`MusicEngine::new(vec![])` — đúng như `Router::new` vẫn tạo,
    /// `allowed_hosts` luôn rỗng) và checkin sau sẽ ghi đè cache resolve
    /// của nhau: chỉ mất entry cache, không sai kết quả.
    async fn checkout_music(&self) -> MusicEngine {
        let mut guard = self.music.lock().await;
        std::mem::replace(&mut *guard, MusicEngine::new(vec![]))
    }
    /// Làm ấm cache `client_id` SoundCloud ở nền (gọi 1 lần sau login
    /// ở main): lần search /scl đầu tiên sau restart không phải trả
    /// chi phí discovery (tải trang chủ + bundle JS, tới ~10s trên
    /// log live 19:04). Best-effort, không chặn boot: warmup tự giới
    /// hạn 30s và chỉ in 1 dòng log.
    pub fn spawn_music_warmup(&self) {
        let http = self.http.clone();
        tokio::spawn(async move {
            music::soundcloud::warmup_client_id(&http).await;
        });
    }


    /// Render trước bảng mục /stk lúc boot (CHỈ render, KHÔNG
    /// upload): làm ấm font + cache render 30s của
    /// `render_jpeg_to_temp` để lệnh /stk đầu tiên sau boot khỏi chờ
    /// render. Reuse URL / pre-upload đã BỎ: lib chặn (không có API
    /// public gửi ảnh bằng URL/photoId; `AttachmentSource` chỉ có
    /// Path/Inline, `send_uploaded_attachments` private) — muốn reuse
    /// phải thêm API ở lib + chứng minh server Zalo chấp nhận photoId
    /// cũ, chưa chứng minh được. Text-first vẫn là đòn chính đưa tin
    /// đầu <1s; render cache chỉ rút ngắn thời gian card theo sau.
    /// Menu folder KHÔNG warmup: spec của nó vẽ avatar/tên người gọi
    /// nên không render chung trước được.
    pub fn spawn_render_warmup(&self) {
        tokio::spawn(async move {
            let spec = Self::stk_categories_spec();
            match Self::render_jpeg_to_temp(
                format!("stk-cats-warmup-{}.jpg", _now_ms()),
                spec,
            )
            .await
            {
                Ok(path) => {
                    schedule_cleanup(path);
                    println!("[warmup] bảng /stk đã render sẵn (cache render)");
                }
                Err(e) => {
                    println!("[warmup] render bảng /stk lỗi: {e}");
                }
            }
        });
    }

    /// Làm ấm cache preview khung Premium ở nền (gọi 1 lần sau login
    /// ở main, cạnh `spawn_music_warmup`): lần `/stk premium` đầu
    /// tiên sau restart không phải tải 20 preview (~10s trên log
    /// live 2026-12-03 15:38). Best-effort, không chặn boot: xem
    /// `stk_preview_warmup`.
    pub fn spawn_stk_preview_warmup(&self) {
        let http = self.http.clone();
        tokio::spawn(async move {
            stk_preview_warmup(&http).await;
        });
    }
    async fn checkin_music(&self, engine: MusicEngine) {
        *self.music.lock().await = engine;
    }

    /// Key pending nhạc theo NGƯỜI gửi (JS `music.pickKey` =
    /// `` `{threadId}:{userId}` `` trong `core/music/index.js`): 2
    /// người cùng tìm nhạc trong 1 nhóm không ghi đè pending của nhau.
    /// Mọi đường đọc/ghi `pending_music` (cả `/scl` lẫn `/lyric`
    /// không args) đều phải qua key này, không dùng `thread_id` trần.
    pub fn music_pending_key(thread_id: &str, uid_from: &str) -> String {
        format!("{thread_id}:{uid_from}")
    }

    /// Nhóm này có đang chờ chọn nhạc không (pending /scl của đúng
    /// người gửi) — listen dùng để quyết định spawn đường tin thường
    /// thay vì chạy nối tiếp.
    pub async fn has_pending_music(&self, thread_id: &str, uid_from: &str) -> bool {
        self.pending_music
            .lock()
            .await
            .contains_key(&Self::music_pending_key(thread_id, uid_from))
    }

    async fn render_music_grid_reply(
        &self,
        thread_id: &str,
        query: &str,
        tracks: &[music::Track],
        page: i64,
        prefix: &str,
    ) -> Reply {
        let per_page = 8usize;
        let total_pages = ((tracks.len() + per_page - 1) / per_page).max(1) as i64;
        let page = page.clamp(1, total_pages);
        let start = (page as usize - 1) * per_page;
        let end = (start + per_page).min(tracks.len());
        let slice = &tracks[start..end];

        let mut thumb_tasks = tokio::task::JoinSet::new();
        for (i, t) in slice.iter().enumerate() {
            let http = self.http.clone();
            let id = t.id.clone();
            let url = t.thumbnail.clone().unwrap_or_default();
            thumb_tasks.spawn(async move {
                if url.trim().is_empty() {
                    return (i, None);
                }
                let safe_id: String = id
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                let path = std::env::temp_dir().join(format!("mthumb-{safe_id}.jpg"));
                if path.exists() {
                    return (i, Some(path.to_string_lossy().to_string()));
                }
                let ok = match tokio::time::timeout(
                    Duration::from_millis(1200),
                    http.get(&url).send(),
                )
                .await
                {
                    Ok(Ok(r)) if r.status().is_success() => r
                        .bytes()
                        .await
                        .ok()
                        .filter(|b| !b.is_empty())
                        .and_then(|b| std::fs::write(&path, &b).ok())
                        .map(|_| path.to_string_lossy().to_string()),
                    _ => None,
                };
                (i, ok)
            });
        }
        let mut thumbs: Vec<Option<String>> = vec![None; slice.len()];
        while let Some(res) = thumb_tasks.join_next().await {
            if let Ok((i, path)) = res {
                if i < thumbs.len() {
                    thumbs[i] = path;
                }
            }
        }

        let items: Vec<serde_json::Value> = slice
            .iter()
            .enumerate()
            .map(|(i, t)| {
                serde_json::json!({
                    "title": t.title,
                    "artist": t.artist,
                    "duration": format_duration_sec(t.duration),
                    "views": format_plays_short(t.plays),
                    "likes": if t.likes > 0 {
                        format!("{} thích", format_plays_short(t.likes))
                    } else {
                        String::new()
                    },
                    "thumbnailPath": thumbs[i].as_deref().unwrap_or(""),
                })
            })
            .collect();

        // /style: nhóm chọn mẫu 7 "Aurora Flat" → nhét "flat": true vào
        // spec lưới nhạc; render_search_grid đọc flat_enabled để vẽ
        // nền/panel/màu chữ Flat (cùng bố cục hàng).
        let spec = commands::stylecmd::with_flat_for_group(
            serde_json::json!({
                "type": "music-grid",
                "theme": "Aurora Cyber",
                "query": query,
                "source": "SoundCloud",
                "page": page,
                "totalPages": total_pages,
                "prefix": prefix,
                "tracks": items,
            }),
            thread_id,
        );
        // Render lưới trên thread blocking (như thẻ now-playing): render
        // đồng bộ ở đây chặn thread async, làm chậm mọi lệnh khác.
        // Đo thời gian vẽ (xem `note_render_ms`).
        let spec_for_render = spec.clone();
        let render_kind = spec
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let render_started = Instant::now();
        let rendered =
            tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec_for_render)).await;
        commands::metrics::note_render_ms(
            &render_kind,
            render_started.elapsed().as_millis() as u64,
        );
        match rendered {
            Ok(Ok(jpg)) => {
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let path = std::env::temp_dir().join(format!("music-grid-{thread_id}-{ts}.jpg"));
                if std::fs::write(&path, &jpg).is_ok() {
                    schedule_cleanup(path.clone());
                    // Số chọn bài là số THEO TRANG (badge trên thẻ cũng
                    // vẽ theo trang 1..=số bài của trang) — không ghi
                    // tổng số bài toàn danh sách như trước.
                    let caption = format!(
                        "🎵 Kết quả: \"{query}\" (Trang {page}/{total_pages})\nNhắn số 1-{} để tải voice, next/prev để lật trang, out để đóng.",
                        slice.len()
                    );
                    return Reply::Attachment { text: caption, file: path };
                }
            }
            Ok(Err(e)) => eprintln!("[music] render music-grid lỗi: {e}"),
            Err(e) => eprintln!("[music] render music-grid task lỗi: {e}"),
        }

        // Fallback khi render Canvas lỗi: chỉ liệt kê ĐÚNG trang hiện
        // tại, số thứ tự theo trang (khớp badge trên thẻ lưới + Pick
        // theo trang) — không liệt kê toàn bộ danh sách với số toàn cục.
        let mut text = track_header(query, tracks, "SoundCloud");
        text.push_str(&format!("\n📄 Trang {page}/{total_pages}"));
        for (i, t) in slice.iter().enumerate() {
            text.push('\n');
            text.push_str(&track_card(t, i, slice.len()));
        }
        text.push('\n');
        text.push_str(&pick_prompt());
        // Fallback khi render lưới /scl lỗi: danh sách text đứng riêng ngoài
        // card → gửi dạng styled text màu ngẫu nhiên (1 tin, không tách).
        Reply::StyledText {
            text,
            mentions: vec![],
        }
    }

    /// Thẻ hướng dẫn dùng `/scl` (JS `usage()` trong
    /// `core/music/command.js` dùng `reply.card` theme music) — thẻ
    /// Canvas Aurora, render lỗi mới fallback text đứng riêng (dạng
    /// styled text màu ngẫu nhiên, 1 tin). Dùng cho
    /// `/scl` không args và `/scl` chỉ có quality (vd `/scl 320`).
    async fn render_music_usage_reply(&self, thread_id: &str, prefix: &str) -> Reply {
        let spec = serde_json::json!({
            "type": "card",
            "title": "Nhạc • SoundCloud",
            "subtitle": "Bài nhiều người nghe nhất lên đầu",
            "theme": "Aurora Cyber",
            "brand": "JOHNTRAN",
            "chip": "MUSIC",
            "sections": [{
                "title": "CÁCH DÙNG",
                "lines": [
                    format!("{prefix}scl <từ khóa> — tìm bài"),
                    format!("{prefix}scl <số> — tải bài đã tìm"),
                    format!("{prefix}scl next | prev — chuyển trang"),
                    format!("{prefix}scl out — đóng danh sách"),
                    format!("{prefix}scl <từ khóa> 320 — tải chất lượng 320kbps"),
                ]
            }],
            "footer": "JOHNTRAN • MUSIC"
        });
        let fallback = music::command::usage_text("scl", "SoundCloud", prefix);
        match Self::render_jpeg_to_temp_for_group(
            format!(
                "music-usage-{}.jpg",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ),
            spec, thread_id
        )
        .await
        {
            Ok(path) => {
                schedule_cleanup(path.clone());
                Reply::Attachment { text: fallback, file: path }
            }
            Err(_) => Reply::StyledText {
                text: fallback,
                mentions: vec![],
            },
        }
    }

    async fn handle_music(&self, thread_id: &str, is_group: bool, uid_from: &str, args: &[String], cfg: &Config) -> Reply {
        // Tách quality (128/320, `-q 128`, `--quality 320`) khỏi args
        // TRƯỚC mọi nhánh — như JS `parseOptions` ở đầu `runMusic`.
        // Không tách thì "320" lọt vào query tìm kiếm, còn `/scl 320`
        // thì rơi vào handle_nav rồi im lặng (`Reply::None`).
        let (rest, quality) = parse_options(args);
        if rest.is_empty() {
            // `/scl`, `/scl 320`, `/scl -q 128`: không có query →
            // thẻ usage Canvas (JS `usage()`), không trả text thuần.
            return self.render_music_usage_reply(thread_id, &cfg.prefix).await;
        }

        // Nếu đã có pending và args là số/next/prev/out thì xử lý như nav.
        let first = rest[0].to_lowercase();
        let is_nav = first.chars().all(|c| c.is_ascii_digit())
            || matches!(
                first.as_str(),
                "next" | "prev" | "previous" | "back" | "out" | "exit" | "close"
            );
        if is_nav {
            return self
                .handle_nav(thread_id, is_group, uid_from, &first, quality)
                .await;
        }
        let query = rest.join(" ");
        // Checkout engine ra khỏi Mutex: search SoundCloud gồm nhiều
        // request nối tiếp (tới ~40s) — giữ lock cũ sẽ chặn mọi lệnh
        // nhạc toàn bot trong suốt thời gian đó.
        let mut engine = self.checkout_music().await;
        let searched = engine.search("scl", &query, Some(16)).await;
        self.checkin_music(engine).await;
        match searched {
            Ok(tracks) => {
                // Prefetch voice top 3 trang 1 kick-off NGAY khi search
                // trả về (user 2026-12-05): chạy NỀN song song với lúc
                // vẽ card + upload card (3–12s) thay vì chờ card gửi
                // xong mới bắt đầu — gõ số mà prefetch đã xong thì pick
                // gửi voice ngay (<1s). Chỉ đường /scl mới prefetch
                // (/lyric gọi engine.search nội bộ thì không qua đây).
                // Không chặn đường trả card; không có bot thì thôi.
                // Dedup trong spawn: Pending/Ready còn hạn không spawn lại.
                self.spawn_scl_prefetch(thread_id, is_group, &tracks, quality)
                    .await;
                // Ghi nhận 1 lần tìm nhạc cho /stats (hàng NHẠC TÌM):
                // search đã chạy xong (kể cả 0 kết quả — vẫn là 1 lần tìm).
                commands::metrics::shared_metrics().record_music_search();
                if tracks.is_empty() {
                    return Reply::Text(format!("😔 Không tìm thấy bài nào cho \"{query}\"."));
                }
                let pending = Pending {
                    provider_name: "scl".to_string(),
                    tracks: tracks.clone(),
                    query: query.clone(),
                    page: 1,
                    quality,
                };
                self.pending_music
                    .lock()
                    .await
                    .insert(Self::music_pending_key(thread_id, uid_from), pending);
                let reply = self
                    .render_music_grid_reply(thread_id, &query, &tracks, 1, &cfg.prefix)
                    .await;
                reply
            }
            Err(e) => Reply::Text(format!("❌ scl lỗi: {e}")),
        }
    }

    /// Tên hiển thị dùng được cho tag hay chưa: rỗng hoặc placeholder
    /// "—" mà `parse_card_user` (syscmds) đặt khi hồ sơ có avatar/dob
    /// nhưng không có tên đều coi như chưa có tên — tag phải hiện uid
    /// chứ không hiện "—".
    fn usable_display_name(name: &str) -> bool {
        let n = name.trim();
        !n.is_empty() && n != "—"
    }

    /// Dòng tag "@Tên\nJOHNTRAN\n" + mention thật cho tin gửi trực tiếp
    /// (không qua `tag_caller_reply` ở listen): đúng format quy tắc tag
    /// 2026-11-27, độ dài mention tính theo UTF-16 như Zalo yêu cầu.
    fn direct_tag_header(name: &str, uid: &str) -> (String, SendMention) {
        let tag = format!("@{name}");
        let len = tag.encode_utf16().count() as i64;
        (
            format!("{tag}\nJOHNTRAN\n"),
            SendMention {
                uid: uid.to_string(),
                pos: 0,
                len,
            },
        )
    }

    pub async fn requester_name(&self, uid: &str) -> String {
        {
            let guard = self.user_cache.lock().await;
            if let Some(cached) = guard.get(uid) {
                if let Some(ref name) = cached.name {
                    if Self::usable_display_name(name) {
                        return name.clone();
                    }
                }
            }
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            return uid.to_string();
        };
        if let Ok(Ok(raw)) = tokio::time::timeout(
            Duration::from_millis(800),
            bot.get_user_info(&[uid]),
        )
        .await
        {
            if let Some(u) = commands::syscmds::pick_user_profile(&raw, uid) {
                if Self::usable_display_name(&u.name) {
                    let mut guard = self.user_cache.lock().await;
                    guard.insert(
                        uid.to_string(),
                        CachedProfile {
                            name: Some(u.name.clone()),
                            // Chỉ có tên (chưa tra avatar): để trống để
                            // `requester_profile` không nhầm là đã đủ dữ liệu.
                            avatar_url: String::new(),
                            avatar_local_or_url: String::new(),
                            fetched_at: Instant::now(),
                        },
                    );
                    return u.name;
                }
            }
        }
        uid.to_string()
    }

    pub async fn seed_user_name(&self, uid: &str, name: &str) {
        if uid.is_empty() || name.trim().is_empty() {
            return;
        }
        let mut guard = self.user_cache.lock().await;
        if let Some(cached) = guard.get_mut(uid) {
            cached.name = Some(name.to_string());
            cached.fetched_at = Instant::now();
        } else {
            guard.insert(
                uid.to_string(),
                CachedProfile {
                    name: Some(name.to_string()),
                    avatar_url: String::new(),
                    avatar_local_or_url: String::new(),
                    fetched_at: Instant::now(),
                },
            );
        }
    }

    /// Lấy tên của chính acc bot 1 lần rồi cache để tag @tên không hiện
    /// số UID khi lookup tên cho chính uid bot trượt (user chỉ có 1 acc
    /// nên toàn tự gõ lệnh bằng acc bot). Chạy nền sau login, không
    /// chặn boot; timeout 5s như `requester_profile`. Tên đã cache mà
    /// dùng được thì thôi (không fetch lại).
    pub async fn seed_own_name(&self, bot: &ZaloBot) {
        let uid = bot.uid.clone();
        if uid.is_empty() {
            return;
        }
        {
            let guard = self.user_cache.lock().await;
            if let Some(cached) = guard.get(&uid) {
                if let Some(ref name) = cached.name {
                    if Self::usable_display_name(name) {
                        return;
                    }
                }
            }
        }
        if let Ok(Ok(raw)) = tokio::time::timeout(
            Duration::from_secs(5),
            bot.get_user_info(&[uid.as_str()]),
        )
        .await
        {
            if let Some(u) = commands::syscmds::pick_user_profile(&raw, &uid) {
                if Self::usable_display_name(&u.name) {
                    self.seed_user_name(&uid, &u.name).await;
                }
            }
        }
    }

    /// Tên người gửi, CHỈ đọc cache (không fetch như `requester_name`):
    /// dùng cho log trên đường nóng. Miss → None.
    pub async fn cached_user_name(&self, uid: &str) -> Option<String> {
        let guard = self.user_cache.lock().await;
        guard
            .get(uid)
            .and_then(|c| c.name.clone())
            .filter(|n| !n.trim().is_empty())
    }

    /// Tên nhóm, CHỈ đọc cache (không fetch): thử `group_info_cache`
    /// 60s (listen seed từ cache anti sau mỗi tin nhắn) rồi
    /// `bot_status_cache` 5 phút (nạp khi chạy `/bot status`). Cả hai
    /// đều giữ entry `gridInfoMap[gid]` đã bóc nên đọc tên bằng
    /// `group_name_of_info`. Miss → None (caller fallback về ID số).
    pub async fn cached_group_name(&self, thread_id: &str) -> Option<String> {
        {
            let guard = self.group_info_cache.lock().await;
            if let Some((fetched_at, cached)) = guard.get(thread_id) {
                if fetched_at.elapsed() < Duration::from_secs(60) {
                    let name = commands::syscmds::group_name_of_info(cached);
                    if !name.is_empty() {
                        return Some(name);
                    }
                }
            }
        }
        let guard = self.bot_status_cache.lock().await;
        let cache = guard.as_ref()?;
        if cache.fetched_at.elapsed() >= BOT_STATUS_CACHE_TTL {
            return None;
        }
        let entry = cache.info_by_id.get(thread_id)?;
        let name = commands::syscmds::group_name_of_info(entry);
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }

    /// Seed info 1 nhóm vào `group_info_cache` 60s (listen gọi sau khi
    /// anti runtime đã nạp `get_group_info` cho tin nhắn đó — chỉ ghi
    /// lại cache đã có, KHÔNG gọi API). Nhờ đó log `[slow]` của lệnh
    /// sau trong cùng nhóm hiện được tên nhóm thay vì chỉ ID số.
    pub async fn seed_group_info(&self, thread_id: &str, info: &serde_json::Value) {
        let mut guard = self.group_info_cache.lock().await;
        guard.insert(thread_id.to_string(), (Instant::now(), info.clone()));
    }

    /// Resolve tên người gửi + tên nhóm cho log `[slow]` (cache-only,
    /// miss → fallback uid/ID số). Gọi ở đầu các hàm dispatch trước
    /// khi tạo `DispatchTimer` (drop là sync, không await được).
    async fn slow_log_ctx(&self, thread_id: &str, uid_from: &str) -> (String, String) {
        let sender = self
            .cached_user_name(uid_from)
            .await
            .unwrap_or_else(|| uid_from.to_string());
        let group = self
            .cached_group_name(thread_id)
            .await
            .unwrap_or_else(|| thread_id.to_string());
        (sender, group)
    }

    /// Spec cho renderer `music-grid` (canvas::render_search_grid):
    /// 9 bài đầu trang 1, mỗi bài có title/artist/duration/views/likes +
    /// `thumbnailPath` (file local đã tải; thiếu thì renderer vẽ cover
    /// fallback). Thuần túy, test được không cần mạng. Chỉ nhét stat nào
    /// API có số: views/likes "" khi bằng 0 (renderer ẩn stat trống).
    fn search_grid_spec(
        query: &str,
        tracks: &[music::Track],
        thumbs: &[Option<PathBuf>],
        page: i64,
        total_pages: i64,
    ) -> serde_json::Value {
        let items: Vec<serde_json::Value> = tracks
            .iter()
            .take(9)
            .enumerate()
            .map(|(i, t)| {
                let mut item = serde_json::json!({
                    "title": t.title,
                    "artist": t.artist,
                    "duration": if t.duration > 0 {
                        format_duration(t.duration)
                    } else {
                        String::new()
                    },
                    "views": if t.plays > 0 {
                        format!("{} lượt nghe", t.plays)
                    } else {
                        String::new()
                    },
                    "likes": if t.likes > 0 {
                        format!("{} thích", t.likes)
                    } else {
                        String::new()
                    },
                });
                if let Some(Some(p)) = thumbs.get(i) {
                    item["thumbnailPath"] = serde_json::json!(p.to_string_lossy());
                }
                item
            })
            .collect();
        serde_json::json!({
            "type": "music-grid",
            "query": query,
            "source": "SoundCloud",
            "page": page,
            "totalPages": total_pages,
            "tracks": items,
        })
    }

    /// Tên + avatar của người gửi (cho /menu, /id, folder-menu) qua
    /// get_user_info. Trả `(tên, avatar_url, avatar_path_local)`:
    /// `avatar_path` là file local đã tải qua cache avatar (xem
    /// `canvas::avatar_cache`) để renderer vẽ ảnh thật thay vì monogram
    /// (lệch 1.4); "" khi không có bot / tra cứu lỗi / tải lỗi → caller
    /// tự fallback (menu dùng UID, /id dùng "Người dùng" như JS).
    async fn requester_profile(&self, uid: &str) -> (Option<String>, String, String) {
        // ĐỌC CACHE TRƯỚC: trước đây hàm này chỉ GHI cache mà không đọc,
        // nên mỗi /menu, /bot status, /welcome test đều gọi `get_user_info`
        // tươi (+343–1306ms mỗi lần). Hit khi còn TTL 15 phút và entry đã
        // đủ dữ liệu avatar (entry chỉ-có-tên do `requester_name` ghi thì
        // bỏ qua — avatar trống ở đó không có nghĩa user không có avatar).
        {
            let guard = self.user_cache.lock().await;
            if let Some(cached) = guard.get(uid) {
                if cached.fetched_at.elapsed() < USER_CACHE_TTL
                    && (!cached.avatar_url.is_empty()
                        || !cached.avatar_local_or_url.is_empty())
                {
                    return (
                        cached.name.clone(),
                        cached.avatar_url.clone(),
                        cached.avatar_local_or_url.clone(),
                    );
                }
            }
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            return (None, String::new(), String::new());
        };
        // Fail-fast 5s: Zalo chậm thì menu vẫn trả (chỉ mất tên/avatar),
        // không để mọi /menu chờ vô hạn.
        let Some(raw) = tokio::time::timeout(Duration::from_secs(5), bot.get_user_info(&[uid]))
            .await
            .ok()
            .and_then(|r| r.ok())
        else {
            return (None, String::new(), String::new());
        };
        let (name, avatar_url, avatar_local_or_url) =
            match commands::syscmds::pick_user_profile(&raw, uid) {
                Some(u) => {
                    let name = if u.name.is_empty() {
                        None
                    } else {
                        Some(u.name)
                    };
                    let avatar_path = resolve_avatar_path(&u.avatar_url).await;
                    (name, u.avatar_url, avatar_path)
                }
                None => (None, String::new(), String::new()),
            };
        self.user_cache.lock().await.insert(
            uid.to_string(),
            CachedProfile {
                name: name.clone(),
                avatar_url: avatar_url.clone(),
                avatar_local_or_url: avatar_local_or_url.clone(),
                fetched_at: Instant::now(),
            },
        );
        (name, avatar_url, avatar_local_or_url)
    }

    /// Thẻ thứ hai của `/welcome test`: thẻ goodbye cho chính người gọi
    /// (JS `welcome.js` gửi 2 thẻ — welcome rồi goodbye). Gửi trực tiếp
    /// qua bot vì `handle_command` chỉ trả 1 Reply (thẻ welcome). Render
    /// lỗi thì gửi text tạm biệt thay thế (như caption fallback của
    /// `run_welcome`); không có bot thì thôi (thẻ welcome vẫn đi).
    async fn send_welcome_test_goodbye(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        cfg: &Config,
        bot: &Option<Arc<ZaloBot>>,
    ) {
        let Some(bot) = bot else { return };
        let (name_opt, avatar_url, avatar_path) = self.requester_profile(uid_from).await;
        let mut name = name_opt.unwrap_or_else(|| uid_from.to_string());
        if !Self::usable_display_name(&name) {
            name = self.requester_name(uid_from).await;
        }
        let mut group_name = String::new();
        if let Ok(resp) = bot.get_group_info(vec![thread_id.to_string()]).await {
            group_name = commands::syscmds::extract_group_name(&resp, thread_id);
        }
        // Fallback tên nhóm y hệt `run_welcome` để 2 thẻ khớp nhau.
        if group_name.is_empty() || group_name == "Nhóm hiện tại" {
            group_name = if thread_id.len() > 8 {
                format!("Nhóm Zalo · {}", &thread_id[thread_id.len() - 8..])
            } else {
                "Nhóm Zalo".to_string()
            };
        }
        // Tag @tên người gọi + JOHNTRAN như mọi câu trả lời lệnh khác
        // (quy tắc tag 2026-11-27) — caption gốc chỉ có "@." để mention
        // nên không qua lớp tag ở listen. Dời vị trí mention theo độ dài
        // UTF-16 của dòng tag chèn thêm.
        let (header, _) = Self::direct_tag_header(&name, uid_from);
        let header_len = header.encode_utf16().count();
        let (caption, mention) =
            commands::syscmds::make_personal_message(uid_from, &name, true);
        let caption = format!("{header}{caption}");
        let mention = mention.map(|(pos, u)| (pos + header_len, u));
        let mentions: Vec<SendMention> = match &mention {
            Some((pos, u)) => vec![SendMention {
                uid: u.clone(),
                pos: *pos as i64,
                len: 2,
            }],
            None => vec![],
        };
        let spec = commands::syscmds::welcome_card_spec(
            &cfg.prefix,
            &group_name,
            &cfg.name_bot,
            uid_from,
            &name,
            &avatar_url,
            &avatar_path,
            "goodbye",
        );
        // Đo thời gian vẽ (xem `note_render_ms`).
        let render_kind = spec
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let render_started = Instant::now();
        let rendered_jpeg = canvas::render_jpeg(&spec);
        commands::metrics::note_render_ms(
            &render_kind,
            render_started.elapsed().as_millis() as u64,
        );
        match rendered_jpeg {
            Ok(jpg) => {
                let path = std::env::temp_dir().join(format!(
                    "welcome-goodbye-{thread_id}-{}.jpg",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &jpg) {
                    Ok(()) => {
                        schedule_cleanup(path.clone());
                        // Text (mention thật) gửi TRƯỚC, file ORIGINAL sau.
                        if let Err(e) = bot
                            .send_message_with_mentions(thread_id, &caption, &mentions, is_group)
                            .await
                        {
                            println!("[welcome] gửi text goodbye test lỗi: {e}");
                        }
                        if let Err(e) = bot
                            .send_file_original(thread_id, &path.to_string_lossy(), is_group)
                            .await
                        {
                            println!("[welcome] gửi thẻ goodbye test lỗi: {e}");
                        }
                    }
                    Err(e) => {
                        println!("[welcome] ghi thẻ goodbye test lỗi: {e}");
                        let _ = bot
                            .send_message_with_mentions(thread_id, &caption, &mentions, is_group)
                            .await;
                    }
                }
            }
            Err(e) => {
                println!("[welcome] vẽ thẻ goodbye test lỗi: {e}");
                let _ = bot
                    .send_message_with_mentions(thread_id, &caption, &mentions, is_group)
                    .await;
            }
        }
    }
    /// Đọc record thread dạng JSON thô (để đọc/ghi các key mà ThreadData
    /// chưa có field: `auto_kick`, `autodown`, `auto_send`,
    /// `auto_send_hour`). Thiếu record hoặc parse lỗi → object rỗng.
    /// LƯU Ý: `ThreadStore::set_data` (store::threads) merge các field
    /// đã serialize lên JSON cũ nên không còn làm mất các key thô này
    /// khi ghi đè — các lệnh ghi cờ thô xong vẫn an toàn dù sau đó có
    /// lệnh khác gọi set_data cùng thread.
    async fn raw_thread_json(&self, thread_id: &str) -> serde_json::Value {
        match self.thread_store.store.get(thread_id).await {
            Ok(Some(s)) => serde_json::from_str(&s)
                .unwrap_or(serde_json::Value::Object(Default::default())),
            _ => serde_json::Value::Object(Default::default()),
        }
    }

    /// Ghi 1 key vào record thread (merge vào JSON cũ, giữ nguyên các
    /// key khác) — mẫu của AutoStep::SetThreadFlag / auto_kick.
    async fn set_raw_thread_key(
        &self,
        thread_id: &str,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), String> {
        let mut v = self.raw_thread_json(thread_id).await;
        let Some(obj) = v.as_object_mut() else {
            return Err("dữ liệu nhóm không phải object".to_string());
        };
        obj.insert(key.to_string(), value);
        let text = serde_json::to_string(&v).map_err(|e| e.to_string())?;
        self.thread_store
            .store
            .set(thread_id, &text)
            .await
            .map_err(|e| e.to_string())
    }

    /// Ghi nhiều key vào JSON thô của thread trong 1 lần đọc + 1 lần ghi
    /// (rank EXP cần ghi 2–3 key cùng lúc; ghi từng key riêng sẽ đọc+ghi
    /// lại cả record mỗi lần).
    async fn set_raw_thread_keys(
        &self,
        thread_id: &str,
        keys: &[(&str, serde_json::Value)],
    ) -> Result<(), String> {
        let mut v = self.raw_thread_json(thread_id).await;
        let Some(obj) = v.as_object_mut() else {
            return Err("dữ liệu nhóm không phải object".to_string());
        };
        for (key, value) in keys {
            obj.insert(key.to_string(), value.clone());
        }
        let text = serde_json::to_string(&v).map_err(|e| e.to_string())?;
        self.thread_store
            .store
            .set(thread_id, &text)
            .await
            .map_err(|e| e.to_string())
    }

    /// Cờ bật autodown của nhóm — JS lưu `{enabled: bool}` hoặc `true`.
    async fn raw_autodown_enabled(&self, thread_id: &str) -> bool {
        let v = self.raw_thread_json(thread_id).await;
        match v.get("autodown") {
            Some(serde_json::Value::Bool(b)) => *b,
            Some(o) => o
                .get("enabled")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            None => false,
        }
    }

    /// Trạng thái autosend của nhóm (key `auto_send` / `auto_send_hour`).
    async fn raw_autosend_state(
        &self,
        thread_id: &str,
    ) -> commands::autocmds::AutosendState {
        let v = self.raw_thread_json(thread_id).await;
        commands::autocmds::AutosendState {
            enabled: v
                .get("auto_send")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            last_hour_key: v
                .get("auto_send_hour")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        }
    }

    /// URL GIF autosend (assets/autosend.json, 64 gif imgur) + overlay
    /// GIF thêm bằng `/add gif` (`data/autosend_gifs_extra.json`) — nạp
    /// lười 1 lần rồi cache trong RAM. File thiếu/hỏng → danh sách rỗng
    /// (autosend_plan tự chọn gif ngẫu nhiên, rỗng thì không kèm GIF).
    /// Bytes GIF tải 1 lần rồi lưu disk cache `data/media_cache/`
    /// (xem `send_autosend_gif`) — URL chỉ là khóa cache/lần tải đầu.
    async fn autosend_gif_urls(&self) -> Vec<String> {
        {
            let guard = self.autosend_gifs.lock().await;
            if let Some(g) = guard.as_ref() {
                return g.clone();
            }
        }
        let base = commands::autocmds::load_base_autosend_gifs();
        let extra = commands::autocmds::load_extra_autosend_gifs();
        let urls = commands::autocmds::merge_autosend_gif_urls(&base, &extra);
        *self.autosend_gifs.lock().await = Some(urls.clone());
        urls
    }

    /// Xóa cache danh sách GIF autosend đã nạp (sau `/add gif` để tin
    /// theo giờ kế tiếp xoay cả GIF mới thêm, không cần restart bot).
    async fn invalidate_autosend_gifs(&self) {
        *self.autosend_gifs.lock().await = None;
    }

    /// Thực thi một AutoStep (spam/spamsticker/stk/autodown/autosend):
    /// trả Reply để listen.rs gửi; job nền thì đăng ký + spawn task rồi
    /// trả text bắt đầu ngay (không chặn đường trả lời). Vòng lặp thay
    /// cho đệ quy async (tránh E0733 như apply_admin_step trước đây).
    async fn apply_auto_step(
        &self,
        thread_id: &str,
        is_group: bool,
        step: commands::autocmds::AutoStep,
        cfg: &Config,
    ) -> Reply {
        use commands::autocmds::{AutoStep, StickerPoolAction};
        let mut step = step;
        loop {
            match step {
                AutoStep::Reply(text) => return Reply::Text(text),
                AutoStep::ReplyWithAttachment { text, file } => {
                    return Reply::Attachment { text, file }
                }
                AutoStep::StopSpamJob => return self.stop_spam_job(thread_id).await,
                AutoStep::StopStickerJob => {
                    return self.stop_sticker_job(thread_id).await
                }
                AutoStep::StartSpamJob {
                    targets,
                    custom_message,
                    sentence_pool,
                    times,
                    times_text,
                    delay_ms,
                    start_text,
                } => {
                    return self
                        .start_spam_job(
                            thread_id,
                            is_group,
                            targets,
                            custom_message,
                            sentence_pool,
                            times,
                            times_text,
                            delay_ms,
                            start_text,
                        )
                        .await;
                }
                AutoStep::StartStickerJob {
                    pool,
                    times,
                    times_text,
                    start_text,
                } => {
                    return self
                        .start_sticker_job(
                            thread_id, is_group, pool, times, times_text, start_text,
                        )
                        .await;
                }
                AutoStep::NeedStickerPool { action } => {
                    match self.ensure_sticker_pool().await {
                        Ok(pool) => {
                            step = match action {
                                StickerPoolAction::Test => {
                                    return Reply::Text(
                                        commands::autocmds::spamsticker_test_text(
                                            &pool,
                                        ),
                                    );
                                }
                                StickerPoolAction::Reload => {
                                    return Reply::Text(
                                        commands::autocmds::spamsticker_reload_text(
                                            pool.len(),
                                        ),
                                    );
                                }
                                StickerPoolAction::Start { times_arg } => {
                                    commands::autocmds::spamsticker_start_with_pool(
                                        &pool, times_arg, &cfg.prefix,
                                    )
                                }
                            };
                            continue;
                        }
                        Err(text) => return Reply::Text(text),
                    }
                }
                AutoStep::SetThreadFlag { key, value } => {
                    return match self.set_raw_thread_key(thread_id, key, value).await {
                        Ok(()) => Reply::None,
                        Err(e) => {
                            Reply::Text(format!("❌ Không lưu được thiết lập: {e}"))
                        }
                    };
                }
                AutoStep::SetThreadFlagThenReply { key, value, text } => {
                    return match self.set_raw_thread_key(thread_id, key, value).await {
                        Ok(()) => Reply::Text(text),
                        Err(e) => {
                            Reply::Text(format!("❌ Không lưu được thiết lập: {e}"))
                        }
                    };
                }
                AutoStep::SetAutosendThenReply {
                    enabled,
                    hour_key,
                    text,
                    immediate,
                } => {
                    if let Err(e) = self
                        .set_raw_thread_key(
                            thread_id,
                            "auto_send",
                            serde_json::json!(enabled),
                        )
                        .await
                    {
                        return Reply::Text(format!(
                            "❌ Không lưu được thiết lập autosend: {e}"
                        ));
                    }
                    let hour_value = hour_key
                        .map(serde_json::Value::String)
                        .unwrap_or(serde_json::Value::Null);
                    if let Err(e) = self
                        .set_raw_thread_key(thread_id, "auto_send_hour", hour_value)
                        .await
                    {
                        return Reply::Text(format!(
                            "❌ Không lưu được thiết lập autosend: {e}"
                        ));
                    }
                    if let Some(send) = immediate {
                        self.send_autosend_welcome(thread_id, is_group, send)
                            .await;
                    }
                    return Reply::Text(text);
                }
                AutoStep::SendStkCategoryTable => {
                    // Đường dự phòng (nhánh "stk" đã chặn 2 variant này
                    // trước): gửi bảng mục không kèm mention (không có uid).
                    return self.send_stk_category_table(thread_id, "").await;
                }
                AutoStep::SendStkCategoryDetail {
                    category_id,
                    page,
                } => {
                    return self
                        .send_stk_category_detail(thread_id, "", category_id, page)
                        .await;
                }
                AutoStep::ProcessStk { decoration_id } => {
                    return self
                        .process_stk(
                            thread_id, is_group, "", None, decoration_id, None, None, None, None,
                            false, None,
                        )
                        .await;
                }
                // Các arm /stk mới: run_stk đã chặn trước nên ở đây chỉ
                // là dự phòng (không tới được trong thực tế) — vẫn xử
                // lý đúng thay vì panic exhaustive.
                AutoStep::ProcessStkRandom => {
                    let id = commands::autocmds::stk_random_frame_id();
                    return self
                        .process_stk(
                            thread_id,
                            is_group,
                            "",
                            None,
                            id,
                            None,
                            None,
                            None,
                            Some(format!("🎲 Khung ngẫu nhiên #{id}")),
                            false,
                            None,
                        )
                        .await;
                }
                AutoStep::ProcessStkTransform {
                    decoration_id,
                    scale,
                    rotate_degrees,
                } => {
                    return self
                        .process_stk(
                            thread_id,
                            is_group,
                            "",
                            None,
                            decoration_id,
                            None,
                            None,
                            None,
                            Some(commands::autocmds::stk_transform_success_note(
                                scale,
                                rotate_degrees,
                            )),
                            false,
                            Some(media::sticker_composite::DecorTransform {
                                scale,
                                rotate_degrees,
                            }),
                        )
                        .await;
                }
                AutoStep::ProcessStkGif { decoration_id } => {
                    return self
                        .process_stk_gif(thread_id, is_group, "", None, decoration_id, None, None)
                        .await;
                }
                AutoStep::ProcessStkNhay { decoration_id } => {
                    return self
                        .process_stk_nhay(
                            thread_id, is_group, "", None, decoration_id, None, None,
                        )
                        .await;
                }
                AutoStep::SetStkRandomMauEnabled { enabled } => {
                    return self.set_stk_random_mau(thread_id, "", enabled, cfg).await;
                }
                AutoStep::SendStkRandomMauStatus => {
                    return self.send_stk_random_mau_status(thread_id, "").await;
                }
                AutoStep::SendStkTop => {
                    return self.send_stk_top(thread_id, "").await;
                }
                AutoStep::ProcessStkDuo { .. } => {
                    return Reply::Text(commands::autocmds::stk_duo_usage_text());
                }
            }
        }
    }

    /// Đọc bytes avatar từ cache theo uid. `allow_stale=false` (đường
    /// chính): chỉ hit khi còn TTL 15 phút. `allow_stale=true` (fallback
    /// khi tải lỗi): lấy cả bản hết TTL để /stk ghép tiếp thay vì fail.
    async fn avatar_cache_get(&self, uid: &str, allow_stale: bool) -> Option<Vec<u8>> {
        let guard = self.avatar_bytes_cache.lock().await;
        guard.get(uid).and_then(|(b, at)| {
            if allow_stale || at.elapsed() < USER_CACHE_TTL {
                Some(b.clone())
            } else {
                None
            }
        })
    }

    /// Ghi bytes avatar vào cache, giới hạn 200 entry (~40MB tối đa,
    /// avatar ~50-200KB): hết TTL thì dọn, vẫn đầy thì xóa hết (avatar
    /// tải lại được).
    async fn avatar_cache_put(&self, uid: &str, bytes: Vec<u8>) {
        let mut guard = self.avatar_bytes_cache.lock().await;
        if guard.len() >= 200 {
            guard.retain(|_, (_, at)| at.elapsed() < USER_CACHE_TTL);
            if guard.len() >= 200 {
                guard.clear();
            }
        }
        guard.insert(uid.to_string(), (bytes, Instant::now()));
    }

    /// Tải bytes avatar của uid, có cache + fail-fast (slow3).
    /// - Cache hit (TTL 15 phút) → trả ngay, không chạm mạng (dis 99 live
    ///   chỉ 37ms là nhờ avatar đã cache ở lớp khác; đường này trước đây
    ///   KHÔNG cache bytes nên dis 260 phải tải lại rồi lỗi).
    /// - Cache miss → tải qua `fetch_zalo_media` với deadline TỔNG 5s:
    ///   Zalo-RS retry nội bộ 4 lần × connect-timeout 5s có thể đốt ~20s
    ///   nếu để mặc định (log live dis 260 fetch 18060ms).
    /// - Tải lỗi/timeout mà còn bản cache cũ (hết TTL) → dùng bản cũ, ghép
    ///   tiếp thay vì fail; chỉ khi không có cache mới trả lỗi nhanh để
    ///   /stk báo rõ thay vì treo tới timeout 25s của lệnh.
    async fn download_avatar_bytes(
        &self,
        bot: &ZaloBot,
        uid: &str,
        avatar_url: &str,
    ) -> Result<Vec<u8>, String> {
        if let Some(bytes) = self.avatar_cache_get(uid, false).await {
            return Ok(bytes);
        }
        let url = avatar_url.to_string();
        let dl = async { bot.fetch_zalo_media(&url).await.map(|(b, _)| b) };
        match tokio::time::timeout(Duration::from_secs(5), dl).await {
            Ok(Ok(bytes)) => {
                self.avatar_cache_put(uid, bytes.clone()).await;
                Ok(bytes)
            }
            Ok(Err(e)) => match self.avatar_cache_get(uid, true).await {
                Some(bytes) => {
                    eprintln!("[stk] tải avatar lỗi ({e}), dùng cache cũ uid={uid}");
                    Ok(bytes)
                }
                None => Err(format!("Không tải được avatar: {e}")),
            },
            Err(_) => match self.avatar_cache_get(uid, true).await {
                Some(bytes) => {
                    eprintln!("[stk] tải avatar timeout 5s, dùng cache cũ uid={uid}");
                    Ok(bytes)
                }
                None => Err(
                    "Không tải được avatar (hết 5s, mạng Zalo CDN chậm). Thử lại sau."
                        .to_string(),
                ),
            },
        }
    }

    /// Tải ảnh nguồn cho /stk: URL media Zalo → `fetch_zalo_media`
    /// (phiên đăng nhập), URL khác → GET thường. Trả (bytes,
    /// content-type) để router đoán định dạng nguồn cho đường FFmpeg.
    async fn download_stk_source(
        &self,
        bot: &ZaloBot,
        url: &str,
    ) -> Result<(Vec<u8>, String), String> {
        if !url.starts_with("http://")
            && !url.starts_with("https://")
            && std::path::Path::new(url).exists()
        {
            return match std::fs::read(url) {
                Ok(b) if !b.is_empty() => Ok((b, String::new())),
                Ok(_) => Err("File ảnh gốc rỗng.".to_string()),
                Err(e) => Err(format!("Đọc ảnh gốc lỗi: {e}")),
            };
        }
        if zalo::is_zalo_media_url(url) {
            return bot.fetch_zalo_media(url).await;
        }
        let resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Tải ảnh gốc lỗi HTTP {}.", resp.status()));
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok((bytes, content_type))
    }

    /// Thẻ Canvas báo prefix hiện tại của nhóm — dùng chung cho
    /// `/prefix` và tin nhắn trần chữ `prefix` (không cần dấu, không
    /// phân biệt hoa/thường). KHÁC HẲN reply nhắn-chỉ-prefix (ảnh stk
    /// khung của chủ nhân + hướng dẫn) để 2 trigger phân biệt được:
    /// đây chỉ báo prefix, không kèm ảnh stk, không kèm hướng dẫn dài.
    async fn prefix_info_reply(&self, thread_id: &str, prefix: &str) -> Reply {
        let mut spec = commands::newcmds::media_card_spec(
            "PREFIX NHÓM",
            &format!("Prefix hiện tại của nhóm này là `{prefix}`"),
            None,
            "JOHNTRAN",
            &format!("Gõ {prefix}menu để xem lệnh · Đổi prefix: {prefix}setprefix <ký tự> (admin)"),
        );
        // Huy hiệu giữa thẻ = chính dấu lệnh (mặc định "AFK" của
        // media-card không hợp ở đây).
        spec["emblem"] = serde_json::json!(prefix);
        render_card_with_caption(thread_id, 
            &spec,
            format!("Prefix hiện tại là `{prefix}`"),
            format!("Prefix hiện tại là `{prefix}`"),
        )
        .await
    }

    /// `/setprefix <ký tự mới>` — đổi dấu lệnh của NHÓM, chỉ admin
    /// bot (role 2 như các công tắc on/off). Người thường → ROLE_DENIED.
    /// Validate: đúng 1 ký tự, không phải chữ/số/khoảng trắng/ký tự
    /// điều khiển; sai → báo cú pháp + prefix hiện tại. Trần không args
    /// → báo cú pháp + prefix hiện tại. Đổi xong xác nhận bằng thẻ
    /// Canvas kèm ví dụ dùng prefix MỚI. Lưu vào ThreadData.prefix
    /// (per-group, JsonStore); listen.rs xóa SettingsCache ngay sau
    /// lệnh (xem `settings_changing_command`).
    async fn handle_setprefix(
        &self,
        thread_id: &str,
        uid_from: &str,
        args: &[String],
        current_prefix: &str,
        cfg: &Config,
    ) -> Reply {
        if !Self::is_admin(cfg, uid_from) {
            return Reply::Text(ROLE_DENIED.to_string());
        }
        let usage = format!(
            "Dùng: {current_prefix}setprefix <ký tự>\nPrefix hiện tại là `{current_prefix}`"
        );
        let Some(arg) = args.first() else {
            return Reply::Text(usage);
        };
        if args.len() > 1 {
            return Reply::Text(format!("{usage}\n⚠️ Chỉ nhập đúng 1 ký tự."));
        }
        let mut chars = arg.chars();
        let valid = match (chars.next(), chars.next()) {
            (Some(c), None) => !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control(),
            _ => false,
        };
        if !valid {
            return Reply::Text(format!(
                "{usage}\n⚠️ Prefix phải là đúng 1 ký tự, không phải chữ, số hay khoảng trắng (vd: `!`, `#`, `$`)."
            ));
        }
        let new_prefix = arg.clone();
        let mut data = self
            .thread_store
            .get_data(thread_id)
            .await
            .unwrap_or_default();
        data.prefix = Some(new_prefix.clone());
        if self.thread_store.set_data(thread_id, &data).await.is_err() {
            return Reply::Text(
                "❌ Không lưu được prefix mới (lỗi ghi store). Thử lại sau.".to_string(),
            );
        }
        let mut spec = commands::newcmds::media_card_spec(
            "ĐÃ ĐỔI PREFIX",
            &format!("Prefix mới của nhóm là `{new_prefix}`"),
            None,
            "JOHNTRAN",
            &format!("Gõ {new_prefix}menu để xem lệnh · Prefix cũ `{current_prefix}` không còn dùng được"),
        );
        spec["emblem"] = serde_json::json!(new_prefix);
        render_card_with_caption(thread_id, 
            &spec,
            format!("Đã đổi prefix thành `{new_prefix}` — gõ `{new_prefix}menu` để xem lệnh."),
            format!("Đã đổi prefix thành `{new_prefix}` — gõ `{new_prefix}menu` để xem lệnh."),
        )
        .await
    }

    /// Avatar của chính bot trong group info (object nhóm đã trích từ
    /// `gridInfoMap[gid]` qua `bot_and_group_info`): `currentMems`
    /// kèm avatar từng thành viên, KỂ CẢ bot — đường duy nhất lấy được
    /// avatar chính mình khi `get_user_info` (friend/getprofiles/v2)
    /// không trả self. Trả None khi thành viên / avatar vắng hoặc rỗng.
    fn bot_avatar_from_group_info(
        group_info: &serde_json::Value,
        bot_uid: &str,
    ) -> Option<String> {
        let members = group_info.get("currentMems")?.as_array()?;
        for m in members {
            let id = m.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if id != bot_uid {
                continue;
            }
            let avatar = m
                .get("avatar")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !avatar.is_empty() {
                return Some(avatar.to_string());
            }
            return None;
        }
        None
    }

    /// Avatar CHỦ NHÂN bot (uid = `bot.uid`, tài khoản Zalo bot đang
    /// đăng nhập) để ghép stk khung cho tin bare prefix — 4 tầng, theo
    /// thứ tự, tầng nào có bytes thì dừng:
    /// 1. `requester_profile(bot_uid)` (friend/getprofiles/v2 — đường
    ///    cũ; giữ vì Zalo có lúc vẫn trả self) + tải qua cache 5s.
    /// 2. Nhóm: `currentMems` của `get_group_info` (cache 60s qua
    ///    `bot_and_group_info`) — thành viên nào cũng có avatar, kể cả
    ///    chính bot. Chỉ dùng khi đang ở nhóm.
    /// 3. Bytes avatar đã cache trên RAM từ lần tải trước (kể cả hết
    ///    hạn — avatar chủ nhân đổi hiếm, dùng stale còn hơn mất stk).
    /// 4. Placeholder monogram (chữ cái đầu tên chủ nhân, nền Aurora)
    ///    vẽ local — KHÔNG BAO GIỜ trả rỗng vì avatar: chỉ rỗng khi
    ///    chính monogram cũng encode lỗi (cực hiếm), caller khi đó mới
    ///    rơi về thẻ hướng dẫn cố định.
    async fn bot_owner_avatar_bytes(
        &self,
        thread_id: &str,
        is_group: bool,
        bot: &ZaloBot,
    ) -> Vec<u8> {
        let bot_uid = bot.uid.clone();
        let (name_opt, avatar_url, _) = self.requester_profile(&bot_uid).await;
        if !avatar_url.trim().is_empty() {
            if let Ok(b) = self
                .download_avatar_bytes(bot, &bot_uid, avatar_url.trim())
                .await
            {
                if !b.is_empty() {
                    return b;
                }
            }
        }
        if is_group {
            if let Some((_, Some(info))) = self.bot_and_group_info(thread_id).await {
                if let Some(url) = Self::bot_avatar_from_group_info(&info, &bot_uid) {
                    if let Ok(b) = self.download_avatar_bytes(bot, &bot_uid, &url).await {
                        if !b.is_empty() {
                            return b;
                        }
                    }
                }
            }
        }
        if let Some(b) = self.avatar_cache_get(&bot_uid, true).await {
            if !b.is_empty() {
                return b;
            }
        }
        let initial = name_opt
            .as_deref()
            .unwrap_or("")
            .trim()
            .chars()
            .next()
            .unwrap_or('J');
        canvas::theme::monogram_avatar_png(initial, 512).unwrap_or_default()
    }

    /// 1 khung ngẫu nhiên (pick id thật như /stk random) + bytes khung:
    /// thử tối đa 2 khung khác nhau — khung đầu tải lỗi (CDN chập chờn
    /// / khung đã gỡ) thì thử khung khác thay vì báo lỗi ngay. Trả None
    /// khi cả 2 đều lỗi / không có decor / URL.
    async fn bare_prefix_frame_bytes(&self) -> Option<(u32, Vec<u8>)> {
        let decor_dir = decor_cache_dir();
        for _ in 0..2 {
            let decoration_id = commands::autocmds::stk_random_frame_id();
            let Some(decor) = commands::autocmds::stk_decoration(decoration_id) else {
                continue;
            };
            let Some(frame_url) = commands::autocmds::stk_frame_url(decoration_id) else {
                continue;
            };
            let decor_file = decor.file.to_string();
            if let Ok(b) = fetch_decor_frame_bytes(
                &self.http,
                &decor_dir,
                &decor_file,
                &frame_url,
                decoration_id,
            )
            .await
            {
                return Some((decoration_id, b));
            }
        }
        None
    }

    /// Tin chỉ có mỗi dấu lệnh hiện tại của nhóm (vd `/`, `!` sau khi
    /// admin đổi bằng /setprefix — KHÔNG hardcode `/`): gửi STICKER
    /// thật khung của CHỦ NHÂN bot (avatar tài khoản bot đăng nhập, lấy từ
    /// session qua `bot.uid`, không hardcode uid) ghép 1 KHUNG NGẪU
    /// NHIÊN (pick id thật qua `stk_random_frame_id()` như /stk random,
    /// đi qua pipeline composite/finish_stk chung
    /// `compose_sticker_with_transform`, tôn trọng random màu của nhóm)
    /// + HƯỚNG DẪN CHI TIẾT dạng thẻ Canvas (tin 2). GỬI STICKER RIÊNG
    /// (user 2026-12-05 19:19): tin 1 = sticker thật, gửi ngay tại đây
    /// bằng đúng đường /stk (`upload_sticker_image` →
    /// `send_custom_sticker_url`) — KHÔNG trả file về listen.rs gửi
    /// dạng ảnh qua `send_media_file_track` nữa; dòng "🎲 Khung ngẫu
    /// nhiên #N" chuyển vào caption thẻ hướng dẫn (tin 2, ảnh + full
    /// caption trong 1 tin); tag + JOHNTRAN do listen.rs gắn lên thẻ.
    /// ROOT CAUSE stk không hiện (user báo 2026-12-05 10:00): avatar
    /// lấy qua `requester_profile(bot_uid)` → `get_user_info` gọi
    /// friend/getprofiles/v2, endpoint này KHÔNG trả chính mình nên
    /// avatar luôn rỗng → rơi về `prefix_guide_card` (thẻ cố định).
    /// Nay avatar lấy qua `bot_owner_avatar_bytes` (friend profiles →
    /// currentMems nhóm → cache bytes → monogram vẽ local) nên stk
    /// luôn có ảnh; chỉ khi bot chưa login / monogram lỗi mới về thẻ
    /// hướng dẫn. Ghép/tải khung lỗi → báo text rõ ràng.
    async fn handle_bare_prefix(
        &self,
        thread_id: &str,
        is_group: bool,
        _uid_from: &str,
        prefix: &str,
        _cfg: &Config,
    ) -> Reply {
        // Hướng dẫn CHI TIẾT cho tin 2 (thẻ Canvas): prefix hiện tại,
        // ví dụ gõ lệnh, `prefix` trần để xem lại, /setprefix chỉ admin,
        // gợi ý /menu. Tag + JOHNTRAN do listen.rs gắn lên thẻ (sticker
        // tin 1 không mang tag/caption).
        let guide = format!(
            "Đây là dấu lệnh của nhóm: `{prefix}`\n👉 Gõ `{prefix}menu` để xem toàn bộ lệnh của bot\n👉 Gõ `{prefix}stk dis 1` để ghép khung sticker cho avatar của bạn\n👉 Gõ `prefix` (không cần dấu) để xem lại dấu lệnh này bất cứ lúc nào\n👉 Đổi dấu lệnh: `{prefix}setprefix <ký tự mới>` — chỉ admin bot mới đổi được (vd: `{prefix}setprefix !`)\n💡 Mẹo: gõ `{prefix}menu` rồi chọn nhóm lệnh để xem nhanh từng lệnh"
        );
        let Some(bot) = self.bot.lock().await.clone() else {
            return self.prefix_guide_card(thread_id, prefix, &guide).await;
        };
        // Avatar chủ nhân: 4 tầng fallback trong
        // `bot_owner_avatar_bytes` (friend profiles → currentMems nhóm
        // → cache bytes → monogram vẽ local) — KHÔNG còn rơi về thẻ cố
        // định chỉ vì `requester_profile(bot_uid)` trả rỗng.
        let source_bytes = self
            .bot_owner_avatar_bytes(thread_id, is_group, &bot)
            .await;
        if source_bytes.is_empty() {
            // Monogram cũng encode lỗi (cực hiếm) → thẻ hướng dẫn, không
            // im lặng.
            return self.prefix_guide_card(thread_id, prefix, &guide).await;
        }
        let Some((decoration_id, frame_bytes)) = self.bare_prefix_frame_bytes().await
        else {
            return Reply::Text(format!(
                "❌ Không tải được khung sticker. Thử lại sau.\n{guide}"
            ));
        };
        let recolor = self.stk_random_mau_enabled(thread_id).await;
        let hue_shift = if recolor {
            Some(media::sticker_composite::random_recolor_shift_degrees())
        } else {
            None
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let source_path =
            std::env::temp_dir().join(format!("prefix-src-{decoration_id}-{ts}.bin"));
        if let Err(e) = std::fs::write(&source_path, &source_bytes) {
            return Reply::Text(format!("❌ Ghi file ảnh gốc lỗi: {e}\n{guide}"));
        }
        schedule_cleanup(source_path.clone());
        let composited = match tokio::task::spawn_blocking(move || {
            media::sticker_composite::compose_sticker_with_transform(
                &source_bytes,
                &frame_bytes,
                decoration_id,
                Some(&source_path),
                hue_shift,
                None,
            )
        })
        .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return Reply::Text(format!("❌ Ghép khung #{decoration_id} lỗi: {e}\n{guide}"))
            }
            Err(e) => {
                return Reply::Text(format!(
                    "❌ Lỗi xử lý ảnh khung #{decoration_id}: {e}\n{guide}"
                ))
            }
        };
        let path = std::env::temp_dir()
            .join(format!("prefix-stk-{decoration_id}-{ts}.webp"));
        if let Err(e) = std::fs::write(&path, &composited.bytes) {
            return Reply::Text(format!("❌ Ghi file sticker lỗi: {e}\n{guide}"));
        }
        schedule_cleanup(path.clone());
        // GỬI STICKER THẬT (user 2026-12-05 19:19): tin 1 KHÔNG còn
        // trả file về listen.rs gửi dạng ảnh qua `send_media_file_track`
        // (đó là lý do prefix trần gửi ra ảnh thay vì sticker) mà gửi
        // ngay tại đây bằng đúng đường /stk (`finish_stk`):
        // `upload_sticker_image` → `send_custom_sticker_url`
        // (288x288, cùng 1 URL cho cả 2 field). Sticker không mang
        // caption nên dòng "🎲 Khung ngẫu nhiên #N" chuyển vào caption
        // thẻ hướng dẫn (tin 2); tag + JOHNTRAN do listen.rs gắn lên
        // thẻ. Upload/gửi lỗi → báo text rõ ràng + hướng dẫn, KHÔNG
        // fallback lén sang gửi ảnh.
        let path_str = path.to_string_lossy().to_string();
        let uploaded = match tokio::time::timeout(
            Duration::from_secs(30),
            bot.upload_sticker_image(&path_str, thread_id, is_group),
        )
        .await
        {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return Reply::Text(format!("❌ Upload sticker lỗi: {e}\n{guide}")),
            Err(_) => return Reply::Text(format!("❌ Upload sticker quá 30 giây.\n{guide}")),
        };
        let Some((_pick_field, file_url)) =
            zalo::client::pick_sticker_original_url_field(&uploaded)
        else {
            return Reply::Text(format!(
                "❌ Server không trả về URL sticker sau khi upload.\n{guide}"
            ));
        };
        let sticker_url = sticker_send_url(&file_url);
        match tokio::time::timeout(
            Duration::from_secs(30),
            bot.send_custom_sticker_url(
                &sticker_url,
                Some(&sticker_url),
                thread_id,
                is_group,
                None,
                composited.width as i64,
                composited.height as i64,
                0,
            ),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Reply::Text(format!("❌ Gửi sticker lỗi: {e}\n{guide}")),
            Err(_) => return Reply::Text("❌ Gửi sticker quá 30 giây.\n{guide}".to_string()),
        }
        // Sticker đã gửi; chỉ còn thẻ Canvas hướng dẫn chi tiết (tin 2)
        // — caption giữ dòng ghi khung ở đầu, tag + JOHNTRAN do
        // listen.rs gắn.
        let stk_note = format!("🎲 Khung ngẫu nhiên #{decoration_id}");
        let mut spec = commands::newcmds::media_card_spec(
            "HƯỚNG DẪN DÙNG BOT",
            &format!("Prefix hiện tại là `{prefix}`"),
            None,
            "JOHNTRAN",
            &format!("Gõ {prefix}menu để xem lệnh · Đổi prefix: {prefix}setprefix <ký tự> (admin)"),
        );
        spec["emblem"] = serde_json::json!(prefix);
        let card_caption = format!("{stk_note}\n{guide}");
        render_card_with_caption(thread_id, &spec, card_caption, guide.clone()).await
    }

    /// Thẻ hướng dẫn dùng bot (không ảnh stk) — fallback của
    /// `handle_bare_prefix` khi bot chưa login / không lấy được avatar
    /// hay khung: vẫn trả đủ nội dung hướng dẫn, không im lặng.
    async fn prefix_guide_card(&self, thread_id: &str, prefix: &str, guide: &str) -> Reply {
        let mut spec = commands::newcmds::media_card_spec(
            "DẤU LỆNH CỦA NHÓM",
            &format!("Prefix hiện tại là `{prefix}`"),
            None,
            "JOHNTRAN",
            &format!("Gõ {prefix}menu để xem lệnh"),
        );
        spec["emblem"] = serde_json::json!(prefix);
        render_card_with_caption(thread_id, &spec, guide.to_string(), guide.to_string()).await
    }

    /// Chạy 1 lệnh stk — dùng chung cho đường "/stk" (có prefix) và
    /// tin thường "stk ..." (không prefix, qua `handle_plain_message`).
    /// `mention_uid`: uid người được tag trong tin nhắn (cho /stk đôi),
    /// None khi không tag ai.
    /// `mentions` là mentions thật của chính tin nhắn lệnh (listen.rs
    /// rút sẵn từ event) — dùng để resolve `/stk dis <n> @người`.
    async fn run_stk(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        quoted: Option<&commands::QuotedMedia>,
        args: &[String],
        msg_id: Option<&str>,
        cli_msg_id: Option<&str>,
        mentions: &[commands::Mention],
        cfg: &Config,
        mention_uid: Option<&str>,
    ) -> Reply {
        let step = commands::autocmds::stk_plan(args, &cfg.prefix);
        match step {
            commands::autocmds::AutoStep::ProcessStk { decoration_id } => {
                // Ack "Đang ghép khung..." đã XÓA theo lệnh user 20:45 —
                // không gửi tin ack riêng nữa.
                // `/stk dis <n> @người`: token `@` có trong args nhưng
                // uid thật lấy từ mentions của tin nhắn (tên hiển thị
                // có khoảng trắng nên không parse uid từ text). Tag sai
                // / gõ `@tên` mà không tag thật → báo rõ, không fallback
                // lén sang avatar mình. Tag chính mình = avatar mình.
                let tagged = commands::autocmds::parse_stk_args(args).tagged;
                let mut tagged_uid: Option<&str> = None;
                if tagged {
                    match mentions
                        .iter()
                        .find(|m| !m.uid.trim().is_empty())
                        .map(|m| m.uid.as_str())
                    {
                        Some(uid) => tagged_uid = Some(uid),
                        None => {
                            return Reply::Text(
                                "⚠️ Không tìm thấy người được tag trong tin nhắn. Hãy tag thật 1 người trong nhóm (gõ @ rồi chọn tên) rồi thử lại."
                                    .to_string(),
                            );
                        }
                    }
                }
                let recolor = self.stk_random_mau_enabled(thread_id).await;
                self.process_stk(
                    thread_id,
                    is_group,
                    uid_from,
                    quoted,
                    decoration_id,
                    msg_id,
                    cli_msg_id,
                    tagged_uid,
                    None,
                    recolor,
                    None,
                )
                .await
            }
            commands::autocmds::AutoStep::ProcessStkTransform {
                decoration_id,
                scale,
                rotate_degrees,
            } => {
                // `/stk to|nhỏ|xoay <n> [@người]`: resolve @tag Y HỆT
                // arm ProcessStk (uid thật từ mentions, không parse
                // tên); recolor random màu vẫn tôn trọng như `dis`.
                let tagged = commands::autocmds::parse_stk_args(args).tagged;
                let mut tagged_uid: Option<&str> = None;
                if tagged {
                    match mentions
                        .iter()
                        .find(|m| !m.uid.trim().is_empty())
                        .map(|m| m.uid.as_str())
                    {
                        Some(uid) => tagged_uid = Some(uid),
                        None => {
                            return Reply::Text(
                                "⚠️ Không tìm thấy người được tag trong tin nhắn. Hãy tag thật 1 người trong nhóm (gõ @ rồi chọn tên) rồi thử lại."
                                    .to_string(),
                            );
                        }
                    }
                }
                let recolor = self.stk_random_mau_enabled(thread_id).await;
                self.process_stk(
                    thread_id,
                    is_group,
                    uid_from,
                    quoted,
                    decoration_id,
                    msg_id,
                    cli_msg_id,
                    tagged_uid,
                    Some(commands::autocmds::stk_transform_success_note(
                        scale,
                        rotate_degrees,
                    )),
                    recolor,
                    Some(media::sticker_composite::DecorTransform {
                        scale,
                        rotate_degrees,
                    }),
                )
                .await
            }
            commands::autocmds::AutoStep::ProcessStkRandom => {
                let id = commands::autocmds::stk_random_frame_id();
                let recolor = self.stk_random_mau_enabled(thread_id).await;
                self.process_stk(
                    thread_id,
                    is_group,
                    uid_from,
                    quoted,
                    id,
                    msg_id,
                    cli_msg_id,
                    None,
                    Some(format!("🎲 Khung ngẫu nhiên #{id}")),
                    recolor,
                    None,
                )
                .await
            }
            commands::autocmds::AutoStep::SetStkRandomMauEnabled { enabled } => {
                self.set_stk_random_mau(thread_id, uid_from, enabled, cfg)
                    .await
            }
            commands::autocmds::AutoStep::SendStkRandomMauStatus => {
                self.send_stk_random_mau_status(thread_id, uid_from)
                    .await
            }
            commands::autocmds::AutoStep::SendStkTop => {
                self.send_stk_top(thread_id, uid_from).await
            }
            commands::autocmds::AutoStep::ProcessStkDuo { decoration_id } => {
                self.process_stk_duo(
                    thread_id,
                    is_group,
                    uid_from,
                    mention_uid,
                    decoration_id,
                    msg_id,
                    cli_msg_id,
                )
                .await
            }
            commands::autocmds::AutoStep::ProcessStkGif { decoration_id } => {
                self.process_stk_gif(
                    thread_id,
                    is_group,
                    uid_from,
                    quoted,
                    decoration_id,
                    msg_id,
                    cli_msg_id,
                )
                .await
            }
            commands::autocmds::AutoStep::ProcessStkNhay { decoration_id } => {
                self.process_stk_nhay(
                    thread_id,
                    is_group,
                    uid_from,
                    quoted,
                    decoration_id,
                    msg_id,
                    cli_msg_id,
                )
                .await
            }
            commands::autocmds::AutoStep::SendStkCategoryTable => {
                self.send_stk_category_table(thread_id, uid_from).await
            }
            commands::autocmds::AutoStep::SendStkCategoryDetail {
                category_id,
                page,
            } => {
                self.send_stk_category_detail(thread_id, uid_from, category_id, page)
                    .await
            }
            other => {
                self.apply_auto_step(thread_id, is_group, other, cfg)
                    .await
            }
        }
    }

    /// /get — lệnh nhóm: `dis` lấy khung Discord mới, `qr` tạo mã QR.
    /// `dis` chỉ admin bot (role 2 kiểm tra TRONG handler — registry
    /// `get` để role 0 vì chung lệnh với subcommand `qr` role 0);
    /// `qr` mọi người dùng được.
    async fn run_get(
        &self,
        thread_id: &str,
        _is_group: bool,
        uid_from: &str,
        args: &[String],
        cfg: &Config,
    ) -> Reply {
        let sub = args.first().map(|s| s.to_lowercase());
        match sub.as_deref() {
            Some("dis") => {
                if !Self::is_admin(cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                self.run_get_dis(thread_id, uid_from, &args[1..]).await
            }
            // Arm "qr" — tạo mã QR từ chữ/link (thẻ Canvas Aurora, role 0).
            Some("qr") => {
                let content = args[1..].join(" ");
                match commands::getqr::getqr_validate(&content) {
                    Ok(content) => {
                        render_card_with_caption(thread_id, 
                            &commands::getqr::getqr_spec(&content),
                            commands::getqr::GETQR_CAPTION.to_string(),
                            commands::getqr::GETQR_RENDER_FALLBACK.to_string(),
                        )
                        .await
                    }
                    Err(e) => Reply::Text(e),
                }
            }
            _ => Reply::Text(commands::getdis::get_usage("/")),
        }
    }

    /// /get dis [số_lượng] — lấy khung Discord MỚI từ web elwey.fr
    /// (user chốt 2026-11-28 ~13:43: repo GitHub không có khung dis
    /// mới; link nguồn user gửi 13:47: elwey.fr/decorations/).
    /// Luồng: tải trang elwey → lọc trùng 168 khung cũ (+ overlay) →
    /// tải tối đa 20 khung mới (song song ≤10, CDN Discord trước,
    /// elwey sau, lưu local data/discord_decor) → gán mục (trùng 10
    /// mục cũ thì vào mục đó, không thì tạo mục mới) → lưu overlay
    /// `data/stk_catalog_extra.json` → thẻ Canvas kết quả. Khung tải
    /// lỗi thì bỏ qua, không ghi overlay. Số khung hiển thị ở mọi nơi
    /// tự tăng theo overlay (không hardcode 168).
    async fn run_get_dis(
        &self,
        thread_id: &str,
        uid_from: &str,
        args: &[String],
    ) -> Reply {
        let mut limit = commands::getdis::GETDIS_DEFAULT_LIMIT;
        if let Some(first) = args.first() {
            match first.parse::<usize>() {
                Ok(n) if (1..=commands::getdis::GETDIS_MAX_PER_CALL).contains(&n) => {
                    limit = n
                }
                _ => return Reply::Text(commands::getdis::getdis_usage("/")),
            }
        }
        if args.len() > 1 {
            return Reply::Text(commands::getdis::getdis_usage("/"));
        }
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            "get-dis",
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        // Kết quả là thẻ Canvas — ngưỡng card (2s).
        timer.mark_card();
        // 1) Tải trang danh sách elwey (cache 5 phút để lặp /get dis không tải lại HTML).
        static ELWEY_CACHE: std::sync::OnceLock<
            Mutex<(Instant, Vec<commands::getdis::ElweyFrame>)>,
        > = std::sync::OnceLock::new();
        let cached_listed = {
            let m = ELWEY_CACHE.get_or_init(|| {
                Mutex::new((
                    Instant::now() - Duration::from_secs(600),
                    Vec::new(),
                ))
            });
            let g = m.lock().await;
            if !g.1.is_empty() && g.0.elapsed() < Duration::from_secs(300) {
                Some(g.1.clone())
            } else {
                None
            }
        };
        let listed = if let Some(list) = cached_listed {
            list
        } else {
            let html = match self
                .http
                .get(commands::getdis::ELWEY_DECORATIONS_URL)
                .header(
                    "User-Agent",
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
                )
                .timeout(Duration::from_secs(15))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => match resp.text().await {
                    Ok(t) => t,
                    Err(e) => {
                        return Reply::Text(format!(
                            "❌ Tải danh sách khung từ web Dis lỗi: {e}"
                        ))
                    }
                },
                Ok(resp) => {
                    return Reply::Text(format!(
                        "❌ Tải danh sách khung từ web Dis lỗi HTTP {}.",
                        resp.status()
                    ))
                }
                Err(e) => {
                    return Reply::Text(format!("❌ Tải danh sách khung từ web Dis lỗi: {e}"))
                }
            };
            let parsed = commands::getdis::parse_elwey_decorations(&html);
            if parsed.is_empty() {
                return Reply::Text(
                    "❌ Không đọc được danh sách khung từ web Dis (trang đổi cấu trúc?). Thử lại sau ít phút."
                        .to_string(),
                );
            }
            if let Some(m) = ELWEY_CACHE.get() {
                let mut g = m.lock().await;
                *g = (Instant::now(), parsed.clone());
            }
            parsed
        };
        timer.stage("fetch-list");
        // 2) LỌC TRỪ khung đã có (hash + tên chuẩn hoá) — chỉ lấy mới.
        let (known_hashes, known_names) = commands::autocmds::stk_known_frame_keys();
        let mut fresh: Vec<&commands::getdis::ElweyFrame> = listed
            .iter()
            .filter(|f| {
                !known_hashes.contains(&f.hash)
                    && !known_names.contains(&commands::getdis::normalize_frame_key(&f.name))
            })
            .collect();
        let total_new = fresh.len();
        if fresh.is_empty() {
            return Reply::Text(format!(
                "✅ Đã có đủ khung mới nhất — tổng {} khung, không còn khung mới trên web Dis.",
                commands::autocmds::stk_total_frames()
            ));
        }
        fresh.truncate(limit);
        // 3) Tải song song các khung mới (CDN Discord trước, elwey sau).
        // Tên file local theo hash (không theo id) để id gán sau không
        // lệch với file đã tải khi 2 lần /get dis chạy đua nhau.
        let decor_dir = decor_cache_dir();
        let mut set = tokio::task::JoinSet::new();
        for f in &fresh {
            let http = self.http.clone();
            let dir = decor_dir.clone();
            let file = format!("a_{}.png", f.hash);
            let cdn_url = commands::getdis::elwey_frame_url_cdn(&f.hash);
            let elwey_url = commands::getdis::elwey_frame_url_elwey(&f.hash);
            let hash = f.hash.clone();
            set.spawn(async move {
                let r = fetch_decor_frame_bytes(&http, &dir, &file, &cdn_url, 0).await;
                let r = match r {
                    Ok(b) => Ok(b),
                    Err(_) => {
                        fetch_decor_frame_bytes(&http, &dir, &file, &elwey_url, 0).await
                    }
                };
                (hash, r)
            });
        }
        let mut downloaded: Vec<String> = Vec::new();
        while let Some(r) = set.join_next().await {
            if let Ok((hash, Ok(_))) = r {
                downloaded.push(hash);
            }
        }
        timer.stage("fetch-frames");
        if downloaded.is_empty() {
            return Reply::Text(
                "❌ Không tải được khung mới nào từ web Dis (mạng lỗi hoặc ảnh hỏng). Thử lại sau ít phút."
                    .to_string(),
            );
        }
        // 4) Gán mục + gộp vào overlay.
        let by_hash: std::collections::HashMap<String, &commands::getdis::ElweyFrame> =
            listed.iter().map(|f| (f.hash.clone(), f)).collect();
        let mut new_frames: Vec<commands::autocmds::NewStkFrame> = Vec::new();
        for hash in &downloaded {
            let Some(ef) = by_hash.get(hash) else {
                continue;
            };
            let category_id =
                commands::getdis::match_stk_category(&ef.name, &ef.collection).unwrap_or(0);
            let (new_category_name, new_category_icon) = if category_id == 0 {
                (
                    ef.collection.clone(),
                    commands::getdis::new_category_icon(&ef.collection).to_string(),
                )
            } else {
                (String::new(), String::new())
            };
            let cat_icon = commands::autocmds::stk_category_view(category_id)
                .map(|c| c.icon)
                .unwrap_or_else(|| "✨".to_string());
            new_frames.push(commands::autocmds::NewStkFrame {
                hash: hash.clone(),
                name: ef.name.clone(),
                // `vi` DỊCH từ tên Anh bằng vốn từ catalog tĩnh (xem
                // `stk_translate_frame_name`): trước đây copy y nguyên
                // tên Anh nên khung fetch về (id 221+) không có tên
                // Việt. Từ chưa biết thì giữ tên gốc, không bịa.
                vi: commands::autocmds::stk_translate_frame_name(&ef.name),
                // Tên file tạm theo hash (lúc tải chưa biết id);
                // merge_stk_overlay_frames đổi lại thành
                // `{id}_a_{hash}.png` khi gán id (xem mẫu
                // getdis::stk_overlay_file_name).
                file: format!("a_{hash}.png"),
                icon: cat_icon,
                url: commands::getdis::elwey_frame_url_cdn(hash),
                category_id,
                new_category_name,
                new_category_icon,
            });
        }
        let added = match commands::autocmds::stk_overlay_add_new(new_frames) {
            Ok(r) => r,
            Err(e) => return Reply::Text(format!("❌ Lưu khung mới lỗi: {e}")),
        };
        if added.added.is_empty() {
            return Reply::Text(
                "⚠️ Không thêm được khung nào (toàn bộ đã có sẵn). Thử lại sau ít phút."
                    .to_string(),
            );
        }
        timer.stage("save");
        // 5) Thẻ Canvas kết quả.
        let total = commands::autocmds::stk_total_frames();
        let remaining = total_new.saturating_sub(added.added.len());
        let frames_json: Vec<serde_json::Value> = added
            .added
            .iter()
            .map(|f| {
                let cat_name = commands::autocmds::stk_category_view(f.category_id)
                    .map(|c| c.name)
                    .unwrap_or_default();
                serde_json::json!({
                    "id": f.id,
                    "name": f.name,
                    "category": cat_name,
                })
            })
            .collect();
        let new_cats_json: Vec<serde_json::Value> = added
            .new_categories
            .iter()
            .map(|c| serde_json::json!({ "id": c.id, "name": c.name }))
            .collect();
        let spec = serde_json::json!({
            "type": "stk-get-result",
            "added": added.added.len(),
            "total": total,
            "remaining": remaining,
            "frames": frames_json,
            "newCategories": new_cats_json,
        });
        let path = match Self::render_jpeg_to_temp_for_group(
            format!("stk-get-{}.jpg", _now_ms()),
            spec, thread_id
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return Reply::Text(format!("❌ Vẽ thẻ kết quả lỗi: {e}")),
        };
        schedule_cleanup(path.clone());
        timer.stage("render");
        let (name_opt, _, _) = self.requester_profile(uid_from).await;
        let name = name_opt.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
            if uid_from.trim().is_empty() {
                "Bạn".to_string()
            } else {
                uid_from.to_string()
            }
        });
        let tag = format!("@{name}");
        let text = format!(
            "{tag}\n✅ Đã thêm {} khung Discord mới — tổng {total} khung.",
            added.added.len()
        );
        if uid_from.trim().is_empty() {
            return Reply::Attachment { text, file: path };
        }
        let mention = zalo::SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        };
        Reply::AttachmentWithMentions {
            text,
            file: path,
            mentions: vec![mention],
        }
    }

    /// Ghép khung Discord vào ảnh/sticker được reply (hoặc avatar người
    /// gửi) rồi upload & gửi custom sticker WebP lên Zalo (/stk dis <1-168, 201-220>).
    ///
    /// Viết lại GỌN theo code Python gốc của user (`handle_stk_dis` +
    /// `process_discord_decor`): reaction ⏳ ngay → lấy URL media từ
    /// tin reply (không có thì avatar người gọi) → 404 thì fallback
    /// avatar → ghép khung (khung APNG động giữ nguyên animation,
    /// nền trong suốt) → upload lấy `fileUrl` gốc + watermark →
    /// `sendCustomSticker` (animation = static, 512x512) → reply
    /// SUCCESS (xanh đậm gạch chân) + reaction ✅. Lỗi báo rõ về nhóm.
    /// Resolve nguồn media cho /stk — DÙNG CHUNG cho `dis` và `nhay`
    /// (cùng 1 đường, cùng thứ tự Python `extract_media_url_from_quote`):
    /// ảnh/sticker/video được reply trước, không có thì avatar người
    /// gọi; ảnh reply 404 (hết hạn) thì fallback sang avatar.
    /// `usage` là gợi ý cú pháp khi không có nguồn nào (vd
    /// "/stk dis <1-168, 201-220>"). Trả (bytes, content-type) khi thành công,
    /// hoặc TEXT ĐẦY ĐỦ để trả thẳng cho user khi lỗi (đúng câu
    /// `process_stk` vẫn dùng, kể cả câu "ảnh hết hạn" khi 404 mà
    /// avatar cũng không lấy được).
    async fn load_stk_source(
        &self,
        bot: &ZaloBot,
        uid_from: &str,
        quoted: Option<&commands::QuotedMedia>,
        usage: &str,
    ) -> Result<(Vec<u8>, String), String> {
        // Nguồn media: đúng thứ tự Python `extract_media_url_from_quote`
        // (webp → video → image → file — `url_for_sticker` đã khớp).
        let quoted_url = quoted
            .and_then(|q| q.url_for_sticker())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut source_url = quoted_url.clone();
        let mut using_avatar = false;
        if source_url.is_none() && !uid_from.is_empty() {
            let (_, avatar, _) = self.requester_profile(uid_from).await;
            if !avatar.trim().is_empty() {
                source_url = Some(avatar);
                using_avatar = true;
            }
        }
        let Some(source_url) = source_url else {
            return Err(format!(
                "⚠️ Không tìm thấy ảnh hoặc sticker trong tin nhắn được reply!\n👉 Hãy Reply vào ảnh/sticker của bạn rồi gõ: {usage}."
            ));
        };
        // Avatar người gọi đi qua cache bytes + fail-fast 5s (slow3);
        // ảnh reply giữ đường tải thường (không cache theo uid).
        let first = if using_avatar {
            self.download_avatar_bytes(bot, uid_from, &source_url)
                .await
                .map(|b| (b, String::new()))
        } else {
            self.download_stk_source(bot, &source_url).await
        };
        // Ảnh được reply hết hạn/không còn (HTTP 404) thì fallback sang
        // avatar người gọi như Python (trước đây lỗi 404 là dừng luôn
        // dù avatar vẫn lấy được).
        let outcome: Result<(Vec<u8>, String), String> = match first {
            Ok(v) => Ok(v),
            Err(e) => {
                if quoted_url.is_some() && is_stk_not_found_error(&e) && !uid_from.is_empty() {
                    let (_, avatar, _) = self.requester_profile(uid_from).await;
                    match avatar.trim().is_empty() {
                        true => Err(format!(
                            "Tải ảnh gốc lỗi: {e}. Không lấy được avatar để thay thế."
                        )),
                        false => match self
                            .download_avatar_bytes(bot, uid_from, avatar.trim())
                            .await
                            .map(|b| (b, String::new()))
                        {
                            Ok(v) => Ok(v),
                            Err(e2) => Err(format!(
                                "Tải ảnh gốc lỗi: {e}. Avatar thay thế cũng lỗi: {e2}"
                            )),
                        },
                    }
                } else {
                    Err(format!("Tải ảnh gốc lỗi: {e}"))
                }
            }
        };
        match outcome {
            Ok(v) => Ok(v),
            Err(err_text) => {
                // Hết hạn mà avatar cũng không lấy được → báo rõ như Python.
                if is_stk_not_found_error(&err_text) && !using_avatar {
                    Err(
                        "⚠️ Ảnh/Sticker này đã hết hạn lưu trữ trên máy chủ Zalo (404 Not Found do cache đã bị xóa).\n👉 Vui lòng gửi lại ảnh mới vào nhóm rồi Reply lại để tạo khung!"
                            .to_string(),
                    )
                } else {
                    Err(format!("❌ {err_text}"))
                }
            }
        }
    }

    /// Gửi text SUCCESS của /stk (dis/nhay) kèm mention thật + JOHNTRAN
    /// ngay dưới tag (quy ước bot), SUCCESS tô xanh đậm gạch chân.
    /// `succ_text` đã build sẵn theo mẫu "@tag\nJOHNTRAN\nSUCCESS\n...".
    async fn reply_stk_success(
        &self,
        bot: &ZaloBot,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        tag: &str,
        succ_text: &str,
    ) -> Reply {
        // JOHNTRAN chèn dưới dòng tag nên span SUCCESS dịch xuống thêm
        // "JOHNTRAN\n" = 9 đơn vị UTF-16.
        let off_success = tag.encode_utf16().count() + 1 + 9; // sau "@tag\nJOHNTRAN\n"
        let style_json = serde_json::json!({
            "styles": [{ "start": off_success, "len": 7, "st": "c_15a85f,b,u" }],
            "ver": 0,
        })
        .to_string();
        let mention = zalo::SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        };
        match bot
            .send_styled_text(thread_id, succ_text, &[mention.clone()], &style_json, is_group)
            .await
        {
            Ok(_) => Reply::None,
            Err(_) => Reply::TextWithMentions {
                text: succ_text.to_string(),
                mentions: vec![mention],
            },
        }
    }

    async fn process_stk(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        quoted: Option<&commands::QuotedMedia>,
        decoration_id: u32,
        msg_id: Option<&str>,
        cli_msg_id: Option<&str>,
        tagged_uid: Option<&str>,
        success_note: Option<String>,
        recolor: bool,
        transform: Option<media::sticker_composite::DecorTransform>,
    ) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("❌ Bot chưa đăng nhập Zalo.".to_string());
        };
        let Some(decor) = commands::autocmds::stk_decoration(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };
        let Some(frame_url) = commands::autocmds::stk_frame_url(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };

        // Reaction ⏳ ngay như Python (best-effort, không có msg id thì thôi).
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("⏳", mid, cid, thread_id, is_group).await;
        }

        // Nguồn media: đúng thứ tự Python `extract_media_url_from_quote`
        // (webp → video → image → file — `url_for_sticker` đã khớp).
        let quoted_url = quoted
            .and_then(|q| q.url_for_sticker())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        // Ưu tiên nguồn: ảnh/video reply > avatar người được tag >
        // avatar mình. `avatar_uid` là uid lấy avatar (tag khác mình
        // thì lấy avatar người đó, không lấy avatar mình).
        let avatar_uid = tagged_uid
            .filter(|u| !u.is_empty())
            .unwrap_or(uid_from);
        let is_tagged_other = tagged_uid
            .map(|u| !u.is_empty() && u != uid_from)
            .unwrap_or(false);
        let mut source_url = quoted_url.clone();
        let mut using_avatar = false;
        let mut tagged_display = String::new();
        let mut tagged_avatar_missing = false;
        if source_url.is_none() && !avatar_uid.is_empty() {
            let (name_opt, avatar, _) = self.requester_profile(avatar_uid).await;
            if is_tagged_other {
                tagged_display = name_opt.unwrap_or_default();
                if tagged_display.trim().is_empty() {
                    tagged_display = avatar_uid.to_string();
                }
            }
            if !avatar.trim().is_empty() {
                source_url = Some(avatar);
                using_avatar = true;
            } else if is_tagged_other {
                // Tag người khác mà không lấy được avatar → báo rõ,
                // KHÔNG fallback lén sang avatar mình.
                tagged_avatar_missing = true;
            }
        }
        if tagged_avatar_missing {
            return Reply::Text(format!(
                "❌ Không lấy được avatar của @{tagged_display}. Người này có thể chưa đặt avatar Zalo hoặc bot không xem được hồ sơ của họ."
            ));
        }
        let Some(source_url) = source_url else {
            return Reply::Text(format!(
                "⚠️ Không tìm thấy ảnh hoặc sticker trong tin nhắn được reply!\n👉 Hãy Reply vào ảnh/sticker của bạn rồi gõ: /stk dis <1-{}>.",
                commands::autocmds::stk_total_frames()
            ));
        };

        // Tải ảnh gốc + khung SONG SONG (timeout 10s như Python).
        // Nguồn resolve qua `load_stk_source` (dùng chung với nhay).
        let usage = format!(
            "/stk dis <1-{}>",
            commands::autocmds::stk_total_frames()
        );
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            &format!("stk#{decoration_id}"),
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        // Đường này upload sticker trực tiếp rồi mới trả text "SUCCESS"
        // nên luôn tính ngưỡng card (2s) — xem mark_card.
        timer.mark_card();
        let source_fut = async {
            // Avatar người gọi đi qua cache bytes + fail-fast 5s (slow3);
            // ảnh reply giữ đường tải thường (không cache theo uid).
            let first = if using_avatar {
                self.download_avatar_bytes(&bot, avatar_uid, &source_url)
                    .await
                    .map(|b| (b, String::new()))
            } else {
                self.download_stk_source(&bot, &source_url).await
            };
            match first {
                Ok(v) => Ok(v),
                Err(e) => {
                    if quoted_url.is_some() && is_stk_not_found_error(&e) && !avatar_uid.is_empty() {
                        // Ảnh reply 404 → fallback sang avatar (người
                        // được tag nếu có, không thì người gọi).
                        let (_, avatar, _) = self.requester_profile(avatar_uid).await;
                        match avatar.trim().is_empty() {
                            true => Err(format!(
                                "Tải ảnh gốc lỗi: {e}. Không lấy được avatar để thay thế."
                            )),
                            false => match self
                                .download_avatar_bytes(&bot, avatar_uid, avatar.trim())
                                .await
                                .map(|b| (b, String::new()))
                            {
                                Ok(v) => Ok(v),
                                Err(e2) => Err(format!(
                                    "Tải ảnh gốc lỗi: {e}. Avatar thay thế cũng lỗi: {e2}"
                                )),
                            },
                        }
                    } else {
                        Err(format!("Tải ảnh gốc lỗi: {e}"))
                    }
                }
            }
        };
        // Khung Discord lưu LOCAL (quyết định user 2026-11-27 ~07:52:
        // tải 1 lần rồi dùng lại — xem `fetch_decor_frame_bytes`).
        // Giữ `decor_dir` sống qua `join!` (mượn tạm sẽ bị drop).
        let decor_dir = decor_cache_dir();
        let decor_file = decor.file.to_string();
        let frame_fut = fetch_decor_frame_bytes(
            &self.http,
            &decor_dir,
            &decor_file,
            &frame_url,
            decoration_id,
        );
        let (source_bytes, frame_bytes) = tokio::join!(source_fut, frame_fut);
        let (source_bytes, _source_content_type) = match source_bytes {
            Ok(v) => v,
            Err(text) => return Reply::Text(text),
        };
        let frame_bytes = match frame_bytes {
            Ok(b) => b,
            Err(e) => return Reply::Text(format!("❌ {e}")),
        };
        timer.stage("fetch");
        self.finish_stk(
            &bot,
            thread_id,
            is_group,
            uid_from,
            decoration_id,
            source_bytes,
            frame_bytes,
            msg_id,
            cli_msg_id,
            success_note,
            recolor,
            transform,
            timer,
        )
        .await
    }

    /// Đuôi chung của /stk: ghép khung (kể cả recolor) → upload →
    /// gửi custom sticker → báo SUCCESS. Dùng chung cho /stk thường,
    /// /stk random và /stk đôi (đôi đưa nguồn là ảnh 2 avatar đã ghép).
    /// `frame_bytes`: khung đã tải; `success_note`: dòng ghi chú thêm
    /// sau SUCCESS (vd "🎲 Khung ngẫu nhiên #N"); `recolor`: hue-shift
    /// khung ngẫu nhiên khi chế độ random màu của nhóm đang BẬT;
    /// `transform`: `/stk to|nhỏ|xoay` — biến đổi khung trước khi
    /// ghép (sau recolor); None = giữ nguyên.
    async fn finish_stk(
        &self,
        bot: &ZaloBot,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        decoration_id: u32,
        source_bytes: Vec<u8>,
        frame_bytes: Vec<u8>,
        msg_id: Option<&str>,
        cli_msg_id: Option<&str>,
        success_note: Option<String>,
        recolor: bool,
        transform: Option<media::sticker_composite::DecorTransform>,
        mut timer: DispatchTimer,
    ) -> Reply {
        let Some(decor) = commands::autocmds::stk_decoration(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };
        timer.stage("fetch");

        // Ghi file tạm cho nguồn (chỉ dùng khi nguồn là video: ffmpeg
        // lấy 1 frame) rồi ghép trong spawn_blocking để không chặn
        // đường trả lời (Python chạy trong daemon thread).
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let source_path =
            std::env::temp_dir().join(format!("stk-src-{decoration_id}-{ts}.bin"));
        if let Err(e) = std::fs::write(&source_path, &source_bytes) {
            return Reply::Text(format!("❌ Ghi file ảnh gốc lỗi: {e}"));
        }
        schedule_cleanup(source_path.clone());

        // Recolor: góc hue-shift ngẫu nhiên 60..=300° khi chế độ
        // random màu của nhóm đang BẬT; TẮT thì giữ màu gốc.
        let hue_shift = if recolor {
            Some(media::sticker_composite::random_recolor_shift_degrees())
        } else {
            None
        };
        let composited = match tokio::task::spawn_blocking(move || {
            media::sticker_composite::compose_sticker_with_transform(
                &source_bytes,
                &frame_bytes,
                decoration_id,
                Some(&source_path),
                hue_shift,
                transform,
            )
        })
        .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return Reply::Text(format!("❌ Ghép khung #{decoration_id} lỗi: {e}"))
            }
            Err(e) => {
                return Reply::Text(format!("❌ Lỗi xử lý ảnh khung #{decoration_id}: {e}"))
            }
        };
        timer.stage("compose");
        // Chẩn đoán để phân biệt lỗi ghép vs lỗi upload/gửi khi user
        // báo sticker không có hiệu ứng: ghép đúng thì frames>1 (khung
        // động), animated=true, size>0. Dán dòng này kèm
        // [stk-upload-diag] khi báo lỗi.
        eprintln!(
            "[stk-compose] decor=#{decoration_id} frames={} animated={} size={}B",
            composited.frame_count, composited.animated, composited.size
        );

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("stk-{decoration_id}-{ts}.webp"));
        if let Err(e) = std::fs::write(&path, &composited.bytes) {
            return Reply::Text(format!("❌ Ghi file sticker lỗi: {e}"));
        }
        schedule_cleanup(path.clone());

        let path_str = path.to_string_lossy().to_string();
        // Upload/gửi qua API Zalo trước đây không timeout — treo vô hạn
        // thì /stk treo theo. Chặn 30s mỗi bước.
        // Upload/gửi qua API Zalo trước đây không timeout — treo vô hạn
        // thì /stk treo theo. Chặn 30s mỗi bước. CHỈ 1 lần upload (đúng
        // JS `processSticker`): lần upload tĩnh thứ 2 (c5321bdc, slow2
        // song song hóa bằng join!) đã bỏ — cùng 1 URL cho cả 2 field.
        let uploaded = match tokio::time::timeout(
            Duration::from_secs(30),
            bot.upload_sticker_image(&path_str, thread_id, is_group),
        )
        .await
        {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return Reply::Text(format!("❌ Upload sticker lỗi: {e}")),
            Err(_) => return Reply::Text("❌ Upload sticker quá 30 giây.".to_string()),
        };
        timer.stage("upload");
        // Server không trả fileUrl/oriUrl cho upload sticker (log live
        // [stk-upload-diag] 2026-11-28) nên `pick_*` lấy biến thể tốt
        // nhất còn lại: normalUrl trước hdUrl (đúng JS `processSticker`;
        // hdUrl CHẾT theo live 19:04 — tĩnh + nền trắng). Log TÊN field
        // đã chọn (không log giá trị URL). URL gửi đi dựng qua
        // `sticker_send_url` = `build_sticker_url(..., force_webp=true)`
        // đúng JS (ép đuôi `.webp` + `?sticker.webp`, không watermark).
        let Some((pick_field, file_url)) =
            zalo::client::pick_sticker_original_url_field(&uploaded)
        else {
            return Reply::Text("❌ Server không trả về URL sticker sau khi upload.".to_string());
        };
        eprintln!("[stk-upload-diag] pick={pick_field}");
        // Đúng JS `processSticker`: CÙNG 1 URL cho cả `staticImgUrl`
        // lẫn `animationImgUrl` — JS gửi normalUrl đã ép `.webp` cho
        // cả 2 field và sticker động cả PC lẫn điện thoại. Tách URL
        // tĩnh riêng (c5321bdc) tốn thêm 1 lần upload 3-12s (live
        // 19:02-19:06: dis 200 vượt COMMAND_TIMEOUT 25s vì 2 lần
        // upload) mà vẫn tĩnh cả 2 đầu — bỏ tách, chỉ 1 lần upload.
        // Khung tĩnh thì output vốn đã tĩnh nên cùng URL vẫn đúng.
        let sticker_url = sticker_send_url(&file_url);
        match tokio::time::timeout(
            Duration::from_secs(30),
            bot.send_custom_sticker_url(
                &sticker_url,
                Some(&sticker_url),
                thread_id,
                is_group,
                None,
                288,
                288,
                0,
            ),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Reply::Text(format!("❌ Gửi sticker lỗi: {e}")),
            Err(_) => return Reply::Text("❌ Gửi sticker quá 30 giây.".to_string()),
        }
        timer.stage("send");
        // Đếm lượt dùng cho /stk top (best-effort: lỗi ghi chỉ log).
        self.record_stk_use(thread_id, decoration_id).await;

        // Báo SUCCESS như Python: "@tag\nSUCCESS\nĐã thêm khung Discord
        // [Tên - tên Việt]", SUCCESS tô xanh đậm gạch chân. Reaction ✅
        // trước khi báo như Python.
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("✅", mid, cid, thread_id, is_group).await;
        }
        // Tên người gọi: dùng lại tên đã lấy ở đầu (requester_profile
        // đã ghi vào user_cache khi lấy avatar / fallback 404) hoặc từ
        // lệnh trước — requester_name đọc cache trước, chỉ gọi mạng khi
        // chưa có. Không gọi requester_profile lần nữa (thêm 1
        // get_user_info sau send, đuôi +343–1306ms).
        let name = self.requester_name(uid_from).await;
        let name = if name.trim().is_empty() || name == uid_from {
            "Bạn".to_string()
        } else {
            name
        };
        let tag = format!("@{name}");
        let decor_display = if decor.vi.is_empty() {
            decor.name.to_string()
        } else {
            format!("{} - {}", decor.name, decor.vi)
        };
        let mut succ_text = format!("{tag}\nJOHNTRAN\nSUCCESS\nĐã thêm khung Discord [{decor_display}]");
        // Ghi chú thêm: khung ngẫu nhiên / màu ngẫu nhiên (recolor) —
        // append sau dòng SUCCESS nên không lệch span style của SUCCESS.
        let mut note = success_note.unwrap_or_default();
        if hue_shift.is_some() {
            if !note.is_empty() {
                note.push_str(" · ");
            }
            note.push_str("🎨 Màu ngẫu nhiên");
        }
        if !note.is_empty() {
            succ_text.push_str(&format!("\n{note}"));
        }
        self.reply_stk_success(&bot, thread_id, is_group, uid_from, &tag, &succ_text)
            .await
    }

    /// `/stk nhay <số>`: khung tĩnh thành nhấp nháy, xuất GIF.
    /// Resolve nguồn Y HỆT `process_stk` (reply → avatar → 404
    /// fallback) qua `load_stk_source`; ghép bằng `compose_nhay_gif`
    /// (16 frame × 100ms, vòng lặp 1.6s, ≤480 KiB); gửi bằng đường
    /// GIF sẵn có của bot (`ZaloBot::send_gif` — cùng đường autosend
    /// và `/tt dk` dùng), rồi báo SUCCESS kèm mention như `dis`.
    async fn process_stk_nhay(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        quoted: Option<&commands::QuotedMedia>,
        decoration_id: u32,
        msg_id: Option<&str>,
        cli_msg_id: Option<&str>,
    ) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("❌ Bot chưa đăng nhập Zalo.".to_string());
        };
        let Some(decor) = commands::autocmds::stk_decoration(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };
        let Some(frame_url) = commands::autocmds::stk_frame_url(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };

        // Reaction ⏳ ngay như Python (best-effort, không có msg id thì thôi).
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("⏳", mid, cid, thread_id, is_group).await;
        }

        // Tải ảnh gốc + khung SONG SONG như `process_stk`.
        let usage = format!(
            "/stk nhay <1-{}>",
            commands::autocmds::stk_total_frames()
        );
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            &format!("stk-nhay#{decoration_id}"),
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        // Đường này gửi GIF trực tiếp rồi mới trả text "SUCCESS" nên
        // luôn tính ngưỡng card (2s) — xem mark_card.
        timer.mark_card();
        let source_fut = self.load_stk_source(&bot, uid_from, quoted, &usage);
        // Giữ `decor_dir` sống qua `join!` (mượn tạm sẽ bị drop).
        let decor_dir = decor_cache_dir();
        let decor_file = decor.file.to_string();
        let frame_fut = fetch_decor_frame_bytes(
            &self.http,
            &decor_dir,
            &decor_file,
            &frame_url,
            decoration_id,
        );
        let (source_bytes, frame_bytes) = tokio::join!(source_fut, frame_fut);
        let (source_bytes, _source_content_type) = match source_bytes {
            Ok(v) => v,
            Err(text) => return Reply::Text(text),
        };
        let frame_bytes = match frame_bytes {
            Ok(b) => b,
            Err(e) => return Reply::Text(format!("❌ {e}")),
        };
        timer.stage("fetch");

        // Ghi file tạm cho nguồn (chỉ dùng khi nguồn là video: ffmpeg
        // trích nhiều frame) rồi ghép trong spawn_blocking để không
        // chặn đường trả lời.
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let source_path =
            std::env::temp_dir().join(format!("stk-nhay-src-{decoration_id}-{ts}.bin"));
        if let Err(e) = std::fs::write(&source_path, &source_bytes) {
            return Reply::Text(format!("❌ Ghi file ảnh gốc lỗi: {e}"));
        }
        schedule_cleanup(source_path.clone());

        let composited = match tokio::task::spawn_blocking(move || {
            media::sticker_composite::compose_nhay_gif(
                &source_bytes,
                &frame_bytes,
                decoration_id,
                Some(&source_path),
            )
        })
        .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return Reply::Text(format!("❌ Làm khung nhấp nháy #{decoration_id} lỗi: {e}"))
            }
            Err(e) => {
                return Reply::Text(format!(
                    "❌ Lỗi xử lý ảnh khung nhấp nháy #{decoration_id}: {e}"
                ))
            }
        };
        timer.stage("compose");
        // Chẩn đoán để phân biệt lỗi ghép vs lỗi gửi: ghép đúng thì
        // frames=16 (hoặc 8 khi hạ frame), loop_ms=1600, size>0.
        eprintln!(
            "[stk-nhay-compose] decor=#{decoration_id} frames={} loop_ms={} size={}B",
            composited.frame_count, composited.loop_ms, composited.size
        );

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("stk-nhay-{decoration_id}-{ts}.gif"));
        if let Err(e) = std::fs::write(&path, &composited.bytes) {
            return Reply::Text(format!("❌ Ghi file GIF lỗi: {e}"));
        }
        schedule_cleanup(path.clone());

        let path_str = path.to_string_lossy().to_string();
        // Upload/gửi qua API Zalo trước đây không timeout — treo vô hạn
        // thì /stk treo theo. Chặn 30s như `process_stk`.
        match tokio::time::timeout(
            Duration::from_secs(30),
            bot.send_gif(thread_id, &path_str, "", is_group),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Reply::Text(format!("❌ Gửi GIF lỗi: {e}")),
            Err(_) => return Reply::Text("❌ Gửi GIF quá 30 giây.".to_string()),
        }
        timer.stage("send");

        // Đếm lượt dùng cho /stk top (như `finish_stk` của `dis`:
        // nhay/gif trước đây không đếm nên top thiếu lượt dùng).
        self.record_stk_use(thread_id, decoration_id).await;

        // Báo SUCCESS như `dis` (reaction ✅ trước khi báo).
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("✅", mid, cid, thread_id, is_group).await;
        }
        // Tên người gọi: requester_name đọc cache trước, chỉ gọi mạng
        // khi chưa có (như `process_stk`).
        let name = self.requester_name(uid_from).await;
        let name = if name.trim().is_empty() || name == uid_from {
            "Bạn".to_string()
        } else {
            name
        };
        let tag = format!("@{name}");
        let decor_display = if decor.vi.is_empty() {
            decor.name.to_string()
        } else {
            format!("{} - {}", decor.name, decor.vi)
        };
        let succ_text =
            commands::autocmds::stk_nhay_success_text(&tag, &decor_display, decoration_id);
        self.reply_stk_success(&bot, thread_id, is_group, uid_from, &tag, &succ_text)
            .await
    }

    /// `/stk gif <n>`: ghép khung rồi xuất FILE GIF ĐỘNG qua đường GIF
    /// riêng của bot (`ZaloBot::send_gif`, endpoint `gif?` — gửi qua
    /// đường ảnh thường bị Zalo flatten thành tĩnh). Nguồn: ảnh/video
    /// reply, không có thì avatar mình (như `dis`). Khung động APNG /
    /// video nhiều frame → GIF giữ chuyển động (dùng lại pipeline
    /// `compose_frames` chung với sticker WebP, chỉ khác encode).
    /// `send_gif` không mang mentions nên GIF gửi caption rỗng, text
    /// SUCCESS gửi riêng kèm mention thật của người gọi (y như `dis`).
    async fn process_stk_gif(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        quoted: Option<&commands::QuotedMedia>,
        decoration_id: u32,
        msg_id: Option<&str>,
        cli_msg_id: Option<&str>,
    ) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("❌ Bot chưa đăng nhập Zalo.".to_string());
        };
        let Some(decor) = commands::autocmds::stk_decoration(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };
        let Some(frame_url) = commands::autocmds::stk_frame_url(decoration_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{decoration_id}."));
        };

        // Reaction ⏳ ngay như `process_stk` (best-effort).
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("⏳", mid, cid, thread_id, is_group).await;
        }

        // Nguồn media: ảnh/video reply trước, không có thì avatar mình.
        let quoted_url = quoted
            .and_then(|q| q.url_for_sticker())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut source_url = quoted_url.clone();
        let mut using_avatar = false;
        if source_url.is_none() && !uid_from.is_empty() {
            let (_, avatar, _) = self.requester_profile(uid_from).await;
            if !avatar.trim().is_empty() {
                source_url = Some(avatar);
                using_avatar = true;
            }
        }
        let Some(source_url) = source_url else {
            return Reply::Text(format!(
                "⚠️ Không tìm thấy ảnh hoặc sticker trong tin nhắn được reply!\n👉 Hãy Reply vào ảnh/sticker của bạn rồi gõ: /stk gif <1-{}>.",
                commands::autocmds::stk_total_frames()
            ));
        };

        // Tải ảnh gốc + khung SONG SONG (timeout 10s như Python);
        // ảnh reply 404 thì fallback sang avatar người gọi.
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            &format!("stk-gif#{decoration_id}"),
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        timer.mark_card();
        let source_fut = async {
            let first = if using_avatar {
                self.download_avatar_bytes(&bot, uid_from, &source_url)
                    .await
                    .map(|b| (b, String::new()))
            } else {
                self.download_stk_source(&bot, &source_url).await
            };
            match first {
                Ok(v) => Ok(v),
                Err(e) => {
                    if quoted_url.is_some() && is_stk_not_found_error(&e) && !uid_from.is_empty() {
                        let (_, avatar, _) = self.requester_profile(uid_from).await;
                        match avatar.trim().is_empty() {
                            true => Err(format!(
                                "Tải ảnh gốc lỗi: {e}. Không lấy được avatar để thay thế."
                            )),
                            false => match self
                                .download_avatar_bytes(&bot, uid_from, avatar.trim())
                                .await
                                .map(|b| (b, String::new()))
                            {
                                Ok(v) => Ok(v),
                                Err(e2) => Err(format!(
                                    "Tải ảnh gốc lỗi: {e}. Avatar thay thế cũng lỗi: {e2}"
                                )),
                            },
                        }
                    } else {
                        Err(format!("Tải ảnh gốc lỗi: {e}"))
                    }
                }
            }
        };
        let decor_dir = decor_cache_dir();
        let decor_file = decor.file.to_string();
        let frame_fut = fetch_decor_frame_bytes(
            &self.http,
            &decor_dir,
            &decor_file,
            &frame_url,
            decoration_id,
        );
        let (source_bytes, frame_bytes) = tokio::join!(source_fut, frame_fut);
        let (source_bytes, _source_content_type) = match source_bytes {
            Ok(v) => v,
            Err(e) => {
                if is_stk_not_found_error(&e) && !using_avatar {
                    return Reply::Text(
                        "⚠️ Ảnh/Sticker này đã hết hạn lưu trữ trên máy chủ Zalo (404 Not Found do cache đã bị xóa).\n👉 Vui lòng gửi lại ảnh mới vào nhóm rồi Reply lại để tạo GIF!"
                            .to_string(),
                    );
                }
                return Reply::Text(format!("❌ {e}"));
            }
        };
        let frame_bytes = match frame_bytes {
            Ok(b) => b,
            Err(e) => return Reply::Text(format!("❌ {e}")),
        };
        timer.stage("fetch");

        // Ghi file tạm cho nguồn (chỉ dùng khi nguồn là video: ffmpeg
        // trích nhiều frame) rồi ghép trong spawn_blocking.
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let source_path =
            std::env::temp_dir().join(format!("stk-src-{decoration_id}-{ts}.bin"));
        if let Err(e) = std::fs::write(&source_path, &source_bytes) {
            return Reply::Text(format!("❌ Ghi file ảnh gốc lỗi: {e}"));
        }
        schedule_cleanup(source_path.clone());

        let composited = match tokio::task::spawn_blocking(move || {
            media::sticker_composite::compose_gif(
                &source_bytes,
                &frame_bytes,
                decoration_id,
                Some(&source_path),
            )
        })
        .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return Reply::Text(format!("❌ Ghép GIF khung #{decoration_id} lỗi: {e}"))
            }
            Err(e) => {
                return Reply::Text(format!("❌ Lỗi xử lý GIF khung #{decoration_id}: {e}"))
            }
        };
        timer.stage("compose");
        eprintln!(
            "[stk-gif] decor=#{decoration_id} frames={} animated={} size={}B",
            composited.frame_count, composited.animated, composited.size
        );

        // File tạm GIỮ đuôi .gif (đường gửi GIF nhận diện theo đuôi).
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("stk-{decoration_id}-{ts}.gif"));
        if let Err(e) = std::fs::write(&path, &composited.bytes) {
            return Reply::Text(format!("❌ Ghi file GIF lỗi: {e}"));
        }
        schedule_cleanup(path.clone());

        let path_str = path.to_string_lossy().to_string();
        // Gửi qua endpoint GIF riêng, chặn 30s (như upload sticker).
        // Caption rỗng: `send_gif` không mang mentions, text SUCCESS
        // có mention thật gửi riêng ngay sau (y như `/stk dis`).
        match tokio::time::timeout(
            Duration::from_secs(30),
            bot.send_gif(thread_id, &path_str, "", is_group),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Reply::Text(format!("❌ Gửi GIF lỗi: {e}")),
            Err(_) => return Reply::Text("❌ Gửi GIF quá 30 giây.".to_string()),
        }
        timer.stage("send");

        // Đếm lượt dùng cho /stk top (như `finish_stk` của `dis`:
        // gif/nhay trước đây không đếm nên top thiếu lượt dùng).
        self.record_stk_use(thread_id, decoration_id).await;

        // Báo SUCCESS như `/stk dis`: "@tag\nSUCCESS\nĐã tạo GIF khung
        // Discord [Tên - tên Việt]", SUCCESS tô xanh đậm gạch chân.
        // Reaction ✅ trước khi báo như Python.
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("✅", mid, cid, thread_id, is_group).await;
        }
        let name = self.requester_name(uid_from).await;
        let name = if name.trim().is_empty() || name == uid_from {
            "Bạn".to_string()
        } else {
            name
        };
        let tag = format!("@{name}");
        let decor_display = if decor.vi.is_empty() {
            decor.name.to_string()
        } else {
            format!("{} - {}", decor.name, decor.vi)
        };
        let succ_text = format!("{tag}\nJOHNTRAN\nSUCCESS\nĐã tạo GIF khung Discord [{decor_display}]");
        let off_success = tag.encode_utf16().count() + 1 + 9; // sau "@tag\nJOHNTRAN\n"
        let style_json = serde_json::json!({
            "styles": [{ "start": off_success, "len": 7, "st": "c_15a85f,b,u" }],
            "ver": 0,
        })
        .to_string();
        let mention = zalo::SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        };
        match bot
            .send_styled_text(thread_id, &succ_text, &[mention.clone()], &style_json, is_group)
            .await
        {
            Ok(_) => Reply::None,
            Err(_) => Reply::TextWithMentions {
                text: succ_text,
                mentions: vec![mention],
            },
        }
    }

    /// Đọc cờ random màu của nhóm: None (dữ liệu cũ / chưa từng bật)
    /// = TẮT (khác cờ game `!== false` — random màu mặc định TẮT để
    /// không đổi hành vi /stk dis hiện tại). Đọc lỗi → TẮT.
    async fn stk_random_mau_enabled(&self, thread_id: &str) -> bool {
        self.thread_store
            .get_data(thread_id)
            .await
            .map(|d| d.stk_random_mau_enabled.unwrap_or(false))
            .unwrap_or(false)
    }

    /// Bật/tắt chế độ random màu của nhóm — chỉ admin bot (cùng mức
    /// quyền on/off game: uid trong `config.admin_bot` — xem fun.rs
    /// `is_admin`). Trả TEXT như game on/off (không phải card). Lưu
    /// lỗi thì báo rõ thay vì nhận đã bật/tắt trong khi cờ chưa lưu.
    async fn set_stk_random_mau(
        &self,
        thread_id: &str,
        uid_from: &str,
        enabled: bool,
        cfg: &Config,
    ) -> Reply {
        if !Self::is_admin(cfg, uid_from) {
            return Reply::Text(ROLE_DENIED.to_string());
        }
        let mut data = self.thread_store.get_data(thread_id).await.unwrap_or_default();
        data.stk_random_mau_enabled = Some(enabled);
        if self.thread_store.set_data(thread_id, &data).await.is_err() {
            return Reply::Text(
                "❌ Không lưu được trạng thái random màu (lỗi ghi store). Thử lại sau."
                    .to_string(),
            );
        }
        if enabled {
            Reply::Text(
                "✅ Đã bật random màu trong nhóm này.\n👉 /stk dis <số> và /stk random sẽ đổi màu khung ngẫu nhiên."
                    .to_string(),
            )
        } else {
            Reply::Text(
                "🚫 Đã tắt random màu trong nhóm này.\n👉 Khung giữ màu gốc. Gõ /stk random mau on để bật lại."
                    .to_string(),
            )
        }
    }

    /// Cộng 1 lượt dùng cho khung `frame_id` vào đếm tuần của nhóm
    /// (cho /stk top). Best-effort: lỗi đọc/ghi chỉ log, không làm
    /// hỏng lệnh vừa ghép xong. Gọi sau khi gửi sticker thành công.
    async fn record_stk_use(&self, thread_id: &str, frame_id: u32) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let Ok(mut data) = self.thread_store.get_data(thread_id).await else {
            return;
        };
        let mut week = data.stk_top_week.unwrap_or(0);
        let mut counts = data.stk_top_counts.clone().unwrap_or_default();
        // Renumber khung 2026-12-03: đếm tuần hiện tại còn key theo id
        // gốc pre-renumber thì đổi sang id sau renumber 1 lần rồi ghi cờ
        // (migrate lười — chỉ nhóm nào có đếm cũ mới chạm; nhóm mới/chưa
        // có đếm thì cờ bật ngay, không tốn gì thêm).
        if data.stk_top_renumbered != Some(true) {
            counts = commands::autocmds::stk_migrate_top_counts_v1(&counts);
            data.stk_top_renumbered = Some(true);
        }
        // Dedup khung trùng màu 2026-12-05: đếm tuần hiện tại còn key
        // theo id cũ (1–200) thì đổi sang id mới 1–170, đếm của khung
        // trùng màu đã xoá dồn về khung gốc (migrate lười, 1 lần —
        // bảng dedup không idempotent nên cờ riêng `stk_top_deduped`
        // là bắt buộc, không dùng chung cờ renumber).
        if data.stk_top_deduped != Some(true) {
            counts = commands::autocmds::stk_migrate_top_counts(&counts);
            data.stk_top_deduped = Some(true);
        }
        // Dedup đợt 2 2026-12-05 (xoá thêm 2 khung trùng màu): đếm tuần
        // hiện tại còn key theo id đợt 1 (1–170) thì đổi sang id mới
        // 1–168, đếm của 2 khung xoá dồn về khung gốc (migrate lười,
        // 1 lần — cờ riêng `stk_top_deduped_v2`, như bảng dedup đợt 1).
        if data.stk_top_deduped_v2 != Some(true) {
            counts = commands::autocmds::stk_migrate_top_counts_v2(&counts);
            data.stk_top_deduped_v2 = Some(true);
        }
        commands::autocmds::stk_top_record(&mut counts, &mut week, now, frame_id);
        data.stk_top_week = Some(week);
        data.stk_top_counts = Some(counts);
        if let Err(e) = self.thread_store.set_data(thread_id, &data).await {
            eprintln!("[stk-top] ghi đếm lỗi: {e}");
        }
    }

    /// Vẽ 1 thẻ Canvas /stk (top / trạng thái random màu) rồi trả
    /// Attachment kèm caption bắt đầu bằng @tag + mention người gọi
    /// (mẫu `send_stk_category_table`; uid rỗng → Attachment không
    /// mention). Chỉ đọc store/render local, không gọi mạng (<1s).
    async fn send_stk_card(
        &self,
        thread_id: &str,
        uid_from: &str,
        timer_name: &str,
        spec: serde_json::Value,
        caption_for_tag: impl FnOnce(&str) -> String,
    ) -> Reply {
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            timer_name,
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        timer.mark_card();
        let path = match Self::render_jpeg_to_temp_for_group(
            format!("{timer_name}-{}.jpg", _now_ms()),
            spec, thread_id
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return Reply::Text(format!("❌ Vẽ thẻ lỗi: {e}")),
        };
        schedule_cleanup(path.clone());
        timer.stage("render");
        let (name_opt, _, _) = self.requester_profile(uid_from).await;
        let name = name_opt.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
            if uid_from.trim().is_empty() {
                "Bạn".to_string()
            } else {
                uid_from.to_string()
            }
        });
        let tag = format!("@{name}");
        let text = caption_for_tag(&tag);
        if uid_from.trim().is_empty() {
            return Reply::Attachment { text, file: path };
        }
        let mention = zalo::SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        };
        Reply::AttachmentWithMentions {
            text,
            file: path,
            mentions: vec![mention],
        }
    }

    /// /stk top — thẻ Canvas top khung dùng nhiều nhất tuần này
    /// (per-group, reset theo tuần — xem `stk_week_bucket`).
    async fn send_stk_top(&self, thread_id: &str, uid_from: &str) -> Reply {
        let (week, counts, renumbered, deduped, deduped_v2) = match self.thread_store.get_data(thread_id).await {
            Ok(d) => (d.stk_top_week, d.stk_top_counts, d.stk_top_renumbered, d.stk_top_deduped, d.stk_top_deduped_v2),
            Err(_) => (None, None, None, None, None),
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let current_week = commands::autocmds::stk_week_bucket(now);
        let entries: Vec<(u32, u64)> = match (week, counts) {
            (Some(w), Some(c)) if w == current_week => {
                // Renumber khung 2026-12-03 + dedup trùng màu 2026-12-05
                // (đợt 1 + đợt 2): đếm tuần hiện tại còn key theo id cũ
                // thì đổi sang id mới để hiển thị (chỉ đổi trong bộ nhớ —
                // ghi đĩa + ghi cờ do `record_stk_use` lo ở lần ghép tiếp
                // theo; cờ đã bật thì không đổi nữa). Ba bước: v1 (id gốc
                // -> id renumber) rồi dedup đợt 1 (id renumber -> id đợt 1,
                // 1–170) rồi dedup đợt 2 (id đợt 1 -> id mới 1–168).
                let c = if renumbered != Some(true) {
                    commands::autocmds::stk_migrate_top_counts_v1(&c)
                } else {
                    c
                };
                let c = if deduped != Some(true) {
                    commands::autocmds::stk_migrate_top_counts(&c)
                } else {
                    c
                };
                let c = if deduped_v2 != Some(true) {
                    commands::autocmds::stk_migrate_top_counts_v2(&c)
                } else {
                    c
                };
                commands::autocmds::stk_top_sorted(&c, commands::autocmds::STK_TOP_LIMIT)
            }
            _ => Vec::new(),
        };
        let total: u64 = entries.iter().map(|(_, c)| c).sum();
        let shown = entries.len();
        let entries_json: Vec<serde_json::Value> = entries
            .iter()
            .map(|(id, count)| {
                let decor = commands::autocmds::stk_decoration(*id);
                let name = decor
                    .map(|d| {
                        if d.vi.is_empty() {
                            d.name.to_string()
                        } else {
                            format!("{} - {}", d.name, d.vi)
                        }
                    })
                    .unwrap_or_default();
                serde_json::json!({"id": id, "name": name, "count": count})
            })
            .collect();
        let spec = serde_json::json!({
            "type": "stk-top",
            "total": total,
            "entries": entries_json,
        });
        self.send_stk_card(thread_id, uid_from, "stk-top", spec, move |tag| {
            commands::autocmds::stk_top_caption_text(tag, total, shown)
        })
        .await
    }

    /// /stk random mau (không on/off) — thẻ Canvas báo trạng thái
    /// BẬT/TẮT của chế độ random màu trong nhóm + cách bật/tắt.
    async fn send_stk_random_mau_status(
        &self,
        thread_id: &str,
        uid_from: &str,
    ) -> Reply {
        let enabled = self.stk_random_mau_enabled(thread_id).await;
        let (title, lines, footer) = if enabled {
            (
                "RANDOM MÀU: BẬT",
                vec![
                    "Chế độ đổi màu khung ngẫu nhiên đang BẬT trong nhóm này.",
                    "/stk dis <n> và /stk random sẽ đổi màu khung ngẫu nhiên.",
                    "Tắt: /stk random mau off (chỉ admin bot).",
                ],
                "/stk random vẫn chạy bình thường.",
            )
        } else {
            (
                "RANDOM MÀU: TẮT",
                vec![
                    "Chế độ đổi màu khung ngẫu nhiên đang TẮT trong nhóm này.",
                    "Khung giữ màu gốc như hiện tại.",
                    "Bật: /stk random mau on (chỉ admin bot).",
                ],
                "/stk random vẫn chạy bình thường.",
            )
        };
        let spec = serde_json::json!({
            "type": "stk-notice",
            "title": title,
            "lines": lines,
            "footer": footer,
        });
        self.send_stk_card(
            thread_id,
            uid_from,
            "stk-random-mau",
            spec,
            move |tag| {
                commands::autocmds::stk_random_mau_status_caption_text(tag, enabled)
            },
        )
        .await
    }

    /// Tải avatar cho /stk đôi: cache bytes + fail-fast 5s (như /stk
    /// thường). Trả (bytes, fallback): rỗng + true khi không lấy được
    /// (URL trống hoặc tải lỗi) — caller dùng nửa xám placeholder.
    async fn duo_avatar_bytes(&self, bot: &ZaloBot, uid: &str) -> (Vec<u8>, bool) {
        let (_, avatar, _) = self.requester_profile(uid).await;
        if avatar.trim().is_empty() {
            return (Vec::new(), true);
        }
        match self.download_avatar_bytes(bot, uid, avatar.trim()).await {
            Ok(b) => (b, false),
            Err(_) => (Vec::new(), true),
        }
    }

    /// /stk đôi — ghép avatar người gọi + người được tag (nửa trái /
    /// nửa phải) vào chung 1 khung rồi gửi sticker như /stk thường
    /// (kể cả recolor khi chế độ random màu đang BẬT — qua finish_stk
    /// nên đôi tự áp dụng cùng luật, không code riêng).
    async fn process_stk_duo(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        target_uid: Option<&str>,
        decoration_id: Option<u32>,
        msg_id: Option<&str>,
        cli_msg_id: Option<&str>,
    ) -> Reply {
        let Some(target_uid) = target_uid.filter(|u| !u.trim().is_empty()) else {
            return Reply::Text(commands::autocmds::stk_duo_usage_text());
        };
        if target_uid == uid_from {
            return Reply::Text(
                "⚠️ /stk đôi cần tag 1 người khác bạn. Gõ: /stk đôi @tên".to_string(),
            );
        }
        let frame_id = match decoration_id {
            Some(id) => id,
            None => commands::autocmds::stk_random_frame_id(),
        };
        let Some(decor) = commands::autocmds::stk_decoration(frame_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{frame_id}."));
        };
        let Some(frame_url) = commands::autocmds::stk_frame_url(frame_id) else {
            return Reply::Text(format!("❌ Không tìm thấy khung #{frame_id}."));
        };
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("❌ Bot chưa đăng nhập Zalo.".to_string());
        };
        if let (Some(mid), Some(cid)) = (msg_id, cli_msg_id) {
            let _ = bot.add_reaction("⏳", mid, cid, thread_id, is_group).await;
        }
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            &format!("stk-doi#{frame_id}"),
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        timer.mark_card();
        let (a_bytes, a_fallback) = self.duo_avatar_bytes(&bot, uid_from).await;
        let (b_bytes, b_fallback) = self.duo_avatar_bytes(&bot, target_uid).await;
        let mut caller_name = self.requester_name(uid_from).await;
        if caller_name.trim().is_empty() || caller_name == uid_from {
            caller_name = "Bạn".to_string();
        }
        let mut target_name = self.requester_name(target_uid).await;
        if target_name.trim().is_empty() || target_name == target_uid {
            target_name = "người được tag".to_string();
        }
        let mut fallback_note = String::new();
        if a_fallback || b_fallback {
            let who = match (a_fallback, b_fallback) {
                (true, true) => format!("{caller_name} và {target_name}"),
                (true, false) => caller_name.clone(),
                (false, true) => target_name.clone(),
                _ => unreachable!(),
            };
            fallback_note = format!(" (avatar {who} dùng ảnh mặc định)");
        }
        let decor_dir = decor_cache_dir();
        let decor_file = decor.file.to_string();
        let frame_bytes = match fetch_decor_frame_bytes(
            &self.http,
            &decor_dir,
            &decor_file,
            &frame_url,
            frame_id,
        )
        .await
        {
            Ok(b) => b,
            Err(e) => return Reply::Text(format!("❌ {e}")),
        };
        timer.stage("fetch");
        let duo_bytes = match tokio::task::spawn_blocking(move || {
            media::sticker_composite::compose_duo_source(&a_bytes, &b_bytes)
        })
        .await
        {
            Ok(b) => b,
            Err(e) => return Reply::Text(format!("❌ Ghép 2 avatar lỗi: {e}")),
        };
        let recolor = self.stk_random_mau_enabled(thread_id).await;
        let note = format!("👥 {caller_name} + {target_name}{fallback_note}");
        self.finish_stk(
            &bot,
            thread_id,
            is_group,
            uid_from,
            frame_id,
            duo_bytes,
            frame_bytes,
            msg_id,
            cli_msg_id,
            Some(note),
            recolor,
            None,
            timer,
        )
        .await
    }

    /// Dừng job spam đang chạy của nhóm (JS: /spam off).
    async fn stop_spam_job(&self, thread_id: &str) -> Reply {
        let job = self.spam_jobs.lock().await.remove(thread_id);
        match job {
            None => Reply::Text(commands::autocmds::spam_no_job_text()),
            Some(state) => {
                state.cancelled.store(true, Ordering::SeqCst);
                let count = *state.count.lock().await;
                Reply::Text(commands::autocmds::spam_stop_text(
                    count,
                    &state.times_text,
                ))
            }
        }
    }

    /// Dừng job spam sticker đang chạy của nhóm (JS: /spamsticker off).
    async fn stop_sticker_job(&self, thread_id: &str) -> Reply {
        let job = self.sticker_jobs.lock().await.remove(thread_id);
        match job {
            None => Reply::Text(commands::autocmds::sticker_no_job_text()),
            Some(state) => {
                state.cancelled.store(true, Ordering::SeqCst);
                let count = *state.count.lock().await;
                Reply::Text(commands::autocmds::sticker_stop_text(
                    count,
                    &state.times_text,
                ))
            }
        }
    }

    /// Đăng ký + chạy job spam tin nhắn (JS: startSerialJob trong spam.js):
    /// mỗi `delay_ms` gửi 1 tin (câu tự gõ hoặc ngẫu nhiên trong kho),
    /// kèm mention tag mục tiêu; đủ `times` (0 = vô hạn) thì gửi text
    /// hoàn thành; lỗi gửi thì gửi text lỗi rồi dừng; off chỉ đặt cờ
    /// dừng — task tự thoát lặng, không gửi thêm text hoàn thành.
    async fn start_spam_job(
        &self,
        thread_id: &str,
        is_group: bool,
        targets: Vec<String>,
        custom_message: Option<String>,
        sentence_pool: Vec<String>,
        times: i64,
        times_text: String,
        delay_ms: u64,
        start_text: String,
    ) -> Reply {
        let state = Arc::new(SpamJobState {
            count: Mutex::new(0),
            times_text: times_text.clone(),
            cancelled: AtomicBool::new(false),
        });
        {
            let mut jobs = self.spam_jobs.lock().await;
            if jobs.contains_key(thread_id) {
                return Reply::Text(
                    "⚠️ Spam đang chạy. Gõ /spam off để dừng.".to_string(),
                );
            }
            jobs.insert(thread_id.to_string(), state.clone());
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            self.spam_jobs.lock().await.remove(thread_id);
            return Reply::Text("⚠️ Lệnh spam cần bot đã đăng nhập Zalo.".to_string());
        };
        let thread_id_owned = thread_id.to_string();
        let jobs_map = self.spam_jobs.clone();
        let state_task = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                if state_task.cancelled.load(Ordering::SeqCst) {
                    break;
                }
                let count = *state_task.count.lock().await;
                if times != 0 && count >= times {
                    let _ = bot
                        .send_message(
                            &thread_id_owned,
                            &commands::autocmds::spam_complete_text(count),
                            is_group,
                        )
                        .await;
                    break;
                }
                if state_task.cancelled.load(Ordering::SeqCst) {
                    break;
                }
                let message = match &custom_message {
                    Some(m) => m.clone(),
                    None => sentence_pool
                        .choose(&mut rand::thread_rng())
                        .cloned()
                        .unwrap_or_else(|| "Hello".to_string()),
                };
                let (text, mentions) =
                    commands::autocmds::build_spam_text(&targets, &message);
                let send_mentions: Vec<SendMention> = mentions
                    .iter()
                    .map(|m| SendMention {
                        uid: m.uid.clone(),
                        pos: m.pos as i64,
                        len: m.len as i64,
                    })
                    .collect();
                let res = if send_mentions.is_empty() {
                    bot.send_message(&thread_id_owned, &text, is_group)
                        .await
                        .map(|_| ())
                } else {
                    bot.send_message_with_mentions(
                        &thread_id_owned,
                        &text,
                        &send_mentions,
                        is_group,
                    )
                    .await
                    .map(|_| ())
                };
                match res {
                    Ok(_) => {
                        *state_task.count.lock().await += 1;
                    }
                    Err(e) => {
                        println!("[spam] lỗi gửi: {e}");
                        let _ = bot
                            .send_message(
                                &thread_id_owned,
                                &commands::autocmds::spam_error_text(),
                                is_group,
                            )
                            .await;
                        break;
                    }
                }
            }
            // Dọn job khỏi map khi kết thúc (chỉ xóa khi vẫn là job này —
            // off đã xóa trước đó thì thôi).
            let mut jobs = jobs_map.lock().await;
            if let Some(cur) = jobs.get(&thread_id_owned) {
                if Arc::ptr_eq(cur, &state_task) {
                    jobs.remove(&thread_id_owned);
                }
            }
        });
        Reply::Text(start_text)
    }

    /// Đăng ký + chạy job spam sticker (JS: startSerialJob trong
    /// spamsticker.js): mỗi 1200ms gửi 1 sticker hiệu ứng ngẫu nhiên
    /// trong kho; đủ `times` (0 = vô hạn) thì gửi text hoàn thành; lỗi
    /// gửi thì gửi text lỗi rồi dừng.
    async fn start_sticker_job(
        &self,
        thread_id: &str,
        is_group: bool,
        pool: Vec<commands::autocmds::StickerRef>,
        times: i64,
        times_text: String,
        start_text: String,
    ) -> Reply {
        let state = Arc::new(SpamJobState {
            count: Mutex::new(0),
            times_text: times_text.clone(),
            cancelled: AtomicBool::new(false),
        });
        {
            let mut jobs = self.sticker_jobs.lock().await;
            if jobs.contains_key(thread_id) {
                return Reply::Text(
                    "⚠️ Spam sticker đang chạy trong nhóm này. Gõ /spamsticker off để dừng."
                        .to_string(),
                );
            }
            jobs.insert(thread_id.to_string(), state.clone());
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            self.sticker_jobs.lock().await.remove(thread_id);
            return Reply::Text(
                "⚠️ Lệnh spamsticker cần bot đã đăng nhập Zalo.".to_string(),
            );
        };
        let thread_id_owned = thread_id.to_string();
        let jobs_map = self.sticker_jobs.clone();
        let state_task = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(
                    commands::autocmds::SPAMSTICKER_SEND_DELAY_MS,
                ))
                .await;
                if state_task.cancelled.load(Ordering::SeqCst) {
                    break;
                }
                let count = *state_task.count.lock().await;
                if times != 0 && count >= times {
                    let _ = bot
                        .send_message(
                            &thread_id_owned,
                            &commands::autocmds::sticker_complete_text(count),
                            is_group,
                        )
                        .await;
                    break;
                }
                if state_task.cancelled.load(Ordering::SeqCst) {
                    break;
                }
                let Some(sticker) =
                    pool.choose(&mut rand::thread_rng()).cloned()
                else {
                    break;
                };
                let id = sticker.id.parse::<i64>().unwrap_or(0);
                let cate_id = sticker.cate_id.parse::<i64>().unwrap_or(0);
                match bot
                    .send_sticker(id, cate_id, sticker.type_, &thread_id_owned, is_group)
                    .await
                {
                    Ok(_) => {
                        *state_task.count.lock().await += 1;
                    }
                    Err(e) => {
                        println!("[spamsticker] lỗi gửi: {e}");
                        let _ = bot
                            .send_message(
                                &thread_id_owned,
                                &commands::autocmds::sticker_error_text(
                                    count, &times_text, &e,
                                ),
                                is_group,
                            )
                            .await;
                        break;
                    }
                }
            }
            let mut jobs = jobs_map.lock().await;
            if let Some(cur) = jobs.get(&thread_id_owned) {
                if Arc::ptr_eq(cur, &state_task) {
                    jobs.remove(&thread_id_owned);
                }
            }
        });
        Reply::Text(start_text)
    }

    /// Nạp (hoặc dùng lại) kho sticker hiệu ứng — port `build` trong
    /// core/stickerStore.js: lấy danh sách bộ từ stickers.zaloapp.com,
    /// xáo trộn, quét tối đa 24 bộ qua get_sticker_category_detail,
    /// chỉ giữ sticker hiệu ứng (is_effect_sticker) mà API gửi được
    /// (id/cateId phải là số). Kho còn hạn 30 phút thì dùng lại, không
    /// tải lại. Lỗi nạp kho → text lỗi đúng JS.
    async fn ensure_sticker_pool(
        &self,
    ) -> Result<Vec<commands::autocmds::StickerRef>, String> {
        {
            let guard = self.sticker_pool.lock().await;
            if let Some(c) = guard.as_ref() {
                if !c.stickers.is_empty()
                    && c.fetched_at.elapsed() < Duration::from_secs(30 * 60)
                {
                    return Ok(c.stickers.clone());
                }
            }
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            return Err(
                "⚠️ Lệnh spamsticker cần bot đã đăng nhập Zalo để nạp kho sticker."
                    .to_string(),
            );
        };
        let cate_ids =
            match commands::autocmds::fetch_sticker_catalog(&self.http).await {
                Ok(v) => v,
                Err(e) => {
                    return Err(commands::autocmds::spamsticker_build_error_text(&e))
                }
            };
        let mut ids = cate_ids.clone();
        ids.shuffle(&mut rand::thread_rng());
        let mut picked: Vec<commands::autocmds::StickerRef> = Vec::new();
        let mut log: Vec<String> = Vec::new();
        for cate_id in ids
            .iter()
            .take(commands::autocmds::STICKER_MAX_CATES)
        {
            let Ok(cate_num) = cate_id.parse::<i64>() else {
                log.push(format!("{cate_id}: LỖI cateId không phải số"));
                continue;
            };
            match bot.get_sticker_category_detail(cate_num).await {
                Ok(resp) => {
                    let entries = zalo::client::extract_sticker_entries(&resp);
                    let mut effects = 0usize;
                    for st in &entries {
                        let Some(parsed) = zalo::client::parse_sticker_entry(
                            st, cate_id,
                        ) else {
                            continue;
                        };
                        // effectId vắng mặt → fallback theo type (như JS);
                        // parse_sticker_entry đã mặc định effectId=0 nên
                        // phải đọc lại field thô để phân biệt.
                        let eff = st.get("effectId").and_then(|v| v.as_i64());
                        if !commands::autocmds::is_effect_sticker(
                            eff,
                            parsed.sticker_type,
                        ) {
                            continue;
                        }
                        if parsed.id.parse::<i64>().is_err()
                            || parsed.cate_id.parse::<i64>().is_err()
                        {
                            continue;
                        }
                        effects += 1;
                        picked.push(commands::autocmds::StickerRef {
                            id: parsed.id,
                            cate_id: parsed.cate_id,
                            type_: parsed.sticker_type,
                            effect_id: parsed.effect_id,
                        });
                    }
                    log.push(if effects > 0 {
                        format!("{cate_id}: {} sticker, {effects} hiệu ứng", entries.len())
                    } else {
                        format!("{cate_id}: {} sticker", entries.len())
                    });
                }
                Err(e) => {
                    let short: String = e.chars().take(60).collect();
                    log.push(format!("{cate_id}: LỖI {short}"));
                }
            }
        }
        if log.len() > 5 {
            log.truncate(5);
        }
        let mut guard = self.sticker_pool.lock().await;
        *guard = Some(StickerPoolCache {
            stickers: picked.clone(),
            fetched_at: Instant::now(),
            log,
        });
        Ok(picked)
    }

    /// Spec thẻ Canvas bảng mục /stk (mục + tổng khung ĐỘNG từ catalog
    /// đã gộp — /get dis thêm khung thì bảng tự tăng, không hardcode
    /// 10 mục/168 khung).
    fn stk_categories_spec() -> serde_json::Value {
        let cats = commands::autocmds::stk_categories_merged();
        let total = commands::autocmds::stk_total_frames();
        let ncats = cats.len();
        let cats_json: Vec<serde_json::Value> = cats
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.id,
                    "name": c.name,
                    "first": c.first_frame,
                    "last": c.last_frame,
                    "examples": commands::autocmds::stk_category_examples(c.id),
                })
            })
            .collect();
        serde_json::json!({
            "type": "stk-categories",
            "totalFrames": total,
            "categories": cats_json,
            "footerLeft": format!("Xem chi tiết mục: stk dis muc <1-{ncats}> (Ví dụ: stk dis muc 1)"),
            "footerRight": format!("Ghép khung: stk dis <1-{total}> (Ví dụ: stk dis 1)"),
        })
    }

    /// Gửi bảng mục khung Discord: thẻ Canvas Aurora (lưới 3 cột, 11
    /// mục thật) + text đúng mẫu user chốt 2026-11-27 ~09:18 (kèm
    /// @mention người gọi). Thay ảnh menu.jpg cũ.
    async fn send_stk_category_table(
        &self,
        thread_id: &str,
        uid_from: &str,
    ) -> Reply {
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            "stk-table",
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        // Thẻ bảng mục là card render — ngưỡng card (2s).
        timer.mark_card();
        let spec = Self::stk_categories_spec();
        let path = match Self::render_jpeg_to_temp_for_group(
            format!("stk-cats-{}.jpg", _now_ms()),
            spec, thread_id
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return Reply::Text(format!("❌ Vẽ bảng mục khung lỗi: {e}")),
        };
        schedule_cleanup(path.clone());
        timer.stage("render");
        let (name_opt, _, _) = self.requester_profile(uid_from).await;
        let name = name_opt
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| {
                if uid_from.trim().is_empty() {
                    "Bạn".to_string()
                } else {
                    uid_from.to_string()
                }
            });
        let tag = format!("@{name}");
        let text = commands::autocmds::stk_category_table_text(&tag);
        // Không có uid người gọi (đường dự phòng qua apply_auto_step)
        // thì gửi thẻ không kèm mention thay vì mention rỗng.
        if uid_from.trim().is_empty() {
            return Reply::Attachment { text, file: path };
        }
        let mention = zalo::SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        };
        Reply::AttachmentWithMentions {
            text,
            file: path,
            mentions: vec![mention],
        }
    }

    /// Gửi chi tiết 1 mục khung Discord: tải ảnh xem trước THẬT của
    /// từng khung trong mục (local cache trước, tải 1 lần rồi dùng lại
    /// — dùng chung `fetch_decor_frame_bytes` với /stk ghép khung),
    /// lấy frame đầu APNG làm ảnh xem trước, vẽ thẻ Canvas Aurora
    /// (lưới 5×4, mỗi trang 20 khung) rồi gửi kèm caption ngắn.
    /// Khung nào tải/decode lỗi thì ô đó chỉ hiện số (không bịa ảnh);
    /// tất cả đều lỗi → báo text rõ.
    async fn send_stk_category_detail(
        &self,
        thread_id: &str,
        uid_from: &str,
        category_id: u32,
        page: u32,
    ) -> Reply {
        let Some(cat) = commands::autocmds::stk_category_view(category_id) else {
            return Reply::Text(format!("❌ Không tìm thấy mục #{category_id}."));
        };
        let frames = commands::autocmds::stk_frames_in_category(category_id);
        let per_page = 20usize;
        let total_pages = ((frames.len() + per_page - 1) / per_page).max(1);
        let page = (page as usize).clamp(1, total_pages);
        let start = (page - 1) * per_page;
        let page_frames: Vec<&commands::autocmds::StkDecoration> =
            frames.iter().skip(start).take(per_page).copied().collect();
        let (slow_sender, slow_group) = self.slow_log_ctx(thread_id, uid_from).await;
        let mut timer = DispatchTimer::new(
            &format!("stk-muc{category_id}"),
            thread_id,
            slow_sender,
            slow_group,
            String::new(),
        );
        // Thẻ chi tiết mục là card render — ngưỡng card (2s).
        timer.mark_card();
        // Preview là cache bền theo ID khung: lần mở mục đầu decode
        // APNG/PNG/GIF/WebP một lần; các lần sau đọc PNG đã tạo, không
        // decode lại 20 ảnh mỗi lượt xem.
        let decor_dir = decor_cache_dir();
        // Renumber khung 2026-12-03: preview cache đặt tên theo id
        // khung (`{id}.png`) nên cache cũ (id cũ) sẽ hiện nhầm ảnh cho
        // id mới — đổi thư mục sang thế hệ mới, preview decode lại 1 lần
        // khi xem mục (chỉ khi mở mục, không tốn lúc ghép khung).
        // Dedup 2026-12-05: id đổi lại (tĩnh 200 → 170) nên lên v3.
        // Dedup đợt 2 2026-12-05: id đổi lại (tĩnh 170 → 168) nên lên v4.
        let preview_dir = decor_dir.join(".previews-v4");
        let _ = std::fs::create_dir_all(&preview_dir);
        let mut preview_map: std::collections::HashMap<u32, String> =
            std::collections::HashMap::new();
        let mut missing_frames = Vec::new();
        for d in &page_frames {
            let preview_path = preview_dir.join(format!("{}.png", d.id));
            let cached_ok = std::fs::read(&preview_path)
                .map(|bytes| {
                    bytes.len() > 8
                        && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                })
                .unwrap_or(false);
            if cached_ok {
                preview_map.insert(d.id, preview_path.to_string_lossy().to_string());
            } else {
                missing_frames.push(*d);
            }
        }

        let mut set = tokio::task::JoinSet::new();
        for d in &missing_frames {
            let http = self.http.clone();
            let dir = decor_dir.clone();
            let file = d.file.to_string();
            let url = commands::autocmds::stk_frame_url(d.id).unwrap_or_default();
            let id = d.id;
            set.spawn(async move {
                (
                    id,
                    fetch_decor_frame_bytes(&http, &dir, &file, &url, id).await,
                )
            });
        }
        let mut by_id: std::collections::HashMap<u32, Vec<u8>> =
            std::collections::HashMap::new();
        while let Some(result) = set.join_next().await {
            match result {
                // Lỗi fetch trước đây bị nuốt lặng ở đây (ô preview chỉ
                // hiện số, không 1 dòng log) nên cache không lấp đầy
                // mà không ai biết vì sao — nay log rõ từng khung
                // (lỗi chi tiết đã log trong `[stk-fetch]`).
                Ok((id, Ok(bytes))) => {
                    by_id.insert(id, bytes);
                }
                Ok((id, Err(e))) => {
                    eprintln!("[stk] preview khung #{id} lỗi: {e} (ô sẽ chỉ hiện số)");
                }
                Err(e) => {
                    eprintln!("[stk] preview task lỗi join: {e}");
                }
            }
        }
        timer.stage("fetch");

        // Chỉ decode những preview cache miss; ghi cache atomically để
        // event đồng thời không đọc phải PNG đang ghi dở.
        let ts = _now_ms();
        let decoded: Vec<(u32, String)> =
            match tokio::task::spawn_blocking(move || {
                let _ = std::fs::create_dir_all(&preview_dir);
                let mut out: Vec<(u32, String)> = Vec::new();
                for (id, bytes) in by_id {
                    let Ok(png) = media::sticker_composite::first_frame_png(&bytes) else {
                        eprintln!("[stk] decode preview khung #{id} lỗi (ô sẽ chỉ hiện số)");
                        continue;
                    };
                    let path = preview_dir.join(format!("{id}.png"));
                    let tmp =
                        unique_stk_cache_temp_path(&preview_dir, &format!("{id}-{ts}"));
                    if std::fs::write(&tmp, &png).is_ok() {
                        let installed = std::fs::rename(&tmp, &path).is_ok()
                            || std::fs::read(&path)
                                .map(|bytes| {
                                    bytes.len() > 8
                                        && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                                })
                                .unwrap_or(false);
                        if installed {
                            out.push((id, path.to_string_lossy().to_string()));
                        }
                        let _ = std::fs::remove_file(&tmp);
                    }
                }
                out
            })
            .await
            {
                Ok(value) => value,
                Err(error) => {
                    return Reply::Text(format!("❌ Lỗi xử lý ảnh xem trước: {error}"));
                }
            };
        for (id, path) in decoded {
            preview_map.insert(id, path);
        }
        if preview_map.is_empty() {
            return Reply::Text(format!(
                "❌ Không tải được ảnh khung nào của mục #{category_id} ({}). Thử lại sau ít phút.",
                cat.name
            ));
        }
        timer.stage("preview");
        let frames_json: Vec<serde_json::Value> = page_frames
            .iter()
            .map(|d| {
                serde_json::json!({
                    "id": d.id,
                    "name": d.vi,
                    "previewPath": preview_map.get(&d.id).cloned().unwrap_or_default(),
                })
            })
            .collect();
        let spec = serde_json::json!({
            "type": "stk-category",
            "categoryId": cat.id,
            "categoryName": cat.name,
            "first": cat.first_frame,
            "last": cat.last_frame,
            "page": page,
            "totalPages": total_pages,
            "frames": frames_json,
            "footerLeft": "Ghép khung: stk dis <số> (Ví dụ: stk dis 1)",
            "footerRight": "Xem các mục khác: stk dis",
        });
        let path = match Self::render_jpeg_to_temp_for_group(
            format!("stk-muc{category_id}-{ts}.jpg",),
            spec, thread_id
        )
        .await
        {
            Ok(p) => p,
            Err(e) => {
                return Reply::Text(format!("❌ Vẽ chi tiết mục #{category_id} lỗi: {e}"));
            }
        };
        schedule_cleanup(path.clone());
        timer.stage("render");
        let caption = format!(
            "🌸 Mục {}: {} — khung #{}–#{} • Gõ stk dis <số> để ghép vào avatar",
            cat.id, cat.name, cat.first_frame, cat.last_frame
        );
        Reply::Attachment {
            text: caption,
            file: path,
        }
    }

/// Tải 1 GIF ngẫu nhiên từ danh sách rồi gửi làm file đính kèm
/// (best-effort, đúng JS: tải lỗi thì chỉ mất ảnh trang trí, tin nhắn
/// vẫn gửi). File tạm dọn sau 180s như các file tạm khác.
async fn send_autosend_gif(
    http: &reqwest::Client,
    bot: &ZaloBot,
    thread_id: &str,
    is_group: bool,
    gif_urls: &[String],
) {
    let Some(url) = gif_urls.choose(&mut rand::thread_rng()) else {
        return;
    };
    // Disk cache (API RIÊNG, nhóm F): GIF autosend tải 1 lần rồi lưu
    // `data/media_cache/` — lần sau đọc từ ổ cứng, không gọi Imgur
    // (hay host user thêm bằng `/add gif`) nữa. Chưa có trong cache
    // thì tải rồi lưu lại cho lần sau (best-effort).
    let bytes = match commands::media::media_disk_cache_get(url) {
        Some(b) => b,
        None => {
            let Ok(resp) = http.get(url).timeout(Duration::from_secs(8)).send().await else {
                return;
            };
            let Ok(bytes) = resp.bytes().await else {
                return;
            };
            if bytes.is_empty() {
                return;
            }
            commands::media::media_disk_cache_put(url, &bytes);
            bytes.to_vec()
        }
    };
    if bytes.is_empty() {
        return;
    }
    let path = std::env::temp_dir().join(format!(
        "autosend-{}.gif",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    if std::fs::write(&path, &bytes).is_ok() {
        let p = path.to_string_lossy().to_string();
        // GIF phải đi endpoint `gif?` riêng của Zalo mới động
        // (đúng JS vendored `sendMessage.js` nhánh gif — thumbnail
        // qua upthumb + 1 chunk + MD5). Gửi qua đường ảnh thường
        // (đã xoá, nay chỉ còn `send_file_original` cho ảnh tĩnh)
        // bị server flatten thành ảnh tĩnh nên autosend trước đây
        // chỉ ra ảnh tĩnh. Lỗi vẫn im lặng như cũ (không spam nhóm).
        let _ = bot.send_gif(thread_id, &p, "", is_group).await;
        schedule_cleanup(path);
    }
}

    /// Tick gửi tin autosend theo giờ (port `onLoad` trong
    /// plugins/commands/autosend.js): quét mọi nhóm, nhóm nào
    /// `auto_send=true` (và bot đang BẬT trong nhóm đó) mà chưa gửi
    /// giờ này thì gửi tin theo giờ + GIF ngẫu nhiên, rồi ghi
    /// `auto_send_hour`. Im lặng 1–5h sáng; chỉ đánh dấu giờ đã gửi
    /// khi tin nhắn đã gửi thành công (gửi lỗi thì tick sau thử lại,
    /// không mất lượt cũng không gửi trùng). Chống tick chồng nhau
    /// bằng `autosend_tick_lock` như JS (`sending`). Lỗi từng nhóm
    /// chỉ log, không dừng quét nhóm khác. Chạy trong task nền của
    /// listen.rs, không chặn đường nhận event.
    pub async fn run_autosend_tick(&self) {
        let Ok(_guard) = self.autosend_tick_lock.try_lock() else {
            return;
        };
        let sent = self.run_autosend_tick_inner().await;
        if sent > 0 {
            println!("[autosend] tick đã gửi {sent} nhóm");
        }
    }

    async fn run_autosend_tick_inner(&self) -> usize {
        let Some(bot) = self.bot.lock().await.clone() else {
            return 0;
        };
        let all = match tokio::time::timeout(Duration::from_secs(10), bot.get_all_groups()).await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                println!("[autosend] tick: không lấy được danh sách nhóm: {e}");
                return 0;
            }
            Err(_) => {
                println!("[autosend] tick: lấy danh sách nhóm quá 10 giây");
                return 0;
            }
        };
        // Đọc 1 lần toàn bộ record thread thô (`Store::all` đọc cache
        // RAM/mirror, không gọi mạng) thay vì đọc store theo từng nhóm.
        let stored = match self.thread_store.store.all().await {
            Ok(m) => m,
            Err(e) => {
                println!("[autosend] tick: không đọc được dữ liệu nhóm: {e}");
                return 0;
            }
        };
        let now = commands::autocmds::vn_now_unix_secs();
        let hour_key = commands::autocmds::autosend_hour_key_at(now);
        let gifs = self.autosend_gif_urls().await;
        let mut sent = 0;
        for gid in all.grid_ver_map.keys() {
            let raw: serde_json::Value = stored
                .get(gid)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(serde_json::Value::Object(Default::default()));
            // Bot TẮT trong nhóm → im lặng hoàn toàn (chỉ /bot on và
            // /bot status lọt, như chốt bật/tắt của router).
            if !commands::admin::is_group_bot_enabled(
                raw.get("bot_enabled").and_then(|x| x.as_bool()),
            ) {
                continue;
            }
            let state = commands::autocmds::AutosendState {
                enabled: raw
                    .get("auto_send")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                last_hour_key: raw
                    .get("auto_send_hour")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
            };
            let Some(text) = commands::autocmds::autosend_tick_due(&state, now) else {
                continue;
            };
            match bot.send_message(gid, &text, true).await {
                Ok(_) => {
                    // Chỉ đánh dấu giờ đã gửi khi tin đã gửi thành
                    // công (đúng JS: `sendOk` rồi mới ghi
                    // `auto_send_hour`); ghi lỗi thì tick sau gửi lại
                    // giờ này thay vì im luôn tới giờ kế tiếp.
                    if let Err(e) = self
                        .set_raw_thread_key(gid, "auto_send_hour", serde_json::json!(hour_key))
                        .await
                    {
                        println!(
                            "[autosend] tick: gửi xong tới {gid} nhưng không ghi được giờ đã gửi: {e}"
                        );
                    } else {
                        sent += 1;
                    }
                    // GIF trang trí best-effort, không ảnh hưởng giờ
                    // đã gửi (tin nhắn đã tới tay người dùng).
                    Self::send_autosend_gif(&self.http, &bot, gid, true, &gifs).await;
                }
                Err(e) => {
                    println!("[autosend] tick: không gửi được tới nhóm {gid}: {e}");
                }
            }
        }
        sent
    }

    /// Tick Tu Tiên GĐ5 — cùng nhịp 60s với autosend (listen.rs spawn
    /// chung trong tick autosend, không chế scheduler mới): boss tự
    /// động xuất hiện theo lịch + đại chiến Tông Môn Chủ nhật 20:00
    /// giờ Sài Gòn. Chạy task nền, không chặn đường nhận event; tick
    /// chồng nhau bỏ qua nhờ `tutien_tick_lock` (mẫu autosend).
    /// Thẻ tick là thông báo chung của nhóm (không có người gọi lệnh
    /// cụ thể) nên caption không gắn tag — tag + JOHNTRAN chỉ áp cho
    /// reply lệnh `/tt` (listen.rs gắn khi có người gọi).
    pub async fn run_tutien_tick(&self) {
        let Ok(_guard) = self.tutien_tick_lock.try_lock() else {
            return;
        };
        let sent = self.run_tutien_tick_inner().await;
        if sent > 0 {
            println!("[tutien] tick đã gửi {sent} thẻ");
        }
    }

    async fn run_tutien_tick_inner(&self) -> usize {
        let Some(bot) = self.bot.lock().await.clone() else {
            return 0;
        };
        let now_ms = games::now_ms();
        // Thu thập event từ store toàn cục (boss spawn / đại chiến) rồi
        // ghi file khi state đổi — khóa store ngắn, không giữ qua I/O.
        let events = {
            let mut store = games::tutien_cmd::tutien_store()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            store.tick(now_ms)
        };
        if events.is_empty() {
            return 0;
        }
        // Bot TẮT trong nhóm → im lặng hoàn toàn (cùng chốt như autosend).
        let stored = self.thread_store.store.all().await.unwrap_or_default();
        let mut sent = 0;
        for ev in events {
            let raw: serde_json::Value = stored
                .get(&ev.thread_id)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(serde_json::Value::Object(Default::default()));
            if !commands::admin::is_group_bot_enabled(
                raw.get("bot_enabled").and_then(|x| x.as_bool()),
            ) {
                continue;
            }
            let caption = ev
                .spec
                .get("caption")
                .and_then(|v| v.as_str())
                .unwrap_or("Phi Thăng Tiên Giới")
                .to_string();
            let rendered = tokio::task::spawn_blocking({
                let spec = ev.spec.clone();
                move || canvas::render_jpeg(&spec)
            })
            .await;
            let Ok(Ok(jpg)) = rendered else {
                println!("[tutien] tick: vẽ thẻ lỗi cho nhóm {}", ev.thread_id);
                continue;
            };
            let path = std::env::temp_dir().join(format!(
                "tutien-tick-{}-{now_ms}.jpg",
                ev.thread_id
            ));
            if std::fs::write(&path, &jpg).is_err() {
                continue;
            }
            schedule_cleanup(path.clone());
            // Caption text gửi trước (nếu có), file ORIGINAL sau.
            if !caption.is_empty() {
                let _ = bot.send_message(&ev.thread_id, &caption, true).await;
            }
            match bot
                .send_file_original(&ev.thread_id, &path.to_string_lossy(), true)
                .await
            {
                Ok(_) => sent += 1,
                Err(e) => {
                    println!("[tutien] tick: không gửi được tới nhóm {}: {e}", ev.thread_id);
                }
            }
        }
        sent
    }

    /// Gửi tin chào mừng khi bật autosend lần đầu (JS: autosend on gửi
    /// ngay 1 tin để user THẤY nó chạy). Gửi sau 1s để tin "đã bật"
    /// (Reply trả về trước) tới trước; kèm GIF ngẫu nhiên nếu tải được,
    /// tải lỗi thì chỉ gửi text — đúng JS. Chạy nền, không chặn lệnh.
    async fn send_autosend_welcome(
        &self,
        thread_id: &str,
        is_group: bool,
        send: commands::autocmds::AutosendSend,
    ) {
        let Some(bot) = self.bot.lock().await.clone() else {
            return;
        };
        let http = self.http.clone();
        let thread_id = thread_id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            let _ = bot.send_message(&thread_id, &send.text, is_group).await;
            if let Some(url) = send.gif_url {
                Self::send_autosend_gif(&http, &bot, &thread_id, is_group, &[url]).await;
            }
        });
    }

    /// Thực thi một EventStep (delmsg/autokick): trả Reply để listen.rs
    /// gửi. `delmsg` tra tin gần đây qua worker cache rồi xóa từng
    /// tin (tin của bot → undo, tin người khác → delete); `autokick`
    /// đọc/ghi config `auto_kick` ở record thread dạng JSON thô.
    async fn apply_event_step(
        &self,
        _thread_id: &str,
        _is_group: bool,
        step: commands::eventcmds::EventStep,
    ) -> Reply {
        use commands::eventcmds::EventStep;
        match step {
            EventStep::Reply(text) => Reply::Text(text),
            EventStep::CheckDelmsgGroupAdmin {
                thread_id: tid,
                target,
                count,
                caller_uid,
            } => {
                let info = match self.bot.lock().await.clone() {
                    Some(bot) => bot.get_group_info(vec![tid.clone()]).await.ok(),
                    None => None,
                };
                match commands::eventcmds::delmsg_on_group_admin(
                    info.as_ref(),
                    &tid,
                    &target,
                    count,
                    &caller_uid,
                ) {
                    EventStep::DeleteRecentMessages {
                        thread_id: t2,
                        target: u2,
                        count: c2,
                    } => self.delete_recent_messages(&t2, &u2, c2).await,
                    EventStep::Reply(text) => Reply::Text(text),
                    _ => Reply::Text(
                        commands::eventcmds::delmsg_group_info_error_text(),
                    ),
                }
            }
            EventStep::DeleteRecentMessages {
                thread_id: tid,
                target,
                count,
            } => self.delete_recent_messages(&tid, &target, count).await,
            EventStep::LoadAutoKickConfig {
                thread_id: tid,
                action,
            } => {
                let raw = self.raw_thread_json(&tid).await;
                let config =
                    commands::eventcmds::AutoKickConfig::from_thread_json(&raw);
                match commands::eventcmds::autokick_on_config(config, action, &tid)
                {
                    EventStep::SetAutoKickConfigThenReply {
                        thread_id: t2,
                        config: cfg2,
                        text,
                    } => match self
                        .set_raw_thread_key(&t2, "auto_kick", cfg2.to_value())
                        .await
                    {
                        Ok(()) => Reply::Text(text),
                        Err(e) => Reply::Text(format!(
                            "❌ Không lưu được thiết lập autokick: {e}"
                        )),
                    },
                    EventStep::Reply(text) => Reply::Text(text),
                    _ => Reply::Text("❌ Lỗi xử lý autokick.".to_string()),
                }
            }
            EventStep::SetAutoKickConfigThenReply {
                thread_id: tid,
                config,
                text,
            } => match self
                .set_raw_thread_key(&tid, "auto_kick", config.to_value())
                .await
            {
                Ok(()) => Reply::Text(text),
                Err(e) => Reply::Text(format!(
                    "❌ Không lưu được thiết lập autokick: {e}"
                )),
            },
            EventStep::WarnAutoKickUser {
                display_name,
                word,
                warnings,
                ..
            } => Reply::Text(commands::eventcmds::autokick_warn_text(
                &display_name,
                &word,
                warnings,
            )),
            EventStep::KickAutoKickUser {
                thread_id: tid,
                uid,
                display_name,
                word,
            } => match self.bot.lock().await.clone() {
                None => Reply::Text(commands::eventcmds::autokick_kick_failed_text(
                    &display_name,
                    "bot chưa đăng nhập",
                )),
                Some(bot) => {
                    match bot.remove_user_from_group(vec![uid], &tid).await {
                        Ok(resp) if resp.error_members.is_empty() => {
                            Reply::Text(commands::eventcmds::autokick_kick_text(
                                &display_name,
                                &word,
                            ))
                        }
                        Ok(resp) => Reply::Text(
                            commands::eventcmds::autokick_kick_failed_text(
                                &display_name,
                                &format!("kick lỗi: {}", resp.error_members.join(",")),
                            ),
                        ),
                        Err(e) => Reply::Text(
                            commands::eventcmds::autokick_kick_failed_text(
                                &display_name, &e,
                            ),
                        ),
                    }
                }
            },
        }
    }

    /// Tra tin gần đây cho /delmsg, ưu tiên client cache thường trực
    /// của listen.rs (mục 4): worker đã giữ snapshot trong RAM nên
    /// query chỉ tốn ~ms, không spawn process, không nạp lại file.
    /// Client IPC là blocking (timeout 5s) nên chạy trong
    /// `spawn_blocking` như listen làm với upsert/flush/stats — không
    /// chặn vòng nhận event. Chưa nối client thì fallback đường spawn
    /// cũ (`query_message_cache`) để Router chạy độc lập (test) vẫn
    /// đúng. Trả kèm cờ `shared` để log `[delmsg]` phân biệt 2 đường.
    async fn query_recent_cache_entries(
        &self,
        thread_id: &str,
        target_uid: Option<&str>,
        since_ms: i64,
        count: i64,
    ) -> Result<(Vec<serde_json::Value>, bool), String> {
        let shared = self.message_cache_client.lock().await.clone();
        if let Some(client) = shared {
            let tid = thread_id.to_string();
            let uid = target_uid.map(|u| u.to_string());
            let limit = count.max(0) as usize;
            let found = tokio::task::spawn_blocking(move || {
                let mut guard = client
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.query(&tid, uid.as_deref(), Some(since_ms), limit)
            })
            .await
            .map_err(|e| format!("task query cache bị hủy: {e}"))?
            .map_err(|e| e.to_string())?;
            return Ok((shared_cache_entries_to_values(&found), true));
        }
        Ok((
            query_message_cache(thread_id, target_uid.unwrap_or(""), since_ms, count)
                .await?,
            false,
        ))
    }

    /// Xóa N tin gần nhất trong nhóm (bước cuối của /delmsg): tra worker
    /// cache (op `query`, cửa sổ 24h), lọc đúng tin qua
    /// `get_recent_messages_filtered`, xóa từng tin — tin của chính bot
    /// thì `undo_message`, tin người khác thì `delete_message` (upstream
    /// chặn sai trường hợp nên router chọn đúng API trước khi gọi).
    /// Mục tiêu: `User(uid)` → chỉ tin người đó; `Bot` → chỉ tin do bot
    /// gửi (uid bot lúc chạy); `Any` → N tin gần nhất mọi người gửi.
    /// Tra qua client cache thường trực của listen.rs khi đã nối
    /// (`set_message_cache_client`, mục 4 — worker giữ 50k tin trong
    /// RAM, query ~ms); chưa nối thì fallback spawn process mỗi truy
    /// vấn như trước. Cache rỗng → text "cache trống" đúng JS (chưa có
    /// tin nào được ghi vào cache — listen chưa nối upsert vào cache,
    /// việc sau).
    async fn delete_recent_messages(
        &self,
        thread_id: &str,
        target: &commands::eventcmds::DelmsgTarget,
        count: i64,
    ) -> Reply {
        use commands::eventcmds::DelmsgTarget;
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("⚠️ Lệnh delmsg cần bot đã đăng nhập Zalo.".to_string());
        };
        let bot_uid = bot.uid.clone();
        let query_uid: Option<String> = match target {
            DelmsgTarget::User(uid) => Some(uid.clone()),
            DelmsgTarget::Bot => Some(bot_uid.clone()),
            DelmsgTarget::Any => None,
        };
        let now_ms = _now_ms() as i64;
        let query_started = Instant::now();
        let entries = match self
            .query_recent_cache_entries(
                thread_id,
                query_uid.as_deref(),
                now_ms - 24 * 3600 * 1000,
                count,
            )
            .await
        {
            Ok((v, shared)) => {
                println!(
                    "[delmsg] cache query {} tin {}ms ({})",
                    v.len(),
                    query_started.elapsed().as_millis(),
                    if shared { "shared" } else { "spawn" }
                );
                v
            }
            Err(e) => {
                return Reply::Text(format!("❌ Không tra được cache tin nhắn: {e}"));
            }
        };
        let messages = commands::eventcmds::get_recent_messages_filtered(
            &entries,
            thread_id,
            query_uid.as_deref(),
            count.max(0) as usize,
            now_ms,
        );
        if messages.is_empty() {
            println!(
                "[delmsg] cache miss: {}",
                commands::eventcmds::get_cache_miss_summary_filtered(
                    &entries, thread_id, query_uid.as_deref(), now_ms
                )
            );
            return Reply::Text(commands::eventcmds::delmsg_cache_empty_text());
        }
        let total = messages.len();
        let mut deleted = 0usize;
        let mut failed = 0usize;
        for m in &messages {
            let res = if m.uid_from == bot_uid {
                bot.undo_message(thread_id, &m.cli_msg_id, &m.msg_id, true)
                    .await
                    .map(|_| ())
            } else {
                bot.delete_message(thread_id, &m.cli_msg_id, &m.msg_id, &m.uid_from, true)
                    .await
                    .map(|_| ())
            };
            match res {
                Ok(()) => deleted += 1,
                Err(e) => {
                    failed += 1;
                    println!("[delmsg] xóa tin {} lỗi: {e}", m.msg_id);
                }
            }
        }
        Reply::Text(match target {
            DelmsgTarget::User(_) => {
                commands::eventcmds::delmsg_result_text(deleted, total, failed)
            }
            DelmsgTarget::Any => {
                commands::eventcmds::delmsg_bulk_result_text(deleted, total, failed)
            }
            DelmsgTarget::Bot => {
                commands::eventcmds::delmsg_bot_result_text(deleted, total, failed)
            }
        })
    }

    /// Kiểm tra 1 uid có trong nhóm không — dùng group info (cache 60s
    /// qua `bot_and_group_info`). Chỉ chặn khi group info CÓ danh sách
    /// thành viên mà uid vắng mặt; không có danh sách thì cho qua (tag /
    /// reply trong nhóm vốn đã ngầm chứng minh là thành viên; chặn oan
    /// còn tệ hơn bỏ lọt). Dùng cho /đoạtxá.
    async fn is_group_member(&self, thread_id: &str, uid: &str) -> bool {
        let Some((_, info)) = self.bot_and_group_info(thread_id).await else {
            return true;
        };
        let Some(info) = info else {
            return true;
        };
        // Các dạng danh sách thành viên có thể gặp trong gridInfo.
        for key in ["members", "memberIds", "memVerList"] {
            if let Some(list) = info.get(key).and_then(|v| v.as_array()) {
                if list.is_empty() {
                    continue;
                }
                return list.iter().any(|x| {
                    anti::json_id_matches(x, uid)
                        || x
                            .get("id")
                            .is_some_and(|id| anti::json_id_matches(id, uid))
                        || x
                            .get("uid")
                            .is_some_and(|id| anti::json_id_matches(id, uid))
                });
            }
        }
        true
    }

    /// Lấy bot đã login + group info của nhóm (None nếu chưa login hoặc
    /// gọi API lỗi). Có cache 60s để tránh nghẽn API khi dùng /anti liên tục.
    async fn bot_and_group_info(
        &self,
        thread_id: &str,
    ) -> Option<(Arc<ZaloBot>, Option<serde_json::Value>)> {
        let bot = self.bot.lock().await.clone()?;
        {
            let guard = self.group_info_cache.lock().await;
            if let Some((fetched_at, cached)) = guard.get(thread_id) {
                if fetched_at.elapsed() < Duration::from_secs(60) {
                    return Some((bot, Some(cached.clone())));
                }
            }
        }
        let info = match bot.get_group_info(vec![thread_id.to_string()]).await {
            Ok(v) => {
                let g = group_info_of(&v, thread_id);
                if let Some(ref info_val) = g {
                    self.group_info_cache
                        .lock()
                        .await
                        .insert(thread_id.to_string(), (Instant::now(), info_val.clone()));
                }
                g
            }
            Err(e) => {
                eprintln!("[zalo] get_group_info thread={thread_id} lỗi: {e}");
                None
            }
        };
        Some((bot, info))
    }

    /// Gửi thẻ thông báo sau khi đổi cờ anti (JS sendAntiToggleNotice):
    /// vẽ Canvas "card", lỗi thì gửi text dự phòng.
    async fn send_anti_notice(&self, thread_id: &str, notice: &anti::ToggleNotice) -> Reply {
        // Anti thực thi thật (Plan::enforce): xóa tin vi phạm, cảnh
        // cáo, đủ 3 lần thì kick — chỉ khi nhóm đang BẬT bot và bot có
        // QTV trong nhóm. Không còn "chỉ quan sát" (chế độ quan sát
        // chỉ là đường log read-only của MessageObserver, không phải
        // đường thực thi).
        let mode = "Thực thi thật: xóa tin vi phạm, cảnh cáo, đủ 3 lần thì kick (cần bot đang BẬT và có QTV trong nhóm).";
        let spec = serde_json::json!({
            "type": "card",
            "title": "THÔNG BÁO HỆ THỐNG",
            "subtitle": notice.text(),
            "theme": "Aurora Cyber",
            "brand": "JOHNTRAN",
            "chip": notice.chip(),
            "rows": [{
                "label": "CẬP NHẬT BẢO VỆ NHÓM",
                "lines": [notice.label, notice.status_line(), mode]
            }],
            "footer": "JOHNTRAN • GROUP SECURITY"
        });
        // Render trên blocking pool (không chặn executor async).
        match Self::render_jpeg_to_temp_for_group(
            format!(
                "anti-{}.jpg",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ),
            spec, thread_id
        )
        .await
        {
            Ok(path) => {
                schedule_cleanup(path.clone());
                Reply::Attachment {
                    text: "ℹ️ THÔNG BÁO HỆ THỐNG".to_string(),
                    file: path,
                }
            }
            Err(_) => Reply::Text(format!("{}\n{mode}", notice.fallback())),
        }
    }

    /// Một lệnh toggle anti (22 lệnh trong anti::FEATURES).
    async fn handle_anti_toggle(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        cmd: &str,
        args: &[String],
        cfg: &Config,
    ) -> Reply {
        let Some(feature) = anti::feature(cmd) else {
            return Reply::Text("⚠️ Lệnh không tồn tại!".to_string());
        };
        let has_ai_key = std::env::var("OPENAI_API_KEY")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
            || std::env::var("ANTINUDE_OPENAI_API_KEY").or_else(|_| std::env::var("JT_ANTINUDE_OPENAI_API_KEY"))
                .map(|v| !v.is_empty())
                .unwrap_or(false);
        // Không phải nhóm: plan_toggle trả ngay câu "chỉ sử dụng được
        // trong nhóm", không cần bot hay group info.
        if !is_group {
            let input = anti::ToggleInput {
                is_group: false,
                is_admin: false,
                bot_role: anti::BotRole::Unknown,
                has_ai_key,
                prefix: &cfg.prefix,
                mode: args.first().map(|s| s.as_str()).unwrap_or(""),
                enabled_before: false,
            };
            return match anti::plan_toggle(feature, &input) {
                anti::ToggleOutcome::Send(text) => Reply::Text(text),
                // Không tới được đây: plan_toggle với is_group=false luôn Send.
                anti::ToggleOutcome::Save { notice, .. } => {
                    Reply::Text(notice.fallback())
                }
            };
        }
        // Chỉ admin bot mới được ĐỔI trạng thái on/off: chặn sớm bằng câu
        // chuẩn ROLE_DENIED, trước cả khi tra cứu bot/group (không tốn
        // 1 lượt API `get_group_info`). plan_toggle vẫn giữ chốt này
        // làm điểm enforcement chính (xem `ToggleInput::is_admin`).
        let mode = args.first().map(|s| s.trim().to_lowercase()).unwrap_or_default();
        if (mode == "on" || mode == "off") && !Self::is_admin(cfg, uid_from) {
            return Reply::Text(ROLE_DENIED.to_string());
        }
        let Some((bot, info)) = self.bot_and_group_info(thread_id).await else {
            return Reply::Text(
                "⚠️ Lệnh anti cần bot đã đăng nhập Zalo để kiểm tra quyền nhóm."
                    .to_string(),
            );
        };
        // Chỉ admin bot (config.admin_bot) mới được đổi trạng thái —
        // QTV nhóm không còn đủ (xem `ToggleInput::is_admin`).
        let is_admin = Self::is_admin(cfg, uid_from);
        let bot_role = anti::bot_role_of(info.as_ref(), &bot.uid);
        let data = self
            .thread_store
            .get_data(thread_id)
            .await
            .unwrap_or_default();
        let enabled_before = anti_flag(&data, feature.key);
        let input = anti::ToggleInput {
            is_group,
            is_admin,
            bot_role,
            has_ai_key,
            prefix: &cfg.prefix,
            mode: args.first().map(|s| s.as_str()).unwrap_or(""),
            enabled_before,
        };
        match anti::plan_toggle(feature, &input) {
            anti::ToggleOutcome::Send(text) => Reply::Text(text),
            anti::ToggleOutcome::Save {
                key,
                enabled,
                notice,
            } => {
                let mut data = data;
                set_anti_flag(&mut data, key, enabled);
                if let Err(e) = self.save_observation_settings(thread_id, &data).await {
                    return Reply::Text(format!("❌ Không lưu được thiết lập anti: {e}"));
                }
                self.send_anti_notice(thread_id, &notice).await
            }
        }
    }

    /// `/antirecall xem [n]`: xem lại tin đã thu hồi thứ `n` gần nhất
    /// trong lịch sử nhóm (cùng feature antirecall, không phải lệnh
    /// riêng — xem `anti::RecallLog`). Mọi thành viên đều xem được
    /// (role 0, như xem trạng thái toggle); chỉ nhóm mới có lịch sử.
    /// Không có tin → 1 dòng text ngắn; có tin → thẻ Canvas (nội dung
    /// ở subtitle để renderer tự wrap, metadata ngắn ở sections).
    async fn handle_antirecall_view(
        &self,
        thread_id: &str,
        is_group: bool,
        args: &[String],
    ) -> Reply {
        if !is_group {
            return Reply::Text(
                "⚠️ Lệnh này chỉ sử dụng được trong nhóm Zalo.".to_string(),
            );
        }
        let n: usize = match args.get(1) {
            None => 1,
            Some(s) => match s.parse::<usize>() {
                Ok(n) if n >= 1 => n,
                _ => return Reply::Text("⚠️ Cách dùng: /antirecall xem [số]".to_string()),
            },
        };
        let Some(msg) = self.recall_nth(thread_id, n).await else {
            let total = self.recall_count(thread_id).await;
            if total == 0 {
                return Reply::Text(
                    "Chưa có tin nào bị thu hồi được lưu trong nhóm này.".to_string(),
                );
            }
            return Reply::Text(format!(
                "Chỉ có {total} tin đã thu hồi được lưu trong nhóm này."
            ));
        };
        let total = self.recall_count(thread_id).await;
        let text = msg.display_text();
        // Caption + subtitle cắt ở 1000 ký tự: thẻ tự wrap nhưng không
        // nên cao vô hạn vì 1 tin dài; nội dung đầy đủ đã được anti
        // khôi phục tự động gửi lại nhóm lúc thu hồi.
        let shown: String = if text.chars().count() > 1000 {
            format!("{}…", text.chars().take(1000).collect::<String>())
        } else {
            text.clone()
        };
        let sender = if msg.sender_name.chars().count() > 40 {
            format!(
                "{}…",
                msg.sender_name.chars().take(40).collect::<String>()
            )
        } else {
            msg.sender_name.clone()
        };
        let time = anti::format_vn_timestamp(msg.sent_ms);
        let recalled = anti::format_vn_timestamp(msg.recalled_ms);
        let spec = serde_json::json!({
            "type": "card",
            "title": "TIN NHẮN ĐÃ THU HỒI",
            "subtitle": shown,
            "theme": "Aurora Cyber",
            "brand": "JOHNTRAN",
            "chip": "ANTI-RECALL",
            "sections": [
                {"title": "NGƯỜI GỬI", "lines": [sender, format!("Gửi lúc {time}")]},
                {"title": "THU HỒI", "lines": [format!("Thu hồi lúc {recalled}"), format!("Tin thứ {n}/{total} • Loại: {}", msg.kind_label())]},
            ],
            "footer": "JOHNTRAN • ANTI-RECALL"
        });
        let fallback = format!("Tin đã thu hồi của {sender}: {shown}");
        match Self::render_jpeg_to_temp_for_group(
            format!(
                "anti-recall-{}.jpg",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ),
            spec, thread_id
        )
        .await
        {
            Ok(path) => {
                schedule_cleanup(path.clone());
                Reply::Attachment {
                    text: fallback,
                    file: path,
                }
            }
            Err(_) => Reply::Text(fallback),
        }
    }

    /// Hub `anti`: action link|undo|spam + on|off; action/mode sai thì text
    /// hướng dẫn ngắn (plan_hub lo); không có action thì menu text fallback
    /// (đường `/anti` trần đã vẽ ảnh trước khi tới đây).
    async fn handle_anti_hub(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        args: &[String],
        cfg: &Config,
    ) -> Reply {
        let action = args.first().map(|s| s.as_str()).unwrap_or("");
        let mode = args.get(1).map(|s| s.as_str()).unwrap_or("");
        if !is_group {
            let input = anti::HubInput {
                is_group: false,
                is_admin: false,
                bot_role: anti::BotRole::Unknown,
                action,
                mode,
                enabled_before: false,
            };
            return match anti::hub::plan_hub(&input) {
                anti::HubOutcome::Send(text) => Reply::Text(text),
                anti::HubOutcome::ShowMenu => Reply::Text(anti::build_menu_text(
                    &|_| false,
                    &cfg.prefix,
                )),
                // Không tới được đây: plan_hub với is_group=false luôn Send.
                anti::HubOutcome::Save { notice, .. } => {
                    Reply::Text(notice.fallback())
                }
            };
        }
        // Như handle_anti_toggle: on/off chỉ admin bot mới được đổi —
        // chặn sớm bằng ROLE_DENIED trước khi tra cứu bot/group.
        // plan_hub vẫn giữ chốt này làm điểm enforcement chính.
        // (Không mode = đảo trạng thái, cũng là đổi → plan_hub chặn;
        // ở đây chỉ chặn sớm trường hợp on/off rõ ràng.)
        let hub_mode = mode.trim().to_lowercase();
        if (hub_mode == "on" || hub_mode == "off")
            && anti::hub_key(action).is_some()
            && !Self::is_admin(cfg, uid_from)
        {
            return Reply::Text(ROLE_DENIED.to_string());
        }
        let Some((bot, info)) = self.bot_and_group_info(thread_id).await else {
            return Reply::Text(
                "⚠️ Lệnh anti cần bot đã đăng nhập Zalo để kiểm tra quyền nhóm."
                    .to_string(),
            );
        };
        // Chỉ admin bot (config.admin_bot) mới được đổi trạng thái —
        // QTV nhóm không còn đủ (xem `HubInput::is_admin`).
        let is_admin = Self::is_admin(cfg, uid_from);
        let bot_role = anti::bot_role_of(info.as_ref(), &bot.uid);
        let data = self
            .thread_store
            .get_data(thread_id)
            .await
            .unwrap_or_default();
        let key = anti::hub_key(action);
        let enabled_before = key.map(|k| anti_flag(&data, k)).unwrap_or(false);
        let input = anti::HubInput {
            is_group,
            is_admin,
            bot_role,
            action,
            mode,
            enabled_before,
        };
        match anti::hub::plan_hub(&input) {
            anti::HubOutcome::Send(text) => Reply::Text(text),
            anti::HubOutcome::ShowMenu => {
                // Menu bảo vệ nhóm dạng text y hệt JS (build_menu_text).
                // Bản Canvas của menu là việc của canvas (phase sau).
                Reply::Text(anti::build_menu_text(
                    &|k| anti_flag(&data, k),
                    &cfg.prefix,
                ))
            }
            anti::HubOutcome::Save {
                key,
                enabled,
                notice,
            } => {
                let mut data = data;
                set_anti_flag(&mut data, key, enabled);
                if let Err(e) = self.save_observation_settings(thread_id, &data).await {
                    return Reply::Text(format!("❌ Không lưu được thiết lập anti: {e}"));
                }
                self.send_anti_notice(thread_id, &notice).await
            }
        }
    }

    /// Thực thi một AdminStep: trả Reply để listen.rs gửi; các hiệu ứng
    /// (ghi cờ, thoát, ghi file update) làm đúng thứ tự như JS.
    async fn apply_admin_step(
        &self,
        thread_id: &str,
        is_group: bool,
        step: commands::admin::AdminStep,
        cfg: &Config,
    ) -> Reply {
        use commands::admin::AdminStep;
        match step {
            AdminStep::Reply(text) => Reply::Text(text),
            AdminStep::ReplyThenExit { text, code } => {
                // Hẹn thoát sau 1.5s để listen.rs kịp gửi reply trước;
                // exit ngay trong handle_command sẽ làm mất tin nhắn.
                schedule_exit(code);
                Reply::Text(text)
            }
            AdminStep::SetBotEnabledThenReply {
                thread_id: tid,
                enabled,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                data.bot_enabled = Some(enabled);
                match self.save_observation_settings(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => Reply::Text(format!("❌ Không lưu được thiết lập bot: {e}")),
                }
            }
            AdminStep::FindUserByPhone { phone } => {
                self.handle_adduser_find(thread_id, &phone).await
            }
            AdminStep::AddUserToGroup { uid } => {
                self.handle_adduser_add(thread_id, &uid).await
            }
            AdminStep::ReloadConfigThenReply { config_path, text } => {
                // config::load không bao giờ lỗi (đọc lỗi trả defaults)
                // trong khi JS load lỗi thì exit(1) — kiểm tra đọc được
                // file trước khi swap để không swap nhầm config rỗng.
                match std::fs::read_to_string(&config_path) {
                    Err(e) => Reply::Text(format!(
                        "❌ Không đọc được config {config_path}: {e}. Giữ config cũ."
                    )),
                    Ok(_) => {
                        let new_cfg = config::load(&config_path);
                        *self.config_override.write().await = Some(new_cfg);
                        Reply::Text(text)
                    }
                }
            }
            AdminStep::RenderBotGroupsCard => {
                self.handle_bot_status(thread_id, is_group, cfg).await
            }
            AdminStep::RequestUpdateThenExit { ack_text, code } => {
                // Tên bot phải khớp đúng 1 chuẩn: cfg.name_bot — main.rs
                // đọc báo cáo update-result.json cũng bằng cfg.name_bot
                // (update_report.rs so sánh botName, khác là bỏ qua).
                // Trước đây router ghi env BOT_NAME hoặc "main" nên
                // báo cáo không bao giờ khớp và không được gửi về nhóm.
                match write_update_request(&cfg.name_bot, thread_id, is_group) {
                    Ok(()) => {
                        *self.update_requested.lock().await = true;
                        schedule_exit(code);
                        Reply::Text(ack_text)
                    }
                    Err(e) => {
                        Reply::Text(commands::admin::update_write_error_text(&e))
                    }
                }
            }
            AdminStep::RequestDirectUpdateThenExit { ack_text, code } => {
                // Đường chạy trực tiếp (không supervisor): ghi request
                // như đường supervisor (để updater đọc botName/threadId),
                // spawn updater tách riêng RỒI mới hẹn thoát code 0.
                // Spawn lỗi thì KHÔNG thoát — bot vẫn chạy, user gõ lại
                // được; xóa request vừa ghi để không còn file chờ.
                match write_update_request(&cfg.name_bot, thread_id, is_group) {
                    Ok(()) => match spawn_detached_self_updater(&repo_dir()) {
                        Ok(()) => {
                            *self.update_requested.lock().await = true;
                            schedule_exit(code);
                            Reply::Text(ack_text)
                        }
                        Err(e) => {
                            let _ = std::fs::remove_file(
                                repo_dir().join("data").join("update-request.json"),
                            );
                            Reply::Text(
                                commands::admin::update_direct_spawn_error_text(&e),
                            )
                        }
                    },
                    Err(e) => {
                        Reply::Text(commands::admin::update_write_error_text(&e))
                    }
                }
            }
            // ── /events: cờ sự kiện + danh sách host guard ──
            AdminStep::SetEventFlagThenReply {
                thread_id: tid,
                field,
                enabled,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                set_event_flag(&mut data, field, enabled);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => {
                        Reply::Text(format!("❌ Không lưu được thiết lập sự kiện: {e}"))
                    }
                }
            }
            AdminStep::SetEventFlagThenGuardNotice {
                thread_id: tid,
                enabled,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                set_event_flag(&mut data, commands::admin::EventField::Guard, enabled);
                if let Err(e) = self.thread_store.set_data(&tid, &data).await {
                    return Reply::Text(format!(
                        "❌ Không lưu được thiết lập sự kiện: {e}"
                    ));
                }
                // Thẻ thông báo "Anti-Guard" (sendAntiToggleNotice của JS).
                let spec = commands::admin::guard_notice_spec(enabled);
                render_card_or_fallback(thread_id, 
                    &spec,
                    commands::admin::guard_notice_fallback_text(enabled),
                ).await
            }
            AdminStep::SetEventHostsThenReply {
                thread_id: tid,
                hosts,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                data.guard_allowed_hosts = Some(hosts);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => {
                        Reply::Text(format!("❌ Không lưu được danh sách host: {e}"))
                    }
                }
            }
            AdminStep::RenderEventsStatusCard { spec } => {
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                render_card_or_fallback(thread_id, 
                    &spec,
                    commands::admin::events_status_text(&data, &cfg.prefix),
                ).await
            }
            AdminStep::RenderEventsHostsCard { spec } => {
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let hosts = commands::admin::event_hosts(&data);
                render_card_or_fallback(thread_id, 
                    &spec,
                    commands::admin::events_hosts_text(&hosts, &cfg.prefix),
                ).await
            }
            // ── /admin: quản lý danh sách admin/support ──
            AdminStep::UpdateAdminList {
                list,
                key,
                updated,
                changed,
                action,
            } => {
                // Ghi mảng mới vào file config (port updateConfigArray của
                // utils/config.js) rồi reload để có hiệu lực ngay.
                let path = self.config_path.lock().await.clone();
                let text = match std::fs::read_to_string(&path) {
                    Ok(y) => y,
                    Err(e) => {
                        return Reply::Text(format!(
                            "❌ Không đọc được config {path}: {e}."
                        ))
                    }
                };
                let new_text =
                    commands::admin::update_config_array_text(&text, key, &updated);
                if let Err(e) = std::fs::write(&path, &new_text) {
                    return Reply::Text(format!(
                        "❌ Không ghi được config {path}: {e}."
                    ));
                }
                *self.config_override.write().await = Some(config::load(&path));
                let entries = self.admin_entries(&changed).await;
                let spec = commands::admin::admin_update_spec(
                    list,
                    action,
                    &entries,
                    &cfg.name_bot,
                );
                render_card_or_fallback(thread_id, 
                    &spec,
                    commands::admin::admin_update_fallback_text(
                        list,
                        action,
                        &entries,
                        &cfg.name_bot,
                    ),
                ).await
            }
            AdminStep::RenderAdminListCard { admins, supports } => {
                let admin_entries = self.admin_entries(&admins).await;
                let support_entries = self.admin_entries(&supports).await;
                let spec = commands::admin::admin_list_spec(
                    &admin_entries,
                    &support_entries,
                    &cfg.name_bot,
                );
                render_card_or_fallback(thread_id, 
                    &spec,
                    commands::admin::admin_list_fallback_text(
                        &admin_entries,
                        &support_entries,
                        &cfg.name_bot,
                    ),
                ).await
            }
            AdminStep::SetThreadBoolThenReply {
                thread_id: tid,
                key,
                enabled,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                set_thread_bool(&mut data, key, enabled);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => {
                        Reply::Text(format!("❌ Không lưu được thiết lập nhóm: {e}"))
                    }
                }
            }
            AdminStep::RenderAdminHelpCard { bot_name } => {
                let spec = commands::admin::admin_help_spec(&bot_name);
                render_card_or_fallback(thread_id, 
                    &spec,
                    commands::admin::admin_help_fallback_text(&bot_name),
                ).await
            }
        }
    }

    /// Lấy tên hiển thị cho danh sách UID qua getUserInfo — port mapEntries
    /// của admin.js ("(Không rõ)" khi không lấy được). Chưa có bot thì
    /// trả toàn "(Không rõ)" để thẻ vẫn vẽ được với UID.
    async fn admin_entries(&self, uids: &[String]) -> Vec<commands::admin::AdminEntry> {
        let mut out: Vec<commands::admin::AdminEntry> = uids
            .iter()
            .map(|uid| commands::admin::AdminEntry {
                name: "(Không rõ)".to_string(),
                uid: uid.clone(),
            })
            .collect();
        if uids.is_empty() {
            return out;
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            return out;
        };
        let refs: Vec<&str> = uids.iter().map(|s| s.as_str()).collect();
        let Ok(v) = bot.get_user_info(&refs).await else {
            return out;
        };
        for entry in out.iter_mut() {
            if let Some(name) = user_display_name(&v, &entry.uid) {
                entry.name = name;
            }
        }
        out
    }

    /// Bước tra SĐT thành UID của /adduser (AdminStep::FindUserByPhone).
    async fn handle_adduser_find(&self, thread_id: &str, phone: &str) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("⚠️ Lệnh adduser cần bot đã đăng nhập Zalo.".to_string());
        };
        match bot.find_user(phone).await {
            Ok(v) => {
                // FindUserResponse flatten data: uid ở cấp cao nhất,
                // phòng khi lồng trong "data" thì thử thêm một cấp.
                let found_uid = v
                    .get("uid")
                    .and_then(|x| x.as_str())
                    .or_else(|| {
                        v.get("data").and_then(|d| d.get("uid")).and_then(|x| x.as_str())
                    });
                let step = commands::admin::adduser_on_find_user(phone, found_uid);
                // adduser_on_find_user chỉ trả AddUserToGroup hoặc Reply.
                // Xử lý trực tiếp thay vì gọi lại apply_admin_step: 2 hàm
                // async gọi lẫn nhau sẽ thành đệ quy vô hạn (E0733).
                match step {
                    commands::admin::AdminStep::AddUserToGroup { uid } => {
                        self.handle_adduser_add(thread_id, &uid).await
                    }
                    commands::admin::AdminStep::Reply(text) => Reply::Text(text),
                    _ => Reply::Text(
                        "Không tìm thấy tài khoản Zalo nào với số điện thoại đó."
                            .to_string(),
                    ),
                }
            }
            Err(e) => Reply::Text(commands::admin::adduser_on_find_user_error(
                zalo_error_code(&e),
            )),
        }
    }

    /// Bước thêm UID vào nhóm của /adduser (AdminStep::AddUserToGroup).
    async fn handle_adduser_add(&self, thread_id: &str, uid: &str) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("⚠️ Lệnh adduser cần bot đã đăng nhập Zalo.".to_string());
        };
        match bot.add_user_to_group(vec![uid.to_string()], thread_id).await {
            Ok(resp) => Reply::Text(commands::admin::adduser_on_add_result(
                uid,
                &resp.error_members,
            )),
            Err(e) => Reply::Text(commands::admin::adduser_on_add_error(
                zalo_error_code(&e),
                &e,
            )),
        }
    }

    /// /bot status: thu thập nhóm đang bật rồi vẽ thẻ Canvas "bot-groups"
    /// (port từ plugins/commands/bot.js collectEnabledGroups +
    /// sendStatusCard). Nhóm lấy theo lô 20 như JS collectBotGroupKeys.
    /// Danh sách nhóm + info nhóm cho /bot status, dùng cache 5 phút
    /// (`bot_status_cache`). Hết TTL thì gọi lại như cũ (`get_all_groups`
    /// 10s + `get_group_info` từng batch 20); gọi lại lỗi mà còn cache
    /// cũ thì dùng tạm cache cũ thay vì báo lỗi. Err là câu lỗi hiển thị
    /// được (như code cũ) khi chưa có cache nào.
    async fn bot_status_data(
        &self,
        bot: &Arc<ZaloBot>,
    ) -> Result<(Vec<String>, HashMap<String, serde_json::Value>), String> {
        {
            let guard = self.bot_status_cache.lock().await;
            if let Some(cached) = guard.as_ref() {
                if cached.fetched_at.elapsed() < BOT_STATUS_CACHE_TTL {
                    return Ok((cached.all_ids.clone(), cached.info_by_id.clone()));
                }
            }
        }
        let stale = {
            let guard = self.bot_status_cache.lock().await;
            guard
                .as_ref()
                .map(|c| (c.all_ids.clone(), c.info_by_id.clone()))
        };
        let all = match tokio::time::timeout(Duration::from_secs(10), bot.get_all_groups()).await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                return match stale {
                    Some(v) => Ok(v),
                    None => Err(commands::admin::bot_status_error_text(&e)),
                };
            }
            Err(_) => {
                return match stale {
                    Some(v) => Ok(v),
                    None => Err(commands::admin::bot_status_error_text(
                        "không lấy được danh sách nhóm (quá 10 giây)",
                    )),
                };
            }
        };
        let all_ids: Vec<String> = all.grid_ver_map.keys().cloned().collect();
        // Group info cho tất cả nhóm (dùng chung cho cả danh sách nhóm
        // đang bật lẫn bảng quyền QTV).
        let mut info_by_id: HashMap<String, serde_json::Value> = HashMap::new();
        for batch in all_ids.chunks(20) {
            // Fail-fast 10s mỗi batch: bot ở nhiều nhóm thì /bot status
            // không chờ vô hạn theo từng batch nối tiếp.
            if let Ok(Ok(v)) = tokio::time::timeout(
                Duration::from_secs(10),
                bot.get_group_info(batch.to_vec()),
            )
            .await
            {
                if let Some(map) = v.get("gridInfoMap").and_then(|x| x.as_object()) {
                    for (gid, g) in map {
                        info_by_id.insert(gid.clone(), g.clone());
                    }
                }
            }
        }
        {
            let mut guard = self.bot_status_cache.lock().await;
            *guard = Some(BotStatusCache {
                fetched_at: Instant::now(),
                all_ids: all_ids.clone(),
                info_by_id: info_by_id.clone(),
            });
        }
        Ok((all_ids, info_by_id))
    }

    async fn handle_bot_status(
        &self,
        thread_id: &str,
        is_group: bool,
        cfg: &Config,
    ) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text(commands::admin::bot_status_error_text(
                "bot chưa đăng nhập Zalo",
            ));
        };
        let (all_ids, info_by_id) = match self.bot_status_data(&bot).await {
            Ok(v) => v,
            Err(e) => return Reply::Text(e),
        };
        let stored = match store::threads::get_all_thread_data(&self.thread_store.store)
            .await
        {
            Ok(m) => m,
            Err(e) => {
                return Reply::Text(commands::admin::bot_status_error_text(
                    &e.to_string(),
                ))
            }
        };
        // `info_by_id` đã có từ cache `bot_status_data` ở trên (dùng
        // chung cho cả danh sách nhóm đang bật lẫn bảng quyền QTV).
        let mut summary = commands::admin::BotGroupKeySummary {
            total_groups: all_ids.len(),
            ..Default::default()
        };
        let mut groups: Vec<commands::admin::EnabledGroup> = Vec::new();
        for gid in &all_ids {
            let info = info_by_id.get(gid);
            let role = anti::bot_role_of(info, &bot.uid);
            let raw_name = info
                .and_then(|x| x.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let name = if raw_name.is_empty() {
                format!("Nhóm {}", &gid[gid.len().saturating_sub(6)..])
            } else {
                raw_name.to_string()
            };
            let key_group = commands::admin::BotKeyGroup {
                gid: gid.clone(),
                name: name.clone(),
                role: role.as_str().to_string(),
            };
            match role {
                anti::BotRole::Owner => {
                    summary.owner_count += 1;
                    summary.key_groups.push(key_group);
                }
                anti::BotRole::Deputy => {
                    summary.deputy_count += 1;
                    summary.key_groups.push(key_group);
                }
                anti::BotRole::Member => summary.no_key_groups.push(key_group),
                anti::BotRole::Unknown => summary.unknown_groups.push(key_group),
            }
            let enabled = stored
                .get(gid)
                .map(|d| commands::admin::is_group_bot_enabled(d.bot_enabled))
                .unwrap_or(false);
            if enabled {
                // JS: avatar = avt || fullAvt.
                let avatar = info
                    .and_then(|x| x.get("avt"))
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        info.and_then(|x| x.get("fullAvt"))
                            .and_then(|x| x.as_str())
                    })
                    .unwrap_or("")
                    .to_string();
                groups.push(commands::admin::EnabledGroup {
                    gid: gid.clone(),
                    name,
                    avatar,
                    total_member: info
                        .and_then(|x| x.get("totalMember"))
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0) as u64,
                });
            }
        }
        // Avatar bot thật cho thẻ (JS: profile.avatar): tra qua
        // get_user_info như /menu; không lấy được thì "" → renderer vẽ
        // monogram như trước.
        let (_, _, bot_avatar) = self.requester_profile(&bot.uid).await;
        let spec =
            commands::admin::bot_status_spec(&cfg.name_bot, &bot_avatar, "1.0.0", &groups);
        // Render trên blocking pool (không chặn executor async). Giữ đúng
        // 2 nhánh fallback cũ: ghi file lỗi → câu lỗi; vẽ lỗi → bảng
        // text quyền QTV.
        // Đo thời gian vẽ (xem `note_render_ms`).
        let render_kind = spec
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let render_started = Instant::now();
        let rendered = tokio::task::spawn_blocking(move || canvas::render_jpeg(&spec))
            .await
            .map_err(|e| format!("render task lỗi: {e}"));
        commands::metrics::note_render_ms(
            &render_kind,
            render_started.elapsed().as_millis() as u64,
        );
        match rendered {
            Ok(Ok(jpg)) => {
                let path = std::env::temp_dir().join(format!(
                    "bot-groups-{}.jpg",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &jpg) {
                    Ok(()) => {
                        schedule_cleanup(path.clone());
                        // JS /bot status gửi 2 tin: thẻ bot-groups rồi 1
                        // tin text bảng quyền QTV (bot.js). handle_command
                        // chỉ trả 1 Reply nên thẻ đi qua Reply, bảng QTV
                        // gửi trực tiếp — nhưng phải chờ thẻ đi trước:
                        // listen.rs chỉ gửi Reply SAU khi handle_command
                        // trả về, nên hẹn 2s rồi mới gửi (tiền lệ hẹn
                        // 1.5s ở schedule_exit). Chỉ gửi khi xác minh được
                        // quyền ít nhất 1 nhóm (verificationAvailable của
                        // JS); khi render lỗi thì bảng đã là Reply dự phòng
                        // nên không gửi thêm.
                        if summary.unknown_groups.len() < summary.total_groups {
                            let qtv_text = commands::admin::build_bot_group_key_status(
                                &summary,
                            );
                            let bot_clone = bot.clone();
                            let tid = thread_id.to_string();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(2)).await;
                                if let Err(e) = bot_clone
                                    .send_message(&tid, &qtv_text, is_group)
                                    .await
                                {
                                    eprintln!("[bot] gửi bảng quyền QTV lỗi: {e}");
                                }
                            });
                        }
                        Reply::Attachment {
                            text: String::new(),
                            file: path,
                        }
                    }
                    Err(e) => {
                        Reply::Text(commands::admin::bot_status_error_text(&e.to_string()))
                    }
                }
            }
            // Render lỗi: gửi bảng text quyền QTV thay vì chỉ báo lỗi
            // (JS khi render lỗi thì báo lỗi; bảng text vẫn đúng dữ liệu
            // đã thu thập).
            Ok(Err(_)) | Err(_) => {
                Reply::Text(commands::admin::build_bot_group_key_status(&summary))
            }
        }
    }
}

// Giữ HashSet import dùng cho dedup ở main (tránh warning dead_code khi build riêng).
#[allow(dead_code)]
fn _dedup_hint(_: &HashSet<String>) {}

/// Hẹn thoát process sau 1.5s — đủ để listen.rs gửi reply trước.
/// Dùng cho restart (exit 2), update qua supervisor (exit 3) và
/// update trực tiếp (exit 0, updater tách riêng chạy lại bot).
/// Chỉ hẹn 1 lần: gõ /restart 2 lần không tạo 2 timer chồng nhau.
static EXIT_SCHEDULED: AtomicBool = AtomicBool::new(false);

fn schedule_exit(code: i32) {
    if EXIT_SCHEDULED.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        std::process::exit(code);
    });
}

/// Tham số dòng lệnh để spawn updater tách riêng cho /update trực tiếp:
/// `[binary bot hiện tại, --jt-self-update, <repo_dir tuyệt đối>, --,
/// <argv gốc của bot>]`. Tách riêng thành hàm thuần để test được mà
/// không spawn thật; argv gốc được truyền tiếp để updater exec lại bot
/// mới với đúng tham số cũ (thường là rỗng — bot đọc config qua env).
pub fn self_updater_argv(repo_dir: &std::path::Path) -> Result<(PathBuf, Vec<String>), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("không lấy được đường dẫn binary bot: {e}"))?;
    let mut args = vec![
        commands::admin::SELF_UPDATE_ARG.to_string(),
        repo_dir.to_string_lossy().into_owned(),
        "--".to_string(),
    ];
    args.extend(std::env::args().skip(1));
    Ok((exe, args))
}

/// Spawn updater tách riêng cho /update khi chạy trực tiếp (không có
/// tiến trình giám sát). Updater là chính binary bot chạy với cờ
/// `--jt-self-update`: nó vào process group mới nên không nhận tín hiệu
/// terminal (Ctrl-C) của nhóm bot cũ và sống sau khi bot thoát, tự
/// git pull + cargo build --release + chạy lại binary mới, rồi ghi kết
/// quả vào data/update-result.json để bot mới báo về nhóm khi khởi
/// động (cùng file/kênh với đường supervisor).
///
/// stdin = null; stdout/stderr GIỮ NGUYÊN (inherit) để log của bot mới
/// vẫn hiện trên terminal của user sau khi bot cũ thoát. Hàm chỉ spawn
/// rồi trả ngay — bot hẹn thoát sau 1.5s (schedule_exit) để ack kịp gửi.
/// Dùng `process_group(0)` của std (setpgid) thay vì setsid để không
/// cần thêm dep libc (đổi Cargo.lock) và chạy được cả trên macOS
/// (không có lệnh `setsid`).
#[cfg(unix)]
pub fn spawn_detached_self_updater(repo_dir: &std::path::Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let (exe, args) = self_updater_argv(repo_dir)?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        // Process group mới (pgid = pid của updater): tách khỏi nhóm
        // của bot — Ctrl-C / thoát của bot không giết updater.
        .process_group(0);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("không spawn được updater {exe:?}: {e}"))
}

/// Tự cập nhật khi chạy trực tiếp chỉ hỗ trợ Unix (macOS/Linux) vì
/// cần setsid để updater sống sau khi bot thoát.
#[cfg(not(unix))]
pub fn spawn_detached_self_updater(_repo_dir: &std::path::Path) -> Result<(), String> {
    Err("tự cập nhật khi chạy trực tiếp chỉ hỗ trợ macOS/Linux".to_string())
}

/// Vẽ thẻ Canvas từ spec; lỗi ở bất kỳ bước nào thì gửi text dự phòng
/// (đúng hành vi fallback của JS reply.card). Dùng cho thẻ events,
/// admin, Anti-Guard. Async: render chạy trên blocking pool.
async fn render_card_or_fallback(thread_id: &str, spec: &serde_json::Value, fallback: String) -> Reply {
    render_card_with_caption(thread_id, spec, String::new(), fallback).await
}

/// Render spec Canvas thành file PNG tạm rồi trả Attachment kèm
/// caption cho trước (caption rỗng → như render_card_or_fallback).
/// Lỗi render → text fallback (không crash). Dùng cho /ask: caption
/// là lời chào theo vai trò — listen.rs gắn tag + JOHNTRAN lên đầu.
async fn render_card_with_caption(
    thread_id: &str,
    spec: &serde_json::Value,
    caption: String,
    fallback: String,
) -> Reply {
    let spec = commands::stylecmd::with_flat_for_group(spec.clone(), thread_id);
    let file_name = format!(
        "card-{}.jpg",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    match Router::render_jpeg_to_temp(file_name, spec.clone()).await {
        Ok(path) => {
            schedule_cleanup(path.clone());
            Reply::Attachment { text: caption, file: path }
        }
        Err(_) => Reply::Text(fallback),
    }
}

/// Như `render_card_with_caption` nhưng thẻ tự thu hồi sau
/// `recall_secs` giây (thẻ mở rõ của /mở: 30 giây — listen.rs hẹn
/// `undo_message` sau khi gửi xong, dùng id tin đã gửi).
async fn render_card_with_caption_recall(
    spec: &serde_json::Value,
    caption: String,
    fallback: String,
    recall_secs: u64,
) -> Reply {
    let file_name = format!(
        "card-{}.jpg",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    match Router::render_jpeg_to_temp(file_name, spec.clone()).await {
        Ok(path) => {
            schedule_cleanup(path.clone());
            Reply::AttachmentRecall { text: caption, file: path, recall_secs }
        }
        Err(_) => Reply::Text(fallback),
    }
}

/// Vẽ thẻ thư mục (`menu-folder`) kèm danh sách text các lệnh trong nhóm
/// và tag người gọi ở đầu caption (dùng cho `/game`, `/info`, ... hoặc `/menu <nhóm>`).
/// Vẽ thẻ thư mục (`menu-folder`) kèm danh sách text các lệnh trong nhóm
/// và tag người gọi ở đầu caption (dùng cho `/game`, `/info`, ... hoặc `/menu <nhóm>`).
/// Caption + spec đúng JS `core/handle/handleCommand.js` (nhánh folder):
/// caption = @tên, câu chào, câu gợi ý, heading, danh sách lệnh (dùng
/// `usage`, không phải tên lệnh), gợi ý ví dụ; spec kèm `requesterName` /
/// `requesterAvatarUrl` / `botVersion` (+ `requesterAvatarPath` local để
/// renderer vẽ ảnh thật khi cần).
/// Async: render chạy trên blocking pool.
async fn render_folder_menu(
    thread_id: &str,
    slug_or_name: &str,
    uid_from: &str,
    requester_name: &str,
    requester_avatar_url: &str,
    requester_avatar_path: &str,
    cfg: &Config,
) -> Option<Reply> {
    let key = commands::syscmds::resolve_menu_slug(slug_or_name);
    let is_admin = Router::is_admin(cfg, uid_from);
    let is_support = Router::is_support(cfg, uid_from);
    let groups = commands::admin::collect_menu_groups(is_admin, is_support);
    let found = groups.into_iter().find(|g| {
        commands::syscmds::resolve_menu_slug(g.group.slug) == key
            || commands::syscmds::resolve_menu_slug(g.group.name) == key
    })?;

    let prefix = &cfg.prefix;
    let display_name = if requester_name.trim().is_empty() {
        uid_from
    } else {
        requester_name.trim()
    };
    let tag = format!("@{display_name}");
    let role = commands::syscmds::requester_role(uid_from, cfg);
    let greeting = commands::syscmds::requester_greeting(role);
    let prompt = commands::syscmds::requester_prompt(role);
    let heading = if commands::syscmds::resolve_menu_slug(found.group.slug) == "game" {
        "🎮 DANH SÁCH GAME MINI".to_string()
    } else {
        format!(
            "{} DANH SÁCH LỆNH {}",
            found.group.icon,
            found.group.name.to_uppercase()
        )
    };
    let mut lines = vec![
        tag.clone(),
        greeting.to_string(),
        prompt.to_string(),
        heading,
        String::new(),
    ];
    for c in &found.commands {
        let usage = if c.usage.is_empty() { c.name } else { c.usage };
        let desc = if c.description.is_empty() {
            "Chưa có mô tả"
        } else {
            c.description
        };
        lines.push(format!("➜ {prefix}{usage} — {desc}"));
    }
    lines.push(String::new());
    let hint = {
        let examples: Vec<String> = found
            .commands
            .iter()
            .take(3)
            .map(|c| {
                let usage = if c.usage.is_empty() { c.name } else { c.usage };
                format!("{prefix}{usage}")
            })
            .collect();
        if examples.is_empty() {
            format!("📂 Thư mục này chưa có lệnh khả dụng. Gõ {prefix}menu để xem danh mục khác.")
        } else {
            format!(
                "💡 Xem chi tiết cách dùng, hãy gõ trực tiếp: {}...",
                examples.join(", ")
            )
        }
    };
    lines.push(format!("* {hint} *"));
    let text = lines.join("\n");

    let cmd_items: Vec<serde_json::Value> = found
        .commands
        .iter()
        .map(|c| {
            serde_json::json!({
                "name": format!("{}{}", prefix, c.name),
                "usage": format!("{}{}", prefix, c.usage),
            })
        })
        .collect();
    let avatar_path = if !requester_avatar_path.is_empty() {
        requester_avatar_path
    } else if !requester_avatar_url.is_empty()
        && !requester_avatar_url.starts_with("http://")
        && !requester_avatar_url.starts_with("https://")
    {
        requester_avatar_url
    } else {
        ""
    };
    let spec = serde_json::json!({
        "type": "menu-folder",
        "slug": found.group.slug,
        "title": found.group.name,
        "subtitle": found.group.description,
        "theme": "Aurora Cyber",
        "folderName": found.group.name,
        "folderSlug": found.group.slug,
        "folderIcon": found.group.icon,
        "folderDescription": found.group.description,
        "requesterName": display_name,
        "requesterAvatarUrl": requester_avatar_url,
        "requesterAvatarPath": avatar_path,
        "botVersion": "1.0.0",
        "count": found.count,
        "totalCommands": found.count,
        "commands": cmd_items,
        "footer": format!("{} lệnh • Gõ {}menu để quay lại", found.count, prefix),
    });

    let mentions = vec![SendMention {
        uid: uid_from.to_string(),
        pos: 0,
        len: tag.encode_utf16().count() as i64,
    }];

    match Router::render_jpeg_to_temp_for_group(
        format!(
            "folder-{}-{}.jpg",
            found.group.slug,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ),
        spec, thread_id
    )
    .await
    {
        Ok(path) => {
            schedule_cleanup(path.clone());
            Some(Reply::AttachmentWithMentions {
                text,
                file: path,
                mentions,
            })
        }
        Err(_) => Some(Reply::Text(text)),
    }
}

/// Spec JSON cho thẻ Bảo vệ nhóm (`anti-panel`): 21 mục theo đúng thứ tự
/// `anti::MENU_ITEMS`, trạng thái là cờ thật của nhóm, tag dưới tên dùng
/// `anti::display_tag` (detail ngắn, dài quá thì lệnh toggle). `bot_role_notice`
/// là dòng ghi chú QTV của bot (`anti::bot_role_notice`) để thẻ hiện rõ lý
/// do khi bot chưa có QTV (như menu text của JS) thay vì chỉ toàn TẮT.
fn anti_panel_spec(
    data: &ThreadData,
    requester_name: &str,
    requester_avatar: &str,
    bot_version: &str,
    bot_role_notice: &str,
) -> serde_json::Value {
    let items: Vec<serde_json::Value> = anti::MENU_ITEMS
        .iter()
        .map(|item| {
            serde_json::json!({
                "label": item.short,
                "tag": anti::display_tag(item),
                "icon": item.icon,
                "tone": item.tone,
                "enabled": anti_flag(data, item.key),
            })
        })
        .collect();
    let enabled_count = items
        .iter()
        .filter(|it| it.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false))
        .count();
    let avatar_path = if !requester_avatar.is_empty()
        && !requester_avatar.starts_with("http://")
        && !requester_avatar.starts_with("https://")
    {
        requester_avatar
    } else {
        ""
    };
    serde_json::json!({
        "type": "anti-panel",
        "requesterName": requester_name,
        "requesterAvatarPath": avatar_path,
        "botVersion": bot_version,
        "enabledCount": enabled_count,
        "botRoleNotice": bot_role_notice,
        "items": items,
    })
}

impl Router {
    /// Vẽ ảnh bảng Bảo vệ nhóm cho `/anti` trần (trạng thái thật của
    /// nhóm); render lỗi thì rơi về text menu cũ `build_menu_text`.
    async fn render_anti_panel(
        &self,
        thread_id: &str,
        uid_from: &str,
        requester_name: &str,
        requester_avatar: &str,
        cfg: &Config,
    ) -> Reply {
        let data = self
            .thread_store
            .get_data(thread_id)
            .await
            .unwrap_or_default();
        // Role QTV của bot (cache group info 60s, như đường toggle):
        // không có bot/info thì Unknown — thẻ vẫn hiện dòng "chưa xác
        // minh được" thay vì im lặng như trước.
        let bot_role = match self.bot_and_group_info(thread_id).await {
            Some((bot, info)) => anti::bot_role_of(info.as_ref(), &bot.uid),
            None => anti::BotRole::Unknown,
        };
        let spec = anti_panel_spec(
            &data,
            requester_name,
            requester_avatar,
            "1.0.2",
            anti::bot_role_notice(bot_role),
        );
        let enabled_count = spec
            .get("enabledCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let display_name = if requester_name.trim().is_empty() {
            uid_from
        } else {
            requester_name.trim()
        };
        let tag = format!("@{display_name}");
        let text = format!(
            "{tag}\n🛡️ Bảo vệ nhóm (Anti-Protection) — {enabled_count}/21 đang BẬT\nBật/tắt nhanh: /anti link|undo|spam on|off"
        );
        let mentions = vec![SendMention {
            uid: uid_from.to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        }];
        match Self::render_jpeg_to_temp_for_group(
            format!(
                "anti-{}.jpg",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ),
            spec, thread_id
        )
        .await
        {
            Ok(path) => {
                schedule_cleanup(path.clone());
                Reply::AttachmentWithMentions {
                    text,
                    file: path,
                    mentions,
                }
            }
            Err(_) => Reply::Text(anti::build_menu_text(
                &|k| anti_flag(&data, k),
                &cfg.prefix,
            )),
        }
    }
}

/// Gắn tag @tên người gửi vào reply thẻ/text (quy tắc chung: mọi câu
/// trả lời đều @mention người gọi — mention thật qua API, không chỉ gõ
/// "@Tên" trong text). Dùng cho các reply đi đường tin thường (AFK gỡ/
/// báo) vì đường đó không qua lớp gắn tag trung tâm của listen.rs (chỉ
/// đường lệnh mới có — các nhánh /gif, /pin, /meme, /afk đã được lớp đó
/// tag). Hình dạng y hệt lớp trung tâm: text `"@tên\n..."`, caption rỗng
/// → `"@tên"`, mention pos 0, len UTF-16 của "@tên". Tên rỗng → trả
/// nguyên reply (không tag được). Đã tag rồi thì giữ nguyên.
fn tag_reply_with_sender(reply: Reply, uid: &str, name: &str) -> Reply {
    let name = name.trim();
    if name.is_empty() {
        return reply;
    }
    let tag = format!("@{name}");
    let mention = SendMention {
        uid: uid.to_string(),
        pos: 0,
        len: tag.encode_utf16().count() as i64,
    };
    match reply {
        Reply::Text(t) if !t.trim().is_empty() && !t.starts_with(&tag) => {
            Reply::TextWithMentions {
                text: format!("{tag}\n{t}"),
                mentions: vec![mention],
            }
        }
        Reply::Attachment { text, file } if !text.starts_with(&tag) => {
            let tagged = if text.trim().is_empty() {
                tag
            } else {
                format!("{tag}\n{text}")
            };
            Reply::AttachmentWithMentions {
                text: tagged,
                file,
                mentions: vec![mention],
            }
        }
        other => other,
    }
}

/// Chuyển `MediaOutcome` của commands::media sang `Reply` của router.
/// Async vì nhánh Card render Canvas trên blocking pool.
/// Chuyển `MediaOutcome` của commands::media thành `Reply` — `thread_id`
/// chỉ dùng để nhét cờ Flat khi nhóm đã chọn mẫu 7 (xem
/// `stylecmd::with_flat_for_group`): Card/AnimatedCard là spec
/// "media-card" nên bật `render_media_card_flat`; Text/File/Voice
/// không phải Canvas nên không chạm.
async fn media_outcome_to_reply(thread_id: &str, out: commands::media::MediaOutcome) -> Reply {
    match out {
        commands::media::MediaOutcome::Text(t) => Reply::Text(t),
        commands::media::MediaOutcome::File {
            text,
            path,
            mention_uid,
        } => {
            schedule_cleanup(path.clone());
            match mention_uid {
                Some(uid) => {
                    // /hon: tên người nhận nằm đầu caption
                    // ("{name} 𝗕𝗮𝗲 ...") — mention phủ đúng span tên
                    // (pos 0, len UTF-16 của tên) để Zalo
                    // highlight/báo tag thật, như menu làm với tag
                    // "@{name}". Không tách được tên thì giữ
                    // Attachment thường (không tag sai span).
                    match text.strip_suffix(" 𝗕𝗮𝗲 𝗰𝗵𝗼 𝗮𝗻𝗵 𝘁𝗵𝗼̛𝗺 𝗺𝗼̣̂𝘁 𝗰𝗮́𝗶 𝗻𝗲̀ 💞") {
                        Some(name) => {
                            // Tính len trước khi move `text` vào Reply.
                            let len = name.encode_utf16().count() as i64;
                            Reply::AttachmentWithMentions {
                                text,
                                file: path,
                                mentions: vec![SendMention {
                                    uid,
                                    pos: 0,
                                    len,
                                }],
                            }
                        }
                        None => Reply::Attachment { text, file: path },
                    }
                }
                None => Reply::Attachment { text, file: path },
            }
        }
        commands::media::MediaOutcome::Voice { path } => {
            schedule_cleanup(path.clone());
            // Voice note (AAC, /getvoice trích từ video) phải gửi
            // qua Reply::Voice để listen.rs gửi dạng voice — gửi
            // như file đính kèm thì user chỉ thấy file, không
            // thấy voice note (cùng lớp lỗi với /noi).
            Reply::Voice {
                text: String::new(),
                file: path,
                mentions: vec![],
            }
        }
        commands::media::MediaOutcome::Card { spec } => {
            let spec = commands::stylecmd::with_flat_for_group(spec, thread_id);
            render_card_or_fallback(thread_id, &spec, "Không thể tạo thẻ Canvas.".to_string()).await
        }
        commands::media::MediaOutcome::AnimatedCard { spec, gif_path } => {
            let spec = commands::stylecmd::with_flat_for_group(spec, thread_id);
            let file_name = format!(
                "jt-card-{}.gif",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
            let rendered = Router::render_gif_to_temp(file_name, spec, gif_path.clone()).await;
            // File GIF gốc đã tải về chỉ cần để render — dọn ngay sau đó.
            let _ = std::fs::remove_file(&gif_path);
            match rendered {
                Ok(path) => {
                    schedule_cleanup(path.clone());
                    Reply::Attachment {
                        text: String::new(),
                        file: path,
                    }
                }
                Err(_) => Reply::Text("Không thể tạo thẻ GIF động.".to_string()),
            }
        }
    }
}

/// Map kết quả đổi MP3→AAC của /noi sang Reply: đổi được thì gửi
/// voice note (AAC), lỗi thì báo rõ về nhóm — KHÔNG bao giờ gửi
/// file mp3 dạng đính kèm như trước (user chỉ thấy text + file,
/// không thấy voice note). Dọn cả mp3 gốc + aac sau khi gửi
/// (schedule_cleanup 180s, đủ cho timeout gửi voice).
fn noi_voice_reply(mp3_path: PathBuf, text: String, converted: Result<PathBuf, String>) -> Reply {
    match converted {
        Ok(aac_path) => {
            schedule_cleanup(mp3_path);
            schedule_cleanup(aac_path.clone());
            Reply::Voice {
                text,
                file: aac_path,
                mentions: vec![],
            }
        }
        Err(e) => {
            schedule_cleanup(mp3_path);
            Reply::Text(format!("❌ Không đổi được mp3 sang AAC: {e}"))
        }
    }
}

/// `/welcome test` có cần gửi thêm thẻ goodbye không: đúng lệnh test
/// VÀ thẻ welcome đầu đã có — dạng `Attachment` (render được) hoặc
/// `AttachmentWithMentions` (thẻ test kèm tag người gọi) hoặc `Text`
/// caption chào (render lỗi, `run_welcome` trả caption fallback
/// "👋 Chào mừng ..." làm text — JS vẫn gửi lượt goodbye sau đó).
/// Các Text lỗi khác (không phải nhóm, không đọc được store) thì không
/// gửi thẻ thứ hai.
fn welcome_test_needs_goodbye(args: &[String], first: &Reply) -> bool {
    let is_test = matches!(
        args.first().map(|a| a.to_lowercase()).as_deref(),
        Some("test" | "preview" | "xem" | "demo")
    );
    if !is_test {
        return false;
    }
    match first {
        Reply::Attachment { .. } | Reply::AttachmentWithMentions { .. } => true,
        Reply::Text(t) => t.starts_with("👋 Chào mừng "),
        _ => false,
    }
}

/// Chuyển CmdReply của commands sang Reply của router (dùng cho
/// /menu, /card — các lệnh trả CmdReply trực tiếp).
fn cmd_reply_to_reply(r: commands::CmdReply) -> Reply {
    match r {
        commands::CmdReply::Text(t) => Reply::Text(t),
        commands::CmdReply::Attachment { text, file } => {
            Reply::Attachment { text, file }
        }
        commands::CmdReply::AttachmentWithMentions {
            text,
            file,
            mentions,
        } => Reply::AttachmentWithMentions {
            text,
            file,
            mentions,
        },
        commands::CmdReply::AttachmentRecall {
            text,
            file,
            recall_secs,
        } => Reply::AttachmentRecall {
            text,
            file,
            recall_secs,
        },
        commands::CmdReply::AttachmentWithFollowupText {
            text,
            file,
            followup,
        } => Reply::AttachmentWithFollowupText {
            text,
            file,
            mentions: vec![],
            followup,
            followup_mentions: vec![],
        },
        // Voice (AAC): giữ nguyên dạng voice để listen.rs gửi qua
        // ZaloBot::send_voice (upload_voice_url + send_voice đã có
        // trong zalo) thay vì gửi như file đính kèm.
        commands::CmdReply::Voice { text, file } => Reply::Voice {
            text,
            file,
            mentions: vec![],
        },
        commands::CmdReply::None => Reply::None,
    }
}

/// Render lại danh sách nhạc của 1 trang cho next/prev và kết quả tìm
/// kiếm (hàm dự phòng text, hiện chưa có caller): header + số trang +
/// các thẻ bài của trang đó + hướng dẫn chọn số. Số thứ tự hiển thị là
/// số THEO TRANG (khớp badge trên thẻ lưới + Pick theo trang).
fn render_music_page(p: &Pending) -> String {
    let total = p.tracks.len();
    let total_pages = total.div_ceil(MUSIC_PAGE_SIZE).max(1);
    let page = p.page.clamp(1, total_pages as i64);
    let start = ((page - 1) as usize) * MUSIC_PAGE_SIZE;
    let end = (start + MUSIC_PAGE_SIZE).min(total);
    let mut text = track_header(&p.query, &p.tracks, "SoundCloud");
    text.push_str(&format!("\n📄 Trang {page}/{total_pages}"));
    for (i, t) in p.tracks[start..end].iter().enumerate() {
        text.push('\n');
        text.push_str(&track_card(t, start + i, total));
    }
    text.push('\n');
    text.push_str(&pick_prompt());
    text
}

/// 10 nhóm menu + số lệnh mỗi nhóm — đếm từ `collect_menu_groups`
/// thật của registry (không hardcode): ADMIN 8 (số 9 cũ là số ảo —
/// không có lệnh admin thứ 9 nào, đã kiểm chứng tận gốc JS
/// `c3e94d38^`), SPECIAL 8, BOT 10 (có /style + /add + /prefix +
/// /setprefix),
/// TOOLS 6 (có /checkapi),
/// tổng 77 = 78 lệnh registry trừ `menu` (không thuộc nhóm nào).
/// Nhóm Test 0 lệnh nên không đưa vào. Thứ tự xếp theo
/// MENU_PRIORITY của syscmds (info → hidden) như renderer JS.
fn menu_groups() -> Vec<commands::syscmds::MenuGroup> {
    // Mô tả riêng của router cho từng nhóm (giữ nguyên wording cũ);
    // số lượng lấy từ registry thật, không hardcode.
    const DESCS: &[(&str, &str, &str)] = &[
        ("Info", "info", "Thông tin tài khoản & hướng dẫn"),
        ("Utility", "public", "Tiện ích dùng chung cho mọi người"),
        ("Music", "music", "Tìm kiếm và nghe nhạc"),
        ("Game", "game", "Trò chơi giải trí"),
        ("Tools", "tools", "Tự động hóa tác vụ"),
        ("Anti", "anti", "Bảo vệ nhóm và chống spam"),
        ("Group", "manager", "Quản lý thành viên và tin nhắn"),
        ("Admin", "admin", "Lệnh dành cho quản trị viên"),
        ("Bot", "bot", "Theo dõi và điều khiển hoạt động bot"),
        ("Special", "hidden", "Các lệnh đặc biệt, không hiển thị công khai"),
    ];
    let counts = commands::admin::collect_menu_groups(true, false);
    let mut groups: Vec<commands::syscmds::MenuGroup> = DESCS
        .iter()
        .map(|(name, slug, desc)| {
            let count = counts
                .iter()
                .find(|gc| gc.group.slug == *slug)
                .map(|gc| gc.count)
                .unwrap_or(0);
            commands::syscmds::MenuGroup {
                name: name.to_string(),
                usage: format!("{count} lệnh"),
                category: desc.to_string(),
                slug: slug.to_string(),
            }
        })
        .collect();
    commands::syscmds::sort_menu_groups(&mut groups);
    groups
}

/// Tổng số lệnh trên menu (tổng các nhóm) — dùng thay số 68 cứng.
fn menu_total() -> usize {
    menu_groups()
        .iter()
        .map(|g| {
            g.usage
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0)
        })
        .sum()
}

/// Đổi kết quả `MessageCacheClient::query` thành Value cho
/// `commands::eventcmds::get_recent_messages`. Worker trả object đã
/// chuẩn hóa (`threadType`/`timestampMs`) mà `get_recent_messages`
/// KHÔNG đọc (nó đọc `type`/`timestamp` — xem
/// `cached_message_from_value`); đường spawn cũ đưa thẳng object
/// chuẩn hóa vào nên mọi tin đều bị loại (thread_type None, timestamp
/// 0) và /delmsg luôn báo cache trống. Đổi đúng key ở đây để /delmsg
/// vừa nhanh (worker thường trực) vừa tìm được tin.
fn shared_cache_entries_to_values(
    messages: &[cache::CachedMessage],
) -> Vec<serde_json::Value> {
    messages
        .iter()
        .map(|m| {
            serde_json::json!({
                "key": m.key,
                "msgId": m.msg_id,
                "cliMsgId": m.cli_msg_id,
                "uidFrom": m.uid_from,
                "threadId": m.thread_id,
                "timestamp": m.timestamp_ms,
                "type": m.thread_type,
            })
        })
        .collect()
}

/// Tra tin nhắn gần đây qua worker cache (binary `message-cache`,
/// file snapshot `data/message_cache.json` — cùng đường dẫn JS dùng ở
/// utils/messageCache.js). Đường FALLBACK khi Router chưa nối client
/// cache thường trực (`set_message_cache_client`): spawn 1 lần/query,
/// worker nạp snapshot lúc khởi động, đọc 1 dòng request rồi trả 1
/// dòng response; đóng stdin thì worker thoát. Trả danh sách entry
/// (Value thô) để `get_recent_messages` lọc tiếp.
async fn query_message_cache(
    thread_id: &str,
    uid_from: &str,
    since_ms: i64,
    limit: i64,
) -> Result<Vec<serde_json::Value>, String> {
    use tokio::io::AsyncWriteExt;
    let path = binary_path("message-cache");
    let req = serde_json::json!({
        "id": 1,
        "op": "query",
        "thread_id": thread_id,
        "uid_from": uid_from,
        "since_ms": since_ms,
        "limit": limit,
    });
    let mut child = tokio::process::Command::new(&path)
        .arg("data/message_cache.json")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("không chạy được message-cache: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin
            .write_all(format!("{req}\n").as_bytes())
            .await;
        // stdin đóng khi drop → worker đọc EOF rồi thoát.
    }
    let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .map_err(|_| "message-cache timeout sau 10s".to_string())?
        .map_err(|e| format!("đọc message-cache lỗi: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .ok_or("message-cache không trả gì")?;
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| format!("message-cache trả JSON lỗi: {e}"))?;
    if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
        return Err(v
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("cache query thất bại")
            .to_string());
    }
    Ok(v.get("messages")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default())
}

/// Lấy NGUYÊN VẸN 1 tin theo key (`<thread_id>:<cliMsgId|msgId>`) qua
/// worker message-cache — đường FALLBACK khi Router chưa nối client
/// thường trực (`set_message_cache_client`): spawn 1 lần, worker nạp
/// snapshot lúc khởi động, đọc 1 dòng request rồi trả 1 dòng response;
/// đóng stdin thì worker thoát. Dùng cho antirecall khi `RecentMap`
/// miss (tin cũ). Key không có → `Ok(None)` (không lỗi).
async fn get_message_cache_entry(key: &str) -> Result<Option<serde_json::Value>, String> {
    use tokio::io::AsyncWriteExt;
    let path = binary_path("message-cache");
    let req = serde_json::json!({
        "id": 1,
        "op": "get",
        "key": key,
    });
    let mut child = tokio::process::Command::new(&path)
        .arg("data/message_cache.json")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("không chạy được message-cache: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{req}\n").as_bytes()).await;
        // stdin đóng khi drop → worker đọc EOF rồi thoát.
    }
    let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .map_err(|_| "message-cache timeout sau 10s".to_string())?
        .map_err(|e| format!("đọc message-cache lỗi: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .ok_or("message-cache không trả gì")?;
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| format!("message-cache trả JSON lỗi: {e}"))?;
    if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
        return Err(v
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("cache get thất bại")
            .to_string());
    }
    if v.get("found").and_then(|x| x.as_bool()) != Some(true) {
        return Ok(None);
    }
    Ok(v.get("value").cloned())
}

/// Ghi 1 cờ sự kiện vào ThreadData (cờ nào theo EventField).
fn set_event_flag(
    data: &mut ThreadData,
    field: commands::admin::EventField,
    enabled: bool,
) {
    use commands::admin::EventField;
    match field {
        EventField::Welcome => data.event_welcome = Some(enabled),
        EventField::Bye => data.event_bye = Some(enabled),
        EventField::Rank => data.event_rank = Some(enabled),
        EventField::Guard => data.event_guard = Some(enabled),
    }
}

/// Ghi 1 cờ bool của nhóm vào ThreadData theo key
/// (admin_only / support_only / box_only).
fn set_thread_bool(data: &mut ThreadData, key: &str, enabled: bool) {
    match key {
        "admin_only" => data.admin_only = Some(enabled),
        "support_only" => data.support_only = Some(enabled),
        "box_only" => data.box_only = Some(enabled),
        _ => {}
    }
}

/// Tìm tên hiển thị của 1 UID trong kết quả get_user_info của zalo
/// (UserInfoResponse: changed_profiles / unchanged_profiles là map
/// key "{uid}_0" → profile có displayName). Không thấy → None.
fn user_display_name(value: &serde_json::Value, uid: &str) -> Option<String> {
    for bucket in ["changed_profiles", "unchanged_profiles"] {
        if let Some(map) = value.get(bucket).and_then(|v| v.as_object()) {
            for key in [format!("{uid}_0"), uid.to_string()] {
                if let Some(profile) = map.get(&key) {
                    if let Some(name) = profile
                        .get("displayName")
                        .or_else(|| profile.get("display_name"))
                        .or_else(|| profile.get("name"))
                        .and_then(|v| v.as_str())
                    {
                        if !name.is_empty() {
                            return Some(name.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Hẹn xóa file tạm sau 60s — như JS xóa ảnh Canvas/mp3 sau 60s.
/// Lỗi tải media có phải "không còn tồn tại / hết hạn" không (JS
/// `isNotFoundError` trong core/stk/command.js: HTTP 404 hoặc câu lỗi
/// chứa 404/not found/hết hạn lưu trữ). /stk dùng để quyết định fallback
/// sang avatar khi ảnh được reply đã hết hạn.
fn is_stk_not_found_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("404")
        || lower.contains("not found")
        || lower.contains("hết hạn")
        || lower.contains("het han")
}

/// Map kết quả /tiktok sang Reply — tách riêng để test được mà không
/// cần gọi TikTok thật. JS gốc (`plugins/commands/tiktok.js`,
/// `buildSendableAttachments`) gửi CẢ video.mp4 và audio (mp3/m4a)
/// trong 1 tin, caption ghi "🎵 Nhạc gốc (đính kèm)": Media 2 file
/// [video, audio] phải trả `Attachments` giữ đủ cả 2 file theo đúng
/// thứ tự đó, KHÔNG được bỏ file nhạc như code cũ (`files.first()` +
/// `schedule_cleanup` cho phần còn lại). File rỗng → Text.
/// Dọn file tạm muộn dần theo thứ tự: file thứ i chỉ bắt đầu gửi sau
/// khi i file trước đã gửi xong (mỗi file chặn tối đa 150s ở
/// listen.rs) nên hẹn 180s, 360s, ... để file sau không bị xóa
/// giữa lúc upload.
fn tiktok_outcome_to_reply(outcome: commands::tiktok::TiktokOutcome) -> Reply {
    match outcome {
        commands::tiktok::TiktokOutcome::Text(t) => Reply::Text(t),
        commands::tiktok::TiktokOutcome::Media {
            text,
            files,
            temp_dir,
        } => {
            if files.is_empty() {
                commands::tiktok::cleanup_temp_dir(&temp_dir);
                Reply::Text(text)
            } else {
                for (i, f) in files.iter().enumerate() {
                    schedule_cleanup_after(f.clone(), 180 + (i as u64) * 180);
                }
                let _ = temp_dir;
                Reply::Attachments {
                    text,
                    files,
                    mentions: vec![],
                }
            }
        }
    }
}

fn schedule_cleanup_after(path: PathBuf, secs: u64) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        let _ = std::fs::remove_file(&path);
    });
}

/// Xóa file tạm sau 180s — PHẢI dài hơn ATTACH_SEND_TIMEOUT (150s,
/// listen.rs): file đính kèm vẫn có thể đang upload/chờ event
/// `file_done` của Zalo thì timer 60s cũ xóa mất file giữa chừng
/// (video /vdgirl: caption đã hiện mà video chưa tới).
fn schedule_cleanup(path: PathBuf) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(180)).await;
        let _ = std::fs::remove_file(&path);
    });
}

/// Dựng URL gửi sticker: cắt query cũ + thêm `?sticker.webp` (đúng
/// JS `buildStickerUrl`), rồi gắn watermark đã percent-encode.
/// Watermark cũ nối UTF-8 thô `?Concubiếtbay...` ngay sau URL —
/// nếu URL CDN vốn đã có query thì dấu `?` thứ hai làm hỏng tham
/// số, mobile fetch mới có thể 403 (desktop dùng cache nên vẫn hiện).
/// Dựng URL gửi sticker — đúng JS `buildStickerUrl(url, true)`
/// (core/stickerService.js): cắt query cũ, ép đuôi thành `.webp`,
/// thêm `?sticker.webp`, KHÔNG gắn watermark. Bản cũ dùng
/// `force_webp=false` + watermark percent-encode sau `?sticker.webp`
/// nên URL giữ đuôi `.jpg` của CDN và không kết thúc bằng
/// `?sticker.webp` — client decode tĩnh + nền trắng (live 19:04).
fn sticker_send_url(cdn_url: &str) -> String {
    zalo::client::build_sticker_url(cdn_url, true)
}

/// Tải ảnh bìa SoundCloud (`Track.thumbnail`) về file temp để renderer
/// now-playing vẽ cover thật — port `fetchThumb` của JS (GET buffer,
/// timeout 10s, 1 retry, lỗi → null). Trả `None` khi tải lỗi/timeout/
/// ảnh rỗng — caller bỏ qua, canvas tự vẽ cover fallback. Không bao
/// giờ trả Err: lỗi ảnh không được làm hỏng voice đã gửi trước đó.
/// Cache audio /scl + ảnh bìa trên đĩa (mục 10, phần b) — dùng chung
/// `media::cache::MediaCache` với /tiktok + autodown: TTL 24h, tối đa
/// 500MB, xóa file cũ nhất khi vượt (xem `media::cache::MediaCache`).
/// Key là chuỗi bất kỳ (cache hash SHA-256 của key), KHÔNG nhất thiết
/// là URL: link stream SoundCloud có ký và xoay theo lần resolve nên
/// key theo URL sẽ trượt mãi — audio key theo track id + chất lượng
/// (128/320) mới trúng khi chọn lại cùng bài; ảnh bìa key theo đúng
/// URL ảnh (URL bìa ổn định theo track).
/// Chỉ cache nhạc/ảnh công khai đã tải về; KHÔNG cache cookie/account
/// (cache này không bao giờ nhận các file đó).
/// - `scl-aac:{id}:{q}`: AAC đã convert xong (đường gửi voice).
/// - `scl-mp3:{id}:{q}`: MP3 sau tải/transcode HLS (còn phải convert).
/// `media_cache_copy_to_temp` trả về file TẠM MỚI copy từ cache (không
/// bao giờ trả thẳng đường dẫn file cache): caller vẫn
/// `schedule_cleanup` file tạm sau 180s như cũ, file cache gốc không
/// bao giờ bị xóa nhầm.
static SCL_CACHE_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Slot cache prefetch voice /scl (xem field `scl_prefetch` trên Router).
type SclPrefetchSlot = Arc<Mutex<HashMap<String, SclPrefetchEntry>>>;

#[derive(Clone)]
struct SclPrefetchEntry {
    state: SclPrefetchState,
    fetched_at: Instant,
}

#[derive(Clone)]
enum SclPrefetchState {
    /// Đang resolve/tải/convert/upload ở nền.
    Pending,
    /// Đã có voiceUrl (URL file .aac đã upload lên Zalo) — pick gửi ngay.
    Ready(String),
    /// Prefetch lỗi (mạng/upload) — pick chạy đường cũ.
    Failed,
}

/// Prefetch tối đa 3 bài đầu trang 1 (đỡ tốn băng thông/CPU).
const SCL_PREFETCH_TOP_N: usize = 3;
/// TTL voiceUrl prefetch: 30 phút (URL CDN Zalo bền nhưng không tin vô hạn).
const SCL_PREFETCH_TTL: Duration = Duration::from_secs(1800);
/// Tối đa entry prefetch trong RAM (vượt thì đuổi entry cũ nhất).
const SCL_PREFETCH_MAX_ENTRIES: usize = 64;
/// Pick chờ prefetch Pending tối đa 25s: log live 2026-12-05 prefetch
/// xong sau ~19.5s (pick cũ 26.9s vì làm trùng việc) — 25s phủ được
/// case đó; quá thì pick chạy đường cũ, không kẹt vô hạn.
const SCL_PREFETCH_WAIT_TIMEOUT: Duration = Duration::from_secs(25);
/// Khoảng thăm slot khi chờ prefetch (đủ nhanh để pick gửi ngay khi
/// prefetch xong, đủ thưa để không quay lock liên tục).
const SCL_PREFETCH_WAIT_POLL: Duration = Duration::from_millis(250);

/// Kết quả nhìn nhanh 1 entry prefetch (không lấy/xóa).
enum SclPrefetchPeek {
    /// Đã có voiceUrl còn hạn, dùng được ngay.
    Ready(String),
    /// Đang resolve/tải/convert/upload ở nền.
    Pending,
    /// Prefetch đã lỗi — pick chạy đường cũ.
    Failed,
    /// Không có entry / hết hạn (Pending/Ready cũ) — như chưa prefetch.
    Missing,
}

/// Nhìn nhanh entry prefetch theo key: Ready chỉ khi còn TTL và URL
/// không rỗng; Pending hết TTL coi như Missing (task nền đã chết từ
/// lâu, không chờ nữa).
fn scl_prefetch_peek(map: &HashMap<String, SclPrefetchEntry>, key: &str) -> SclPrefetchPeek {
    let Some(e) = map.get(key) else {
        return SclPrefetchPeek::Missing;
    };
    match &e.state {
        SclPrefetchState::Ready(url)
            if e.fetched_at.elapsed() < SCL_PREFETCH_TTL && !url.is_empty() =>
        {
            SclPrefetchPeek::Ready(url.clone())
        }
        SclPrefetchState::Pending if e.fetched_at.elapsed() < SCL_PREFETCH_TTL => {
            SclPrefetchPeek::Pending
        }
        SclPrefetchState::Failed => SclPrefetchPeek::Failed,
        _ => SclPrefetchPeek::Missing,
    }
}

/// Key prefetch theo nhóm + bài + chất lượng (pick khác quality thì
/// không trúng — pick chạy đường cũ như chưa prefetch).
fn scl_prefetch_key(thread_id: &str, track_id: &str, quality: Option<i64>) -> Option<String> {
    let id = track_id.trim();
    if thread_id.trim().is_empty() || id.is_empty() {
        return None;
    }
    Some(format!(
        "scl-prefetch:{}:{}:{}",
        thread_id,
        id,
        quality.unwrap_or(128)
    ))
}

/// Đuổi entry hết TTL, rồi đuổi entry cũ nhất khi vượt cap.
fn scl_prefetch_prune(map: &mut HashMap<String, SclPrefetchEntry>) {
    map.retain(|_, e| e.fetched_at.elapsed() < SCL_PREFETCH_TTL);
    if map.len() > SCL_PREFETCH_MAX_ENTRIES {
        let mut keys: Vec<(Instant, String)> = map
            .iter()
            .map(|(k, e)| (e.fetched_at, k.clone()))
            .collect();
        keys.sort();
        for (_, k) in keys.iter().take(map.len() - SCL_PREFETCH_MAX_ENTRIES) {
            map.remove(k);
        }
    }
}

/// Đánh dấu Pending cho top 3 trang 1 và trả danh sách (key, track) cần
/// spawn task — phần ĐỒNG BỘ của `spawn_scl_prefetch`, tách riêng để test
/// được mà không cần bot/mạng: gọi xong là slot đã Pending ngay (trước
/// khi render/upload card), task nền chỉ việc chạy tiếp. Dedup như cũ:
/// Pending/Ready còn hạn thì không đánh dấu lại (trả rỗng cho bài đó);
/// Failed hoặc hết hạn thì đánh dấu lại để thử lại. Chỉ top 3, key/TTL/
/// cap giữ nguyên (prune do caller chạy trước).
fn scl_prefetch_mark_pending(
    map: &mut HashMap<String, SclPrefetchEntry>,
    thread_id: &str,
    tracks: &[music::Track],
    quality: Option<i64>,
) -> Vec<(String, music::Track)> {
    let mut to_spawn = Vec::new();
    for track in tracks.iter().take(SCL_PREFETCH_TOP_N) {
        let Some(key) = scl_prefetch_key(thread_id, &track.id, quality) else {
            continue;
        };
        match map.get(&key) {
            // Pending/Ready còn hạn: khỏi spawn lại.
            Some(e)
                if !matches!(e.state, SclPrefetchState::Failed)
                    && e.fetched_at.elapsed() < SCL_PREFETCH_TTL =>
            {
                continue;
            }
            _ => {}
        }
        map.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Pending,
                fetched_at: Instant::now(),
            },
        );
        to_spawn.push((key, track.clone()));
    }
    to_spawn
}

impl Router {
    /// Prefetch voice top 3 trang 1 ngay khi search trả về (user
    /// 2026-12-05): gõ tên bài là voice chờ sẵn, gõ số là gửi
    /// ngay (<1s). Chạy NỀN song song với vẽ card + upload card, không
    /// chặn đường trả card; mỗi bài 1 task riêng (resolve → tải →
    /// convert → upload voice trước, lấy fileUrl rồi cache theo id).
    /// Chỉ top 3 để đỡ tốn băng thông/CPU. Entry Pending/Ready còn
    /// hạn thì không spawn lại; Failed thì lần search sau thử lại.
    /// Không có bot (chưa login) thì thôi.
    async fn spawn_scl_prefetch(
        &self,
        thread_id: &str,
        is_group: bool,
        tracks: &[music::Track],
        quality: Option<i64>,
    ) {
        let Some(bot) = self.bot.lock().await.clone() else {
            return;
        };
        let http = self.http.clone();
        let music_slot = Arc::clone(&self.music);
        let prefetch_slot = Arc::clone(&self.scl_prefetch);
        let mut map = prefetch_slot.lock().await;
        scl_prefetch_prune(&mut map);
        // Đánh dấu Pending ĐỒNG BỘ trước khi spawn task (xem
        // `scl_prefetch_mark_pending`): slot chuyển Pending ngay lúc
        // search trả về, không chờ task nền nào — card vẽ/upload sau
        // đó vẫn thấy prefetch đang chạy.
        let to_spawn = scl_prefetch_mark_pending(&mut map, thread_id, tracks, quality);
        drop(map);
        for (key, track_c) in to_spawn {
            let bot_c = Arc::clone(&bot);
            let http_c = http.clone();
            let music_c = Arc::clone(&music_slot);
            let slot_c = Arc::clone(&prefetch_slot);
            let thread_c = thread_id.to_string();
            tokio::spawn(async move {
                Self::run_scl_prefetch(
                    bot_c, http_c, music_c, slot_c, thread_c, is_group, track_c, quality,
                    key,
                )
                .await;
            });
        }
    }

    /// 1 task prefetch cho 1 bài: chuẩn bị voiceUrl rồi ghi vào slot
    /// (Ready để pick lấy ngay, Failed để pick chạy đường cũ).
    async fn run_scl_prefetch(
        bot: Arc<ZaloBot>,
        http: reqwest::Client,
        music_slot: Arc<Mutex<MusicEngine>>,
        prefetch_slot: SclPrefetchSlot,
        thread_id: String,
        is_group: bool,
        track: music::Track,
        quality: Option<i64>,
        key: String,
    ) {
        let started = Instant::now();
        let mut result = Self::scl_prefetch_upload_one(
            &bot,
            &http,
            &music_slot,
            &thread_id,
            is_group,
            &track,
            quality,
        )
        .await;
        // Upload thiếu fileUrl (server không phát `file_done` trong
        // 120s + chunk không có fileUrl) thì thử lại 1 lần sau 3s —
        // cùng luật retry với đường pick (`scl_upload_thieu_file_url`);
        // lần 2 trúng cache AAC nên chỉ tốn lại bước upload. Lỗi
        // khác (vd "Upload rejected by server") thì Failed ngay để
        // pick chạy đường cũ, không đốt thêm thời gian.
        if let Err(e) = &result {
            if Self::scl_upload_thieu_file_url(e) {
                println!(
                    "[scl-prefetch] upload thieu fileUrl id={} thu lai sau 3s",
                    track.id
                );
                tokio::time::sleep(Duration::from_secs(3)).await;
                result = Self::scl_prefetch_upload_one(
                    &bot, &http, &music_slot, &thread_id, is_group, &track, quality,
                )
                .await;
            }
        }
        let mut map = prefetch_slot.lock().await;
        match &result {
            Ok(url) => {
                println!(
                    "[scl-prefetch] xong id={} sau {}ms (url_rong={})",
                    track.id,
                    started.elapsed().as_millis(),
                    url.is_empty()
                );
                if !url.is_empty() {
                    scl_voiceurl_cache_store(
                        media::cache::default_cache(),
                        &track.id,
                        quality,
                        url,
                    );
                }
                map.insert(
                    key,
                    SclPrefetchEntry {
                        state: SclPrefetchState::Ready(url.clone()),
                        fetched_at: Instant::now(),
                    },
                );
            }
            Err(e) => {
                println!(
                    "[scl-prefetch] loi id={} sau {}ms: {e}",
                    track.id,
                    started.elapsed().as_millis()
                );
                map.insert(
                    key,
                    SclPrefetchEntry {
                        state: SclPrefetchState::Failed,
                        fetched_at: Instant::now(),
                    },
                );
            }
        }
        scl_prefetch_prune(&mut map);
    }

    /// Chuẩn bị voiceUrl cho 1 bài (dùng chung bước với pick, nhưng
    /// KHÔNG ack/progress/retry): resolve → mp3 cache/tải → convert AAC
    /// → upload voice lấy fileUrl. Trả đúng URL `upload_voice_url` trả
    /// (đã gắn `.aac`) để `send_voice` dùng được ngay — `send_voice`
    /// upstream chỉ nhúng `voiceUrl` vào tin nhắn, không upload lại,
    /// nên URL upload trước dùng được cho lần gửi sau (điểm quyết định
    /// prefetch). Lỗi ở bước nào thì trả câu lỗi đó, pick chạy đường cũ.
    async fn scl_prefetch_upload_one(
        bot: &Arc<ZaloBot>,
        http: &reqwest::Client,
        music_slot: &Arc<Mutex<MusicEngine>>,
        thread_id: &str,
        is_group: bool,
        track: &music::Track,
        quality: Option<i64>,
    ) -> Result<String, String> {
        let link = track.source_url.clone().unwrap_or_default();
        let cache = media::cache::default_cache();
        let aac_key = scl_audio_cache_key("aac", &track.id, quality);
        let mp3_key = scl_audio_cache_key("mp3", &track.id, quality);
        // Trúng cache AAC thì khỏi resolve/tải/convert, chỉ còn upload.
        if let Some(aac_path) = aac_key
            .as_ref()
            .and_then(|k| media_cache_copy_to_temp(cache, k, "aac"))
        {
            let r = bot
                .upload_voice_url(&aac_path.to_string_lossy(), thread_id, is_group)
                .await;
            schedule_cleanup(aac_path);
            return r;
        }
        // Resolve stream URL: checkout engine rồi checkin ngay (không giữ
        // lock trong lúc tải — như `run_scl_pick`).
        let mut engine = {
            let mut guard = music_slot.lock().await;
            std::mem::replace(&mut *guard, MusicEngine::new(vec![]))
        };
        let stream_url = engine.resolve("scl", track).await;
        *music_slot.lock().await = engine;
        let mut downloaded_fresh = false;
        let downloaded: Result<PathBuf, music::MusicError> = match mp3_key
            .as_ref()
            .and_then(|k| media_cache_copy_to_temp(cache, k, "mp3"))
        {
            Some(p) => Ok(p),
            None => match stream_url {
                Ok(url) => {
                    let r = music::soundcloud::download_to_file(
                        http, &url, "mp3", &link, quality,
                    )
                    .await
                    .map(PathBuf::from);
                    if r.is_ok() {
                        downloaded_fresh = true;
                        if let (Ok(p), Some(key)) = (&r, &mp3_key) {
                            if let Ok(bytes) = std::fs::read(p) {
                                cache.store(key, &bytes, "audio/mpeg");
                            }
                        }
                    }
                    r
                }
                Err(e) => Err(e),
            },
        };
        let mp3_path = match downloaded {
            Ok(p) => {
                if downloaded_fresh {
                    commands::metrics::shared_metrics().record_music_download();
                }
                p
            }
            Err(e) => return Err(format!("tải: {e}")),
        };
        let mp3_for_convert = mp3_path.clone();
        let converted = tokio::time::timeout(
            Duration::from_secs(180),
            tokio::task::spawn_blocking(move || {
                commands::media::mp3_to_aac(&mp3_for_convert)
            }),
        )
        .await;
        let aac_path = match converted {
            Ok(Ok(Ok(p))) => {
                if let (Some(key), Ok(bytes)) = (&aac_key, std::fs::read(&p)) {
                    cache.store(key, &bytes, "audio/aac");
                }
                p
            }
            Ok(Ok(Err(e))) => {
                schedule_cleanup(mp3_path);
                return Err(format!("convert AAC: {e}"));
            }
            Ok(Err(e)) => {
                schedule_cleanup(mp3_path);
                return Err(format!("convert AAC task: {e}"));
            }
            Err(_) => {
                schedule_cleanup(mp3_path);
                return Err("convert AAC quá thời gian".to_string());
            }
        };
        schedule_cleanup(mp3_path);
        let r = bot
            .upload_voice_url(&aac_path.to_string_lossy(), thread_id, is_group)
            .await;
        schedule_cleanup(aac_path);
        r
    }

    /// Lấy voiceUrl prefetch sẵn cho pick: chỉ entry Ready còn TTL mới
    /// dùng được; lấy là XÓA (dùng 1 lần — tránh URL cũ bị dùng lại vô
    /// hạn). Pending/Failed/hết hạn → None, pick chạy đường cũ.
    async fn scl_prefetch_take_ready(
        slot: &SclPrefetchSlot,
        thread_id: &str,
        track_id: &str,
        quality: Option<i64>,
    ) -> Option<String> {
        let key = scl_prefetch_key(thread_id, track_id, quality)?;
        let mut map = slot.lock().await;
        match scl_prefetch_peek(&map, &key) {
            SclPrefetchPeek::Ready(url) => {
                map.remove(&key);
                Some(url)
            }
            _ => None,
        }
    }

    /// Chờ prefetch Pending xong (tối đa `timeout`): pick gõ số ngay
    /// sau khi card tới thì prefetch thường vẫn đang chạy — chờ nó
    /// thay vì tải/convert/upload trùng (log live 2026-12-05 23:52:
    /// pick làm trùng, 4 ffmpeg song song, pick 26.9s trong khi
    /// prefetch xong 19.5s). Ready → lấy (xóa) rồi trả URL; Failed /
    /// không có entry / hết chờ → None để caller chạy đường cũ.
    /// Không giữ lock khi ngủ (thăm slot mỗi `SCL_PREFETCH_WAIT_POLL`).
    async fn scl_prefetch_wait_ready(
        slot: &SclPrefetchSlot,
        thread_id: &str,
        track_id: &str,
        quality: Option<i64>,
        timeout: Duration,
    ) -> Option<String> {
        let key = scl_prefetch_key(thread_id, track_id, quality)?;
        // Nhìn lần đầu: Ready (prefetch vừa xong giữa `take_ready`
        // và đây) thì lấy ngay; không Pending thì khỏi chờ.
        {
            let mut map = slot.lock().await;
            match scl_prefetch_peek(&map, &key) {
                SclPrefetchPeek::Ready(url) => {
                    map.remove(&key);
                    println!("[scl-pick] prefetch wait hit id={track_id} sau 0ms");
                    return Some(url);
                }
                SclPrefetchPeek::Pending => {}
                _ => return None,
            }
        }
        let started = Instant::now();
        println!("[scl-pick] prefetch wait id={track_id}");
        loop {
            tokio::time::sleep(SCL_PREFETCH_WAIT_POLL).await;
            let mut map = slot.lock().await;
            match scl_prefetch_peek(&map, &key) {
                SclPrefetchPeek::Ready(url) => {
                    map.remove(&key);
                    println!(
                        "[scl-pick] prefetch wait hit id={track_id} sau {}ms",
                        started.elapsed().as_millis()
                    );
                    return Some(url);
                }
                SclPrefetchPeek::Failed => {
                    println!("[scl-pick] prefetch wait loi id={track_id}");
                    return None;
                }
                SclPrefetchPeek::Missing => {
                    println!("[scl-pick] prefetch wait het han id={track_id}");
                    return None;
                }
                SclPrefetchPeek::Pending => {}
            }
            drop(map);
            if started.elapsed() >= timeout {
                println!(
                    "[scl-pick] prefetch wait timeout id={track_id} sau {}ms",
                    started.elapsed().as_millis()
                );
                return None;
            }
        }
    }
}

fn scl_audio_cache_key(kind: &str, track_id: &str, quality: Option<i64>) -> Option<String> {
    let id = track_id.trim();
    if id.is_empty() {
        return None;
    }
    Some(format!("scl-{kind}:{id}:{}", quality.unwrap_or(128)))
}

/// Key cache đĩa cho voiceUrl đã upload: theo BÀI + chất lượng —
/// KHÔNG theo nhóm (URL CDN Zalo dùng được ở mọi nhóm, khác key
/// slot RAM `scl_prefetch_key` vốn theo nhóm + bài + chất lượng).
fn scl_voiceurl_cache_key(
    track_id: &str,
    quality: Option<i64>,
) -> Option<String> {
    let id = track_id.trim();
    if id.is_empty() {
        return None;
    }
    Some(format!(
        "scl-voiceurl:{}:{}",
        id,
        quality.unwrap_or(128)
    ))
}

/// Hạn cache đĩa của voiceUrl: 24h — khớp cache mp3/aac (và TTL
/// mặc định 24h của `MediaCache`); URL CDN Zalo bền nhưng không
/// tin vô hạn. Quá hạn thì lookup trượt, pick chạy đường thường
/// và upload lại.
const SCL_VOICEURL_TTL: Duration = Duration::from_secs(24 * 3600);

/// Ghi voiceUrl vừa upload vào cache đĩa (`MediaCache` mặc định,
/// sống qua restart bot — khác slot RAM chỉ sống trong tiến
/// trình): giá trị là `"<expiry_unix_ms>\n<url>"`, hết hạn sau
/// `SCL_VOICEURL_TTL` (24h — URL CDN Zalo bền nhưng không tin vô
/// hạn). Lỗi ghi cache không chặn đường phát.
fn scl_voiceurl_cache_store(
    cache: &media::cache::MediaCache,
    track_id: &str,
    quality: Option<i64>,
    url: &str,
) {
    let Some(key) = scl_voiceurl_cache_key(track_id, quality) else {
        return;
    };
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    let expiry_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
        .saturating_add(SCL_VOICEURL_TTL.as_millis() as u64);
    cache.store(&key, format!("{expiry_ms}\n{url}").as_bytes(), "text/plain");
}

/// Đọc voiceUrl từ cache đĩa: trúng và còn hạn 24h thì trả URL
/// (pick gửi ngay, khỏi upload lại); trượt/hết hạn/sai định dạng
/// thì None.
fn scl_voiceurl_cache_lookup(
    cache: &media::cache::MediaCache,
    track_id: &str,
    quality: Option<i64>,
) -> Option<String> {
    let key = scl_voiceurl_cache_key(track_id, quality)?;
    let path = cache.lookup(&key)?;
    let raw = std::fs::read_to_string(path).ok()?;
    let (expiry, url) = raw.split_once('\n')?;
    let expiry_ms: u64 = expiry.trim().parse().ok()?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if expiry_ms <= now_ms {
        return None;
    }
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    Some(url.to_string())
}

fn media_cache_copy_to_temp(
    cache: &media::cache::MediaCache,
    key: &str,
    ext: &str,
) -> Option<PathBuf> {
    let cached = cache.lookup(key)?;
    let bytes = std::fs::read(&cached).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let sequence = SCL_CACHE_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "scl-cache-{}-{sequence}.{ext}",
        std::process::id()
    ));
    std::fs::write(&path, &bytes).ok()?;
    Some(path)
}

async fn download_thumbnail(http: &reqwest::Client, url: &str) -> Option<PathBuf> {
    if url.trim().is_empty() {
        return None;
    }
    let ext = {
        let lower = url.trim().to_lowercase();
        let path_part = lower.split(['?', '#']).next().unwrap_or("");
        if path_part.ends_with(".png") {
            "png"
        } else if path_part.ends_with(".webp") {
            "webp"
        } else {
            "jpg"
        }
    };
    // Cache ảnh bìa (mục 10b): cùng 1 ảnh bìa cho nhiều lần phát lại
    // thì khỏi tải lại — file trả về vẫn là bản copy tạm (caller
    // `schedule_cleanup` sau render nên không được trả thẳng file cache).
    let cache = media::cache::default_cache();
    if let Some(p) = media_cache_copy_to_temp(cache, url.trim(), &ext) {
        println!("[scl] thumb cache hit {url}");
        return Some(p);
    }
    println!("[scl] thumb cache miss {url}");
    for _ in 0..2 {
        let resp = http
            .get(url)
            .timeout(Duration::from_secs(10))
            .send()
            .await;
        match resp {
            Ok(r) if r.status().is_success() => match r.bytes().await {
                Ok(bytes) if !bytes.is_empty() => {
                    cache.store(url.trim(), &bytes, &format!("image/{ext}"));
                    let path = std::env::temp_dir().join(format!(
                        "scl-thumb-{}-{}.{}",
                        std::process::id(),
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis())
                            .unwrap_or(0),
                        ext
                    ));
                    if std::fs::write(&path, &bytes).is_ok() {
                        return Some(path);
                    }
                    return None;
                }
                _ => return None,
            },
            _ => continue,
        }
    }
    None
}

/// Thư mục repo tuyệt đối — cùng quy tắc supervisor dùng
/// (REPO_DIR, rồi thư mục làm việc hiện tại; tương đối thì tính từ
/// cwd). Dùng cho mọi đường dẫn file mà tiến trình khác phải đọc
/// (update-request/result) để bot chạy từ thư mục khác repo vẫn thấy
/// nhau. main.rs cũng dùng hàm này khi đọc báo cáo cập nhật.
pub fn repo_dir() -> PathBuf {
    let from_env = std::env::var("REPO_DIR").or_else(|_| std::env::var("JT_REPO_DIR"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match from_env {
        Some(p) if p.is_absolute() => p,
        Some(p) => cwd.join(p),
        None => cwd,
    }
}

/// Ghi data/update-request.json cho giám sát đọc (port từ
/// core/runtime/updateReport.js writeUpdateRequest): ghi qua file tạm
/// rồi rename (atomic). id dạng <millis>-<pid>.
fn write_update_request(bot_name: &str, thread_id: &str, is_group: bool) -> Result<(), String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let req = serde_json::json!({
        "id": format!("{millis}-{}", std::process::id()),
        "botName": bot_name,
        "threadId": thread_id,
        "threadType": if is_group { 1 } else { 0 },
        "createdAt": millis,
    });
    // Đường dẫn tuyệt đối theo repo_dir() — ghi tương đối "data/..."
    // thì chạy bot từ thư mục khác repo supervisor sẽ không thấy file.
    let dir = repo_dir().join("data");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".update-request.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&req).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, format!("{text}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("update-request.json")).map_err(|e| e.to_string())?;
    Ok(())
}

/// Trích mã lỗi Zalo từ chuỗi lỗi upstream — Display của ZaloApiError
/// là "{message} (code {code})", vd "… (code 216)".
fn zalo_error_code(msg: &str) -> Option<i64> {
    let marker = "(code ";
    let start = msg.find(marker)? + marker.len();
    let rest = &msg[start..];
    let end = rest.find(')')?;
    rest[..end].trim().parse().ok()
}

/// Đọc gridInfoMap[gid] từ kết quả get_group_info của zalo.
fn group_info_of(value: &serde_json::Value, gid: &str) -> Option<serde_json::Value> {
    value.get("gridInfoMap")?.get(gid).cloned()
}

/// Trạng thái QTV box của một uid — port từ core/runtime/groupAdmin.js
/// getGroupAdminState (đường fallback): creator hoặc trong adminIds/admins →
/// true; cả hai đều có mà không khớp → false (thành viên thường);
/// thiếu dữ liệu → None (không xác minh được; JS coi như không phải admin).
/// So sánh id dùng `anti::json_id_matches` (chuỗi + số) để khớp với
/// `anti::bot_role_of` — hai đường không được lệch nhau.
fn group_admin_state(info: Option<&serde_json::Value>, uid: &str) -> Option<bool> {
    let info = info?;
    let creator = info.get("creatorId");
    let admins = info.get("adminIds").and_then(|v| v.as_array());
    let admins_obj = info.get("admins").and_then(|v| v.as_array());
    if let Some(c) = creator {
        if anti::json_id_nonempty(Some(c)) && anti::json_id_matches(c, uid) {
            return Some(true);
        }
    }
    if let Some(list) = admins {
        if list.iter().any(|x| anti::json_id_matches(x, uid)) {
            return Some(true);
        }
    }
    if let Some(list) = admins_obj {
        if list.iter().any(|x| {
            anti::json_id_matches(x, uid)
                || x.get("id").is_some_and(|id| anti::json_id_matches(id, uid))
                || x.get("uid").is_some_and(|id| anti::json_id_matches(id, uid))
        }) {
            return Some(true);
        }
    }
    if anti::json_id_nonempty(creator) && (admins.is_some() || admins_obj.is_some()) {
        return Some(false);
    }
    None
}

/// Đọc cờ anti trong ThreadData theo key (21 key trong anti::ALL_KEYS).
fn anti_flag(data: &ThreadData, key: &str) -> bool {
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
        _ => false,
    }
}

/// Ghi cờ anti vào ThreadData theo key.
fn set_anti_flag(data: &mut ThreadData, key: &str, enabled: bool) {
    let slot = match key {
        "anti_card" => &mut data.anti_card,
        "anti_doodle" => &mut data.anti_doodle,
        "anti_file" => &mut data.anti_file,
        "anti_gif" => &mut data.anti_gif,
        "anti_danger_link" => &mut data.anti_danger_link,
        "anti_join" => &mut data.anti_join,
        "anti_link" => &mut data.anti_link,
        "anti_location" => &mut data.anti_location,
        "anti_nude" => &mut data.anti_nude,
        "anti_other" => &mut data.anti_other,
        "anti_photo" => &mut data.anti_photo,
        "anti_qr" => &mut data.anti_qr,
        "anti_reaction" => &mut data.anti_reaction,
        "anti_spam" => &mut data.anti_spam,
        "anti_undo" => &mut data.anti_undo,
        "anti_sticker" => &mut data.anti_sticker,
        "anti_sticker_spam" => &mut data.anti_sticker_spam,
        "anti_taghide" => &mut data.anti_taghide,
        "anti_video" => &mut data.anti_video,
        "anti_voice" => &mut data.anti_voice,
        "anti_word" => &mut data.anti_word,
        _ => return,
    };
    *slot = Some(enabled);
}

#[allow(dead_code)]
fn _now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_timer_nguong_tach_text_card() {
        // Ngưỡng chậm tách theo loại trả lời (user 07:46): text 1s,
        // card 2s. Timer mặc định là text; mark_card() chuyển sang card.
        assert_eq!(SLOW_TEXT_MS, 1000);
        assert_eq!(SLOW_CARD_MS, 2000);
        let mut t = DispatchTimer::new("menu", "g1", "u1".into(), "g1".into(), String::new());
        assert!(!t.card, "mặc định là ngưỡng text");
        t.mark_card();
        assert!(t.card, "mark_card() chuyển sang ngưỡng card");
    }

    #[test]
    fn event_flag_va_thread_bool_ghi_dung_field() {
        let mut d = ThreadData::default();
        set_event_flag(&mut d, commands::admin::EventField::Welcome, true);
        assert_eq!(d.event_welcome, Some(true));
        assert_eq!(d.event_guard, None);
        set_event_flag(&mut d, commands::admin::EventField::Guard, true);
        assert_eq!(d.event_guard, Some(true));
        set_thread_bool(&mut d, "admin_only", true);
        assert_eq!(d.admin_only, Some(true));
        set_thread_bool(&mut d, "box_only", false);
        assert_eq!(d.box_only, Some(false));
        set_thread_bool(&mut d, "key_la", true);
        assert_eq!(d.admin_only, Some(true));
    }

    #[test]
    fn welcome_test_gui_the_goodbye_dung_dieu_kien() {
        // Thẻ welcome đầu dạng nào cũng gửi thẻ goodbye sau đó: thẻ
        // thường, thẻ kèm tag người gọi, hoặc caption fallback khi vẽ
        // lỗi. Text lỗi khác và lệnh không phải test thì không gửi.
        let args = |a: &str| vec![a.to_string()];
        let att = Reply::Attachment {
            text: String::new(),
            file: PathBuf::from("x.png"),
        };
        let attm = Reply::AttachmentWithMentions {
            text: String::new(),
            file: PathBuf::from("x.png"),
            mentions: vec![],
        };
        assert!(welcome_test_needs_goodbye(&args("test"), &att));
        assert!(welcome_test_needs_goodbye(&args("test"), &attm));
        assert!(welcome_test_needs_goodbye(
            &args("test"),
            &Reply::Text("👋 Chào mừng @. đến với nhóm!".to_string()),
        ));
        assert!(!welcome_test_needs_goodbye(
            &args("test"),
            &Reply::Text("Không truy cập được cấu hình nhóm.".to_string()),
        ));
        assert!(!welcome_test_needs_goodbye(&args("status"), &att));
        assert!(!welcome_test_needs_goodbye(&args("test"), &Reply::None));
    }

    #[test]
    fn usable_display_name_loai_ten_rong_va_placeholder() {
        assert!(Router::usable_display_name("An Nguyễn"));
        assert!(!Router::usable_display_name(""));
        assert!(!Router::usable_display_name("   "));
        // Placeholder "—" của parse_card_user không phải tên thật.
        assert!(!Router::usable_display_name("—"));
        assert!(!Router::usable_display_name(" — "));
    }

    #[test]
    fn direct_tag_header_dung_format_va_do_dai_utf16() {
        let (header, m) = Router::direct_tag_header("An Nguyễn", "123");
        assert_eq!(header, "@An Nguyễn\nJOHNTRAN\n");
        assert_eq!(m.uid, "123");
        assert_eq!(m.pos, 0);
        // "@An Nguyễn" = 10 đơn vị UTF-16 (không có ký tự ngoài BMP).
        assert_eq!(m.len, 10);
        // Tên có ký tự ngoài BMP (emoji) thì len tính theo UTF-16,
        // không phải số char: "@A😀" = 1 + 1 + 2 = 4.
        let (_, m2) = Router::direct_tag_header("A😀", "9");
        assert_eq!(m2.len, 4);
    }

    #[test]
    fn welcome_goodbye_tag_doi_vi_tri_mention() {
        // Caption gốc "👋 Tạm biệt @. ..." có mention tại vị trí
        // utf16_len("👋 Tạm biệt "); chèn header tag vào đầu thì vị trí
        // mention dời đúng bằng độ dài UTF-16 của header, vẫn trỏ
        // đúng vào "@." trong caption đã gắn tag.
        let (header, _) = Router::direct_tag_header("An Nguyễn", "123");
        let header_len = header.encode_utf16().count();
        let (caption, mention) =
            commands::syscmds::make_personal_message("123", "An Nguyễn", true);
        let (pos, _) = mention.expect("goodbye phải có mention");
        let tagged = format!("{header}{caption}");
        let units: Vec<u16> = tagged.encode_utf16().collect();
        let shifted = pos + header_len;
        assert_eq!(units[shifted], '@' as u16);
        assert_eq!(units[shifted + 1], '.' as u16);
    }

    #[test]
    fn user_display_name_tim_dung_bucket() {
        let v = serde_json::json!({
            "changed_profiles": {
                "111_0": {"displayName": "An Nguyễn"},
                "222_0": {"displayName": ""}
            },
            "unchanged_profiles": {
                "333_0": {"displayName": "Bình Trần"}
            }
        });
        assert_eq!(user_display_name(&v, "111"), Some("An Nguyễn".to_string()));
        assert_eq!(user_display_name(&v, "222"), None);
        assert_eq!(user_display_name(&v, "333"), Some("Bình Trần".to_string()));
        assert_eq!(user_display_name(&v, "999"), None);
    }

    #[test]
    fn group_admin_state_giong_js() {
        let info = serde_json::json!({"creatorId": "111", "adminIds": ["222", "333"]});
        assert_eq!(group_admin_state(Some(&info), "111"), Some(true));
        assert_eq!(group_admin_state(Some(&info), "222"), Some(true));
        assert_eq!(group_admin_state(Some(&info), "999"), Some(false));
        assert_eq!(group_admin_state(None, "111"), None);
        let no_admins = serde_json::json!({"creatorId": "111"});
        assert_eq!(group_admin_state(Some(&no_admins), "111"), Some(true));
        assert_eq!(group_admin_state(Some(&no_admins), "999"), None);
    }

    #[test]
    fn bot_role_giong_js() {
        let info = serde_json::json!({"creatorId": "111", "adminIds": ["222"]});
        assert_eq!(anti::bot_role_of(Some(&info), "111"), anti::BotRole::Owner);
        assert_eq!(anti::bot_role_of(Some(&info), "222"), anti::BotRole::Deputy);
        assert_eq!(anti::bot_role_of(Some(&info), "999"), anti::BotRole::Member);
        assert_eq!(anti::bot_role_of(None, "111"), anti::BotRole::Unknown);
        // getmg-v2 trả id dạng số: phải nhận như JS (String(...)).
        // Đường listen cũ chỉ so .as_str() nên id số luôn ra Unknown.
        let info_num = serde_json::json!({"creatorId": 111, "adminIds": [222]});
        assert_eq!(anti::bot_role_of(Some(&info_num), "111"), anti::BotRole::Owner);
        assert_eq!(anti::bot_role_of(Some(&info_num), "222"), anti::BotRole::Deputy);
        assert_eq!(anti::bot_role_of(Some(&info_num), "999"), anti::BotRole::Member);
        let info_obj =
            serde_json::json!({"creatorId": "111", "admins": [{"id": 222}, {"uid": "333"}]});
        assert_eq!(anti::bot_role_of(Some(&info_obj), "222"), anti::BotRole::Deputy);
        assert_eq!(anti::bot_role_of(Some(&info_obj), "333"), anti::BotRole::Deputy);
    }

    #[test]
    fn anti_flag_doc_ghi_dung_key() {
        let mut d = ThreadData::default();
        assert!(!anti_flag(&d, "anti_link"));
        set_anti_flag(&mut d, "anti_link", true);
        assert!(anti_flag(&d, "anti_link"));
        assert!(!anti_flag(&d, "anti_spam"));
        set_anti_flag(&mut d, "anti_nude", true);
        assert!(anti_flag(&d, "anti_nude"));
        assert!(!anti_flag(&d, "khong_co_key"));
    }

    #[test]
    fn zalo_error_code_trich_dung() {
        assert_eq!(
            zalo_error_code("Số điện thoại không hợp lệ (code 216)"),
            Some(216)
        );
        assert_eq!(
            zalo_error_code("Bot không có quyền (code 104)"),
            Some(104)
        );
        assert_eq!(zalo_error_code("lỗi mạng"), None);
    }

    #[test]
    fn menu_groups_du_77_lenh_dung_thu_tu() {
        let groups = menu_groups();
        assert_eq!(groups.len(), 10);
        let total: u32 = groups
            .iter()
            .map(|g| {
                g.usage
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .unwrap_or(0)
            })
            .sum();
        assert_eq!(total, 77);
        let by_slug = |slug: &str| {
            groups
                .iter()
                .find(|g| g.slug == slug)
                .map(|g| {
                    g.usage
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<u32>().ok())
                        .unwrap_or(0)
                })
                .unwrap_or(0)
        };
        // ADMIN 8 (số 9 cũ là số ảo), BOT 10 (có /style + /add + /prefix + /setprefix), SPECIAL 8,
        // UTILITY 8 (có /mybank), TOOLS 6 (có /checkapi), GAME 6 (có /tt + /ghepchu).
        assert_eq!(by_slug("game"), 6);
        assert_eq!(by_slug("tools"), 6);
        assert_eq!(by_slug("admin"), 8);
        assert_eq!(by_slug("bot"), 10);
        assert_eq!(by_slug("hidden"), 8);
        assert_eq!(by_slug("public"), 8);
        let slugs: Vec<&str> = groups.iter().map(|g| g.slug.as_str()).collect();
        assert_eq!(
            slugs,
            vec![
                "info", "public", "music", "game", "tools", "anti", "manager", "admin",
                "bot", "hidden"
            ]
        );
    }

    #[test]
    fn checkapi_cooldown_5s_va_role_0() {
        // /checkapi gọi API ngoài: cooldown 5s như /ask, role 0
        // (mọi người trong nhóm đã bật bot đều dùng được).
        assert_eq!(command_cooldown_secs("checkapi"), 5);
        assert_eq!(command_role("checkapi"), 0);
    }

    #[test]
    fn cmd_reply_attachment_recall_map_sang_reply_recall() {
        // tb 1 của /style: thẻ RTF tự hủy 8s — CmdReply mang số giây,
        // router chuyển nguyên sang Reply để listen.rs hẹn thu hồi.
        let r = cmd_reply_to_reply(commands::CmdReply::AttachmentRecall {
            text: "x".to_string(),
            file: std::path::PathBuf::from("/tmp/tb1.png"),
            recall_secs: 8,
        });
        match r {
            Reply::AttachmentRecall {
                text,
                file,
                recall_secs,
            } => {
                assert_eq!(text, "x");
                assert_eq!(file, std::path::PathBuf::from("/tmp/tb1.png"));
                assert_eq!(recall_secs, 8);
            }
            _ => panic!("AttachmentRecall phải map sang Reply::AttachmentRecall"),
        }
    }

    #[test]
    fn tag_reply_with_sender_gan_mention_that_nguoi_goi() {
        // Thẻ caption rỗng (thẻ AFK) → caption "@tên" + mention thật.
        let file = PathBuf::from("/tmp/jt-card-test.png");
        match tag_reply_with_sender(
            Reply::Attachment {
                text: String::new(),
                file: file.clone(),
            },
            "123",
            "An",
        ) {
            Reply::AttachmentWithMentions {
                text,
                file: f,
                mentions,
            } => {
                assert_eq!(text, "@An");
                assert_eq!(f, file);
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "123");
                assert_eq!(mentions[0].pos, 0);
                assert_eq!(mentions[0].len, 3); // "@An" = 3 đơn vị UTF-16
            }
            _ => panic!("sai reply: doi AttachmentWithMentions"),
        }
        // Text lỗi/hướng dẫn → "@tên\n<text>" + mention thật.
        match tag_reply_with_sender(Reply::Text("❌ Không tìm thấy.".to_string()), "9", "Bình") {
            Reply::TextWithMentions { text, mentions } => {
                assert_eq!(text, "@Bình\n❌ Không tìm thấy.");
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "9");
                assert_eq!(mentions[0].len, 5); // "@Bình" = 5 đơn vị UTF-16
            }
            _ => panic!("sai reply: doi TextWithMentions"),
        }
        // Tên rỗng → giữ nguyên reply (không tag được).
        match tag_reply_with_sender(Reply::Text("x".to_string()), "9", "  ") {
            Reply::Text(t) => assert_eq!(t, "x"),
            _ => panic!("sai reply: doi Text"),
        }
    }

    /// Đối chiếu số lượng anti — hồi quy cho "menu 24 vs registry 23
    /// vs ALL_KEYS 21": ba con số đo ba thứ khác nhau và phải khớp
    /// theo công thức này, không được tự đổi một chỗ:
    /// - Menu Anti 24 = 22 lệnh toggle (`FEATURES`) + hub `anti` (1)
    ///   + `autokick` (1; lệnh auto-kick thuộc nhóm Anti theo
    ///   `menu_group_by_name` trong folderMenu, đã assert
    ///   `count("anti") == 24` trong `collect_menu_groups`).
    /// - Registry anti = 23 entry (hub + 22 toggle).
    /// - Cờ phân biệt = 21 key (`ALL_KEYS`): `antisex`/`antinude`
    ///   chung key `anti_nude`; hub menu cũng 21 mục (`MENU_ITEMS`).
    #[test]
    fn so_luong_anti_khop_nhau_menu_24_registry_23_key_21() {
        let groups = menu_groups();
        let anti_count = groups
            .iter()
            .find(|g| g.slug == "anti")
            .and_then(|g| {
                g.usage
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
            })
            .expect("menu phai co nhom anti");
        assert_eq!(anti::FEATURES.len(), 22, "22 lenh toggle anti");
        assert_eq!(anti::ALL_KEYS.len(), 21, "21 key co phan biet");
        assert_eq!(anti::MENU_ITEMS.len(), 21, "hub menu 21 muc");
        assert!(anti::feature("anti").is_none(), "hub khong nam trong FEATURES");
        // Registry: hub + 22 toggle = 23; menu them autokick = 24.
        assert_eq!(anti_count, (anti::FEATURES.len() + 2) as u32);
        let registry_anti = commands::admin::COMMAND_REGISTRY
            .iter()
            .filter(|c| {
                c.name == "anti"
                    || anti::feature(c.name).is_some()
                    || c.name == "autokick"
            })
            .count();
        assert_eq!(registry_anti, 24, "registry nhom anti: 23 lenh anti + autokick");
    }

    #[tokio::test]
    async fn raw_thread_key_merge_giu_nguyen_field_cu() {
        // Ghi cờ ThreadData trước, rồi ghi key thô (auto_kick) — cả hai
        // phải còn trong record JSON (mẫu merge của SetThreadFlag).
        let dir = std::env::temp_dir().join(format!(
            "router-raw-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("t1", &data)
            .await
            .expect("ghi ThreadData");
        router
            .set_raw_thread_key("t1", "auto_kick", serde_json::json!({"enabled": true, "words": ["x"], "violations": {}}))
            .await
            .expect("ghi key thô");
        let raw = router.raw_thread_json("t1").await;
        assert_eq!(raw.get("bot_enabled").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            raw.get("auto_kick")
                .and_then(|v| v.get("enabled"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        // ThreadData đọc lại vẫn thấy bot_enabled.
        let back = router
            .thread_store
            .get_data("t1")
            .await
            .expect("đọc ThreadData");
        assert_eq!(back.bot_enabled, Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn avatar_bytes_cache_hit_ghi_de_va_gioi_han_entry() {
        // slow3: cache bytes avatar theo uid — hit không chạm mạng, ghi đè
        // được, đầy 200 entry thì dọn hết rồi ghi entry mới.
        let dir = std::env::temp_dir().join(format!(
            "router-avatar-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        assert_eq!(router.avatar_cache_get("u1", false).await, None);
        router.avatar_cache_put("u1", vec![1, 2, 3]).await;
        assert_eq!(
            router.avatar_cache_get("u1", false).await,
            Some(vec![1, 2, 3])
        );
        router.avatar_cache_put("u1", vec![9]).await;
        assert_eq!(router.avatar_cache_get("u1", false).await, Some(vec![9]));
        for i in 0..201 {
            router.avatar_cache_put(&format!("u{i}"), vec![0]).await;
        }
        // Đã đầy 200 entry mới → put thứ 201 dọn hết rồi ghi entry mới
        // (len về 1): u1 bị xóa khi dọn, chỉ còn entry mới nhất.
        assert_eq!(router.avatar_cache_get("u1", true).await, None);
        assert_eq!(
            router.avatar_cache_get("u200", false).await,
            Some(vec![0])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rank_exp_for_level_giong_js() {
        // rank.js: expForLevel = round(100 * level^1.4).
        assert_eq!(Router::exp_for_level(1), 100);
        assert_eq!(Router::exp_for_level(2), 264);
        assert_eq!(Router::exp_for_level(3), 466);
        assert_eq!(Router::exp_for_level(5), 952);
        assert_eq!(Router::exp_for_level(10), 2512);
    }

    #[test]
    fn rank_gain_giong_js() {
        // rank.js: gain = min(round(5 + len*0.5), 30) — len tính theo
        // UTF-16 như String.length; Math.round(6.5) = 7 (làm tròn lên).
        assert_eq!(Router::rank_gain(3), 7);
        assert_eq!(Router::rank_gain(10), 10);
        assert_eq!(Router::rank_gain(50), 30);
        assert_eq!(Router::rank_gain(100), 30);
    }

    #[test]
    fn rank_next_state_chi_len_1_level_moi_tin() {
        // rank.js chỉ lên 1 level mỗi tin (khối if, không vòng lặp);
        // EXP dư giữ lại sang level sau.
        assert_eq!(Router::rank_next_state(1, 95, 6), (2, 1, true));
        assert_eq!(Router::rank_next_state(1, 50, 6), (1, 56, false));
        assert_eq!(Router::rank_next_state(2, 260, 6), (3, 2, true));
        assert_eq!(Router::rank_next_state(1, 0, 30), (1, 30, false));
    }

    #[test]
    fn rank_levelup_spec_dung_noi_dung_js() {
        // rank.js: lên level 2 với 5 EXP dư (ngưỡng level 2 = 264) —
        // nay spec thẻ rank-card mang đúng dữ liệu đó + tên/hạng/avatar.
        let spec = Router::rank_levelup_spec("Quang", 2, 5, 3, "/tmp/av.jpg");
        assert_eq!(
            spec.get("type").and_then(|v| v.as_str()),
            Some("rank-card")
        );
        assert_eq!(spec.get("name").and_then(|v| v.as_str()), Some("Quang"));
        assert_eq!(spec.get("level").and_then(|v| v.as_i64()), Some(2));
        assert_eq!(spec.get("xp").and_then(|v| v.as_i64()), Some(5));
        assert_eq!(spec.get("xpNeeded").and_then(|v| v.as_i64()), Some(264));
        assert_eq!(spec.get("rank").and_then(|v| v.as_i64()), Some(3));
        assert_eq!(
            spec.get("avatarPath").and_then(|v| v.as_str()),
            Some("/tmp/av.jpg")
        );
        assert_eq!(
            spec.get("levelUp").and_then(|v| v.as_bool()),
            Some(true)
        );
        // Palette mặc định live là Cyan.
        assert_eq!(
            spec.get("palette").and_then(|v| v.as_str()),
            Some("cyan")
        );
    }

    #[test]
    fn rank_position_xep_theo_level_roi_xp() {
        let raw = serde_json::json!({
            "rankLv_u1": 5, "rankXp_u1": 10,
            "rankLv_u2": 3, "rankXp_u2": 999,
            "rankLv_u3": 3, "rankXp_u3": 50,
            "rankLv_me": 3, "rankXp_me": 40
        });
        // Mình level 3 / xp 40: trên mình có u1 (lv 5), u2 (lv 3, xp
        // 999) và u3 (lv 3, xp 50) → hạng 4.
        assert_eq!(Router::rank_position(&raw, "me", 3, 40), 4);
        // Lên lv 5 / xp 11: thắng u1 (lv 5, xp 10) → hạng 1; còn xp 9
        // thì thua u1 → hạng 2.
        assert_eq!(Router::rank_position(&raw, "me", 5, 11), 1);
        assert_eq!(Router::rank_position(&raw, "me", 5, 9), 2);
        assert_eq!(Router::rank_position(&raw, "me", 9, 0), 1);
        assert_eq!(
            Router::rank_position(&serde_json::json!({}), "me", 1, 0),
            1
        );
    }

    #[tokio::test]
    async fn rank_set_raw_thread_keys_ghi_nhieu_key_1_lan() {
        // Rank ghi rankExp/rankXp (+rankLv khi lên level) trong 1 lần
        // đọc+ghi; các field ThreadData cũ vẫn còn nguyên.
        let dir = std::env::temp_dir().join(format!(
            "router-rank-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        data.event_rank = Some(true);
        router
            .thread_store
            .set_data("t1", &data)
            .await
            .expect("ghi ThreadData");
        router
            .set_raw_thread_keys(
                "t1",
                &[
                    ("rankExp_123", serde_json::json!(1700000000000i64)),
                    ("rankLv_123", serde_json::json!(2)),
                    ("rankXp_123", serde_json::json!(5)),
                ],
            )
            .await
            .expect("ghi key rank");
        let raw = router.raw_thread_json("t1").await;
        assert_eq!(
            Router::raw_i64(raw.get("rankExp_123")),
            1700000000000
        );
        assert_eq!(Router::raw_i64(raw.get("rankLv_123")), 2);
        assert_eq!(Router::raw_i64(raw.get("rankXp_123")), 5);
        assert_eq!(
            raw.get("event_rank").and_then(|v| v.as_bool()),
            Some(true)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alias_giong_js() {
        // Mỗi alias lấy trực tiếp từ plugins/commands/*/config.aliases.
        assert_eq!(resolve_alias("tt"), "tt"); // "tt" là game Tu Tiên, không còn là alias tiktok
        assert_eq!(resolve_alias("tik"), "tiktok");
        assert_eq!(resolve_alias("uid"), "id");
        assert_eq!(resolve_alias("lrc"), "lyric");
        assert_eq!(resolve_alias("loibaihat"), "lyric");
        assert_eq!(resolve_alias("tts"), "noi");
        assert_eq!(resolve_alias("doc"), "noi");
        assert_eq!(resolve_alias("gai"), "girl");
        assert_eq!(resolve_alias("kiss"), "hon");
        assert_eq!(resolve_alias("hôn"), "hon");
        assert_eq!(resolve_alias("nt"), "noitu");
        assert_eq!(resolve_alias("rs"), "restart");
        assert_eq!(resolve_alias("up"), "update");
        assert_eq!(resolve_alias("capnhat"), "update");
        assert_eq!(resolve_alias("gl"), "getlink");
        assert_eq!(resolve_alias("link"), "getlink");
        assert_eq!(resolve_alias("avt"), "getavt");
        assert_eq!(resolve_alias("avatar"), "getavt");
        assert_eq!(resolve_alias("vd"), "getvd");
        assert_eq!(resolve_alias("getvideo"), "getvd");
        assert_eq!(resolve_alias("gvo"), "getvoice");
        assert_eq!(resolve_alias("voice"), "getvoice");
        assert_eq!(resolve_alias("fb"), "infofb");
        assert_eq!(resolve_alias("fbinfo"), "infofb");
        assert_eq!(resolve_alias("sp"), "spam");
        assert_eq!(resolve_alias("chui"), "spam");
        assert_eq!(resolve_alias("tag"), "spam");
        assert_eq!(resolve_alias("sst"), "spamsticker");
        assert_eq!(resolve_alias("sticker"), "spamsticker");
        assert_eq!(resolve_alias("sk"), "events");
        assert_eq!(resolve_alias("event"), "events");
        assert_eq!(resolve_alias("wel"), "welcome");
        assert_eq!(resolve_alias("topmsg"), "topchat");
        assert_eq!(resolve_alias("menutheme"), "theme");
        assert_eq!(resolve_alias("doimau"), "theme");
        assert_eq!(resolve_alias("wallpaper"), "theme");
        assert_eq!(resolve_alias("tinhtrang"), "status");
        assert_eq!(resolve_alias("system"), "status");
        assert_eq!(resolve_alias("thongke"), "stats");
        assert_eq!(resolve_alias("metrics"), "stats");
        assert_eq!(resolve_alias("getcode"), "adc");
        assert_eq!(resolve_alias("upcode"), "adc");
        assert_eq!(resolve_alias("autodl"), "autodown");
        assert_eq!(resolve_alias("kick"), "autokick");
        assert_eq!(resolve_alias("tucam"), "autokick");
        assert_eq!(resolve_alias("cardinfo"), "card");
        assert_eq!(resolve_alias("userinfo"), "card");
        assert_eq!(resolve_alias("info"), "card");
        assert_eq!(resolve_alias("command"), "cmd");
        assert_eq!(resolve_alias("queue"), "jobs");
        assert_eq!(resolve_alias("jobstatus"), "jobs");
        assert_eq!(resolve_alias("reset"), "reloadconfig");
        assert_eq!(resolve_alias("reboot"), "reloadconfig");
        assert_eq!(resolve_alias("saml"), "sam");
        assert_eq!(resolve_alias("samloc"), "sam");
        assert_eq!(resolve_alias("tienlen"), "tlmn");
        assert_eq!(resolve_alias("tienlenmiennam"), "tlmn");
        assert_eq!(resolve_alias("vdgai"), "vdgirl");
        // Lệnh không có alias thì giữ nguyên.
        assert_eq!(resolve_alias("tiktok"), "tiktok");
        assert_eq!(resolve_alias("status"), "status");
        assert_eq!(resolve_alias("menu"), "menu");
        // /style là lệnh mới (không có trong JS cũ): không có alias.
        assert_eq!(resolve_alias("style"), "style");
        assert_eq!(resolve_alias(""), "");
        assert_eq!(resolve_alias("lenhkhongco"), "lenhkhongco");
    }

    #[test]
    fn style_cooldown_2s_nhu_theme() {
        assert_eq!(command_cooldown_secs("style"), 2);
        assert_eq!(command_cooldown_secs("theme"), 2);
    }

    /// Chốt bật/tắt bot (JS: nhóm mặc định TẮT): nhóm chưa có cờ
    /// bot_enabled thì mọi lệnh đều im lặng, chỉ /bot on và /bot status
    /// lọt qua; /bot on chỉ admin bot (role 2) mới bật được.
    #[tokio::test]
    async fn gate_bot_off_nhom_chua_bat_chi_bot_on_status_lot() {
        let dir = std::env::temp_dir().join(format!(
            "router-gate-cmd-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Router::new(cfg, store);
        let fields = commands::EventFields::default();
        let is_none = |r: &Reply| matches!(r, Reply::None);

        // Nhóm chưa có cờ bot_enabled → OFF như JS.
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/upt", &fields).await
        ));
        // /status (thẻ hệ thống) cũng im — chỉ /bot status mới lọt.
        assert!(is_none(
            &router
                .handle_command("g1", true, "u1", "/status", &fields)
                .await
        ));
        // /bot on của người thường: lọt qua chốt nhưng bị chặn role 2.
        let r = router
            .handle_command("g1", true, "u1", "/bot on", &fields)
            .await;
        assert!(matches!(r, Reply::Text(t) if t.contains("không có quyền")));
        // /bot off khi đang tắt: không phải on/status → im lặng.
        assert!(is_none(
            &router
                .handle_command("g1", true, "admin1", "/bot off", &fields)
                .await
        ));
        // /bot on của admin: bật bot.
        let r = router
            .handle_command("g1", true, "admin1", "/bot on", &fields)
            .await;
        assert!(matches!(r, Reply::Text(_)));
        // Đã bật thì /upt trả lời bình thường.
        assert!(!is_none(
            &router.handle_command("g1", true, "u1", "/upt", &fields).await
        ));
        // Cooldown của /bot là 1s (JS `bot.js`): /bot on vừa chạy nên
        // phải chờ qua cooldown thì /bot off mới có hiệu lực.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        // /bot off của admin: tắt lại.
        let r = router
            .handle_command("g1", true, "admin1", "/bot off", &fields)
            .await;
        assert!(matches!(r, Reply::Text(_)));
        // Tắt rồi thì /upt lại im lặng…
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/upt", &fields).await
        ));
        // …/bot status của người thường khi nhóm đang tắt cũng im lặng
        // hoàn toàn (không trả câu từ chối quyền)…
        assert!(is_none(
            &router
                .handle_command("g1", true, "u1", "/bot status", &fields)
                .await
        ));
        // …nhưng /bot status của admin vẫn lọt (trả thẻ hoặc text dự phòng).
        assert!(!is_none(
            &router
                .handle_command("g1", true, "admin1", "/bot status", &fields)
                .await
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Text kèm trong Reply (Text / Attachment / Voice...): để test
    /// prefix khẳng định được nội dung dù render card thành công (ảnh)
    /// hay fallback text.
    fn reply_text_of(r: &Reply) -> String {
        match r {
            Reply::Text(t)
            | Reply::TextWithMentions { text: t, .. }
            | Reply::Attachment { text: t, .. }
            | Reply::AttachmentWithMentions { text: t, .. }
            | Reply::AttachmentWithFollowupText { text: t, .. }
            | Reply::AttachmentWithFollowupAttachment { text: t, .. }
            | Reply::AttachmentRecall { text: t, .. }
            | Reply::AttachmentWithMentionsRecall { text: t, .. }
            | Reply::StyledText { text: t, .. }
            | Reply::Voice { text: t, .. } => t.clone(),
            Reply::Attachments { text: t, .. } => t.clone(),
            Reply::None => String::new(),
        }
    }

    /// /prefix + /setprefix + 2 trigger trần (user chốt 18:49–18:55):
    /// (a) `prefix`/`Prefix` trần → báo đúng prefix; (b) `/prefix` →
    /// báo đúng; (c) nhắn chỉ prefix → reply KHÁC (a) — ảnh stk/hướng
    /// dẫn thay vì chỉ báo prefix; (d) setprefix admin đổi được + lưu
    /// per-group + lệnh chạy bằng prefix mới; (e) người thường →
    /// ROLE_DENIED; (f) sai arg → lỗi cú pháp; (g) chưa đặt → mặc
    /// định `/`; (h) nhóm OFF: `prefix` trần vẫn báo, lệnh thường im.
    /// Mỗi lượt setprefix dùng uid admin riêng để khỏi dính cooldown 2s.
    #[tokio::test]
    async fn prefix_va_setprefix() {
        let dir = std::env::temp_dir().join(format!(
            "router-prefix-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec![
            "admin1".to_string(),
            "admin2".to_string(),
            "admin3".to_string(),
            "admin4".to_string(),
            "admin5".to_string(),
            "admin6".to_string(),
        ];
        let router = Router::new(cfg, store);
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        let is_none = |r: &Reply| matches!(r, Reply::None);
        let denied = |r: &Reply| {
            matches!(r, Reply::Text(t) if t == "🚫 Bạn không có quyền sử dụng lệnh này.")
        };

        // (g) Chưa đặt → mặc định `/`: /prefix và `prefix` trần đều báo `/`.
        let r = router
            .handle_command("g1", true, "u1", "/prefix", &fields)
            .await;
        assert!(!is_none(&r));
        assert!(
            reply_text_of(&r).contains("Prefix hiện tại là `/`"),
            "reply /prefix: {}",
            reply_text_of(&r)
        );
        let r = router
            .handle_plain_message("g1", true, "u1", "prefix", &fields)
            .await;
        assert!(reply_text_of(&r).contains("Prefix hiện tại là `/`"));
        // (a) Không phân biệt hoa/thường; có thêm từ thì KHÔNG phải trigger.
        let r = router
            .handle_plain_message("g1", true, "u1", "Prefix", &fields)
            .await;
        assert!(reply_text_of(&r).contains("Prefix hiện tại là `/`"));
        assert!(is_none(
            &router
                .handle_plain_message("g1", true, "u1", "prefix foo", &fields)
                .await
        ));
        // (c) Nhắn chỉ prefix `/` → reply KHÁC (a): hướng dẫn + không
        // chứa câu "Prefix hiện tại là" của (a). Chưa login bot nên về
        // thẻ hướng dẫn (không ảnh stk) — ảnh stk thật test live Mac.
        let r = router.handle_command("g1", true, "u1", "/", &fields).await;
        assert!(!is_none(&r));
        let t = reply_text_of(&r);
        assert!(t.contains("dấu lệnh"), "bare prefix: {t}");
        assert!(t.contains("`/menu`"), "bare prefix: {t}");
        assert!(!t.contains("Prefix hiện tại là `/`"), "bare prefix: {t}");
        // (e) Người thường /setprefix → ROLE_DENIED.
        assert!(denied(
            &router
                .handle_command("g1", true, "u1", "/setprefix !", &fields)
                .await
        ));
        // (f) Sai arg: trần, nhiều arg, 2 ký tự, chữ, số → lỗi cú pháp.
        for (uid, text) in [
            ("admin1", "/setprefix"),
            ("admin2", "/setprefix ! #"),
            ("admin3", "/setprefix !!"),
            ("admin4", "/setprefix a"),
            ("admin5", "/setprefix 5"),
        ] {
            let r = router.handle_command("g1", true, uid, text, &fields).await;
            assert!(
                reply_text_of(&r).contains("Dùng: /setprefix <ký tự>"),
                "{text}: {}",
                reply_text_of(&r)
            );
        }
        // (d) Admin đổi được + lưu per-group: prefix mới `!`.
        let r = router
            .handle_command("g1", true, "admin6", "/setprefix !", &fields)
            .await;
        assert!(!is_none(&r));
        assert!(
            reply_text_of(&r).contains("Đã đổi prefix thành `!`"),
            "setprefix: {}",
            reply_text_of(&r)
        );
        let back = router
            .thread_store
            .get_data("g1")
            .await
            .expect("đọc ThreadData");
        assert_eq!(back.prefix.as_deref(), Some("!"));
        // Lệnh chạy bằng prefix MỚI: `!prefix` báo `!`, `/prefix` cũ im.
        let r = router
            .handle_command("g1", true, "u1", "!prefix", &fields)
            .await;
        assert!(reply_text_of(&r).contains("Prefix hiện tại là `!`"));
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/prefix", &fields).await
        ));
        // (j) Nhắn chỉ prefix MỚI `!` kích hoạt, nhắn chỉ `/` cũ thì không.
        let r = router.handle_command("g1", true, "u1", "!", &fields).await;
        assert!(reply_text_of(&r).contains("dấu lệnh"));
        assert!(reply_text_of(&r).contains("`!menu`"));
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/", &fields).await
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// (h) Nhóm OFF: chữ `prefix` trần vẫn báo prefix, lệnh thường
    /// vẫn im lặng hoàn toàn (kể cả `/prefix` và nhắn chỉ `/`).
    #[tokio::test]
    async fn prefix_tran_van_bao_khi_nhom_off() {
        let dir = std::env::temp_dir().join(format!(
            "router-prefix-off-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let fields = commands::EventFields::default();
        let is_none = |r: &Reply| matches!(r, Reply::None);
        // Nhóm chưa bật (không có cờ bot_enabled) → OFF.
        let r = router
            .handle_plain_message("g1", true, "u1", "prefix", &fields)
            .await;
        assert!(reply_text_of(&r).contains("Prefix hiện tại là `/`"));
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/prefix", &fields).await
        ));
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/", &fields).await
        ));
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/menu", &fields).await
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mọi công tắc on/off chỉ admin bot (role 2) mới được đổi:
    /// /autodown, /autosend (kể cả trần = đảo trạng thái), /autokick,
    /// toggle anti (`/antilink`) và hub `/anti link`. Xem trạng thái giữ
    /// nguyên như cũ: /autodown status mở cho mọi người, /autosend
    /// status giữ support, /autokick list giữ support. Mỗi lượt gọi
    /// dùng uid riêng để khỏi dính cooldown theo (lệnh, uid).
    #[tokio::test]
    async fn gate_onoff_chi_admin_bot() {
        let dir = std::env::temp_dir().join(format!(
            "router-onoff-admin-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec![
            "admin1".to_string(),
            "admin2".to_string(),
            "admin3".to_string(),
            "admin4".to_string(),
            "admin5".to_string(),
        ];
        cfg.support_bot = vec!["sup1".to_string(), "sup2".to_string()];
        let router = Router::new(cfg, store);
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        let denied = |r: &Reply| {
            matches!(r, Reply::Text(t) if t == "🚫 Bạn không có quyền sử dụng lệnh này.")
        };

        // /autodown on: người thường bị chặn, admin bật được.
        assert!(denied(
            &router
                .handle_command("g1", true, "u1", "/autodown on", &fields)
                .await
        ));
        let r = router
            .handle_command("g1", true, "admin1", "/autodown on", &fields)
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "✅ AutoDown đã BẬT cho nhóm này."
        ));
        assert!(router.raw_autodown_enabled("g1").await);
        // /autodown status: người thường vẫn xem được.
        let r = router
            .handle_command("g1", true, "u2", "/autodown status", &fields)
            .await;
        assert!(matches!(&r, Reply::Text(t) if t.contains("AutoDown status")));
        // /autodown off: người thường bị chặn, admin tắt được.
        assert!(denied(
            &router
                .handle_command("g1", true, "u3", "/autodown off", &fields)
                .await
        ));
        let r = router
            .handle_command("g1", true, "admin2", "/autodown off", &fields)
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "✅ AutoDown đã TẮT cho nhóm này."
        ));
        assert!(!router.raw_autodown_enabled("g1").await);

        // /autosend on: support (không phải admin) cũng bị chặn.
        assert!(denied(
            &router
                .handle_command("g1", true, "sup1", "/autosend on", &fields)
                .await
        ));
        let r = router
            .handle_command("g1", true, "admin3", "/autosend on", &fields)
            .await;
        assert!(matches!(&r, Reply::Text(t) if t.contains("Autosend đã được bật")));
        assert!(router.raw_autosend_state("g1").await.enabled);
        // /autosend trần (= đảo trạng thái) của người thường bị chặn,
        // cờ không đổi.
        assert!(denied(
            &router
                .handle_command("g1", true, "u4", "/autosend", &fields)
                .await
        ));
        assert!(router.raw_autosend_state("g1").await.enabled);
        // /autosend status: support xem được, người thường thì không
        // (giữ nguyên như trước khi đổi).
        let r = router
            .handle_command("g1", true, "sup2", "/autosend status", &fields)
            .await;
        assert!(matches!(&r, Reply::Text(t) if t.contains("Autosend nhóm này")));
        assert!(denied(
            &router
                .handle_command("g1", true, "u5", "/autosend status", &fields)
                .await
        ));
        // /autosend off: admin tắt được.
        let r = router
            .handle_command("g1", true, "admin4", "/autosend off", &fields)
            .await;
        assert!(matches!(&r, Reply::Text(t) if t.contains("Autosend đã được tắt")));
        assert!(!router.raw_autosend_state("g1").await.enabled);

        // /autokick on: support bị chặn, admin bật được; list giữ support.
        assert!(denied(
            &router
                .handle_command("g1", true, "sup1", "/autokick on", &fields)
                .await
        ));
        let r = router
            .handle_command("g1", true, "admin5", "/autokick on", &fields)
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "✅ Autokick đã được bật."
        ));
        let r = router
            .handle_command("g1", true, "sup2", "/autokick list", &fields)
            .await;
        assert!(matches!(&r, Reply::Text(_)) && !denied(&r));
        assert!(denied(
            &router
                .handle_command("g1", true, "u6", "/autokick off", &fields)
                .await
        ));

        // Toggle anti: người thường gõ on bị chặn ngay (không cần bot
        // đăng nhập — chặn sớm trước khi tra cứu group); xem trạng thái
        // và admin bật thật được phủ bởi test planner ở crate anti.
        assert!(denied(
            &router
                .handle_command("g1", true, "u7", "/antilink on", &fields)
                .await
        ));
        assert!(denied(
            &router
                .handle_command("g1", true, "u8", "/anti link on", &fields)
                .await
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn handle_command_timed_dien_slot_timing() {
        let dir = std::env::temp_dir().join(format!(
            "router-timed-cmd-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Router::new(cfg, store);
        let fields = commands::EventFields::default();
        let slot: Arc<std::sync::Mutex<Option<DispatchTiming>>> =
            Arc::new(std::sync::Mutex::new(None));
        let r = router
            .handle_command_timed("g1", true, "admin1", "/bot on", &fields, Arc::clone(&slot))
            .await;
        assert!(matches!(r, Reply::Text(_)));
        let t = slot.lock().unwrap().take().expect("slot phải được điền");
        // Bất biến cấu trúc: tổng >= handler >= render, route <= tổng.
        // (ms nguyên nên lệnh text nhanh có thể về 0 — không assert > 0.)
        assert!(t.total_ms >= t.handler_ms);
        assert!(t.handler_ms >= t.render_ms);
        assert!(t.route_ms <= t.total_ms);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ask_cooldown_5_giay() {
        // /ask gọi API AI nên cooldown 5s (như lyric/noi), chống spam.
        assert_eq!(command_cooldown_secs("ask"), 5);
    }

    #[test]
    fn mybank_cooldown_2_giay_va_spec_dung() {
        // /mybank render local (không gọi mạng) nên cooldown 2s như
        // gif/pin/meme/afk.
        assert_eq!(command_cooldown_secs("mybank"), 2);
        assert_eq!(commands::mybank::mybank_spec()["type"], "mybank");
    }

    #[test]
    fn get_qr_cooldown_2_giay_va_spec_dung() {
        // /get qr render local (không gọi mạng) nên cooldown 2s như
        // gif/pin/meme/afk/mybank.
        assert_eq!(command_cooldown_secs("get"), 2);
        assert_eq!(commands::getqr::getqr_spec("hello")["type"], "get-qr");
        assert_eq!(commands::getqr::getqr_validate("").unwrap_err(), commands::getqr::GETQR_USAGE);
    }

    /// Router /ask với nhóm đã bật: thiếu câu hỏi → hướng dẫn; thiếu
    /// key → 1 dòng hướng dẫn set key rồi restart bot (không gọi mạng).
    /// Mỗi lượt dùng uid khác nhau để không dính cooldown 5s của /ask.
    #[tokio::test]
    async fn ask_thieu_cau_hoi_va_thieu_key() {
        let dir = std::env::temp_dir().join(format!(
            "router-ask-nokey-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi ThreadData");
        let fields = commands::EventFields::default();
        let r = router.handle_command("g1", true, "u1", "/ask", &fields).await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("Dùng: /ask")),
            "thiếu câu hỏi phải trả hướng dẫn, nhận {r:?}"
        );
        let r = router
            .handle_command("g1", true, "u2", "/ask thủ đô Pháp?", &fields)
            .await;
        match r {
            Reply::Text(t) => {
                assert!(t.contains("OPENAI_API_KEY"), "phải nêu key OpenAI: {t}");
                assert!(t.contains("GEMINI_API_KEY"), "phải nêu key Gemini: {t}");
                assert!(t.contains(".env"), "phải nêu file .env: {t}");
            }
            other => panic!("thiếu key phải trả text hướng dẫn, nhận {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Server OpenAI giả (1 request): đọc đủ body rồi trả JSON
    /// Chat Completions cho trước. Trả base URL để gán vào
    /// `cfg.ai.openai_base_url` trong test router.
    fn spawn_mock_openai_server(response_body: &str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind localhost");
        let addr = listener.local_addr().expect("addr");
        let body = response_body.to_string();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut request: Vec<u8> = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buf[..n]);
                        if let Some(pos) = request
                            .windows(4)
                            .position(|w| w == b"\r\n\r\n")
                        {
                            let headers =
                                String::from_utf8_lossy(&request[..pos]).to_string();
                            let len = headers.lines().find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                if key.trim().eq_ignore_ascii_case("content-length") {
                                    value.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            });
                            if let Some(len) = len {
                                if request.len() >= pos + 4 + len {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                        if request.len() > 1_000_000 {
                            break;
                        }
                    }
                }
            }
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = stream.flush();
        });
        format!("http://{addr}/v1")
    }

    /// /ask có key (mock GPT) đi hết đường router: trả Attachment thẻ
    /// Canvas, caption là lời chào theo vai trò (người thường →
    /// "🤖 Chào bạn!") — tag + JOHNTRAN do listen.rs gắn sau.
    #[tokio::test]
    async fn ask_co_key_mock_tra_the_canvas() {
        let base = spawn_mock_openai_server(
            r#"{"choices": [{"message": {"content": "Paris là thủ đô của Pháp."}}]}"#,
        );
        let dir = std::env::temp_dir().join(format!(
            "router-ask-mock-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        cfg.ai.openai_api_key = "test-key".to_string();
        cfg.ai.openai_base_url = base;
        let router = Router::new(cfg, store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi ThreadData");
        let fields = commands::EventFields::default();
        let r = router
            .handle_command("g1", true, "u1", "/ask thủ đô Pháp?", &fields)
            .await;
        match r {
            Reply::Attachment { text, file } => {
                assert!(
                    text.contains("🤖 Chào bạn!"),
                    "caption phải là lời chào người thường, nhận: {text}"
                );
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                assert!(
                    bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
                    "thẻ /ask phải là JPEG Canvas"
                );
                assert!(!bytes.is_empty());
                let _ = std::fs::remove_file(&file);
            }
            other => panic!("/ask có key phải trả thẻ Canvas, nhận {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// /bot trần = /bot status như JS (bot.js `args[0] || "status"`):
    /// ra thẻ bot-groups (ở test chưa login nên là text lỗi status, vẫn
    /// chứng minh đã đi vào bot_step), KHÔNG ra thẻ thư mục BOT; nhóm
    /// OFF thì /bot trần của admin lọt qua gate như "status", của người
    /// thường im lặng hoàn toàn như /bot status.
    #[tokio::test]
    async fn bot_tran_vao_status_khong_ra_folder_menu() {
        let dir = std::env::temp_dir().join(format!(
            "router-bot-bare-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Router::new(cfg, store);
        let fields = commands::EventFields::default();
        let is_none = |r: &Reply| matches!(r, Reply::None);
        // Chưa login: đi vào status sẽ trả text lỗi rõ ràng (không phải
        // thẻ thư mục BOT — thẻ đó là Attachment, text đó là câu khác).
        let status_err = |r: &Reply| {
            matches!(r, Reply::Text(t) if t.contains("Không thể tạo danh sách nhóm đang bật"))
        };

        // Nhóm OFF, /bot trần của admin: lọt gate (coi như "status") →
        // bot_step → thẻ status (text lỗi vì chưa login).
        let r = router
            .handle_command("g1", true, "admin1", "/bot", &fields)
            .await;
        assert!(status_err(&r), "bot tran admin OFF phai vao status");
        // Nhóm OFF, /bot trần của người thường: im lặng hoàn toàn.
        assert!(is_none(
            &router.handle_command("g1", true, "u1", "/bot", &fields).await
        ));
        // Bật nhóm (chờ qua cooldown 1s của /bot cho admin1).
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let r = router
            .handle_command("g1", true, "admin1", "/bot on", &fields)
            .await;
        assert!(matches!(r, Reply::Text(_)));
        // Nhóm đã bật, /bot trần vẫn vào status (không ra folder menu).
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let r = router
            .handle_command("g1", true, "admin1", "/bot", &fields)
            .await;
        assert!(status_err(&r), "bot tran admin ON phai vao status");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// next/prev render lại danh sách bài theo trang và kẹp trang trong
    /// [1, ceil(tracks/8)]: mỗi trang trả về thẻ lưới nhạc (canvas,
    /// Attachment) với caption ghi số trang; chọn số ngoài khoảng vẫn
    /// báo Text với khoảng đúng.
    #[tokio::test]
    async fn nav_next_prev_render_lai_danh_sach_the_luoi_va_kep_trang() {
        let dir = std::env::temp_dir().join(format!(
            "router-nav-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let tracks: Vec<music::Track> = (1..=12)
            .map(|i| music::Track {
                id: format!("t{i}"),
                title: format!("Bài {i}"),
                artist: "Ca sĩ".to_string(),
                duration: 180,
                thumbnail: None,
                source: "SoundCloud".to_string(),
                source_url: Some(format!("https://example.com/{i}")),
                plays: 0,
                likes: 0,
                preview_url: None,
            })
            .collect();
        router.pending_music.lock().await.insert(
            Router::music_pending_key("g1", "u1"),
            Pending {
                provider_name: "scl".to_string(),
                tracks,
                query: "test".to_string(),
                page: 1,
                quality: None,
            },
        );
        // Một trang nhạc trả về thẻ lưới (Attachment, caption ghi số
        // trang) — file JPEG phải tồn tại và đúng là ảnh JPEG.
        let caption_of = |r: Reply| match r {
            Reply::Attachment { text, file }
            | Reply::AttachmentWithMentions { text, file, .. } => {
                assert!(file.exists(), "thẻ lưới nhạc chưa ghi file: {}", file.display());
                let bytes = std::fs::read(&file).expect("đọc file thẻ lưới");
                assert!(
                    bytes.len() > 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
                    "thẻ lưới nhạc phải là file JPEG, nhận {} byte",
                    bytes.len()
                );
                text
            }
            Reply::Text(t) => panic!("nav trang phải trả thẻ lưới (Attachment), nhận Text: {t}"),
            _ => panic!("nav trang phải trả thẻ lưới (Attachment)"),
        };
        // Trang 2 (8 bài/trang, 12 bài → 2 trang).
        let t = caption_of(router.handle_nav("g1", true, "u1", "next", None).await);
        assert!(t.contains("Trang 2/2"), "kẹp/hiển thị trang sai: {t}");
        // Caption trang 2 ghi số THEO TRANG (trang 2 chỉ còn 4 bài).
        assert!(t.contains("Nhắn số 1-4"), "caption phải ghi số theo trang: {t}");
        // next nữa vẫn kẹp ở trang 2.
        let t = caption_of(router.handle_nav("g1", true, "u1", "next", None).await);
        assert!(t.contains("Trang 2/2"), "trang phải kẹp ở 2: {t}");
        // prev về trang 1.
        let t = caption_of(router.handle_nav("g1", true, "u1", "prev", None).await);
        assert!(t.contains("Trang 1/2"), "phải về trang 1: {t}");
        assert!(t.contains("Nhắn số 1-8"), "caption trang 1 phải ghi 1-8: {t}");
        // Chọn số ngoài khoảng trang 1 vẫn báo khoảng theo trang (Text).
        let t = match router.handle_nav("g1", true, "u1", "99", None).await {
            Reply::Text(t) => t,
            _ => panic!("chọn số ngoài khoảng phải trả Text"),
        };
        assert!(
            t.contains("Số thứ tự không hợp lệ (1 - 8) ở trang 1"),
            "sai khoảng chọn theo trang: {t}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Chọn bài theo trang (JS `pageOffset + n - 1`): ở trang 2 của
    /// 12 bài, số hợp lệ chỉ 1–4; gõ `9` (hợp lệ theo hệ toàn cục cũ)
    /// phải báo ngoài khoảng, còn gõ `4` thì đi tiếp pipeline phát
    /// (chưa login bot nên báo lỗi login, không phải ngoài khoảng).
    #[tokio::test]
    async fn pick_theo_trang_khong_phai_toan_cuc() {
        let dir = std::env::temp_dir().join(format!(
            "router-scl-page2-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let tracks: Vec<music::Track> =
            (1..=12).map(scl_test_track).collect();
        router.pending_music.lock().await.insert(
            Router::music_pending_key("g1", "u1"),
            Pending {
                provider_name: "scl".to_string(),
                tracks,
                query: "test".to_string(),
                page: 2,
                quality: None,
            },
        );
        // `9` là bài thứ 9 toàn cục nhưng KHÔNG phải số trên trang 2.
        let t = match router.handle_nav("g1", true, "u1", "9", None).await {
            Reply::Text(t) => t,
            _ => panic!("chọn 9 ở trang 2 phải trả Text ngoài khoảng"),
        };
        assert!(
            t.contains("Số thứ tự không hợp lệ (1 - 4) ở trang 2"),
            "trang 2 chỉ nhận 1-4: {t}"
        );
        // `4` là số cuối trang 2 → đi tiếp pipeline (chưa login).
        let r = router.handle_nav("g1", true, "u1", "4", None).await;
        match r {
            Reply::Text(t) => assert!(
                t.contains("Chưa đăng nhập Zalo"),
                "pick 4 ở trang 2 phải vào pipeline phát: {t}"
            ),
            _ => panic!("pick 4 ở trang 2 phải vào pipeline phát"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pending nhạc key theo NGƯỜI (`{thread}:{uid}` như JS
    /// `pickKey`): người khác trong cùng nhóm gõ số không chạm được
    /// pending của người đã tìm — phải im lặng (`Reply::None`).
    #[tokio::test]
    async fn pending_nhac_theo_nguoi_khong_ghi_de_nhau() {
        let router = scl_test_router_with_pending("g1").await;
        // Người lạ (u2) gõ số: không có pending của mình → im lặng.
        assert!(matches!(
            router.handle_nav("g1", true, "u2", "1", None).await,
            Reply::None
        ));
        assert!(
            router.has_pending_music("g1", "u1").await,
            "pending của u1 phải còn sau khi u2 gõ số"
        );
        assert!(
            !router.has_pending_music("g1", "u2").await,
            "u2 không có pending riêng"
        );
        // Chủ pending (u1) gõ số vẫn vào pipeline như thường.
        match router.handle_nav("g1", true, "u1", "1", None).await {
            Reply::Text(t) => assert!(
                t.contains("Chưa đăng nhập Zalo"),
                "pick của u1 phải vào pipeline: {t}"
            ),
            _ => panic!("pick của u1 phải vào pipeline"),
        }
    }

    /// `/scl` không args và `/scl 320` / `/scl 128` / `/scl -q 320`
    /// đều trả THẺ usage Canvas (Attachment JPEG), không trả text
    /// thuần và không im lặng.
    #[tokio::test]
    async fn scl_khong_args_va_chi_quality_tra_the_usage_canvas() {
        let router = scl_test_router_with_pending("g1").await;
        let cfg = config::Config::default();
        for args in [
            Vec::<String>::new(),
            vec!["320".to_string()],
            vec!["128".to_string()],
            vec!["-q".to_string(), "320".to_string()],
            vec!["--quality".to_string(), "128".to_string()],
        ] {
            let r = router
                .handle_music("g1", true, "u1", &args, &cfg)
                .await;
            match r {
                Reply::Attachment { text, file } => {
                    assert!(file.exists(), "thẻ usage chưa ghi file");
                    let bytes = std::fs::read(&file).expect("đọc file thẻ usage");
                    assert!(
                        bytes.len() > 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
                        "thẻ usage phải là file JPEG"
                    );
                    assert!(
                        text.contains("scl <từ khóa>"),
                        "caption thẻ usage phải có hướng dẫn: {text}"
                    );
                }
                Reply::Text(t) => panic!(
                    "/scl {args:?} phải trả thẻ usage Canvas, nhận Text: {t}"
                ),
                _ => panic!("/scl {args:?} phải trả thẻ usage Canvas"),
            }
        }
    }

    #[test]
    fn scl_chi_retry_khi_upload_thieu_file_url() {
        // Lỗi live 2026-11-28: server không trả fileUrl (chunk không
        // có + event file_done không về trong 120s) — thử lại 1 lần
        // thường qua vì mỗi lần upload độc lập.
        assert!(Router::scl_upload_thieu_file_url(
            "Upload finished without a fileUrl (file_done event never arrived)"
        ));
        assert!(Router::scl_upload_thieu_file_url(
            "Upload finished without a fileUrl"
        ));
        assert!(Router::scl_upload_thieu_file_url(
            "file_done event never arrived"
        ));
        // Các lỗi upload khác thì KHÔNG retry.
        assert!(!Router::scl_upload_thieu_file_url(
            "connection reset by peer"
        ));
        assert!(!Router::scl_upload_thieu_file_url(
            "Zalo không trả URL file âm thanh sau upload."
        ));
        assert!(!Router::scl_upload_thieu_file_url(""));
        assert!(!Router::scl_upload_thieu_file_url("timeout"));
        assert!(!Router::scl_upload_thieu_file_url(
            "Upload finished without a response"
        ));
    }

    #[test]
    fn scl_prefetch_key_theo_thread_track_quality() {
        assert_eq!(
            scl_prefetch_key("g1", "123", None).as_deref(),
            Some("scl-prefetch:g1:123:128")
        );
        assert_eq!(
            scl_prefetch_key("g1", "123", Some(320)).as_deref(),
            Some("scl-prefetch:g1:123:320")
        );
        // Khác nhóm / khác bài / khác quality → key khác.
        assert_ne!(
            scl_prefetch_key("g1", "123", None),
            scl_prefetch_key("g2", "123", None)
        );
        assert_ne!(
            scl_prefetch_key("g1", "123", None),
            scl_prefetch_key("g1", "124", None)
        );
        assert_ne!(
            scl_prefetch_key("g1", "123", None),
            scl_prefetch_key("g1", "123", Some(320))
        );
        // Rỗng thì không có key (không prefetch).
        assert_eq!(scl_prefetch_key("g1", "", None), None);
        assert_eq!(scl_prefetch_key("", "123", None), None);
        assert_eq!(scl_prefetch_key("g1", "   ", None), None);
    }

    #[tokio::test]
    async fn scl_prefetch_take_ready_chi_1_lan_va_het_ttl() {
        let slot: SclPrefetchSlot = Arc::new(Mutex::new(HashMap::new()));
        let key = scl_prefetch_key("g1", "123", None).unwrap();
        // Ready → lấy được 1 lần, lần 2 hết.
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Ready("https://cdn/voice.aac".to_string()),
                fetched_at: Instant::now(),
            },
        );
        assert_eq!(
            Router::scl_prefetch_take_ready(&slot, "g1", "123", None)
                .await
                .as_deref(),
            Some("https://cdn/voice.aac")
        );
        assert_eq!(
            Router::scl_prefetch_take_ready(&slot, "g1", "123", None).await,
            None
        );
        // Pending/Failed → không lấy (pick chạy đường cũ), entry giữ nguyên.
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Pending,
                fetched_at: Instant::now(),
            },
        );
        assert_eq!(
            Router::scl_prefetch_take_ready(&slot, "g1", "123", None).await,
            None
        );
        assert!(slot.lock().await.contains_key(&key));
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Failed,
                fetched_at: Instant::now(),
            },
        );
        assert_eq!(
            Router::scl_prefetch_take_ready(&slot, "g1", "123", None).await,
            None
        );
        // Ready nhưng hết TTL → không lấy.
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Ready("https://cdn/voice.aac".to_string()),
                fetched_at: Instant::now() - SCL_PREFETCH_TTL - Duration::from_secs(1),
            },
        );
        assert_eq!(
            Router::scl_prefetch_take_ready(&slot, "g1", "123", None).await,
            None
        );
        // Ready nhưng URL rỗng → không lấy.
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Ready(String::new()),
                fetched_at: Instant::now(),
            },
        );
        assert_eq!(
            Router::scl_prefetch_take_ready(&slot, "g1", "123", None).await,
            None
        );
    }

    #[tokio::test]
    async fn scl_prefetch_spawn_khong_bot_thi_khong_prefetch() {
        // Router test chưa login (bot None): spawn không tạo entry nào,
        // không panic — search vẫn trả card bình thường.
        let router = scl_test_router_with_pending("g-prefetch").await;
        router
            .spawn_scl_prefetch(
                "g-prefetch",
                true,
                &[scl_test_track(1), scl_test_track(2)],
                None,
            )
            .await;
        assert!(router.scl_prefetch.lock().await.is_empty());
    }

    #[test]
    fn scl_prefetch_mark_pending_dong_bo_ngay_khi_search_tra_ve() {
        // Kick-off ĐỒNG BỘ (không cần bot/mạng): gọi mark là slot đã
        // Pending ngay — đây là điểm `handle_music` gọi ngay khi
        // `engine.search` trả về, TRƯỚC khi vẽ card + upload card,
        // nên prefetch chạy song song với card thay vì chờ card xong.
        let mut map: HashMap<String, SclPrefetchEntry> = HashMap::new();
        let tracks: Vec<music::Track> =
            (1..=5).map(scl_test_track).collect();
        let marked = scl_prefetch_mark_pending(&mut map, "g1", &tracks, None);
        // Chỉ top 3 trang 1 (track 4, 5 không prefetch).
        assert_eq!(marked.len(), 3);
        assert_eq!(map.len(), 3);
        for (i, (key, track)) in marked.iter().enumerate() {
            assert_eq!(track.id, format!("t{}", i + 1));
            assert_eq!(
                key,
                &scl_prefetch_key("g1", &track.id, None).unwrap()
            );
            assert!(matches!(
                map.get(key).map(|e| &e.state),
                Some(SclPrefetchState::Pending)
            ));
        }
        // Gọi lại cùng query: Pending còn hạn → KHÔNG đánh dấu lại
        // (không double-spawn khi handler chạy 2 lần).
        let marked2 = scl_prefetch_mark_pending(&mut map, "g1", &tracks, None);
        assert!(marked2.is_empty());
        assert_eq!(map.len(), 3);
        // Failed thì lần search sau thử lại.
        let key1 = scl_prefetch_key("g1", "t1", None).unwrap();
        map.insert(
            key1.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Failed,
                fetched_at: Instant::now(),
            },
        );
        let marked3 = scl_prefetch_mark_pending(&mut map, "g1", &tracks, None);
        assert_eq!(marked3.len(), 1);
        assert_eq!(marked3[0].0, key1);
        assert!(matches!(
            map.get(&key1).map(|e| &e.state),
            Some(SclPrefetchState::Pending)
        ));
        // Ready hết TTL thì đánh dấu lại; Ready còn hạn thì không.
        map.insert(
            key1.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Ready("https://cdn/voice.aac".to_string()),
                fetched_at: Instant::now() - SCL_PREFETCH_TTL - Duration::from_secs(1),
            },
        );
        let marked4 = scl_prefetch_mark_pending(&mut map, "g1", &tracks, None);
        assert_eq!(marked4.len(), 1);
        map.insert(
            key1,
            SclPrefetchEntry {
                state: SclPrefetchState::Ready("https://cdn/voice.aac".to_string()),
                fetched_at: Instant::now(),
            },
        );
        let marked5 = scl_prefetch_mark_pending(&mut map, "g1", &tracks, None);
        assert!(marked5.is_empty());
    }

    #[tokio::test]
    async fn scl_prefetch_wait_ready_hit_khi_pending_thanh_ready() {
        // Pending rồi thành Ready giữa chừng: wait trả URL và xóa
        // entry (dùng 1 lần như take_ready) — đây là đường pick gõ
        // số ngay sau card trong khi prefetch vẫn đang chạy.
        let slot: SclPrefetchSlot = Arc::new(Mutex::new(HashMap::new()));
        let key = scl_prefetch_key("g1", "123", None).unwrap();
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Pending,
                fetched_at: Instant::now(),
            },
        );
        let slot_c = Arc::clone(&slot);
        let key_c = key.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            slot_c.lock().await.insert(
                key_c,
                SclPrefetchEntry {
                    state: SclPrefetchState::Ready("https://cdn/voice.aac".to_string()),
                    fetched_at: Instant::now(),
                },
            );
        });
        let started = Instant::now();
        let got =
            Router::scl_prefetch_wait_ready(&slot, "g1", "123", None, Duration::from_secs(5))
                .await;
        assert_eq!(got.as_deref(), Some("https://cdn/voice.aac"));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!slot.lock().await.contains_key(&key));
    }

    #[tokio::test]
    async fn scl_prefetch_wait_ready_failed_va_timeout() {
        // Pending -> Failed: trả None nhanh, không chờ hết timeout.
        let slot: SclPrefetchSlot = Arc::new(Mutex::new(HashMap::new()));
        let key = scl_prefetch_key("g1", "123", None).unwrap();
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Pending,
                fetched_at: Instant::now(),
            },
        );
        let slot_c = Arc::clone(&slot);
        let key_c = key.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            slot_c.lock().await.insert(
                key_c,
                SclPrefetchEntry {
                    state: SclPrefetchState::Failed,
                    fetched_at: Instant::now(),
                },
            );
        });
        let started = Instant::now();
        assert_eq!(
            Router::scl_prefetch_wait_ready(&slot, "g1", "123", None, Duration::from_secs(5))
                .await,
            None
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        // Pending mãi: hết timeout mới trả None.
        let slot2: SclPrefetchSlot = Arc::new(Mutex::new(HashMap::new()));
        let key2 = scl_prefetch_key("g1", "123", None).unwrap();
        slot2.lock().await.insert(
            key2,
            SclPrefetchEntry {
                state: SclPrefetchState::Pending,
                fetched_at: Instant::now(),
            },
        );
        let started = Instant::now();
        assert_eq!(
            Router::scl_prefetch_wait_ready(
                &slot2,
                "g1",
                "123",
                None,
                Duration::from_millis(300)
            )
            .await,
            None
        );
        assert!(started.elapsed() >= Duration::from_millis(300));
    }

    #[tokio::test]
    async fn scl_prefetch_wait_ready_khong_pending_tra_ngay() {
        let slot: SclPrefetchSlot = Arc::new(Mutex::new(HashMap::new()));
        // Không có entry → None ngay, không chờ.
        let started = Instant::now();
        assert_eq!(
            Router::scl_prefetch_wait_ready(&slot, "g1", "123", None, Duration::from_secs(5))
                .await,
            None
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        // Failed sẵn → None ngay.
        let key = scl_prefetch_key("g1", "123", None).unwrap();
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Failed,
                fetched_at: Instant::now(),
            },
        );
        let started = Instant::now();
        assert_eq!(
            Router::scl_prefetch_wait_ready(&slot, "g1", "123", None, Duration::from_secs(5))
                .await,
            None
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        // Ready sẵn (prefetch vừa xong trước khi wait chạy) → hit ngay.
        slot.lock().await.insert(
            key.clone(),
            SclPrefetchEntry {
                state: SclPrefetchState::Ready("https://cdn/voice.aac".to_string()),
                fetched_at: Instant::now(),
            },
        );
        assert_eq!(
            Router::scl_prefetch_wait_ready(&slot, "g1", "123", None, Duration::from_secs(5))
                .await
                .as_deref(),
            Some("https://cdn/voice.aac")
        );
        assert!(!slot.lock().await.contains_key(&key));
    }

    #[test]
    fn scl_voiceurl_cache_store_lookup_het_han() {
        let root = std::env::temp_dir().join(format!(
            "router-scl-vc-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let cache = media::cache::MediaCache::with_config(
            root.clone(),
            Duration::from_secs(3600),
            1024 * 1024,
        );
        // Key theo bài/quality, KHÔNG theo nhóm (URL CDN dùng được
        // mọi nhóm); id rỗng thì không có key.
        assert_eq!(
            scl_voiceurl_cache_key("123", None).as_deref(),
            Some("scl-voiceurl:123:128")
        );
        assert_eq!(
            scl_voiceurl_cache_key("123", Some(320)).as_deref(),
            Some("scl-voiceurl:123:320")
        );
        assert_eq!(scl_voiceurl_cache_key("", None), None);
        assert_eq!(scl_voiceurl_cache_key("  ", Some(320)), None);
        // Chưa store thì trượt.
        assert_eq!(scl_voiceurl_cache_lookup(&cache, "123", None), None);
        // Store rồi lookup trúng; khác bài/quality thì trượt.
        scl_voiceurl_cache_store(&cache, "123", None, "https://cdn/voice.aac");
        assert_eq!(
            scl_voiceurl_cache_lookup(&cache, "123", None).as_deref(),
            Some("https://cdn/voice.aac")
        );
        assert_eq!(scl_voiceurl_cache_lookup(&cache, "124", None), None);
        assert_eq!(
            scl_voiceurl_cache_lookup(&cache, "123", Some(320)),
            None
        );
        // Giá trị hết hạn (expiry quá khứ) / sai định dạng thì trượt.
        let key = scl_voiceurl_cache_key("999", None).unwrap();
        cache.store(&key, b"1\nhttps://cdn/cu.aac", "text/plain");
        assert_eq!(scl_voiceurl_cache_lookup(&cache, "999", None), None);
        let key2 = scl_voiceurl_cache_key("998", None).unwrap();
        cache.store(&key2, b"khong-co-xuong-dong", "text/plain");
        assert_eq!(scl_voiceurl_cache_lookup(&cache, "998", None), None);
        // URL rỗng thì không store.
        scl_voiceurl_cache_store(&cache, "997", None, "   ");
        assert_eq!(scl_voiceurl_cache_lookup(&cache, "997", None), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn scl_test_track(i: i64) -> music::Track {
        music::Track {
            id: format!("t{i}"),
            title: format!("Bài {i}"),
            artist: "Ca sĩ".to_string(),
            duration: 180,
            thumbnail: None,
            source: "SoundCloud".to_string(),
            source_url: Some(format!("https://example.com/{i}")),
            plays: 0,
            likes: 0,
            preview_url: None,
        }
    }

    async fn scl_test_router_with_pending(thread_id: &str) -> Router {
        let dir = std::env::temp_dir().join(format!(
            "router-scl-{}-{}",
            std::process::id(),
            thread_id
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        router
            .pending_music
            .lock()
            .await
            .insert(
                Router::music_pending_key(thread_id, "u1"),
                Pending {
                    provider_name: "scl".to_string(),
                    tracks: vec![scl_test_track(1), scl_test_track(2)],
                    query: "test".to_string(),
                    page: 1,
                    quality: None,
                },
            );
        router
    }

    /// Pick khi chưa login bot: báo lỗi rõ ràng, KHÔNG trả Attachment
    /// mp3 như main cũ (voice chỉ gửi được khi có bot đã login).
    #[tokio::test]
    async fn pick_khong_bot_bao_loi_chu_khong_gui_attachment_mp3() {
        let router = scl_test_router_with_pending("g1").await;
        let r = router.handle_nav("g1", true, "u1", "1", None).await;
        match r {
            Reply::Text(t) => assert!(
                t.contains("Chưa đăng nhập Zalo"),
                "phải báo chưa login: {t}"
            ),
            Reply::Attachment { .. } => {
                panic!("Pick không bot không được trả Attachment mp3 như main cũ")
            }
            _ => panic!("Pick không bot phải trả Text lỗi"),
        }
    }

    /// sendingLock: nhóm đang phát bài khác thì Pick báo bận (không
    /// chạy tiếp pipeline tải/convert).
    #[tokio::test]
    async fn pick_bi_sending_lock_chan() {
        let router = scl_test_router_with_pending("g1").await;
        router
            .sending_music
            .lock()
            .await
            .insert("g1:scl".to_string());
        let r = router.handle_nav("g1", true, "u1", "1", None).await;
        match r {
            Reply::Text(t) => assert!(
                t.contains("Đang phát bài khác"),
                "phải báo đang phát bài khác: {t}"
            ),
            _ => panic!("Pick khi lock bận phải trả Text"),
        }
    }

    /// Pick khi chưa login: báo lỗi đồng bộ 2 lần liên tiếp — chứng
    /// minh nhánh "chưa login" trong `handle_nav` đã gỡ khóa (không
    /// spawn task nền, không giữ khóa): lần 2 không được báo "Đang
    /// phát bài khác" (đó là triệu chứng khóa kẹt trước đây).
    #[tokio::test]
    async fn pick_khong_bot_khoa_duoc_go_sau_loi() {
        let router = scl_test_router_with_pending("g1").await;
        for _ in 0..2 {
            // Pick tiêu thụ pending (remove) nên nạp lại mỗi lần —
            // điều cần kiểm chứng là khóa, không phải pending.
            router
                .pending_music
                .lock()
                .await
                .insert(
                    Router::music_pending_key("g1", "u1"),
                    Pending {
                        provider_name: "scl".to_string(),
                        tracks: vec![scl_test_track(1), scl_test_track(2)],
                        query: "test".to_string(),
                        page: 1,
                        quality: None,
                    },
                );
            let r = router.handle_nav("g1", true, "u1", "1", None).await;
            match r {
                Reply::Text(t) => assert!(
                    t.contains("Chưa đăng nhập Zalo"),
                    "pick chưa login phải báo lỗi login, nhận: {t}"
                ),
                _ => panic!("pick chưa login phải trả Text lỗi"),
            }
        }
        assert!(
            !router.sending_music.lock().await.contains("g1:scl"),
            "khóa g1:scl phải được gỡ sau pick lỗi"
        );
    }

    /// `tag_scl_reply`: gắn "@Tên\nJOHNTRAN\n..." + mention thật đúng
    /// span UTF-16 cho cả Text lẫn Attachment (đường nền tự gửi, không
    /// có listen.rs gắn tag hộ).
    #[tokio::test]
    async fn tag_scl_reply_gan_tag_va_johntran_dung_vi_tri() {
        let tagged = Router::tag_scl_reply(Reply::Text("hello".to_string()), "u1", "Tên");
        match tagged {
            Reply::TextWithMentions { text, mentions } => {
                assert_eq!(text, "@Tên\nJOHNTRAN\nhello");
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "u1");
                assert_eq!(mentions[0].pos, 0);
                assert_eq!(mentions[0].len, 4, "len tính theo UTF-16: @Tên = 4");
            }
            _ => panic!("Text phải đổi thành TextWithMentions có tag"),
        }
        let tagged = Router::tag_scl_reply(
            Reply::Attachment {
                text: "card".to_string(),
                file: PathBuf::from("/tmp/x.png"),
            },
            "u9",
            "",
        );
        match tagged {
            Reply::AttachmentWithMentions { text, mentions, .. } => {
                assert_eq!(text, "@u9\nJOHNTRAN\ncard", "tên rỗng thì tag bằng uid");
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "u9");
                assert_eq!(mentions[0].len, 3, "len tính theo UTF-16: @u9 = 3");
            }
            _ => panic!("Attachment phải đổi thành AttachmentWithMentions có tag"),
        }
    }

    /// download_thumbnail: URL lỗi / rỗng → None (canvas vẽ fallback,
    /// không làm hỏng voice); URL trả 500 rồi 200 → retry 1 lần và
    /// tải được file ảnh về temp.
    #[tokio::test]
    async fn download_thumbnail_url_loi_tra_none() {
        let http = reqwest::Client::new();
        assert!(download_thumbnail(&http, "").await.is_none());
        assert!(download_thumbnail(&http, "   ").await.is_none());
        // Port 9 (discard) không có gì nghe → refused ngay, không treo.
        assert!(
            download_thumbnail(&http, "http://127.0.0.1:9/x.jpg")
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn download_thumbnail_retry_500_roi_200() {
        let png = canvas::render_png(&serde_json::json!({
            "type": "music-nowplaying",
            "title": "t", "artist": "a", "duration": "0:01"
        }))
        .expect("render png mẫu làm ảnh bìa");
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind localhost");
        let addr = listener.local_addr().expect("addr");
        let body = png.clone();
        std::thread::spawn(move || {
            // Lần 1 trả 500, lần 2 trả 200 + ảnh.
            for attempt in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                use std::io::Read;
                let _ = stream.read(&mut buf);
                use std::io::Write;
                if attempt == 0 {
                    let _ = stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                } else {
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    );
                    let _ = stream.write_all(&body);
                }
                let _ = stream.flush();
            }
        });
        let http = reqwest::Client::new();
        let url = format!("http://{addr}/cover.png");
        let got = download_thumbnail(&http, &url).await;
        let path = got.expect("retry 1 lần rồi phải tải được ảnh");
        assert!(path.to_string_lossy().ends_with(".png"));
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        assert!(len > 0, "file ảnh tải về rỗng");
        assert_eq!(
            std::fs::read(&path).expect("đọc ảnh"),
            png,
            "nội dung ảnh phải đúng bytes server trả"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Bytes PNG THẬT 32x32 (8 pixel đỏ trên nền trong suốt) để test
    /// cache khung local — phải decode được VÀ có pixel nhìn thấy
    /// được thì `read_local_decor_frame` mới nhận (xem
    /// `decor_frame_is_usable`); fixture giả cũ (magic + 0xAB) không
    /// decode được nên không dùng nữa.
    fn fake_decor_png_bytes() -> Vec<u8> {
        vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 32, 0, 0, 0,
            32, 8, 6, 0, 0, 0, 115, 122, 122, 244, 0, 0, 0, 53, 73, 68, 65, 84, 120, 156, 237,
            210, 65, 17, 0, 32, 12, 196, 192, 42, 137, 127, 81, 245, 114, 184, 104, 129, 201, 26,
            200, 39, 213, 144, 134, 212, 150, 213, 184, 174, 229, 23, 122, 154, 3, 107, 148, 195,
            105, 148, 195, 73, 210, 151, 26, 114, 0, 126, 102, 16, 185, 246, 130, 164, 240, 0, 0,
            0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ]
    }

    /// Bytes PNG THẬT 128x128 trong suốt hoàn toàn (magic + >100 byte
    /// nên qua được `is_valid_decor_bytes`, nhưng 0 pixel nhìn thấy
    /// được): đại diện file khung tải dở/ghi nhầm — phải bị loại để
    /// tải lại, không được dùng để ghép.
    fn blank_decor_png_bytes() -> Vec<u8> {
        vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 128, 0, 0, 0,
            128, 8, 6, 0, 0, 0, 195, 62, 97, 203, 0, 0, 0, 86, 73, 68, 65, 84, 120, 156, 237, 193,
            49, 1, 0, 0, 0, 194, 160, 245, 79, 109, 12, 31, 160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 224, 111, 0, 143, 0, 1, 62, 25, 99, 187, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
            96, 130,
        ]
    }

    /// Server HTTP giả: trả `body` cho mọi request, đếm số request.
    fn spawn_counting_png_server(
        body: Vec<u8>,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind localhost");
        let addr = listener.local_addr().expect("addr");
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits2 = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                hits2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                );
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}/frame.png"), hits)
    }

    /// Khung local: lần 1 tải từ "GitHub" (server giả) và lưu file xuống
    /// data/discord_decor; lần 2 đọc từ ổ cứng, không gọi mạng nữa.
    #[tokio::test]
    async fn decor_frame_fetch_download_once_then_reads_local() {
        let dir = std::env::temp_dir().join(format!(
            "router-decor-once-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let png = fake_decor_png_bytes();
        let (url, hits) = spawn_counting_png_server(png.clone());
        let http = reqwest::Client::new();
        let b1 = fetch_decor_frame_bytes(&http, &dir, "12_test.png", &url, 12)
            .await
            .expect("lần 1 phải tải được khung");
        assert_eq!(b1, png);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            dir.join("12_test.png").exists(),
            "lần 1 phải lưu file khung xuống ổ cứng"
        );
        assert_eq!(
            std::fs::read(dir.join("12_test.png")).expect("đọc file khung đã lưu"),
            png
        );
        let b2 = fetch_decor_frame_bytes(&http, &dir, "12_test.png", &url, 12)
            .await
            .expect("lần 2 phải đọc được từ ổ cứng");
        assert_eq!(b2, png);
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "lần 2 không được gọi mạng nữa"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// File local hỏng → tải lại từ GitHub và ghi đè bằng file tốt.
    #[tokio::test]
    async fn decor_frame_fetch_corrupt_local_redownloads() {
        let dir = std::env::temp_dir().join(format!(
            "router-decor-hong-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        std::fs::write(dir.join("12_test.png"), b"du lieu hong").expect("ghi file hỏng");
        let png = fake_decor_png_bytes();
        let (url, hits) = spawn_counting_png_server(png.clone());
        let http = reqwest::Client::new();
        let got = fetch_decor_frame_bytes(&http, &dir, "12_test.png", &url, 12)
            .await
            .expect("file hỏng phải tải lại được");
        assert_eq!(got, png);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read(dir.join("12_test.png")).expect("đọc file sau khi tải lại"),
            png,
            "file hỏng phải được ghi đè bằng file tốt"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tải lỗi (không có server) → báo lỗi rõ, không tạo file rỗng.
    #[tokio::test]
    async fn decor_frame_fetch_download_failure_reports_clear_error() {
        let dir = std::env::temp_dir().join(format!(
            "router-decor-loi-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let http = reqwest::Client::new();
        let err = fetch_decor_frame_bytes(&http, &dir, "99_test.png", "http://127.0.0.1:9/x.png", 99)
            .await
            .expect_err("tải lỗi phải trả Err");
        assert!(
            err.contains("Tải khung #99"),
            "lỗi phải nêu rõ khung nào: {err}"
        );
        assert!(!dir.join("99_test.png").exists(), "tải lỗi không được tạo file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Helper lưu/đọc local: roundtrip đúng bytes, không còn file .tmp,
    /// file hỏng và file chưa có đều trả None để caller tải lại.
    #[test]
    fn decor_local_cache_roundtrip_and_corrupt() {
        let dir = std::env::temp_dir().join(format!(
            "router-decor-cache-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let png = fake_decor_png_bytes();
        save_local_decor_frame(&dir, "1_a.png", &png);
        assert_eq!(
            read_local_decor_frame(&dir, "1_a.png").expect("đọc lại file vừa lưu"),
            png
        );
        assert!(
            !dir.join(".1_a.png.tmp").exists(),
            "lưu xong không được còn file tạm"
        );
        std::fs::write(dir.join("1_a.png"), b"hong").expect("ghi đè file hỏng");
        assert!(
            read_local_decor_frame(&dir, "1_a.png").is_none(),
            "file hỏng phải trả None để tải lại"
        );
        // File PNG trắng/trong suốt (magic + >100 byte, decode được
        // nhưng 0 pixel nhìn thấy) cũng phải trả None để tải lại —
        // nếu không /stk ghép ra sticker không có hiệu ứng.
        std::fs::write(dir.join("1_a.png"), blank_decor_png_bytes())
            .expect("ghi đè file khung trắng");
        assert!(
            read_local_decor_frame(&dir, "1_a.png").is_none(),
            "file khung trắng phải trả None để tải lại"
        );
        assert!(read_local_decor_frame(&dir, "chua-co.png").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Server trả về PNG trắng (tải "thành công" nhưng không có nội
    /// dung) → báo lỗi rõ, KHÔNG lưu file xuống ổ cứng.
    #[tokio::test]
    async fn decor_frame_fetch_blank_png_reports_error_and_saves_nothing() {
        let dir = std::env::temp_dir().join(format!(
            "router-decor-trang-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (url, hits) = spawn_counting_png_server(blank_decor_png_bytes());
        let http = reqwest::Client::new();
        let err = fetch_decor_frame_bytes(&http, &dir, "13_test.png", &url, 13)
            .await
            .expect_err("khung trắng phải trả Err");
        assert!(
            err.contains("Tải khung #13"),
            "lỗi phải nêu rõ khung nào: {err}"
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            !dir.join("13_test.png").exists(),
            "khung trắng không được lưu xuống ổ cứng"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lưới /scl: spec builder lấy đúng 9 bài đầu, kèm thumbnailPath
    /// khi có ảnh, bỏ qua khi thiếu (renderer vẽ cover fallback); và
    /// render_png với spec đó phải ra PNG thật (không fallback text).
    #[test]
    fn search_grid_spec_9_bai_va_render_png() {
        let tracks: Vec<music::Track> = (1..=12)
            .map(|i| music::Track {
                id: format!("t{i}"),
                title: format!("Bài {i}"),
                artist: "Ca sĩ".to_string(),
                duration: 200,
                thumbnail: None,
                source: "SoundCloud".to_string(),
                source_url: None,
                plays: 1234,
                likes: if i == 1 { 42 } else { 0 },
                preview_url: None,
            })
            .collect();
        let thumbs: Vec<Option<PathBuf>> =
            vec![None, Some(PathBuf::from("/tmp/khong-co.jpg"))]
                .into_iter()
                .chain(std::iter::repeat_with(|| None))
                .take(12)
                .collect();
        let spec = Router::search_grid_spec("see tình", &tracks, &thumbs, 1, 2);
        assert_eq!(spec["type"], "music-grid");
        assert_eq!(spec["query"], "see tình");
        assert_eq!(spec["tracks"].as_array().unwrap().len(), 9, "chỉ 9 bài đầu");
        assert_eq!(spec["tracks"][0]["duration"], "3:20");
        assert_eq!(spec["tracks"][0]["views"], "1234 lượt nghe");
        assert_eq!(spec["tracks"][0]["likes"], "42 thích");
        assert_eq!(spec["tracks"][1]["likes"], "", "likes 0 thì ẩn");
        assert!(
            spec["tracks"][0].get("thumbnailPath").is_none(),
            "thiếu ảnh thì không có thumbnailPath"
        );
        assert_eq!(
            spec["tracks"][1]["thumbnailPath"], "/tmp/khong-co.jpg",
            "có ảnh thì kèm đường dẫn (file hỏng vẫn vẽ fallback)"
        );
        let png = canvas::render_png(&spec).expect("render lưới phải ra PNG");
        assert!(!png.is_empty(), "PNG lưới rỗng");
        assert_eq!(&png[1..4], b"PNG", "phải là PNG thật");
    }

    /// CmdReply::Voice map sang Reply::Voice (không còn gửi voice
    /// note thành file đính kèm).
    #[test]
    fn cmd_reply_voice_map_sang_reply_voice() {
        let r = cmd_reply_to_reply(commands::CmdReply::Voice {
            text: "x".to_string(),
            file: PathBuf::from("/tmp/a.aac"),
        });
        assert!(matches!(r, Reply::Voice { .. }));
        let r = cmd_reply_to_reply(commands::CmdReply::Attachment {
            text: "x".to_string(),
            file: PathBuf::from("/tmp/a.png"),
        });
        assert!(matches!(r, Reply::Attachment { .. }));
    }

    /// /noi: đổi mp3→AAC thành công thì trả Reply::Voice (không còn
    /// gửi voice note thành file mp3 đính kèm như trước); lỗi đổi
    /// thì trả Text báo rõ, không im lặng.
    #[tokio::test]
    async fn noi_voice_map_sang_reply_voice() {
        let r = noi_voice_reply(
            PathBuf::from("/tmp/noi-test.mp3"),
            "xin chào".to_string(),
            Ok(PathBuf::from("/tmp/noi-test.aac")),
        );
        assert!(
            matches!(r, Reply::Voice { ref text, ref file, .. }
                if text == "xin chào" && *file == PathBuf::from("/tmp/noi-test.aac")),
            "đổi AAC được thì /noi phải trả Reply::Voice"
        );
        let r = noi_voice_reply(
            PathBuf::from("/tmp/noi-test.mp3"),
            "xin chào".to_string(),
            Err("Không chuyển được MP3 sang AAC".to_string()),
        );
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("Không đổi được mp3 sang AAC")),
            "lỗi đổi AAC thì /noi phải trả Text báo rõ"
        );
    }

    /// /getvoice: MediaOutcome::Voice map sang Reply::Voice (không
    /// còn gửi voice note thành file AAC đính kèm).
    #[tokio::test]
    async fn media_outcome_voice_map_sang_reply_voice() {
        let r = media_outcome_to_reply("123", commands::media::MediaOutcome::Voice {
            path: PathBuf::from("/tmp/gvo.aac"),
        })
        .await;
        assert!(
            matches!(r, Reply::Voice { ref file, .. } if *file == PathBuf::from("/tmp/gvo.aac")),
            "MediaOutcome::Voice phải map sang Reply::Voice"
        );
    }

    /// /hon: MediaOutcome::File có mention_uid thì trả
    /// Reply::AttachmentWithMentions — mention phủ đúng span tên
    /// đầu caption (pos 0, len UTF-16 của tên); không có
    /// mention_uid thì vẫn Attachment thường.
    #[tokio::test]
    async fn media_outcome_file_mention_map_sang_attachment_with_mentions() {
        let r = media_outcome_to_reply("123", commands::media::MediaOutcome::File {
            text: "Nguyễn Văn A 𝗕𝗮𝗲 𝗰𝗵𝗼 𝗮𝗻𝗵 𝘁𝗵𝗼̛𝗺 𝗺𝗼̣̂𝘁 𝗰𝗮́𝗶 𝗻𝗲̀ 💞".to_string(),
            path: PathBuf::from("/tmp/hon.gif"),
            mention_uid: Some("123".to_string()),
        })
        .await;
        match r {
            Reply::AttachmentWithMentions { mentions, .. } => {
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "123");
                assert_eq!(mentions[0].pos, 0);
                assert_eq!(
                    mentions[0].len,
                    "Nguyễn Văn A".encode_utf16().count() as i64,
                    "len phải bằng độ dài UTF-16 của tên đầu caption"
                );
            }
            _ => panic!("File có mention_uid phải map sang AttachmentWithMentions"),
        }
        let r = media_outcome_to_reply("123", commands::media::MediaOutcome::File {
            text: "x".to_string(),
            path: PathBuf::from("/tmp/hon.gif"),
            mention_uid: None,
        })
        .await;
        assert!(
            matches!(r, Reply::Attachment { .. }),
            "File không có mention_uid vẫn là Attachment thường"
        );
    }

    /// uid rỗng không bao giờ là admin/support, kể cả khi config.toml
    /// ship sẵn "" trong admin_bot/support_bot.
    #[test]
    fn uid_rong_khong_phai_admin_support() {
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["".to_string(), "admin1".to_string()];
        cfg.support_bot = vec!["".to_string()];
        assert!(!Router::is_admin(&cfg, ""));
        assert!(!Router::is_support(&cfg, ""));
        assert!(Router::is_admin(&cfg, "admin1"));
        assert!(!Router::is_support(&cfg, "nguoi-la"));
    }

    /// Chống spam theo (uid, nhóm): spam ở nhóm A không chặn lệnh ở nhóm B.
    #[tokio::test]
    async fn spam_tinh_rieng_theo_nhom() {
        let dir = std::env::temp_dir().join(format!(
            "router-spam-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        for _ in 0..12 {
            assert!(router.check_spam("u1", "g1").await);
        }
        assert!(!router.check_spam("u1", "g1").await);
        // Cùng user, nhóm khác vẫn được chạy.
        assert!(router.check_spam("u1", "g2").await);
        // User khác, cùng nhóm vẫn được chạy.
        assert!(router.check_spam("u2", "g1").await);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 4 lệnh theme/welcome/topchat/jobs phải vào được dispatch (không
    /// còn "Lệnh không tồn tại!") — alias cũng vậy.
    #[tokio::test]
    async fn bon_lenh_theme_welcome_topchat_jobs_vao_dispatch() {
        let dir = std::env::temp_dir().join(format!(
            "router-4cmd-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
        let fields = commands::EventFields::default();
        let is_unknown = |r: &Reply| {
            matches!(r, Reply::Text(t) if t.contains("Lệnh không tồn tại"))
        };
        for cmd in [
            "/theme", "/welcome", "/topchat", "/jobs", "/wel", "/topmsg", "/queue",
            "/menutheme",
        ] {
            let r = router.handle_command("g1", true, "u1", cmd, &fields).await;
            assert!(!is_unknown(&r), "{cmd} vẫn rớt khỏi dispatch");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cooldown từng lệnh theo JS (update 30s, upt 0): gọi lại trong
    /// cửa sổ thì nhận "⏳ Vui lòng chờ..."; lệnh cooldown 0 vẫn chạy;
    /// lệnh không tồn tại trả đúng câu JS (không hậu tố). Dùng /update
    /// (30s) thay vì /status (8s) để test không flaky: lần /status đầu
    /// vẽ thẻ Canvas mất vài giây, chạy song song với suite có thể
    /// vượt quá 8s và hết cooldown trước lần gọi thứ 2.
    #[tokio::test]
    async fn cooldown_tung_lenh_theo_js_va_lenh_la() {
        let dir = std::env::temp_dir().join(format!(
            "router-cooldown-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
        let fields = commands::EventFields::default();
        // /status lần đầu vẫn chạy (vẽ thẻ, mất vài giây) — chứng tỏ
        // arm status vào được dispatch; cooldown của nó kiểm tra riêng
        // qua /update 30s bên dưới cho chắc.
        let r = router
            .handle_command("g1", true, "u1", "/status", &fields)
            .await;
        assert!(!matches!(r, Reply::None), "lần /status đầu phải chạy");
        // /update role 2: u1 bị từ chối role, NHƯNG cooldown đã tiêu
        // trước dispatch (lệch nhỏ đã ghi trong pipeline) nên lần 2
        // phải báo cooldown 'update' trong 30s.
        let r = router
            .handle_command("g1", true, "u1", "/update", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("không có quyền") || t.contains("ROLE_DENIED")),
            "/update lần đầu phải bị từ chối role, got khác"
        );
        let r = router
            .handle_command("g1", true, "u1", "/update", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("Vui lòng chờ") && t.contains("'update'")),
            "lần /update thứ 2 trong 30s phải báo cooldown"
        );
        // Lệnh khác không bị cooldown của status chặn; upt cooldown 0.
        let r = router
            .handle_command("g1", true, "u1", "/upt", &fields)
            .await;
        assert!(!matches!(r, Reply::None), "/upt cooldown 0 phải chạy");
        let r = router
            .handle_command("g1", true, "u1", "/upt", &fields)
            .await;
        assert!(!matches!(r, Reply::None), "/upt gọi lại ngay vẫn chạy");
        // Lệnh không tồn tại: đúng câu JS, không hậu tố gợi ý.
        let r = router
            .handle_command("g1", true, "u1", "/khongco", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t == "⚠️ Lệnh không tồn tại!"),
            "câu báo lệnh lạ sai"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lệnh role 2 bị chặn ngoài nhóm quản trị khi cờ
    /// `require_admin_group_for_sensitive` bật (JS: admin-group gate);
    /// cờ tắt thì lệnh chạy qua gate (tới kiểm tra role bình thường).
    #[tokio::test]
    async fn admin_group_gate_chan_lenh_role_2() {
        let dir = std::env::temp_dir().join(format!(
            "router-admingroup-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let tid = format!("gate-admingroup-{}", std::process::id());
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        cfg.require_admin_group_for_sensitive = true;
        let router = Router::new(cfg, store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data(&tid, &data)
            .await
            .expect("ghi cờ bật");
        let fields = commands::EventFields::default();
        // Không có file data/bot_admin_groups.json (hoặc không chứa
        // nhóm này) → chặn, kể cả admin bot.
        let r = router
            .handle_command(&tid, true, "admin1", "/restart", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("nhóm quản trị")),
            "role 2 ngoài admin-group phải bị chặn"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// /admin trần + /theme chặn role 2 (JS: admin.js/theme.js role 2):
    /// - người thường gõ /admin trần → ROLE_DENIED, không thấy menu
    ///   nhóm admin (trước đây nhánh args.is_empty() → render_folder_menu
    ///   chạy trước check nên lộ menu);
    /// - admin gõ /admin trần → qua cổng role 2 (hình dạng thẻ hướng dẫn
    ///   "QUẢN LÝ ADMIN BOT" do RenderAdminHelpCard được khóa ở test
    ///   `admin_cmd_step` + canvas `admin_help_renders`, xem ghi chú
    ///   trong test);
    /// - người thường gõ /theme 1 → ROLE_DENIED (theme.js role 2).
    #[tokio::test]
    async fn admin_tran_va_theme_chan_role_2() {
        let dir = std::env::temp_dir().join(format!(
            "router-admin-theme-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Router::new(cfg, store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
        let fields = commands::EventFields::default();
        // /admin trần của người thường: từ chối quyền, không ra menu.
        let r = router
            .handle_command("g1", true, "u1", "/admin", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("không có quyền")),
            "/admin trần của người thường phải báo không có quyền"
        );
        // /admin trần của admin: qua được cổng role 2 (không bị từ chối,
        // không im lặng) → đi vào nhánh thẻ hướng dẫn. KHÔNG assert hình
        // dạng thẻ ở đây: vẽ thẻ lần đầu trên máy test tốn >25s
        // (canvas `admin_help_renders` đo 106s khi máy đông worker) nên
        // `handle_command` trả câu timeout 25s trước khi vẽ xong — hình
        // dạng thẻ đã được khóa bởi 2 test nhanh hơn: `admin_cmd_step`
        // bare → RenderAdminHelpCard (commands::admin) và
        // `admin_help_renders` (canvas, spec QUẢN LÝ ADMIN BOT).
        let r = router
            .handle_command("g1", true, "admin1", "/admin", &fields)
            .await;
        assert!(
            !matches!(r, Reply::Text(ref t) if t.contains("không có quyền"))
                && !matches!(r, Reply::None),
            "/admin trần của admin phải qua cổng role 2 (không bị từ chối/im lặng)"
        );
        // /theme 1 của người thường: từ chối quyền (theme.js role 2).
        let r = router
            .handle_command("g1", true, "u1", "/theme 1", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("không có quyền")),
            "/theme 1 của người thường phải báo không có quyền"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Arm topchat flush đếm chờ vào store TRƯỚC khi đọc (JS flushGroup):
    /// đếm chỉ nằm trong TopchatPending vẫn hiện lên bảng sau /topchat.
    #[tokio::test]
    async fn topchat_arm_flush_dem_cho_truoc_khi_doc() {
        let dir = std::env::temp_dir().join(format!(
            "router-topchat-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
        // 3 tin của u1 chỉ nằm trong pending (chưa flush định kỳ).
        let today = commands::syscmds::vietnam_date_key_now();
        {
            let pending = router.topchat_pending();
            let mut pending = pending.lock().unwrap();
            for _ in 0..3 {
                pending.note_message("g1", "u1", &today, Some("c1"));
            }
        }
        let fields = commands::EventFields::default();
        let r = router
            .handle_command("g1", true, "u1", "/topchat", &fields)
            .await;
        assert!(
            matches!(r, Reply::Attachment { .. }),
            "/topchat phải vẽ thẻ khi có đếm chờ"
        );
        // Đếm đã flush bền vào store.
        let saved = router
            .thread_store
            .get_data("g1")
            .await
            .expect("đọc lại dữ liệu nhóm");
        assert_eq!(
            saved
                .topchat_counts
                .as_ref()
                .and_then(|m| m.get("u1"))
                .copied(),
            Some(3)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/autodown status` phải in config `[autodown]` thật + stats live
    /// (tải đang chạy, circuit OPEN) từ state dùng chung với listen —
    /// không còn in số mặc định (Rate 5/300s, Max video 200MB,
    /// Active downloads 0, tiktok:ok) khi config/stats đã khác.
    #[tokio::test]
    async fn autodown_status_in_config_that_va_stats_live() {
        let dir = std::env::temp_dir().join(format!(
            "router-autodown-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        // Config khác hẳn default: rate 9, video 42MB, ngưỡng circuit 2.
        let mut cfg = config::Config::default();
        cfg.autodown.rate_limit_max = 9;
        cfg.autodown.max_video_mb = 42;
        cfg.autodown.circuit_fail_threshold = 2;
        let router = Router::new(cfg, store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
        // Stats live trên cùng state mà listen dùng: 1 tải đang chạy +
        // mạch tiktok OPEN (2 fail = ngưỡng).
        {
            let state = router.autodown_state();
            let mut state = state.lock().await;
            assert!(state.acquire_slot());
            state.record_circuit_fail("tiktok");
            state.record_circuit_fail("tiktok");
            assert!(state.circuit_open("tiktok"));
        }
        let fields = commands::EventFields::default();
        let r = router
            .handle_command("g1", true, "u1", "/autodown status", &fields)
            .await;
        let text = match r {
            Reply::Text(t) => t,
            _ => panic!("/autodown status phải trả Reply::Text"),
        };
        assert!(text.contains("Rate: 9/300s"), "status phải in rate thật: {text}");
        assert!(
            text.contains("Max video: 42MB"),
            "status phải in max video thật: {text}"
        );
        assert!(
            text.contains("Circuit: fail 2,"),
            "status phải in ngưỡng circuit thật: {text}"
        );
        assert!(
            text.contains("Active downloads: 1"),
            "status phải in số tải live: {text}"
        );
        assert!(
            text.contains("tiktok:OPEN"),
            "status phải in circuit OPEN live: {text}"
        );
        // Nhóm chưa bật autodown (cờ ThreadData) vẫn TẮT — cờ nhóm
        // không liên quan tới config/stats live.
        assert!(text.contains("Nhóm: TẮT"), "status phải in cờ nhóm: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// /update ghi request đúng tên bot trong config (cfg.name_bot) và
    /// theo đường dẫn tuyệt đối của repo — để main.rs đọc báo cáo
    /// update-result.json khớp botName và supervisor thấy file.
    #[test]
    fn write_update_request_dung_ten_bot_va_duong_dan_tuyet_doi() {
        let dir = std::env::temp_dir().join(format!(
            "router-updreq-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(dir.join("data"));
        std::env::set_var("REPO_DIR", dir.to_str().unwrap());
        write_update_request("ᴶᴼᴴᴺ ᵀᴿᴬᴺ", "g1", true).unwrap();
        std::env::remove_var("REPO_DIR");
        let text =
            std::fs::read_to_string(dir.join("data").join("update-request.json"))
                .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v.get("botName").and_then(|x| x.as_str()), Some("ᴶᴼᴴᴺ ᵀᴿᴬᴺ"));
        assert_eq!(v.get("threadId").and_then(|x| x.as_str()), Some("g1"));
        assert_eq!(v.get("threadType").and_then(|x| x.as_i64()), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// /update trực tiếp: argv spawn updater là chính binary bot + cờ
    /// --jt-self-update + repo_dir tuyệt đối + "--" rồi mới tới argv
    /// gốc của bot (để updater exec lại bot mới với đúng tham số cũ).
    #[test]
    fn self_updater_argv_dung_co_va_repo_dir() {
        let repo = std::path::Path::new("/tmp/jt-repo-fake");
        let (exe, args) = self_updater_argv(repo).unwrap();
        assert_eq!(exe, std::env::current_exe().unwrap());
        assert_eq!(args[0], commands::admin::SELF_UPDATE_ARG);
        assert_eq!(args[1], "/tmp/jt-repo-fake");
        assert_eq!(args[2], "--");
    }

    /// Mục 4: object chuẩn hóa của worker (`threadType`/`timestampMs`)
    /// đưa thẳng vào `get_recent_messages` thì bị loại hết (nó chỉ đọc
    /// key `type`/`timestamp`) — đường đổi qua shared client phải ra
    /// đúng key để /delmsg tìm được tin.
    #[test]
    fn delmsg_shared_cache_entries_giu_dung_tin_nhom() {
        let now = 1_795_564_800_000i64;
        let found = vec![cache::CachedMessage {
            key: "k1".to_string(),
            msg_id: "m1".to_string(),
            cli_msg_id: "c1".to_string(),
            uid_from: "u1".to_string(),
            thread_id: "t1".to_string(),
            timestamp_ms: now - 3_600_000,
            thread_type: Some(1),
        }];
        let entries = shared_cache_entries_to_values(&found);
        let out =
            commands::eventcmds::get_recent_messages(&entries, "t1", "u1", 10, now);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_id, "m1");
        assert_eq!(out[0].cli_msg_id, "c1");
        // Đối chứng: object chuẩn hóa thô (như đường spawn cũ trả)
        // thì get_recent_messages loại hết → /delmsg luôn cache trống.
        let raw = vec![serde_json::json!({
            "key": "k1", "msgId": "m1", "cliMsgId": "c1",
            "uidFrom": "u1", "threadId": "t1",
            "timestampMs": now - 3_600_000,
            "threadType": 1,
        })];
        assert!(commands::eventcmds::get_recent_messages(&raw, "t1", "u1", 10, now)
            .is_empty());
    }

    /// Panel ghi thẳng store.set_data: observer trong RAM không cập
    /// nhật cho tới khi gọi refresh_observation — sau đó anti_link
    /// phải bắt được link trong nhóm đó.
    #[tokio::test]
    async fn refresh_observation_dong_bo_observer_sau_khi_panel_ghi() {
        let dir = std::env::temp_dir().join(format!(
            "router-refresh-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Router::new(config::Config::default(), store);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        data.anti_link = Some(true);
        // Ghi thẳng store như panel làm (không qua router).
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .unwrap();
        let message = |group: &str| {
            serde_json::json!({"threadId": group, "data": {
                "uidFrom": "sender", "msgType": "chat.text", "content": "https://example.org/private"
            }})
        };
        // Chưa refresh: observer chưa biết nhóm.
        assert!(router
            .observe_group_message("g1", &message("g1"), "bot", 1)
            .await
            .is_none());
        router.refresh_observation("g1").await.unwrap();
        assert_eq!(
            router
                .observe_group_message("g1", &message("g1"), "bot", 2)
                .await
                .as_deref(),
            Some("anti_link")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Chốt bật/tắt bot cho tin thường: nhóm đang tắt thì nước đi game
    /// cũng im lặng; bật lại thì nước đi chạy như thường.
    #[tokio::test]
    async fn gate_bot_off_tin_thuong_khong_chay_game() {
        let dir = std::env::temp_dir().join(format!(
            "router-gate-plain-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Router::new(cfg, store);
        let fields = commands::EventFields::default();
        let tid = format!("gate-caro-{}", std::process::id());
        // Bật bot rồi mở ván Caro solo.
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data(&tid, &data)
            .await
            .expect("ghi cờ bật");
        let r = router
            .handle_command(&tid, true, "u1", "/caro solo", &fields)
            .await;
        assert!(
            !matches!(r, Reply::None),
            "mở ván Caro solo phải trả lời, got None"
        );
        // Tắt bot → nước đi "5" im lặng.
        let mut data = ThreadData::default();
        data.bot_enabled = Some(false);
        router
            .thread_store
            .set_data(&tid, &data)
            .await
            .expect("ghi cờ tắt");
        let r = router
            .handle_plain_message(&tid, true, "u1", "5", &fields)
            .await;
        assert!(matches!(r, Reply::None));
        // Bật lại → lệnh game chạy lại (entry card web), chứng tỏ cổng
        // đã mở. Tin thường "5" KHÔNG còn là nước đi trong chat nữa
        // (gameplay đã lên web — /caro solo chỉ mở phòng web, không
        // tạo bàn chat) nên vẫn None; cổng mở được chứng minh bằng
        // lệnh /caro solo trả entry card.
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data(&tid, &data)
            .await
            .expect("ghi cờ bật lại");
        let r = router
            .handle_command(&tid, true, "u1", "/caro solo", &fields)
            .await;
        assert!(
            matches!(r, Reply::AttachmentWithFollowupText { .. }),
            "bật lại rồi /caro solo phải trả entry card web"
        );
        let r = router
            .handle_plain_message(&tid, true, "u1", "5", &fields)
            .await;
        assert!(
            matches!(r, Reply::None),
            "không còn bàn Caro trong chat (game đã lên web) nên nước đi \"5\" im lặng"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stk_not_found_error_matches_js_is_not_found_error() {
        // /stk fallback sang avatar khi ảnh reply hết hạn/không còn.
        assert!(is_stk_not_found_error("Tải ảnh gốc lỗi HTTP 404."));
        assert!(is_stk_not_found_error("Tải media lỗi HTTP 404"));
        assert!(is_stk_not_found_error("Not Found"));
        assert!(is_stk_not_found_error("hết hạn lưu trữ"));
        assert!(!is_stk_not_found_error("Tải ảnh gốc lỗi HTTP 500."));
        assert!(!is_stk_not_found_error("timeout"));
        assert!(!is_stk_not_found_error(""));
    }

    /// Đọc kích thước JPEG từ marker SOF (không cần thêm crate image).
    fn jpeg_dims(bytes: &[u8]) -> (u32, u32) {
        assert!(bytes.starts_with(&[0xFF, 0xD8]), "phải là JPEG");
        let mut i = 2usize;
        while i + 4 <= bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            while i < bytes.len() && bytes[i] == 0xFF {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let marker = bytes[i];
            i += 1;
            if marker == 0xD8 || marker == 0xD9 || marker == 0x01
                || (0xD0..=0xD7).contains(&marker)
            {
                continue;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let segment_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
            if segment_len < 2 || i + segment_len > bytes.len() {
                break;
            }
            if matches!(
                marker,
                0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7
                    | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
            ) {
                if segment_len < 7 {
                    break;
                }
                let height = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                let width = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                return (width, height);
            }
            i += segment_len;
        }
        panic!("JPEG thiếu marker SOF hợp lệ");
    }

    fn router_bat_san(dir_name: &str) -> (Router, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "{dir_name}-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        (Router::new(config::Config::default(), store), dir)
    }

    async fn bat_bot(router: &Router) {
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ bật");
    }

    fn now_ms_test() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn recall_msg(cli: &str, text: &str, recalled_ms: u64) -> anti::RecalledMessage {
        anti::RecalledMessage {
            cli_msg_id: cli.to_string(),
            uid_from: "U1".to_string(),
            sender_name: "An".to_string(),
            msg_type: "webchat".to_string(),
            text: text.to_string(),
            media_url: None,
            sent_ms: recalled_ms - 1000,
            recalled_ms,
        }
    }

    #[tokio::test]
    async fn antirecall_xem_khong_lich_su_bao_1_dong() {
        let (router, _dir) = router_bat_san("router-recall-xem-rong");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        let r = router
            .handle_command("g1", true, "u1", "/antirecall xem", &fields)
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "Chưa có tin nào bị thu hồi được lưu trong nhóm này."
        ));
        // Chat riêng: không có lịch sử nhóm.
        let r = router
            .handle_command("g1", false, "u1", "/antirecall xem", &fields)
            .await;
        assert!(matches!(r, Reply::Text(_)));
    }

    #[tokio::test]
    async fn antirecall_xem_tra_the_dung_tin_moi_nhat() {
        let (router, _dir) = router_bat_san("router-recall-xem");
        bat_bot(&router).await;
        router.record_recall("g1", recall_msg("c1", "tin cu", now_ms_test() - 2000)).await;
        router.record_recall("g1", recall_msg("c2", "tin moi", now_ms_test() - 1000)).await;
        assert_eq!(router.recall_count("g1").await, 2);
        let fields = commands::EventFields::default();

        // Mặc định xem tin mới nhất → thẻ Canvas (JPEG thật), caption
        // có tên người gửi + nội dung. Gọi thẳng handler thay vì qua
        // handle_command: render thẻ dưới máy nghẽn có thể chạm ngưỡng
        // timeout 25s của dispatch (ask/stk cũng flake y vậy) — đường
        // dispatch đã được phủ bởi test lịch sử rỗng + các case text dưới.
        let r = router
            .handle_antirecall_view("g1", true, &["xem".to_string()])
            .await;
        match r {
            Reply::Attachment { text, file } => {
                assert!(text.contains("An"), "caption: {text}");
                assert!(text.contains("tin moi"), "caption: {text}");
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                // JPEG thật (magic FFD8), chiều cao động theo nội dung
                // nên không assert kích thước cố định như thẻ bảng mục.
                assert!(bytes.len() > 1000, "the phai co noi dung");
                assert_eq!(&bytes[0..2], &[0xFF, 0xD8], "phai la JPEG");
            }
            other => panic!("mong Attachment, got {other:?}"),
        }
        // xem 2 → tin cũ hơn.
        let r = router
            .handle_antirecall_view("g1", true, &["xem".to_string(), "2".to_string()])
            .await;
        match r {
            Reply::Attachment { text, .. } => {
                assert!(text.contains("tin cu"), "caption: {text}");
            }
            other => panic!("mong Attachment, got {other:?}"),
        }
        // xem 3 → chỉ có 2 tin: 1 dòng text.
        let r = router
            .handle_command("g1", true, "u1", "/antirecall xem 3", &fields)
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "Chỉ có 2 tin đã thu hồi được lưu trong nhóm này."
        ));
        // Số sai → hướng dẫn ngắn. Gọi thẳng handler: cooldown 1s của
        // /antirecall sẽ chặn các lần gọi dispatch liên tiếp trong test.
        let r = router
            .handle_antirecall_view("g1", true, &["xem".to_string(), "abc".to_string()])
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "⚠️ Cách dùng: /antirecall xem [số]"
        ));
        let r = router
            .handle_antirecall_view("g1", true, &["xem".to_string(), "0".to_string()])
            .await;
        assert!(matches!(
            &r,
            Reply::Text(t) if t == "⚠️ Cách dùng: /antirecall xem [số]"
        ));
    }

    #[tokio::test]
    async fn antirecall_xem_nap_lai_tu_store() {
        // Ghi bằng router 1, đọc bằng router 2 (chung store, map RAM
        // trống) → đường nạp lười từ JsonStore phải trả đúng tin.
        let (router1, dir) = router_bat_san("router-recall-store");
        router1
            .record_recall("g1", recall_msg("c1", "tin luu ben", now_ms_test() - 500))
            .await;
        assert_eq!(router1.recall_count("g1").await, 1);
        // JsonStore set() chỉ đổi RAM + đánh dirty (batch persist nền) —
        // flush ngay để router 2 đọc được từ file.
        router1
            .thread_store
            .store
            .flush()
            .await
            .expect("flush store");
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router2 = Router::new(config::Config::default(), store);
        assert_eq!(
            router2
                .recall_nth("g1", 1)
                .await
                .map(|m| m.text),
            Some("tin luu ben".to_string())
        );
        assert_eq!(router2.recall_count("g1").await, 1);
    }

    #[tokio::test]
    async fn lookup_cached_message_khong_client_tra_none() {
        // Chưa nối worker cache + không có binary để spawn fallback →
        // fail-open None (coi như không tìm thấy cache).
        let (router, _dir) = router_bat_san("router-recall-lookup");
        assert_eq!(
            router.lookup_cached_message_by_cli("g1", "c-khong-co").await,
            None
        );
    }

    #[tokio::test]
    async fn stk_bang_muc_tra_card_va_text_dung_mau() {
        // /stk → thẻ Canvas bảng mục (10 mục thật) + text đúng mẫu
        // user chốt 09:18 (số theo thực tế, kèm @mention người gọi).
        // Không chạm mạng: chỉ render local.
        let (router, _dir) = router_bat_san("router-stk-table");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        let r = router.handle_command("g1", true, "u1", "/stk", &fields).await;
        match r {
            Reply::AttachmentWithMentions {
                text,
                file,
                mentions,
            } => {
                assert!(text.starts_with(
                    "@u1 ✨ BẢNG MỤC KHUNG AVATAR DISCORD (188 KHUNG) ✨"
                ));
                assert!(text.contains("stk dis muc <1-11>"));
                assert!(text.contains("stk dis muc 1 (xem Mục 1 Anime & Biểu Cảm)"));
                assert!(text.contains("stk dis <số_khung> (Ví dụ: stk dis 1)"));
                assert!(!text.contains("708") && !text.contains("1-36"));
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "u1");
                assert_eq!(mentions[0].pos, 0);
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                assert_eq!(jpeg_dims(&bytes), (750, 506));
            }
            other => panic!("mong AttachmentWithMentions, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stk_gif_va_tag_bao_loi_ro_khong_cham_mang() {
        // `/stk gif <n>` khung không tồn tại → lỗi cú pháp rõ.
        let (router, _dir) = router_bat_san("router-stk-gif-err");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        let r = router
            .handle_command("g1", true, "u1", "/stk gif 999", &fields)
            .await;
        match r {
            Reply::Text(t) => assert!(t.contains("không tồn tại"), "got: {t}"),
            other => panic!("mong Text lỗi khung, got {other:?}"),
        }
        // `/stk gif <n>` hợp lệ → đi đúng đường GIF (chưa login nên
        // dừng ở "Bot chưa đăng nhập", không rơi sang đường sticker).
        let r = router
            .handle_command("g1", true, "u1", "/stk gif 12", &fields)
            .await;
        match r {
            Reply::Text(t) => assert!(t.contains("chưa đăng nhập"), "got: {t}"),
            other => panic!("mong Text chưa đăng nhập, got {other:?}"),
        }
        // `/stk dis 12 @An` mà tin nhắn KHÔNG có mention thật → báo
        // rõ, không fallback lén sang avatar mình.
        let r = router
            .handle_command("g1", true, "u1", "/stk dis 12 @An", &fields)
            .await;
        match r {
            Reply::Text(t) => {
                assert!(t.contains("Không tìm thấy người được tag"), "got: {t}")
            }
            other => panic!("mong Text tag lỗi, got {other:?}"),
        }
        // Có mention thật nhưng chưa login → đi tiếp tới process_stk
        // (dừng ở "Bot chưa đăng nhập", không báo lỗi tag).
        let mut fields_tag = commands::EventFields::default();
        fields_tag.mentions = vec![commands::Mention {
            uid: "777".into(),
            name: "An".into(),
            pos: 13,
            len: 3,
        }];
        let r = router
            .handle_command("g1", true, "u1", "/stk dis 12 @An", &fields_tag)
            .await;
        match r {
            Reply::Text(t) => assert!(t.contains("chưa đăng nhập"), "got: {t}"),
            other => panic!("mong Text chưa đăng nhập, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stk_chi_tiet_muc_dung_anh_xem_truoc_that() {
        // Chuẩn bị 24 file khung (PNG thật — vẽ bằng chính renderer
        // Canvas) vào thư mục cache tạm, trỏ STK_DECOR_DIR tới đó:
        // chi tiết mục 1 phải ra thẻ Attachment 750x878 mà không
        // chạm mạng; caption đúng tên mục + khoảng khung.
        let (router, dir) = router_bat_san("router-stk-muc1");
        bat_bot(&router).await;
        let decor_dir = dir.join("discord_decor");
        let _ = std::fs::create_dir_all(&decor_dir);
        let png = canvas::render_png(&serde_json::json!({
            "type": "stk-categories", "totalFrames": 188,
            "categories": [{"id": 1, "name": "Anime & Biểu Cảm", "first": 1, "last": 41, "examples": "x"}],
            "footerLeft": "a", "footerRight": "b"
        }))
        .expect("render PNG mẫu");
        assert!(png.len() > 100);
        // Dedup 2026-12-05 đợt 2: mục 1 nay có 24 khung (1–24).
        for id in 1..=24u32 {
            let d = commands::autocmds::stk_decoration(id).unwrap();
            std::fs::write(decor_dir.join(d.file), &png).expect("ghi khung mẫu");
        }
        std::env::set_var("STK_DECOR_DIR", &decor_dir);
        let fields = commands::EventFields::default();
        let r = router
            .handle_command("g1", true, "u1", "/stk dis muc 1", &fields)
            .await;
        std::env::remove_var("STK_DECOR_DIR");
        match r {
            Reply::Attachment { text, file } => {
                assert!(text.contains("Mục 1: Anime & Biểu Cảm"), "got: {text}");
                // Dedup 2026-12-05 đợt 2: mục 1 giờ có 24 khung (1–24)
                // — trang 1 vẫn 20 khung, thẻ vẫn 750x878.
                assert!(text.contains("khung #1–#24"));
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                assert_eq!(jpeg_dims(&bytes), (750, 878));
            }
            other => panic!("mong Attachment chi tiết mục, got {other:?}"),
        }
        // Mục không tồn tại → text lỗi, không chạm mạng.
        let r = router
            .handle_command("g1", true, "u1", "/stk dis muc 99", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("Mục #99 không tồn tại")),
            "got: {r:?}"
        );
        // Số trần `/stk 1` là SAI CÚ PHÁP (user chốt 2026-11-28).
        let r = router
            .handle_command("g1", true, "u1", "/stk 1", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("Cú pháp:") && t.contains("/stk dis")),
            "got: {r:?}"
        );
    }

    #[tokio::test]
    async fn stk_khong_prefix_chay_nhu_co_prefix() {
        // Tin thường "stk ..." (không dấu /) chạy y như /stk; token
        // đầu khác "stk" thì không chạm đường stk.
        assert_eq!(Router::bare_stk_args("stk"), Some(vec![]));
        assert_eq!(
            Router::bare_stk_args("STK dis muc 1"),
            Some(vec!["dis".to_string(), "muc".to_string(), "1".to_string()])
        );
        // Số trần không dấu (`stk 1`) không phải lệnh: bỏ qua hoàn
        // toàn, không route tới run_stk, không báo lỗi.
        assert_eq!(Router::bare_stk_args("stk 1"), None);
        assert_eq!(Router::bare_stk_args("stk 12"), None);
        assert_eq!(
            Router::bare_stk_args("stk dis 1"),
            Some(vec!["dis".to_string(), "1".to_string()])
        );
        assert_eq!(Router::bare_stk_args("stkfoo"), None);
        assert_eq!(Router::bare_stk_args("hello"), None);
        assert_eq!(Router::bare_stk_args(""), None);

        let (router, _dir) = router_bat_san("router-stk-plain");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        let r = router
            .handle_plain_message("g1", true, "u1", "stk", &fields)
            .await;
        assert!(
            matches!(r, Reply::AttachmentWithMentions { .. }),
            "tin 'stk' trần phải ra bảng mục, got: {r:?}"
        );
        let r = router
            .handle_plain_message("g1", true, "u1", "stk dis muc 99", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("Mục #99 không tồn tại")),
            "got: {r:?}"
        );
        let r = router
            .handle_plain_message("g1", true, "u1", "stkfoo", &fields)
            .await;
        assert!(matches!(r, Reply::None), "got: {r:?}");
        // "stk 1" không dấu rơi xuống như câu thường: không reply.
        let r = router
            .handle_plain_message("g1", true, "u1", "stk 1", &fields)
            .await;
        assert!(matches!(r, Reply::None), "got: {r:?}");
    }

    #[tokio::test]
    async fn stk_top_rong_va_co_so_lieu_tra_card_dung() {
        // /stk top chỉ đọc store + render local, không chạm mạng.
        let (router, _dir) = router_bat_san("router-stk-top");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        // Chưa có lượt dùng → thẻ rỗng 750x176 + caption "Chưa có".
        let r = router
            .handle_command("g1", true, "u1", "/stk top", &fields)
            .await;
        match r {
            Reply::AttachmentWithMentions { text, file, mentions } => {
                assert!(text.contains("TOP KHUNG /stk"), "got: {text}");
                assert!(text.contains("Chưa có lượt dùng"), "got: {text}");
                assert_eq!(mentions.len(), 1);
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                assert_eq!(jpeg_dims(&bytes), (750, 176));
            }
            other => panic!("mong AttachmentWithMentions, got {other:?}"),
        }
        // Seed đếm tuần hiện tại: khung #3 ×9, #12 ×5 → top 2, tổng 14.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        data.stk_top_week = Some(commands::autocmds::stk_week_bucket(now));
        data.stk_top_counts = Some(
            [(3u32, 9u64), (12u32, 5u64)]
                .iter()
                .cloned()
                .collect(),
        );
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi đếm top");
        let r = router
            .handle_command("g1", true, "u1", "/stk top", &fields)
            .await;
        match r {
            Reply::AttachmentWithMentions { text, file, .. } => {
                assert!(text.contains("Tổng 14 lượt"), "got: {text}");
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                // header 96 + 2 hàng × 26 + footer 54 = 202.
                assert_eq!(jpeg_dims(&bytes), (750, 202));
            }
            other => panic!("mong AttachmentWithMentions, got {other:?}"),
        }
        // Đếm tuần CŨ → coi như rỗng (reset theo tuần).
        let mut data2 = ThreadData::default();
        data2.bot_enabled = Some(true);
        data2.stk_top_week = Some(commands::autocmds::stk_week_bucket(now) - 1);
        data2.stk_top_counts = Some([(3u32, 99u64)].iter().cloned().collect());
        router
            .thread_store
            .set_data("g1", &data2)
            .await
            .expect("ghi đếm tuần cũ");
        let r = router
            .handle_command("g1", true, "u1", "/stk top", &fields)
            .await;
        assert!(
            matches!(r, Reply::AttachmentWithMentions { ref text, .. } if text.contains("Chưa có lượt dùng")),
            "tuần cũ phải ra thẻ rỗng, got: {r:?}"
        );
    }

    #[tokio::test]
    async fn stk_top_ghi_nhan_qua_record_stk_use_nhu_gif_nhay() {
        // Hồi quy audit 2026-12-03: gif/nhay không gọi record_stk_use
        // nên /stk top thiếu lượt dùng (chỉ `dis`/`đôi` qua finish_stk
        // đếm). Đường gif/nhay giờ gọi cùng hàm này sau khi gửi xong
        // nên lượt dùng của chúng phải hiện trong top — test ở tầng
        // hàm ghi (đường gif/nhay đầy đủ cần bot đăng nhập thật nên
        // kiểm chứng live trên Mac: /stk gif 12 rồi /stk top).
        let (router, _dir) = router_bat_san("router-stk-top-record");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        router.record_stk_use("g1", 12).await;
        router.record_stk_use("g1", 12).await;
        router.record_stk_use("g1", 44).await;
        let r = router
            .handle_command("g1", true, "u1", "/stk top", &fields)
            .await;
        match r {
            Reply::AttachmentWithMentions { text, .. } => {
                assert!(text.contains("Tổng 3 lượt"), "got: {text}");
            }
            other => panic!("mong AttachmentWithMentions, got {other:?}"),
        }
        // Đếm lưu đúng từng khung (đọc lại store trực tiếp).
        let data = router.thread_store.get_data("g1").await.expect("đọc store");
        let counts = data.stk_top_counts.unwrap_or_default();
        assert_eq!(counts.get(&12), Some(&2));
        assert_eq!(counts.get(&44), Some(&1));
    }

    #[tokio::test]
    async fn stk_random_mau_trang_thai_va_toggle_quyen() {
        let (router, _dir) = router_bat_san("router-stk-mau");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        // Mặc định TẮT → thẻ trạng thái 750x228, caption "TẮT".
        let r = router
            .handle_command("g1", true, "u1", "/stk random mau", &fields)
            .await;
        match r {
            Reply::AttachmentWithMentions { text, file, .. } => {
                assert!(text.contains("RANDOM MÀU: TẮT"), "got: {text}");
                let bytes = std::fs::read(&file).expect("đọc file thẻ");
                assert_eq!(jpeg_dims(&bytes), (750, 228));
            }
            other => panic!("mong AttachmentWithMentions, got {other:?}"),
        }
        // u1 không phải admin bot (Config mặc định admin_bot rỗng) →
        // toggle bị từ chối quyền, cờ không đổi.
        let r = router
            .handle_command("g1", true, "u1", "/stk random mau on", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("không có quyền")),
            "got: {r:?}"
        );
        assert!(!router.stk_random_mau_enabled("g1").await);
        // Bật bằng tay qua store → thẻ trạng thái báo BẬT.
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        data.stk_random_mau_enabled = Some(true);
        router
            .thread_store
            .set_data("g1", &data)
            .await
            .expect("ghi cờ random màu");
        let r = router
            .handle_command("g1", true, "u1", "/stk random mau", &fields)
            .await;
        assert!(
            matches!(r, Reply::AttachmentWithMentions { ref text, .. } if text.contains("RANDOM MÀU: BẬT")),
            "got: {r:?}"
        );
    }

    #[tokio::test]
    async fn stk_doi_khong_tag_bao_huong_dan_va_random_dinh_tuyen() {
        let (router, _dir) = router_bat_san("router-stk-doi");
        bat_bot(&router).await;
        let fields = commands::EventFields::default();
        // /stk đôi không tag ai → text hướng dẫn 1 dòng, không crash.
        let r = router
            .handle_command("g1", true, "u1", "/stk đôi", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("cần tag 1 người")),
            "got: {r:?}"
        );
        // /stk random đi đúng đường process (chưa login bot → báo rõ).
        let r = router
            .handle_command("g1", true, "u1", "/stk random", &fields)
            .await;
        assert!(
            matches!(r, Reply::Text(ref t) if t.contains("chưa đăng nhập")),
            "got: {r:?}"
        );
    }

    #[tokio::test]
    async fn folder_menu_game_renders_card_with_command_list() {
        let cfg = Config::default();
        let reply = render_folder_menu("g1", "game", "u1", "Tester", "", "", &cfg)
            .await
            .expect("game folder must exist");
        match reply {
            Reply::AttachmentWithMentions {
                text,
                file,
                mentions,
            } => {
                assert!(text.starts_with("@Tester\n"));
                // Caption đúng JS: câu chào + gợi ý theo vai trò, heading
                // game riêng, dòng lệnh dùng usage, gợi ý ví dụ cuối.
                assert!(text.contains("🤖 Chào bạn!"));
                assert!(text.contains("Bạn muốn khám phá tính năng nào?"));
                assert!(text.contains("🎮 DANH SÁCH GAME MINI"));
                assert!(text.contains("💡 Xem chi tiết cách dùng"));
                // Dòng lệnh dùng `usage` như JS — usage của noitu bắt
                // đầu bằng bí danh "nt" nên caption hiện "/nt", không
                // phải "/noitu" (caro/sam/tlmn dùng đúng tên lệnh).
                assert!(text.contains("/caro"));
                assert!(text.contains("/nt "));
                assert!(text.contains("/sam"));
                assert!(text.contains("/tlmn"));
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "u1");
                assert_eq!(mentions[0].pos, 0);
                assert_eq!(mentions[0].len, 7);
                assert!(file.exists());
                let _ = std::fs::remove_file(file);
            }
            _ => panic!("expected Reply::AttachmentWithMentions"),
        }
    }

    #[tokio::test]
    async fn all_ten_menu_folders_render_card_and_text() {
        let mut cfg = Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        for slug in [
            "info", "public", "music", "game", "tools", "anti", "manager", "admin", "bot",
            "hidden",
        ] {
            let reply = render_folder_menu("g1", slug, "admin1", "Admin", "", "", &cfg)
                .await
                .unwrap_or_else(|| panic!("folder {slug} must exist"));
            match reply {
                Reply::AttachmentWithMentions { text, file, .. } => {
                    assert!(text.contains("DANH SÁCH"), "folder {slug} missing header");
                    assert!(text.contains("➜ /"), "folder {slug} missing command lines");
                    assert!(file.exists(), "folder {slug} missing png");
                    let _ = std::fs::remove_file(file);
                }
                _ => panic!("folder {slug} expected AttachmentWithMentions"),
            }
        }
    }

    #[test]
    fn anti_panel_spec_map_dung_co_that_va_tag() {
        let mut d = ThreadData::default();
        set_anti_flag(&mut d, "anti_link", true);
        set_anti_flag(&mut d, "anti_undo", true);
        set_anti_flag(&mut d, "anti_qr", true);
        let notice = anti::bot_role_notice(anti::BotRole::Member);
        let spec = anti_panel_spec(&d, "Tester", "", "1.0.2", notice);
        assert_eq!(spec["type"], "anti-panel");
        assert_eq!(spec["botVersion"], "1.0.2"); // chân thẻ như ảnh mẫu + panel.
        assert_eq!(spec["botRoleNotice"], notice);
        assert!(spec["botRoleNotice"].as_str().unwrap().starts_with("⛔"));
        let items = spec["items"].as_array().expect("items array");
        assert_eq!(items.len(), 21);
        // Đúng thứ tự MENU_ITEMS, nhãn ngắn như ảnh mẫu.
        assert_eq!(items[0]["label"], "Chặn card");
        assert_eq!(items[0]["tag"], "Chặn chia sẻ hồ sơ");
        assert_eq!(items[0]["enabled"], false);
        assert_eq!(items[6]["label"], "Chặn link");
        assert_eq!(items[6]["enabled"], true);
        assert_eq!(items[10]["label"], "Chặn mã QR");
        assert_eq!(items[10]["enabled"], true);
        assert_eq!(items[20]["label"], "Chặn ghost");
        assert_eq!(items[20]["enabled"], true);
        // Tag dài quá thì dùng lệnh toggle cho gọn.
        assert_eq!(items[5]["tag"], "/antijoin");
        assert_eq!(spec["enabledCount"], 3);
    }

    #[tokio::test]
    async fn anti_panel_renders_image_with_real_flags() {
        let dir = std::env::temp_dir().join(format!(
            "router-anti-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Arc::new(Router::new(Config::default(), store));
        let mut d = ThreadData::default();
        set_anti_flag(&mut d, "anti_link", true);
        router
            .thread_store
            .set_data("g1", &d)
            .await
            .expect("seed thread data");
        let reply = router
            .render_anti_panel("g1", "u1", "Tester", "", &Config::default())
            .await;
        match reply {
            Reply::AttachmentWithMentions {
                text,
                file,
                mentions,
            } => {
                assert!(text.starts_with("@Tester\n"));
                assert!(text.contains("Bảo vệ nhóm (Anti-Protection)"));
                assert!(text.contains("1/21 đang BẬT"));
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "u1");
                assert!(file.exists(), "anti panel png missing");
                let _ = std::fs::remove_file(file);
            }
            _ => panic!("expected Reply::AttachmentWithMentions"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Checkout nhạc không chặn task khác: task 1 checkout rồi giữ
    /// engine 500ms (mô phỏng search SoundCloud), task 2 checkout
    /// trong lúc đó phải xong ngay (< 300ms) thay vì xếp hàng sau lock
    /// như trước (lỗi gốc: mọi lệnh nhạc toàn bot chờ 1 lần search).
    #[tokio::test]
    async fn music_checkout_khong_chan_task_khac() {
        let dir = std::env::temp_dir().join(format!(
            "router-music-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        let router = Arc::new(Router::new(config::Config::default(), store));
        let r1 = router.clone();
        // Task 1 checkout rồi giữ engine cho tới khi main ra hiệu thả.
        let (checked_tx, checked_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let t1 = tokio::spawn(async move {
            let engine = r1.checkout_music().await;
            let _ = checked_tx.send(());
            let _ = release_rx.await;
            r1.checkin_music(engine).await;
        });
        // Đợi task 1 đã checkout xong (đang giữ engine).
        let _ = checked_rx.await;
        // Checkout thứ 2 phải xong ngay cả khi task 1 còn giữ engine
        // (lock đã thả lúc checkout) — timeout 5s sẽ fail nếu bị chặn.
        let engine2 = tokio::time::timeout(Duration::from_secs(5), router.checkout_music())
            .await
            .expect("checkout thứ 2 bị chặn bởi checkout thứ 1");
        router.checkin_music(engine2).await;
        let _ = release_tx.send(());
        tokio::time::timeout(Duration::from_secs(5), t1)
            .await
            .expect("task giữ engine kẹt")
            .expect("task giữ engine panic");
        let _ = std::fs::remove_dir_all(&dir);
    }


    /// Hồi quy /tiktok bỏ file nhạc gốc: JS gốc gửi CẢ video.mp4 và
    /// audio trong 1 tin (`attachments: [video, audio]`, caption
    /// "🎵 Nhạc gốc (đính kèm)"); code cũ chỉ lấy `files.first()`
    /// rồi hẹn xóa phần còn lại nên nhóm nhận caption hứa có nhạc
    /// nhưng không có file nhạc nào. Map ở tầng Reply, không gọi
    /// TikTok thật.
    #[tokio::test]
    async fn tiktok_media_hai_file_giu_ca_video_va_nhac() {
        let dir = std::env::temp_dir().join("jt-router-tiktok-test-2files");
        let _ = std::fs::create_dir_all(&dir);
        let video = dir.join("video.mp4");
        let audio = dir.join("audio.mp3");
        std::fs::write(&video, b"fake-video").unwrap();
        std::fs::write(&audio, b"fake-audio").unwrap();
        let caption = "🎵 Nhạc gốc (đính kèm)".to_string();
        let reply = tiktok_outcome_to_reply(commands::tiktok::TiktokOutcome::Media {
            text: caption.clone(),
            files: vec![video.clone(), audio.clone()],
            temp_dir: dir.clone(),
        });
        match reply {
            Reply::Attachments { text, files, .. } => {
                assert_eq!(text, caption, "caption giu nguyen");
                assert_eq!(
                    files,
                    vec![video.clone(), audio.clone()],
                    "giu du ca video + nhac, dung thu tu [video, audio]"
                );
            }
            // Reply không có Debug nên không in được variant lạ.
            _ => panic!("mong doi Attachments 2 file"),
        }
        // Map không được xóa file nào ngay (file nhạc cũ bị hẹn xóa
        // mà không gửi): cả 2 file vẫn còn trên đĩa để listen.rs gửi.
        assert!(video.exists(), "video.mp4 phai con de gui");
        assert!(audio.exists(), "audio.mp3 phai con de gui");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tiktok_media_mot_file_van_gui_dang_attachments() {
        let dir = std::env::temp_dir().join("jt-router-tiktok-test-1file");
        let _ = std::fs::create_dir_all(&dir);
        let video = dir.join("video.mp4");
        std::fs::write(&video, b"fake-video").unwrap();
        let reply = tiktok_outcome_to_reply(commands::tiktok::TiktokOutcome::Media {
            text: "cap".to_string(),
            files: vec![video.clone()],
            temp_dir: dir.clone(),
        });
        assert!(
            matches!(reply, Reply::Attachments { files, .. } if files == vec![video]),
            "1 file van phai di dang Attachments, khong rot ve Text"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tiktok_media_rong_tra_text_va_don_thu_muc_tam() {
        let dir = std::env::temp_dir().join("jt-router-tiktok-test-0file");
        let _ = std::fs::create_dir_all(&dir);
        let reply = tiktok_outcome_to_reply(commands::tiktok::TiktokOutcome::Media {
            text: "❌ Không có file.".to_string(),
            files: vec![],
            temp_dir: dir.clone(),
        });
        assert!(
            matches!(reply, Reply::Text(t) if t.contains("Không có file")),
            "khong co file thi tra Text"
        );
        assert!(!dir.exists(), "thu muc tam phai duoc don khi khong co file");
    }

    /// 10 lệnh nhanh chạy song song đều trả lời (không có lock toàn cục
    /// nào serialize đường lệnh): tổng thời gian phải < 5s và không có
    /// lệnh nào im lặng. Khóa hồi quy cho mục tiêu < 1s/lệnh nhanh.
    #[tokio::test]
    async fn lenh_nhanh_chay_song_song_khong_nghen() {
        let dir = std::env::temp_dir().join(format!(
            "router-parallel-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.json");
        let store = Arc::new(store::Store::new_json(db.to_string_lossy().as_ref()));
        // Config::default() có admin_bot rỗng nên /bot on phải đi với
        // admin thật trong config, không thì bot không bật và /upt im.
        let mut cfg = config::Config::default();
        cfg.admin_bot = vec!["admin1".to_string()];
        let router = Arc::new(Router::new(cfg, store));
        let fields = commands::EventFields::default();
        // Bật bot trong nhóm bằng admin (như test gate đã làm).
        let r = router
            .handle_command("g1", true, "admin1", "/bot on", &fields)
            .await;
        assert!(matches!(r, Reply::Text(_)));
        let start = Instant::now();
        let mut set = tokio::task::JoinSet::new();
        for i in 0..10u32 {
            let router = router.clone();
            let fields = commands::EventFields::default();
            set.spawn(async move {
                router
                    .handle_command("g1", true, &format!("u{i}"), "/upt", &fields)
                    .await
            });
        }
        let mut answered = 0;
        while let Some(res) = set.join_next().await {
            let reply = res.expect("task lệnh panic");
            assert!(
                matches!(reply, Reply::Text(_)),
                "lệnh song song không trả lời"
            );
            answered += 1;
        }
        assert_eq!(answered, 10);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "10 lệnh /upt song song mất {:?}",
            start.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);

    }

    // ── JOHNTRAN dưới tag (user chốt 2026-11-27) ──

    #[test]
    fn johntran_chen_duoi_dong_tag() {
        // Tag + nội dung: chèn giữa dòng tag và nội dung.
        assert_eq!(
            insert_johntran_under_tag("@An\n🤖 Chào bạn!\n👉 Chọn đi"),
            "@An\nJOHNTRAN\n🤖 Chào bạn!\n👉 Chọn đi"
        );
        // Chỉ có dòng tag: thêm JOHNTRAN xuống dòng dưới.
        assert_eq!(insert_johntran_under_tag("@An"), "@An\nJOHNTRAN");
        // Tag + tiêu đề cùng dòng đầu (vd bảng /stk): JOHNTRAN xuống
        // dưới cả dòng đầu, không chẻ dòng tiêu đề.
        assert_eq!(
            insert_johntran_under_tag("@u1 ✨ BẢNG MỤC (188 KHUNG) ✨\n━━━"),
            "@u1 ✨ BẢNG MỤC (188 KHUNG) ✨\nJOHNTRAN\n━━━"
        );
    }

    #[test]
    fn johntran_khong_dong_tin_khong_co_tag() {
        // Không bắt đầu bằng dòng tag thì giữ nguyên.
        assert_eq!(
            insert_johntran_under_tag("👋 Chào mừng @. đến với nhóm!"),
            "👋 Chào mừng @. đến với nhóm!"
        );
        assert_eq!(
            insert_johntran_under_tag("⏳ Bot đang xử lý lệnh..."),
            "⏳ Bot đang xử lý lệnh..."
        );
        assert_eq!(insert_johntran_under_tag(""), "");
    }

    #[test]
    fn johntran_mention_trong_dong_dau_moi_chen() {
        let tag = "@An";
        let m = vec![SendMention {
            uid: "1".to_string(),
            pos: 0,
            len: tag.encode_utf16().count() as i64,
        }];
        // Mention phủ đúng dòng tag đầu → chèn được.
        assert!(mentions_within_first_line("@An\nChào bạn!", &m));
        // Mention trỏ sang dòng sau → không chèn (tránh lệch span).
        let m2 = vec![SendMention {
            uid: "1".to_string(),
            pos: 4,
            len: 2,
        }];
        assert!(!mentions_within_first_line("@An\nChào bạn!", &m2));
        // Không có mention nào → chèn được (không span nào để lệch).
        assert!(mentions_within_first_line("@An\nChào bạn!", &[]));
    }
}


#[cfg(test)]
mod stk_cache_temp_path_tests {
    use super::unique_stk_cache_temp_path;
    use std::path::Path;

    #[test]
    fn concurrent_stk_writers_get_distinct_temp_paths() {
        let dir = Path::new("data/discord_decor");
        let first = unique_stk_cache_temp_path(dir, "frame-42.png");
        let second = unique_stk_cache_temp_path(dir, "frame-42.png");
        assert_ne!(first, second);
        assert!(first.file_name().unwrap().to_string_lossy().ends_with(".tmp"));
        assert!(second.file_name().unwrap().to_string_lossy().ends_with(".tmp"));
    }
}


/// Test cho fix /stk chậm lần đầu (2026-12-03): fetch khung retry
/// 1 lần khi lỗi thoáng qua + cache 2 lớp được lấp đầy + warmup
/// preview bỏ qua entry đã cache. Dùng HTTP server local tự dựng
/// (không chạm mạng thật, không chạm `data/discord_decor` thật).
#[cfg(test)]
mod stk_fast_tests {
    use super::{
        fetch_decor_frame_bytes, stk_ensure_preview_png, stk_preview_png_is_valid,
    };
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_data = Vec::new();
        crc_data.extend_from_slice(kind);
        crc_data.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
        out
    }

    /// PNG 8x8 RGBA toàn pixel đỏ đục, tự dựng (không dep mới):
    /// đủ lớn (>100 byte) và qua `decor_frame_is_usable`.
    fn test_png_bytes() -> Vec<u8> {
        let (w, h) = (8u32, 8u32);
        let mut raw = Vec::new();
        for _ in 0..h {
            raw.push(0u8);
            for _ in 0..w {
                raw.extend_from_slice(&[255, 0, 0, 255]);
            }
        }
        // zlib: header + 1 stored block + Adler32.
        let mut idat = vec![0x78, 0x01, 0x01];
        idat.extend_from_slice(&(raw.len() as u16).to_le_bytes());
        idat.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
        idat.extend_from_slice(&raw);
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        idat.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        png.extend_from_slice(&png_chunk(b"IDAT", &idat));
        png.extend_from_slice(&png_chunk(b"IEND", &[]));
        png
    }

    /// Server HTTP local: mỗi connection tiêu 1 response đã lập
    /// trình (hết thì 500). Trả URL + bộ đếm số request đã nhận.
    fn start_test_server(
        responses: Vec<(u16, Vec<u8>)>,
    ) -> (String, Arc<AtomicUsize>) {
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        let hits = Arc::new(AtomicUsize::new(0));
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let port = listener.local_addr().expect("port").port();
        let queue_c = Arc::clone(&queue);
        let hits_c = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let mut req = Vec::new();
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                hits_c.fetch_add(1, Ordering::SeqCst);
                let (status, body) = queue_c
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or((500, Vec::new()));
                let reason = if status == 200 { "OK" } else { "Error" };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (format!("http://127.0.0.1:{port}/frame.png"), hits)
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("test client")
    }

    fn test_dir(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "stk_fast_test_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("test dir");
        root
    }

    #[test]
    fn preview_png_is_valid_nhan_dien_dung() {
        assert!(stk_preview_png_is_valid(&test_png_bytes()));
        assert!(!stk_preview_png_is_valid(&[]));
        assert!(!stk_preview_png_is_valid(b"not a png at all........"));
        // Chỉ có magic + đúng 8 byte (chưa đủ thân PNG) → không tính hợp lệ.
        assert!(!stk_preview_png_is_valid(&test_png_bytes()[..8]));
    }

    #[tokio::test]
    async fn fetch_retry_thanh_cong_sau_loi_500_thoang_qua() {
        let png = test_png_bytes();
        let (url, hits) = start_test_server(vec![(500, Vec::new()), (200, png.clone())]);
        let dir = test_dir("retry_ok");
        let out = fetch_decor_frame_bytes(&test_client(), &dir, "202.png", &url, 202).await;
        assert_eq!(out.expect("retry phải thành công"), png);
        assert_eq!(hits.load(Ordering::SeqCst), 2, "đúng 1 lần retry");
        assert!(dir.join("202.png").exists(), "cache raw được lấp đầy");
    }

    #[tokio::test]
    async fn fetch_khong_retry_vo_han_khi_loi_lien_tuc() {
        let (url, hits) = start_test_server(vec![(500, Vec::new()), (500, Vec::new())]);
        let dir = test_dir("retry_fail");
        let out = fetch_decor_frame_bytes(&test_client(), &dir, "202.png", &url, 202).await;
        assert!(out.is_err(), "lỗi 2 lần thì trả Err rõ, không nuốt");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "chỉ retry đúng 1 lần");
        assert!(!dir.join("202.png").exists(), "không lưu cache hỏng");
    }

    #[tokio::test]
    async fn fetch_404_khong_retry() {
        // 404 (khung đã gỡ) là lỗi fatal: thử lại cũng vậy nên chỉ 1 request.
        let (url, hits) = start_test_server(vec![(404, Vec::new())]);
        let dir = test_dir("no_retry_404");
        let out = fetch_decor_frame_bytes(&test_client(), &dir, "202.png", &url, 202).await;
        assert!(out.is_err(), "404 phải trả Err rõ");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "404 không retry");
        assert!(!dir.join("202.png").exists(), "không lưu cache hỏng");
    }

    #[tokio::test]
    async fn fetch_lan_2_doc_cache_khong_cham_mang() {
        let png = test_png_bytes();
        let (url, hits) = start_test_server(vec![(200, png.clone())]);
        let dir = test_dir("cache_hit");
        let client = test_client();
        let first = fetch_decor_frame_bytes(&client, &dir, "202.png", &url, 202)
            .await
            .expect("lần 1 tải được");
        let second = fetch_decor_frame_bytes(&client, &dir, "202.png", &url, 202)
            .await
            .expect("lần 2 đọc cache");
        assert_eq!(first, second);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "lần 2 không gọi mạng");
    }

    #[tokio::test]
    async fn ensure_preview_bo_qua_khi_da_co_preview() {
        // Preview đã có sẵn → không chạm mạng dù URL toàn lỗi 500.
        let (url, hits) = start_test_server(vec![(500, Vec::new())]);
        let dir = test_dir("warm_skip");
        let preview_dir = dir.join(".previews");
        std::fs::create_dir_all(&preview_dir).expect("preview dir");
        std::fs::write(preview_dir.join("202.png"), test_png_bytes()).expect("seed preview");
        let done = stk_ensure_preview_png(&test_client(), &dir, &preview_dir, 202, "202.png", &url)
            .await
            .expect("bỏ qua entry đã cache");
        assert!(!done, "đã có preview thì không tải lại");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "không gọi mạng");
    }

    #[tokio::test]
    async fn ensure_preview_tao_moi_khi_chua_co() {
        let png = test_png_bytes();
        let (url, hits) = start_test_server(vec![(200, png.clone())]);
        let dir = test_dir("warm_fill");
        let preview_dir = dir.join(".previews");
        let done = stk_ensure_preview_png(&test_client(), &dir, &preview_dir, 202, "202.png", &url)
            .await
            .expect("tạo preview mới được");
        assert!(done, "chưa có preview thì tải + tạo mới");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "chỉ 1 lần tải");
        assert!(dir.join("202.png").exists(), "cache raw được lấp đầy");
        let preview = std::fs::read(preview_dir.join("202.png")).expect("preview ghi ra");
        assert!(stk_preview_png_is_valid(&preview), "preview ghi ra là PNG hợp lệ");
    }
}


#[cfg(test)]
mod scl_media_cache_tests {
    use super::{media_cache_copy_to_temp, scl_audio_cache_key, Router};
    use media::cache::MediaCache;
    use std::time::Duration;

    fn test_cache(tag: &str) -> (MediaCache, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "scl_media_cache_test_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        (
            MediaCache::with_config(root.clone(), Duration::from_secs(3600), 1024 * 1024),
            root,
        )
    }

    #[test]
    fn audio_cache_key_theo_track_va_quality() {
        // Quality None = 128k mặc định; 320 tách riêng khỏi 128.
        assert_eq!(
            scl_audio_cache_key("aac", "12345", None),
            Some("scl-aac:12345:128".to_string())
        );
        assert_eq!(
            scl_audio_cache_key("mp3", "12345", Some(320)),
            Some("scl-mp3:12345:320".to_string())
        );
        assert_ne!(
            scl_audio_cache_key("aac", "12345", Some(128)),
            scl_audio_cache_key("aac", "12345", Some(320))
        );
        // Track id rỗng/trắng thì không cache (tránh key chung cho mọi
        // bài không có id — phát nhầm bài).
        assert_eq!(scl_audio_cache_key("aac", "", None), None);
        assert_eq!(scl_audio_cache_key("aac", "   ", Some(128)), None);
    }

    #[test]
    fn cache_copy_tra_file_tam_dung_bytes_va_khong_xoa_file_goc() {
        let (cache, root) = test_cache("copy");
        let key = scl_audio_cache_key("aac", "777", None).unwrap();
        // Chưa lưu thì miss.
        assert!(media_cache_copy_to_temp(&cache, &key, "aac").is_none());
        // Lưu bytes rồi copy: file tạm khác đường dẫn cache, bytes bằng nhau.
        let bytes = vec![b'A'; 4096];
        cache.store(&key, &bytes, "audio/aac");
        let tmp = media_cache_copy_to_temp(&cache, &key, "aac")
            .expect("đã lưu thì copy phải trúng");
        assert_eq!(std::fs::read(&tmp).unwrap(), bytes);
        assert_ne!(tmp, cache.lookup(&key).unwrap(), "phải là file tạm, không phải file cache");
        // Xóa file tạm (như schedule_cleanup) không ảnh hưởng cache gốc.
        std::fs::remove_file(&tmp).unwrap();
        assert!(cache.lookup(&key).is_some(), "file cache gốc phải còn sau khi xóa file tạm");
        // 2 lần copy ra 2 file tạm khác nhau.
        let a = media_cache_copy_to_temp(&cache, &key, "aac").unwrap();
        let b = media_cache_copy_to_temp(&cache, &key, "aac").unwrap();
        assert_ne!(a, b);
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_roundtrip_nhanh_hon_tai_lai() {
        // Đo trước/sau ở mức unit: 1 vòng store + lookup + copy file
        // ~4KB phải xong trong <100ms — so với tải + transcode HLS
        // (tới 90s) + convert AAC (tới 180s) ở lần phát đầu.
        let (cache, root) = test_cache("timing");
        let key = scl_audio_cache_key("mp3", "888", Some(320)).unwrap();
        let bytes = vec![b'M'; 1_000_000];
        let started = std::time::Instant::now();
        cache.store(&key, &bytes, "audio/mpeg");
        let tmp = media_cache_copy_to_temp(&cache, &key, "mp3").unwrap();
        let elapsed = started.elapsed();
        assert_eq!(std::fs::read(&tmp).unwrap().len(), 1_000_000);
        assert!(
            elapsed.as_millis() < 100,
            "store+lookup+copy 1MB phải <100ms, thực tế: {elapsed:?}"
        );
        let _ = std::fs::remove_file(tmp);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bot_avatar_from_group_info_lay_avatar_chinh_bot_trong_current_mems() {
        // Bare prefix: get_user_info (friend/getprofiles/v2) không trả
        // chính mình nên avatar bot phải lấy từ currentMems nhóm.
        let info = serde_json::json!({
            "currentMems": [
                {"id": "111", "dName": "A", "avatar": "https://x/a.jpg"},
                {"id": "418669971689260834", "dName": "Wuang", "avatar": "https://cdn/a.png"},
                {"id": "222", "dName": "B", "avatar": ""}
            ]
        });
        assert_eq!(
            Router::bot_avatar_from_group_info(&info, "418669971689260834"),
            Some("https://cdn/a.png".to_string())
        );
        // Bot không có trong danh sách → None.
        assert_eq!(
            Router::bot_avatar_from_group_info(&info, "999"),
            None
        );
        // Avatar bot rỗng → None (không lấy nhầm avatar người khác).
        let empty = serde_json::json!({
            "currentMems": [
                {"id": "418669971689260834", "dName": "Wuang", "avatar": "  "}
            ]
        });
        assert_eq!(
            Router::bot_avatar_from_group_info(&empty, "418669971689260834"),
            None
        );
        // Không có currentMems → None.
        assert_eq!(
            Router::bot_avatar_from_group_info(&serde_json::json!({}), "1"),
            None
        );
    }
}
