//! Số liệu trực tiếp cho bot: bộ đếm lệnh + bảng đếm topchat.
//!
//! Hai lệnh còn đang trả dữ liệu rỗng vì chưa có nguồn số liệu thật:
//! - `/topchat`: đếm tin nhắn theo nhóm theo ngày (JS:
//!   `plugins/events/topchatCounter.js` + `core/topchat/stats.js`).
//! - `/stats`: bộ đếm lệnh + độ trễ (JS: `metrics` trong `core/`).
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
//! - Snapshot `jobs`: cần job runner của router — phase sau.
//! - `slow_handlers`, `first_response`, `first_response_start`,
//!   `message_delivery_age`, `event_loop`, `listener_stages`,
//!   `api_calls`, `sdk_phases`, `caches`: chưa có nguồn đo —
//!   snapshot để trống/None, `build_stats_text` in đúng các dòng
//!   "Chưa có dữ liệu" như JS.
//! - `TopchatHistory` / `TopchatDiagnostics`: chưa persist vào
//!   ThreadData (JS lưu `topchatHistoryDate/Complete/Version/Reason`
//!   và `topchatDiagnostics` trong thread data) — builder để mặc
//!   định, router điền khi pipeline đồng bộ lịch sử có.
//! - Đếm `topchat` chỉ đếm tin đã qua dedup cliMsgId ở listen.rs
//!   (trùng tin không đếm, như JS); KHÔNG lưu `topchatSeenMessageIds`
//!   bền vững như JS (10k id) — restart bot thì cửa sổ dedup reset.
//!
//! TÍCH HỢP (router worker — file này KHÔNG tự sửa router):
//! 1. Thêm field `metrics: Metrics` (hoặc `Arc<Metrics>`) vào
//!    `Router` (`crates/jt-router/src/lib.rs`), khởi tạo bằng
//!    `Metrics::new()` trong `Router::new`.
//! 2. Đầu `Router::handle_command`: `let started = Instant::now();`
//!    tên lệnh đã resolve (sau alias). Cuối hàm (mọi đường return
//!    có chạy lệnh, kể cả lỗi): gọi
//!    `self.metrics.record_command(name, started.elapsed().as_secs_f64() * 1000.0)`;
//!    lệnh lỗi thì `record_command_error(...)` thay cho
//!    `record_command` (vừa đếm lệnh vừa đếm lỗi).
//! 3. Arm `"stats"`: `run_stats(ctx, &build_stats_snapshot(&self.metrics))`.
//! 4. Arm `"topchat"`: load `ThreadData` rồi
//!    `run_topchat(ctx, &build_topchat_state(&data))`; tên/avatar
//!    thành viên tra cứu như JS `hydrateRankingAvatars` rồi ghi vào
//!    `state.counts` trước khi gọi (hiện builder để tên/avatar rỗng,
//!    `build_ranking` sẽ hiển thị "Thành viên").
//! 5. `record_message()` gọi ở listen.rs mỗi event tin nhắn đã qua
//!    dedup (xem hook topchat trong `apps/john-tran/src/listen.rs`)
//!    hoặc ở đầu `handle_command`/`handle_nav` — chọn MỘT chỗ, đừng
//!    đếm trùng.
//!
//! Tên `Metrics` ở đây là `jt_commands::metrics::Metrics` (bộ đếm
//! sống trong bộ nhớ), khác `jt_store::Metrics` (bộ đệm đếm ghi
//! Supabase). Khi router dùng cả hai thì import một bên bằng tên
//! đầy đủ, đừng `use` cả hai cùng lúc.

use crate::syscmds::{
    build_ranking, vietnam_date_key_now, CmdLatency, DayStats, LatencyStat, StatsSnapshot,
    TopchatCounts, TopchatDiagnostics, TopchatHistory, TopchatMember, TopchatState,
};
use jt_store::ThreadData;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

