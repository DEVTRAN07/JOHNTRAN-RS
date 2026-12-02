use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_ENTRIES: usize = 50_000;
const EVICTION_BATCH: usize = 2_500;

#[derive(Debug)]
struct FlushResult {
    bytes: usize,
    entries: usize,
    revision: u64,
    persisted_revision: u64,
    dirty: bool,
    wrote: bool,
    file_synced: bool,
    directory_synced: bool,
    durable: bool,
}

struct CacheState {
    entries: Map<String, Value>,
    versions: HashMap<String, u64>,
    order: VecDeque<(String, u64)>,
    sequence: u64,
    revision: u64,
    persisted_revision: u64,
    dirty: bool,
    file_path: PathBuf,
}

impl CacheState {
    fn load(file_path: PathBuf) -> Self {
        let mut state = Self {
            entries: Map::new(),
            versions: HashMap::new(),
            order: VecDeque::new(),
            sequence: 0,
            revision: 0,
            persisted_revision: 0,
            dirty: false,
            file_path,
        };

        if let Ok(contents) = fs::read_to_string(&state.file_path) {
            if let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(&contents) {
                for (key, value) in entries {
                    state.insert_loaded(key, value);
                }
            }
        }

        if state.evict_to_limit() > 0 {
            // Startup trimming changes the snapshot and must be persisted.
            state.mark_dirty();
        }
        state
    }

    fn next_version(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    fn mark_dirty(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.dirty = true;
    }

    fn insert_loaded(&mut self, key: String, value: Value) {
        let version = self.next_version();
        self.entries.insert(key.clone(), value);
        self.versions.insert(key.clone(), version);
        self.order.push_back((key, version));
    }

    fn upsert(&mut self, key: String, value: Value) {
        let version = self.next_version();
        self.entries.insert(key.clone(), value);
        self.versions.insert(key.clone(), version);
        self.order.push_back((key, version));
        self.mark_dirty();
        self.evict_to_limit();
    }

    fn delete(&mut self, key: &str) {
        if self.entries.shift_remove(key).is_some() {
            self.versions.remove(key);
            self.mark_dirty();
        }
    }

    /// Lấy NGUYÊN VẸN 1 entry theo key (`<thread_id>:<cliMsgId|msgId>`) —
    /// op `get` cho antirecall: `RecentMap` (5000 tin gần nhất toàn bot)
    /// miss thì tra worker (50k tin + snapshot đĩa) để vẫn khôi phục
    /// được tin cũ. Khác op `query` (chỉ trả metadata chuẩn hóa cho
    /// /delmsg): `get` trả đúng `Value` đã upsert (raw event đầy đủ
    /// `data`/`content`) để `cached_undo_value` dùng thẳng được.
    fn get(&self, key: &str) -> Option<Value> {
        self.entries.get(key).cloned()
    }

    fn evict_to_limit(&mut self) -> usize {
        if self.entries.len() <= MAX_ENTRIES {
            return 0;
        }

        let remove_count = (self.entries.len() - MAX_ENTRIES)
            .max(EVICTION_BATCH.min((MAX_ENTRIES as f64 * 0.05).ceil() as usize));
        let mut removed = 0usize;

        while removed < remove_count {
            let Some((key, version)) = self.order.pop_front() else {
                break;
            };
            if self.versions.get(&key).copied() == Some(version) {
                self.entries.shift_remove(&key);
                self.versions.remove(&key);
                removed += 1;
            }
        }

        removed
    }

    fn flush(&mut self) -> Result<FlushResult, String> {
        // A clean flush is still acknowledged, but does not serialize and
        // rewrite a potentially large 50k-entry file.
        if !self.dirty {
            return Ok(FlushResult {
                bytes: 0,
                entries: self.entries.len(),
                revision: self.revision,
                persisted_revision: self.persisted_revision,
                dirty: false,
                wrote: false,
                file_synced: true,
                directory_synced: cfg!(unix),
                durable: true,
            });
        }

        let snapshot_revision = self.revision;
        let serialized = serde_json::to_vec(&Value::Object(self.entries.clone()))
            .map_err(|error| format!("serialize failed: {error}"))?;

        let parent = self.file_path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|error| format!("mkdir failed: {error}"))?;

        let temp_path = PathBuf::from(format!(
            "{}.{}.{}.rust-tmp",
            self.file_path.display(),
            std::process::id(),
            snapshot_revision
        ));

        let write_result = (|| -> Result<(), String> {
            let mut output = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temp_path)
                .map_err(|error| format!("create temp file failed: {error}"))?;

            output.write_all(&serialized)
                .map_err(|error| format!("write temp file failed: {error}"))?;
            output.sync_all()
                .map_err(|error| format!("sync temp file failed: {error}"))?;
            drop(output);

            fs::rename(&temp_path, &self.file_path)
                .map_err(|error| format!("atomic rename failed: {error}"))?;

            // On Unix, syncing the parent directory makes the rename durable
            // across a sudden power loss, not merely visible to this process.
            #[cfg(unix)]
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| format!("sync parent directory failed: {error}"))?;

            Ok(())
        })();

        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            // Keep dirty=true and persisted_revision unchanged so the caller
            // can retry; a failed write must never be acknowledged as saved.
            return Err(error);
        }

        self.persisted_revision = snapshot_revision;
        self.dirty = self.revision != snapshot_revision;

        Ok(FlushResult {
            bytes: serialized.len(),
            entries: self.entries.len(),
            revision: self.revision,
            persisted_revision: self.persisted_revision,
            dirty: self.dirty,
            wrote: true,
            file_synced: true,
            directory_synced: cfg!(unix),
            durable: !self.dirty,
        })
    }
}

