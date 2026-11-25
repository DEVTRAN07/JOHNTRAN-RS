use napi_derive::napi;
use regex::{Captures, Regex};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

mod job_queue;
mod media_resource_limits;
mod retry_timer;
mod message_cache_queue;
mod message_cache_store;
mod thread_queue;
mod config_service;
mod listener_policy;
use job_queue::{job_queue_mutation_json, NativeJobQueueState};
pub use message_cache_queue::NativeMessageCacheMutationQueue;
pub use message_cache_store::NativeMessageCacheStore;
pub use config_service::{config_redact_json, config_validate_json};
pub use listener_policy::*;


#[napi(object)]
pub struct GroupStateSnapshot {
    pub gid: String,
    pub bot_enabled: bool,
}

fn storage_normalize_store_value(
    parsed: Value,
    table_names: &[String],
) -> napi::Result<Value> {
    let Some(input) = parsed.as_object() else {
        return Err(napi::Error::from_reason("Cấu trúc database JSON không hợp lệ"));
    };

    let mut output = Map::new();
    for name in table_names {
        let value = input.get(name).cloned().unwrap_or(Value::Null);
        if !value.is_null() && !value.is_object() {
            return Err(napi::Error::from_reason(format!(
                "Bảng {name} không phải object hợp lệ"
            )));
        }
        output.insert(name.clone(), if value.is_null() {
            Value::Object(Map::new())
        } else {
            value
        });
    }
    Ok(Value::Object(output))
}

#[napi]
pub fn storage_normalize_store_data(
    input_json: String,
    table_names: Vec<String>,
) -> napi::Result<String> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|_| napi::Error::from_reason("Cấu trúc database JSON không hợp lệ"))?;
    let output = storage_normalize_store_value(parsed, &table_names)?;
    serde_json::to_string(&output)
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}

#[napi]
pub fn storage_count_store_records(
    input_json: String,
    table_names: Vec<String>,
) -> napi::Result<u32> {
    let parsed: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(error.to_string()))?;
    let Some(data) = parsed.as_object() else { return Ok(0); };
    let count = table_names.iter()
        .filter_map(|name| data.get(name).and_then(Value::as_object))
        .map(Map::len)
        .sum::<usize>();
    Ok(count.min(u32::MAX as usize) as u32)
}


#[napi]
pub struct NativeJsonStoreWriter {
    target_path: String,
    data: Value,
    revision: f64,
    persisted_revision: f64,
}

#[napi]
impl NativeJsonStoreWriter {
    #[napi(constructor)]
    pub fn new(target_path: String, table_names: Vec<String>) -> napi::Result<Self> {
        let parsed = match fs::read_to_string(&target_path) {
            Ok(contents) => serde_json::from_str::<Value>(&contents)
                .map_err(|error| napi::Error::from_reason(format!("parse JSON store: {error}")))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
            Err(error) => return Err(napi::Error::from_reason(format!("read JSON store: {error}"))),
        };
        let data = storage_normalize_store_value(parsed, &table_names)?;
        Ok(Self {
            target_path,
            data,
            revision: 0.0,
            persisted_revision: 0.0,
        })
    }

    #[napi(js_name = "applySet")]
    pub fn apply_set(&mut self, table: String, key: String, record: Value) -> napi::Result<()> {
        if table.is_empty() || key.is_empty() {
            return Err(napi::Error::from_reason("JSON writer received an invalid mutation"));
        }
        let root = self.data.as_object_mut()
            .ok_or_else(|| napi::Error::from_reason("JSON writer root is not an object"))?;
        let table_data = root.entry(table).or_insert_with(|| Value::Object(Map::new()));
        if !table_data.is_object() {
            *table_data = Value::Object(Map::new());
        }
        table_data.as_object_mut()
            .expect("table was normalized to an object")
            .insert(key, record);
        self.revision += 1.0;
        Ok(())
    }

    #[napi(js_name = "applySetSequenced")]
    pub fn apply_set_sequenced(
        &mut self,
        table: String,
        key: String,
        record: Value,
        sequence: f64,
    ) -> napi::Result<bool> {
        if !sequence.is_finite() || sequence < 0.0 || sequence.fract() != 0.0 {
            return Err(napi::Error::from_reason("JSON writer sequence must be a non-negative integer"));
        }
        if sequence <= self.revision {
            return Ok(false);
        }
        self.apply_set(table, key, record)?;
        self.revision = sequence;
        Ok(true)
    }

    #[napi(js_name = "applyDelete")]
    pub fn apply_delete(&mut self, table: String, key: String) -> napi::Result<()> {
        if table.is_empty() || key.is_empty() {
            return Err(napi::Error::from_reason("JSON writer received an invalid mutation"));
        }
        let root = self.data.as_object_mut()
            .ok_or_else(|| napi::Error::from_reason("JSON writer root is not an object"))?;
        let table_data = root.entry(table).or_insert_with(|| Value::Object(Map::new()));
        if !table_data.is_object() {
            *table_data = Value::Object(Map::new());
        }
        table_data.as_object_mut()
            .expect("table was normalized to an object")
            .remove(&key);
        self.revision += 1.0;
        Ok(())
    }

    #[napi(js_name = "applyDeleteSequenced")]
    pub fn apply_delete_sequenced(
        &mut self,
        table: String,
        key: String,
        sequence: f64,
    ) -> napi::Result<bool> {
        if !sequence.is_finite() || sequence < 0.0 || sequence.fract() != 0.0 {
            return Err(napi::Error::from_reason("JSON writer sequence must be a non-negative integer"));
        }
        if sequence <= self.revision {
            return Ok(false);
        }
        self.apply_delete(table, key)?;
        self.revision = sequence;
        Ok(true)
    }

    // Apply the storage Worker protocol in Rust so validation, sequencing and
    // state mutation are one operation on the authoritative writer.
    #[napi(js_name = "applyMutation")]
    pub fn apply_mutation(&mut self, message: Value) -> napi::Result<bool> {
        let sequence = message.get("sequence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0);

        // Match the Worker fast path: already-applied or stale mutations are
        // ignored before validating their operation payload.
        if sequence <= self.revision {
            return Ok(false);
        }

        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        if !sequence.is_finite()
            || sequence.fract() != 0.0
            || sequence > MAX_SAFE_INTEGER
        {
            return Err(napi::Error::from_reason(
                "JSON writer sequence must be a non-negative safe integer",
            ));
        }

        let operation = message.get("op").and_then(Value::as_str).unwrap_or("");
        let table = message.get("table").and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| napi::Error::from_reason(
                "JSON writer received an invalid mutation table",
            ))?.to_string();
        let key = message.get("key").and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| napi::Error::from_reason(
                "JSON writer received an invalid mutation key",
            ))?.to_string();

        match operation {
            "set" => {
                let record = message.get("record").cloned()
                    .ok_or_else(|| napi::Error::from_reason(
                        "JSON writer set mutation is missing its record",
                    ))?;
                self.apply_set_sequenced(table, key, record, sequence)
            }
            "delete" => self.apply_delete_sequenced(table, key, sequence),
            _ => Err(napi::Error::from_reason(format!(
                "JSON writer received an unsupported operation: {operation}",
            ))),
        }
    }

    #[napi(js_name = "revision")]
    pub fn revision(&self) -> f64 {
        self.revision
    }

    #[napi(js_name = "persistedRevision")]
    pub fn persisted_revision(&self) -> f64 {
        self.persisted_revision
    }

    #[napi(js_name = "flushThrough")]
    pub fn flush_through(
        &mut self,
        target_revision: f64,
        temporary_path: String,
    ) -> napi::Result<bool> {
        if !target_revision.is_finite()
            || target_revision < 0.0
            || target_revision.fract() != 0.0
        {
            return Err(napi::Error::from_reason(
                "JSON writer flush barrier must be a non-negative integer",
            ));
        }
        if self.persisted_revision >= target_revision {
            return Ok(true);
        }
        // The Worker processes mutations and barriers in message order. A
        // target ahead of this state indicates a broken/out-of-order message.
        if self.revision < target_revision {
            return Ok(false);
        }

        let serialized = serde_json::to_string_pretty(&self.data)
            .map_err(|error| napi::Error::from_reason(format!("serialize JSON store: {error}")))?;
        let written = storage_write_atomic(
            self.target_path.clone(),
            temporary_path,
            serialized,
        )?;
        if written {
            self.persisted_revision = self.revision;
        }
        Ok(written && self.persisted_revision >= target_revision)
    }

    #[napi(js_name = "entryCount")]
    pub fn entry_count(&self) -> u32 {
        self.data.as_object()
            .map(|tables| tables.len().min(u32::MAX as usize) as u32)
            .unwrap_or(0)
    }

    #[napi(js_name = "exportSnapshot")]
    pub fn export_snapshot(&self) -> napi::Result<String> {
        serde_json::to_string(&self.data)
            .map_err(|error| napi::Error::from_reason(format!("serialize JSON store snapshot: {error}")))
    }

    #[napi]
    pub fn flush(&mut self, temporary_path: String) -> napi::Result<bool> {
        let serialized = serde_json::to_string_pretty(&self.data)
            .map_err(|error| napi::Error::from_reason(format!("serialize JSON store: {error}")))?;
        let written = storage_write_atomic(self.target_path.clone(), temporary_path, serialized)?;
        if written {
            self.persisted_revision = self.revision;
        }
        Ok(written)
    }
}


#[napi]
pub struct NativeJsonWriterQueue {
    next_ticket: u64,
    queue: VecDeque<u64>,
    payloads: HashMap<u64, Value>,
    draining: bool,
}

#[napi]
impl NativeJsonWriterQueue {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            next_ticket: 1,
            queue: VecDeque::new(),
            payloads: HashMap::new(),
            draining: false,
        }
    }

    fn next_ticket(&mut self) -> napi::Result<u64> {
        const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
        if self.next_ticket > MAX_SAFE_INTEGER {
            return Err(napi::Error::from_reason(
                "JSON writer queue ticket exhausted the JavaScript safe integer range",
            ));
        }
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        Ok(ticket)
    }

    #[napi]
    pub fn push(&mut self) -> napi::Result<f64> {
        let ticket = self.next_ticket()?;
        self.queue.push_back(ticket);
        Ok(ticket as f64)
    }

    // Store the mutation payload in Rust with its ticket. The Worker no
    // longer needs a second JavaScript Map keyed by queue ticket.
    #[napi(js_name = "pushMutation")]
    pub fn push_mutation(&mut self, payload: Value) -> napi::Result<f64> {
        let ticket = self.next_ticket()?;
        self.payloads.insert(ticket, payload);
        self.queue.push_back(ticket);
        Ok(ticket as f64)
    }

    #[napi]
    pub fn pop(&mut self) -> f64 {
        self.queue.pop_front().map(|ticket| {
            self.payloads.remove(&ticket);
            ticket as f64
        }).unwrap_or(0.0)
    }

    #[napi(js_name = "popMutation")]
    pub fn pop_mutation(&mut self) -> napi::Result<String> {
        let Some(ticket) = self.queue.pop_front() else {
            return Ok(String::new());
        };
        let payload = self.payloads.remove(&ticket).unwrap_or(Value::Null);
        serde_json::to_string(&json!({
            "ticket": ticket,
            "message": payload
        })).map_err(|error| napi::Error::from_reason(format!(
            "serialize queued JSON writer mutation: {error}"
        )))
    }

    #[napi(js_name = "beginDrain")]
    pub fn begin_drain(&mut self) -> bool {
        if self.draining || self.queue.is_empty() {
            return false;
        }
        self.draining = true;
        true
    }

    #[napi(js_name = "finishDrain")]
    pub fn finish_drain(&mut self) -> bool {
        self.draining = false;
        !self.queue.is_empty()
    }

    #[napi(js_name = "isDraining")]
    pub fn is_draining(&self) -> bool {
        self.draining
    }

    #[napi]
    pub fn len(&self) -> u32 {
        self.queue.len().min(u32::MAX as usize) as u32
    }

    #[napi(js_name = "isEmpty")]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    #[napi]
    pub fn clear(&mut self) -> u32 {
        let removed = self.queue.len().min(u32::MAX as usize) as u32;
        self.queue.clear();
        self.payloads.clear();
        self.draining = false;
        removed
    }
}

#[cfg(test)]
mod json_writer_queue_tests {
    use super::*;

    #[test]
    fn queue_preserves_fifo_and_allocates_monotonic_tickets() {
        let mut queue = NativeJsonWriterQueue::new();
        assert!(queue.is_empty());
        assert_eq!(queue.len(), 0);
        assert_eq!(queue.pop(), 0.0);

        assert_eq!(queue.push().unwrap(), 1.0);
        assert_eq!(queue.push().unwrap(), 2.0);
        assert_eq!(queue.push().unwrap(), 3.0);
        assert_eq!(queue.len(), 3);
        assert!(!queue.is_empty());

        assert_eq!(queue.pop(), 1.0);
        assert_eq!(queue.pop(), 2.0);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.pop(), 3.0);
        assert_eq!(queue.pop(), 0.0);
        assert!(queue.is_empty());
        assert_eq!(queue.push().unwrap(), 4.0);
    }

    #[test]
    fn queue_owns_mutation_payloads_and_preserves_fifo_when_draining() {
        let mut queue = NativeJsonWriterQueue::new();
        let first = json!({
            "op": "set",
            "table": "Users",
            "key": "u1",
            "sequence": 1,
            "record": { "data": { "balance": 10 } }
        });
        let second = json!({
            "op": "delete",
            "table": "Threads",
            "key": "g1",
            "sequence": 2
        });

        assert_eq!(queue.push_mutation(first).unwrap(), 1.0);
        assert_eq!(queue.push_mutation(second).unwrap(), 2.0);
        assert_eq!(queue.payloads.len(), 2);
        assert!(queue.begin_drain());

        let first: Value = serde_json::from_str(&queue.pop_mutation().unwrap()).unwrap();
        let second: Value = serde_json::from_str(&queue.pop_mutation().unwrap()).unwrap();
        assert_eq!(first["ticket"], 1);
        assert_eq!(first["message"]["key"], "u1");
        assert_eq!(first["message"]["record"]["data"]["balance"], 10);
        assert_eq!(second["ticket"], 2);
        assert_eq!(second["message"]["op"], "delete");
        assert_eq!(queue.payloads.len(), 0);
        assert_eq!(queue.pop_mutation().unwrap(), "");
        assert!(!queue.finish_drain());
    }

    #[test]
    fn clear_drops_queued_payloads_as_well_as_tickets() {
        let mut queue = NativeJsonWriterQueue::new();
        queue.push_mutation(json!({ "op": "set", "key": "one" })).unwrap();
        queue.push_mutation(json!({ "op": "delete", "key": "two" })).unwrap();
        assert_eq!(queue.clear(), 2);
        assert!(queue.payloads.is_empty());
        assert_eq!(queue.pop_mutation().unwrap(), "");
    }

    #[test]
    fn clear_removes_pending_tickets_without_reusing_them() {
        let mut queue = NativeJsonWriterQueue::new();
        queue.push().unwrap();
        queue.push().unwrap();
        assert!(queue.begin_drain());
        assert!(queue.is_draining());
        assert_eq!(queue.clear(), 2);
        assert!(!queue.is_draining());
        assert_eq!(queue.len(), 0);
        assert_eq!(queue.push().unwrap(), 3.0);
    }

    #[test]
    fn drain_lease_prevents_parallel_consumers_and_signals_pending_work() {
        let mut queue = NativeJsonWriterQueue::new();
        assert!(!queue.begin_drain());

        assert_eq!(queue.push().unwrap(), 1.0);
        assert!(queue.begin_drain());
        assert!(queue.is_draining());
        assert!(!queue.begin_drain());

        assert_eq!(queue.pop(), 1.0);
        assert_eq!(queue.push().unwrap(), 2.0);
        assert_eq!(queue.push().unwrap(), 3.0);

        // finishDrain releases the lease and tells JS another pass is needed.
        assert!(queue.finish_drain());
        assert!(!queue.is_draining());
        assert!(queue.begin_drain());
        assert_eq!(queue.pop(), 2.0);
        assert_eq!(queue.pop(), 3.0);
        assert!(!queue.finish_drain());
        assert!(!queue.begin_drain());
    }
}

#[napi]
pub struct NativeJsonWriterCoordinator {
    revision: f64,
    persisted_revision: f64,
}

#[napi]
impl NativeJsonWriterCoordinator {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { revision: 0.0, persisted_revision: 0.0 }
    }

    #[napi(js_name = "nextSequence")]
    pub fn next_sequence(&mut self) -> napi::Result<f64> {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        if self.revision >= MAX_SAFE_INTEGER {
            return Err(napi::Error::from_reason(
                "JSON writer sequence exhausted the JavaScript safe integer range",
            ));
        }
        self.revision += 1.0;
        Ok(self.revision)
    }

    #[napi(js_name = "revision")]
    pub fn revision(&self) -> f64 { self.revision }

    #[napi(js_name = "persistedRevision")]
    pub fn persisted_revision(&self) -> f64 { self.persisted_revision }

    #[napi(js_name = "isPending")]
    pub fn is_pending(&self) -> bool {
        self.persisted_revision < self.revision
    }

    #[napi(js_name = "markPersisted")]
    pub fn mark_persisted(&mut self, sequence: f64) -> bool {
        if !sequence.is_finite()
            || sequence < 0.0
            || sequence.fract() != 0.0
            || sequence > self.revision
        {
            return false;
        }
        self.persisted_revision = self.persisted_revision.max(sequence);
        true
    }
}

#[cfg(test)]
mod json_writer_coordinator_tests {
    use super::*;

    #[test]
    fn allocates_monotonic_sequences_and_tracks_durable_acknowledgements() {
        let mut coordinator = NativeJsonWriterCoordinator::new();
        assert_eq!(coordinator.revision(), 0.0);
        assert_eq!(coordinator.persisted_revision(), 0.0);
        assert!(!coordinator.is_pending());

        assert_eq!(coordinator.next_sequence().unwrap(), 1.0);
        assert_eq!(coordinator.next_sequence().unwrap(), 2.0);
        assert_eq!(coordinator.next_sequence().unwrap(), 3.0);
        assert!(coordinator.is_pending());

        assert!(coordinator.mark_persisted(2.0));
        assert_eq!(coordinator.persisted_revision(), 2.0);
        assert!(coordinator.is_pending());
        assert!(coordinator.mark_persisted(1.0));
        assert_eq!(coordinator.persisted_revision(), 2.0);

        assert!(!coordinator.mark_persisted(4.0));
        assert!(!coordinator.mark_persisted(-1.0));
        assert!(!coordinator.mark_persisted(2.5));
        assert!(coordinator.is_pending());

        assert!(coordinator.mark_persisted(3.0));
        assert!(!coordinator.is_pending());
    }
}

#[napi]
pub struct NativeJsonWriterScheduler {
    debounce_ms: f64,
    retry_base_ms: f64,
    retry_max_ms: f64,
    due_at_ms: Option<f64>,
    consecutive_failures: u32,
}

#[napi]
impl NativeJsonWriterScheduler {
    #[napi(constructor)]
    pub fn new(debounce_ms: f64, retry_base_ms: f64, retry_max_ms: f64) -> Self {
        let debounce_ms = if debounce_ms.is_finite() && debounce_ms > 0.0 {
            debounce_ms.max(1.0)
        } else {
            400.0
        };
        let retry_base_ms = if retry_base_ms.is_finite() && retry_base_ms > 0.0 {
            retry_base_ms.max(1.0)
        } else {
            1_000.0
        };
        let requested_max = if retry_max_ms.is_finite() && retry_max_ms > 0.0 {
            retry_max_ms
        } else {
            30_000.0
        };

        Self {
            debounce_ms,
            retry_base_ms,
            retry_max_ms: requested_max.max(retry_base_ms),
            due_at_ms: None,
            consecutive_failures: 0,
        }
    }

    fn safe_now(now_ms: f64) -> f64 {
        if now_ms.is_finite() { now_ms } else { 0.0 }
    }

    fn schedule_at(&mut self, now_ms: f64, delay_ms: f64) -> f64 {
        let now = Self::safe_now(now_ms);
        if let Some(due_at) = self.due_at_ms {
            return (due_at - now).max(1.0);
        }

        let delay = if delay_ms.is_finite() && delay_ms > 0.0 {
            delay_ms
        } else {
            1.0
        };
        self.due_at_ms = Some(now + delay);
        delay
    }

    #[napi(js_name = "scheduleDebounce")]
    pub fn schedule_debounce(&mut self, now_ms: f64) -> f64 {
        self.schedule_at(now_ms, self.debounce_ms)
    }

    #[napi(js_name = "scheduleRetry")]
    pub fn schedule_retry(&mut self, now_ms: f64) -> f64 {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let exponent = self.consecutive_failures.saturating_sub(1).min(30) as i32;
        let delay = (self.retry_base_ms * 2.0_f64.powi(exponent))
            .min(self.retry_max_ms);
        // A retry supersedes any still-pending debounce deadline. Otherwise a
        // failed forced flush could be retried by an older, sooner timer.
        let now = Self::safe_now(now_ms);
        self.due_at_ms = Some(now + delay);
        delay
    }

    #[napi(js_name = "takeIfDue")]
    pub fn take_if_due(&mut self, now_ms: f64) -> bool {
        let now = Self::safe_now(now_ms);
        match self.due_at_ms {
            Some(due_at) if now >= due_at => {
                self.due_at_ms = None;
                true
            }
            _ => false,
        }
    }

    #[napi(js_name = "remainingDelay")]
    pub fn remaining_delay(&self, now_ms: f64) -> f64 {
        let now = Self::safe_now(now_ms);
        self.due_at_ms
            .map(|due_at| (due_at - now).max(1.0))
            .unwrap_or(0.0)
    }

    #[napi(js_name = "flushSucceeded")]
    pub fn flush_succeeded(&mut self) {
        self.consecutive_failures = 0;
        self.due_at_ms = None;
    }

    #[napi(js_name = "retryCount")]
    pub fn retry_count(&self) -> u32 {
        self.consecutive_failures
    }

    #[napi]
    pub fn reset(&mut self) {
        self.due_at_ms = None;
        self.consecutive_failures = 0;
    }
}

#[cfg(test)]
mod json_writer_scheduler_tests {
    use super::*;

