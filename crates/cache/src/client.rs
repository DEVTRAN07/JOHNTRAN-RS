//! Client library nói chuyện với worker cache tin nhắn (`message-cache`).
//!
//! Worker là tiến trình con giao tiếp qua stdin/stdout bằng JSON 1 dòng
//! (xem `main.rs` — client này KHÔNG đổi protocol, chỉ bọc lại để
//! router/listen dùng thay vì tự viết JSON tay).
//!
//! ## Protocol (tóm tắt, chi tiết trong `main.rs`)
//! - Fire-and-forget (worker KHÔNG trả response, client chỉ ghi rồi flush):
//!   `batch` (nhiều upsert/delete trong 1 lần), `upsert` (1 tin),
//!   `delete` (1 key).
//! - Request/response (worker trả 1 dòng JSON `{id, ok, ...}`):
//!   `flush`, `stats`, `query`. Response lỗi: `{id, ok: false, error}`.
//! - Worker khởi động: `message-cache <cache-file>`; tự thoát khi
//!   stdin đóng (EOF).
//!
//! ## Hành vi khi worker chết
//! - Phát hiện qua `try_wait()` trước mỗi lần gọi, hoặc qua lỗi ghi/đọc.
//! - Tự restart tối đa 3 lần liên tiếp trong 1 lần gọi; quá 3 lần thì trả
//!   lỗi rõ (`RestartFailed` / `WorkerDied`) thay vì lặp vô hạn.
//! - Worker mới load lại dữ liệu từ file cache trên đĩa — dữ liệu upsert
//!   mà chưa `flush()` thì mất khi worker chết. Gọi `flush()` định kỳ
//!   (hoặc trước `shutdown()`) để bền dữ liệu.
//! - Timeout mỗi request có response là 5 giây; quá hạn thì kill worker
//!   và trả `Timeout` ngay (không retry trong cùng 1 lần gọi — lần gọi
//!   sau sẽ spawn worker mới và thử lại).
//!
//! Client chỉ nhận 1 request tại 1 thời điểm (`&mut self`), không
//! thread-safe — nếu nhiều thread cùng dùng thì bọc ngoài bằng `Mutex`.

use serde_json::{json, Value};
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Timeout chờ response cho 1 request có trả lời (flush/stats/query).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Số lần restart liên tiếp tối đa trong 1 lần gọi trước khi trả lỗi.
pub const MAX_CONSECUTIVE_RESTARTS: usize = 3;

/// Chờ tối đa bấy lâu để worker cũ thoát hẳn trước khi kill (shutdown).
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);

/// Lỗi client cache — mọi lỗi đều có message rõ để router log/báo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheClientError {
    /// Lỗi I/O hệ thống (spawn worker, ghi stdin...).
    Io(String),
    /// Không nhận được response trong 5 giây.
    Timeout { op: &'static str },
    /// Worker đã chết và restart không cứu được trong lần gọi này.
    WorkerDied,
    /// Restart thất bại đủ 3 lần liên tiếp.
    RestartFailed { attempts: usize, reason: String },
    /// Worker trả `{ok: false, error}`.
    WorkerError(String),
    /// Response không đúng protocol (không phải JSON, sai id...).
    Protocol(String),
}

impl fmt::Display for CacheClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "lỗi I/O cache: {msg}"),
            Self::Timeout { op } => write!(f, "hết thời gian chờ response op {op} (5s)"),
            Self::WorkerDied => write!(f, "worker cache đã chết và restart không thành công"),
            Self::RestartFailed { attempts, reason } => {
                write!(f, "restart worker cache thất bại {attempts} lần liên tiếp: {reason}")
            }
            Self::WorkerError(msg) => write!(f, "worker cache báo lỗi: {msg}"),
            Self::Protocol(msg) => write!(f, "response worker cache sai protocol: {msg}"),
        }
    }
}

impl std::error::Error for CacheClientError {}

/// 1 tin nhắn đã chuẩn hóa trả về từ op `query` — đủ field để
/// router dùng thẳng cho `delete_message`, không phải parse lại.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMessage {
    pub key: String,
    pub msg_id: String,
    pub cli_msg_id: String,
    pub uid_from: String,
    pub thread_id: String,
    pub timestamp_ms: i64,
    pub thread_type: Option<i64>,
}

