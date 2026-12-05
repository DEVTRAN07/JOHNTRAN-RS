//! Số liệu trực tiếp cho bot: bộ đếm lệnh + bảng đếm topchat.
//!
//! Nguồn số liệu runtime:
//! - `/topchat`: bộ đếm theo nhóm/ngày, flush gộp qua ThreadStore và
//!   hợp nhất các trang `old_messages` mà Zalo gửi về.
//! - `/stats`: bộ đếm lệnh, first/final response, handler/API/SDK latency,
//!   event-loop lag và cache snapshot; các trường chưa có nguồn được nêu
//!   riêng ở mục CHƯA CÓ bên dưới.
//!
//! Thiết kế (khớp JS, không chặn đường trả lời — tiêu chí <1s):
//! - `Metrics` là bộ đếm sống trong bộ nhớ của tiến trình, khóa trong
//!   `Mutex` để router ghi nhận từ nhiều handler đồng thời. Router giữ
//!   MỘT instance (xem TÍCH HỢP ở cuối file) và gọi `record_command`
//!   sau mỗi lệnh; `/stats` dựng `StatsSnapshot` từ đây.
//! - Đếm topchat KHÔNG ghi store theo từng tin nhắn (Json backend
//!   viết lại cả file, Supabase là 1 HTTP call — sẽ nghẽn đường trả
//!   lời khi nhóm đông). Như JS, tin nhắn chỉ tăng đếm trong bộ nhớ
//!   (`TopchatPending`), listen.rs flush gộp mỗi 2.5s qua
//!   `ThreadStore::set_data`. Hệ quả: `/topchat` thấy số liệu chậm
//!   tối đa ~2.5s sau tin nhắn — đúng như JS (flush debounce 2.5s).
//! - `ThreadData.topchat_counts` chỉ lưu `uid -> số tin` (không lưu
//!   tên/avatar — router tra cứu khi chạy `/topchat`, như JS
//!   `hydrateRankingAvatars`).
//!
//! CHƯA CÓ (ghi rõ, không giấu):
//! - Snapshot `jobs`: listener đo slot đang chạy, pending riêng cho queue
//!   lệnh có prefix và queue plain/game, cùng số group worker còn sống
//!   (atomic counters). Chưa đo lịch sử từng job, nhãn job đang chạy/chờ,
//!   wait/run trung bình, lỗi/retry/reject theo lane; media cache cũng chưa
//!   có file/hit/upload telemetry. Các trường chưa có nguồn vẫn để 0/empty.
//! - `slow_handlers`: router đo thời gian chỉ phần chạy lệnh
//!   (`handle_command_inner`, từ lúc vào `match cmd` — đã qua chốt
//!   bật/tắt/cooldown) qua `record_handler_latency`.
//! - `message_delivery_age`: listen.rs đo tuổi tin lúc nhận
//!   (`now - data.ts`, cửa sổ hợp lệ như JS) qua
//!   `record_message_delivery_age`.
//! - `api_calls`: listen.rs đo quanh từng call API Zalo ở đường gửi
//!   (`send_reply`/`send_voice_file`/`fire_reaction`) qua
//!   `record_api_call`.
//! - `sdk_phases`: giai đoạn vòng đời SDK Zalo — login cookie/QR
//!   (main.rs) + mở WebSocket listen (listen.rs) — qua
//!   `record_sdk_phase`. (JS đo phase từng request trong SDK qua
//!   `onRequestTiming`; Rust không có hook tương đương trong zalo-rs
//!   nên chỉ đo được các giai đoạn vòng đời mà bot tự điều khiển.)
//! - `event_loop`: sampler nền trong listen.rs đo timer drift của
//!   tokio mỗi 100ms (tương đương event-loop lag của Node — JS dùng
//!   histogram `perf_hooks`, Rust không có sẵn) qua
//!   `record_event_loop_lag`.
//! - `caches`: listen.rs lấy `MessageCacheClient::stats()` mỗi tick
//!   flush cache (30s) rồi ghi qua `record_cache_stats` (size + cap
//!   50k thật; worker không đếm hit/miss nên `hit_rate` để "—",
//!   KHÔNG bịa tỉ lệ).
//! - `ai_requests`: đếm mỗi lần gọi OpenAI Moderations để kiểm duyệt
//!   ảnh anti-nude (listen.rs ghi qua `record_ai_request` trước mỗi
//!   lần gọi thật). JS không tăng bộ đếm này ở đâu nên bản JS luôn 0;
//!   Rust đếm đúng số lần gọi AI thật (không có lệnh chat AI riêng).
//! - `TopchatHistory`: ĐÃ persist vào `ThreadData`
//!   (`topchat_history_date/complete/version/pages/reason`) —
//!   pipeline backfill `old_messages` trong listen.rs gộp tin nhóm
//!   trong ngày từ 00:00 vào cùng bảng đếm qua
//!   `TopchatPending::note_history`, rồi tick flush ghi kèm
//!   `TopchatHistoryMark` (port `markHistoryCoverage` của JS).
//!   Nhãn lịch sử của `/topchat` hiện "ĐÃ QUÉT LỊCH SỬ TỪ 00:00"
//!   khi một trang lịch sử chứng minh đã quét đủ tới 00:00
//!   (`day-boundary-reached`) hoặc server hết lịch sử để trả
//!   (`history-exhausted`) — KHÔNG bịa `complete=true`.
//!   `TopchatDiagnostics` thì ĐÃ có số thật: `TopchatPending` tích lũy
//!   realtime trong listen.rs (`snapshot_diagnostics`), router chỉ cần
//!   đọc qua handle dùng chung (xem TÍCH HỢP).
//! - `topchatSeenMessageIds` ĐÃ persist vào `ThreadData` (tối đa 10k
//!   id, chỉ giữ mới nhất — như JS): cả tin realtime lẫn tin backfill
//!   đều ghi id vào đây lúc flush, nên một đợt replay `old_messages`
//!   không đếm trùng tin đã đếm (kể cả sau khi bot restart).
//!   Giới hạn còn lại: zalo-rs pin hiện tại không có API gửi
//!   `requestOldMessages` (cmd 511) như JS, nên Rust chỉ gộp được
//!   các trang `old_messages` do server tự đẩy (cmd 510/511 lúc
//!   (re)connect) — không tự phân trang ngược tới 00:00 như JS.
//!   Muốn chủ động quét đủ ngày thì cần bổ sung API gửi WS frame
//!   vào zalo-rs (repo riêng) rồi mới nối tiếp ở đây.
//! - Tên thành viên KHÔNG lưu lúc đếm (JS lưu `dName` lúc đếm) —
//!   router tra cứu tên/avatar khi chạy `/topchat` (như JS
//!   `hydrateRankingAvatars`).
//!
//! TÍCH HỢP (Wave 2 đã nối xong — router đọc/ghi đúng các điểm dưới đây, file này không tự sửa router):
//! - `Metrics` có MỘT instance dùng chung cả tiến trình:
//!   `shared_metrics()` (xem cuối file). listen.rs đã ghi vào đó
//!   (`record_message` mỗi tin qua dedup, `record_command` +
//!   `record_first_response[_start]` cho ACK/reply đầu +
//!   `record_final_response` cho kết quả cuối đã gửi xong, cùng chặng
//!   `dispatch`/`ingest`). Router KHÔNG tạo `Metrics` riêng
//!   (sẽ tách số liệu làm đôi) — dùng chung instance này.
//! - Arm `"stats"`: `run_stats(ctx, &build_stats_snapshot(shared_metrics()))`
//!   (thay cho `StatsSnapshot { uptime_minutes, ..Default::default() }`).
//! - Arm `"topchat"`: TRƯỚC khi đọc `ThreadData`, flush đếm chờ:
//!   `flush_topchat_to_store(&self.thread_store, &topchat_pending).await`
//!   (khớp JS `topchat.js:140 flushGroup` — số liệu không trễ 2.5s);
//!   `topchat_pending` là `Arc<Mutex<TopchatPending>>` dùng chung với
//!   listen — `Router` giữ 1 handle (`Router::topchat_pending()`),
//!   `serve()` trong listen.rs lấy đúng handle đó thay vì tạo riêng;
//!   arm đọc `snapshot_diagnostics()` thay cho
//!   `TopchatDiagnostics::default()`.
//! - Arm `"jobs"`: lấy `shared_metrics().runtime_queue_stats()` để
//!   dựng lane listener + pool handler-slots; queue counts được cập nhật
//!   ngay lúc enqueue/dequeue, slot dùng RAII để tự giảm khi task kết thúc.
//!   Cache đọc từ `cache_stats()`; media và thống kê từng job chưa có.
//!   Breakdown pipeline từng lệnh (nhận/queue/route/handler/vẽ/gửi)
//!   được đo riêng: router ghi route/handler/vẽ qua `DispatchTimer` +
//!   `HandlerTimer` + `note_render_ms`, listen.rs ghép với queue/gửi
//!   rồi ghi 1 mẫu qua `record_pipeline`; `/jobs` đọc tổng hợp qua
//!   `pipeline_stats()` (xem `PipelineTiming`).
//! - Các mục còn lại của `/stats` cũng đã có nguồn thật (không còn
//!   hardcode rỗng trong `build_stats_snapshot`):
//!   `record_handler_latency` — router (`HandlerTimer` trước
//!   `match cmd`); `record_message_delivery_age` — listen.rs (tuổi
//!   tin lúc qua dedup); `record_api_call` — listen.rs (đường gửi);
//!   `record_sdk_phase` — main.rs (login) + listen.rs (mở WS);
//!   `record_event_loop_lag` — sampler nền trong listen.rs;
//!   `record_cache_stats` — listen.rs (tick flush cache 30s).
//!   `ai_requests` đếm mỗi lần gọi OpenAI Moderations (anti-nude,
//!   listen.rs ghi qua `record_ai_request`); JS không tăng bộ đếm này
//!   nên bản JS luôn 0 — không có lệnh chat AI riêng.
//! - Lệnh lỗi: listen không phân biệt được lệnh lỗi vì
//!   `handle_command` trả `Reply`, không trả lỗi — listen ghi
//!   `record_command` cho MỌI lệnh có prefix. Router chỉ gọi thêm
//!   `record_error()` khi biết chắc lệnh lỗi (KHÔNG gọi
//!   `record_command_error` — sẽ đếm trùng lệnh).
//!
//! Tên `Metrics` ở đây là `commands::metrics::Metrics` (bộ đếm
//! sống trong bộ nhớ), khác `store::Metrics` (bộ đệm đếm ghi
//! Supabase). Khi router dùng cả hai thì import một bên bằng tên
//! đầy đủ, đừng `use` cả hai cùng lúc.

use crate::syscmds::{
    build_ranking, vietnam_date_key_from_unix, vietnam_date_key_now, vietnam_day_start_ms,
    CacheStat, CmdLatency, DayStats, EventLoopStat, LatencyStat, StatsSnapshot, TopchatCounts,
    TopchatDiagnostics, TopchatHistory, TopchatMember, TopchatState,
};
use store::{ThreadData, ThreadStore};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

/// Listener bounded queue/handler limits shared with `/jobs` telemetry.
pub const RUNTIME_COMMAND_SLOTS: usize = 64;
pub const RUNTIME_THREAD_QUEUE_CAPACITY: usize = 128;
pub const RUNTIME_PLAIN_QUEUE_CAPACITY: usize = 64;

/// Instance `Metrics` dùng chung cả tiến trình (bot chỉ có 1 tiến trình):
/// listen.rs ghi số liệu vào đây, arm `"stats"` của router đọc từ đây.
/// Router KHÔNG tạo `Metrics` riêng — 2 instance sẽ tách số liệu làm đôi
/// (lệnh listen ghi một nơi, `/stats` đọc một nơi khác).
/// (Wave 2 đã nối `TopchatPending` thành field của `Router` và đưa handle
/// dùng chung cho listen — `Metrics` vẫn giữ nguyên các method
/// `record_*`.)
pub fn shared_metrics() -> &'static Metrics {
    static SHARED_METRICS: LazyLock<Metrics> = LazyLock::new(Metrics::new);
    &SHARED_METRICS
}

/// Số mẫu độ trễ giữ lại cho mỗi lệnh (đủ tính P95, không phình RAM).
const MAX_SAMPLES_PER_COMMAND: usize = 200;
/// Số mẫu độ trễ giữ lại cho toàn bộ lệnh.
const MAX_GLOBAL_SAMPLES: usize = 1000;
/// Số breakdown pipeline đầy đủ giữ lại cho `/jobs` (lệnh gần nhất).
const MAX_PIPELINE_RECENT: usize = 50;
/// Số lệnh tối đa trong bảng top của `/stats`.
const TOP_COMMANDS_LIMIT: usize = 10;
/// Số mẫu độ trễ vòng lặp giữ lại (sampler 100ms -> ~60 giây gần nhất).
const MAX_EVENT_LOOP_SAMPLES: usize = 600;

/// Breakdown thời gian 1 lần chạy lệnh, theo 6 chặng pipeline
/// (đơn vị ms nguyên — đủ chính xác cho log/aggregate, không cần
/// float). Các chặng lồng nhau: `render_ms` đã gồm trong
/// `handler_ms`; `route_ms + handler_ms + send_ms + queue_ms`
/// ≈ `total_ms` (chênh lệch là thời gian chờ ACK/tag...).
/// `upload_ms = 0` khi không đo tách được: upload file + POST send
/// nằm chung trong 1 call upstream `send_message_options` (Zalo-RS)
/// nên `send_ms` đã gồm cả upload (xem ghi chú ở
/// `zalo::client::send_media_file_track`); chỉ đường
/// voice mới có upload tách riêng (`uploadVoice` rồi `sendVoice`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PipelineTiming {
    /// Tuổi tin lúc bot nhận (`now - data.ts`, 0 = không rõ).
    pub recv_ms: u64,
    /// Chờ trong hàng đợi worker nhóm (dequeued - received).
    pub queue_ms: u64,
    /// Route/dispatch trong router: cổng vào (config + store +
    /// chốt bot + spam + cooldown) — `DispatchTimer::gate_ms`.
    pub route_ms: u64,
    /// Chỉ phần chạy handler (`HandlerTimer`, từ `match cmd`).
    pub handler_ms: u64,
    /// Tổng thời gian vẽ Canvas trong lệnh (cộng dồn qua
    /// `RENDER_CLOCK_MS` — đã gồm trong handler_ms). Là wall time
    /// để có file thẻ (cache hit ≈ 0ms — đúng bản chất "lệnh không
    /// phải trả chi phí vẽ").
    pub render_ms: u64,
    /// Upload file tách riêng (chỉ voice; 0 = không tách được).
    pub upload_ms: u64,
    /// Gửi qua API Zalo (text: 1 POST; card/voice: gồm cả upload
    /// trong cùng call upstream — trừ voice đã tách ở trên).
    pub send_ms: u64,
    /// Nhận tin → tin đầu tiên gửi xong (card: chính tin card duy
    /// nhất — ảnh + caption; 0 = không gửi gì — Reply::None).
    /// Trước 2026-12-05 là mốc tin text đi trước card (text-first);
    /// nay card gửi 1 tin nên mốc này = lúc card gửi xong, <1s
    /// KHÔNG còn là mục tiêu cho tin đầu tiên.
    pub first_text_ms: u64,
    /// Nhận tin → gửi xong (tổng toàn pipeline).
    pub total_ms: u64,
}