/// Số mẫu độ trễ giữ lại cho mỗi lệnh (đủ tính P95, không phình RAM).
const MAX_SAMPLES_PER_COMMAND: usize = 200;
/// Số mẫu độ trễ giữ lại cho toàn bộ lệnh.
const MAX_GLOBAL_SAMPLES: usize = 1000;
/// Số lệnh tối đa trong bảng top của `/stats`.
const TOP_COMMANDS_LIMIT: usize = 10;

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
}

/// Bộ đếm lệnh + độ trễ sống trong bộ nhớ của tiến trình.
///
/// An toàn gọi từ nhiều handler đồng thời (`Mutex` trong, khóa chỉ
/// giữ trong lúc cộng số — không `await` bên trong nên không nghẽn).
#[derive(Debug)]
pub struct Metrics {
    inner: Mutex<MetricsInner>,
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

/// Dựng `StatsSnapshot` cho `/stats` từ bộ đếm `Metrics`.
///
/// - `daily.commands` = tổng số lệnh đã chạy; `daily.day` = hôm nay
///   theo giờ VN (khớp `vietnamDateKey` của JS).
/// - `top_commands`: top 10 lệnh chạy nhiều nhất (giảm dần).
/// - `latency`: P50/P95/TB toàn bộ lệnh; `slow_commands`: từng lệnh
///   theo P95 giảm dần (top 10).
/// - Các trường chưa có nguồn đo (`slow_handlers`, `first_response`,
///   `first_response_start`, `message_delivery_age`, `event_loop`,
///   `listener_stages`, `api_calls`, `sdk_phases`, `caches`) để
///   trống/None — `build_stats_text` in đúng dòng "Chưa có dữ liệu".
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
    let mut slow_commands: Vec<CmdLatency> = inner
        .latencies
        .iter()
        .map(|(name, samples)| cmd_latency(name, samples))
        .collect();
    slow_commands.sort_by(|a, b| {
        b.p95_ms
            .partial_cmp(&a.p95_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.command.cmp(&b.command))
    });
    slow_commands.truncate(TOP_COMMANDS_LIMIT);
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
        caches: Vec::new(),
        top_commands,
        latency,
        slow_commands,
        slow_handlers: Vec::new(),
        first_response: None,
        first_response_start: None,
        message_delivery_age: None,
        listener_stages: Vec::new(),
        api_calls: Vec::new(),
        first_response_start_by_command: Vec::new(),
        first_response_by_command: Vec::new(),
        sdk_phases: Vec::new(),
        event_loop: None,
        uptime_minutes: inner.started_at.elapsed().as_secs() / 60,
    }
}

// ---------------------------------------------------------------------------
// Topchat: đếm thuần (dùng trong listen.rs + flush) và builder TopchatState
// ---------------------------------------------------------------------------