fn response(id: u64, result: Result<FlushResult, String>, elapsed_ms: f64) {
    let payload = match result {
        Ok(result) => json!({
            "id": id,
            "ok": true,
            "bytes": result.bytes,
            "entries": result.entries,
            "revision": result.revision,
            "persistedRevision": result.persisted_revision,
            "dirty": result.dirty,
            "wrote": result.wrote,
            "fileSynced": result.file_synced,
            "directorySynced": result.directory_synced,
            "durable": result.durable,
            "durationMs": elapsed_ms
        }),
        Err(error) => json!({
            "id": id,
            "ok": false,
            "error": error,
            "durationMs": elapsed_ms
        }),
    };
    println!("{payload}");
    let _ = io::stdout().flush();
}

fn stats_response(id: u64, cache: &CacheState, elapsed_ms: f64) {
    let payload = json!({
        "id": id,
        "ok": true,
        "entries": cache.entries.len(),
        "revision": cache.revision,
        "persistedRevision": cache.persisted_revision,
        "dirty": cache.dirty,
        "durationMs": elapsed_ms
    });
    println!("{payload}");
    let _ = io::stdout().flush();
}

// ===========================================================================
// Op "query" — tra tin gần đây cho /delmsg (và antirecall sau này).
// Ngữ nghĩa lọc khớp hàm `get_recent_messages` trong
// crates/commands/src/eventcmds.rs (không sửa file đó):
//   đúng thread → đúng người gửi (nếu có) → trong cửa sổ thời gian
//   [since_ms, now] → đủ msgId/cliMsgId → dedup theo cliMsgId
//   (tin sau GHI ĐÈ tin trước, giữ thứ tự xuất hiện lần đầu như JS Map)
//   → sắp mới → cũ theo timestamp → lấy tối đa limit.
// KHÁC BIỆT DUY NHẤT so với get_recent_messages: query KHÔNG lọc theo
// thread_type (nhóm = 1). Worker cache là tầng lưu trữ chung, không biết
// lệnh nào gọi; delmsg vẫn tự lọc type nhóm ở phía router/eventcmds
// (nó đã làm vậy trong get_recent_messages). Trả về object đã chuẩn hóa
// để router dùng thẳng cho delete_message, không phải parse lại.
// ===========================================================================

/// Giới hạn mặc định / tối đa của 1 lần query (tránh trả JSON hàng MB).
const DEFAULT_QUERY_LIMIT: usize = 100;
const MAX_QUERY_LIMIT: usize = 1_000;