    #[test]
    fn debounce_keeps_the_first_deadline_and_rejects_early_callbacks() {
        let mut scheduler = NativeJsonWriterScheduler::new(400.0, 1_000.0, 30_000.0);
        assert_eq!(scheduler.schedule_debounce(100.0), 400.0);
        assert_eq!(scheduler.schedule_debounce(250.0), 250.0);
        assert!(!scheduler.take_if_due(499.0));
        assert_eq!(scheduler.remaining_delay(499.0), 1.0);
        assert!(scheduler.take_if_due(500.0));
        assert_eq!(scheduler.remaining_delay(500.0), 0.0);
        assert!(!scheduler.take_if_due(501.0));
    }

    #[test]
    fn retry_backoff_is_bounded_and_resets_after_a_successful_flush() {
        let mut scheduler = NativeJsonWriterScheduler::new(400.0, 1_000.0, 5_000.0);
        assert_eq!(scheduler.schedule_retry(0.0), 1_000.0);
        assert_eq!(scheduler.schedule_retry(100.0), 2_000.0);
        assert_eq!(scheduler.retry_count(), 2);
        assert!(!scheduler.take_if_due(2_099.0));
        assert!(scheduler.take_if_due(2_100.0));

        assert_eq!(scheduler.schedule_retry(2_100.0), 4_000.0);
        assert!(scheduler.take_if_due(6_100.0));
        assert_eq!(scheduler.schedule_retry(6_100.0), 5_000.0);
        assert_eq!(scheduler.retry_count(), 4);
        assert!(!scheduler.take_if_due(11_099.0));
        assert!(scheduler.take_if_due(11_100.0));

        assert_eq!(scheduler.schedule_retry(11_100.0), 5_000.0);
        assert!(scheduler.take_if_due(16_100.0));
        scheduler.flush_succeeded();
        assert_eq!(scheduler.retry_count(), 0);
        assert_eq!(scheduler.remaining_delay(16_100.0), 0.0);
        assert_eq!(scheduler.schedule_retry(16_100.0), 1_000.0);
    }

    #[test]
    fn retry_replaces_an_older_debounce_deadline() {
        let mut scheduler = NativeJsonWriterScheduler::new(400.0, 1_000.0, 30_000.0);
        assert_eq!(scheduler.schedule_debounce(100.0), 400.0);
        assert_eq!(scheduler.schedule_retry(150.0), 1_000.0);
        assert_eq!(scheduler.remaining_delay(150.0), 1_000.0);
        assert!(!scheduler.take_if_due(500.0));
        assert!(scheduler.take_if_due(1_150.0));
    }

    #[test]
    fn reset_clears_due_time_and_failure_history() {
        let mut scheduler = NativeJsonWriterScheduler::new(400.0, 1_000.0, 30_000.0);
        scheduler.schedule_retry(10.0);
        scheduler.reset();
        assert_eq!(scheduler.retry_count(), 0);
        assert_eq!(scheduler.remaining_delay(10.0), 0.0);
        assert_eq!(scheduler.schedule_debounce(10.0), 400.0);
    }
}

#[napi]
pub fn storage_serialize_store_pretty(data: Value) -> napi::Result<String> {
    serde_json::to_string_pretty(&data)
        .map_err(|error| napi::Error::from_reason(format!("serialize JSON store: {error}")))
}

#[napi]
pub fn storage_write_atomic(
    target_path: String,
    temporary_path: String,
    contents: String,
) -> napi::Result<bool> {
    let target = Path::new(&target_path);
    let temporary = Path::new(&temporary_path);
    let target_parent = target.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temporary_parent = temporary.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if target_parent != temporary_parent {
        return Err(napi::Error::from_reason(
            "JSON writer temporary file must be in the target directory"
        ));
    }

    fs::create_dir_all(target_parent)
        .map_err(|error| napi::Error::from_reason(format!("create JSON store directory: {error}")))?;

    if let Err(error) = fs::write(temporary, contents.as_bytes()) {
        let _ = fs::remove_file(temporary);
        return Err(napi::Error::from_reason(format!("write JSON store temporary file: {error}")));
    }

    if let Err(error) = fs::rename(temporary, target) {
        let _ = fs::remove_file(temporary);
        return Err(napi::Error::from_reason(format!("atomically replace JSON store: {error}")));
    }

    Ok(true)
}


fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

fn is_allowed_control_inner(command_name: &str, first_arg: &str) -> bool {
    trim_js(command_name).to_lowercase() == "bot"
        && matches!(trim_js(first_arg).to_lowercase().as_str(), "on" | "status")
}

fn is_allowed_control_message_inner(content: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return false;
    }
    let Some(remainder) = content.strip_prefix(prefix) else {
        return false;
    };
    let parts: Vec<&str> = trim_js(remainder)
        .split(is_js_whitespace)
        .filter(|part| !part.is_empty())
        .collect();
    let command = parts.first().copied().unwrap_or("");
    let first_arg = parts.get(1).copied().unwrap_or("");
    is_allowed_control_inner(command, first_arg)
}

fn group_message_admission_inner(bot_enabled: bool, content: &str, prefix: &str) -> Vec<bool> {
    // The control-command exception only applies while the group is OFF.
    // Enabled groups dispatch all normal commands and must not be marked as
    // control-only messages by the listener.
    vec![
        bot_enabled,
        !bot_enabled && is_allowed_control_message_inner(content, prefix),
    ]
}

fn group_resolve_moderation_skips_inner(
    is_group_thread: bool,
    has_snapshot: bool,
    skip_anti: bool,
    skip_guard: bool,
    anti_rules_resolved: bool,
    active_anti_rules: &[bool],
    event_guard_enabled: bool,
) -> Vec<bool> {
    let mut skip_anti_result = skip_anti || !is_group_thread;
    let mut skip_guard_result = skip_guard || !is_group_thread;

    // No trusted settings snapshot means fail open: let the moderation
    // modules perform their own established fallback rather than skipping them.
    if is_group_thread && has_snapshot {
        if !skip_anti_result && anti_rules_resolved {
            skip_anti_result = !active_anti_rules.iter().any(|enabled| *enabled);
        }
        if !skip_guard_result {
            skip_guard_result = !event_guard_enabled;
        }
    }

    vec![skip_anti_result, skip_guard_result]
}

#[napi]
pub fn group_is_enabled(bot_enabled: bool) -> bool {
    bot_enabled
}

#[napi]
pub fn group_is_allowed_control(command_name: String, first_arg: String) -> bool {
    is_allowed_control_inner(&command_name, &first_arg)
}

#[napi]
pub fn group_is_allowed_control_message(content: String, prefix: String) -> bool {
    is_allowed_control_message_inner(&content, &prefix)
}

/// Combined listener admission: one N-API crossing replaces separate
/// bot-enabled and /bot-control checks for every group message.
#[napi]
pub fn group_message_admission(
    bot_enabled: bool,
    content: String,
    prefix: String,
) -> Vec<bool> {
    group_message_admission_inner(bot_enabled, &content, &prefix)
}

#[napi]
pub fn group_can_run_command(
    bot_enabled: bool,
    command_name: String,
    first_arg: String,
) -> bool {
    bot_enabled || is_allowed_control_inner(&command_name, &first_arg)
}

fn group_is_command_disabled_inner(disabled_commands: &[String], command_name: &str) -> bool {
    command_name != "bot" && disabled_commands.iter().any(|disabled| disabled == command_name)
}

#[napi]
pub fn group_is_command_disabled(
    disabled_commands: Vec<String>,
    command_name: String,
) -> bool {
    group_is_command_disabled_inner(&disabled_commands, &command_name)
}

fn group_sensitive_command_admission_inner(
    requires_registered_admin_group: bool,
    registered_admin_groups: &[String],
    thread_id: &str,
) -> bool {
    !requires_registered_admin_group ||
        registered_admin_groups.iter().any(|group_id| group_id == thread_id)
}

#[napi]
pub fn group_sensitive_command_admission(
    requires_registered_admin_group: bool,
    registered_admin_groups: Vec<String>,
    thread_id: String,
) -> bool {
    group_sensitive_command_admission_inner(
        requires_registered_admin_group,
        &registered_admin_groups,
        &thread_id,
    )
}

fn group_game_message_routes_inner(
    has_thread_id: bool,
    is_group_thread: bool,
    is_self_message: bool,
    allow_self_message: bool,
    has_active_noitu_session: bool,
) -> Vec<bool> {
    if !has_thread_id || (is_self_message && !allow_self_message) {
        return vec![false, false];
    }
    vec![has_active_noitu_session, is_group_thread]
}

#[napi]
pub fn group_game_message_routes(
    has_thread_id: bool,
    is_group_thread: bool,
    is_self_message: bool,
    allow_self_message: bool,
    has_active_noitu_session: bool,
) -> Vec<bool> {
    group_game_message_routes_inner(
        has_thread_id,
        is_group_thread,
        is_self_message,
        allow_self_message,
        has_active_noitu_session,
    )
}


/// One Rust decision for skipping disabled Anti/Guard handlers using a trusted
/// group settings snapshot. The JS layer passes only booleans from the snapshot.
#[napi]
pub fn group_resolve_moderation_skips(
    is_group_thread: bool,
    has_snapshot: bool,
    skip_anti: bool,
    skip_guard: bool,
    anti_rules_resolved: bool,
    active_anti_rules: Vec<bool>,
    event_guard_enabled: bool,
) -> Vec<bool> {
    group_resolve_moderation_skips_inner(
        is_group_thread,
        has_snapshot,
        skip_anti,
        skip_guard,
        anti_rules_resolved,
        &active_anti_rules,
        event_guard_enabled,
    )
}

#[napi]
pub fn group_enabled_flags(enabled_ids: Vec<String>, group_ids: Vec<String>) -> Vec<bool> {
    let enabled: HashSet<String> = enabled_ids
        .into_iter()
        .filter(|id| !id.is_empty())
        .collect();
    group_ids
        .into_iter()
        .map(|group_id| !group_id.is_empty() && enabled.contains(&group_id))
        .collect()
}

#[napi]
pub fn group_state_snapshot(
    gids: Vec<String>,
    enabled_flags: Vec<bool>,
) -> Vec<GroupStateSnapshot> {
    gids.into_iter()
        .enumerate()
        .filter_map(|(index, gid)| {
            if gid.is_empty() {
                return None;
            }
            Some(GroupStateSnapshot {
                gid,
                bot_enabled: enabled_flags.get(index).copied().unwrap_or(false),
            })
        })
        .collect()
}

fn group_classify_bot_role_inner(
    group_info_is_object: bool,
    creator_id_present: bool,
    creator_id: &str,
    admin_ids_present: bool,
    admin_ids: &[String],
    bot_id: &str,
) -> &'static str {
    if !group_info_is_object || bot_id.is_empty() {
        return "unknown";
    }
    if creator_id_present && creator_id == bot_id {
        return "owner";
    }
    if admin_ids_present && admin_ids.iter().any(|admin_id| admin_id == bot_id) {
        return "deputy";
    }
    if creator_id_present && admin_ids_present {
        return "member";
    }
    "unknown"
}

#[napi]
pub fn group_classify_bot_role(
    group_info_is_object: bool,
    creator_id_present: bool,
    creator_id: String,
    admin_ids_present: bool,
    admin_ids: Vec<String>,
    bot_id: String,
) -> String {
    group_classify_bot_role_inner(
        group_info_is_object,
        creator_id_present,
        &creator_id,
        admin_ids_present,
        &admin_ids,
        &bot_id,
    ).to_string()
}

struct CommandAliasRecord {
    alias: String,
    owners: Vec<usize>,
}

fn command_registry_index_inner(input: &Value) -> Value {
    let Some(commands) = input.as_array() else {
        return json!({ "directNames": [], "aliases": [], "conflicts": [] });
    };

    let mut direct_names: Vec<Value> = Vec::new();
    let mut seen_direct_names: HashSet<String> = HashSet::new();
    let mut records: Vec<CommandAliasRecord> = Vec::new();
    let mut record_indexes: HashMap<String, usize> = HashMap::new();
    let mut conflict_order: Vec<usize> = Vec::new();

    for command in commands {
        let Some(owner) = command.get("owner").and_then(Value::as_u64).map(|value| value as usize) else {
            continue;
        };

        // Exact map keys preserve spelling and are not whitespace normalized.
        if let Some(names) = command.get("names").and_then(Value::as_array) {
            for name_value in names {
                let Some(name) = name_value.as_str() else { continue; };
                if name.is_empty() || !seen_direct_names.insert(name.to_string()) {
                    continue;
                }
                direct_names.push(json!({ "name": name, "owner": owner }));
            }
        }

        let Some(aliases) = command.get("aliases").and_then(Value::as_array) else {
            continue;
        };
        for alias_value in aliases {
            let Some(alias) = alias_value.as_str() else { continue; };
            let key = trim_js(alias).to_lowercase();
            if key.is_empty() { continue; }

            if let Some(index) = record_indexes.get(&key).copied() {
                let record = &mut records[index];
                if record.owners.contains(&owner) { continue; }
                record.owners.push(owner);
                if record.owners.len() == 2 {
                    conflict_order.push(index);
                }
            } else {
                let index = records.len();
                record_indexes.insert(key.clone(), index);
                records.push(CommandAliasRecord { alias: key, owners: vec![owner] });
            }
        }
    }

    let aliases: Vec<Value> = records.iter().filter_map(|record| {
        if record.owners.len() != 1 { return None; }
        Some(json!({ "alias": record.alias, "owner": record.owners[0] }))
    }).collect();

    // JS Map conflict order is the point when the second distinct owner appears.
    let conflicts: Vec<Value> = conflict_order.iter().filter_map(|index| {
        let record = records.get(*index)?;
        Some(json!({ "alias": record.alias, "owners": record.owners }))
    }).collect();

    json!({
        "directNames": direct_names,
        "aliases": aliases,
        "conflicts": conflicts
    })
}

#[napi]
pub fn command_registry_build_index(input_json: String) -> napi::Result<String> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid command alias payload: {error}")))?;
    serde_json::to_string(&command_registry_index_inner(&input))
        .map_err(|error| napi::Error::from_reason(format!("serialize command alias index failed: {error}")))
}

fn event_registry_index_inner(input: &Value) -> Value {
    let event_entries = input.get("events").and_then(Value::as_array);
    let command_entries = input.get("commands").and_then(Value::as_array);

    let mut event_types: Vec<(String, Vec<usize>)> = Vec::new();
    let mut event_type_indexes: HashMap<String, usize> = HashMap::new();
    if let Some(entries) = event_entries {
        for entry in entries {
            if entry.get("hasRun").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let Some(owner) = entry.get("owner").and_then(Value::as_u64).map(|value| value as usize) else {
                continue;
            };
            let Some(types) = entry.get("types").and_then(Value::as_array) else {
                continue;
            };
            for value in types {
                let Some(event_type) = value.as_str() else { continue; };
                if event_type.is_empty() { continue; }
                if let Some(index) = event_type_indexes.get(event_type).copied() {
                    // Preserve duplicate subscriptions from the same module:
                    // the legacy JS registry appended each configured item.
                    event_types[index].1.push(owner);
                } else {
                    let index = event_types.len();
                    event_type_indexes.insert(event_type.to_string(), index);
                    event_types.push((event_type.to_string(), vec![owner]));
                }
            }
        }
    }

    let mut command_handlers = Vec::new();
    if let Some(entries) = command_entries {
        for entry in entries {
            if entry.get("hasHandleEvent").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let Some(owner) = entry.get("owner").and_then(Value::as_u64).map(|value| value as usize) else {
                continue;
            };
            let event_types = match entry.get("eventTypes") {
                Some(Value::Array(values)) => {
                    let mut normalized = Vec::<String>::new();
                    let mut seen = HashSet::<String>::new();
                    for value in values {
                        let Some(event_type) = value.as_str() else { continue; };
                        if !event_type.is_empty() && seen.insert(event_type.to_string()) {
                            normalized.push(event_type.to_string());
                        }
                    }
                    json!(normalized)
                }
                _ => Value::Null,
            };
            let key = entry.get("key").and_then(Value::as_str).unwrap_or("").to_lowercase();
            command_handlers.push(json!({
                "owner": owner,
                "key": key,
                "eventTypes": event_types
            }));
        }
    }

    json!({
        "eventHandlers": event_types.into_iter().map(|(event_type, owners)| {
            json!({ "type": event_type, "owners": owners })
        }).collect::<Vec<_>>(),
        "commandHandlers": command_handlers
    })
}

fn event_registry_classify_event_inner(
    event_type: &str,
    is_group_thread_type: bool,
    event_data_is_group: bool,
    is_self_message: bool,
    event_data_is_self: bool,
) -> Vec<bool> {
    let is_group_event = is_group_thread_type ||
        event_data_is_group ||
        event_type == "group_event";
    let only_anti = event_type == "undo" && (is_self_message || event_data_is_self);
    vec![is_group_event, only_anti]
}

#[napi]
pub fn event_registry_classify_event(
    event_type: String,
    is_group_thread_type: bool,
    event_data_is_group: bool,
    is_self_message: bool,
    event_data_is_self: bool,
) -> Vec<bool> {
    event_registry_classify_event_inner(
        &event_type,
        is_group_thread_type,
        event_data_is_group,
        is_self_message,
        event_data_is_self,
    )
}

#[napi]
pub fn event_registry_build_index(input_json: String) -> napi::Result<String> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid event registry payload: {error}")))?;
    serde_json::to_string(&event_registry_index_inner(&input))
        .map_err(|error| napi::Error::from_reason(format!("serialize event registry index failed: {error}")))
}

fn event_registry_dispatch_plan_inner(input: &Value) -> Value {
    let event_type = input.get("eventType").and_then(Value::as_str).unwrap_or("");
    let is_command_message = input.get("isCommandMessage").and_then(Value::as_bool).unwrap_or(false);
    let skip_topchat = input.get("skipTopchatCounter").and_then(Value::as_bool).unwrap_or(false);
    let skip_games = input.get("skipGameConsumers").and_then(Value::as_bool).unwrap_or(false);
    let skip_anti = input.get("skipAnti").and_then(Value::as_bool).unwrap_or(false);
    let skip_guard = input.get("skipGuard").and_then(Value::as_bool).unwrap_or(false);

    let event_policies = input.get("events").and_then(Value::as_array);
    let event_buckets = input.get("eventHandlers").and_then(Value::as_array);
    let command_handlers = input.get("commandHandlers").and_then(Value::as_array);

    let mut selected_events = Vec::<usize>::new();
    if let Some(buckets) = event_buckets {
        for bucket in buckets {
            if bucket.get("type").and_then(Value::as_str) != Some(event_type) {
                continue;
            }
            let Some(owners) = bucket.get("owners").and_then(Value::as_array) else { continue; };
            for value in owners {
                let Some(owner) = value.as_u64().map(|number| number as usize) else { continue; };
                let Some(policy) = event_policies.and_then(|entries| entries.iter().find(|entry| {
                    entry.get("owner").and_then(Value::as_u64).map(|number| number as usize) == Some(owner)
                })) else { continue; };
                let key = policy.get("key").and_then(Value::as_str).unwrap_or("").to_lowercase();
                if skip_topchat && key == "topchatcounter" { continue; }
                if skip_games && (key == "noitu" || key == "tlmn") { continue; }
                if skip_guard && key == "guard" { continue; }
                let ignore = policy.get("ignoreCommandMessages").and_then(Value::as_bool) == Some(true);
                let allow = policy.get("allowCommandMessages").and_then(Value::as_bool) == Some(true);
                if is_command_message && (ignore || (key != "guard" && !allow)) { continue; }
                selected_events.push(owner);
            }
        }
    }

    let mut selected_commands = Vec::<usize>::new();
    if let Some(entries) = command_handlers {
        for entry in entries {
            let Some(owner) = entry.get("owner").and_then(Value::as_u64).map(|number| number as usize) else {
                continue;
            };
            if let Some(types) = entry.get("eventTypes").and_then(Value::as_array) {
                if !types.iter().any(|value| value.as_str() == Some(event_type)) {
                    continue;
                }
            }
            let key = entry.get("key").and_then(Value::as_str).unwrap_or("").to_lowercase();
            if skip_anti && key == "anti" { continue; }
            if skip_games && (key == "noitu" || key == "tlmn") { continue; }
            let ignore = entry.get("ignoreCommandMessages").and_then(Value::as_bool) == Some(true);
            let allow = entry.get("allowCommandMessages").and_then(Value::as_bool) == Some(true);
            if is_command_message && (ignore || (key != "anti" && !allow)) { continue; }
            selected_commands.push(owner);
        }
    }

    json!({ "events": selected_events, "commands": selected_commands })
}