/// Kết quả op `stats`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheStats {
    pub entries: usize,
    pub revision: u64,
    pub persisted_revision: u64,
    pub dirty: bool,
}

/// Kết quả op `flush`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlushInfo {
    pub bytes: usize,
    pub entries: usize,
    pub revision: u64,
    pub persisted_revision: u64,
    pub dirty: bool,
    pub wrote: bool,
    pub file_synced: bool,
    pub directory_synced: bool,
    pub durable: bool,
}

fn as_u64(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

fn as_usize(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}

fn as_bool(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

fn parse_cached_message(v: &Value) -> Option<CachedMessage> {
    let msg_id = v.get("msgId")?.as_str()?.to_string();
    let cli_msg_id = v.get("cliMsgId")?.as_str()?.to_string();
    Some(CachedMessage {
        key: v
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        msg_id,
        cli_msg_id,
        uid_from: v
            .get("uidFrom")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        thread_id: v
            .get("threadId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        timestamp_ms: v.get("timestampMs").and_then(Value::as_i64).unwrap_or(0),
        thread_type: v.get("threadType").and_then(Value::as_i64),
    })
}

fn parse_flush_info(v: &Value) -> FlushInfo {
    FlushInfo {
        bytes: v.get("bytes").map(as_usize).unwrap_or(0),
        entries: v.get("entries").map(as_usize).unwrap_or(0),
        revision: v.get("revision").map(as_u64).unwrap_or(0),
        persisted_revision: v.get("persistedRevision").map(as_u64).unwrap_or(0),
        dirty: v.get("dirty").map(as_bool).unwrap_or(false),
        wrote: v.get("wrote").map(as_bool).unwrap_or(false),
        file_synced: v.get("fileSynced").map(as_bool).unwrap_or(false),
        directory_synced: v.get("directorySynced").map(as_bool).unwrap_or(false),
        durable: v.get("durable").map(as_bool).unwrap_or(false),
    }
}

enum ReadError {
    Timeout,
    Closed(String),
}

/// 1 tiến trình worker đang chạy + luồng đọc stdout của nó.
/// (Impl `Debug` tay vì `mpsc::Receiver` không có `Debug`.)
struct ChildHandle {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Result<String, String>>,
    reader: Option<JoinHandle<()>>,
}

impl fmt::Debug for ChildHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildHandle")
            .field("pid", &self.child.id())
            .finish_non_exhaustive()
    }
}

impl ChildHandle {
    fn spawn(bin_path: &Path, cache_file: &Path) -> Result<Self, CacheClientError> {
        let mut child = Command::new(bin_path)
            .arg(cache_file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Worker chỉ ghi stderr khi nhận dòng sai/không rõ — từ client
            // này thì không xảy ra; null để không spam log của bot.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                CacheClientError::Io(format!(
                    "không spawn được worker cache {bin_path:?}: {error}"
                ))
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CacheClientError::Io("worker cache không có stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CacheClientError::Io("worker cache không có stdout".to_string()))?;
        let (tx, lines) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut buffered = BufReader::new(stdout).lines();
            loop {
                match buffered.next() {
                    Some(Ok(line)) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Some(Err(error)) => {
                        let _ = tx.send(Err(format!("lỗi đọc stdout worker: {error}")));
                        break;
                    }
                    None => {
                        let _ = tx.send(Err("worker đã đóng stdout".to_string()));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            stdin: Some(stdin),
            lines,
            reader: Some(reader),
        })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stdin worker đã đóng")
        })?;
        stdin.write_all(line.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    fn read_line_timeout(&mut self, timeout: Duration) -> Result<String, ReadError> {
        match self.lines.recv_timeout(timeout) {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(message)) => Err(ReadError::Closed(message)),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(ReadError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ReadError::Closed(
                "luồng đọc stdout worker đã dừng".to_string(),
            )),
        }
    }

    /// Dừng lịch sự: đóng stdin để worker tự thoát khi đọc hết stdin,
    /// đợi tối đa 1s rồi kill. Luôn join luồng đọc.
    fn shutdown(mut self) {
        let _ = self.stdin.take();
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    /// Kill ngay rồi đợi reaping + join luồng đọc.
    fn kill(mut self) {
        let _ = self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// Client cho worker cache tin nhắn (`message-cache`).
///
/// ```no_run
/// use cache::MessageCacheClient;
/// use serde_json::json;
///
/// let mut cache = MessageCacheClient::new(
///     "target/debug/message-cache",
///     "data/messages.json",
/// );
/// cache.spawn().unwrap();
/// cache.upsert_one(
///     "k1",
///     json!({"data": {"msgId": "m1", "cliMsgId": "c1", "uidFrom": "u1", "threadId": "t1", "timestamp": 1_700_000_000_000i64, "type": 1}}),
/// ).unwrap();
/// let recent = cache.query("t1", Some("u1"), None, 10).unwrap();
/// assert!(recent.is_empty() || recent[0].msg_id == "m1");
/// let info = cache.flush().unwrap();
/// assert!(info.durable);
/// cache.shutdown();
/// ```
#[derive(Debug)]
pub struct MessageCacheClient {
    bin_path: PathBuf,
    cache_file: PathBuf,
    handle: Option<ChildHandle>,
    next_id: u64,
}

impl MessageCacheClient {
    /// Tạo client. `bin_path` là đường dẫn tới binary `message-cache`
    /// (ví dụ `env!("CARGO_BIN_EXE_message_cache")` khi build cùng
    /// workspace, hoặc đường dẫn cạnh binary của bot khi deploy);
    /// `cache_file` là file snapshot JSON worker sẽ load/lưu.
    /// Chưa spawn worker — lần gọi đầu tiên tự spawn.
    pub fn new(bin_path: impl AsRef<Path>, cache_file: impl AsRef<Path>) -> Self {
        Self {
            bin_path: bin_path.as_ref().to_path_buf(),
            cache_file: cache_file.as_ref().to_path_buf(),
            handle: None,
            next_id: 0,
        }
    }

    /// Spawn worker ngay (không bắt buộc — lần gọi đầu tiên tự spawn).
    /// Gọi lại khi worker đang sống thì không làm gì.
    pub fn spawn(&mut self) -> Result<(), CacheClientError> {
        self.ensure_alive()
    }

    /// Worker còn sống không (không spawn mới).
    pub fn is_running(&mut self) -> bool {
        self.handle.as_mut().map(|h| h.alive()).unwrap_or(false)
    }

    /// PID của worker (phục vụ log/diagnostic; None khi chưa spawn).
    pub fn worker_pid(&mut self) -> Option<u32> {
        self.handle.as_mut().map(|h| h.child.id())
    }

    /// Upsert nhiều tin 1 lần (op `batch`). Rỗng → không làm gì.
    /// Fire-and-forget: không chờ worker xác nhận.
    pub fn upsert(&mut self, messages: &[(String, Value)]) -> Result<(), CacheClientError> {
        if messages.is_empty() {
            return Ok(());
        }
        let mutations: Vec<Value> = messages
            .iter()
            .map(|(key, value)| json!({"op": "upsert", "key": key, "value": value}))
            .collect();
        self.notify(json!({"op": "batch", "mutations": mutations}))
    }

    /// Upsert 1 tin (op `upsert`). Fire-and-forget.
    pub fn upsert_one(&mut self, key: &str, value: Value) -> Result<(), CacheClientError> {
        self.notify(json!({"op": "upsert", "key": key, "value": value}))
    }

    /// Xóa nhiều key 1 lần (op `batch`). Rỗng → không làm gì.
    /// Fire-and-forget: không chờ worker xác nhận.
    pub fn delete(&mut self, keys: &[&str]) -> Result<(), CacheClientError> {
        if keys.is_empty() {
            return Ok(());
        }
        let mutations: Vec<Value> = keys
            .iter()
            .map(|key| json!({"op": "delete", "key": key}))
            .collect();
        self.notify(json!({"op": "batch", "mutations": mutations}))
    }

    /// Xóa 1 key (op `delete`). Fire-and-forget.
    pub fn delete_one(&mut self, key: &str) -> Result<(), CacheClientError> {
        self.notify(json!({"op": "delete", "key": key}))
    }

    /// Tra tin gần đây (op `query`). `uid_from`/`since_ms` = None nghĩa là
    /// không lọc; `limit` = 0 thì worker dùng mặc định 100, tối đa 1000.
    /// Kết quả mới → cũ, đủ field để dùng thẳng cho `delete_message`.
    pub fn query(
        &mut self,
        thread_id: &str,
        uid_from: Option<&str>,
        since_ms: Option<i64>,
        limit: usize,
    ) -> Result<Vec<CachedMessage>, CacheClientError> {
        let payload = json!({
            "op": "query",
            "thread_id": thread_id,
            "uid_from": uid_from,
            "since_ms": since_ms,
            "limit": limit,
        });
        let response = self.call("query", payload)?;
        let messages = response
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(messages.iter().filter_map(parse_cached_message).collect())
    }

    /// Lấy NGUYÊN VẸN 1 tin đã upsert theo key
    /// (`<thread_id>:<cliMsgId|msgId>`, op `get`). Trả `None` khi key
    /// chưa có (kể cả key rỗng — worker trả `found=false`, không lỗi).
    /// Dùng cho antirecall: `RecentMap` miss thì tra worker để vẫn khôi
    /// phục được tin cũ (query chỉ trả metadata, không đủ nội dung).
    pub fn get(&mut self, key: &str) -> Result<Option<Value>, CacheClientError> {
        let payload = json!({"op": "get", "key": key});
        let response = self.call("get", payload)?;
        if response.get("found").and_then(Value::as_bool) == Some(true) {
            Ok(response.get("value").cloned())
        } else {
            Ok(None)
        }
    }

    /// Ghi snapshot ra đĩa (op `flush`).
    pub fn flush(&mut self) -> Result<FlushInfo, CacheClientError> {
        let response = self.call("flush", json!({"op": "flush"}))?;
        Ok(parse_flush_info(&response))
    }

    /// Số entry/revision hiện tại (op `stats`).
    pub fn stats(&mut self) -> Result<CacheStats, CacheClientError> {
        let response = self.call("stats", json!({"op": "stats"}))?;
        Ok(CacheStats {
            entries: response.get("entries").map(as_usize).unwrap_or(0),
            revision: response.get("revision").map(as_u64).unwrap_or(0),
            persisted_revision: response.get("persistedRevision").map(as_u64).unwrap_or(0),
            dirty: response.get("dirty").map(as_bool).unwrap_or(false),
        })
    }

    /// Dừng worker: đóng stdin (worker tự thoát khi stdin EOF), đợi tối
    /// đa 1s rồi kill. Nên gọi `flush()` trước để không mất dữ liệu
    /// chưa ghi đĩa.
    pub fn shutdown(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown();
        }
    }

    /// Đảm bảo worker đang sống: spawn lần đầu, hoặc dọn tiến trình cũ
    /// rồi spawn lại nếu đã chết. Lỗi spawn trả thẳng cho caller đếm
    /// số lần restart.
    fn ensure_alive(&mut self) -> Result<(), CacheClientError> {
        if let Some(handle) = self.handle.as_mut() {
            if handle.alive() {
                return Ok(());
            }
            // Worker đã chết: dọn tiến trình cũ rồi spawn lại.
            let old = self.handle.take().expect("handle vừa kiểm tra");
            old.shutdown();
        }
        let handle = ChildHandle::spawn(&self.bin_path, &self.cache_file)?;
        self.handle = Some(handle);
        Ok(())
    }

    fn kill_handle(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.kill();
        }
    }

    fn next_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        self.next_id
    }

    /// Gửi 1 request có response (flush/stats/query), có retry khi
    /// worker chết (tối đa 3 restart liên tiếp trong 1 lần gọi).
    /// Timeout 5s thì kill worker và trả lỗi ngay, không retry.
    fn call(&mut self, op: &'static str, mut payload: Value) -> Result<Value, CacheClientError> {
        let mut restarts = 0usize;
        loop {
            // 1. Đảm bảo worker đang sống (spawn lần đầu / restart nếu chết).
            if let Err(error) = self.ensure_alive() {
                restarts += 1;
                if restarts >= MAX_CONSECUTIVE_RESTARTS {
                    return Err(CacheClientError::RestartFailed {
                        attempts: restarts,
                        reason: error.to_string(),
                    });
                }
                continue;
            }

            // 2. Gắn id rồi ghi request.
            let id = self.next_id();
            payload["id"] = json!(id);
            let line = serde_json::to_string(&payload).map_err(|error| {
                CacheClientError::Protocol(format!("không serialize được request op {op}: {error}"))
            })?;
            let handle = self.handle.as_mut().expect("ensure_alive đã spawn worker");
            if let Err(error) = handle.write_line(&line) {
                let _ = error;
                self.kill_handle();
                restarts += 1;
                if restarts >= MAX_CONSECUTIVE_RESTARTS {
                    return Err(CacheClientError::WorkerDied);
                }
                continue;
            }

            // 3. Chờ 1 dòng response, tối đa 5s.
            let handle = self.handle.as_mut().expect("ensure_alive đã spawn worker");
            match handle.read_line_timeout(REQUEST_TIMEOUT) {
                Ok(line) => return Self::parse_response(&line, id, op),
                Err(ReadError::Timeout) => {
                    // Worker có thể đang bận (flush file 50k entry chẳng hạn);
                    // kill để tránh kẹt, trả lỗi ngay — lần gọi sau spawn lại.
                    self.kill_handle();
                    return Err(CacheClientError::Timeout { op });
                }
                Err(ReadError::Closed(message)) => {
                    self.kill_handle();
                    restarts += 1;
                    if restarts >= MAX_CONSECUTIVE_RESTARTS {
                        return Err(CacheClientError::Io(format!(
                            "worker đã chết (stdout đóng: {message})"
                        )));
                    }
                }
            }
        }
    }

    /// Gửi 1 request fire-and-forget (batch/upsert/delete): chỉ ghi rồi
    /// flush, không chờ response. Retry khi worker chết như `call`.
    fn notify(&mut self, payload: Value) -> Result<(), CacheClientError> {
        let mut restarts = 0usize;
        loop {
            if let Err(error) = self.ensure_alive() {
                restarts += 1;
                if restarts >= MAX_CONSECUTIVE_RESTARTS {
                    return Err(CacheClientError::RestartFailed {
                        attempts: restarts,
                        reason: error.to_string(),
                    });
                }
                continue;
            }
            let line = serde_json::to_string(&payload).map_err(|error| {
                CacheClientError::Protocol(format!("không serialize được request: {error}"))
            })?;
            let handle = self.handle.as_mut().expect("ensure_alive đã spawn worker");
            match handle.write_line(&line) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    let _ = error;
                    self.kill_handle();
                    restarts += 1;
                    if restarts >= MAX_CONSECUTIVE_RESTARTS {
                        return Err(CacheClientError::WorkerDied);
                    }
                }
            }
        }
    }

    /// Kiểm tra response: đúng JSON, đúng id, `ok: true`;
    /// `ok: false` → `WorkerError` với message của worker.
    fn parse_response(line: &str, expect_id: u64, op: &'static str) -> Result<Value, CacheClientError> {
        let value: Value = serde_json::from_str(line).map_err(|error| {
            CacheClientError::Protocol(format!("response của op {op} không phải JSON: {error}"))
        })?;
        let id = value.get("id").and_then(Value::as_u64).unwrap_or(u64::MAX);
        if id != expect_id {
            return Err(CacheClientError::Protocol(format!(
                "response op {op} sai id: nhận {id}, chờ {expect_id}"
            )));
        }
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("worker báo lỗi không rõ")
                .to_string();
            return Err(CacheClientError::WorkerError(message));
        }
        Ok(value)
    }
}