/// Sang ngày mới thì reset bảng đếm (port `resetDailyFields` của JS:
/// `thread.topchatDate !== dateKey` -> date = ngày mới, counts = {}).
/// Không làm gì khi đã đúng ngày.
pub fn rollover_counts(data: &mut ThreadData, today: &str) {
    if data.topchat_date.as_deref() != Some(today) {
        data.topchat_date = Some(today.to_string());
        data.topchat_counts = Some(HashMap::new());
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
/// `history`/`diagnostics` để mặc định (chưa persist — xem đầu file).
pub fn build_topchat_state(data: &ThreadData) -> TopchatState {
    build_topchat_state_with(
        data,
        TopchatHistory::default(),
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
// TopchatPending: đếm trong bộ nhớ, flush gộp (port topchatCounter.js)
// ---------------------------------------------------------------------------

/// Một nhóm đang có đếm chờ flush: ngày của các tin + bảng đếm.
struct PendingGroup {
    date: String,
    counts: HashMap<String, u64>,
}

/// Bộ đếm topchat trong bộ nhớ — port phần "pending" của JS
/// (`plugins/events/topchatCounter.js`):
/// - Mỗi tin nhắn nhóm đã qua dedup chỉ cộng vào map trong RAM.
/// - Listen flush gộp mỗi 2.5s (`drain_all` -> `merge_topchat_counts`
///   -> `ThreadStore::set_data`); ghi store thất bại thì `requeue`
///   để flush lại kỳ sau (không mất đếm).
/// - Đổi ngày giữa 2 lần flush: đếm cũ (tối đa 1 kỳ flush, ~2.5s)
///   gộp sang ngày mới thay vì bị vứt — đánh đổi nhỏ, ghi rõ ở đây.
#[derive(Default)]
pub struct TopchatPending {
    groups: HashMap<String, PendingGroup>,
}

impl TopchatPending {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ghi nhận 1 tin nhắn nhóm đã qua dedup của `uid` trong nhóm
    /// `thread_id`, ngày `today` (khóa `YYYY-MM-DD` giờ VN).
    /// Tin lệnh cũng đếm (như JS: mọi tin countable đều đếm).
    pub fn note_message(&mut self, thread_id: &str, uid: &str, today: &str) {
        let group = self.groups.entry(thread_id.to_string()).or_insert_with(|| {
            PendingGroup {
                date: today.to_string(),
                counts: HashMap::new(),
            }
        });
        if group.date != today {
            // Đổi ngày khi batch chưa flush: giữ đếm, đóng dấu ngày mới
            // (xem ghi chú ở struct — tối đa ~2.5s đếm lệch ngày).
            group.date = today.to_string();
        }
        *group.counts.entry(uid.to_string()).or_insert(0) += 1;
    }

    /// Lấy hết đếm chờ flush của mọi nhóm (xóa khỏi pending).
    /// Trả về `(thread_id, date, counts)` cho từng nhóm có đếm.
    pub fn drain_all(&mut self) -> Vec<(String, String, HashMap<String, u64>)> {
        let groups = std::mem::take(&mut self.groups);
        groups
            .into_iter()
            .filter(|(_, g)| !g.counts.is_empty())
            .map(|(thread_id, g)| (thread_id, g.date, g.counts))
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

    /// Số nhóm đang có đếm chờ flush.
    pub fn pending_threads(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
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
        p.note_message("g1", "111", "2026-11-25");
        p.note_message("g1", "111", "2026-11-25");
        p.note_message("g1", "222", "2026-11-25");
        p.note_message("g2", "111", "2026-11-25");
        assert_eq!(p.pending_threads(), 2);
        let drained = p.drain_all();
        assert!(p.is_empty());
        assert_eq!(drained.len(), 2);
        let g1 = drained.iter().find(|(t, _, _)| t == "g1").unwrap();
        assert_eq!(g1.1, "2026-11-25");
        assert_eq!(g1.2.get("111"), Some(&2));
        assert_eq!(g1.2.get("222"), Some(&1));
        // Drain lần 2 rỗng.
        assert!(p.drain_all().is_empty());
    }

    #[test]
    fn topchat_pending_requeue_gop_lai() {
        let mut p = TopchatPending::new();
        p.note_message("g1", "111", "2026-11-25");
        let mut back = HashMap::new();
        back.insert("111".to_string(), 5u64);
        back.insert("222".to_string(), 1u64);
        p.requeue("g1", "2026-11-25", back);
        let drained = p.drain_all();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].2.get("111"), Some(&6));
        assert_eq!(drained[0].2.get("222"), Some(&1));
        // Requeue rỗng không tạo nhóm.
        p.requeue("g9", "2026-11-25", HashMap::new());
        assert!(p.is_empty());
    }

    #[test]
    fn topchat_pending_doi_ngay_giu_dem() {
        let mut p = TopchatPending::new();
        p.note_message("g1", "111", "2026-11-25");
        // Tin tới khi đã sang ngày mới mà batch cũ chưa flush:
        // giữ đếm, đóng dấu ngày mới (ghi chú ở struct).
        p.note_message("g1", "111", "2026-11-26");
        let drained = p.drain_all();
        assert_eq!(drained[0].1, "2026-11-26");
        assert_eq!(drained[0].2.get("111"), Some(&2));
    }
}