/// Ép Value thành i64: số, hoặc chuỗi số (JS `Number(...)`).
fn value_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

/// Ép Value thành chuỗi: string giữ nguyên, số → to_string (JS `String(...)`).
fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Số ngày kể từ 1970-01-01 (thuật toán civil-from-days của Howard Hinnant
/// — cùng cách eventcmds.rs tính, không cần chrono).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse chuỗi ISO 8601 (`Date.parse` của JS, bản rút gọn — y hệt
/// eventcmds.rs): `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM[:SS[.sss]]`, zone `Z` /
/// `±HH:MM` / `±HHMM` / `±HH`, hoặc không zone (coi như UTC).
/// Chuỗi không phải ISO → None.
fn parse_iso8601_to_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if !s.is_ascii() || s.len() < 10 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (mut hour, mut minute, mut second, mut millis) = (0i64, 0i64, 0i64, 0i64);
    let mut offset_ms: i64 = 0;
    let mut rest = &s[10..];
    if !rest.is_empty() {
        let sep = rest.as_bytes()[0];
        if sep != b'T' && sep != b't' && sep != b' ' {
            return None;
        }
        rest = &rest[1..];
        if rest.len() < 5 || rest.as_bytes()[2] != b':' {
            return None;
        }
        hour = rest[0..2].parse().ok()?;
        minute = rest[3..5].parse().ok()?;
        if hour > 23 || minute > 59 {
            return None;
        }
        rest = &rest[5..];
        if let Some(r) = rest.strip_prefix(':') {
            if r.len() < 2 {
                return None;
            }
            second = r[0..2].parse().ok()?;
            if second > 59 {
                return None;
            }
            rest = &r[2..];
        }
        if let Some(r) = rest.strip_prefix('.') {
            let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                return None;
            }
            let mut frac = digits.clone();
            while frac.len() < 3 {
                frac.push('0');
            }
            millis = frac[..3].parse().ok()?;
            rest = &r[digits.len()..];
        }
        if !rest.is_empty() {
            if rest == "Z" || rest == "z" {
                offset_ms = 0;
            } else {
                let (sign, r) = match rest.as_bytes()[0] {
                    b'+' => (1i64, &rest[1..]),
                    b'-' => (-1i64, &rest[1..]),
                    _ => return None,
                };
                let (oh, om) = if r.len() == 2 {
                    (r.parse::<i64>().ok()?, 0i64)
                } else if r.len() == 4 {
                    (
                        r[0..2].parse::<i64>().ok()?,
                        r[2..4].parse::<i64>().ok()?,
                    )
                } else if r.len() == 5 && r.as_bytes()[2] == b':' {
                    (
                        r[0..2].parse::<i64>().ok()?,
                        r[3..5].parse::<i64>().ok()?,
                    )
                } else {
                    return None;
                };
                if oh > 23 || om > 59 {
                    return None;
                }
                offset_ms = sign * (oh * 3_600_000 + om * 60_000);
            }
        }
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000 + millis - offset_ms)
}

/// Chuẩn hóa timestamp như JS `getTimestampMs` (delmsg.js): số giây
/// (< 1e12) → ×1000, mili-giây → giữ, > 1e14 → ÷1000; không phải số →
/// `Date.parse(timestamp || timestampString)`; parse không được → 0.
fn normalize_timestamp_ms(timestamp: Option<&Value>, timestamp_string: Option<&str>) -> i64 {
    if let Some(v) = timestamp {
        let num = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(t) = num.filter(|f| f.is_finite() && *f > 0.0) {
            if t < 1e12 {
                return (t * 1000.0) as i64;
            }
            if t > 1e14 {
                return (t / 1000.0) as i64;
            }
            return t as i64;
        }
        if let Value::String(s) = v {
            if let Some(ms) = parse_iso8601_to_ms(s) {
                return ms;
            }
        }
    }
    match timestamp_string {
        Some(s) if !s.trim().is_empty() => parse_iso8601_to_ms(s).unwrap_or(0),
        _ => 0,
    }
}