impl Drop for MessageCacheClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cache-client-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("test directory should be created");
        dir
    }

    /// Đường dẫn binary worker thật. `CARGO_BIN_EXE_...` do cargo set cho
    /// test target của package. Workspace JOHNTRAN-RS đặt target-dir ở
    /// `../johntran-target`; vẫn fallback `target/debug` cho cấu hình mặc định.
    fn worker_bin() -> PathBuf {
        if let Some(path) = option_env!("CARGO_BIN_EXE_message_cache") {
            return PathBuf::from(path);
        }
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let external_target = workspace.join("../johntran-target/debug/message-cache");
        if external_target.is_file() {
            return external_target;
        }
        workspace.join("target/debug/message-cache")
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    /// 1 tin dạng Zalo event lồng trong `data` (dạng cache thật).
    fn nested_msg(cli: &str, msg: &str, uid: &str, thread: &str, ts: i64) -> Value {
        json!({"data": {"msgId": msg, "cliMsgId": cli, "uidFrom": uid, "threadId": thread, "timestamp": ts, "type": 1}})
    }

    fn kill_pid(pid: u32) {
        let status = std::process::Command::new("kill")
            .arg("-9")
            .arg(pid.to_string())
            .status()
            .expect("lệnh kill phải chạy được");
        assert!(status.success(), "kill -9 {pid} phải thành công");
    }

    /// Worker giả không bao giờ trả lời (để test timeout 5s).
    fn fake_worker_script(dir: &Path) -> PathBuf {
        let path = dir.join("fake-worker.sh");
        fs::write(&path, "#!/bin/sh\nexec sleep 30\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// Đợi worker chết hẳn sau kill (client try_wait thấy được).
    fn wait_dead(client: &mut MessageCacheClient) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while client.is_running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!client.is_running(), "worker phải chết sau kill -9");
    }

    #[test]
    fn client_upsert_roi_query_ra_dung_tin() {
        let dir = test_dir("flow");
        let file = dir.join("cache.json");
        let mut client = MessageCacheClient::new(worker_bin(), file.clone());
        assert!(!client.is_running());
        assert_eq!(client.worker_pid(), None);

        client.spawn().expect("spawn worker phải thành công");
        assert!(client.is_running());
        let pid = client.worker_pid().unwrap();
        // Spawn lần 2 không tạo tiến trình mới.
        client.spawn().unwrap();
        assert_eq!(client.worker_pid(), Some(pid));

        let now = now_ms();
        client
            .upsert(&[
                ("k1".to_string(), nested_msg("c1", "m1", "u1", "tA", now - 1_000)),
                ("k2".to_string(), nested_msg("c2", "m2", "u2", "tA", now - 2_000)),
                ("k3".to_string(), nested_msg("c3", "m3", "u1", "tB", now - 500)),
            ])
            .expect("upsert batch phải thành công");
        client
            .upsert_one("k4", nested_msg("c4", "m4", "u1", "tA", now - 3_000))
            .unwrap();
        client.delete_one("k4").unwrap();

        // Query đúng thread, mới → cũ.
        let out = client.query("tA", None, None, 10).unwrap();
        assert_eq!(
            out.iter().map(|m| m.msg_id.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );
        assert_eq!(out[0].cli_msg_id, "c1");
        assert_eq!(out[0].thread_id, "tA");
        assert_eq!(out[0].timestamp_ms, now - 1_000);
        assert_eq!(out[0].thread_type, Some(1));
        // Lọc theo người gửi.
        let out = client.query("tA", Some("u1"), None, 10).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_id, "m1");
        // Thread khác.
        let out = client.query("tB", None, None, 10).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_id, "m3");
        // limit = 1 → chỉ tin mới nhất.
        let out = client.query("tA", None, None, 1).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_id, "m1");
        // limit = 0 → worker dùng mặc định 100.
        let out = client.query("tA", None, None, 0).unwrap();
        assert_eq!(out.len(), 2);

        // stats + flush + delete batch.
        let stats = client.stats().unwrap();
        assert_eq!(stats.entries, 3);
        assert!(stats.dirty);
        let flushed = client.flush().unwrap();
        assert!(flushed.wrote);
        assert!(flushed.durable);
        assert_eq!(flushed.entries, 3);
        let stats = client.stats().unwrap();
        assert!(!stats.dirty);
        assert_eq!(stats.persisted_revision, stats.revision);

        client.delete(&["k2"]).unwrap();
        let out = client.query("tA", None, None, 10).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_id, "m1");

        // upsert/delete rỗng không làm gì (không lỗi).
        client.upsert(&[]).unwrap();
        client.delete(&[]).unwrap();

        client.shutdown();
        assert!(!client.is_running());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn client_get_tra_nguyen_ven_tin_da_upsert() {
        let dir = test_dir("get");
        let file = dir.join("cache.json");
        let mut client = MessageCacheClient::new(worker_bin(), file.clone());
        client.spawn().expect("spawn worker phải thành công");
        let now = now_ms();
        let raw = nested_msg("c1", "m1", "u1", "tA", now - 1_000);
        client.upsert_one("tA:c1", raw.clone()).unwrap();
        // get trả đúng Value đã upsert (đủ data/content cho antirecall),
        // khác query chỉ trả metadata.
        assert_eq!(client.get("tA:c1").unwrap(), Some(raw));
        assert_eq!(client.get("tA:khong-co").unwrap(), None);
        assert_eq!(client.get("").unwrap(), None);
        client.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn client_restart_khi_worker_chet_giu_du_lieu_da_flush() {
        let dir = test_dir("restart");
        let file = dir.join("cache.json");
        let mut client = MessageCacheClient::new(worker_bin(), file.clone());
        let now = now_ms();
        client
            .upsert_one("k1", nested_msg("c1", "m1", "u1", "tA", now - 1_000))
            .unwrap();
        client.flush().unwrap();

        let pid = client.worker_pid().unwrap();
        kill_pid(pid);
        wait_dead(&mut client);

        // Lần gọi sau tự restart + load lại file đã flush.
        let out = client.query("tA", None, None, 10).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_id, "m1");
        assert!(client.is_running());
        assert_ne!(client.worker_pid(), Some(pid));

        client.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restart_chi_khoi_phuc_du_lieu_da_flush() {
        let dir = test_dir("restart-unflushed");
        let file = dir.join("cache.json");
        let mut client = MessageCacheClient::new(worker_bin(), file.clone());
        let now = now_ms();
        client
            .upsert_one("k1", nested_msg("c1", "m1", "u1", "tA", now - 1_000))
            .unwrap();
        client.flush().unwrap();
        // Tin này CHƯA flush rồi kill worker.
        client
            .upsert_one("k2", nested_msg("c2", "m2", "u1", "tA", now - 500))
            .unwrap();

        let pid = client.worker_pid().unwrap();
        kill_pid(pid);
        wait_dead(&mut client);

        let out = client.query("tA", None, None, 10).unwrap();
        assert_eq!(out.len(), 1, "chỉ tin đã flush mới sống sau restart");
        assert_eq!(out[0].msg_id, "m1");

        client.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn client_timeout_khi_worker_khong_tra_loi() {
        let dir = test_dir("timeout");
        let fake = fake_worker_script(&dir);
        let mut client = MessageCacheClient::new(&fake, dir.join("cache.json"));
        let started = Instant::now();
        let error = client.stats().expect_err("worker giả không trả lời phải timeout");
        let elapsed = started.elapsed();
        assert!(
            matches!(error, CacheClientError::Timeout { op: "stats" }),
            "lỗi phải là Timeout stats, nhận: {error}"
        );
        assert!(
            elapsed >= Duration::from_secs(4) && elapsed < Duration::from_secs(10),
            "timeout phải trả lỗi sau ~5s, mất {elapsed:?}"
        );
        assert!(!client.is_running(), "client phải kill worker sau timeout");
        client.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn spawn_worker_khong_ton_tai_bao_loi_ro() {
        let dir = test_dir("missing-bin");
        let mut client = MessageCacheClient::new(
            dir.join("khong-co-binary-nay"),
            dir.join("cache.json"),
        );
        // spawn() chỉ thử 1 lần nên trả thẳng lỗi I/O gốc (đường dẫn rõ).
        let error = client.spawn().expect_err("binary không tồn tại phải lỗi");
        assert!(
            matches!(error, CacheClientError::Io(_)),
            "spawn() phải trả Io, nhận: {error}"
        );
        // Còn 1 lần gọi có response (đi qua vòng retry) thì trả RestartFailed
        // sau 3 lần thử spawn liên tiếp.
        let error = client
            .stats()
            .expect_err("stats() với binary không tồn tại phải lỗi");
        assert!(
            matches!(error, CacheClientError::RestartFailed { attempts: 3, .. }),
            "lỗi phải là RestartFailed sau 3 lần thử, nhận: {error}"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