/// Tổng hợp 1 chặng pipeline cho `/jobs`: TB/P95/gần nhất/số mẫu.
/// Chặng chưa có mẫu thì vắng mặt trong danh sách — `/jobs` in
/// "Chưa có dữ liệu" thay vì số 0 giả.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PipelineStageStat {
    pub stage: &'static str,
    pub avg_ms: f64,
    pub p95_ms: f64,
    pub last_ms: f64,
    pub count: u64,
}

/// 1 breakdown đầy đủ của 1 lệnh gần nhất (cho `/jobs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipelineSample {
    pub command: String,
    pub timing: PipelineTiming,
}

/// Toàn bộ số liệu pipeline cho `/jobs`: tổng hợp từng chặng +
/// breakdown đầy đủ của vài lệnh gần nhất (mới nhất ở cuối).
#[derive(Debug, Clone, Default)]
pub struct PipelineStats {
    pub stages: Vec<PipelineStageStat>,
    pub recent: Vec<PipelineSample>,
}

// Đồng hồ vẽ (render) của lệnh đang chạy — xem `note_render_ms`.
// Task-local để không phải luồn accumulator qua mọi helper render:
// `Router::handle_command_timed` đặt scope quanh toàn bộ
// `handle_command_inner`, các helper render cộng dồn vào đây.
// Ngoài scope (test, đường render không qua lệnh, task con spawn
// riêng — tokio không kế thừa task-local qua `spawn`) thì
// `try_with` lỗi và hàm ghi chú là no-op cho đồng hồ (aggregate
// toàn cục vẫn ghi) — render đó không cộng vào `render_ms` của
// lệnh cha, đã ghi rõ ở `note_render_ms`.
tokio::task_local! {
    pub static RENDER_CLOCK_MS: Arc<AtomicU64>;
}

/// Cộng thời gian vẽ (ms) vào đồng hồ render của lệnh đang chạy
/// (nếu có scope — xem `RENDER_CLOCK_MS`) + ghi mẫu aggregate
/// theo loại thẻ (`render_latencies`). Helper render gọi sau mỗi
/// lần vẽ thật (kể cả cache hit — lúc đó ms ≈ 0, phản ánh đúng
/// wall time lệnh phải trả). Ngoài scope lệnh thì chỉ ghi
/// aggregate, không panic.
pub fn note_render_ms(kind: &str, ms: u64) {
    if ms > 0 {
        let _ = RENDER_CLOCK_MS.try_with(|acc| {
            acc.fetch_add(ms, Ordering::Relaxed);
        });
    }
    shared_metrics().record_render_latency(kind, ms as f64);
}

/// Đọc tổng ms vẽ đã cộng dồn trong scope lệnh hiện tại (0 khi
/// ngoài scope). `DispatchTimer::drop` gọi để điền `render_ms`
/// vào `DispatchTiming` trước khi trả ra cho listen.rs.
pub fn render_clock_ms() -> u64 {
    RENDER_CLOCK_MS
        .try_with(|acc| acc.load(Ordering::Relaxed))
        .unwrap_or(0)
}

/// Tổng hợp độ trễ lệnh: trung bình + gần nhất + số mẫu.
/// (`command_latency_ms` mà task yêu cầu: trung bình/cuối.)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LatencyAggregate {
    pub avg_ms: f64,
    pub last_ms: f64,
    pub count: u64,
}

#[derive(Debug)]
struct MetricsInner {
    command_counts: HashMap<String, u64>,
    total_messages: u64,
    errors: u64,
    music_search: u64,
    music_download: u64,
    ai_requests: u64,
    tts_requests: u64,
    /// Mẫu độ trễ theo từng lệnh (mới nhất ở cuối, cắt ở giới hạn).
    latencies: HashMap<String, VecDeque<f64>>,
    /// Mẫu độ trễ toàn bộ lệnh (mới nhất ở cuối, cắt ở giới hạn).
    all_latencies: VecDeque<f64>,
    /// Mẫu "lệnh → bắt đầu gửi" (first response start) toàn bộ lệnh.
    first_response_start: VecDeque<f64>,
    /// Mẫu "lệnh → bắt đầu gửi" theo từng lệnh.
    first_response_start_by_command: HashMap<String, VecDeque<f64>>,
    /// Mẫu "lệnh → Zalo gửi xong" (first response) toàn bộ lệnh.
    first_response: VecDeque<f64>,
    /// Mẫu "lệnh → Zalo gửi xong" theo từng lệnh (ACK hoặc reply đầu).
    first_response_by_command: HashMap<String, VecDeque<f64>>,
    /// Mẫu thời gian nhận event → gửi xong kết quả cuối cùng theo lệnh;
    /// không bị thay thế bởi ACK sớm.
    final_response_by_command: HashMap<String, VecDeque<f64>>,
    /// Mẫu độ trễ từng chặng listener ("ingest", "dispatch", ...) —
    /// chặng nào chưa từng đo thì vắng mặt (snapshot để trống).
    listener_stages: HashMap<String, VecDeque<f64>>,
    /// Mẫu độ trễ chỉ phần chạy lệnh, theo từng lệnh (khớp JS
    /// `commandExecutionLatencies` — `trackCommandExecutionLatency`).
    handler_latencies: HashMap<String, VecDeque<f64>>,
    /// Mẫu thời gian vẽ Canvas theo loại thẻ ("menu", "jobs",
    /// "stk-category", ...) — helper render ghi qua
    /// `record_render_latency` (xem `note_render_ms`).
    render_latencies: HashMap<String, VecDeque<f64>>,
    /// Breakdown pipeline đầy đủ theo từng lệnh (mới nhất ở cuối,
    /// cắt ở giới hạn) — nguồn cho tổng hợp từng chặng của `/jobs`.
    pipeline_by_command: HashMap<String, VecDeque<PipelineTiming>>,
    /// Breakdown đầy đủ của N lệnh gần nhất (mọi lệnh chung 1 deque,
    /// mới nhất ở cuối) — `/jobs` hiện vài dòng gần nhất.
    pipeline_recent: VecDeque<PipelineSample>,
    /// Mẫu độ trễ từng call API Zalo, theo tên method (khớp JS
    /// `zaloApiLatencies` — `trackZaloApiLatency`).
    api_calls: HashMap<String, VecDeque<f64>>,
    /// Mẫu độ trễ từng giai đoạn SDK Zalo (khớp JS
    /// `zaloSdkPhaseLatencies` — `trackZaloSdkPhaseLatency`).
    sdk_phases: HashMap<String, VecDeque<f64>>,
    /// Mẫu tuổi tin lúc nhận (now - data.ts), toàn cục (khớp JS
    /// `messageDeliveryAgeLatencies`, key "zalo-server-to-bot").
    message_delivery_ages: VecDeque<f64>,
    /// Mẫu độ trễ vòng lặp (timer drift 100ms), toàn cục — để tính
    /// P95/P99 cho `event_loop` (khớp JS `getEventLoopMetrics`).
    event_loop_lags: VecDeque<f64>,
    /// Số liệu cache mới nhất do listen.rs đẩy vào mỗi tick flush
    /// (30s) — snapshot đọc thẳng, không gọi IPC lúc chạy `/stats`.
    caches: Vec<CacheStat>,
    started_at: Instant,
}

impl MetricsInner {
    fn new() -> Self {
        Self {
            command_counts: HashMap::new(),
            total_messages: 0,
            errors: 0,
            music_search: 0,
            music_download: 0,
            ai_requests: 0,
            tts_requests: 0,
            latencies: HashMap::new(),
            all_latencies: VecDeque::new(),
            first_response_start: VecDeque::new(),
            first_response_start_by_command: HashMap::new(),
            first_response: VecDeque::new(),
            first_response_by_command: HashMap::new(),
            final_response_by_command: HashMap::new(),
            listener_stages: HashMap::new(),
            handler_latencies: HashMap::new(),
            render_latencies: HashMap::new(),
            pipeline_by_command: HashMap::new(),
            pipeline_recent: VecDeque::new(),
            api_calls: HashMap::new(),
            sdk_phases: HashMap::new(),
            message_delivery_ages: VecDeque::new(),
            event_loop_lags: VecDeque::new(),
            caches: Vec::new(),
            started_at: Instant::now(),
        }
    }

    fn push_latency(&mut self, name: &str, latency_ms: f64) {
        let per = self.latencies.entry(name.to_string()).or_default();
        per.push_back(latency_ms);
        if per.len() > MAX_SAMPLES_PER_COMMAND {
            per.pop_front();
        }
        self.all_latencies.push_back(latency_ms);
        if self.all_latencies.len() > MAX_GLOBAL_SAMPLES {
            self.all_latencies.pop_front();
        }
    }

    /// Đẩy 1 mẫu vào deque toàn cục (cắt ở giới hạn) + deque theo lệnh.
    fn push_named_sample(
        global: &mut VecDeque<f64>,
        per_command: &mut HashMap<String, VecDeque<f64>>,
        name: &str,
        latency_ms: f64,
    ) {
        let per = per_command.entry(name.to_string()).or_default();
        per.push_back(latency_ms);
        if per.len() > MAX_SAMPLES_PER_COMMAND {
            per.pop_front();
        }
        global.push_back(latency_ms);
        if global.len() > MAX_GLOBAL_SAMPLES {
            global.pop_front();
        }
    }

    /// Đẩy 1 mẫu vào deque của 1 chặng listener (cắt ở giới hạn).
    fn push_stage_sample(
        stages: &mut HashMap<String, VecDeque<f64>>,
        name: &str,
        latency_ms: f64,
    ) {
        let samples = stages.entry(name.to_string()).or_default();
        samples.push_back(latency_ms);
        if samples.len() > MAX_GLOBAL_SAMPLES {
            samples.pop_front();
        }
    }
}