/// 1 tin đã rút gọn từ entry cache, đủ field để delmsg lọc + xóa.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QueriedMessage {
    key: String,
    msg_id: String,
    cli_msg_id: String,
    uid_from: String,
    thread_id: String,
    timestamp_ms: i64,
    thread_type: Option<i64>,
}

impl QueriedMessage {
    fn to_json(&self) -> Value {
        json!({
            "key": self.key,
            "msgId": self.msg_id,
            "cliMsgId": self.cli_msg_id,
            "uidFrom": self.uid_from,
            "threadId": self.thread_id,
            "timestampMs": self.timestamp_ms,
            "threadType": self.thread_type,
        })
    }
}

/// Rút 1 entry cache thành tin nhắn — y hệt `cached_message_from_value`
/// trong eventcmds.rs. Trả None khi thiếu `msgId` hoặc `cliMsgId`.
fn extract_message(key: &str, entry: &Value) -> Option<QueriedMessage> {
    let data = entry.get("data").unwrap_or(entry);
    let msg_id = data.get("msgId").and_then(value_to_string)?;
    let cli_msg_id = data.get("cliMsgId").and_then(value_to_string)?;
    let uid_from = data
        .get("uidFrom")
        .and_then(value_to_string)
        .unwrap_or_default();
    let thread_id = entry
        .get("threadId")
        .and_then(value_to_string)
        .or_else(|| data.get("threadId").and_then(value_to_string))
        .or_else(|| data.get("idTo").and_then(value_to_string))
        .unwrap_or_default();
    let thread_type = entry
        .get("type")
        .and_then(value_to_i64)
        .or_else(|| data.get("type").and_then(value_to_i64));
    let timestamp_ms = normalize_timestamp_ms(
        data.get("timestamp").or_else(|| data.get("ts")),
        data.get("timestampString").and_then(|v| v.as_str()),
    );
    Some(QueriedMessage {
        key: key.to_string(),
        msg_id,
        cli_msg_id,
        uid_from,
        thread_id,
        timestamp_ms,
        thread_type,
    })
}

/// Tham số op "query" đã parse xong.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QueryParams {
    thread_id: String,
    uid_from: Option<String>,
    since_ms: Option<i64>,
    limit: usize,
}