#[napi]
pub fn event_registry_plan_dispatch(input_json: String) -> napi::Result<String> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid event dispatch payload: {error}")))?;
    serde_json::to_string(&event_registry_dispatch_plan_inner(&input))
        .map_err(|error| napi::Error::from_reason(format!("serialize event dispatch plan failed: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_registry_indexes_exact_keys_separately_from_normalized_aliases() {
        let input = json!([
            {"owner":0,"names":["menu","menu-copy"],"aliases":["help"]},
            {"owner":1,"names":["help"],"aliases":["menu"]}
        ]);
        let result = command_registry_index_inner(&input);
        assert_eq!(result["directNames"], json!([
            {"name":"menu","owner":0},
            {"name":"menu-copy","owner":0},
            {"name":"help","owner":1}
        ]));
        assert_eq!(result["aliases"], json!([
            {"alias":"help","owner":0},
            {"alias":"menu","owner":1}
        ]));
        assert_eq!(result["conflicts"], json!([]));
    }

    #[test]
    fn command_alias_index_normalizes_aliases_and_tracks_conflict_insertion_order() {
        let input = json!([
            {"owner":0,"aliases":[" First Conflict ","safe","duplicate",""]},
            {"owner":0,"aliases":["FIRST CONFLICT","duplicate"]},
            {"owner":1,"aliases":[" Second Conflict "]},
            {"owner":2,"aliases":["second conflict","first conflict","third","shared"]},
            {"owner":3,"aliases":["third","shared"]}
        ]);
        let result = command_registry_index_inner(&input);
        assert_eq!(result["aliases"], json!([
            {"alias":"safe","owner":0},
            {"alias":"duplicate","owner":0}
        ]));
        assert_eq!(result["conflicts"], json!([
            {"alias":"second conflict","owners":[1,2]},
            {"alias":"first conflict","owners":[0,2]},
            {"alias":"third","owners":[2,3]},
            {"alias":"shared","owners":[2,3]}
        ]));
    }

    #[test]
    fn event_registry_index_preserves_subscription_order_and_command_filters() {
        let input = json!({
            "events": [
                {"owner":0,"hasRun":true,"key":"Join","types":["message","group_event","message"]},
                {"owner":1,"hasRun":false,"key":"broken","types":["message"]},
                {"owner":2,"hasRun":true,"key":"no-types","types":null},
                {"owner":3,"hasRun":true,"key":"Guard","types":["message"]}
            ],
            "commands": [
                {"owner":0,"hasHandleEvent":true,"key":"Anti","eventTypes":["message","reaction","message"]},
                {"owner":1,"hasHandleEvent":true,"key":"Legacy","eventTypes":null},
                {"owner":2,"hasHandleEvent":false,"key":"normal","eventTypes":["message"]},
                {"owner":3,"hasHandleEvent":true,"key":"Empty","eventTypes":[]}
            ]
        });
        let result = event_registry_index_inner(&input);
        assert_eq!(result["eventHandlers"], json!([
            {"type":"message","owners":[0,0,3]},
            {"type":"group_event","owners":[0]}
        ]));
        assert_eq!(result["commandHandlers"], json!([
            {"owner":0,"key":"anti","eventTypes":["message","reaction"]},
            {"owner":1,"key":"legacy","eventTypes":null},
            {"owner":3,"key":"empty","eventTypes":[]}
        ]));
    }


    #[test]
    fn command_alias_index_ignores_non_string_empty_aliases_and_bad_descriptors() {
        let input = json!([
            {"owner":0,"aliases":["  ","help",null,10]},
            {"owner":"bad","aliases":["ignored"]},
            {"owner":1,"aliases":["HELP"]}
        ]);
        let result = command_registry_index_inner(&input);
        assert_eq!(result["aliases"], json!([]));
        assert_eq!(result["conflicts"], json!([
            {"alias":"help","owners":[0,1]}
        ]));
    }

    #[test]
    fn bot_group_role_classification_preserves_owner_deputy_member_and_unknown() {    #[test]
    fn event_dispatch_plan_preserves_order_and_all_command_message_skip_rules() {
        let input = json!({
            "eventType":"message",
            "isCommandMessage":true,
            "skipTopchatCounter":true,
            "skipGameConsumers":true,
            "skipAnti":true,
            "skipGuard":true,
            "events":[
                {"owner":0,"key":"topchatcounter","allowCommandMessages":true},
                {"owner":1,"key":"noitu","allowCommandMessages":true},
                {"owner":2,"key":"guard","allowCommandMessages":true},
                {"owner":3,"key":"custom","allowCommandMessages":true},
                {"owner":4,"key":"blocked","ignoreCommandMessages":true,"allowCommandMessages":true},
                {"owner":5,"key":"default-deny"}
            ],
            "eventHandlers":[{"type":"message","owners":[0,1,2,3,4,5]}],
            "commandHandlers":[
                {"owner":0,"key":"anti","eventTypes":["message"],"allowCommandMessages":true},
                {"owner":1,"key":"noitu","eventTypes":["message"],"allowCommandMessages":true},
                {"owner":2,"key":"tlmn","eventTypes":null,"allowCommandMessages":true},
                {"owner":3,"key":"custom","eventTypes":["message"],"allowCommandMessages":true},
                {"owner":4,"key":"ignored","eventTypes":["message"],"allowCommandMessages":true,"ignoreCommandMessages":true},
                {"owner":5,"key":"legacy","eventTypes":null,"allowCommandMessages":false}
            ]
        });
        assert_eq!(event_registry_dispatch_plan_inner(&input), json!({ "events":[3], "commands":[3] }));
    }

    #[test]
    fn event_dispatch_plan_keeps_untyped_legacy_handlers_and_duplicate_subscriptions() {
        let input = json!({
            "eventType":"reaction",
            "events":[
                {"owner":0,"key":"join","allowCommandMessages":false},
                {"owner":1,"key":"anti","allowCommandMessages":true}
            ],
            "eventHandlers":[{"type":"reaction","owners":[0,0,1]}],
            "commandHandlers":[
                {"owner":2,"key":"legacy","eventTypes":null},
                {"owner":3,"key":"typed","eventTypes":["message"]}
            ]
        });
        assert_eq!(event_registry_dispatch_plan_inner(&input), json!({ "events":[0,0,1], "commands":[2] }));
    }


        assert_eq!(group_classify_bot_role_inner(true, true, "bot", true, &vec![], "bot"), "owner");
        assert_eq!(group_classify_bot_role_inner(true, true, "owner", true, &vec!["bot".to_string()], "bot"), "deputy");
        assert_eq!(group_classify_bot_role_inner(true, true, "owner", true, &vec!["admin".to_string()], "bot"), "member");
        assert_eq!(group_classify_bot_role_inner(true, false, "", true, &vec!["bot".to_string()], "bot"), "deputy");
        assert_eq!(group_classify_bot_role_inner(true, false, "", true, &vec![], "bot"), "unknown");
        assert_eq!(group_classify_bot_role_inner(true, true, "owner", false, &vec![], "bot"), "unknown");
        assert_eq!(group_classify_bot_role_inner(false, true, "bot", true, &vec!["bot".to_string()], "bot"), "unknown");
        assert_eq!(group_classify_bot_role_inner(true, true, "bot", true, &vec![], ""), "unknown");
    }

    #[test]
    fn control_policy_is_case_insensitive_and_only_allows_on_or_status() {
        assert!(is_allowed_control_inner(" BOT ", "On"));
        assert!(is_allowed_control_inner("bot", "STATUS"));
        assert!(!is_allowed_control_inner("bot", "off"));
        assert!(!is_allowed_control_inner("menu", "on"));
        assert!(!is_allowed_control_inner("", "on"));
    }

    #[test]
    fn message_parser_respects_prefix_and_javascript_whitespace() {
        assert!(is_allowed_control_message_inner("/bot on", "/"));
        assert!(is_allowed_control_message_inner("!BOT\u{FEFF}STATUS", "!"));
        assert!(is_allowed_control_message_inner("::bot\u{00A0}on", "::"));
        assert!(!is_allowed_control_message_inner("bot on", "/"));
        assert!(!is_allowed_control_message_inner("/bot off", "/"));
        assert!(!is_allowed_control_message_inner("/menu on", "/"));
        assert!(!is_allowed_control_message_inner("/bot\u{0085}on", "/"));
        assert!(!is_allowed_control_message_inner("/bot on", ""));
    }

    #[test]
    fn sensitive_command_policy_requires_an_exact_registered_group_match() {
        let registered = vec!["admin-group".to_string(), "secondary".to_string()];
        assert!(group_sensitive_command_admission_inner(false, &[], "ordinary"));
        assert!(group_sensitive_command_admission_inner(true, &registered, "admin-group"));
        assert!(group_sensitive_command_admission_inner(true, &registered, "secondary"));
        assert!(!group_sensitive_command_admission_inner(true, &registered, "ADMIN-GROUP"));
        assert!(!group_sensitive_command_admission_inner(true, &registered, "unknown"));
        assert!(!group_sensitive_command_admission_inner(true, &[], "admin-group"));
    }

    #[test]
    fn command_disabled_policy_preserves_exact_membership_and_bot_exception() {
        let disabled = vec!["stk".to_string(), "menu".to_string(), "bot".to_string()];
        assert!(group_is_command_disabled_inner(&disabled, "stk"));
        assert!(group_is_command_disabled_inner(&disabled, "menu"));
        assert!(!group_is_command_disabled_inner(&disabled, "STK"));
        assert!(!group_is_command_disabled_inner(&disabled, "scl"));
        assert!(!group_is_command_disabled_inner(&disabled, "bot"));
        assert!(!group_is_command_disabled_inner(&[], "stk"));
    }

    #[test]
    fn combined_group_message_admission_preserves_off_group_control_rules() {
        assert_eq!(group_message_admission_inner(true, "/hello", "/"), vec![true, false]);
        assert_eq!(group_message_admission_inner(true, "/bot on", "/"), vec![true, false]);
        assert_eq!(group_message_admission_inner(false, "/bot on", "/"), vec![false, true]);
        assert_eq!(group_message_admission_inner(false, "/bot status extra", "/"), vec![false, true]);
        assert_eq!(group_message_admission_inner(false, "/bot off", "/"), vec![false, false]);
        assert_eq!(group_message_admission_inner(false, "/menu on", "/"), vec![false, false]);
        assert_eq!(group_message_admission_inner(false, "/bot on", ""), vec![false, false]);
    }

    #[test]
    fn moderation_skip_policy_preserves_snapshot_fail_open_and_explicit_skips() {
        assert_eq!(
            group_resolve_moderation_skips_inner(false, false, false, false, false, &[], false),
            vec![true, true]
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, false, false, false, true, &[false], false),
            vec![false, false],
            "a missing group snapshot must fail open"
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, true, false, false, true, &[false, false], false),
            vec![true, true]
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, true, false, false, true, &[true, false], false),
            vec![false, true]
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, true, false, false, true, &[false], true),
            vec![true, false]
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, true, true, false, false, &[], true),
            vec![true, false]
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, true, false, true, false, &[], false),
            vec![false, true]
        );
        assert_eq!(
            group_resolve_moderation_skips_inner(true, true, false, false, false, &[], false),
            vec![false, true],
            "missing Anti rule metadata must not skip Anti"
        );
    }

    #[test]
    fn game_message_router_preserves_noitu_priority_and_group_only_tlmn() {
        assert_eq!(group_game_message_routes_inner(false, true, false, true, true), vec![false, false]);
        assert_eq!(group_game_message_routes_inner(true, true, true, false, true), vec![false, false]);
        assert_eq!(group_game_message_routes_inner(true, false, false, false, true), vec![true, false]);
        assert_eq!(group_game_message_routes_inner(true, true, false, false, true), vec![true, true]);
        assert_eq!(group_game_message_routes_inner(true, true, false, false, false), vec![false, true]);
    }

    #[test]
    fn group_enabled_flags_match_ids_without_enabling_empty_ids() {
        let flags = group_enabled_flags(
            vec!["g1".to_string(), "".to_string(), "g3".to_string()],
            vec!["g1".to_string(), "g2".to_string(), "".to_string(), "g3".to_string()],
        );
        assert_eq!(flags, vec![true, false, false, true]);
    }

    #[test]
    fn snapshots_keep_order_and_filter_empty_ids() {
        let result = group_state_snapshot(
            vec!["g1".to_string(), "".to_string(), "g2".to_string()],
            vec![true, true, false],
        );
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].gid, "g1");
        assert!(result[0].bot_enabled);
        assert_eq!(result[1].gid, "g2");
        assert!(!result[1].bot_enabled);
    }

    #[test]
    fn short_flag_arrays_default_missing_snapshot_values_to_off() {
        let result = group_state_snapshot(
            vec!["g1".to_string(), "g2".to_string()],
            vec![true],
        );
        assert_eq!(result.len(), 2);
        assert!(result[0].bot_enabled);
        assert!(!result[1].bot_enabled);
    }
}


fn requester_normalize_uid_inner(value: &str) -> String {
    trim_js(value).to_string()
}

fn requester_includes_uid_inner(values: &[String], uid: &str) -> bool {
    let target = requester_normalize_uid_inner(uid);
    !target.is_empty() && values.iter().any(|value| requester_normalize_uid_inner(value) == target)
}

fn requester_get_admin_ids_inner(
    configured_admins: Vec<String>,
    runtime_admins: Vec<String>,
) -> Vec<String> {
    let mut seen = HashSet::new();
    configured_admins
        .into_iter()
        .chain(runtime_admins)
        .map(|value| requester_normalize_uid_inner(&value))
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .collect()
}

fn requester_get_owner_id_inner(explicit_owner: &str, configured_admins: &[String]) -> String {
    let explicit = requester_normalize_uid_inner(explicit_owner);
    if !explicit.is_empty() {
        return explicit;
    }
    configured_admins
        .iter()
        .map(|value| requester_normalize_uid_inner(value))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn requester_is_bot_admin_inner(
    uid: &str,
    configured_admins: &[String],
    runtime_admins: &[String],
) -> bool {
    let admins = requester_get_admin_ids_inner(
        configured_admins.to_vec(),
        runtime_admins.to_vec(),
    );
    requester_includes_uid_inner(&admins, uid)
}

fn requester_is_support_user_inner(
    uid: &str,
    runtime_support: &[String],
    configured_support: &[String],
) -> bool {
    requester_includes_uid_inner(
        &runtime_support.iter().chain(configured_support.iter()).cloned().collect::<Vec<_>>(),
        uid,
    )
}

fn requester_is_bot_owner_inner(uid: &str, explicit_owner: &str, configured_admins: &[String]) -> bool {
    let owner = requester_get_owner_id_inner(explicit_owner, configured_admins);
    !owner.is_empty() && owner == requester_normalize_uid_inner(uid)
}

fn requester_role_inner(
    uid: &str,
    explicit_owner: &str,
    configured_admins: Vec<String>,
    runtime_admins: Vec<String>,
    runtime_support: Vec<String>,
    configured_support: Vec<String>,
) -> String {
    let configured_owner_admins = configured_admins.clone();
    if requester_is_bot_owner_inner(uid, explicit_owner, &configured_owner_admins) {
        return "owner".to_string();
    }
    if requester_is_bot_admin_inner(uid, &configured_admins, &runtime_admins) {
        return "admin".to_string();
    }
    if requester_is_support_user_inner(uid, &runtime_support, &configured_support) {
        return "support".to_string();
    }
    "member".to_string()
}

#[napi]
pub fn requester_normalize_uid(value: String) -> String {
    requester_normalize_uid_inner(&value)
}

#[napi]
pub fn requester_includes_uid(values: Vec<String>, uid: String) -> bool {
    requester_includes_uid_inner(&values, &uid)
}

#[napi]
pub fn requester_get_admin_ids(
    configured_admins: Vec<String>,
    runtime_admins: Vec<String>,
) -> Vec<String> {
    requester_get_admin_ids_inner(configured_admins, runtime_admins)
}

#[napi]
pub fn requester_get_bot_owner_id(
    explicit_owner: String,
    configured_admins: Vec<String>,
) -> String {
    requester_get_owner_id_inner(&explicit_owner, &configured_admins)
}

#[napi]
pub fn requester_is_bot_admin(
    uid: String,
    configured_admins: Vec<String>,
    runtime_admins: Vec<String>,
) -> bool {
    requester_is_bot_admin_inner(&uid, &configured_admins, &runtime_admins)
}

#[napi]
pub fn requester_is_support_user(
    uid: String,
    runtime_support: Vec<String>,
    configured_support: Vec<String>,
) -> bool {
    requester_is_support_user_inner(&uid, &runtime_support, &configured_support)
}

#[napi]
pub fn requester_is_bot_owner(
    uid: String,
    explicit_owner: String,
    configured_admins: Vec<String>,
) -> bool {
    requester_is_bot_owner_inner(&uid, &explicit_owner, &configured_admins)
}

#[napi]
pub fn requester_role(
    uid: String,
    explicit_owner: String,
    configured_admins: Vec<String>,
    runtime_admins: Vec<String>,
    runtime_support: Vec<String>,
    configured_support: Vec<String>,
) -> String {
    requester_role_inner(
        &uid,
        &explicit_owner,
        configured_admins,
        runtime_admins,
        runtime_support,
        configured_support,
    )
}

#[cfg(test)]
mod requester_tests {
    use super::*;

    #[test]
    fn uid_normalization_uses_javascript_string_trim_whitespace() {
        assert_eq!(requester_normalize_uid_inner("\u{FEFF} 12345\u{00A0}"), "12345");
        assert_eq!(requester_normalize_uid_inner("\u{0085}12345\u{0085}"), "\u{0085}12345\u{0085}");
        assert_eq!(requester_normalize_uid_inner("  "), "");
    }

    #[test]
    fn admin_ids_are_deduplicated_in_config_then_runtime_order() {
        let result = requester_get_admin_ids_inner(
            vec![" owner ".to_string(), "admin".to_string(), "owner".to_string()],
            vec![" admin ".to_string(), "runtime".to_string(), "".to_string()],
        );
        assert_eq!(result, vec!["owner", "admin", "runtime"]);
    }

    #[test]
    fn explicit_owner_is_preferred_and_runtime_admin_never_becomes_owner() {
        assert_eq!(
            requester_get_owner_id_inner(" explicit ", &vec!["configured".to_string()]),
            "explicit"
        );
        assert_eq!(
            requester_get_owner_id_inner("", &vec!["".to_string(), "primary".to_string(), "second".to_string()]),
            "primary"
        );
        assert!(!requester_is_bot_owner_inner("runtime", "", &vec![]));
    }

    #[test]
    fn role_priority_is_owner_then_admin_then_support_then_member() {
        let config_admins = vec!["owner".to_string(), "both".to_string()];
        let runtime_admins = vec!["admin".to_string(), "both".to_string()];
        let runtime_support = vec!["support".to_string(), "both".to_string()];
        let config_support = vec!["config-support".to_string()];
        let role = |uid: &str| requester_role_inner(
            uid,
            "",
            config_admins.clone(),
            runtime_admins.clone(),
            runtime_support.clone(),
            config_support.clone(),
        );
        assert_eq!(role("owner"), "owner");
        assert_eq!(role("both"), "admin");
        assert_eq!(role("support"), "support");
        assert_eq!(role("config-support"), "support");
        assert_eq!(role("member"), "member");
    }

    #[test]
    fn uid_membership_rejects_empty_targets_and_normalizes_each_value() {
        assert!(requester_includes_uid_inner(&vec![" 123 ".to_string()], "123"));
        assert!(!requester_includes_uid_inner(&vec!["123".to_string()], " "));
        assert!(!requester_includes_uid_inner(&vec![], "123"));
    }
}


const ANTI_PROTECTION_KEYS_RUST: [&str; 21] = [
    "anti_nude",
    "anti_undo",
    "anti_danger_link",
    "anti_sticker_spam",
    "anti_link",
    "anti_spam",
    "anti_card",
    "anti_doodle",
    "anti_file",
    "anti_gif",
    "anti_join",
    "anti_location",
    "anti_other",
    "anti_photo",
    "anti_qr",
    "anti_reaction",
    "anti_sticker",
    "anti_taghide",
    "anti_video",
    "anti_voice",
    "anti_word",
];

#[napi(object)]
pub struct AntiProtectionEntry {
    pub key: String,
    pub enabled: bool,
}

fn anti_is_supported_feature_inner(feature: &str) -> bool {
    ANTI_PROTECTION_KEYS_RUST.contains(&feature)
}

fn anti_protection_state_inner(values: Vec<bool>) -> Vec<AntiProtectionEntry> {
    ANTI_PROTECTION_KEYS_RUST
        .iter()
        .enumerate()
        .map(|(index, key)| AntiProtectionEntry {
            key: (*key).to_string(),
            enabled: values.get(index).copied().unwrap_or(false),
        })
        .collect()
}

#[napi]
pub fn anti_is_supported_feature(feature: String) -> bool {
    anti_is_supported_feature_inner(&feature)
}

#[napi]
pub fn anti_protection_keys() -> Vec<String> {
    ANTI_PROTECTION_KEYS_RUST.iter().map(|key| (*key).to_string()).collect()
}

#[napi]
pub fn anti_protection_state(values: Vec<bool>) -> Vec<AntiProtectionEntry> {
    anti_protection_state_inner(values)
}

fn anti_set_protection_state_inner(
    mut values: Vec<bool>,
    feature: &str,
    enabled: bool,
) -> Option<Vec<AntiProtectionEntry>> {
    let index = ANTI_PROTECTION_KEYS_RUST
        .iter()
        .position(|key| *key == feature)?;
    values.resize(ANTI_PROTECTION_KEYS_RUST.len(), false);
    values.truncate(ANTI_PROTECTION_KEYS_RUST.len());
    values[index] = enabled;
    Some(anti_protection_state_inner(values))
}

#[napi]
pub fn anti_set_protection_state(
    values: Vec<bool>,
    feature: String,
    enabled: bool,
) -> Option<Vec<AntiProtectionEntry>> {
    anti_set_protection_state_inner(values, &feature, enabled)
}

#[cfg(test)]
mod anti_protection_tests {
    use super::*;

    #[test]
    fn supported_feature_registry_has_all_twenty_one_flags_in_legacy_order() {
        assert_eq!(ANTI_PROTECTION_KEYS_RUST.len(), 21);
        assert!(anti_is_supported_feature_inner("anti_nude"));
        assert!(anti_is_supported_feature_inner("anti_undo"));
        assert!(anti_is_supported_feature_inner("anti_qr"));
        assert!(anti_is_supported_feature_inner("anti_word"));
        assert!(!anti_is_supported_feature_inner("anti_unknown"));
        assert!(!anti_is_supported_feature_inner("ANTI_LINK"));
    }

    #[test]
    fn strict_state_mapping_preserves_key_order_and_defaults_missing_values_to_off() {
        let entries = anti_protection_state_inner(vec![true, false, true]);
        assert_eq!(entries.len(), 21);
        assert_eq!(entries[0].key, "anti_nude");
        assert!(entries[0].enabled);
        assert_eq!(entries[1].key, "anti_undo");
        assert!(!entries[1].enabled);
        assert_eq!(entries[2].key, "anti_danger_link");
        assert!(entries[2].enabled);
        assert_eq!(entries[20].key, "anti_word");
        assert!(!entries[20].enabled);
    }

    #[test]
    fn setter_changes_only_the_selected_flag_and_normalizes_the_full_state() {
        let result = anti_set_protection_state_inner(
            vec![false, true, false],
            "anti_link",
            true,
        ).expect("known anti feature should be accepted");
        assert_eq!(result.len(), ANTI_PROTECTION_KEYS_RUST.len());
        assert!(!result[0].enabled);
        assert!(result[1].enabled);
        assert!(result[4].enabled);
        assert!(!result[20].enabled);
        assert!(anti_set_protection_state_inner(vec![], "anti_unknown", true).is_none());
    }

    #[test]
    fn state_mapping_ignores_extra_input_values() {
        let values = vec![false; 25];
        let entries = anti_protection_state_inner(values);
        assert_eq!(entries.len(), ANTI_PROTECTION_KEYS_RUST.len());
        assert!(entries.iter().all(|entry| !entry.enabled));
    }
}


fn permission_check_command_role_inner(
    requires_admin: bool,
    requires_admin_or_support: bool,
    is_bot_admin: bool,
    is_support: bool,
) -> bool {
    (requires_admin && !is_bot_admin)
        || (requires_admin_or_support && !is_bot_admin && !is_support)
}

fn permission_evaluate_group_inner(
    is_private_message: bool,
    admin_only: bool,
    support_only: bool,
    box_only: bool,
    is_bot_admin: bool,
    is_support: bool,
    is_group_admin: bool,
) -> i32 {
    if is_private_message {
        return 0;
    }
    if admin_only && !is_bot_admin {
        return 1;
    }
    if support_only && !is_support && !is_bot_admin {
        return 2;
    }
    if box_only && !is_group_admin && !is_bot_admin {
        return 3;
    }
    0
}

fn permission_js_number_from_string(value: &str) -> Option<f64> {
    let value = trim_js(value);
    if value.is_empty() { return Some(0.0); }
    match value {
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        "NaN" | "+NaN" | "-NaN" => return Some(f64::NAN),
        _ => {}
    }
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok().map(|number| number as f64);
    }
    if let Some(binary) = value.strip_prefix("0b").or_else(|| value.strip_prefix("0B")) {
        return u64::from_str_radix(binary, 2).ok().map(|number| number as f64);
    }
    if let Some(octal) = value.strip_prefix("0o").or_else(|| value.strip_prefix("0O")) {
        return u64::from_str_radix(octal, 8).ok().map(|number| number as f64);
    }
    value.parse::<f64>().ok()
}