/// Bộ đếm lệnh + độ trễ sống trong bộ nhớ của tiến trình.
///
/// An toàn gọi từ nhiều handler đồng thời (`Mutex` trong, khóa chỉ
/// giữ trong lúc cộng số — không `await` bên trong nên không nghẽn).
#[derive(Debug)]
pub struct Metrics {
    inner: Mutex<MetricsInner>,
    runtime_active_slots: AtomicU64,
    runtime_command_pending_jobs: AtomicU64,
    runtime_plain_pending_jobs: AtomicU64,
    runtime_group_workers: AtomicU64,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MetricsInner::new()),
            runtime_active_slots: AtomicU64::new(0),
            runtime_command_pending_jobs: AtomicU64::new(0),
            runtime_plain_pending_jobs: AtomicU64::new(0),
            runtime_group_workers: AtomicU64::new(0),
        }
    }

    /// Ghi nhận một lần chạy lệnh thành công (hoặc không lỗi phân biệt).
    /// `latency_ms` là thời gian xử lý lệnh (đo từ lúc router nhận lệnh
    /// tới lúc có Reply). Tên rỗng đếm dưới `"unknown"`.
    pub fn record_command(&self, name: &str, latency_ms: f64) {
        let name = if name.is_empty() { "unknown" } else { name };
        let mut inner = self.inner.lock().unwrap();
        *inner.command_counts.entry(name.to_string()).or_insert(0) += 1;
        inner.push_latency(name, latency_ms);
    }

    /// Ghi nhận một lần chạy lệnh LỖI: vừa đếm lệnh vừa đếm lỗi
    /// (cho `DayStats.errors` của `/stats`).
    pub fn record_command_error(&self, name: &str, latency_ms: f64) {
        self.record_command(name, latency_ms);
        self.record_error();
    }

    /// Queue/slot runtime của listener — các bộ đếm atomic, không khóa
    /// Mutex số liệu chung nên ingest/dispatch không phải chờ /jobs.
    pub fn runtime_command_job_enqueued(&self) {
        self.runtime_command_pending_jobs.fetch_add(1, Ordering::Relaxed);
    }

    pub fn runtime_command_job_dequeued(&self) {
        let _ = self.runtime_command_pending_jobs.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_sub(1)),
        );
    }

    pub fn runtime_plain_job_enqueued(&self) {
        self.runtime_plain_pending_jobs.fetch_add(1, Ordering::Relaxed);
    }

    pub fn runtime_plain_job_dequeued(&self) {
        let _ = self.runtime_plain_pending_jobs.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_sub(1)),
        );
    }

    pub fn runtime_slot_acquired(&self) {
        self.runtime_active_slots.fetch_add(1, Ordering::Relaxed);
    }

    pub fn runtime_slot_released(&self) {
        let _ = self.runtime_active_slots.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_sub(1)),
        );
    }

    pub fn runtime_group_worker_started(&self) {
        self.runtime_group_workers.fetch_add(1, Ordering::Relaxed);
    }

    pub fn runtime_group_worker_stopped(&self) {
        let _ = self.runtime_group_workers.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.saturating_sub(1)),
        );
    }

    /// Read `(active_slots, command_pending, plain_pending, group_workers)`.
    /// Command and FIFO plain/game queues are reported separately so /jobs
    /// can identify which ingress path is building backlog.
    pub fn runtime_queue_stats(&self) -> (u64, u64, u64, u64) {
        (
            self.runtime_active_slots.load(Ordering::Relaxed),
            self.runtime_command_pending_jobs.load(Ordering::Relaxed),
            self.runtime_plain_pending_jobs.load(Ordering::Relaxed),
            self.runtime_group_workers.load(Ordering::Relaxed),
        )
    }

    /// Ghi nhận một lỗi (không gắn với lệnh cụ thể).
    pub fn record_error(&self) {
        self.inner.lock().unwrap().errors += 1;
    }

    /// Ghi nhận một tin nhắn đã qua dedup (router/listen gọi 1 lần
    /// cho mỗi event tin nhắn — xem TÍCH HỢP ở đầu file).
    pub fn record_message(&self) {
        self.inner.lock().unwrap().total_messages += 1;
    }

    /// Ghi nhận một lần tìm nhạc (cho `DayStats.music_search`).
    pub fn record_music_search(&self) {
        self.inner.lock().unwrap().music_search += 1;
    }

    /// Ghi nhận một lần tải nhạc (cho `DayStats.music_download`).
    pub fn record_music_download(&self) {
        self.inner.lock().unwrap().music_download += 1;
    }

    /// Ghi nhận một lần gọi AI (cho `DayStats.ai_requests`).
    pub fn record_ai_request(&self) {
        self.inner.lock().unwrap().ai_requests += 1;
    }

    /// Ghi nhận một lần TTS (cho `DayStats.tts_requests`).
    pub fn record_tts_request(&self) {
        self.inner.lock().unwrap().tts_requests += 1;
    }

    /// Ghi nhận "lệnh → bắt đầu gửi" (first response start): từ lúc
    /// nhận event tới lúc bắt đầu gửi reply đầu tiên. Tên rỗng đếm
    /// dưới `"unknown"` (như `record_command`).
    pub fn record_first_response_start(&self, name: &str, latency_ms: f64) {
        let name = if name.is_empty() { "unknown" } else { name };
        let mut inner = self.inner.lock().unwrap();
        // Rã guard thành các borrow rời rạc của từng field — 2x `&mut
        // inner.<field>` trực tiếp sẽ lỗi E0499 vì đi qua DerefMut của
        // MutexGuard (borrow checker không tách được).
        let MetricsInner {
            first_response_start,
            first_response_start_by_command,
            ..
        } = &mut *inner;
        MetricsInner::push_named_sample(
            first_response_start,
            first_response_start_by_command,
            name,
            latency_ms,
        );
    }

    /// Ghi nhận "lệnh → Zalo gửi xong" (first response): từ lúc nhận
    /// event tới lúc gửi xong reply đầu tiên.
    pub fn record_first_response(&self, name: &str, latency_ms: f64) {
        let name = if name.is_empty() { "unknown" } else { name };
        let mut inner = self.inner.lock().unwrap();
        let MetricsInner {
            first_response,
            first_response_by_command,
            ..
        } = &mut *inner;
        MetricsInner::push_named_sample(
            first_response,
            first_response_by_command,
            name,
            latency_ms,
        );
    }

    /// Ghi nhận độ trễ tới khi Zalo gửi xong KẾT QUẢ CUỐI của lệnh.
    /// Khác first-response: ACK trung gian không kết thúc mẫu này.
    pub fn record_final_response(&self, name: &str, latency_ms: f64) {
        if !latency_ms.is_finite() || latency_ms < 0.0 {
            return;
        }
        let name = if name.is_empty() { "unknown" } else { name };
        let mut inner = self.inner.lock().unwrap();
        MetricsInner::push_stage_sample(
            &mut inner.final_response_by_command,
            name,
            latency_ms,
        );
    }

    /// Ghi nhận độ trễ 1 chặng listener (vd `"ingest"` — nhận event →
    /// parse/dedup/cache → đưa vào worker; `"dispatch"` — event tới →
    /// worker bắt đầu chạy lệnh, gồm thời gian chờ trong hàng đợi).
    /// Chặng chưa từng đo thì vắng mặt trong snapshot (in "Chưa đủ
    /// dữ liệu" như JS).
    pub fn record_listener_stage(&self, name: &str, latency_ms: f64) {
        if name.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        MetricsInner::push_stage_sample(&mut inner.listener_stages, name, latency_ms);
    }

    /// Ghi nhận độ trễ chỉ phần chạy lệnh (handler) của 1 lệnh — khớp
    /// JS `trackCommandExecutionLatency` (dispatcher đo quanh `run()`):
    /// KHÔNG gồm chốt bật/tắt, cooldown, đọc store ở đầu router hay
    /// thời gian gửi reply. Router ghi qua guard `HandlerTimer` đặt
    /// ngay trước `match cmd` trong `handle_command_inner`.
    pub fn record_handler_latency(&self, name: &str, latency_ms: f64) {
        if name.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        MetricsInner::push_stage_sample(&mut inner.handler_latencies, name, latency_ms);
    }

    /// Ghi nhận 1 lần vẽ Canvas (loại thẻ + ms) — helper render gọi
    /// sau mỗi lần vẽ thật qua `note_render_ms`. Dùng cho tổng hợp
    /// "vẽ theo loại thẻ" (hiện chưa có mặt riêng trên `/jobs`;
    /// `render_ms` của từng lệnh đã nằm trong pipeline).
    pub fn record_render_latency(&self, kind: &str, latency_ms: f64) {
        if kind.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        MetricsInner::push_stage_sample(&mut inner.render_latencies, kind, latency_ms);
    }

    /// Ghi nhận 1 breakdown pipeline đầy đủ của 1 lần chạy lệnh
    /// (listen.rs gọi sau khi `send_reply` xong — lúc đó mới đủ cả
    /// 6 chặng: nhận/queue/route/handler/vẽ/gửi). 1 lần khóa Mutex,
    /// không `await` bên trong — không nghẽn đường trả lời.
    pub fn record_pipeline(&self, name: &str, timing: PipelineTiming) {
        let name = if name.is_empty() { "unknown" } else { name };
        let mut inner = self.inner.lock().unwrap();
        let per = inner
            .pipeline_by_command
            .entry(name.to_string())
            .or_default();
        per.push_back(timing);
        if per.len() > MAX_SAMPLES_PER_COMMAND {
            per.pop_front();
        }
        inner.pipeline_recent.push_back(PipelineSample {
            command: name.to_string(),
            timing,
        });
        if inner.pipeline_recent.len() > MAX_PIPELINE_RECENT {
            inner.pipeline_recent.pop_front();
        }
    }

    /// Tổng hợp từng chặng pipeline cho `/jobs`: TB/P95/gần nhất/
    /// số mẫu, theo đúng 6 chặng nhận → queue → route → handler →
    /// vẽ → gửi (+ tổng). Chặng chưa có mẫu thì vắng mặt (không bịa
    /// 0). `recv`/`upload` bỏ mẫu 0 (0 = "không rõ/không tách được",
    /// không phải 0ms thật); các chặng còn lại tính mọi mẫu.
    pub fn pipeline_stats(&self) -> PipelineStats {
        let inner = self.inner.lock().unwrap();
        let stage_of = |f: fn(&PipelineTiming) -> u64, skip_zero: bool| -> Vec<f64> {
            inner
                .pipeline_by_command
                .values()
                .flat_map(|samples| samples.iter().map(move |t| f(t) as f64))
                .filter(|v| !skip_zero || *v > 0.0)
                .collect()
        };
        let stat = |stage: &'static str,
                    values: Vec<f64>,
                    last_ms: f64|
         -> Option<PipelineStageStat> {
            if values.is_empty() {
                return None;
            }
            let mut sorted = values.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let n = sorted.len() as f64;
            let sum: f64 = sorted.iter().sum();
            Some(PipelineStageStat {
                stage,
                avg_ms: sum / n,
                p95_ms: percentile_sorted(&sorted, 95.0),
                last_ms,
                count: sorted.len() as u64,
            })
        };
        // `last_ms` lấy từ mẫu mới nhất toàn cục (`pipeline_recent`,
        // có thứ tự ghi) — không lấy từ `pipeline_by_command` vì
        // duyệt HashMap không giữ thứ tự thời gian.
        let last_of = |f: fn(&PipelineTiming) -> u64| -> f64 {
            inner
                .pipeline_recent
                .back()
                .map(|s| f(&s.timing) as f64)
                .unwrap_or(0.0)
        };
        let stages = [
            stat("recv", stage_of(|t| t.recv_ms, true), last_of(|t| t.recv_ms)),
            stat("queue", stage_of(|t| t.queue_ms, false), last_of(|t| t.queue_ms)),
            stat("route", stage_of(|t| t.route_ms, false), last_of(|t| t.route_ms)),
            stat(
                "handler",
                stage_of(|t| t.handler_ms, false),
                last_of(|t| t.handler_ms),
            ),
            stat(
                "render",
                stage_of(|t| t.render_ms, false),
                last_of(|t| t.render_ms),
            ),
            stat(
                "upload",
                stage_of(|t| t.upload_ms, true),
                last_of(|t| t.upload_ms),
            ),
            stat("send", stage_of(|t| t.send_ms, false), last_of(|t| t.send_ms)),
            stat("total", stage_of(|t| t.total_ms, false), last_of(|t| t.total_ms)),
        ]
        .into_iter()
        .flatten()
        .collect();
        PipelineStats {
            stages,
            recent: inner.pipeline_recent.iter().rev().take(5).cloned().collect(),
        }
    }

    /// Ghi nhận độ trễ 1 call API Zalo (`method` như `"sendMessage"`,
    /// `"sendFileOriginal"`, `"addReaction"` — khớp JS
    /// `trackZaloApiLatency`). listen.rs đo quanh từng call ở đường
    /// gửi (`send_reply`/`send_voice_file`/`fire_reaction`).
    pub fn record_api_call(&self, method: &str, latency_ms: f64) {
        if method.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        MetricsInner::push_stage_sample(&mut inner.api_calls, method, latency_ms);
    }

    /// Ghi nhận độ trễ 1 giai đoạn SDK Zalo (`phase` như
    /// `"login_cookie"`, `"login_qr"`, `"ws_listen"` — khớp JS
    /// `trackZaloSdkPhaseLatency`). Chỉ các giai đoạn vòng đời mà bot
    /// tự điều khiển mới đo được (zalo-rs không có hook
    /// `onRequestTiming` như SDK JS).
    pub fn record_sdk_phase(&self, phase: &str, latency_ms: f64) {
        if phase.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        MetricsInner::push_stage_sample(&mut inner.sdk_phases, phase, latency_ms);
    }

    /// Ghi nhận tuổi của 1 tin lúc bot nhận (`now - data.ts`, ms) —
    /// khớp JS `trackIncomingMessage` (key `"zalo-server-to-bot"`).
    /// Tuổi âm quá 60s hoặc quá 24h thì bỏ (tin replay/cũ, sai đồng
    /// hồ — như cửa sổ của JS); tuổi âm trong 60s thì kẹp về 0.
    pub fn record_message_delivery_age(&self, age_ms: f64) {
        if !age_ms.is_finite() || age_ms < -60_000.0 || age_ms > 24.0 * 60.0 * 60.0 * 1000.0 {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        inner.message_delivery_ages.push_back(age_ms.max(0.0));
        if inner.message_delivery_ages.len() > MAX_GLOBAL_SAMPLES {
            inner.message_delivery_ages.pop_front();
        }
    }

    /// Ghi nhận 1 mẫu độ trễ vòng lặp (timer drift, ms) — sampler nền
    /// trong listen.rs đo mỗi 100ms. Giữ tối đa 60 giây gần nhất.
    pub fn record_event_loop_lag(&self, lag_ms: f64) {
        if !lag_ms.is_finite() || lag_ms < 0.0 {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        inner.event_loop_lags.push_back(lag_ms);
        if inner.event_loop_lags.len() > MAX_EVENT_LOOP_SAMPLES {
            inner.event_loop_lags.pop_front();
        }
    }

    /// Ghi số liệu cache mới nhất (listen.rs đẩy vào mỗi tick flush
    /// cache 30s từ `MessageCacheClient::stats()`). Ghi đè toàn bộ —
    /// snapshot luôn đọc bản mới nhất.
    pub fn record_cache_stats(&self, caches: Vec<CacheStat>) {
        self.inner.lock().unwrap().caches = caches;
    }

    /// Đọc số liệu cache mới nhất đã ghi — dùng cho `/jobs` (thẻ cache
    /// hiển thị số entry thật thay vì "Cache chưa có dữ liệu.").
    /// Chưa có tick nào (bot mới khởi động) thì trả rỗng — `/jobs` in
    /// đúng dòng "Cache chưa có dữ liệu." như JS khi chưa có số liệu.
    pub fn cache_stats(&self) -> Vec<CacheStat> {
        self.inner.lock().unwrap().caches.clone()
    }

    /// Tổng hợp độ trễ toàn bộ lệnh: trung bình + gần nhất + số mẫu.
    pub fn command_latency_ms(&self) -> LatencyAggregate {
        let inner = self.inner.lock().unwrap();
        let n = inner.all_latencies.len() as u64;
        if n == 0 {
            return LatencyAggregate::default();
        }
        let sum: f64 = inner.all_latencies.iter().sum();
        LatencyAggregate {
            avg_ms: sum / n as f64,
            last_ms: *inner.all_latencies.back().unwrap_or(&0.0),
            count: n,
        }
    }

    /// Ảnh chụp bảng đếm lệnh (tên -> số lần).
    pub fn command_counts(&self) -> HashMap<String, u64> {
        self.inner.lock().unwrap().command_counts.clone()
    }

    /// Tổng số tin nhắn đã ghi nhận.
    pub fn total_messages(&self) -> u64 {
        self.inner.lock().unwrap().total_messages
    }

    /// Tổng số lệnh đã chạy (tổng bảng đếm).
    pub fn total_commands(&self) -> u64 {
        self.inner.lock().unwrap().command_counts.values().sum()
    }

    /// Thời điểm bộ đếm khởi tạo (để tính uptime).
    pub fn started_at(&self) -> Instant {
        self.inner.lock().unwrap().started_at
    }

    /// Số phút bot đã chạy (từ lúc `Metrics::new`).
    pub fn uptime_minutes(&self) -> u64 {
        self.inner.lock().unwrap().started_at.elapsed().as_secs() / 60
    }

    /// Dựng `StatsSnapshot` cho `/stats` từ bộ đếm hiện tại.
    pub fn snapshot_stats(&self) -> StatsSnapshot {
        build_stats_snapshot(self)
    }
}

/// Phân vị nearest-rank trên mẫu đã sắp xếp tăng dần.
/// `p` trong [0, 100]; mẫu rỗng -> 0.0.
fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (p / 100.0 * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

/// Tổng hợp P50/P95/TB từ mẫu độ trễ. Rỗng -> None (để `stats`
/// in "Chưa có dữ liệu" như JS).
fn latency_stat(samples: &VecDeque<f64>) -> Option<LatencyStat> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted: Vec<f64> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = sorted.len() as f64;
    let sum: f64 = sorted.iter().sum();
    Some(LatencyStat {
        p50_ms: percentile_sorted(&sorted, 50.0),
        p95_ms: percentile_sorted(&sorted, 95.0),
        avg_ms: sum / n,
        last_ms: samples.back().copied(),
        count: Some(samples.len() as u64),
    })
}

fn cmd_latency(command: &str, samples: &VecDeque<f64>) -> CmdLatency {
    let mut sorted: Vec<f64> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = sorted.len() as f64;
    let sum: f64 = sorted.iter().sum();
    CmdLatency {
        command: command.to_string(),
        p95_ms: percentile_sorted(&sorted, 95.0),
        avg_ms: if n > 0.0 { sum / n } else { 0.0 },
    }
}

/// Độ trễ theo từng lệnh/chặng, xếp theo P95 giảm dần (top 10).
fn cmd_latency_list(samples_by_name: &HashMap<String, VecDeque<f64>>) -> Vec<CmdLatency> {
    let mut items: Vec<CmdLatency> = samples_by_name
        .iter()
        .map(|(name, samples)| cmd_latency(name, samples))
        .collect();
    items.sort_by(|a, b| {
        b.p95_ms
            .partial_cmp(&a.p95_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.command.cmp(&b.command))
    });
    items.truncate(TOP_COMMANDS_LIMIT);
    items
}

/// P95/P99 độ trễ vòng lặp từ mẫu timer drift. Rỗng -> None (để
/// `stats` in "Chưa có mẫu event-loop" như JS).
fn event_loop_stat(samples: &VecDeque<f64>) -> Option<EventLoopStat> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted: Vec<f64> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(EventLoopStat {
        p95_ms: percentile_sorted(&sorted, 95.0),
        p99_ms: percentile_sorted(&sorted, 99.0),
    })
}