/// Parse request query. `thread_id` bắt buộc (rỗng → lỗi);
/// `uid_from`/`since_ms` tùy chọn (chuỗi rỗng = không lọc);
/// `limit` thiếu/sai/<=0 → 100, kẹp tối đa 1000.
fn parse_query_request(request: &Value) -> Result<QueryParams, String> {
    let thread_id = request
        .get("thread_id")
        .and_then(value_to_string)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "query requires thread_id".to_string())?;
    let uid_from = request
        .get("uid_from")
        .and_then(value_to_string)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let since_ms = request.get("since_ms").and_then(value_to_i64);
    let limit = request
        .get("limit")
        .and_then(value_to_i64)
        .filter(|n| *n > 0)
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .min(MAX_QUERY_LIMIT);
    Ok(QueryParams {
        thread_id,
        uid_from,
        since_ms,
        limit,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl CacheState {
    /// Tra tin khớp tham số. Duyệt entries theo thứ tự chèn lần đầu
    /// (serde_json Map có preserve_order — đúng ngữ nghĩa JS Map mà
    /// get_recent_messages dựa vào), lọc thread → người gửi → cửa sổ
    /// [since_ms, now], dedup theo cliMsgId (sau ghi đè trước), sắp
    /// mới → cũ (sort ổn định nên bằng timestamp thì giữ thứ tự chèn),
    /// lấy tối đa limit.
    fn query(&self, params: &QueryParams, now: i64) -> Vec<Value> {
        let mut by_client: HashMap<String, QueriedMessage> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for (key, entry) in self.entries.iter() {
            let Some(m) = extract_message(key, entry) else {
                continue;
            };
            if m.thread_id != params.thread_id {
                continue;
            }
            if let Some(uid) = &params.uid_from {
                if m.uid_from != *uid {
                    continue;
                }
            }
            if let Some(since) = params.since_ms {
                if m.timestamp_ms < since {
                    continue;
                }
            }
            if m.timestamp_ms > now {
                continue;
            }
            if !by_client.contains_key(&m.cli_msg_id) {
                order.push(m.cli_msg_id.clone());
            }
            by_client.insert(m.cli_msg_id.clone(), m);
        }
        let mut out: Vec<QueriedMessage> = order
            .into_iter()
            .filter_map(|k| by_client.remove(&k))
            .collect();
        out.sort_by(|a, b| b.timestamp_ms.cmp(&a.timestamp_ms));
        out.truncate(params.limit);
        out.iter().map(QueriedMessage::to_json).collect()
    }
}

fn query_response(id: u64, messages: Vec<Value>, elapsed_ms: f64) {
    let count = messages.len();
    let payload = json!({
        "id": id,
        "ok": true,
        "messages": messages,
        "count": count,
        "durationMs": elapsed_ms
    });
    println!("{payload}");
    let _ = io::stdout().flush();
}

fn query_error_response(id: u64, error: String, elapsed_ms: f64) {
    let payload = json!({
        "id": id,
        "ok": false,
        "error": error,
        "durationMs": elapsed_ms
    });
    println!("{payload}");
    let _ = io::stdout().flush();
}

/// Trả lời op `get`: `found=false` thì không có trường `value`.
fn get_response(id: u64, value: Option<Value>, elapsed_ms: f64) {
    let payload = match value {
        Some(value) => json!({
            "id": id,
            "ok": true,
            "found": true,
            "value": value,
            "durationMs": elapsed_ms
        }),
        None => json!({
            "id": id,
            "ok": true,
            "found": false,
            "durationMs": elapsed_ms
        }),
    };
    println!("{payload}");
    let _ = io::stdout().flush();
}

fn main() {
    let Some(file_arg) = env::args_os().nth(1) else {
        eprintln!("usage: message-cache <cache-file>");
        std::process::exit(2);
    };

    let mut cache = CacheState::load(PathBuf::from(file_arg));
    let stdin = io::stdin();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }

        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            eprintln!("ignored malformed cache command");
            continue;
        };

        match request.get("op").and_then(Value::as_str).unwrap_or("") {
            "batch" => {
                if let Some(mutations) = request.get("mutations").and_then(Value::as_array) {
                    for mutation in mutations {
                        let key = mutation.get("key").and_then(Value::as_str);
                        match (mutation.get("op").and_then(Value::as_str).unwrap_or(""), key) {
                            ("upsert", Some(key)) => {
                                if let Some(value) = mutation.get("value") {
                                    cache.upsert(key.to_string(), value.clone());
                                }
                            }
                            ("delete", Some(key)) => cache.delete(key),
                            _ => {}
                        }
                    }
                }
            }
            "upsert" => {
                let key = request.get("key").and_then(Value::as_str);
                let value = request.get("value");
                if let (Some(key), Some(value)) = (key, value) {
                    cache.upsert(key.to_string(), value.clone());
                }
            }
            "delete" => {
                if let Some(key) = request.get("key").and_then(Value::as_str) {
                    cache.delete(key);
                }
            }
            "flush" => {
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                let result = cache.flush();
                response(id, result, started.elapsed().as_secs_f64() * 1000.0);
            }
            "stats" => {
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                stats_response(id, &cache, started.elapsed().as_secs_f64() * 1000.0);
            }
            "query" => {
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                match parse_query_request(&request) {
                    Ok(params) => {
                        let messages = cache.query(&params, now_ms());
                        query_response(id, messages, started.elapsed().as_secs_f64() * 1000.0);
                    }
                    Err(error) => {
                        query_error_response(id, error, started.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
            "get" => {
                // Op `get` cho antirecall: lấy nguyên vẹn 1 tin theo key
                // `<thread_id>:<cliMsgId|msgId>` (key thiếu/rỗng → found=false,
                // không lỗi — RecentMap miss đã là trường hợp thường).
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                let value = request
                    .get("key")
                    .and_then(Value::as_str)
                    .and_then(|key| cache.get(key));
                get_response(id, value, started.elapsed().as_secs_f64() * 1000.0);
            }
            _ => {
                eprintln!("ignored unknown cache command");
            }
        }
    }

    // The Node process writes its authoritative in-memory snapshot during its
    // exit handler. Do not write again here: a late sidecar snapshot must never
    // overwrite that newer shutdown snapshot.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "message-cache-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("test directory should be created");
        dir
    }

    #[test]
    fn upsert_refreshes_key_and_eviction_is_bounded() {
        let dir = test_dir("eviction");
        let file = dir.join("cache.json");
        let mut cache = CacheState::load(file);
        for index in 0..(MAX_ENTRIES + 1) {
            cache.upsert(format!("message-{index}"), json!({"id": index}));
        }
        assert!(cache.entries.len() <= MAX_ENTRIES);
        assert!(!cache.entries.contains_key("message-0"));
        assert!(cache.entries.contains_key(&format!("message-{}", MAX_ENTRIES)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn get_tra_nguyen_ven_entry_da_upsert() {
        let dir = test_dir("get");
        let mut cache = CacheState::load(dir.join("cache.json"));
        let raw = json!({"data": {"msgId": "m1", "cliMsgId": "c1", "uidFrom": "u1", "msgType": "webchat", "content": "hello"}});
        cache.upsert("tA:c1".to_string(), raw.clone());
        // Trả đúng Value đã upsert (không chuẩn hóa/metadata như query).
        assert_eq!(cache.get("tA:c1"), Some(raw));
        assert_eq!(cache.get("tA:khong-co"), None);
        assert_eq!(cache.get(""), None);
        cache.delete("tA:c1");
        assert_eq!(cache.get("tA:c1"), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn latest_update_survives_old_lru_ticket() {
        let dir = test_dir("latest");
        let mut cache = CacheState::load(dir.join("cache.json"));
        cache.upsert("same".to_string(), json!({"value": 1}));
        cache.upsert("same".to_string(), json!({"value": 2}));
        let result = cache.flush().expect("flush should succeed");
        assert_eq!(result.entries, 1);
        assert_eq!(result.revision, result.persisted_revision);
        assert_eq!(cache.entries.get("same").and_then(|v| v.get("value")).and_then(Value::as_i64), Some(2));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn durable_flush_acknowledges_the_exact_revision_and_skips_clean_rewrites() {
        let dir = test_dir("durable");
        let file = dir.join("cache.json");
        let mut cache = CacheState::load(file.clone());

        cache.upsert("first".to_string(), json!({"value": 1}));
        cache.upsert("second".to_string(), json!({"value": 2}));
        cache.delete("missing");
        assert_eq!(cache.revision, 2);
        assert!(cache.dirty);

        let result = cache.flush().expect("durable flush should succeed");
        assert!(result.wrote);
        assert!(result.file_synced);
        assert!(result.durable);
        assert!(!result.dirty);
        assert_eq!(result.revision, 2);
        assert_eq!(result.persisted_revision, 2);

        let persisted: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(persisted["first"]["value"], 1);
        assert_eq!(persisted["second"]["value"], 2);

        let clean = cache.flush().expect("clean flush should be acknowledged");
        assert!(!clean.wrote);
        assert_eq!(clean.bytes, 0);
        assert_eq!(clean.revision, result.revision);
        assert_eq!(clean.persisted_revision, result.persisted_revision);
        assert!(clean.durable);

        let reloaded = CacheState::load(file);
        assert_eq!(reloaded.entries.len(), 2);
        assert!(!reloaded.dirty);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_atomic_write_keeps_revision_dirty_for_retry() {
        let dir = test_dir("failed-write");
        let file_path = dir.join("cache.json");
        fs::create_dir_all(&file_path).expect("target directory should be created");
        fs::write(file_path.join("keep.txt"), "keep").unwrap();

        let mut cache = CacheState::load(file_path.clone());
        cache.upsert("pending".to_string(), json!({"value": true}));
        let revision = cache.revision;

        assert!(cache.flush().is_err());
        assert!(cache.dirty, "failed persistence must remain dirty");
        assert_eq!(cache.persisted_revision, 0);
        assert_eq!(cache.revision, revision);
        assert!(file_path.join("keep.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }

    // --- op "query" ---

    /// 1 tin dạng Zalo event lồng trong `data` (dạng cache thật).
    fn nested_msg(cli: &str, msg: &str, uid: &str, thread: &str, ts: i64) -> Value {
        json!({"data": {"msgId": msg, "cliMsgId": cli, "uidFrom": uid, "threadId": thread, "timestamp": ts, "type": 1}})
    }

    const NOW: i64 = 1_800_000_000_000;

    fn query_params(thread: &str) -> QueryParams {
        QueryParams {
            thread_id: thread.to_string(),
            uid_from: None,
            since_ms: None,
            limit: 100,
        }
    }

    #[test]
    fn query_filters_by_thread_user_and_time_window() {
        let dir = test_dir("query-filter");
        let mut cache = CacheState::load(dir.join("cache.json"));
        cache.upsert("k1".into(), nested_msg("c1", "m1", "u1", "tA", NOW - 1_000));
        cache.upsert("k2".into(), nested_msg("c2", "m2", "u2", "tA", NOW - 2_000));
        cache.upsert("k3".into(), nested_msg("c3", "m3", "u1", "tB", NOW - 500));
        cache.upsert("k4".into(), nested_msg("c4", "m4", "u1", "tA", NOW - 100_000));

        // Đúng thread + đúng người + trong cửa sổ.
        let p = QueryParams {
            thread_id: "tA".into(),
            uid_from: Some("u1".into()),
            since_ms: Some(NOW - 10_000),
            limit: 10,
        };
        let out = cache.query(&p, NOW);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["msgId"], "m1");

        // Không lọc người → cả 2 tin trong cửa sổ của tA, mới → cũ.
        let p = QueryParams {
            thread_id: "tA".into(),
            uid_from: None,
            since_ms: Some(NOW - 10_000),
            limit: 10,
        };
        let out = cache.query(&p, NOW);
        assert_eq!(
            out.iter().map(|v| v["msgId"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );

        // Thread khác.
        let out = cache.query(&query_params("tB"), NOW);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["msgId"], "m3");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn query_orders_newest_first_and_respects_limit() {
        let dir = test_dir("query-order");
        let mut cache = CacheState::load(dir.join("cache.json"));
        // Chèn lộn xộn để chứng minh kết quả sắp theo timestamp, không theo thứ tự chèn.
        cache.upsert("k1".into(), nested_msg("c1", "m1", "u1", "tA", NOW - 5_000));
        cache.upsert("k2".into(), nested_msg("c2", "m2", "u1", "tA", NOW - 1_000));
        cache.upsert("k3".into(), nested_msg("c3", "m3", "u1", "tA", NOW - 3_000));
        cache.upsert("k4".into(), nested_msg("c4", "m4", "u1", "tA", NOW - 2_000));
        cache.upsert("k5".into(), nested_msg("c5", "m5", "u1", "tA", NOW - 4_000));

        let mut p = query_params("tA");
        p.limit = 3;
        let out = cache.query(&p, NOW);
        assert_eq!(
            out.iter().map(|v| v["msgId"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["m2", "m4", "m3"]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn query_dedups_by_cli_msg_id_later_overwrites() {
        let dir = test_dir("query-dedup");
        let mut cache = CacheState::load(dir.join("cache.json"));
        cache.upsert("k1".into(), nested_msg("c1", "m1-old", "u1", "tA", NOW - 100));
        cache.upsert("k2".into(), nested_msg("c2", "m2", "u1", "tA", NOW - 200));
        // Cùng cliMsgId, upsert sau ghi đè (key khác nhưng cùng cliMsgId).
        cache.upsert("k3".into(), nested_msg("c1", "m1-new", "u1", "tA", NOW - 50));

        let out = cache.query(&query_params("tA"), NOW);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["msgId"], "m1-new");
        assert_eq!(out[0]["timestampMs"], NOW - 50);
        assert_eq!(out[1]["msgId"], "m2");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn query_skips_entries_missing_ids_and_future_messages() {
        let dir = test_dir("query-skip");
        let mut cache = CacheState::load(dir.join("cache.json"));
        cache.upsert("k1".into(), json!({"data": {"cliMsgId": "c1", "uidFrom": "u1", "threadId": "tA", "timestamp": NOW - 100}}));
        cache.upsert("k2".into(), json!({"data": {"msgId": "m2", "uidFrom": "u1", "threadId": "tA", "timestamp": NOW - 100}}));
        cache.upsert("k3".into(), nested_msg("c3", "m3", "u1", "tA", NOW + 60_000));
        cache.upsert("k4".into(), nested_msg("c4", "m4", "u1", "tA", NOW - 100));

        let out = cache.query(&query_params("tA"), NOW);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["msgId"], "m4");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn query_normalizes_second_and_iso_timestamps() {
        let dir = test_dir("query-ts");
        let mut cache = CacheState::load(dir.join("cache.json"));
        // Timestamp dạng giây → ×1000.
        cache.upsert(
            "k1".into(),
            json!({"data": {"msgId": "m1", "cliMsgId": "c1", "uidFrom": "u1", "threadId": "tA", "timestamp": NOW / 1000, "type": 1}}),
        );
        // Timestamp dạng chuỗi ISO (timestampString).
        cache.upsert(
            "k2".into(),
            json!({"data": {"msgId": "m2", "cliMsgId": "c2", "uidFrom": "u1", "threadId": "tA", "timestampString": "2027-01-15T00:00:00Z", "type": 1}}),
        );
        // Entry phẳng, không có wrapper `data`.
        cache.upsert(
            "k3".into(),
            json!({"msgId": "m3", "cliMsgId": "c3", "uidFrom": "u1", "threadId": "tA", "timestamp": NOW - 100, "type": 1}),
        );

        let p = QueryParams {
            thread_id: "tA".into(),
            uid_from: None,
            since_ms: Some(NOW - 1_000),
            limit: 10,
        };
        let out = cache.query(&p, NOW);
        // m1 (giây → đúng NOW) và m3 khớp cửa sổ; m2 là 2027-01-15, sau NOW nên bị loại.
        assert_eq!(
            out.iter().map(|v| v["msgId"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["m1", "m3"]
        );
        assert_eq!(out[0]["timestampMs"], NOW);

        // Riêng ISO parse: 1970-01-01T00:00:00Z = 0, +1 ngày = 86400000.
        assert_eq!(parse_iso8601_to_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso8601_to_ms("1970-01-02T00:00:00Z"), Some(86_400_000));
        assert_eq!(parse_iso8601_to_ms("không phải ngày"), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parse_query_request_defaults_and_errors() {
        assert!(parse_query_request(&json!({})).is_err());
        assert!(parse_query_request(&json!({"thread_id": "  "})).is_err());
        assert!(parse_query_request(&json!({"thread_id": 123})).is_ok());

        let p = parse_query_request(&json!({"thread_id": "tA"})).unwrap();
        assert_eq!(p.limit, DEFAULT_QUERY_LIMIT);
        assert_eq!(p.uid_from, None);
        assert_eq!(p.since_ms, None);

        let p = parse_query_request(&json!({"thread_id": "tA", "limit": 0})).unwrap();
        assert_eq!(p.limit, DEFAULT_QUERY_LIMIT);
        let p = parse_query_request(&json!({"thread_id": "tA", "limit": 5000})).unwrap();
        assert_eq!(p.limit, MAX_QUERY_LIMIT);
        let p = parse_query_request(&json!({"thread_id": "tA", "limit": 5})).unwrap();
        assert_eq!(p.limit, 5);

        let p = parse_query_request(&json!({"thread_id": "tA", "uid_from": ""})).unwrap();
        assert_eq!(p.uid_from, None);
        let p = parse_query_request(&json!({"thread_id": "tA", "since_ms": "1700000000000"})).unwrap();
        assert_eq!(p.since_ms, Some(1_700_000_000_000));
    }
}