fn permission_js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Null => Some(0.0),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number.as_f64(),
        Value::String(text) => permission_js_number_from_string(text),
        // Zalo IDs are primitive strings/numbers. Arrays convert to a string
        // under JavaScript abstract equality; plain objects convert to NaN.
        Value::Array(items) => {
            let joined = items.iter().map(|item| match item {
                Value::Null => String::new(),
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(flag) => flag.to_string(),
                Value::Array(_) => String::new(),
                Value::Object(_) => "[object Object]".to_string(),
            }).collect::<Vec<_>>().join(",");
            permission_js_number_from_string(&joined)
        }
        Value::Object(_) => Some(f64::NAN),
    }
}

fn permission_js_abstract_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Bool(flag), other) => {
            let number = Value::from(if *flag { 1 } else { 0 });
            permission_js_abstract_equal(&number, other)
        }
        (other, Value::Bool(flag)) => {
            let number = Value::from(if *flag { 1 } else { 0 });
            permission_js_abstract_equal(other, &number)
        }
        (Value::Number(_), Value::String(_))
        | (Value::String(_), Value::Number(_)) => {
            match (permission_js_number(left), permission_js_number(right)) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            }
        }
        (Value::Array(_) | Value::Object(_), Value::String(_) | Value::Number(_))
        | (Value::String(_) | Value::Number(_), Value::Array(_) | Value::Object(_)) => {
            match (permission_js_number(left), permission_js_number(right)) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            }
        }
        _ => false,
    }
}

fn permission_js_strict_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        // JavaScript Array.includes compares object references, not structures.
        (Value::Array(_) | Value::Object(_), Value::Array(_) | Value::Object(_)) => false,
        _ => false,
    }
}

fn permission_resolve_group_admin_state_from_value(input: &Value) -> i32 {
    let group_info_present = input.get("groupInfoPresent").and_then(Value::as_bool).unwrap_or(false);
    let has_user_id = input.get("hasUserId").and_then(Value::as_bool).unwrap_or(false);
    if !group_info_present {
        return -1;
    }
    if !has_user_id {
        return 0;
    }

    let group_info = input.get("groupInfo").unwrap_or(&Value::Null);
    let uid = input.get("uid").unwrap_or(&Value::Null);
    let creator_matches = group_info.get("creatorId")
        .is_some_and(|creator| permission_js_abstract_equal(creator, uid));
    let admin_list_matches = group_info.get("adminIds")
        .and_then(Value::as_array)
        .is_some_and(|admins| admins.iter().any(|admin| permission_js_strict_equal(admin, uid)));
    permission_resolve_group_admin_state_inner(true, true, creator_matches, admin_list_matches)
}

fn permission_resolve_group_admin_state_inner(
    group_info_present: bool,
    has_user_id: bool,
    creator_matches: bool,
    admin_list_matches: bool,
) -> i32 {
    if !group_info_present {
        return -1;
    }
    if has_user_id && (creator_matches || admin_list_matches) {
        1
    } else {
        0
    }
}

#[napi]
pub fn permission_check_command_role(
    requires_admin: bool,
    requires_admin_or_support: bool,
    is_bot_admin: bool,
    is_support: bool,
) -> bool {
    permission_check_command_role_inner(
        requires_admin,
        requires_admin_or_support,
        is_bot_admin,
        is_support,
    )
}

#[napi]
pub fn permission_evaluate_group(
    is_private_message: bool,
    admin_only: bool,
    support_only: bool,
    box_only: bool,
    is_bot_admin: bool,
    is_support: bool,
    is_group_admin: bool,
) -> i32 {
    permission_evaluate_group_inner(
        is_private_message,
        admin_only,
        support_only,
        box_only,
        is_bot_admin,
        is_support,
        is_group_admin,
    )
}

#[napi]
pub fn permission_resolve_group_admin_state(input_json: String) -> napi::Result<i32> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid group-admin state payload: {error}")))?;
    Ok(permission_resolve_group_admin_state_from_value(&input))
}

/// Combined synchronous gate for the command hot path.
/// Returns: 0=allow, 1=role denied, 2=admin-only, 3=support-only,
/// 4=needs live group-admin lookup, 5=box-only denied.
fn permission_evaluate_command_gate_inner(
    requires_admin: bool,
    requires_admin_or_support: bool,
    is_bot_admin: bool,
    is_support: bool,
    is_private_message: bool,
    admin_only: bool,
    support_only: bool,
    box_only: bool,
    group_admin_state: i32,
) -> i32 {
    if permission_check_command_role_inner(
        requires_admin,
        requires_admin_or_support,
        is_bot_admin,
        is_support,
    ) {
        return 1;
    }
    if is_private_message {
        return 0;
    }
    if admin_only && !is_bot_admin {
        return 2;
    }
    if support_only && !is_support && !is_bot_admin {
        return 3;
    }
    if box_only && !is_bot_admin && group_admin_state != 1 {
        return if group_admin_state < 0 { 4 } else { 5 };
    }
    0
}

#[napi]
pub fn permission_evaluate_command_gate(
    requires_admin: bool,
    requires_admin_or_support: bool,
    is_bot_admin: bool,
    is_support: bool,
    is_private_message: bool,
    admin_only: bool,
    support_only: bool,
    box_only: bool,
    group_admin_state: i32,
) -> i32 {
    let group_admin_state = match group_admin_state {
        -1 | 0 | 1 => group_admin_state,
        _ => -1,
    };
    permission_evaluate_command_gate_inner(
        requires_admin,
        requires_admin_or_support,
        is_bot_admin,
        is_support,
        is_private_message,
        admin_only,
        support_only,
        box_only,
        group_admin_state,
    )
}

/// Single N-API crossing for identity role resolution and command admission.
/// Returns [decision, is_bot_admin, is_support], with role flags encoded as 0/1.
fn permission_evaluate_user_command_gate_inner(
    uid: &str,
    configured_admins: &[String],
    runtime_admins: &[String],
    runtime_support: &[String],
    configured_support: &[String],
    requires_admin: bool,
    requires_admin_or_support: bool,
    is_private_message: bool,
    admin_only: bool,
    support_only: bool,
    box_only: bool,
    group_admin_state: i32,
) -> Vec<i32> {
    let is_bot_admin = requester_is_bot_admin_inner(uid, configured_admins, runtime_admins);
    let is_support = requester_is_support_user_inner(uid, runtime_support, configured_support);
    let decision = permission_evaluate_command_gate_inner(
        requires_admin,
        requires_admin_or_support,
        is_bot_admin,
        is_support,
        is_private_message,
        admin_only,
        support_only,
        box_only,
        group_admin_state,
    );
    vec![decision, if is_bot_admin { 1 } else { 0 }, if is_support { 1 } else { 0 }]
}

#[napi]
pub fn permission_evaluate_user_command_gate(
    uid: String,
    configured_admins: Vec<String>,
    runtime_admins: Vec<String>,
    runtime_support: Vec<String>,
    configured_support: Vec<String>,
    requires_admin: bool,
    requires_admin_or_support: bool,
    is_private_message: bool,
    admin_only: bool,
    support_only: bool,
    box_only: bool,
    group_admin_state: i32,
) -> Vec<i32> {
    let group_admin_state = match group_admin_state {
        -1 | 0 | 1 => group_admin_state,
        _ => -1,
    };
    permission_evaluate_user_command_gate_inner(
        &uid,
        &configured_admins,
        &runtime_admins,
        &runtime_support,
        &configured_support,
        requires_admin,
        requires_admin_or_support,
        is_private_message,
        admin_only,
        support_only,
        box_only,
        group_admin_state,
    )
}

#[cfg(test)]
mod permission_policy_tests {
    use super::*;

    #[test]
    fn command_role_gate_preserves_admin_and_support_levels() {
        assert!(permission_check_command_role_inner(true, false, false, false));
        assert!(!permission_check_command_role_inner(true, false, true, false));
        assert!(permission_check_command_role_inner(false, true, false, false));
        assert!(!permission_check_command_role_inner(false, true, false, true));
        assert!(!permission_check_command_role_inner(false, false, false, false));
    }

    #[test]
    fn group_permission_order_is_private_then_admin_then_support_then_box() {
        assert_eq!(permission_evaluate_group_inner(true, true, true, true, false, false, false), 0);
        assert_eq!(permission_evaluate_group_inner(false, true, true, true, false, false, false), 1);
        assert_eq!(permission_evaluate_group_inner(false, false, true, true, false, false, false), 2);
        assert_eq!(permission_evaluate_group_inner(false, false, false, true, false, false, false), 3);
        assert_eq!(permission_evaluate_group_inner(false, true, true, true, true, true, false), 0);
        assert_eq!(permission_evaluate_group_inner(false, false, false, true, false, false, true), 0);
    }

    #[test]
    fn combined_command_gate_preserves_role_priority_and_live_admin_lookup() {
        let gate = permission_evaluate_command_gate_inner;
        assert_eq!(gate(true, false, false, false, false, true, false, false, -1), 1);
        assert_eq!(gate(false, true, false, false, false, true, false, false, -1), 1);
        assert_eq!(gate(false, false, false, false, true, true, true, true, -1), 0);
        assert_eq!(gate(false, false, false, false, false, true, false, false, -1), 2);
        assert_eq!(gate(false, false, false, false, false, false, true, false, -1), 3);
        assert_eq!(gate(false, false, false, false, false, false, false, true, -1), 4);
        assert_eq!(gate(false, false, false, false, false, false, false, true, 0), 5);
        assert_eq!(gate(false, false, false, false, false, false, false, true, 1), 0);
        assert_eq!(gate(false, false, true, false, false, true, true, true, 0), 0);
    }

    #[test]
    fn user_command_gate_resolves_admin_and_support_with_the_gate() {
        let configured_admins = vec![" owner ".to_string()];
        let runtime_admins = vec!["admin".to_string()];
        let runtime_support = vec!["helper".to_string()];
        let configured_support = vec!["support".to_string()];

        assert_eq!(
            permission_evaluate_user_command_gate_inner(
                "owner", &configured_admins, &runtime_admins, &runtime_support,
                &configured_support, true, false, false, true, false, false, -1
            ),
            vec![0, 1, 0]
        );
        assert_eq!(
            permission_evaluate_user_command_gate_inner(
                "helper", &configured_admins, &runtime_admins, &runtime_support,
                &configured_support, false, true, false, false, true, false, -1
            ),
            vec![0, 0, 1]
        );
        assert_eq!(
            permission_evaluate_user_command_gate_inner(
                "ordinary", &configured_admins, &runtime_admins, &runtime_support,
                &configured_support, true, false, false, false, false, false, -1
            ),
            vec![1, 0, 0]
        );
        assert_eq!(
            permission_evaluate_user_command_gate_inner(
                "helper", &configured_admins, &runtime_admins, &runtime_support,
                &configured_support, false, false, false, false, false, true, -1
            ),
            vec![4, 0, 1]
        );
        assert_eq!(
            permission_evaluate_user_command_gate_inner(
                "admin", &configured_admins, &runtime_admins, &runtime_support,
                &configured_support, false, false, false, false, false, true, -1
            ),
            vec![0, 1, 0]
        );
    }

    #[test]
    #[test]
    fn group_admin_value_resolution_preserves_javascript_loose_and_strict_equality() {
        let resolve = |group_info: Value, uid: Value, has_user_id: bool| {
            permission_resolve_group_admin_state_from_value(&json!({
                "groupInfoPresent": true,
                "hasUserId": has_user_id,
                "groupInfo": group_info,
                "uid": uid
            }))
        };

        assert_eq!(resolve(json!({"creatorId":123}), json!("123"), true), 1);
        assert_eq!(resolve(json!({"creatorId":" 123 "}), json!(123), true), 1);
        assert_eq!(resolve(json!({"creatorId":"0x10"}), json!(16), true), 1);
        assert_eq!(resolve(json!({"creatorId":false}), json!(0), true), 1);
        assert_eq!(resolve(json!({"creatorId":0}), json!(false), true), 1);
        assert_eq!(resolve(json!({"adminIds":[123]}), json!("123"), true), 0);
        assert_eq!(resolve(json!({"adminIds":[123]}), json!(123), true), 1);
        assert_eq!(resolve(json!({"adminIds":["123"]}), json!(123), true), 0);
        assert_eq!(resolve(json!({"adminIds":[true]}), json!(1), true), 0);
        assert_eq!(resolve(json!({"creatorId":"u1"}), json!(""), false), 0);
        assert_eq!(permission_resolve_group_admin_state_from_value(&json!({
            "groupInfoPresent": false, "hasUserId": true
        })), -1);
    }

    #[test]
    fn group_admin_resolution_keeps_unknown_false_and_true_as_distinct_states() {
        assert_eq!(permission_resolve_group_admin_state_inner(false, true, true, true), -1);
        assert_eq!(permission_resolve_group_admin_state_inner(true, false, true, true), 0);
        assert_eq!(permission_resolve_group_admin_state_inner(true, true, false, false), 0);
        assert_eq!(permission_resolve_group_admin_state_inner(true, true, true, false), 1);
        assert_eq!(permission_resolve_group_admin_state_inner(true, true, false, true), 1);
    }
}


#[napi(object)]
pub struct RestartPlanNative {
    pub timestamps: Vec<f64>,
    pub attempts: f64,
    pub delay_ms: f64,
    pub cooldown: bool,
}

fn restart_plan_inner(
    history: Vec<f64>,
    now: f64,
    window_ms: f64,
    max_attempts: f64,
    base_delay_ms: f64,
    max_delay_ms: f64,
) -> RestartPlanNative {
    let cutoff = now - window_ms;
    let mut timestamps: Vec<f64> = history
        .into_iter()
        .filter(|timestamp| timestamp.is_finite() && *timestamp > cutoff && *timestamp <= now)
        .collect();
    timestamps.push(now);

    let attempts = timestamps.len() as f64;
    if attempts > max_attempts {
        let next_allowed_at = timestamps.first().copied().unwrap_or(now) + window_ms + 1.0;
        return RestartPlanNative {
            timestamps,
            attempts,
            delay_ms: (next_allowed_at - now).max(1000.0),
            cooldown: true,
        };
    }

    let exponent = (attempts - 1.0).max(0.0);
    let exponential_delay = base_delay_ms * 2.0_f64.powf(exponent);
    RestartPlanNative {
        timestamps,
        attempts,
        delay_ms: exponential_delay.min(max_delay_ms),
        cooldown: false,
    }
}

#[napi]
pub fn restart_plan(
    history: Vec<f64>,
    now: f64,
    window_ms: f64,
    max_attempts: f64,
    base_delay_ms: f64,
    max_delay_ms: f64,
) -> RestartPlanNative {
    restart_plan_inner(history, now, window_ms, max_attempts, base_delay_ms, max_delay_ms)
}

#[cfg(test)]
mod restart_policy_tests {
    use super::*;

    #[test]
    fn restart_backoff_is_exponential_and_capped() {
        let first = restart_plan_inner(vec![], 1000.0, 600_000.0, 5.0, 1000.0, 15000.0);
        assert_eq!(first.attempts, 1.0);
        assert_eq!(first.delay_ms, 1000.0);
        assert!(!first.cooldown);

        let second = restart_plan_inner(first.timestamps, 1200.0, 600_000.0, 5.0, 1000.0, 15000.0);
        assert_eq!(second.attempts, 2.0);
        assert_eq!(second.delay_ms, 2000.0);

        let third = restart_plan_inner(second.timestamps, 1500.0, 600_000.0, 5.0, 1000.0, 15000.0);
        assert_eq!(third.attempts, 3.0);
        assert_eq!(third.delay_ms, 4000.0);
    }

    #[test]
    fn cooldown_uses_the_oldest_retained_timestamp_and_minimum_one_second() {
        let plan = restart_plan_inner(
            vec![100.0, 200.0, 300.0, 400.0, 500.0],
            600.0,
            10_000.0,
            5.0,
            1000.0,
            15000.0,
        );
        assert_eq!(plan.attempts, 6.0);
        assert_eq!(plan.delay_ms, 9501.0);
        assert!(plan.cooldown);
    }

    #[test]
    fn filtering_is_strict_and_preserves_input_order() {
        let plan = restart_plan_inner(
            vec![100.0, 950.0, 1200.0, f64::NAN, f64::INFINITY, 900.0],
            1000.0,
            500.0,
            5.0,
            1000.0,
            15000.0,
        );
        assert_eq!(plan.timestamps, vec![950.0, 900.0, 1000.0]);
        assert_eq!(plan.attempts, 3.0);
    }

    #[test]
    fn zero_base_or_max_delay_is_valid_and_not_forced_to_default() {
        let plan = restart_plan_inner(vec![], 1000.0, 500.0, 5.0, 0.0, 0.0);
        assert_eq!(plan.delay_ms, 0.0);
        assert!(!plan.cooldown);
    }
}


#[napi(object)]
pub struct HttpRequestPolicyNative {
    pub timeout_ms: f64,
    pub retries: f64,
    pub delay_ms: f64,
    pub max_delay_ms: f64,
}

fn request_bounded_integer_inner(
    parsed: f64,
    valid: bool,
    min: f64,
    max: f64,
    fallback: f64,
) -> f64 {
    if !valid {
        return fallback;
    }
    min.max(max.min(parsed))
}

fn request_policy_inner(
    configured_timeout: f64,
    configured_timeout_valid: bool,
    environment_timeout: f64,
    environment_timeout_valid: bool,
    configured_retries: f64,
    configured_retries_valid: bool,
    environment_retries: f64,
    environment_retries_valid: bool,
    environment_delay: f64,
    environment_delay_valid: bool,
    configured_delay: f64,
    configured_delay_valid: bool,
) -> HttpRequestPolicyNative {
    let configured_timeout = request_bounded_integer_inner(
        configured_timeout, configured_timeout_valid, 1000.0, 15000.0, 8000.0
    );
    let timeout_ms = request_bounded_integer_inner(
        environment_timeout, environment_timeout_valid, 1000.0, 15000.0, configured_timeout
    );

    let configured_retries = request_bounded_integer_inner(
        configured_retries, configured_retries_valid, 0.0, 1.0, 0.0
    );
    let retries = request_bounded_integer_inner(
        environment_retries, environment_retries_valid, 0.0, 1.0, configured_retries
    );

    let configured_delay = request_bounded_integer_inner(
        configured_delay, configured_delay_valid, 50.0, 1000.0, 250.0
    );
    let delay_ms = request_bounded_integer_inner(
        environment_delay, environment_delay_valid, 50.0, 1000.0, configured_delay
    );

    HttpRequestPolicyNative {
        timeout_ms,
        retries,
        delay_ms,
        max_delay_ms: 1500.0_f64.min(delay_ms.max(delay_ms * 2.0)),
    }
}

#[napi]
pub fn request_bounded_integer(
    parsed: f64,
    valid: bool,
    min: f64,
    max: f64,
    fallback: f64,
) -> f64 {
    request_bounded_integer_inner(parsed, valid, min, max, fallback)
}

#[napi]
pub fn resolve_http_request_policy(
    configured_timeout: f64,
    configured_timeout_valid: bool,
    environment_timeout: f64,
    environment_timeout_valid: bool,
    configured_retries: f64,
    configured_retries_valid: bool,
    environment_retries: f64,
    environment_retries_valid: bool,
    environment_delay: f64,
    environment_delay_valid: bool,
    configured_delay: f64,
    configured_delay_valid: bool,
) -> HttpRequestPolicyNative {
    request_policy_inner(
        configured_timeout,
        configured_timeout_valid,
        environment_timeout,
        environment_timeout_valid,
        configured_retries,
        configured_retries_valid,
        environment_retries,
        environment_retries_valid,
        environment_delay,
        environment_delay_valid,
        configured_delay,
        configured_delay_valid,
    )
}

#[cfg(test)]
mod http_request_policy_tests {
    use super::*;

    #[test]
    fn request_policy_uses_legacy_defaults_and_clamps_all_ranges() {
        let policy = request_policy_inner(
            0.0, false,
            0.0, false,
            0.0, false,
            0.0, false,
            0.0, false,
            0.0, false,
        );
        assert_eq!(policy.timeout_ms, 8000.0);
        assert_eq!(policy.retries, 0.0);
        assert_eq!(policy.delay_ms, 250.0);
        assert_eq!(policy.max_delay_ms, 500.0);

        let configured = request_policy_inner(
            60000.0, true,
            0.0, false,
            3.0, true,
            0.0, false,
            0.0, false,
            2500.0, true,
        );
        assert_eq!(configured.timeout_ms, 15000.0);
        assert_eq!(configured.retries, 1.0);
        assert_eq!(configured.delay_ms, 1000.0);
        assert_eq!(configured.max_delay_ms, 1500.0);
    }