/// Dựng `StatsSnapshot` cho `/stats` từ bộ đếm `Metrics`.
///
/// - `daily.commands` = tổng số lệnh đã chạy; `daily.day` = hôm nay
///   theo giờ VN (khớp `vietnamDateKey` của JS).
/// - `top_commands`: top 10 lệnh chạy nhiều nhất (giảm dần).
/// - `latency`: P50/P95/TB toàn bộ lệnh; `slow_commands`: từng lệnh
///   theo P95 giảm dần (top 10).
/// - `first_response` / `first_response_start`: P50/P95/TB toàn bộ lệnh
///   (None khi chưa có mẫu — `build_stats_text` in "Chưa có dữ liệu");
///   `first_response_by_command` / `first_response_start_by_command`:
///   từng lệnh theo P95 giảm dần.
/// - `listener_stages`: từng chặng listener đã đo (`ingest`,
///   `dispatch`, ...) theo P95 giảm dần.
/// - `slow_handlers`: từng lệnh theo P95 giảm dần — chỉ phần chạy
///   lệnh (router ghi qua `record_handler_latency`).
/// - `message_delivery_age`: P50/P95/TB tuổi tin lúc nhận (listen
///   ghi qua `record_message_delivery_age`).
/// - `api_calls` / `sdk_phases`: từng method/giai đoạn Zalo theo P95
///   giảm dần (listen/main ghi qua `record_api_call` /
///   `record_sdk_phase`).
/// - `event_loop`: P95/P99 timer drift tokio (sampler nền ghi qua
///   `record_event_loop_lag`).
/// - `caches`: số liệu cache mới nhất (listen đẩy qua
///   `record_cache_stats` mỗi 30s).
pub fn build_stats_snapshot(metrics: &Metrics) -> StatsSnapshot {
    let inner = metrics.inner.lock().unwrap();
    let top_commands = {
        let mut items: Vec<(String, u64)> = inner
            .command_counts
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items.truncate(TOP_COMMANDS_LIMIT);
        items
    };
    let latency = latency_stat(&inner.all_latencies);
    let slow_commands = cmd_latency_list(&inner.latencies);
    let first_response = latency_stat(&inner.first_response);
    let first_response_start = latency_stat(&inner.first_response_start);
    let first_response_by_command = cmd_latency_list(&inner.first_response_by_command);
    let first_response_start_by_command =
        cmd_latency_list(&inner.first_response_start_by_command);
    let final_response_by_command = cmd_latency_list(&inner.final_response_by_command);
    let listener_stages = cmd_latency_list(&inner.listener_stages);
    let slow_handlers = cmd_latency_list(&inner.handler_latencies);
    let api_calls = cmd_latency_list(&inner.api_calls);
    let sdk_phases = cmd_latency_list(&inner.sdk_phases);
    let message_delivery_age = latency_stat(&inner.message_delivery_ages);
    let event_loop = event_loop_stat(&inner.event_loop_lags);
    StatsSnapshot {
        daily: DayStats {
            day: vietnam_date_key_now(),
            commands: inner.command_counts.values().sum(),
            errors: inner.errors,
            music_search: inner.music_search,
            music_download: inner.music_download,
            ai_requests: inner.ai_requests,
            tts_requests: inner.tts_requests,
        },
        caches: inner.caches.clone(),
        top_commands,
        latency,
        slow_commands,
        slow_handlers,
        first_response,
        first_response_start,
        message_delivery_age,
        listener_stages,
        api_calls,
        first_response_start_by_command,
        first_response_by_command,
        final_response_by_command,
        sdk_phases,
        event_loop,
        uptime_minutes: inner.started_at.elapsed().as_secs() / 60,
    }
}

// ---------------------------------------------------------------------------
// Topchat: đếm thuần (dùng trong listen.rs + flush) và builder TopchatState
// ---------------------------------------------------------------------------

/// Sang ngày mới thì reset bảng đếm (port `resetDailyFields` của JS:
/// `thread.topchatDate !== dateKey` -> date = ngày mới, counts = {},
/// history reset về chưa quét, seen-ids xóa hết).
/// Không làm gì khi đã đúng ngày.
pub fn rollover_counts(data: &mut ThreadData, today: &str) {
    if data.topchat_date.as_deref() != Some(today) {
        data.topchat_date = Some(today.to_string());
        data.topchat_counts = Some(HashMap::new());
        data.topchat_history_date = None;
        data.topchat_history_complete = Some(false);
        data.topchat_history_version = Some(0);
        data.topchat_history_pages = Some(0);
        data.topchat_history_reason = Some(String::new());
        data.topchat_seen_message_ids = Some(Vec::new());
    }
}

/// Tăng đếm cho một người gửi trong ngày `today` (rollover trước
/// nếu đã sang ngày mới). Dùng trong listen.rs cho mỗi tin nhắn
/// nhóm đã qua dedup.
pub fn increment_topchat_count(data: &mut ThreadData, uid: &str, today: &str) {
    rollover_counts(data, today);
    let counts = data.topchat_counts.get_or_insert_with(HashMap::new);
    *counts.entry(uid.to_string()).or_insert(0) += 1;
}

/// Gộp các delta đếm (từ `TopchatPending` sau 1 đợt flush) vào
/// `ThreadData`: reset nếu ngày lưu khác `date` rồi cộng dồn.
/// Delta rỗng -> chỉ rollover, không đổi gì thêm.
pub fn merge_topchat_counts(
    data: &mut ThreadData,
    date: &str,
    deltas: &HashMap<String, u64>,
) {
    rollover_counts(data, date);
    let counts = data.topchat_counts.get_or_insert_with(HashMap::new);
    for (uid, delta) in deltas {
        *counts.entry(uid.clone()).or_insert(0) += *delta;
    }
}

/// Dựng `TopchatState` cho `/topchat` từ `ThreadData` của nhóm.
///
/// Khớp `readDailyCounts` của JS: ngày lưu khác hôm nay (giờ VN)
/// thì trả bảng rỗng (không lấy đếm hôm qua sang hôm nay).
/// Tên/avatar thành viên để rỗng — router điền sau (xem TÍCH HỢP
/// ở đầu file); `build_ranking` hiển thị "Thành viên" khi tên rỗng.
/// `history` đọc từ các field `topchat_history_*` đã persist trong
/// `ThreadData` (pipeline backfill ghi — xem `apply_history_mark`);
/// `diagnostics` để mặc định, router ghi đè bằng chẩn đoán realtime
/// từ `TopchatPending::snapshot_diagnostics`.
pub fn build_topchat_state(data: &ThreadData) -> TopchatState {
    build_topchat_state_with(
        data,
        topchat_history_from_data(data),
        TopchatDiagnostics::default(),
    )
}

/// Như `build_topchat_state` nhưng nhận sẵn `history`/`diagnostics`
/// (router truyền khi pipeline đồng bộ lịch sử / listener có số liệu).
pub fn build_topchat_state_with(
    data: &ThreadData,
    history: TopchatHistory,
    diagnostics: TopchatDiagnostics,
) -> TopchatState {
    let today = vietnam_date_key_now();
    let counts: TopchatCounts = match data.topchat_date.as_deref() {
        Some(d) if d == today => data
            .topchat_counts
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|(uid, count)| {
                (
                    uid.clone(),
                    TopchatMember {
                        uid,
                        name: String::new(),
                        avatar: String::new(),
                        count,
                    },
                )
            })
            .collect(),
        _ => HashMap::new(),
    };
    TopchatState {
        counts,
        counts_date: today,
        history,
        diagnostics,
    }
}

// ---------------------------------------------------------------------------
// Topchat: backfill lịch sử từ 00:00 (port core/topchat/wsBackfill.js +
// plugins/events/topchatCounter.js::markHistoryCoverage /
// recordHistoryMessages)
// ---------------------------------------------------------------------------

/// Phiên bản trạng thái quét lịch sử — JS ghi `topchatHistoryVersion = 2`
/// khi đánh dấu coverage (`markHistoryCoverage`); nhãn "đã quét đủ" trong
/// `emptyRankingMessage` cũng yêu cầu version == 2.
pub const TOPCHAT_HISTORY_VERSION: u32 = 2;

/// Số tin tối đa trong 1 trang lịch sử `old_messages` — JS
/// `HISTORY_PAGE_SIZE = 50` (`core/topchat/wsBackfill.js`).
pub const TOPCHAT_HISTORY_PAGE_SIZE: usize = 50;

/// Số trang lịch sử tối đa cho 1 đợt đồng bộ — JS `DEFAULT_MAX_PAGES =
/// 120` (env `JT_TOPCHAT_MAX_HISTORY_PAGES`, kẹp 1..=500).
pub const TOPCHAT_DEFAULT_MAX_HISTORY_PAGES: u64 = 120;

/// Số ID tin đã đếm tối đa lưu trong `ThreadData` — JS
/// `MAX_STORED_IDS = 10000` (chỉ giữ 10k id mới nhất).
pub const MAX_TOPCHAT_SEEN_IDS: usize = 10_000;

/// Kết quả đánh dấu coverage của 1 nhóm sau khi xử lý xong 1 trang
/// lịch sử — dữ liệu ghi vào `ThreadData` qua `apply_history_mark`
/// (port `markHistoryCoverage` của JS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopchatHistoryMark {
    /// Ngày VN (`YYYY-MM-DD`) mà đợt quét này phủ.
    pub date: String,
    /// true khi trang cuối chứng minh đã quét đủ tới 00:00
    /// (`day-boundary-reached`) hoặc server hết lịch sử
    /// (`history-exhausted`) — xem `is_history_coverage_complete`.
    pub complete: bool,
    /// Luôn `TOPCHAT_HISTORY_VERSION` (2).
    pub version: u32,
    /// Số trang đã xử lý tính tới trang này (cộng dồn trong đợt).
    pub pages: u64,
    /// Lý do dừng của trang cuối (`inspect_history_page`):
    /// `"day-boundary-reached"`, `"history-exhausted"`,
    /// `"empty-page"`, `"missing-timestamps"`, `"page-limit"`,
    /// `"missing-cursor"`, `"cursor-duplicate"`, `"request-error"`,
    /// `"response-timeout"`.
    pub reason: String,
}

/// Đọc trạng thái quét lịch sử từ `ThreadData` thành `TopchatHistory`
/// cho `/topchat` (nhãn lịch sử trong `syscmds::topchat_history_label`).
/// Field vắng mặt -> mặc định "chưa quét" (date "", complete false,
/// version 0, reason "") — đúng như dữ liệu cũ chưa từng chạy backfill.
pub fn topchat_history_from_data(data: &ThreadData) -> TopchatHistory {
    TopchatHistory {
        date: data.topchat_history_date.clone().unwrap_or_default(),
        complete: data.topchat_history_complete.unwrap_or(false),
        version: data.topchat_history_version.unwrap_or(0),
        reason: data.topchat_history_reason.clone().unwrap_or_default(),
    }
}