    #[test]
    fn valid_environment_values_override_configured_values() {
        let policy = request_policy_inner(
            4000.0, true,
            5000.0, true,
            1.0, true,
            0.0, true,
            120.0, true,
            800.0, true,
        );
        assert_eq!(policy.timeout_ms, 5000.0);
        assert_eq!(policy.retries, 0.0);
        assert_eq!(policy.delay_ms, 120.0);
        assert_eq!(policy.max_delay_ms, 240.0);
    }

    #[test]
    fn invalid_environment_values_fall_back_to_configured_values() {
        let policy = request_policy_inner(
            5000.0, true,
            0.0, false,
            1.0, true,
            2.0, false,
            200.0, true,
            0.0, false,
        );
        assert_eq!(policy.timeout_ms, 5000.0);
        assert_eq!(policy.retries, 1.0);
        assert_eq!(policy.delay_ms, 200.0);
    }

    #[test]
    fn bounded_integer_preserves_fractional_bounds_and_fallback() {
        assert_eq!(request_bounded_integer_inner(2.5, true, 0.5, 2.0, 7.0), 2.0);
        assert_eq!(request_bounded_integer_inner(0.1, true, 0.5, 2.0, 7.0), 0.5);
        assert_eq!(request_bounded_integer_inner(1.0, false, 0.5, 2.0, 7.0), 7.0);
    }
}


struct NativeRateLimiterEntryState {
    generation: u64,
    timestamps: Vec<f64>,
    cursor: usize,
    touched_at: f64,
}

struct NativeRateLimiterState {
    window_ms: f64,
    max: f64,
    max_keys: f64,
    entries: HashMap<String, NativeRateLimiterEntryState>,
    order: BTreeMap<u64, String>,
    next_generation: u64,
    prune_cursor: Option<u64>,
    operations: u64,
}

impl NativeRateLimiterState {
    fn new(window_ms: f64, max: f64, max_keys: f64) -> Self {
        Self {
            window_ms,
            max,
            max_keys,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            next_generation: 0,
            prune_cursor: None,
            operations: 0,
        }
    }

    fn prune(&mut self, now: f64, force: bool) -> usize {
        let batch_size = if force { 1024usize } else { 256usize };
        let start = match self.prune_cursor {
            Some(cursor) => cursor,
            None => match self.order.keys().next().copied() {
                Some(generation) => generation,
                None => {
                    self.prune_cursor = None;
                    return 0;
                }
            },
        };

        let candidates: Vec<(u64, String)> = self.order
            .range(start..)
            .take(batch_size)
            .map(|(generation, key)| (*generation, key.clone()))
            .collect();

        if candidates.is_empty() {
            self.prune_cursor = None;
            return 0;
        }

        for (generation, key) in &candidates {
            let expired = self.entries.get(key)
                .map(|entry| now - entry.touched_at > self.window_ms)
                .unwrap_or(false);
            if expired {
                self.entries.remove(key);
                self.order.remove(generation);
            }
        }

        if candidates.len() < batch_size {
            // The Map iterator would have observed done within this pass.
            self.prune_cursor = None;
        } else {
            // It stops exactly at the bounded batch; done is discovered only
            // on the following prune call, matching the old JS iterator.
            self.prune_cursor = candidates.last().and_then(|(generation, _)| generation.checked_add(1));
        }

        candidates.len()
    }

    fn allow(&mut self, key: String, now: f64) -> bool {
        if key.is_empty() {
            return false;
        }

        if !self.entries.contains_key(&key) {
            if (self.entries.len() as f64) >= self.max_keys {
                self.prune(now, true);
                if (self.entries.len() as f64) >= self.max_keys {
                    if let Some(generation) = self.order.keys().next().copied() {
                        if let Some(oldest_key) = self.order.remove(&generation) {
                            self.entries.remove(&oldest_key);
                        }
                    }
                }
            }

            let generation = self.next_generation;
            self.next_generation = self.next_generation.saturating_add(1);
            self.order.insert(generation, key.clone());
            self.entries.insert(key.clone(), NativeRateLimiterEntryState {
                generation,
                timestamps: Vec::new(),
                cursor: 0,
                touched_at: now,
            });
        }

        let entry = match self.entries.get_mut(&key) {
            Some(entry) => entry,
            None => return false,
        };

        while entry.cursor < entry.timestamps.len()
            && now - entry.timestamps[entry.cursor] > self.window_ms
        {
            entry.cursor += 1;
        }

        if ((entry.timestamps.len() - entry.cursor) as f64) >= self.max {
            entry.touched_at = now;
            return false;
        }

        entry.timestamps.push(now);
        entry.touched_at = now;
        if entry.cursor >= 64 && entry.cursor * 2 >= entry.timestamps.len() {
            entry.timestamps = entry.timestamps[entry.cursor..].to_vec();
            entry.cursor = 0;
        }

        self.operations = self.operations.wrapping_add(1);
        if (self.operations & 1023) == 0 {
            self.prune(now, false);
        }
        true
    }
}

#[napi(object)]
pub struct NativeRateLimiterEntrySnapshot {
    pub key: String,
    pub timestamps: Vec<f64>,
    pub cursor: u32,
    pub touched_at: f64,
}

#[napi(object)]
pub struct NativeRateLimiterSnapshot {
    pub entries: Vec<NativeRateLimiterEntrySnapshot>,
    pub operations: f64,
    pub has_prune_cursor: bool,
    pub prune_cursor_next_key: Option<String>,
}

#[napi]
pub struct NativeSlidingWindowLimiter {
    state: Mutex<NativeRateLimiterState>,
}

#[napi]
impl NativeSlidingWindowLimiter {
    #[napi(constructor)]
    pub fn new(window_ms: f64, max: f64, max_keys: f64) -> Self {
        Self {
            state: Mutex::new(NativeRateLimiterState::new(window_ms, max, max_keys)),
        }
    }

    #[napi]
    pub fn allow(&self, key: String, now: f64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.allow(key, now)
    }

    #[napi]
    pub fn prune(&self, now: f64, force: bool) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.prune(now, force);
    }

    #[napi]
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.entries.clear();
        state.order.clear();
        state.prune_cursor = None;
        // Match the legacy limiter: clear() does not reset its operation count.
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.entries.len().min(u32::MAX as usize) as u32
    }

    #[napi(getter)]
    pub fn operations(&self) -> f64 {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.operations as f64
    }

    #[napi(getter)]
    pub fn has_prune_cursor(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.prune_cursor.is_some()
    }

    #[napi]
    pub fn has_key(&self, key: String) -> bool {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.entries.contains_key(&key)
    }

    #[napi]
    pub fn snapshot(&self) -> NativeRateLimiterSnapshot {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let entries = state.order.iter().filter_map(|(generation, key)| {
            let entry = state.entries.get(key)?;
            if entry.generation != *generation {
                return None;
            }
            Some(NativeRateLimiterEntrySnapshot {
                key: key.clone(),
                timestamps: entry.timestamps.clone(),
                cursor: entry.cursor.min(u32::MAX as usize) as u32,
                touched_at: entry.touched_at,
            })
        }).collect();
        let prune_cursor_next_key = state.prune_cursor.and_then(|cursor| {
            state.order.range(cursor..).next().map(|(_, key)| key.clone())
        });
        NativeRateLimiterSnapshot {
            entries,
            operations: state.operations as f64,
            has_prune_cursor: state.prune_cursor.is_some(),
            prune_cursor_next_key,
        }
    }
}

#[cfg(test)]
mod native_rate_limiter_tests {
    use super::*;

    #[test]
    fn allows_max_requests_then_blocks_and_expires_strictly_after_window() {
        let mut limiter = NativeRateLimiterState::new(10_000.0, 2.0, 100.0);
        assert!(limiter.allow("u1".to_string(), 1000.0));
        assert!(limiter.allow("u1".to_string(), 2000.0));
        assert!(!limiter.allow("u1".to_string(), 3000.0));
        assert!(!limiter.allow("u1".to_string(), 11000.0));
        assert!(limiter.allow("u1".to_string(), 11001.0));
    }

    #[test]
    fn capacity_cleanup_prunes_expired_keys_before_evicting_a_live_key() {
        let mut limiter = NativeRateLimiterState::new(1000.0, 1.0, 2.0);
        assert!(limiter.allow("old-a".to_string(), 1000.0));
        assert!(limiter.allow("old-b".to_string(), 1000.0));
        assert!(limiter.allow("new-live".to_string(), 5000.0));
        assert!(!limiter.entries.contains_key("old-a"));
        assert!(!limiter.entries.contains_key("old-b"));
        assert!(limiter.entries.contains_key("new-live"));
        assert_eq!(limiter.entries.len(), 1);
    }

    #[test]
    fn prune_runs_in_bounded_rotating_batches_and_resets_after_done() {
        let mut limiter = NativeRateLimiterState::new(1000.0, 1.0, 2000.0);
        for index in 0..700 {
            assert!(limiter.allow(format!("idle-{}", index), 1000.0));
        }
        limiter.prune(2001.0, false);
        assert_eq!(limiter.entries.len(), 444);
        assert!(limiter.prune_cursor.is_some());
        limiter.prune(2001.0, false);
        assert_eq!(limiter.entries.len(), 188);
        assert!(limiter.prune_cursor.is_some());
        limiter.prune(2001.0, false);
        assert_eq!(limiter.entries.len(), 0);
        assert!(limiter.prune_cursor.is_none());
    }

    #[test]
    fn clear_resets_entries_and_prune_cursor_without_resetting_operations() {
        let mut limiter = NativeRateLimiterState::new(1000.0, 1.0, 1000.0);
        for index in 0..400 {
            assert!(limiter.allow(format!("cursor-{}", index), 1000.0));
        }
        limiter.prune(2001.0, false);
        assert!(limiter.prune_cursor.is_some());
        let operations = limiter.operations;
        limiter.entries.clear();
        limiter.order.clear();
        limiter.prune_cursor = None;
        assert!(limiter.entries.is_empty());
        assert!(limiter.prune_cursor.is_none());
        assert_eq!(limiter.operations, operations);
    }
}


#[derive(Clone, Copy)]
struct NativeLruCacheEntry {
    expires_at: f64,
    version: u64,
}

struct NativeLruCacheState {
    max_entries: usize,
    default_ttl_ms: f64,
    entries: HashMap<String, NativeLruCacheEntry>,
    order: VecDeque<(String, u64)>,
    sequence: u64,
    hits: u64,
    misses: u64,
}

impl NativeLruCacheState {
    fn new(max_entries: f64, default_ttl_ms: f64) -> Self {
        let max_entries = if !max_entries.is_finite() {
            usize::MAX
        } else if max_entries < 0.0 {
            0
        } else {
            max_entries.floor().min(usize::MAX as f64) as usize
        };
        Self {
            max_entries,
            default_ttl_ms,
            entries: HashMap::new(),
            order: VecDeque::new(),
            sequence: 0,
            hits: 0,
            misses: 0,
        }
    }

    fn next_version(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    // A hit appends a new version instead of mutating the deque in place.
    // Old versions are skipped during eviction, so a hot key could otherwise
    // grow this queue without bound. Compact only after crossing a loose
    // threshold to keep normal cache hits O(1) while bounding stale metadata.
    fn compact_order_if_needed(&mut self) {
        if self.entries.is_empty() {
            self.order.clear();
            return;
        }

        let max_order_len = self.entries.len().saturating_mul(2).saturating_add(64);
        if self.order.len() <= max_order_len {
            return;
        }

        let entries = &self.entries;
        self.order.retain(|(key, version)| {
            entries.get(key).is_some_and(|entry| entry.version == *version)
        });
    }

    fn has(&mut self, key: &str, now_ms: f64) -> bool {
        // Match the JavaScript get/has boundary: expiresAt === now is still live.
        let expired = self.entries.get(key)
            .map(|entry| entry.expires_at < now_ms)
            .unwrap_or(false);
        if expired {
            self.entries.remove(key);
            self.compact_order_if_needed();
            return false;
        }
        self.entries.contains_key(key)
    }

    fn get(&mut self, key: &str, now_ms: f64) -> bool {
        if !self.has(key, now_ms) {
            self.misses = self.misses.saturating_add(1);
            return false;
        }

        self.hits = self.hits.saturating_add(1);
        let version = self.next_version();
        if let Some(entry) = self.entries.get_mut(key) {
            entry.version = version;
        }
        self.order.push_back((key.to_string(), version));
        self.compact_order_if_needed();
        true
    }

    // Anti-Recall treats expiresAt equal to now as expired. Preserve has/get's
    // existing boundary for other consumers and expose an inclusive lookup.
    fn get_inclusive(&mut self, key: &str, now_ms: f64) -> bool {
        let expired = self.entries.get(key)
            .map(|entry| entry.expires_at <= now_ms)
            .unwrap_or(false);
        if expired {
            self.entries.remove(key);
            self.compact_order_if_needed();
            self.misses = self.misses.saturating_add(1);
            return false;
        }
        if !self.entries.contains_key(key) {
            self.misses = self.misses.saturating_add(1);
            return false;
        }

        self.hits = self.hits.saturating_add(1);
        let version = self.next_version();
        if let Some(entry) = self.entries.get_mut(key) {
            entry.version = version;
        }
        self.order.push_back((key.to_string(), version));
        self.compact_order_if_needed();
        true
    }

    fn set(&mut self, key: String, ttl_ms: f64, now_ms: f64) -> Vec<String> {
        let version = self.next_version();
        self.entries.insert(key.clone(), NativeLruCacheEntry {
            expires_at: now_ms + ttl_ms,
            version,
        });
        self.order.push_back((key, version));

        let mut evicted = Vec::new();
        while self.entries.len() > self.max_entries {
            let Some((oldest_key, oldest_version)) = self.order.pop_front() else {
                break;
            };
            let is_current = self.entries.get(&oldest_key)
                .map(|entry| entry.version == oldest_version)
                .unwrap_or(false);
            if is_current {
                self.entries.remove(&oldest_key);
                evicted.push(oldest_key);
            }
        }
        self.compact_order_if_needed();
        evicted
    }

    fn invalidate(&mut self, key: &str) -> bool {
        let removed = self.entries.remove(key).is_some();
        self.compact_order_if_needed();
        removed
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        // Match the old cache contract: clear() does not reset hit/miss counters.
    }

    fn prune_expired(&mut self, now_ms: f64) -> Vec<String> {
        // Match pruneExpired's inclusive boundary (expiresAt <= now).
        let expired: Vec<String> = self.entries.iter()
            .filter_map(|(key, entry)| {
                (entry.expires_at <= now_ms).then(|| key.clone())
            })
            .collect();
        for key in &expired {
            self.entries.remove(key);
        }
        self.compact_order_if_needed();
        expired
    }

    fn stats_json(&self) -> String {
        let total = self.hits.saturating_add(self.misses);
        let hit_rate = if total > 0 {
            format!("{:.2}", self.hits as f64 / total as f64)
        } else {
            "0".to_string()
        };
        json!({
            "size": self.entries.len(),
            "max": self.max_entries,
            "ttl": self.default_ttl_ms,
            "hits": self.hits,
            "misses": self.misses,
            "hitRate": hit_rate
        }).to_string()
    }
}

#[napi]
pub struct NativeLruCacheManager {
    state: Mutex<NativeLruCacheState>,
}

#[napi]
impl NativeLruCacheManager {
    #[napi(constructor)]
    pub fn new(max_entries: f64, default_ttl_ms: f64) -> Self {
        Self {
            state: Mutex::new(NativeLruCacheState::new(max_entries, default_ttl_ms)),
        }
    }

    #[napi]
    pub fn has(&self, key: String, now_ms: f64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.has(&key, now_ms)
    }

    #[napi]
    pub fn get(&self, key: String, now_ms: f64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.get(&key, now_ms)
    }

    #[napi(js_name = "getInclusive")]
    pub fn get_inclusive(&self, key: String, now_ms: f64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.get_inclusive(&key, now_ms)
    }

    #[napi]
    pub fn set(&self, key: String, ttl_ms: f64, now_ms: f64) -> Vec<String> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.set(key, ttl_ms, now_ms)
    }

    #[napi]
    pub fn invalidate(&self, key: String) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.invalidate(&key)
    }

    #[napi]
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.clear();
    }

    #[napi(js_name = "pruneExpired")]
    pub fn prune_expired(&self, now_ms: f64) -> Vec<String> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.prune_expired(now_ms)
    }

    #[napi]
    pub fn stats(&self) -> String {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.stats_json()
    }
}

#[cfg(test)]
mod native_lru_cache_tests {
    use super::*;

    #[test]
    fn get_refreshes_lru_order_and_set_evicts_the_oldest_live_entry() {
        let mut cache = NativeLruCacheState::new(2.0, 1_000.0);
        assert!(cache.set("a".to_string(), 1_000.0, 100.0).is_empty());
        assert!(cache.set("b".to_string(), 1_000.0, 100.0).is_empty());
        assert!(cache.get("a", 101.0));
        assert_eq!(cache.set("c".to_string(), 1_000.0, 102.0), vec!["b"]);
        assert!(cache.has("a", 103.0));
        assert!(!cache.has("b", 103.0));
        assert!(cache.has("c", 103.0));
    }

    #[test]
    fn expiry_preserves_strict_get_boundary_and_inclusive_prune_boundary() {
        let mut cache = NativeLruCacheState::new(4.0, 10.0);
        cache.set("edge".to_string(), 10.0, 100.0);
        assert!(cache.has("edge", 110.0), "has/get use expiresAt < now");
        assert_eq!(cache.prune_expired(110.0), vec!["edge"]);
        assert!(!cache.has("edge", 110.0));
    }

    #[test]
    fn inclusive_lookup_expires_entries_at_the_exact_ttl_boundary() {
        let mut cache = NativeLruCacheState::new(2.0, 10.0);
        cache.set("edge".to_string(), 10.0, 100.0);
        assert!(cache.get_inclusive("edge", 109.999));
        cache.set("edge".to_string(), 10.0, 200.0);
        assert!(!cache.get_inclusive("edge", 210.0));
        assert_eq!(cache.entries.len(), 0);
    }

    #[test]
    fn clear_keeps_hit_and_miss_counters_and_stats_format() {
        let mut cache = NativeLruCacheState::new(2.0, 1_000.0);
        cache.set("a".to_string(), 1_000.0, 100.0);
        assert!(cache.get("a", 101.0));
        assert!(!cache.get("missing", 101.0));
        cache.clear();
        let stats: Value = serde_json::from_str(&cache.stats_json()).unwrap();
        assert_eq!(stats["size"], 0);
        assert_eq!(stats["hits"], 1);
        assert_eq!(stats["misses"], 1);
        assert_eq!(stats["hitRate"], "0.50");
    }

    #[test]
    fn repeated_hits_compact_stale_order_entries_and_preserve_lru_eviction() {
        let mut cache = NativeLruCacheState::new(2.0, 1_000.0);
        cache.set("a".to_string(), 1_000.0, 100.0);
        cache.set("b".to_string(), 1_000.0, 100.0);

        for _ in 0..50_000 {
            assert!(cache.get("a", 101.0));
            let maximum = cache.entries.len().saturating_mul(2).saturating_add(64);
            assert!(
                cache.order.len() <= maximum,
                "LRU order metadata grew beyond its bound: {} > {}",
                cache.order.len(),
                maximum
            );
        }

        assert_eq!(cache.set("c".to_string(), 1_000.0, 102.0), vec!["b"]);
        assert!(cache.has("a", 103.0));
        assert!(!cache.has("b", 103.0));
        assert!(cache.has("c", 103.0));
        let maximum = cache.entries.len().saturating_mul(2).saturating_add(64);
        assert!(cache.order.len() <= maximum);
    }

    #[test]
    fn invalidation_and_expiry_compact_stale_order_metadata() {
        let mut cache = NativeLruCacheState::new(4.0, 10.0);
        cache.set("hot".to_string(), 10.0, 100.0);
        for _ in 0..2_000 {
            assert!(cache.get("hot", 101.0));
        }
        assert!(cache.invalidate("hot"));
        assert!(cache.order.is_empty());

        cache.set("expires".to_string(), 10.0, 100.0);
        for _ in 0..2_000 {
            assert!(cache.get("expires", 100.0));
        }
        assert!(cache.prune_expired(110.0).contains(&"expires".to_string()));
        assert!(cache.order.is_empty());
    }

    #[test]
    fn zero_capacity_evicts_the_inserted_key() {
        let mut cache = NativeLruCacheState::new(0.0, 1_000.0);
        assert_eq!(cache.set("a".to_string(), 1_000.0, 100.0), vec!["a"]);
        assert!(!cache.has("a", 101.0));
    }
}

#[napi(object)]
pub struct SoundCloudScriptSource {
    pub script: Option<String>,
    pub url: String,
}

fn replace_ascii_case_insensitive(source: &str, needle: &str, replacement: &str) -> String {
    let bytes = source.as_bytes();
    let needle_bytes = needle.as_bytes();
    let mut output = String::with_capacity(source.len());
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        let end = cursor.saturating_add(needle_bytes.len());
        let matches = end <= bytes.len()
            && bytes[cursor..end].iter().zip(needle_bytes.iter())
                .all(|(left, right)| left.eq_ignore_ascii_case(right));
        if matches {
            output.push_str(replacement);
            cursor = end;
        } else {
            let character = source[cursor..].chars().next().unwrap_or('\0');
            output.push(character);
            cursor += character.len_utf8().max(1);
        }
    }
    output
}

fn normalize_soundcloud_source(source: &str) -> String {
    let escaped_ampersands = replace_ascii_case_insensitive(source, "\\u0026", "&");
    let escaped_equals = replace_ascii_case_insensitive(&escaped_ampersands, "\\x3d", "=");
    replace_ascii_case_insensitive(&escaped_equals, "&amp;", "&")
}

fn starts_with_ascii_case_insensitive_at(source: &str, position: usize, needle: &str) -> bool {
    let bytes = source.as_bytes();
    let needle_bytes = needle.as_bytes();
    let end = position.saturating_add(needle_bytes.len());
    end <= bytes.len()
        && bytes[position..end].iter().zip(needle_bytes.iter())
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn find_ascii_case_insensitive_from(source: &str, needle: &str, start: usize) -> Option<usize> {
    source.char_indices()
        .filter(|(position, _)| *position >= start)
        .find_map(|(position, _)| {
            starts_with_ascii_case_insensitive_at(source, position, needle)
                .then_some(position)
        })
}

fn skip_js_whitespace(source: &str, mut position: usize) -> usize {
    while position < source.len() {
        let character = match source[position..].chars().next() {
            Some(character) => character,
            None => break,
        };
        if !is_js_whitespace(character) {
            break;
        }
        position += character.len_utf8();
    }
    position
}

fn read_client_id_at(source: &str, position: usize) -> Option<String> {
    let bytes = source.as_bytes();
    let end = position.checked_add(32)?;
    let candidate = bytes.get(position..end)?;
    if !candidate.iter().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    String::from_utf8(candidate.to_vec()).ok()
}

fn extract_soundcloud_client_id_from_normalized(source: &str) -> Option<String> {
    let bytes = source.as_bytes();

    // Regex 1: [?&]client_id=([A-Za-z0-9]{32})
    let mut cursor = 0usize;
    while let Some(absolute) = find_ascii_case_insensitive_from(source, "client_id", cursor) {
        // Use an ASCII-insensitive scan for mixed-case spellings.
        if starts_with_ascii_case_insensitive_at(source, absolute, "client_id") &&
            absolute > 0 &&
            matches!(bytes[absolute - 1], b'?' | b'&')
        {
            let value_start = absolute + "client_id=".len();
            if bytes.get(absolute + "client_id".len()) == Some(&b'=') {
                if let Some(value) = read_client_id_at(source, value_start) {
                    return Some(value);
                }
            }
        }
        cursor = absolute.saturating_add(1);
        if cursor >= source.len() {
            break;
        }
    }

    // Regex 2: (client_id|clientId)\s*[=:]\s*["']?([A-Za-z0-9]{32})
    for (position, _) in source.char_indices() {
        let key_len = if starts_with_ascii_case_insensitive_at(source, position, "client_id") {
            9
        } else if starts_with_ascii_case_insensitive_at(source, position, "clientId") {
            8
        } else {
            continue;
        };
        let mut value_position = skip_js_whitespace(source, position + key_len);
        if !matches!(bytes.get(value_position), Some(b'=') | Some(b':')) {
            continue;
        }
        value_position += 1;
        value_position = skip_js_whitespace(source, value_position);
        if matches!(bytes.get(value_position), Some(b'\'') | Some(b'"')) {
            value_position += 1;
        }
        if let Some(value) = read_client_id_at(source, value_position) {
            return Some(value);
        }
    }

    // Regex 3: quoted object key, colon, quoted 32-character value.
    for (position, _) in source.char_indices() {
        match bytes.get(position) {
            Some(b'\'') | Some(b'"') => {}
            _ => continue,
        }
        let key_position = position + 1;
        let key_len = if starts_with_ascii_case_insensitive_at(source, key_position, "client_id") {
            9usize
        } else if starts_with_ascii_case_insensitive_at(source, key_position, "clientId") {
            8usize
        } else {
            continue;
        };
        let closing_key_quote = key_position + key_len;
        if !matches!(bytes.get(closing_key_quote), Some(b'\'') | Some(b'"')) {
            continue;
        }
        let mut value_position = skip_js_whitespace(source, closing_key_quote + 1);
        if bytes.get(value_position) != Some(&b':') {
            continue;
        }
        value_position = skip_js_whitespace(source, value_position + 1);
        if !matches!(bytes.get(value_position), Some(b'\'') | Some(b'"')) {
            continue;
        }
        value_position += 1;
        if let Some(value) = read_client_id_at(source, value_position) {
            if matches!(bytes.get(value_position + 32), Some(b'\'') | Some(b'"')) {
                return Some(value);
            }
        }
    }

    // Regex 4: client_id%3[dD]([A-Za-z0-9]{32})
    let mut cursor = 0usize;
    while cursor < source.len() {
        let position = match find_ascii_case_insensitive_from(source, "client_id", cursor) {
            Some(position) => position,
            None => break,
        };
        let delimiter = position + "client_id".len();
        if starts_with_ascii_case_insensitive_at(source, delimiter, "%3d") {
            if let Some(value) = read_client_id_at(source, delimiter + 3) {
                return Some(value);
            }
        }
        cursor = position + 1;
    }

    None
}

fn extract_soundcloud_client_id(source: &str) -> Option<String> {
    let normalized = normalize_soundcloud_source(source);
    extract_soundcloud_client_id_from_normalized(&normalized)
}

#[napi]
pub fn soundcloud_extract_client_id(
    sources: Vec<SoundCloudScriptSource>,
) -> Option<String> {
    // Preserve the JS adapter's order: each bundle's body is checked first,
    // followed by that bundle URL, before moving to the next bundle.
    for source in sources {
        if let Some(script) = source.script {
            if let Some(client_id) = extract_soundcloud_client_id(&script) {
                return Some(client_id);
            }
        }
        if let Some(client_id) = extract_soundcloud_client_id(&source.url) {
            return Some(client_id);
        }
    }
    None
}


fn is_js_regex_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn normalize_soundcloud_html_source(source: &str) -> String {
    let unicode_slashes = replace_ascii_case_insensitive(source, "\\u002f", "/");
    let escaped_slashes = replace_ascii_case_insensitive(&unicode_slashes, "\\/", "/");
    replace_ascii_case_insensitive(&escaped_slashes, "&amp;", "&")
}

fn find_soundcloud_attribute_value(
    source: &str,
    start: usize,
    end: usize,
) -> Option<(String, usize)> {
    let bytes = source.as_bytes();
    for (relative, _) in source.get(start..end)?.char_indices() {
        let position = start + relative;
        if position > 0 && is_js_regex_word_byte(bytes[position - 1]) {
            continue;
        }

        let attribute_len = if starts_with_ascii_case_insensitive_at(source, position, "src") {
            3usize
        } else if starts_with_ascii_case_insensitive_at(source, position, "data-src") {
            8usize
        } else if starts_with_ascii_case_insensitive_at(source, position, "href") {
            4usize
        } else {
            continue;
        };

        let mut value_position = skip_js_whitespace(source, position + attribute_len);
        if bytes.get(value_position) != Some(&b'=') {
            continue;
        }
        value_position = skip_js_whitespace(source, value_position + 1);
        let quote = match bytes.get(value_position) {
            Some(b'"') => b'"',
            Some(b'\'') => b'\'',
            _ => continue,
        };
        let value_start = value_position + 1;

        for (value_relative, character) in source.get(value_start..end)?.char_indices() {
            if character == quote as char {
                let value_end = value_start + value_relative;
                return Some((source[value_start..value_end].to_string(), value_end + 1));
            }
            // JavaScript's non-dotAll regex does not allow a newline in the
            // captured attribute value.
            if matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                break;
            }
        }
    }
    None
}

fn extract_soundcloud_script_attributes(source: &str) -> Vec<String> {
    let normalized = normalize_soundcloud_html_source(source);
    let bytes = normalized.as_bytes();
    let mut output = Vec::new();
    let mut cursor = 0usize;

    while cursor < normalized.len() {
        let relative = match normalized[cursor..].find('<') {
            Some(relative) => relative,
            None => break,
        };
        let opening = cursor + relative;
        let tag_start = opening + 1;

        let tag_len = if starts_with_ascii_case_insensitive_at(&normalized, tag_start, "script") {
            6usize
        } else if starts_with_ascii_case_insensitive_at(&normalized, tag_start, "link") {
            4usize
        } else {
            cursor = opening + 1;
            continue;
        };

        let name_end = tag_start + tag_len;
        if name_end < bytes.len() && is_js_regex_word_byte(bytes[name_end]) {
            cursor = opening + 1;
            continue;
        }

        let tag_end = normalized[name_end..]
            .find('>')
            .map(|relative_end| name_end + relative_end)
            .unwrap_or(normalized.len());

        if let Some((value, next_cursor)) =
            find_soundcloud_attribute_value(&normalized, name_end, tag_end)
        {
            output.push(value);
            cursor = next_cursor;
        } else {
            cursor = opening + 1;
        }
    }

    output
}

#[napi]
pub fn soundcloud_extract_script_attributes(html: String) -> Vec<String> {
    extract_soundcloud_script_attributes(&html)
}

#[cfg(test)]
mod soundcloud_client_id_tests {
    use super::*;

    fn id(value: &str) -> String {
        value.to_string()
    }

    #[test]
    fn parser_matches_query_assignment_object_and_percent_encoded_patterns() {
        let first = "0123456789abcdef0123456789abcdef";
        let second = "abcdef0123456789abcdef0123456789";
        assert_eq!(
            extract_soundcloud_client_id(&format!("https://api.soundcloud.com/search?client_id={first}")),
            Some(id(first))
        );
        assert_eq!(
            extract_soundcloud_client_id(&format!("clientId = \"{second}\"")),
            Some(id(second))
        );
        assert_eq!(
            extract_soundcloud_client_id(&format!("{{\"client_id\":\"{second}\"}}")),
            Some(id(second))
        );
        assert_eq!(
            extract_soundcloud_client_id(&format!("client_id%3d{first}")),
            Some(id(first))
        );
    }

    #[test]
    fn quoted_json_pattern_keeps_legacy_independent_quote_matching() {
        let value = "0123456789abcdef0123456789abcdef";
        let source = format!("'client_id\":\"{value}'");
        assert_eq!(
            extract_soundcloud_client_id(&source),
            Some(id(value))
        );
    }

    #[test]
    fn parser_decodes_the_same_escaped_ampersand_equals_and_html_entity_inputs() {
        let value = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            extract_soundcloud_client_id(&format!("x=1\\u0026client_id\\x3d{value}")),
            Some(id(value))
        );
        assert_eq!(
            extract_soundcloud_client_id(&format!("x=1&amp;client_id={value}")),
            Some(id(value))
        );
    }

    #[test]
    fn pattern_priority_matches_javascript_regex_order() {
        let query_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let assignment_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let source = format!(
            "client_id = '{assignment_id}' later ?client_id={query_id}"
        );
        assert_eq!(
            extract_soundcloud_client_id(&source),
            Some(id(query_id)),
            "the query-parameter regex is tried before the assignment regex"
        );
    }

    #[test]
    fn batch_parser_preserves_per_bundle_body_before_url_and_bundle_order() {
        let first_body = "cccccccccccccccccccccccccccccccc";
        let first_url = "dddddddddddddddddddddddddddddddd";
        let second_body = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let sources = vec![
            SoundCloudScriptSource {
                script: Some(format!("client_id='{first_body}'")),
                url: format!("https://cdn.example/script.js?client_id={first_url}"),
            },
            SoundCloudScriptSource {
                script: Some(format!("client_id='{second_body}'")),
                url: "https://cdn.example/other.js".to_string(),
            },
        ];
        assert_eq!(
            soundcloud_extract_client_id(sources),
            Some(id(first_body))
        );
    }

    #[test]
    fn script_attribute_scanner_preserves_tag_order_and_supported_attribute_names() {
        let html = r#"<script defer src="/assets/app.js"></script>
            <script type="module" src="https://a-v2.sndcdn.com/assets/chunk.mjs?v=4"></script>
            <link data-src='/assets/deferred.js'>
            <link href="/assets/player.js">
            <script src="https://example.org/not-soundcloud.js"></script>"#;
        assert_eq!(
            extract_soundcloud_script_attributes(html),
            vec![
                "/assets/app.js",
                "https://a-v2.sndcdn.com/assets/chunk.mjs?v=4",
                "/assets/deferred.js",
                "/assets/player.js",
                "https://example.org/not-soundcloud.js"
            ]
        );
    }

    #[test]
    fn script_attribute_scanner_normalizes_escaped_slashes_and_html_ampersands() {
        let html = r#"<script src="https:\/\/a-v2.sndcdn.com\/assets\/bundle.js?x=1&amp;y=2"></script>"#;
        assert_eq!(
            extract_soundcloud_script_attributes(html),
            vec!["https://a-v2.sndcdn.com/assets/bundle.js?x=1&y=2"]
        );
    }

    #[test]
    fn parser_rejects_short_and_non_alphanumeric_values() {
        assert_eq!(extract_soundcloud_client_id("client_id=short"), None);
        assert_eq!(
            extract_soundcloud_client_id("client_id=0123456789abcdef0123456789abcde!"),
            None
        );
    }
}

#[cfg(test)]
mod storage_schema_tests {
    use super::*;

    #[test]
    fn normalizes_known_tables_without_changing_legacy_record_fields() {
        let input = r#"{
            "Users": {"u1": {"userId": "u1", "data": {"balance": 10}, "legacyField": true}},
            "Threads": {"g1": {"threadId": "g1"}},
            "Ignored": {"x": {}}
        }"#;
        let output = storage_normalize_store_data(
            input.to_string(),
            vec!["Users", "Threads", "Metrics", "BotStats", "MediaCache"]
                .into_iter().map(String::from).collect()
        ).unwrap();
        let normalized: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(normalized["Users"]["u1"]["legacyField"], true);
        assert_eq!(normalized["Users"]["u1"]["data"]["balance"], 10);
        assert_eq!(normalized["Threads"]["g1"]["threadId"], "g1");
        assert_eq!(normalized["Metrics"], Value::Object(Map::new()));
        assert_eq!(normalized["BotStats"], Value::Object(Map::new()));
        assert_eq!(normalized["MediaCache"], Value::Object(Map::new()));
        assert!(normalized.get("Ignored").is_none());
    }

    #[test]
    fn rejects_invalid_roots_and_non_object_tables() {
        assert!(storage_normalize_store_data("[]".to_string(), vec!["Users".to_string()]).is_err());
        assert!(storage_normalize_store_data(r#"{"Users":[]}"#.to_string(), vec!["Users".to_string()]).is_err());
        assert!(storage_normalize_store_data(r#"{"Threads":"invalid"}"#.to_string(), vec!["Threads".to_string()]).is_err());
        assert!(storage_normalize_store_data("null".to_string(), vec!["Users".to_string()]).is_err());
    }

    #[test]
    fn counts_only_records_in_object_tables() {
        let count = storage_count_store_records(
            r#"{"Users":{"u1":{},"u2":{}},"Threads":{"g1":{}},"Metrics":[],"BotStats":null}"#.to_string(),
            vec!["Users", "Threads", "Metrics", "BotStats"].into_iter().map(String::from).collect()
        ).unwrap();
        assert_eq!(count, 3);
        assert_eq!(
            storage_count_store_records("[]".to_string(), vec!["Users".to_string()]).unwrap(),
            0
        );
    }
    #[test]
    fn native_writer_loads_normalizes_mutates_and_flushes_its_owned_snapshot() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "johntran-native-writer-{}-{nonce}", std::process::id()
        ));
        let target = directory.join("store.json");
        let temporary = directory.join("store.json.worker.tmp");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&target, r#"{"Users":{"legacy":{"balance":10}}}"#).unwrap();

        let mut writer = NativeJsonStoreWriter::new(
            target.to_string_lossy().into_owned(),
            vec!["Users".to_string(), "Threads".to_string()]
        ).unwrap();
        assert_eq!(writer.entry_count(), 2);
        writer.apply_set("Users".to_string(), "fresh".to_string(), json!({
            "data":{"balance":99},"source":"rust"
        })).unwrap();
        writer.apply_delete("Users".to_string(), "legacy".to_string()).unwrap();
        assert!(writer.flush(temporary.to_string_lossy().into_owned()).unwrap());

        let saved: Value = serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(saved["Users"]["fresh"]["data"]["balance"], 99);
        assert!(saved["Users"].get("legacy").is_none());
        assert_eq!(saved["Threads"], json!({}));
        assert!(!temporary.exists());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn pretty_serializer_preserves_unicode_and_nested_store_shape() {
        let value = json!({
            "Users": {
                "u1": {
                    "data": { "balance": 99, "label": "Hà Tĩnh" }
                }
            },
            "Threads": {}
        });
        let serialized = storage_serialize_store_pretty(value).unwrap();
        assert!(serialized.contains("\n  \"Users\":"));
        let restored: Value = serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored["Users"]["u1"]["data"]["balance"], 99);
        assert_eq!(restored["Users"]["u1"]["data"]["label"], "Hà Tĩnh");
        assert_eq!(restored["Threads"], json!({}));
    }

    #[test]
    fn atomic_writer_replaces_existing_file_from_a_temporary_sibling() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "johntran-rust-storage-{}-{nonce}",
            std::process::id()
        ));
        let target = directory.join("store.json");
        let temporary = directory.join("store.json.worker.tmp");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&target, "old-data").unwrap();

        let written = storage_write_atomic(
            target.to_string_lossy().into_owned(),
            temporary.to_string_lossy().into_owned(),
            r#"{"Users":{"u1":{"balance":99}}}"#.to_string()
        ).unwrap();

        assert!(written);
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            r#"{"Users":{"u1":{"balance":99}}}"#
        );
        assert!(!temporary.exists());
        fs::remove_dir_all(&directory).unwrap();
    }

}



// Per-command cooldown storage. The Node adapter keeps the public Map-based
// fallback for compatibility; this manager is opt-in until target-device
// benchmarks confirm that crossing the N-API boundary is worthwhile.
const MAX_COOLDOWN_USERS: usize = 5000;
const COOLDOWN_PRUNE_EVERY: u64 = 256;

#[derive(Default)]
struct NativeCooldownBucket {
    last_used: HashMap<String, f64>,
    insertion_order: VecDeque<String>,
}

fn prune_native_cooldown_bucket(
    bucket: &mut NativeCooldownBucket,
    now: f64,
    cooldown_ms: f64,
) {
    bucket.last_used.retain(|_, last_used| {
        last_used.is_finite() && now - *last_used < cooldown_ms
    });
    let live_users = &bucket.last_used;
    bucket.insertion_order.retain(|user_id| live_users.contains_key(user_id));
}

#[napi]
pub struct NativeCooldownManager {
    commands: HashMap<String, NativeCooldownBucket>,
    operations: u64,
}

#[napi]
impl NativeCooldownManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            commands: HashMap::new(),
            operations: 0,
        }
    }

    /// Returns the remaining cooldown in milliseconds, or zero when allowed.
    #[napi]
    pub fn consume(
        &mut self,
        command_name: String,
        user_id: String,
        cooldown_ms: f64,
        now: f64,
    ) -> f64 {
        if !(cooldown_ms > 0.0) {
            return 0.0;
        }

        let bucket = self.commands.entry(command_name).or_default();
        if let Some(last_used) = bucket.last_used.get(&user_id).copied() {
            let elapsed = now - last_used;
            if elapsed < cooldown_ms {
                self.operations = self.operations.saturating_add(1);
                if self.operations % COOLDOWN_PRUNE_EVERY == 0 {
                    prune_native_cooldown_bucket(bucket, now, cooldown_ms);
                }
                return cooldown_ms - elapsed;
            }
        }

        if !bucket.last_used.contains_key(&user_id) {
            bucket.insertion_order.push_back(user_id.clone());
        }
        bucket.last_used.insert(user_id, now);

        if bucket.last_used.len() > MAX_COOLDOWN_USERS {
            prune_native_cooldown_bucket(bucket, now, cooldown_ms);
            while bucket.last_used.len() > MAX_COOLDOWN_USERS {
                let Some(oldest_user_id) = bucket.insertion_order.pop_front() else {
                    break;
                };
                bucket.last_used.remove(&oldest_user_id);
            }
        } else {
            self.operations = self.operations.saturating_add(1);
            if self.operations % COOLDOWN_PRUNE_EVERY == 0 {
                prune_native_cooldown_bucket(bucket, now, cooldown_ms);
            }
        }

        0.0
    }

    #[napi]
    pub fn clear(&mut self) {
        self.commands.clear();
        self.operations = 0;
    }

    #[napi(js_name = "commandSize")]
    pub fn command_size(&self, command_name: String) -> u32 {
        self.commands
            .get(&command_name)
            .map(|bucket| bucket.last_used.len().min(u32::MAX as usize) as u32)
            .unwrap_or(0)
    }

    #[napi]
    pub fn operations(&self) -> f64 {
        self.operations as f64
    }
}

#[cfg(test)]
mod native_cooldown_manager_tests {
    use super::*;

    #[test]
    fn blocks_repeated_use_until_expiry_and_isolates_command_and_user() {
        let mut manager = NativeCooldownManager::new();
        assert_eq!(manager.consume("stk".into(), "u1".into(), 5_000.0, 10_000.0), 0.0);
        assert_eq!(manager.consume("stk".into(), "u1".into(), 5_000.0, 12_000.0), 3_000.0);
        assert_eq!(manager.consume("stk".into(), "u1".into(), 5_000.0, 15_000.0), 0.0);
        assert_eq!(manager.consume("scl".into(), "u1".into(), 5_000.0, 15_000.0), 0.0);
        assert_eq!(manager.consume("stk".into(), "u2".into(), 5_000.0, 15_000.0), 0.0);
    }

    #[test]
    fn zero_and_negative_cooldowns_do_not_allocate_state() {
        let mut manager = NativeCooldownManager::new();
        assert_eq!(manager.consume("help".into(), "u1".into(), 0.0, 1_000.0), 0.0);
        assert_eq!(manager.consume("help".into(), "u1".into(), -1.0, 1_000.0), 0.0);
        assert_eq!(manager.command_size("help".into()), 0);
    }

    #[test]
    fn capacity_pruning_preserves_map_insertion_order() {
        let mut manager = NativeCooldownManager::new();
        for index in 0..(MAX_COOLDOWN_USERS + 25) {
            assert_eq!(
                manager.consume("limited".into(), format!("user-{index}"), 60_000.0, 1_000.0),
                0.0
            );
        }
        assert_eq!(manager.command_size("limited".into()), MAX_COOLDOWN_USERS as u32);
        // Check a retained user before touching an evicted user: inserting
        // the evicted user must then evict the next-oldest retained entry.
        assert_eq!(manager.consume("limited".into(), "user-25".into(), 60_000.0, 1_001.0), 59_999.0);
        assert_eq!(manager.consume("limited".into(), "user-24".into(), 60_000.0, 1_001.0), 0.0);
    }