/// Ghi 1 dấu coverage vào `ThreadData` — port `markHistoryCoverage`
/// của JS (flush pending trước rồi mới ghi — ở Rust, flush gộp
/// `flush_topchat_to_store` gọi hàm này trong cùng lần ghi nên đếm +
/// dấu coverage đi chung 1 `set_data`, không bị ghi đè lẫn nhau).
///
/// - Nhóm đã `complete=true` đúng ngày thì GIỮ NGUYÊN: một trang sau
///   (vd trang rỗng do server trả thiếu) không được hạ cấp nhóm đã
///   quét đủ — JS cũng chỉ gọi mark 1 lần khi đợt đồng bộ kết thúc.
/// - `pages` lấy max (cộng dồn qua các trang trong đợt).
/// - Dấu của ngày khác thì ghi đè (đi kèm `rollover_counts` khi sang
///   ngày mới, nhưng backfill muộn sau nửa đêm vẫn tự sửa đúng ngày).
pub fn apply_history_mark(data: &mut ThreadData, mark: &TopchatHistoryMark) {
    let today = &mark.date;
    if data.topchat_history_date.as_deref() == Some(today.as_str())
        && data.topchat_history_complete.unwrap_or(false)
    {
        return;
    }
    // Đọc pages cũ TRƯỚC khi gán ngày mới: cùng ngày thì cộng dồn
    // (lấy max), khác ngày thì đếm lại từ 0.
    let prev_pages = if data.topchat_history_date.as_deref() == Some(today.as_str()) {
        data.topchat_history_pages.unwrap_or(0)
    } else {
        0
    };
    data.topchat_history_date = Some(today.clone());
    data.topchat_history_complete = Some(mark.complete);
    data.topchat_history_version = Some(mark.version);
    data.topchat_history_pages = Some(prev_pages.max(mark.pages));
    data.topchat_history_reason = Some(mark.reason.clone());
}

/// Gộp ID tin vừa đếm vào `topchat_seen_message_ids` của nhóm
/// (port phần `storedIds`/`idsToAdd` trong `flushGroupUnlocked` của
/// JS): bỏ trùng, chỉ giữ 10k id mới nhất. Tin đã có trong danh sách
/// thì lần backfill sau bỏ qua — chống đếm trùng khi server replay
/// lại cùng trang `old_messages`.
pub fn merge_topchat_seen_ids(data: &mut ThreadData, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let mut stored: Vec<String> = data.topchat_seen_message_ids.clone().unwrap_or_default();
    let mut seen: HashSet<String> = stored.iter().cloned().collect();
    for id in ids {
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        stored.push(id.clone());
    }
    if stored.len() > MAX_TOPCHAT_SEEN_IDS {
        let drop = stored.len() - MAX_TOPCHAT_SEEN_IDS;
        stored.drain(..drop);
    }
    data.topchat_seen_message_ids = Some(stored);
}

/// Lý do dừng có nghĩa là "đã quét đủ lịch sử trong ngày" không —
/// port `isHistoryCoverageComplete` trong `core/topchat/wsBackfill.js`.
/// Trang rỗng / thiếu timestamp KHÔNG chứng minh được gì (server có
/// thể trả trang lỗi) nên không tính là đủ — đúng như JS.
pub fn is_history_coverage_complete(reason: &str) -> bool {
    matches!(reason, "day-boundary-reached" | "history-exhausted")
}

/// Kết quả kiểm tra 1 trang lịch sử — port `inspectGroupHistoryPage`
/// trong `core/topchat/wsBackfill.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPageInspection {
    /// true = còn trang cũ hơn để quét tiếp (trang này chưa dừng đợt).
    pub continue_next: bool,
    /// Cursor cho trang tiếp theo (msgId/actionId của tin cũ nhất) —
    /// chỉ có khi `continue_next` là true.
    pub cursor: Option<String>,
    /// Timestamp (ms) của tin cũ nhất có timestamp trong trang (0 nếu
    /// không có tin nào có timestamp).
    pub oldest_timestamp: u64,
    /// Lý do dừng/tiếp tục: `"older-page-available"`,
    /// `"day-boundary-reached"`, `"history-exhausted"`,
    /// `"empty-page"`, `"missing-timestamps"`, `"page-limit"`,
    /// `"missing-cursor"`.
    pub reason: String,
}

/// Kiểm tra 1 trang lịch sử `old_messages` — port y hệt
/// `inspectGroupHistoryPage` của JS:
/// - Trang rỗng -> dừng, `"empty-page"`.
/// - Không tin nào có timestamp -> dừng, `"missing-timestamps"`.
/// - Tin cũ nhất <= 00:00 ngày VN -> dừng, `"day-boundary-reached"`
///   (đã quét đủ tới đầu ngày).
/// - Trang ít hơn 50 tin -> dừng, `"history-exhausted"` (server hết
///   lịch sử để trả).
/// - Đủ số trang tối đa -> dừng, `"page-limit"`.
/// - Tin cũ nhất không có cursor (msgId/actionId) -> dừng,
///   `"missing-cursor"`.
/// - Còn lại -> tiếp tục với cursor = tin cũ nhất.
///
/// `rows`: `(timestamp_ms, cursor)` của từng tin NHÓM trong trang
/// (tin không có timestamp thì timestamp = 0 và bị loại khỏi xét mốc
/// ngày như JS); `total_rows`: tổng số tin nhóm trong trang (kể cả
/// tin không có timestamp — JS xét `list.length < 50` trên toàn trang).
pub fn inspect_history_page(
    rows: &[(u64, String)],
    total_rows: usize,
    date_key: &str,
    page_number: u64,
    max_pages: u64,
) -> HistoryPageInspection {
    if total_rows == 0 {
        return HistoryPageInspection {
            continue_next: false,
            cursor: None,
            oldest_timestamp: 0,
            reason: "empty-page".to_string(),
        };
    }
    let mut dated: Vec<(u64, String)> = rows
        .iter()
        .filter(|(ts, _)| *ts > 0)
        .cloned()
        .collect();
    dated.sort_by_key(|(ts, _)| *ts);
    if dated.is_empty() {
        return HistoryPageInspection {
            continue_next: false,
            cursor: None,
            oldest_timestamp: 0,
            reason: "missing-timestamps".to_string(),
        };
    }
    let (oldest_timestamp, oldest_cursor) = dated[0].clone();
    let day_start = vietnam_day_start_ms(date_key);
    if day_start > 0 && oldest_timestamp <= day_start {
        return HistoryPageInspection {
            continue_next: false,
            cursor: None,
            oldest_timestamp,
            reason: "day-boundary-reached".to_string(),
        };
    }
    if total_rows < TOPCHAT_HISTORY_PAGE_SIZE {
        return HistoryPageInspection {
            continue_next: false,
            cursor: None,
            oldest_timestamp,
            reason: "history-exhausted".to_string(),
        };
    }
    if page_number >= max_pages {
        return HistoryPageInspection {
            continue_next: false,
            cursor: None,
            oldest_timestamp,
            reason: "page-limit".to_string(),
        };
    }
    if oldest_cursor.is_empty() {
        return HistoryPageInspection {
            continue_next: false,
            cursor: None,
            oldest_timestamp,
            reason: "missing-cursor".to_string(),
        };
    }
    HistoryPageInspection {
        continue_next: true,
        cursor: Some(oldest_cursor),
        oldest_timestamp,
        reason: "older-page-available".to_string(),
    }
}

// ---------------------------------------------------------------------------
// TopchatPending: đếm trong bộ nhớ, flush gộp (port topchatCounter.js)
// ---------------------------------------------------------------------------

/// Một nhóm đang có đếm chờ flush: ngày của các tin + bảng đếm.
/// `ids`: ID các tin đã đếm trong batch này (realtime + backfill) —
/// flush ghi vào `topchat_seen_message_ids` để lần replay sau không
/// đếm trùng. `history`: dấu coverage của đợt backfill (nếu có) —
/// flush ghi kèm qua `apply_history_mark`.
struct PendingGroup {
    date: String,
    counts: HashMap<String, u64>,
    ids: Vec<String>,
    history: Option<TopchatHistoryMark>,
}

/// Một đợt flush của 1 nhóm: đếm + id tin đã đếm + dấu coverage
/// (nếu đợt này có backfill lịch sử).
#[derive(Debug, Clone)]
pub struct PendingFlush {
    pub thread_id: String,
    pub date: String,
    pub counts: HashMap<String, u64>,
    pub seen_ids: Vec<String>,
    pub history: Option<TopchatHistoryMark>,
}

/// Bộ đếm topchat trong bộ nhớ — port phần "pending" của JS
/// (`plugins/events/topchatCounter.js`):
/// - Mỗi tin nhắn nhóm đã qua dedup chỉ cộng vào map trong RAM.
/// - Listen flush gộp mỗi 2.5s (`drain_all` -> `merge_topchat_counts`
///   -> `ThreadStore::set_data`); ghi store thất bại thì `requeue`
///   để flush lại kỳ sau (không mất đếm).
/// - Đổi ngày giữa 2 lần flush: đếm cũ (tối đa 1 kỳ flush, ~2.5s)
///   gộp sang ngày mới thay vì bị vứt — đánh đổi nhỏ, ghi rõ ở đây.
/// - Chỉ tin "countable" mới đếm (xem `is_countable_topchat_message`):
///   tin lệnh KHÔNG đếm, tin uid "0" KHÔNG đếm, tin không có nội dung/
///   msgType/attachment KHÔNG đếm, tin có timestamp ngoài ngày VN
///   KHÔNG đếm. Tin bị loại vẫn ghi vào chẩn đoán (`note_rejected`)
///   để `/topchat` in đúng số realtime thay vì toàn 0.
/// - Chẩn đoán realtime (`received`/`counted`/`rejected`/`duplicates`/
///   ...) tích lũy ở đây cho tới khi router đọc qua
///   `snapshot_diagnostics` — KHÔNG persist vào `ThreadData` (JS lưu
///   `topchatDiagnostics` trong thread data; Rust chưa có field đó
///   trong `store`, restart bot thì chẩn đoán reset — chỉ dùng để
///   hiển thị, không dùng để tính bảng xếp hạng).
#[derive(Default)]
pub struct TopchatPending {
    groups: HashMap<String, PendingGroup>,
    /// Số event tin nhắn nhóm đã qua dedup (kể cả tin bị loại).
    received: u64,
    /// Số tin đã đếm (== tổng số tin trong các bảng `groups`).
    counted: u64,
    /// Số tin đã qua dedup nhưng bị loại bởi `is_countable_*`.
    rejected: u64,
    /// Số tin trùng bị dedup ở listen.rs loại trước khi tới đây.
    duplicates: u64,
    /// Số tin từ chính tài khoản bot đã qua dedup.
    self_count: u64,
    /// Số tin từ người khác đã qua dedup.
    other: u64,
    /// Các nhóm đã thấy event (để đếm `diagnostics.groups`).
    groups_seen: HashSet<String>,
    /// Loại event gần nhất (`"GroupMessage"`).
    last_type: String,
    /// `msgType` gần nhất (vd `"text"`, `"sticker"`).
    last_message_type: String,
}