    #[test]
    fn pruning_removes_expired_and_non_finite_timestamps() {
        let mut bucket = NativeCooldownBucket::default();
        bucket.last_used.insert("expired".into(), 100.0);
        bucket.last_used.insert("active".into(), 950.0);
        bucket.last_used.insert("invalid".into(), f64::NAN);
        bucket.insertion_order = vec![
            "expired".into(),
            "active".into(),
            "invalid".into(),
        ].into();

        prune_native_cooldown_bucket(&mut bucket, 1_000.0, 200.0);
        assert_eq!(bucket.last_used.len(), 1);
        assert_eq!(bucket.last_used.get("active"), Some(&950.0));
        assert_eq!(bucket.insertion_order, VecDeque::from(vec!["active".to_string()]));
    }
}


// Persistent event registry used by the Node event listener. The registry
// snapshot is parsed once at construction; each incoming event passes only
// its type and a small set of flags across N-API.
#[derive(Clone)]
struct NativeEventPolicy {
    owner: u32,
    key: String,
    ignore_command_messages: bool,
    allow_command_messages: bool,
}

#[derive(Clone)]
struct NativeCommandEventPolicy {
    owner: u32,
    key: String,
    event_types: Option<Vec<String>>,
    ignore_command_messages: bool,
    allow_command_messages: bool,
}

#[napi(object)]
pub struct NativeEventDispatchPlan {
    pub events: Vec<u32>,
    pub commands: Vec<u32>,
}

#[napi]
pub struct NativeEventRegistryManager {
    event_handlers: HashMap<String, Vec<NativeEventPolicy>>,
    command_handlers: Vec<NativeCommandEventPolicy>,
}

#[napi]
impl NativeEventRegistryManager {
    #[napi(constructor)]
    pub fn new(input_json: String) -> napi::Result<Self> {
        let input: Value = serde_json::from_str(&input_json)
            .map_err(|error| napi::Error::from_reason(format!(
                "invalid persistent event registry payload: {error}"
            )))?;

        let mut event_handlers: HashMap<String, Vec<NativeEventPolicy>> = HashMap::new();
        if let Some(entries) = input.get("events").and_then(Value::as_array) {
            for entry in entries {
                if entry.get("hasRun").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                let Some(owner) = entry.get("owner").and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok()) else {
                    continue;
                };
                let key = entry.get("key").and_then(Value::as_str)
                    .unwrap_or("").to_lowercase();
                let ignore_command_messages = entry
                    .get("ignoreCommandMessages").and_then(Value::as_bool) == Some(true);
                let allow_command_messages = entry
                    .get("allowCommandMessages").and_then(Value::as_bool) == Some(true);
                let Some(types) = entry.get("types").and_then(Value::as_array) else {
                    continue;
                };

                for value in types {
                    let Some(event_type) = value.as_str() else { continue; };
                    if event_type.is_empty() {
                        continue;
                    }
                    event_handlers.entry(event_type.to_string()).or_default().push(
                        NativeEventPolicy {
                            owner,
                            key: key.clone(),
                            ignore_command_messages,
                            allow_command_messages,
                        }
                    );
                }
            }
        }

        let mut command_handlers = Vec::new();
        if let Some(entries) = input.get("commands").and_then(Value::as_array) {
            for entry in entries {
                if entry.get("hasHandleEvent").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                let Some(owner) = entry.get("owner").and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok()) else {
                    continue;
                };
                let event_types = match entry.get("eventTypes") {
                    Some(Value::Array(values)) => {
                        let mut normalized = Vec::<String>::new();
                        let mut seen = HashSet::<String>::new();
                        for value in values {
                            let Some(event_type) = value.as_str() else { continue; };
                            if !event_type.is_empty() && seen.insert(event_type.to_string()) {
                                normalized.push(event_type.to_string());
                            }
                        }
                        Some(normalized)
                    }
                    _ => None,
                };
                command_handlers.push(NativeCommandEventPolicy {
                    owner,
                    key: entry.get("key").and_then(Value::as_str)
                        .unwrap_or("").to_lowercase(),
                    event_types,
                    ignore_command_messages: entry
                        .get("ignoreCommandMessages").and_then(Value::as_bool) == Some(true),
                    allow_command_messages: entry
                        .get("allowCommandMessages").and_then(Value::as_bool) == Some(true),
                });
            }
        }

        Ok(Self { event_handlers, command_handlers })
    }

    #[napi(js_name = "planDispatch")]
    pub fn plan_dispatch(
        &self,
        event_type: String,
        is_command_message: bool,
        skip_topchat_counter: bool,
        skip_game_consumers: bool,
        skip_anti: bool,
        skip_guard: bool,
    ) -> NativeEventDispatchPlan {
        let mut events = Vec::new();
        if let Some(handlers) = self.event_handlers.get(&event_type) {
            for entry in handlers {
                if skip_topchat_counter && entry.key == "topchatcounter" {
                    continue;
                }
                if skip_game_consumers && (entry.key == "noitu" || entry.key == "tlmn") {
                    continue;
                }
                if skip_guard && entry.key == "guard" {
                    continue;
                }
                if is_command_message && (
                    entry.ignore_command_messages ||
                    (entry.key != "guard" && !entry.allow_command_messages)
                ) {
                    continue;
                }
                events.push(entry.owner);
            }
        }

        let mut commands = Vec::new();
        for entry in &self.command_handlers {
            if let Some(types) = &entry.event_types {
                if !types.iter().any(|candidate| candidate == &event_type) {
                    continue;
                }
            }
            if skip_anti && entry.key == "anti" {
                continue;
            }
            if skip_game_consumers && (entry.key == "noitu" || entry.key == "tlmn") {
                continue;
            }
            if is_command_message && (
                entry.ignore_command_messages ||
                (entry.key != "anti" && !entry.allow_command_messages)
            ) {
                continue;
            }
            commands.push(entry.owner);
        }

        NativeEventDispatchPlan { events, commands }
    }

    /// Only route a bot-authored undo event to Anti. The allow flag is
    /// passed from configuration; Rust owns the final handler selection.
    #[napi(js_name = "planDispatchOnlyAnti")]
    pub fn plan_dispatch_only_anti(
        &self,
        event_type: String,
        allow_only_anti: bool,
    ) -> NativeEventDispatchPlan {
        if !allow_only_anti {
            return NativeEventDispatchPlan {
                events: Vec::new(),
                commands: Vec::new(),
            };
        }

        let commands = self.command_handlers.iter()
            .filter(|entry| entry.key == "anti")
            .filter(|entry| {
                entry.event_types.as_ref().map_or(true, |types| {
                    types.iter().any(|candidate| candidate == &event_type)
                })
            })
            .map(|entry| entry.owner)
            .collect();

        NativeEventDispatchPlan {
            events: Vec::new(),
            commands,
        }
    }

    #[napi(js_name = "eventCount")]
    pub fn event_count(&self) -> u32 {
        self.event_handlers.values()
            .map(|handlers| handlers.len())
            .sum::<usize>()
            .min(u32::MAX as usize) as u32
    }

    #[napi(js_name = "commandHandlerCount")]
    pub fn command_handler_count(&self) -> u32 {
        self.command_handlers.len().min(u32::MAX as usize) as u32
    }
}

#[cfg(test)]
mod native_event_registry_manager_tests {
    use super::*;

    fn fixture() -> String {
        serde_json::to_string(&json!({
            "events": [
                {"owner":0,"key":"topchatcounter","hasRun":true,"types":["message"],"allowCommandMessages":true},
                {"owner":1,"key":"noitu","hasRun":true,"types":["message"],"allowCommandMessages":true},
                {"owner":2,"key":"guard","hasRun":true,"types":["message"],"allowCommandMessages":false},
                {"owner":3,"key":"custom","hasRun":true,"types":["message","reaction","message"],"allowCommandMessages":true},
                {"owner":4,"key":"blocked","hasRun":true,"types":["message"],"ignoreCommandMessages":true,"allowCommandMessages":true},
                {"owner":5,"key":"broken","hasRun":false,"types":["message"],"allowCommandMessages":true}
            ],
            "commands": [
                {"owner":0,"key":"anti","hasHandleEvent":true,"eventTypes":["message","undo","reaction","group_event"],"allowCommandMessages":true},
                {"owner":1,"key":"noitu","hasHandleEvent":true,"eventTypes":["message"],"allowCommandMessages":true},
                {"owner":2,"key":"tlmn","hasHandleEvent":true,"eventTypes":null,"allowCommandMessages":true},
                {"owner":3,"key":"custom-command","hasHandleEvent":true,"eventTypes":["message"],"allowCommandMessages":true},
                {"owner":4,"key":"blocked-command","hasHandleEvent":true,"eventTypes":["message"],"ignoreCommandMessages":true,"allowCommandMessages":true},
                {"owner":5,"key":"empty","hasHandleEvent":true,"eventTypes":[]}
            ]
        })).unwrap()
    }

    #[test]
    fn persistent_manager_matches_command_message_skip_rules_and_order() {
        let manager = NativeEventRegistryManager::new(fixture()).unwrap();
        let plan = manager.plan_dispatch(
            "message".into(), true, true, true, true, true
        );
        assert_eq!(plan.events, vec![3, 3]);
        assert_eq!(plan.commands, vec![3]);
    }

    #[test]
    fn persistent_manager_keeps_legacy_untyped_handlers_and_filters_typed_handlers() {
        let manager = NativeEventRegistryManager::new(fixture()).unwrap();
        let plan = manager.plan_dispatch(
            "reaction".into(), false, false, false, false, false
        );
        assert_eq!(plan.events, vec![3]);
        assert_eq!(plan.commands, vec![0, 2]);
    }

    #[test]
    fn persistent_manager_preserves_guard_exception_for_command_messages() {
        let manager = NativeEventRegistryManager::new(fixture()).unwrap();
        let plan = manager.plan_dispatch(
            "message".into(), true, false, false, false, false
        );
        assert_eq!(plan.events, vec![0, 1, 2, 3, 3]);
        assert_eq!(plan.commands, vec![0, 1, 2, 3]);
    }

    #[test]
    fn event_classifier_combines_group_and_self_undo_flags() {
        assert_eq!(event_registry_classify_event_inner("group_event", false, false, false, false), vec![true, false]);
        assert_eq!(event_registry_classify_event_inner("message", true, false, false, false), vec![true, false]);
        assert_eq!(event_registry_classify_event_inner("message", false, true, false, false), vec![true, false]);
        assert_eq!(event_registry_classify_event_inner("undo", false, false, true, false), vec![false, true]);
        assert_eq!(event_registry_classify_event_inner("undo", false, false, false, true), vec![false, true]);
        assert_eq!(event_registry_classify_event_inner("undo", false, false, false, false), vec![false, false]);
    }

    #[test]
    fn self_undo_plan_only_selects_anti_when_configuration_allows_it() {
        let manager = NativeEventRegistryManager::new(fixture()).unwrap();
        let denied = manager.plan_dispatch_only_anti("undo".into(), false);
        assert!(denied.events.is_empty());
        assert!(denied.commands.is_empty());

        let allowed = manager.plan_dispatch_only_anti("undo".into(), true);
        assert!(allowed.events.is_empty());
        assert_eq!(allowed.commands, vec![0]);

        let wrong_type = manager.plan_dispatch_only_anti("message".into(), true);
        assert_eq!(wrong_type.commands, vec![0]);
    }

    #[test]
    fn persistent_manager_reports_snapshot_counts_and_rejects_bad_json() {
        let manager = NativeEventRegistryManager::new(fixture()).unwrap();
        assert_eq!(manager.event_count(), 7);
        assert_eq!(manager.command_handler_count(), 6);
        assert!(NativeEventRegistryManager::new("not-json".into()).is_err());
    }
}


// Menu command-group classification is a pure domain operation. The JS layer
// keeps ownership of Maps, permissions identity checks, cache invalidation and
// rendering; Rust receives one immutable command snapshot when a menu index is
// first built for a visibility class.
const MENU_GROUPS_RUST: [(&str, &str, &str, &str); 11] = [
    ("Info", "info", "💡", "Thông tin tài khoản & hướng dẫn"),
    ("Utility", "public", "🌐", "Tiện ích dùng chung cho mọi người"),
    ("Music", "music", "🎵", "Tìm kiếm và nghe nhạc"),
    ("Game", "game", "🎮", "Game và hoạt động giải trí"),
    ("Tools", "tools", "🧰", "Công cụ tự động và xử lý tác vụ"),
    ("Anti", "anti", "🛡️", "Bảo vệ nhóm và chống spam"),
    ("Group", "manager", "👥", "Quản lý thành viên và tin nhắn"),
    ("Admin", "admin", "👑", "Lệnh dành cho quản trị viên"),
    ("Bot", "bot", "🤖", "Theo dõi và điều khiển hoạt động bot"),
    ("Special", "hidden", "🔒", "Các lệnh đặc biệt, không hiển thị công khai"),
    ("Test", "test", "🧪", "Các lệnh đang thử nghiệm"),
];

fn menu_group_normalize(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.trim().to_lowercase().chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        let normalized = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ'
            | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ'
            | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            c if c.is_ascii_alphanumeric() => c,
            _ => continue,
        };
        output.push(normalized);
    }
    output
}

fn menu_group_for_command_rust(name: &str, category: &str, is_test: bool) -> Option<&'static str> {
    if name.is_empty() || name == "menu" {
        return None;
    }

    let explicit = match name {
        "id" | "infofb" => Some("info"),
        "card" | "getavt" | "getlink" | "getvd" | "getvoice" | "tiktok" => Some("public"),
        "scl" | "lyric" => Some("music"),
        "noitu" => Some("game"),
        "autodown" | "autosend" | "stk" => Some("tools"),
        "anti" | "antinude" | "antirecall" | "antilink" | "antispam" | "autokick" => Some("anti"),
        "adduser" | "delmsg" => Some("manager"),
        "adc" | "admin" | "reloadconfig" | "restart" | "spam" | "spamsticker" | "theme" => Some("admin"),
        "bot" | "cmd" | "command" | "events" | "jobs" | "stats" | "status" | "mybot" => Some("bot"),
        "girl" | "hon" | "noi" | "vdgirl" => Some("hidden"),
        _ => None,
    };
    if explicit.is_some() {
        return explicit;
    }

    let category = menu_group_normalize(category);
    match category.as_str() {
        "game" => Some("game"),
        "tienich" => {
            if matches!(name, "id" | "infofb") {
                Some("info")
            } else if matches!(name, "card" | "getavt" | "getlink" | "getvd" | "getvoice" | "tiktok") {
                Some("public")
            } else {
                Some("tools")
            }
        }
        "nhac" | "music" => Some("music"),
        "anti" => Some("anti"),
        "nhom" | "quanlynhom" | "group" | "groupmanagement" => {
            if matches!(name, "anti" | "antinude" | "antirecall" | "antilink" | "antispam" | "autokick") {
                Some("anti")
            } else {
                Some("manager")
            }
        }
        "hethong" => {
            if matches!(name, "bot" | "cmd" | "command" | "events" | "jobs" | "stats" | "status") {
                Some("bot")
            } else {
                Some("admin")
            }
        }
        "test" | "thunghiem" | "kiemthu" | "testing" => Some("test"),
        _ if is_test => Some("test"),
        "giaitri" | "hanhdong" | "ai" | "khac" => Some("hidden"),
        _ => Some("hidden"),
    }
}

fn menu_group_build_index_inner(input: &Value) -> Value {
    let is_bot_admin = input.get("isBotAdmin").and_then(Value::as_bool).unwrap_or(false);
    let is_support = input.get("isSupport").and_then(Value::as_bool).unwrap_or(false);
    let mut buckets: Vec<Vec<Value>> = (0..MENU_GROUPS_RUST.len()).map(|_| Vec::new()).collect();

    if let Some(commands) = input.get("commands").and_then(Value::as_array) {
        for command in commands {
            let role = command.get("role").and_then(Value::as_f64).unwrap_or(f64::NAN);
            let visible = role == 0.0
                || (role == 1.0 && (is_bot_admin || is_support))
                || (role == 2.0 && is_bot_admin);
            if !visible {
                continue;
            }

            let name = command.get("name").and_then(Value::as_str).unwrap_or("");
            let category = command.get("category").and_then(Value::as_str).unwrap_or("");
            let is_test = command.get("test").and_then(Value::as_bool).unwrap_or(false);
            let Some(slug) = menu_group_for_command_rust(name, category, is_test) else {
                continue;
            };
            let Some(index) = MENU_GROUPS_RUST.iter().position(|group| group.1 == slug) else {
                continue;
            };

            let usage = command.get("usage").cloned().unwrap_or_else(|| Value::String(name.to_string()));
            let description = command.get("description").cloned()
                .unwrap_or_else(|| Value::String("Chưa có mô tả".to_string()));
            buckets[index].push(json!({
                "name": name,
                "usage": usage,
                "description": description,
                "role": command.get("role").cloned().unwrap_or(json!(0))
            }));
        }
    }

    let mut output = Vec::new();
    for (index, group) in MENU_GROUPS_RUST.iter().enumerate() {
        let commands = std::mem::take(&mut buckets[index]);
        if commands.is_empty() {
            continue;
        }
        output.push(json!({
            "name": group.0,
            "slug": group.1,
            "icon": group.2,
            "description": group.3,
            "count": commands.len(),
            "commands": commands
        }));
    }
    Value::Array(output)
}

#[napi]
pub fn menu_group_build_index(input_json: String) -> napi::Result<String> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid menu group payload: {error}")))?;
    serde_json::to_string(&menu_group_build_index_inner(&input))
        .map_err(|error| napi::Error::from_reason(format!("serialize menu group index failed: {error}")))
}

#[cfg(test)]
mod menu_group_tests {
    use super::*;

    #[test]
    fn menu_group_normalization_matches_vietnamese_shortcuts() {
        assert_eq!(menu_group_normalize(" Tiện ích "), "tienich");
        assert_eq!(menu_group_normalize("HỆ THỐNG"), "hethong");
        assert_eq!(menu_group_normalize("Tất cả"), "tatca");
        assert_eq!(menu_group_normalize("Đồ chơi"), "dochoi");
    }

    #[test]
    fn menu_group_index_preserves_explicit_groups_and_hides_menu_command() {
        let input = json!({
            "isBotAdmin": false,
            "isSupport": false,
            "commands": [
                {"name":"menu","category":"Tiện ích","role":0,"usage":"menu"},
                {"name":"getavt","category":"Tiện ích","role":0,"usage":"getavt","description":"Avatar"},
                {"name":"noitu","category":"Game","role":0,"usage":"noitu"},
                {"name":"custom","category":"Tự tạo","role":0,"usage":"custom"},
                {"name":"secret","category":"Hệ thống","role":2,"usage":"secret"}
            ]
        });
        let result = menu_group_build_index_inner(&input);
        let groups = result.as_array().unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0]["slug"], "public");
        assert_eq!(groups[0]["commands"][0]["description"], "Avatar");
        assert_eq!(groups[1]["slug"], "game");
        assert_eq!(groups[2]["slug"], "hidden");
        assert_eq!(groups[2]["commands"][0]["name"], "custom");
    }

    #[test]
    fn explicit_test_flag_precedes_hidden_category_fallback() {
        let result = menu_group_build_index_inner(&json!({
            "commands": [
                {"name":"preview","category":"Giải trí","test":true,"role":0}
            ]
        }));
        assert_eq!(result[0]["slug"], "test");
        assert_eq!(result[0]["commands"][0]["name"], "preview");
    }

    #[test]
    fn menu_group_index_applies_support_and_admin_visibility() {
        let commands = json!([
            {"name":"stats","category":"Hệ thống","role":1,"usage":"stats"},
            {"name":"restart","category":"Hệ thống","role":2,"usage":"restart"},
            {"name":"getlink","category":"Tiện ích","role":0,"usage":"getlink"}
        ]);
        let support = menu_group_build_index_inner(&json!({
            "isBotAdmin":false,"isSupport":true,"commands":commands
        }));
        assert_eq!(support[0]["slug"], "public");
        assert_eq!(support[1]["slug"], "bot");
        assert_eq!(support[1]["count"], 1);
        let admin = menu_group_build_index_inner(&json!({
            "isBotAdmin":true,"isSupport":false,"commands":commands
        }));
        assert_eq!(admin[1]["slug"], "admin");
        assert_eq!(admin[1]["count"], 1);
        assert_eq!(admin[2]["slug"], "bot");
        assert_eq!(admin[2]["count"], 1);
    }
}


// UID-scoped avatar lookup. The caller keeps the Zalo response object in JS,
// while Rust performs the bounded traversal over a JSON snapshot. This avoids
// ever accepting an avatar from a record explicitly belonging to another UID.
fn avatar_js_string(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(value) => Some(value.to_string()),
        Value::String(value) => Some(value.clone()),
        Value::Array(values) => {
            let joined = values.iter().map(|item| match item {
                Value::Null => String::new(),
                Value::String(value) => value.clone(),
                Value::Bool(value) => value.to_string(),
                Value::Number(value) => value.to_string(),
                Value::Array(nested) => nested.iter().map(|child| match child {
                    Value::Null => String::new(),
                    Value::String(value) => value.clone(),
                    Value::Bool(value) => value.to_string(),
                    Value::Number(value) => value.to_string(),
                    Value::Array(_) => String::new(),
                    Value::Object(_) => "[object Object]".to_string(),
                }).collect::<Vec<_>>().join(","),
                Value::Object(_) => "[object Object]".to_string(),
            }).collect::<Vec<_>>().join(",");
            Some(joined)
        }
        Value::Object(_) => Some("[object Object]".to_string()),
    }
}

fn avatar_value_string(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Bool(false) => None,
        Value::String(text) if text.is_empty() => None,
        Value::Number(number) if number.as_f64() == Some(0.0) => None,
        _ => avatar_js_string(value),
    }
}
fn avatar_uid_matches(candidate: &Value, target: &str) -> bool {
    let Some(id) = avatar_value_string(candidate) else { return false; };
    id == target || id == format!("{target}_0") || id.starts_with(&format!("{target}_"))
}