impl TopchatPending {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ghi nhận 1 event tin nhắn nhóm đã qua dedup (gọi cho MỌI tin
    /// nhóm qua dedup, kể cả tin sau đó bị loại — để `received` khớp
    /// số event thật). Cập nhật `last_type`/`last_message_type`.
    pub fn note_event(&mut self, thread_id: &str, is_self: bool, msg_type: &str) {
        self.received += 1;
        if is_self {
            self.self_count += 1;
        } else {
            self.other += 1;
        }
        self.groups_seen.insert(thread_id.to_string());
        self.last_type = "GroupMessage".to_string();
        self.last_message_type = msg_type.to_string();
    }

    /// Ghi nhận 1 tin nhắn nhóm đã qua dedup của `uid` trong nhóm
    /// `thread_id`, ngày `today` (khóa `YYYY-MM-DD` giờ VN).
    /// CHỈ gọi khi `is_countable_topchat_message` trả true — tin lệnh
    /// KHÔNG đếm (JS `isCountableMessage` loại tin có prefix lệnh).
    /// `msg_id`: cliMsgId/msgId của tin (nếu có) — flush ghi vào
    /// `topchat_seen_message_ids` để backfill sau không đếm trùng
    /// tin này (như JS `pending.ids` trong `flushGroupUnlocked`).
    pub fn note_message(
        &mut self,
        thread_id: &str,
        uid: &str,
        today: &str,
        msg_id: Option<&str>,
    ) {
        self.counted += 1;
        let group = self.groups.entry(thread_id.to_string()).or_insert_with(|| {
            PendingGroup {
                date: today.to_string(),
                counts: HashMap::new(),
                ids: Vec::new(),
                history: None,
            }
        });
        if group.date != today {
            // Đổi ngày khi batch chưa flush: giữ đếm, đóng dấu ngày mới
            // (xem ghi chú ở struct — tối đa ~2.5s đếm lệch ngày).
            group.date = today.to_string();
        }
        *group.counts.entry(uid.to_string()).or_insert(0) += 1;
        if let Some(id) = msg_id.filter(|s| !s.is_empty()) {
            group.ids.push(id.to_string());
        }
    }

    /// Ghi nhận 1 đợt backfill lịch sử (`old_messages`) của nhóm
    /// `thread_id`, ngày `today`: gộp đếm + id tin vào cùng batch chờ
    /// flush với đếm realtime (1 writer duy nhất là tick flush —
    /// không thêm đường ghi `ThreadData` song song). KHÔNG chạm chẩn
    /// đoán realtime (`received`/`counted`... là số realtime thuần
    /// như JS: history import không tăng `realtimeDiagnostics`).
    /// `mark`: dấu coverage của đợt (chỉ có khi trang cuối dừng đợt
    /// đồng bộ — xem `inspect_history_page`); nhóm đã có dấu thì
    /// giữ dấu `complete=true` nếu có (không hạ cấp).
    pub fn note_history(
        &mut self,
        thread_id: &str,
        today: &str,
        counts: HashMap<String, u64>,
        ids: Vec<String>,
        mark: Option<TopchatHistoryMark>,
    ) {
        if counts.is_empty() && ids.is_empty() && mark.is_none() {
            return;
        }
        let group = self.groups.entry(thread_id.to_string()).or_insert_with(|| {
            PendingGroup {
                date: today.to_string(),
                counts: HashMap::new(),
                ids: Vec::new(),
                history: None,
            }
        });
        if group.date != today {
            group.date = today.to_string();
        }
        for (uid, delta) in counts {
            *group.counts.entry(uid).or_insert(0) += delta;
        }
        group.ids.extend(ids);
        if let Some(mark) = mark {
            let keep_existing = matches!(&group.history, Some(h) if h.complete && h.date == mark.date);
            if !keep_existing {
                group.history = Some(mark);
            }
        }
    }

    /// Ghi nhận 1 tin đã qua dedup nhưng bị loại bởi quy tắc countable
    /// (tin lệnh / uid "0" / không nội dung / timestamp ngoài ngày VN).
    pub fn note_rejected(&mut self) {
        self.rejected += 1;
    }

    /// Ghi nhận 1 tin trùng bị dedup ở listen.rs loại (gọi tại điểm
    /// dedup `continue`, trước khi tin tới `note_event`).
    pub fn note_duplicate(&mut self) {
        self.duplicates += 1;
    }

    /// Ảnh chụp chẩn đoán realtime cho `/topchat` (port
    /// `getRuntimeDiagnostics` của JS). `events` == `received` (số
    /// event sau dedup); `groups` = số nhóm đã thấy event.
    pub fn snapshot_diagnostics(&self) -> TopchatDiagnostics {
        TopchatDiagnostics {
            received: self.received,
            counted: self.counted,
            rejected: self.rejected,
            duplicates: self.duplicates,
            events: self.received,
            groups: self.groups_seen.len() as u64,
            self_count: self.self_count,
            other: self.other,
            last_type: self.last_type.clone(),
            last_message_type: self.last_message_type.clone(),
        }
    }

    /// Lấy hết đếm chờ flush của mọi nhóm (xóa khỏi pending).
    /// Trả về 1 `PendingFlush` cho từng nhóm có đếm, có id tin mới,
    /// hoặc có dấu coverage backfill (nhóm chỉ có dấu — vd nhóm đã
    /// quét đủ nhưng không có tin mới trong trang cuối — vẫn phải
    /// flush để dấu coverage được persist).
    pub fn drain_all(&mut self) -> Vec<PendingFlush> {
        let groups = std::mem::take(&mut self.groups);
        groups
            .into_iter()
            .filter(|(_, g)| !g.counts.is_empty() || !g.ids.is_empty() || g.history.is_some())
            .map(|(thread_id, g)| PendingFlush {
                thread_id,
                date: g.date,
                counts: g.counts,
                seen_ids: g.ids,
                history: g.history,
            })
            .collect()
    }

    /// Trả đếm về pending để flush lại kỳ sau (khi ghi store lỗi).
    /// Gộp vào đếm đang chờ của nhóm (nếu có) thay vì ghi đè.
    pub fn requeue(&mut self, thread_id: &str, date: &str, counts: HashMap<String, u64>) {
        if counts.is_empty() {
            return;
        }
        let group = self.groups.entry(thread_id.to_string()).or_insert_with(|| {
            PendingGroup {
                date: date.to_string(),
                counts: HashMap::new(),
                ids: Vec::new(),
                history: None,
            }
        });
        // Đếm trả về thuộc ngày cũ: giữ nguyên ngày của nó khi nhóm
        // đang trống, còn nhóm đã có đếm ngày mới thì cộng chung
        // (lệch tối đa 1 kỳ flush — như ghi chú ở note_message).
        if group.counts.is_empty() {
            group.date = date.to_string();
        }
        for (uid, delta) in counts {
            *group.counts.entry(uid).or_insert(0) += delta;
        }
    }

    /// Trả id tin + dấu coverage về pending để flush lại kỳ sau (khi
    /// ghi store lỗi) — đi kèm `requeue` cho đếm. Dấu `complete=true`
    /// không bị dấu cũ hơn ghi đè (như `note_history`).
    pub fn requeue_history(
        &mut self,
        thread_id: &str,
        date: &str,
        seen_ids: Vec<String>,
        history: Option<TopchatHistoryMark>,
    ) {
        if seen_ids.is_empty() && history.is_none() {
            return;
        }
        let group = self.groups.entry(thread_id.to_string()).or_insert_with(|| {
            PendingGroup {
                date: date.to_string(),
                counts: HashMap::new(),
                ids: Vec::new(),
                history: None,
            }
        });
        if group.counts.is_empty() && group.ids.is_empty() {
            group.date = date.to_string();
        }
        group.ids.extend(seen_ids);
        if let Some(mark) = history {
            let keep_existing = matches!(&group.history, Some(h) if h.complete && h.date == mark.date);
            if !keep_existing {
                group.history = Some(mark);
            }
        }
    }

    /// Số nhóm đang có đếm chờ flush.
    pub fn pending_threads(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

/// Tin nhắn nhóm có đủ điều kiện đếm topchat không — port
/// `isCountableMessage` trong `plugins/events/topchatCounter.js` của JS:
/// - Loại uid rỗng hoặc `"0"` (tin hệ thống / chưa rõ người gửi).
/// - Loại tin không có gì để đếm: không text, không `msgType`, không
///   attachment (`has_content == false`).
/// - Loại tin mở đầu bằng prefix lệnh của nhóm (sau khi bỏ khoảng
///   trắng đầu) — `/menu`, `/stats`, ... không phải tin chat.
/// - Loại tin có timestamp ngoài ngày VN (`today`): tin cũ được Zalo
///   gửi lại / replay không tính vào ngày hôm nay. Không có timestamp
///   thì coi như tin vừa nhận (đếm) — event realtime tới lúc nào thì
///   ngày VN của nó là lúc đó.
/// - Tin của chính tài khoản bot VẪN đếm (JS: "Count that account like
///   any other member") — việc này do người gọi quyết định (tin self
///   đã qua cổng `self_listen` ở listen.rs mới tới đây).
/// `timestamp_ms`: timestamp tin nhắn theo ms (người gọi chuẩn hóa từ
/// event thô: giây thì *1000); `None` = event không mang timestamp.
pub fn is_countable_topchat_message(
    text: &str,
    prefix: &str,
    uid: &str,
    timestamp_ms: Option<u64>,
    has_content: bool,
    today: &str,
) -> bool {
    if uid.is_empty() || uid == "0" {
        return false;
    }
    if !has_content {
        return false;
    }
    if !prefix.is_empty() && text.trim_start().starts_with(prefix) {
        return false;
    }
    if let Some(ms) = timestamp_ms {
        if vietnam_date_key_from_unix(ms / 1000) != today {
            return false;
        }
    }
    true
}

/// Flush đếm topchat đang chờ vào `ThreadStore` — bản public của logic
/// flush gộp (drain -> `merge_topchat_counts` + `merge_topchat_seen_ids`
/// + `apply_history_mark` -> `set_data`; ghi lỗi thì `requeue`/
/// `requeue_history` để flush lại kỳ sau, không mất đếm).
///
/// listen.rs gọi hàm này mỗi 2.5s (tick flush). Arm `"topchat"` của
/// router gọi TRƯỚC khi đọc `ThreadData` (khớp JS `topchat.js:140
/// flushGroup`) để `/topchat` thấy cả tin vừa gửi trong kỳ flush —
/// cần handle `Arc<Mutex<TopchatPending>>` dùng chung với listen
/// (xem TÍCH HỢP ở đầu file). Đếm realtime, đếm backfill, seen-ids và
/// dấu coverage đi chung 1 lần ghi cho mỗi nhóm (như JS
/// `flushGroupUnlocked` + `markHistoryCoverage`).
pub async fn flush_topchat_to_store(
    store: &ThreadStore,
    pending: &Arc<Mutex<TopchatPending>>,
) {
    let drained = pending.lock().unwrap().drain_all();
    for batch in drained {
        let PendingFlush {
            thread_id,
            date,
            counts,
            seen_ids,
            history,
        } = batch;
        match store.get_data(&thread_id).await {
            Ok(mut data) => {
                merge_topchat_counts(&mut data, &date, &counts);
                merge_topchat_seen_ids(&mut data, &seen_ids);
                if let Some(mark) = &history {
                    apply_history_mark(&mut data, mark);
                }
                if let Err(e) = store.set_data(&thread_id, &data).await {
                    println!(
                        "[topchat] ghi đếm nhóm {thread_id} lỗi: {e} — trả về pending để flush lại"
                    );
                    let mut pending = pending.lock().unwrap();
                    pending.requeue(&thread_id, &date, counts);
                    pending.requeue_history(&thread_id, &date, seen_ids, history);
                }
            }
            Err(e) => {
                println!(
                    "[topchat] đọc dữ liệu nhóm {thread_id} lỗi: {e} — trả về pending để flush lại"
                );
                let mut pending = pending.lock().unwrap();
                pending.requeue(&thread_id, &date, counts);
                pending.requeue_history(&thread_id, &date, seen_ids, history);
            }
        }
    }
}

/// Sắp xếp lại bảng đếm để test/ranking dùng chung (khớp
/// `buildRanking` của JS: số tin giảm dần, hòa thì tên tăng dần).
pub fn rank_topchat(counts: &TopchatCounts, limit: usize) -> Vec<TopchatMember> {
    build_ranking(counts, limit)
}

#[cfg(test)]
mod metrics_tests {
    use super::*;

    fn thread_data_with_counts(date: &str, counts: &[(&str, u64)]) -> ThreadData {
        let mut data = ThreadData::default();
        data.topchat_date = Some(date.to_string());
        data.topchat_counts = Some(
            counts
                .iter()
                .map(|(u, c)| (u.to_string(), *c))
                .collect(),
        );
        data
    }

    #[test]
    fn runtime_queue_counters_separate_command_plain_and_saturate_at_zero() {
        let m = Metrics::new();
        assert_eq!(m.runtime_queue_stats(), (0, 0, 0, 0));

        // Dequeue/Drop thừa không làm counter âm khi startup hoặc worker đóng.
        m.runtime_command_job_dequeued();
        m.runtime_plain_job_dequeued();
        m.runtime_slot_released();
        m.runtime_group_worker_stopped();
        assert_eq!(m.runtime_queue_stats(), (0, 0, 0, 0));

        m.runtime_command_job_enqueued();
        m.runtime_command_job_enqueued();
        m.runtime_plain_job_enqueued();
        m.runtime_slot_acquired();
        m.runtime_group_worker_started();
        assert_eq!(m.runtime_queue_stats(), (1, 2, 1, 1));

        m.runtime_command_job_dequeued();
        m.runtime_slot_released();
        m.runtime_group_worker_stopped();
        assert_eq!(m.runtime_queue_stats(), (0, 1, 1, 0));
    }

    #[test]
    fn record_command_dem_dung_va_latency_tong_hop() {
        let m = Metrics::new();
        m.record_command("menu", 10.0);
        m.record_command("menu", 30.0);
        m.record_command("stats", 20.0);
        assert_eq!(m.total_commands(), 3);
        let counts = m.command_counts();
        assert_eq!(counts.get("menu"), Some(&2));
        assert_eq!(counts.get("stats"), Some(&1));
        let agg = m.command_latency_ms();
        assert_eq!(agg.count, 3);
        assert!((agg.avg_ms - 20.0).abs() < 1e-9);
        assert!((agg.last_ms - 20.0).abs() < 1e-9);
        assert_eq!(m.total_messages(), 0);
        assert_eq!(m.uptime_minutes(), 0);
    }

    #[test]
    fn record_command_error_dem_ca_lenh_lan_loi() {
        let m = Metrics::new();
        m.record_command_error("tiktok", 100.0);
        assert_eq!(m.total_commands(), 1);
        let snap = m.snapshot_stats();
        assert_eq!(snap.daily.commands, 1);
        assert_eq!(snap.daily.errors, 1);
    }

    #[test]
    fn snapshot_stats_top_va_slow_sap_xep() {
        let m = Metrics::new();
        for _ in 0..3 {
            m.record_command("menu", 5.0);
        }
        m.record_command("stats", 500.0);
        m.record_command("stats", 700.0);
        m.record_message();
        m.record_message();
        let snap = m.snapshot_stats();
        assert_eq!(snap.daily.commands, 5);
        assert_eq!(snap.daily.errors, 0);
        assert!(!snap.daily.day.is_empty());
        assert_eq!(snap.top_commands[0].0, "menu");
        assert_eq!(snap.top_commands[0].1, 3);
        assert_eq!(snap.top_commands[1].0, "stats");
        // stats chậm hơn menu -> đứng đầu slow_commands.
        assert_eq!(snap.slow_commands[0].command, "stats");
        assert!(snap.slow_commands[0].p95_ms >= 500.0);
        // Có mẫu nên latency phải Some; trường chưa có nguồn đo thì None/rỗng.
        let lat = snap.latency.expect("latency phải có khi có mẫu");
        assert_eq!(lat.count, Some(5));
        assert!(lat.p50_ms > 0.0);
        assert!(snap.slow_handlers.is_empty());
        assert!(snap.first_response.is_none());
        assert!(snap.caches.is_empty());
    }

    #[test]
    fn snapshot_stats_rong_khong_co_du_lieu() {
        let m = Metrics::new();
        let snap = m.snapshot_stats();
        assert_eq!(snap.daily.commands, 0);
        assert!(snap.top_commands.is_empty());
        assert!(snap.latency.is_none());
        assert!(snap.slow_commands.is_empty());
    }

    #[test]
    fn percentile_nearest_rank() {
        let mut v = vec![10.0, 20.0, 30.0, 40.0, 50.0];
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!((percentile_sorted(&v, 50.0) - 30.0).abs() < 1e-9);
        assert!((percentile_sorted(&v, 95.0) - 50.0).abs() < 1e-9);
        assert!((percentile_sorted(&v, 100.0) - 50.0).abs() < 1e-9);
        assert!((percentile_sorted(&[], 95.0) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn rollover_reset_khi_sang_ngay_moi() {
        let mut data = thread_data_with_counts("2026-11-24", &[("111", 5)]);
        increment_topchat_count(&mut data, "222", "2026-11-25");
        assert_eq!(data.topchat_date.as_deref(), Some("2026-11-25"));
        let counts = data.topchat_counts.unwrap();
        assert_eq!(counts.get("111"), None);
        assert_eq!(counts.get("222"), Some(&1));
    }

    #[test]
    fn increment_cung_ngay_cong_don() {
        let mut data = thread_data_with_counts("2026-11-25", &[("111", 5)]);
        increment_topchat_count(&mut data, "111", "2026-11-25");
        increment_topchat_count(&mut data, "333", "2026-11-25");
        let counts = data.topchat_counts.unwrap();
        assert_eq!(counts.get("111"), Some(&6));
        assert_eq!(counts.get("333"), Some(&1));
    }

    #[test]
    fn merge_delta_reset_neu_ngay_luu_khac() {
        let mut data = thread_data_with_counts("2026-11-24", &[("111", 9)]);
        let mut deltas = HashMap::new();
        deltas.insert("111".to_string(), 2u64);
        deltas.insert("222".to_string(), 3u64);
        merge_topchat_counts(&mut data, "2026-11-25", &deltas);
        assert_eq!(data.topchat_date.as_deref(), Some("2026-11-25"));
        let counts = data.topchat_counts.unwrap();
        assert_eq!(counts.get("111"), Some(&2));
        assert_eq!(counts.get("222"), Some(&3));
    }

    #[test]
    fn build_topchat_state_dung_ngay_co_dem_sai_ngay_rong() {
        let today = vietnam_date_key_now();
        let data = thread_data_with_counts(&today, &[("111", 4), ("222", 1)]);
        let state = build_topchat_state(&data);
        assert_eq!(state.counts_date, today);
        assert_eq!(state.counts.len(), 2);
        assert_eq!(state.counts.get("111").unwrap().count, 4);
        // Xếp hạng: nhiều tin trước.
        let ranking = rank_topchat(&state.counts, 10);
        assert_eq!(ranking[0].uid, "111");
        assert_eq!(ranking[1].uid, "222");

        // Ngày lưu là hôm qua -> bảng rỗng, ngày trả về là hôm nay.
        let stale = thread_data_with_counts("2000-01-01", &[("111", 99)]);
        let state2 = build_topchat_state(&stale);
        assert_eq!(state2.counts_date, today);
        assert!(state2.counts.is_empty());
    }

    #[test]
    fn topchat_pending_tich_luy_va_drain() {
        let mut p = TopchatPending::new();
        assert!(p.is_empty());
        p.note_message("g1", "111", "2026-11-25", Some("c1"));
        p.note_message("g1", "111", "2026-11-25", Some("c2"));
        p.note_message("g1", "222", "2026-11-25", None);
        p.note_message("g2", "111", "2026-11-25", Some("c3"));
        assert_eq!(p.pending_threads(), 2);
        let drained = p.drain_all();
        assert!(p.is_empty());
        assert_eq!(drained.len(), 2);
        let g1 = drained.iter().find(|b| b.thread_id == "g1").unwrap();
        assert_eq!(g1.date, "2026-11-25");
        assert_eq!(g1.counts.get("111"), Some(&2));
        assert_eq!(g1.counts.get("222"), Some(&1));
        // ID tin được ghi theo đếm (tin không id thì không có).
        assert_eq!(g1.seen_ids, vec!["c1".to_string(), "c2".to_string()]);
        assert!(g1.history.is_none());
        // Drain lần 2 rỗng.
        assert!(p.drain_all().is_empty());
    }

    #[test]
    fn topchat_pending_requeue_gop_lai() {
        let mut p = TopchatPending::new();
        p.note_message("g1", "111", "2026-11-25", None);
        let mut back = HashMap::new();
        back.insert("111".to_string(), 5u64);
        back.insert("222".to_string(), 1u64);
        p.requeue("g1", "2026-11-25", back);
        let drained = p.drain_all();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].counts.get("111"), Some(&6));
        assert_eq!(drained[0].counts.get("222"), Some(&1));
        // Requeue rỗng không tạo nhóm.
        p.requeue("g9", "2026-11-25", HashMap::new());
        assert!(p.is_empty());
    }

    #[test]
    fn topchat_pending_doi_ngay_giu_dem() {
        let mut p = TopchatPending::new();
        p.note_message("g1", "111", "2026-11-25", None);
        // Tin tới khi đã sang ngày mới mà batch cũ chưa flush:
        // giữ đếm, đóng dấu ngày mới (ghi chú ở struct).
        p.note_message("g1", "111", "2026-11-26", None);
        let drained = p.drain_all();
        assert_eq!(drained[0].date, "2026-11-26");
        assert_eq!(drained[0].counts.get("111"), Some(&2));
    }

    #[test]
    fn is_countable_loai_lenh_uid0_khong_noi_dung_tin_cu() {
        let today = vietnam_date_key_now();
        // Tin thường: đếm.
        assert!(is_countable_topchat_message(
            "hello",
            "/",
            "111",
            None,
            true,
            &today
        ));
        // Tin lệnh (prefix nhóm): loại.
        assert!(!is_countable_topchat_message(
            "/menu",
            "/",
            "111",
            None,
            true,
            &today
        ));
        // Lệnh với khoảng trắng đầu: vẫn loại.
        assert!(!is_countable_topchat_message(
            "  /stats",
            "/",
            "111",
            None,
            true,
            &today
        ));
        // Prefix riêng của nhóm: loại đúng prefix đó.
        assert!(!is_countable_topchat_message(
            "!topchat",
            "!",
            "111",
            None,
            true,
            &today
        ));
        // Prefix khác: không loại.
        assert!(is_countable_topchat_message(
            "/menu",
            "!",
            "111",
            None,
            true,
            &today
        ));
        // uid "0" / rỗng: loại.
        assert!(!is_countable_topchat_message(
            "hello", "/", "0", None, true, &today
        ));
        assert!(!is_countable_topchat_message(
            "hello", "/", "", None, true, &today
        ));
        // Không nội dung/msgType/attachment: loại.
        assert!(!is_countable_topchat_message(
            "", "/", "111", None, false, &today
        ));
        // Timestamp ngoài ngày VN (2000-01-01 00:00 UTC+7): loại.
        let old_ms = 946_684_800_000u64; // 2000-01-01 00:00:00 UTC
        assert!(!is_countable_topchat_message(
            "hello",
            "/",
            "111",
            Some(old_ms),
            true,
            &today
        ));
        // Timestamp hôm nay (lúc chạy test): đếm.
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!(is_countable_topchat_message(
            "hello",
            "/",
            "111",
            Some(now_ms),
            true,
            &today
        ));
    }

    #[test]
    fn first_response_va_listener_stages_vao_snapshot() {
        let m = Metrics::new();
        m.record_first_response_start("menu", 100.0);
        m.record_first_response_start("menu", 300.0);
        m.record_first_response("menu", 150.0);
        m.record_first_response("menu", 350.0);
        m.record_first_response("stats", 50.0);
        m.record_listener_stage("ingest", 5.0);
        m.record_listener_stage("ingest", 15.0);
        m.record_listener_stage("dispatch", 200.0);
        let snap = m.snapshot_stats();
        let fr = snap.first_response.expect("first_response phải có mẫu");
        assert_eq!(fr.count, Some(3));
        assert!((fr.avg_ms - 183.333_333_333_333_34).abs() < 1e-6);
        let frs = snap
            .first_response_start
            .expect("first_response_start phải có mẫu");
        assert_eq!(frs.count, Some(2));
        assert_eq!(snap.first_response_by_command.len(), 2);
        assert_eq!(snap.first_response_by_command[0].command, "menu");
        assert_eq!(snap.first_response_start_by_command.len(), 1);
        assert!(snap.final_response_by_command.is_empty());
        m.record_final_response("menu", 1_250.0);
        m.record_final_response("menu", 700.0);
        let completed = m.snapshot_stats();
        assert_eq!(completed.final_response_by_command.len(), 1);
        assert_eq!(completed.final_response_by_command[0].command, "menu");
        assert!((completed.final_response_by_command[0].avg_ms - 975.0).abs() < 1e-6);
        assert_eq!(snap.listener_stages.len(), 2);
        // dispatch P95 (200) > ingest P95 (15) -> đứng đầu.
        assert_eq!(snap.listener_stages[0].command, "dispatch");
        assert_eq!(snap.listener_stages[1].command, "ingest");
        // Chưa đo slow_handlers thì vẫn rỗng/None như trước.
        assert!(snap.slow_handlers.is_empty());
        assert!(snap.message_delivery_age.is_none());
    }

    #[test]
    fn snapshot_stats_co_so_lieu_sau_khi_ghi_nhan_lenh_nhac_tts() {
        // Hồi quy /stats thẻ toàn rỗng: ghi nhận vài lệnh mẫu + nhạc +
        // TTS + first-response rồi snapshot phải có số liệu khác 0
        // (số lệnh, top lệnh, latency, nhạc, TTS) thay vì toàn mặc định.
        let m = Metrics::new();
        m.record_command("menu", 12.0);
        m.record_command("stats", 30.0);
        m.record_command("stats", 40.0);
        m.record_command_error("tiktok", 100.0);
        m.record_music_search();
        m.record_music_download();
        m.record_ai_request();
        m.record_tts_request();
        m.record_first_response_start("stats", 50.0);
        m.record_first_response("stats", 80.0);
        m.record_message();
        let snap = m.snapshot_stats();
        assert_eq!(snap.daily.commands, 4);
        assert_eq!(snap.daily.errors, 1);
        assert_eq!(snap.daily.music_search, 1);
        assert_eq!(snap.daily.music_download, 1);
        assert_eq!(snap.daily.ai_requests, 1);
        assert_eq!(snap.daily.tts_requests, 1);
        assert_eq!(m.total_messages(), 1);
        assert_eq!(snap.top_commands[0].0, "stats");
        assert_eq!(snap.top_commands[0].1, 2);
        assert!(snap.latency.is_some());
        assert_eq!(snap.latency.as_ref().unwrap().count, Some(4));
        assert!(snap.first_response.is_some());
        assert!(snap.first_response_start.is_some());
        assert!(!snap.slow_commands.is_empty());
        assert_eq!(snap.slow_commands[0].command, "tiktok");
    }

    #[test]
    fn snapshot_stats_noi_du_6_muc_tung_rong() {
        // Hồi quy: 6 mục từng hardcode rỗng/None trong
        // `build_stats_snapshot` (caches, slow_handlers,
        // message_delivery_age, api_calls, sdk_phases, event_loop)
        // nay phải có số thật khi đã ghi nhận đủ nguồn.
        let m = Metrics::new();
        m.record_handler_latency("menu", 10.0);
        m.record_handler_latency("menu", 30.0);
        m.record_handler_latency("stats", 500.0);
        m.record_api_call("sendMessage", 80.0);
        m.record_api_call("sendMessage", 120.0);
        m.record_api_call("addReaction", 40.0);
        m.record_sdk_phase("login_cookie", 250.0);
        m.record_sdk_phase("ws_listen", 900.0);
        m.record_message_delivery_age(150.0);
        m.record_message_delivery_age(350.0);
        m.record_event_loop_lag(2.0);
        m.record_event_loop_lag(8.0);
        m.record_cache_stats(vec![CacheStat {
            name: "Tin nhắn".to_string(),
            size: 123,
            max: 50_000,
            hit_rate: "—".to_string(),
        }]);
        let snap = m.snapshot_stats();
        // slow_handlers: stats (P95 500) đứng trước menu.
        assert_eq!(snap.slow_handlers.len(), 2);
        assert_eq!(snap.slow_handlers[0].command, "stats");
        assert!((snap.slow_handlers[0].p95_ms - 500.0).abs() < 1e-9);
        // api_calls: sendMessage (P95 120) trước addReaction (40).
        assert_eq!(snap.api_calls.len(), 2);
        assert_eq!(snap.api_calls[0].command, "sendMessage");
        assert_eq!(snap.api_calls[1].command, "addReaction");
        // sdk_phases: ws_listen (900) trước login_cookie (250).
        assert_eq!(snap.sdk_phases.len(), 2);
        assert_eq!(snap.sdk_phases[0].command, "ws_listen");
        // message_delivery_age: 2 mẫu, P50 150.
        let age = snap
            .message_delivery_age
            .expect("message_delivery_age phải có mẫu");
        assert_eq!(age.count, Some(2));
        assert!((age.p50_ms - 150.0).abs() < 1e-9);
        assert!((age.avg_ms - 250.0).abs() < 1e-9);
        // event_loop: P95/P99 đều có, P99 >= P95.
        let el = snap.event_loop.expect("event_loop phải có mẫu");
        assert!(el.p99_ms >= el.p95_ms);
        assert!(el.p95_ms > 0.0);
        // caches: 1 dòng thật, đúng số.
        assert_eq!(snap.caches.len(), 1);
        assert_eq!(snap.caches[0].name, "Tin nhắn");
        assert_eq!(snap.caches[0].size, 123);
        assert_eq!(snap.caches[0].max, 50_000);
    }

    #[test]
    fn cache_stats_getter_tra_ve_so_da_ghi() {
        // /jobs đọc số liệu cache thật qua getter này (listen đẩy vào
        // mỗi tick 30s). Chưa ghi lần nào -> rỗng, /jobs in đúng dòng
        // "Cache chưa có dữ liệu." như JS khi chưa có số liệu.
        let m = Metrics::new();
        assert!(m.cache_stats().is_empty());
        m.record_cache_stats(vec![CacheStat {
            name: "Tin nhắn".to_string(),
            size: 456,
            max: 50_000,
            hit_rate: "—".to_string(),
        }]);
        let caches = m.cache_stats();
        assert_eq!(caches.len(), 1);
        assert_eq!(caches[0].name, "Tin nhắn");
        assert_eq!(caches[0].size, 456);
        assert_eq!(caches[0].max, 50_000);
        assert_eq!(caches[0].hit_rate, "—");
    }

    #[test]
    fn record_message_delivery_age_loai_tuoi_vo_ly() {
        // Tin replay quá cũ (>24h) hoặc timestamp lệch tương lai quá
        // 60s thì bỏ; tuổi âm nhẹ thì kẹp về 0 (như cửa sổ của JS).
        let m = Metrics::new();
        m.record_message_delivery_age(25.0 * 60.0 * 60.0 * 1000.0);
        m.record_message_delivery_age(-61_000.0);
        m.record_message_delivery_age(f64::NAN);
        assert!(m.snapshot_stats().message_delivery_age.is_none());
        m.record_message_delivery_age(-5.0);
        let age = m
            .snapshot_stats()
            .message_delivery_age
            .expect("tuổi âm nhẹ vẫn ghi (kẹp 0)");
        assert_eq!(age.count, Some(1));
        assert!((age.avg_ms - 0.0).abs() < 1e-9);
    }

    #[test]
    fn topchat_pending_diagnostics_tich_luy() {
        let mut p = TopchatPending::new();
        p.note_event("g1", false, "text");
        p.note_message("g1", "111", "2026-11-25", Some("c1"));
        p.note_event("g1", true, "sticker");
        p.note_message("g1", "999", "2026-11-25", None);
        p.note_event("g2", false, "text");
        p.note_rejected();
        p.note_duplicate();
        let d = p.snapshot_diagnostics();
        assert_eq!(d.received, 3);
        assert_eq!(d.events, 3);
        assert_eq!(d.counted, 2);
        assert_eq!(d.rejected, 1);
        assert_eq!(d.duplicates, 1);
        assert_eq!(d.groups, 2);
        assert_eq!(d.self_count, 1);
        assert_eq!(d.other, 2);
        assert_eq!(d.last_type, "GroupMessage");
        assert_eq!(d.last_message_type, "text");
    }

    #[test]
    fn shared_metrics_la_mot_instance() {
        assert!(std::ptr::eq(shared_metrics(), shared_metrics()));
    }

    // --- Backfill lịch sử topchat (old_messages) ---

    fn history_mark(date: &str, complete: bool, pages: u64, reason: &str) -> TopchatHistoryMark {
        TopchatHistoryMark {
            date: date.to_string(),
            complete,
            version: TOPCHAT_HISTORY_VERSION,
            pages,
            reason: reason.to_string(),
        }
    }

    #[test]
    fn inspect_history_page_cac_ly_do_dung() {
        let day = "2026-11-27";
        let day_start = vietnam_day_start_ms(day);
        // Trang rỗng -> empty-page.
        let insp = inspect_history_page(&[], 0, day, 1, 120);
        assert!(!insp.continue_next);
        assert_eq!(insp.reason, "empty-page");
        // Không tin nào có timestamp -> missing-timestamps.
        let insp = inspect_history_page(&[(0, "m1".to_string())], 1, day, 1, 120);
        assert!(!insp.continue_next);
        assert_eq!(insp.reason, "missing-timestamps");
        // Tin cũ nhất chạm 00:00 -> day-boundary-reached (dù đủ 50 tin).
        let rows: Vec<(u64, String)> = (0..50)
            .map(|i| (day_start + (i as u64 + 1) * 1000, format!("m{i}")))
            .collect();
        let mut rows_old = rows.clone();
        rows_old[0] = (day_start, "m0".to_string());
        let insp = inspect_history_page(&rows_old, 50, day, 1, 120);
        assert!(!insp.continue_next);
        assert_eq!(insp.reason, "day-boundary-reached");
        assert!(is_history_coverage_complete(&insp.reason));
        // Trang ít hơn 50 tin -> history-exhausted (đủ).
        let rows: Vec<(u64, String)> = (0..30)
            .map(|i| (day_start + 3_600_000 + (i as u64) * 1000, format!("m{i}")))
            .collect();
        let insp = inspect_history_page(&rows, 30, day, 1, 120);
        assert!(!insp.continue_next);
        assert_eq!(insp.reason, "history-exhausted");
        assert!(is_history_coverage_complete(&insp.reason));
        // Đủ 50 tin, còn trong ngày, chưa hết trang -> tiếp tục.
        let rows_full: Vec<(u64, String)> = (0..50)
            .map(|i| (day_start + 3_600_000 + (i as u64) * 1000, format!("m{i}")))
            .collect();
        let insp = inspect_history_page(&rows_full, 50, day, 1, 120);
        assert!(insp.continue_next);
        assert_eq!(insp.cursor.as_deref(), Some("m0"));
        assert_eq!(insp.reason, "older-page-available");
        assert!(!is_history_coverage_complete(&insp.reason));
        // Hết số trang tối đa -> page-limit (không đủ).
        let insp = inspect_history_page(&rows_full, 50, day, 120, 120);
        assert!(!insp.continue_next);
        assert_eq!(insp.reason, "page-limit");
        assert!(!is_history_coverage_complete(&insp.reason));
        // Tin cũ nhất không có cursor -> missing-cursor.
        let rows_nocursor: Vec<(u64, String)> = (0..50)
            .map(|i| {
                (
                    day_start + 3_600_000 + (i as u64) * 1000,
                    if i == 0 { String::new() } else { format!("m{i}") },
                )
            })
            .collect();
        let insp = inspect_history_page(&rows_nocursor, 50, day, 1, 120);
        assert!(!insp.continue_next);
        assert_eq!(insp.reason, "missing-cursor");
        // Trang rỗng không tính là đủ (server có thể trả trang lỗi).
        assert!(!is_history_coverage_complete("empty-page"));
        assert!(!is_history_coverage_complete("missing-timestamps"));
        assert!(!is_history_coverage_complete("page-limit"));
    }

    #[test]
    fn apply_history_mark_ghi_va_giu_dau_da_du() {
        let mut data = ThreadData::default();
        // Dấu chưa đủ: ghi đầy đủ field.
        apply_history_mark(&mut data, &history_mark("2026-11-27", false, 2, "page-limit"));
        assert_eq!(data.topchat_history_date.as_deref(), Some("2026-11-27"));
        assert_eq!(data.topchat_history_complete, Some(false));
        assert_eq!(data.topchat_history_version, Some(2));
        assert_eq!(data.topchat_history_pages, Some(2));
        assert_eq!(data.topchat_history_reason.as_deref(), Some("page-limit"));
        // Trang sau đủ: pages cộng dồn (max), complete lên true.
        apply_history_mark(
            &mut data,
            &history_mark("2026-11-27", true, 3, "day-boundary-reached"),
        );
        assert_eq!(data.topchat_history_complete, Some(true));
        assert_eq!(data.topchat_history_pages, Some(3));
        assert_eq!(
            data.topchat_history_reason.as_deref(),
            Some("day-boundary-reached")
        );
        // Trang rỗng tới sau KHÔNG hạ cấp nhóm đã đủ.
        apply_history_mark(&mut data, &history_mark("2026-11-27", false, 4, "empty-page"));
        assert_eq!(data.topchat_history_complete, Some(true));
        assert_eq!(
            data.topchat_history_reason.as_deref(),
            Some("day-boundary-reached")
        );
        // Sang ngày mới: ghi đè, pages đếm lại từ 0.
        apply_history_mark(
            &mut data,
            &history_mark("2026-11-28", false, 1, "history-exhausted"),
        );
        assert_eq!(data.topchat_history_date.as_deref(), Some("2026-11-28"));
        assert_eq!(data.topchat_history_complete, Some(false));
        assert_eq!(data.topchat_history_pages, Some(1));
    }

    #[test]
    fn merge_seen_ids_bo_trung_va_cat_10k() {
        let mut data = ThreadData::default();
        merge_topchat_seen_ids(&mut data, &["a".to_string(), "b".to_string()]);
        merge_topchat_seen_ids(&mut data, &["b".to_string(), "c".to_string()]);
        assert_eq!(
            data.topchat_seen_message_ids.as_deref(),
            Some(vec!["a".to_string(), "b".to_string(), "c".to_string()].as_slice())
        );
        // Vượt 10k: chỉ giữ 10k mới nhất.
        let many: Vec<String> = (0..10_005).map(|i| format!("m{i}")).collect();
        merge_topchat_seen_ids(&mut data, &many);
        let stored = data.topchat_seen_message_ids.unwrap();
        assert_eq!(stored.len(), MAX_TOPCHAT_SEEN_IDS);
        assert_eq!(stored.first().unwrap(), "m5");
        assert_eq!(stored.last().unwrap(), "m10004");
    }

    #[test]
    fn rollover_reset_ca_lich_su_va_seen_ids() {
        let mut data = thread_data_with_counts("2026-11-26", &[("111", 5)]);
        data.topchat_history_date = Some("2026-11-26".to_string());
        data.topchat_history_complete = Some(true);
        data.topchat_history_version = Some(2);
        data.topchat_history_reason = Some("day-boundary-reached".to_string());
        data.topchat_seen_message_ids = Some(vec!["c1".to_string()]);
        rollover_counts(&mut data, "2026-11-27");
        assert_eq!(data.topchat_date.as_deref(), Some("2026-11-27"));
        assert!(data.topchat_counts.as_ref().unwrap().is_empty());
        assert_eq!(data.topchat_history_date, None);
        assert_eq!(data.topchat_history_complete, Some(false));
        assert_eq!(data.topchat_history_version, Some(0));
        assert_eq!(data.topchat_seen_message_ids.as_deref(), Some([].as_slice()));
        // Cùng ngày thì không reset.
        data.topchat_history_complete = Some(true);
        rollover_counts(&mut data, "2026-11-27");
        assert_eq!(data.topchat_history_complete, Some(true));
    }

    #[test]
    fn build_topchat_state_doc_lich_su_tu_thread_data() {
        // Nhãn "ĐÃ QUÉT LỊCH SỬ TỪ 00:00" phải tới được khi ThreadData
        // đã persist complete=true — hồi quy lỗi nhãn luôn "ĐANG ĐỒNG
        // BỘ LỊCH SỬ" vì router truyền TopchatHistory::default().
        let today = vietnam_date_key_now();
        let mut data = thread_data_with_counts(&today, &[("111", 4)]);
        data.topchat_history_date = Some(today.clone());
        data.topchat_history_complete = Some(true);
        data.topchat_history_version = Some(2);
        data.topchat_history_reason = Some("day-boundary-reached".to_string());
        let state = build_topchat_state(&data);
        assert_eq!(state.history.date, today);
        assert!(state.history.complete);
        assert_eq!(state.history.version, 2);
        assert_eq!(
            crate::syscmds::topchat_history_label(&state.history, &today),
            "ĐÃ QUÉT LỊCH SỬ TỪ 00:00"
        );
        // Dữ liệu cũ chưa có field lịch sử -> nhãn đồng bộ (không bịa).
        let data2 = thread_data_with_counts(&today, &[("111", 4)]);
        let state2 = build_topchat_state(&data2);
        assert_eq!(
            crate::syscmds::topchat_history_label(&state2.history, &today),
            "ĐANG ĐỒNG BỘ LỊCH SỬ"
        );
    }

    #[test]
    fn note_history_gop_dem_khong_cham_chan_doan_realtime() {
        let mut p = TopchatPending::new();
        p.note_event("g1", false, "text");
        p.note_message("g1", "111", "2026-11-27", Some("c-live"));
        let mut counts = HashMap::new();
        counts.insert("111".to_string(), 3u64);
        counts.insert("222".to_string(), 2u64);
        p.note_history(
            "g1",
            "2026-11-27",
            counts,
            vec!["h1".to_string(), "h2".to_string()],
            Some(history_mark("2026-11-27", true, 1, "history-exhausted")),
        );
        // Chẩn đoán realtime chỉ đếm tin live (1), không tính backfill.
        let d = p.snapshot_diagnostics();
        assert_eq!(d.received, 1);
        assert_eq!(d.counted, 1);
        // Drain gộp cả 2 nguồn + dấu coverage.
        let drained = p.drain_all();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].counts.get("111"), Some(&4));
        assert_eq!(drained[0].counts.get("222"), Some(&2));
        assert_eq!(
            drained[0].seen_ids,
            vec!["c-live".to_string(), "h1".to_string(), "h2".to_string()]
        );
        assert_eq!(drained[0].history.as_ref().unwrap().complete, true);
        // Nhóm chỉ có dấu (không tin mới) vẫn drain để persist dấu.
        let mut p2 = TopchatPending::new();
        p2.note_history(
            "g9",
            "2026-11-27",
            HashMap::new(),
            Vec::new(),
            Some(history_mark("2026-11-27", true, 2, "day-boundary-reached")),
        );
        assert!(!p2.is_empty());
        let drained2 = p2.drain_all();
        assert_eq!(drained2.len(), 1);
        assert!(drained2[0].counts.is_empty());
        assert_eq!(drained2[0].history.as_ref().unwrap().pages, 2);
    }
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;

    fn timing(total_ms: u64, handler_ms: u64, render_ms: u64) -> PipelineTiming {
        PipelineTiming {
            recv_ms: 12,
            queue_ms: 1,
            route_ms: 8,
            handler_ms,
            render_ms,
            upload_ms: 0,
            send_ms: 640,
            first_text_ms: 0,
            total_ms,
        }
    }

    #[test]
    fn pipeline_stats_aggregates_stages() {
        let m = Metrics::new();
        m.record_pipeline("menu", timing(871, 210, 180));
        m.record_pipeline("menu", timing(1000, 300, 250));
        let stats = m.pipeline_stats();
        let stage = |name: &str| stats.stages.iter().find(|s| s.stage == name).copied();
        let total = stage("total").expect("total phải có mẫu");
        assert_eq!(total.count, 2);
        assert!((total.avg_ms - 935.5).abs() < 0.01);
        assert_eq!(total.last_ms, 1000.0);
        let render = stage("render").expect("render phải có mẫu");
        assert_eq!(render.count, 2);
        assert!((render.avg_ms - 215.0).abs() < 0.01);
        // upload = 0 ở cả 2 mẫu (card không tách được) → chặng vắng mặt,
        // không bịa TB 0.
        assert!(stage("upload").is_none());
        // recent: mới nhất trước.
        assert_eq!(stats.recent.len(), 2);
        assert_eq!(stats.recent[0].command, "menu");
        assert_eq!(stats.recent[0].timing.total_ms, 1000);
        assert_eq!(stats.recent[1].timing.total_ms, 871);
    }

    #[test]
    fn pipeline_stats_upload_only_when_measured() {
        let m = Metrics::new();
        let mut voice = timing(2000, 100, 0);
        voice.upload_ms = 1500;
        m.record_pipeline("voice", voice);
        let stats = m.pipeline_stats();
        let upload = stats
            .stages
            .iter()
            .find(|s| s.stage == "upload")
            .expect("upload phải có mẫu khi đo tách được");
        assert_eq!(upload.count, 1);
        assert_eq!(upload.avg_ms, 1500.0);
    }

    #[test]
    fn pipeline_stats_empty_has_no_stages() {
        let m = Metrics::new();
        let stats = m.pipeline_stats();
        assert!(stats.stages.is_empty());
        assert!(stats.recent.is_empty());
    }

    #[test]
    fn render_clock_zero_and_note_noop_outside_scope() {
        // Ngoài scope lệnh: đồng hồ đọc 0, ghi chú không panic (test
        // chạy ngoài task-local scope của handle_command_timed).
        assert_eq!(render_clock_ms(), 0);
        note_render_ms("menu", 5);
        assert_eq!(render_clock_ms(), 0);
    }
}