fn avatar_is_uid_record_key(key: &str) -> bool {
    (key.len() >= 5 && key.bytes().all(|byte| byte.is_ascii_digit()))
        || (key.len() > 2 && key.ends_with("_0"))
}

fn avatar_is_http_url(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    value.starts_with("http://") || value.starts_with("https://")
}

fn avatar_pick_url(value: &Value, depth: usize) -> String {
    if depth > 5 {
        return String::new();
    }
    match value {
        Value::String(text) if avatar_is_http_url(text) => return text.trim().to_string(),
        Value::Array(items) => {
            for item in items {
                let found = avatar_pick_url(item, depth + 1);
                if !found.is_empty() { return found; }
            }
            return String::new();
        }
        Value::Object(object) => {
            const FIELDS: [&str; 23] = [
                "url", "href", "avatar", "avatarUrl", "avatar_url", "avatarURL", "avatarUri", "avatar_uri",
                "photoUrl", "photo_url", "profilePicture", "profile_picture",
                "profilePictureUrl", "profile_picture_url", "hdAvatar", "hd_avatar",
                "largeAvatar", "large_avatar", "fullAvatar", "full_avatar",
                "imageUrl", "image_url", "src"
            ];
            for key in FIELDS {
                if let Some(candidate) = object.get(key) {
                    if let Value::String(text) = candidate {
                        if avatar_is_http_url(text) { return text.trim().to_string(); }
                    }
                    if candidate.is_object() || candidate.is_array() {
                        let nested = avatar_pick_url(candidate, depth + 1);
                        if !nested.is_empty() { return nested; }
                    }
                }
            }
        }
        _ => {}
    }
    String::new()
}

fn avatar_pick_unscoped(value: &Value, depth: usize) -> String {
    if depth > 5 {
        return String::new();
    }
    let direct = avatar_pick_url(value, 0);
    if !direct.is_empty() {
        return direct;
    }
    match value {
        Value::Object(object) => {
            for key in ["data", "result", "payload", "response"] {
                if let Some(nested) = object.get(key) {
                    if nested.is_object() || nested.is_array() {
                        let found = avatar_pick_unscoped(nested, depth + 1);
                        if !found.is_empty() {
                            return found;
                        }
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                let found = avatar_pick_unscoped(item, depth + 1);
                if !found.is_empty() {
                    return found;
                }
            }
        }
        _ => {}
    }
    String::new()
}

fn avatar_pick_by_uid_inner(response: &Value, target: &str) -> String {
    let target = target.trim();
    if target.is_empty() || response.is_null() {
        return String::new();
    }
    if let Value::String(url) = response {
        return if avatar_is_http_url(url) { url.trim().to_string() } else { String::new() };
    }
    if !response.is_object() && !response.is_array() {
        return String::new();
    }

    let mut queue = VecDeque::<&Value>::new();
    queue.push_back(response);
    let mut inspected = 0usize;
    let mut saw_uid_scoped_record = false;

    while let Some(current) = queue.pop_front() {
        if current.is_null() || (!current.is_object() && !current.is_array()) {
            continue;
        }
        inspected += 1;
        if inspected > 160 {
            break;
        }
        if let Some(items) = current.as_array() {
            let identified: Vec<&Value> = items.iter().filter(|item| {
                item.is_object() && ["userId", "user_id", "uid"].iter()
                    .any(|key| item.get(*key).map(|value| !value.is_null()).unwrap_or(false))
            }).collect();

            if !identified.is_empty() {
                saw_uid_scoped_record = true;
                for item in identified {
                    let id = ["userId", "user_id", "uid"].iter()
                        .find_map(|key| item.get(*key).filter(|value| !value.is_null()));
                    if let Some(id) = id {
                        if avatar_uid_matches(id, target) {
                            return avatar_pick_url(item, 0);
                        }
                    }
                }
            } else {
                for item in items {
                    if item.is_object() || item.is_array() {
                        queue.push_back(item);
                    }
                }
            }
            continue;
        }

        let object = current.as_object().expect("checked object");
        let record_id = ["userId", "user_id", "uid"].iter()
            .find_map(|key| object.get(*key).filter(|value| !value.is_null()));
        if let Some(record_id) = record_id {
            if let Some(id) = avatar_js_string(record_id) {
                if !id.is_empty() {
                    saw_uid_scoped_record = true;
                    if avatar_uid_matches(record_id, target) {
                        return avatar_pick_url(current, 0);
                    }
                    // Never inspect descendants of an explicitly different user's record.
                    continue;
                }
            }
        }

        let mut matching_uid_record: Option<&Value> = None;
        for (key, value) in object {
            if (value.is_object() || value.is_array()) && avatar_is_uid_record_key(key) {
                saw_uid_scoped_record = true;
                if avatar_uid_matches(&Value::String(key.clone()), target) {
                    matching_uid_record = Some(value);
                    break;
                }
            }
        }
        if let Some(record) = matching_uid_record {
            let avatar = avatar_pick_url(record, 0);
            if !avatar.is_empty() {
                return avatar;
            }
            queue.push_front(record);
        }

        for value in object.values() {
            if value.is_object() || value.is_array() {
                queue.push_back(value);
            }
        }
    }

    if saw_uid_scoped_record {
        String::new()
    } else {
        avatar_pick_unscoped(response, 0)
    }
}

#[napi]
pub fn avatar_pick_by_uid(input_json: String, uid: String) -> napi::Result<String> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid avatar response JSON: {error}")))?;
    Ok(avatar_pick_by_uid_inner(&input, &uid))
}

#[cfg(test)]
mod avatar_url_tests {
    use super::*;

    #[test]
    fn avatar_uid_lookup_matches_nested_uid_zero_records() {
        let uid = "wanted-user-123";
        let response = json!({
            "data": {
                "avatars": [
                    {"userId": format!("{uid}_0"), "avatar_url": "https://cdn.example/correct.jpg"}
                ]
            }
        });
        assert_eq!(
            avatar_pick_by_uid_inner(&response, uid),
            "https://cdn.example/correct.jpg"
        );
    }

    #[test]
    fn avatar_uid_lookup_never_uses_another_users_avatar() {
        let wanted = "wanted-member-123";
        let wrong = "wanted-member-1234";
        let mut scoped = serde_json::Map::new();
        scoped.insert(
            format!("{wrong}_0"),
            json!({"avatar": "https://cdn.example/wrong.jpg"})
        );
        let response = json!({"data": scoped});
        assert_eq!(avatar_pick_by_uid_inner(&response, wanted), "");
    }

    #[test]
    fn avatar_uid_lookup_allows_single_user_avatar_only_responses() {
        let response = json!({"avatarUrl": "https://cdn.example/single.jpg"});
        assert_eq!(
            avatar_pick_by_uid_inner(&response, "one-user"),
            "https://cdn.example/single.jpg"
        );
    }

    #[test]
    fn avatar_uid_lookup_allows_single_user_avatar_only_response_inside_data_envelope() {
        let response = json!({
            "data": { "avatarUrl": "https://cdn.example/enveloped-single.jpg" }
        });
        assert_eq!(
            avatar_pick_by_uid_inner(&response, "one-user"),
            "https://cdn.example/enveloped-single.jpg"
        );
    }

    #[test]
    fn avatar_uid_lookup_prefers_an_identified_matching_array_record() {
        let response = json!({
            "users": [
                {"userId":"different-user","avatar":"https://cdn.example/wrong.jpg"},
                {"user_id":"wanted-user","avatar":{"href":"https://cdn.example/right.jpg"}}
            ]
        });
        assert_eq!(
            avatar_pick_by_uid_inner(&response, "wanted-user"),
            "https://cdn.example/right.jpg"
        );
    }

    #[test]
    fn avatar_uid_lookup_rejects_invalid_urls_and_blank_uids() {
        assert_eq!(avatar_pick_by_uid_inner(&json!({"avatar":"file:///tmp/avatar.png"}), "uid"), "");
        assert_eq!(avatar_pick_by_uid_inner(&json!({"avatar":"https://cdn.example/a.jpg"}), " "), "");
    }
}


// Error Journal secret redaction. Compile patterns once and reuse them across
// log records; filesystem I/O and JSONL rotation remain in the JS adapter.
fn error_journal_redaction_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            Regex::new(r#"(?i)([?&](?:st|e|sig|sign|token|key|apikey|api_key|secret|password|client_secret|access_token|imei)=)[^&\s"'\x60]*"#).expect("valid query-secret regex"),
            Regex::new(r#"(?i)((?:SUPABASE_SERVICE_KEY|JT_BRIDGE_TOKEN|JT_PANEL__TOKEN|API_KEY|SECRET_KEY|ACCESS_TOKEN|REFRESH_TOKEN)\s*[:=]\s*)[^\s,;]+"#).expect("valid config-secret regex"),
            Regex::new(r#"(?i)((?:cookie|set-cookie|authorization)\s*[:=]\s*)[^,\r\n]+"#).expect("valid header-secret regex"),
            Regex::new(r#"(?i)(Bearer\s+)[A-Za-z0-9._-]+"#).expect("valid bearer-secret regex"),
            Regex::new(r#"\bAIza[0-9A-Za-z_-]{20,}"#).expect("valid Google API key regex"),
        ]
    })
}

fn error_journal_redact_inner(input: &str) -> String {
    let mut output = input.to_string();
    for (index, pattern) in error_journal_redaction_patterns().iter().enumerate() {
        if index == 4 {
            output = pattern.replace_all(&output, "***").into_owned();
        } else {
            output = pattern.replace_all(&output, |captures: &Captures<'_>| {
                let prefix = captures.get(1).map_or("", |value| value.as_str());
                format!("{prefix}***")
            }).into_owned();
        }
    }
    output
}

#[napi]
pub fn error_journal_redact(input: String) -> String {
    error_journal_redact_inner(&input)
}

#[cfg(test)]
mod error_journal_redaction_tests {
    use super::*;

    #[test]
    fn redacts_query_config_cookie_and_bearer_secrets() {
        let input = "url?token=url-secret API_KEY=config-secret Cookie=session-secret, Bearer abc.def.ghi";
        let output = error_journal_redact_inner(input);
        assert!(output.contains("?token=***"));
        assert!(output.contains("API_KEY=***"));
        assert!(output.contains("Cookie=***"));
        assert!(output.contains("Bearer ***"));
        assert!(!output.contains("url-secret"));
        assert!(!output.contains("config-secret"));
        assert!(!output.contains("session-secret"));
        assert!(!output.contains("abc.def.ghi"));
    }

    #[test]
    fn redacts_google_api_keys_without_leaving_the_secret_prefix() {
        let input = "google key AIza0123456789ABCDEFGHIJKLMN0123456789";
        let output = error_journal_redact_inner(input);
        assert_eq!(output, "google key ***");
    }

    #[test]
    fn leaves_non_secret_text_unchanged() {
        assert_eq!(error_journal_redact_inner("normal log message"), "normal log message");
    }
}


// Resource alert policy extracted from the Recovery runtime. Host sampling,
// cgroup reads, queue inspection and database inspection stay in JavaScript.
fn recovery_policy_number(input: &Value, key: &str) -> f64 {
    input.get(key).and_then(Value::as_f64)
        .filter(|value| value.is_finite()).unwrap_or(0.0)
}

fn recovery_policy_strings(input: &Value, key: &str) -> Vec<String> {
    input.get(key).and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn recovery_resource_alerts_inner(input: &Value) -> Value {
    let cpu_percent = recovery_policy_number(input, "cpuPercent");
    let cpu_warn = recovery_policy_number(input, "cpuWarnPercent");
    let rss_ratio = recovery_policy_number(input, "rssRatio");
    let rss_warn = recovery_policy_number(input, "rssWarnRatio");
    let rss_critical = recovery_policy_number(input, "rssCriticalRatio");
    let loop_p95 = recovery_policy_number(input, "eventLoopP95Ms");
    let loop_warn = recovery_policy_number(input, "loopWarnMs");
    let loop_critical = recovery_policy_number(input, "loopCriticalMs");
    let pending = recovery_policy_number(input, "pending");
    let max_pending = recovery_policy_number(input, "maxPending");
    let queue_warn_ratio = recovery_policy_number(input, "queueWarnRatio");
    let worker_pending = recovery_policy_number(input, "workerPending");
    let worker_backlogs = recovery_policy_strings(input, "workerBacklogs");
    let worker_circuits = recovery_policy_strings(input, "workerCircuits");

    let mut alerts = Vec::<Value>::new();
    if cpu_percent >= cpu_warn {
        alerts.push(json!({
            "severity": "warning",
            "code": "cpu-high",
            "message": "CPU tiến trình đang sử dụng cao; theo dõi thời gian kéo dài trước khi can thiệp."
        }));
    }
    if rss_ratio >= rss_critical {
        alerts.push(json!({
            "severity": "critical",
            "code": "memory-critical",
            "message": "RAM tiến trình gần chạm giới hạn bộ nhớ container."
        }));
    } else if rss_ratio >= rss_warn {
        alerts.push(json!({
            "severity": "warning",
            "code": "memory-high",
            "message": "RAM tiến trình đang sử dụng cao so với giới hạn container."
        }));
    }
    if loop_p95 >= loop_critical {
        alerts.push(json!({
            "severity": "critical",
            "code": "event-loop-critical",
            "message": "Event loop bị nghẽn nghiêm trọng."
        }));
    } else if loop_p95 >= loop_warn {
        alerts.push(json!({
            "severity": "warning",
            "code": "event-loop-slow",
            "message": "Event loop đang có độ trễ cao."
        }));
    }
    if max_pending > 0.0 && pending >= max_pending * queue_warn_ratio {
        alerts.push(json!({
            "severity": "warning",
            "code": "job-queue-backlog",
            "message": "Hàng đợi tác vụ gần chạm giới hạn; hệ thống đang áp dụng backpressure."
        }));
    }
    if !worker_backlogs.is_empty() {
        alerts.push(json!({
            "severity": "warning",
            "code": "worker-queue-backlog",
            "message": "Một hoặc nhiều worker queue gần chạm giới hạn.",
            "pools": worker_backlogs
        }));
    }
    if !worker_circuits.is_empty() {
        alerts.push(json!({
            "severity": "warning",
            "code": "worker-circuit-open",
            "message": "Một số worker pool đang tạm nghỉ để tránh vòng lặp crash.",
            "pools": worker_circuits
        }));
    }
    if worker_pending > 0.0 {
        alerts.push(json!({
            "severity": "info",
            "code": "worker-queue-pending",
            "message": "Có tác vụ đang chờ worker.",
            "pending": worker_pending
        }));
    }
    Value::Array(alerts)
}

#[napi]
pub fn recovery_resource_alerts(input_json: String) -> napi::Result<String> {
    let input: Value = serde_json::from_str(&input_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid recovery policy input: {error}")))?;
    Ok(recovery_resource_alerts_inner(&input).to_string())
}

#[cfg(test)]
mod recovery_resource_policy_tests {
    use super::*;

    #[test]
    fn builds_cpu_memory_event_loop_and_queue_alerts_in_legacy_order() {
        let input = json!({
            "cpuPercent": 95.0, "cpuWarnPercent": 85.0,
            "rssRatio": 0.95, "rssWarnRatio": 0.8, "rssCriticalRatio": 0.92,
            "eventLoopP95Ms": 1200.0, "loopWarnMs": 250.0, "loopCriticalMs": 1000.0,
            "pending": 90.0, "maxPending": 100.0, "queueWarnRatio": 0.75,
            "workerBacklogs": ["image"], "workerCircuits": ["video"], "workerPending": 3.0
        });
        let alerts = recovery_resource_alerts_inner(&input);
        let items = alerts.as_array().unwrap();
        let codes: Vec<&str> = items.iter().filter_map(|item| item["code"].as_str()).collect();
        assert_eq!(codes, vec![
            "cpu-high", "memory-critical", "event-loop-critical", "job-queue-backlog",
            "worker-queue-backlog", "worker-circuit-open", "worker-queue-pending"
        ]);
        assert_eq!(items[4]["pools"], json!(["image"]));
        assert_eq!(items[6]["pending"], json!(3.0));
    }

    #[test]
    fn does_not_emit_alerts_below_thresholds() {
        let input = json!({
            "cpuPercent": 10.0, "cpuWarnPercent": 85.0,
            "rssRatio": 0.2, "rssWarnRatio": 0.8, "rssCriticalRatio": 0.92,
            "eventLoopP95Ms": 1.0, "loopWarnMs": 250.0, "loopCriticalMs": 1000.0,
            "pending": 0.0, "maxPending": 100.0, "queueWarnRatio": 0.75,
            "workerBacklogs": [], "workerCircuits": [], "workerPending": 0.0
        });
        assert_eq!(recovery_resource_alerts_inner(&input), json!([]));
    }
}


#[napi]
pub struct NativeJobQueueScheduler { state: Mutex<NativeJobQueueState> }

#[napi]
impl NativeJobQueueScheduler {
    #[napi(constructor)]
    pub fn new(global_concurrency: f64, global_max_pending: f64, control_max_pending: f64) -> Self {
        Self { state: Mutex::new(NativeJobQueueState::new(
            global_concurrency, global_max_pending, control_max_pending
        )) }
    }

    #[napi(js_name = "registerLane")]
    pub fn register_lane(&self, name: String, concurrency: f64, max_pending: f64,
        max_in_flight: f64, control_plane: bool) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .register_lane(name, concurrency, max_pending, max_in_flight, control_plane)
    }

    #[napi]
    pub fn enqueue(&self, lane_name: String, job_id: String, priority: f64) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).enqueue(&lane_name, job_id, priority)
    }

    #[napi(js_name = "finishJob")]
    pub fn finish_job(&self, job_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).finish_job(&job_id)
    }

    #[napi(js_name = "cancelPending")]
    pub fn cancel_pending(&self, job_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).cancel_pending(&job_id)
    }

    #[napi(js_name = "deferRetry")]
    pub fn defer_retry(&self, job_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).defer_retry(&job_id)
    }

    #[napi(js_name = "resumeRetry")]
    pub fn resume_retry(&self, job_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).resume_retry(&job_id)
    }

    #[napi]
    pub fn drain(&self) -> String {
        let started = self.state.lock().unwrap_or_else(|p| p.into_inner()).drain_all();
        job_queue_mutation_json(None, "", started)
    }

    #[napi]
    pub fn stats(&self) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).stats_json()
    }

    #[napi]
    pub fn clear(&self) { self.state.lock().unwrap_or_else(|p| p.into_inner()).clear(); }
}

 


#[napi(js_name = "getAvailableCpuCount")]
pub fn get_available_cpu_count_napi() -> u32 {
    media_resource_limits::get_available_cpu_count()
}

#[napi(js_name = "resolveFfmpegThreads")]
pub fn resolve_ffmpeg_threads_napi(requested: f64, cpu_count: f64) -> u32 {
    media_resource_limits::resolve_ffmpeg_threads(requested, cpu_count)
}

#[napi(js_name = "resolveHeavyMediaConcurrency")]
pub fn resolve_heavy_media_concurrency_napi(cpu_count: f64) -> u32 {
    media_resource_limits::resolve_heavy_media_concurrency(cpu_count)
}

#[napi(js_name = "resolveGlobalJobConcurrency")]
pub fn resolve_global_job_concurrency_napi(cpu_count: f64) -> u32 {
    media_resource_limits::resolve_global_job_concurrency(cpu_count)
}

#[napi(js_name = "resolveWorkerPoolSize")]
pub fn resolve_worker_pool_size_napi(requested: f64, cpu_count: f64) -> u32 {
    media_resource_limits::resolve_worker_pool_size(requested, cpu_count)
}


#[napi]
pub struct NativeThreadQueueScheduler {
    state: Mutex<thread_queue::ThreadQueueState>,
}

#[napi]
impl NativeThreadQueueScheduler {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { state: Mutex::new(thread_queue::ThreadQueueState::new()) }
    }

    #[napi]
    pub fn enqueue(&self, thread_id: String, task_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .enqueue(thread_id, task_id)
    }

    #[napi]
    pub fn finish(&self, task_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .finish(&task_id)
    }

    #[napi]
    pub fn cancel(&self, task_id: String) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .cancel(&task_id)
    }

    #[napi]
    pub fn stats(&self) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .stats()
    }

    #[napi]
    pub fn clear(&self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}

#[napi]
pub struct NativeJobRetryScheduler {
    state: Mutex<retry_timer::RetryTimerState>,
}

#[napi]
impl NativeJobRetryScheduler {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { state: Mutex::new(retry_timer::RetryTimerState::new()) }
    }

    fn validate_clock(value: f64, label: &str) -> napi::Result<u64> {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        if !value.is_finite()
            || value < 0.0
            || value.fract() != 0.0
            || value > MAX_SAFE_INTEGER
        {
            return Err(napi::Error::from_reason(format!(
                "{label} must be a non-negative safe integer timestamp"
            )));
        }
        Ok(value as u64)
    }

    #[napi]
    pub fn schedule(&self, key: String, deadline_at_ms: f64) -> napi::Result<f64> {
        let deadline = Self::validate_clock(deadline_at_ms, "retry deadline")?;
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .schedule(key, deadline)
    }

    #[napi]
    pub fn cancel(&self, key: String) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).cancel(&key)
    }

    #[napi(js_name = "nextDelay")]
    pub fn next_delay(&self, now_ms: f64) -> napi::Result<f64> {
        let now = Self::validate_clock(now_ms, "retry scheduler clock")?;
        Ok(self.state.lock().unwrap_or_else(|p| p.into_inner()).next_delay(now))
    }

    #[napi(js_name = "takeDue")]
    pub fn take_due(&self, now_ms: f64) -> napi::Result<String> {
        let now = Self::validate_clock(now_ms, "retry scheduler clock")?;
        let due = self.state.lock().unwrap_or_else(|p| p.into_inner()).take_due(now);
        serde_json::to_string(&Value::Array(due))
            .map_err(|error| napi::Error::from_reason(format!(
                "serialize due retry timers: {error}"
            )))
    }

    #[napi]
    pub fn len(&self) -> u32 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    #[napi(js_name = "queuedCount")]
    pub fn queued_count(&self) -> u32 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).queued_count()
    }

    #[napi]
    pub fn clear(&self) -> u32 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clear()
    }
}

