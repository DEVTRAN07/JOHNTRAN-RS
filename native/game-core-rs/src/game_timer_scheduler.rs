// Native game timer scheduler: deadline heap, generation tickets and optional wake worker.
use napi::Env;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi_derive::napi;
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_TIMER_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const TIMER_HEAP_COMPACT_SLACK: usize = 64;

use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type GameTimerWakeCallback = ThreadsafeFunction<String, ErrorStrategy::Fatal>;

#[derive(Clone)]
struct GameTimerEntry {
    deadline_at_ms: u64,
    generation: u64,
}

#[derive(Default)]
struct GameTimerState {
    next_generation: u64,
    timers: HashMap<String, GameTimerEntry>,
    deadlines: BinaryHeap<Reverse<(u64, u64, String)>>,
}

impl GameTimerState {
    fn new() -> Self {
        Self { next_generation: 1, timers: HashMap::new(), deadlines: BinaryHeap::new() }
    }

    fn is_current(&self, deadline: u64, generation: u64, key: &str) -> bool {
        self.timers.get(key).map(|entry| {
            entry.deadline_at_ms == deadline && entry.generation == generation
        }).unwrap_or(false)
    }

    fn discard_stale_head(&mut self) {
        loop {
            let Some(Reverse((deadline, generation, key))) = self.deadlines.peek() else {
                break;
            };
            if self.is_current(*deadline, *generation, key) { break; }
            self.deadlines.pop();
        }
    }

    fn compact_if_needed(&mut self) {
        if self.timers.is_empty() {
            self.deadlines.clear();
            return;
        }
        let max_heap_entries = self.timers.len()
            .saturating_mul(2)
            .saturating_add(TIMER_HEAP_COMPACT_SLACK);
        if self.deadlines.len() <= max_heap_entries { return; }
        self.deadlines = self.timers.iter()
            .map(|(key, entry)| Reverse((
                entry.deadline_at_ms, entry.generation, key.clone()
            )))
            .collect();
    }

    fn schedule_many(&mut self, items: Vec<(String, u64)>) -> napi::Result<Vec<(String, u64)>> {
        let mut seen = HashSet::with_capacity(items.len());
        for (key, _) in &items {
            if key.trim().is_empty() {
                return Err(napi::Error::from_reason("game timer key cannot be empty"));
            }
            if !seen.insert(key.as_str()) {
                return Err(napi::Error::from_reason("game timer batch contains duplicate keys"));
            }
        }

        if items.is_empty() { return Ok(Vec::new()); }
        let count = u64::try_from(items.len())
            .map_err(|_| napi::Error::from_reason("game timer batch is too large"))?;
        let last_generation = self.next_generation
            .checked_add(count.saturating_sub(1))
            .filter(|value| *value <= MAX_TIMER_SAFE_INTEGER)
            .ok_or_else(|| napi::Error::from_reason(
                "game timer generation exhausted the JavaScript safe integer range"
            ))?;

        let mut scheduled = Vec::with_capacity(items.len());
        for (key, deadline) in items {
            let generation = self.next_generation;
            self.next_generation += 1;
            self.timers.insert(key.clone(), GameTimerEntry {
                deadline_at_ms: deadline, generation
            });
            self.deadlines.push(Reverse((deadline, generation, key.clone())));
            scheduled.push((key, generation));
        }
        debug_assert!(scheduled.last().map(|item| item.1).unwrap_or(last_generation) <= last_generation);
        self.compact_if_needed();
        Ok(scheduled)
    }

    fn schedule(&mut self, key: String, deadline: u64) -> napi::Result<f64> {
        let mut scheduled = self.schedule_many(vec![(key, deadline)])?;
        Ok(scheduled.pop().map(|item| item.1 as f64).unwrap_or(0.0))
    }

    fn cancel_many(&mut self, keys: &[String]) -> u32 {
        let mut seen = HashSet::with_capacity(keys.len());
        let mut removed = 0usize;
        for key in keys {
            if seen.insert(key.as_str()) && self.timers.remove(key).is_some() {
                removed += 1;
            }
        }
        if removed > 0 { self.compact_if_needed(); }
        removed.min(u32::MAX as usize) as u32
    }

    fn cancel(&mut self, key: &str) -> bool {
        self.cancel_many(&[key.to_string()]) > 0
    }

    fn next_delay(&mut self, now: u64) -> f64 {
        self.discard_stale_head();
        let Some(Reverse((deadline, _, _))) = self.deadlines.peek() else {
            return -1.0;
        };
        deadline.saturating_sub(now) as f64
    }

    fn take_due(&mut self, now: u64) -> Vec<Value> {
        let mut due = Vec::new();
        loop {
            self.discard_stale_head();
            let Some(Reverse((deadline, generation, key))) = self.deadlines.peek() else {
                break;
            };
            if *deadline > now { break; }
            let deadline = *deadline;
            let generation = *generation;
            let key = key.clone();
            self.deadlines.pop();
            if !self.is_current(deadline, generation, &key) { continue; }
            self.timers.remove(&key);
            due.push(json!({
                "key": key, "deadlineAt": deadline, "generation": generation
            }));
        }
        self.compact_if_needed();
        due
    }

    fn clear(&mut self) -> u32 {
        let removed = self.timers.len().min(u32::MAX as usize) as u32;
        self.timers.clear();
        self.deadlines.clear();
        removed
    }
}

struct GameTimerShared {
    state: Mutex<GameTimerState>,
    changed: Condvar,
}

fn system_epoch_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
        .as_millis().min(MAX_TIMER_SAFE_INTEGER as u128) as u64
}

fn game_timer_wake_worker(
    shared: Arc<GameTimerShared>,
    stop: Arc<AtomicBool>,
    callback: GameTimerWakeCallback,
) {
    loop {
        if stop.load(Ordering::Acquire) || callback.aborted() { break; }
        let state_lock = shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut state = state_lock;
        state.discard_stale_head();
        if stop.load(Ordering::Acquire) || callback.aborted() { break; }

        let next_deadline = state.deadlines.peek()
            .map(|Reverse((deadline, _, _))| *deadline);
        match next_deadline {
            None => {
                let _guard = shared.changed.wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            Some(deadline) => {
                let now = system_epoch_ms();
                if deadline > now {
                    let delay = Duration::from_millis(
                        deadline.saturating_sub(now).min(60_000)
                    );
                    let _guard = shared.changed.wait_timeout(state, delay)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                } else {
                    let due = state.take_due(now);
                    drop(state);
                    if !due.is_empty() {
                        let payload = serde_json::to_string(&Value::Array(due))
                            .unwrap_or_else(|_| "[]".to_string());
                        let _ = callback.call(payload, ThreadsafeFunctionCallMode::NonBlocking);
                    }
                }
            }
        }
    }
}

#[napi]
pub struct NativeGameTimerScheduler {
    shared: Arc<GameTimerShared>,
    worker_stop: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
}

#[napi]
impl NativeGameTimerScheduler {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            shared: Arc::new(GameTimerShared {
                state: Mutex::new(GameTimerState::new()),
                changed: Condvar::new(),
            }),
            worker_stop: None,
            worker: None,
        }
    }

    fn validate_clock(value: f64, label: &str) -> napi::Result<u64> {
        if !value.is_finite() || value < 0.0 || value.fract() != 0.0
            || value > MAX_TIMER_SAFE_INTEGER as f64
        {
            return Err(napi::Error::from_reason(format!(
                "{label} must be a non-negative safe integer timestamp"
            )));
        }
        Ok(value as u64)
    }

    #[napi]
    pub fn schedule(&mut self, key: String, deadline_at_ms: f64) -> napi::Result<f64> {
        let deadline = Self::validate_clock(deadline_at_ms, "game timer deadline")?;
        let generation = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .schedule(key, deadline)?;
        self.shared.changed.notify_one();
        Ok(generation)
    }

    #[napi(js_name = "scheduleBatch")]
    pub fn schedule_batch(&mut self, items_json: String) -> napi::Result<String> {
        let items: Vec<Value> = serde_json::from_str(&items_json)
            .map_err(|error| napi::Error::from_reason(format!("invalid game timer batch: {error}")))?;
        let mut parsed = Vec::with_capacity(items.len());
        for item in items {
            let key = item.get("key").and_then(Value::as_str)
                .ok_or_else(|| napi::Error::from_reason("game timer batch item requires a string key"))?
                .to_string();
            let deadline_value = item.get("deadlineAt").and_then(Value::as_f64)
                .ok_or_else(|| napi::Error::from_reason("game timer batch item requires a numeric deadlineAt"))?;
            let deadline = Self::validate_clock(deadline_value, "game timer deadline")?;
            parsed.push((key, deadline));
        }

        let scheduled = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .schedule_many(parsed)?;
        if !scheduled.is_empty() { self.shared.changed.notify_all(); }
        let result: Vec<Value> = scheduled.into_iter()
            .map(|(key, generation)| json!({ "key": key, "generation": generation }))
            .collect();
        serde_json::to_string(&result)
            .map_err(|error| napi::Error::from_reason(format!("serialize scheduled game timers: {error}")))
    }

    #[napi]
    pub fn cancel(&mut self, key: String) -> bool {
        let removed = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cancel(&key);
        if removed { self.shared.changed.notify_one(); }
        removed
    }

    #[napi(js_name = "cancelBatch")]
    pub fn cancel_batch(&mut self, keys_json: String) -> napi::Result<u32> {
        let keys: Vec<String> = serde_json::from_str(&keys_json)
            .map_err(|error| napi::Error::from_reason(format!("invalid game timer cancellation batch: {error}")))?;
        let removed = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cancel_many(&keys);
        if removed > 0 { self.shared.changed.notify_all(); }
        Ok(removed)
    }

    #[napi(js_name = "nextDelay")]
    pub fn next_delay(&mut self, now_ms: f64) -> napi::Result<f64> {
        let now = Self::validate_clock(now_ms, "game timer clock")?;
        Ok(self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .next_delay(now))
    }

    #[napi(js_name = "takeDue")]
    pub fn take_due(&mut self, now_ms: f64) -> napi::Result<String> {
        let now = Self::validate_clock(now_ms, "game timer clock")?;
        let due = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take_due(now);
        serde_json::to_string(&Value::Array(due))
            .map_err(|error| napi::Error::from_reason(format!("serialize due game timers: {error}")))
    }

    #[napi(js_name = "startWakeLoop")]
    pub fn start_wake_loop(
        &mut self,
        env: Env,
        mut callback: GameTimerWakeCallback,
    ) -> napi::Result<bool> {
        if self.worker.is_some() { return Ok(false); }

        // The wake loop is background infrastructure, not a reason to keep
        // Node alive. The Rust scheduler owns this callback until shutdown.
        callback.unref(&env).map_err(|error| napi::Error::from_reason(format!(
            "could not unref Rust game timer callback: {error}"
        )))?;
        let shared = Arc::clone(&self.shared);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("jt-game-timer".to_string())
            .spawn(move || game_timer_wake_worker(shared, worker_stop, callback))
            .map_err(|error| napi::Error::from_reason(format!(
                "could not start Rust game timer worker: {error}"
            )))?;
        self.worker_stop = Some(stop);
        self.worker = Some(worker);
        Ok(true)
    }

    #[napi(js_name = "stopWakeLoop")]
    pub fn stop_wake_loop(&mut self) -> bool { self.stop_worker() }

    fn stop_worker(&mut self) -> bool {
        let Some(stop) = self.worker_stop.take() else { return false; };
        stop.store(true, Ordering::Release);
        self.shared.changed.notify_all();
        if let Some(worker) = self.worker.take() {
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }
        true
    }

    #[napi(js_name = "isPending")]
    pub fn is_pending(&self, key: String) -> bool {
        self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .timers.contains_key(&key)
    }

    #[napi]
    pub fn len(&self) -> u32 {
        self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .timers.len().min(u32::MAX as usize) as u32
    }

    #[napi(js_name = "queuedCount")]
    pub fn queued_count(&self) -> u32 {
        self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .deadlines.len().min(u32::MAX as usize) as u32
    }

    #[napi]
    pub fn clear(&mut self) -> u32 {
        let removed = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.shared.changed.notify_all();
        removed
    }

    #[napi]
    pub fn stats(&self) -> String {
        let state = self.shared.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        serde_json::to_string(&json!({
            "active": state.timers.len(),
            "queued": state.deadlines.len(),
            "wakeLoop": self.worker.is_some()
        })).unwrap_or_else(|_| "{\"active\":0,\"queued\":0,\"wakeLoop\":false}".to_string())
    }
}

impl Drop for NativeGameTimerScheduler {
    fn drop(&mut self) { self.stop_worker(); }
}

#[cfg(test)]
mod game_timer_scheduler_tests {
    use super::*;

    #[test]
    fn timers_are_emitted_in_deadline_order_and_only_when_due() {
        let mut scheduler = NativeGameTimerScheduler::new();
        scheduler.schedule("later".to_string(), 1_500.0).unwrap();
        scheduler.schedule("first".to_string(), 1_100.0).unwrap();
        scheduler.schedule("same-time-second".to_string(), 1_100.0).unwrap();

        assert_eq!(scheduler.next_delay(1_000.0).unwrap(), 100.0);
        assert_eq!(serde_json::from_str::<Value>(&scheduler.take_due(1_099.0).unwrap()).unwrap(), json!([]));

        let due: Value = serde_json::from_str(&scheduler.take_due(1_100.0).unwrap()).unwrap();
        let rows = due.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["key"], "first");
        assert_eq!(rows[1]["key"], "same-time-second");
        assert_eq!(scheduler.next_delay(1_100.0).unwrap(), 400.0);
        assert_eq!(scheduler.len(), 1);

        let later: Value = serde_json::from_str(&scheduler.take_due(1_500.0).unwrap()).unwrap();
        assert_eq!(later[0]["key"], "later");
        assert_eq!(scheduler.next_delay(1_500.0).unwrap(), -1.0);
        assert_eq!(scheduler.len(), 0);
    }

    #[test]
    fn rescheduling_and_cancellation_invalidate_stale_heap_tickets() {
        let mut scheduler = NativeGameTimerScheduler::new();
        let old = scheduler.schedule("room:turn".to_string(), 1_000.0).unwrap();
        let latest = scheduler.schedule("room:turn".to_string(), 2_000.0).unwrap();
        assert!(latest > old);
        assert_eq!(scheduler.next_delay(1_000.0).unwrap(), 1_000.0);
        assert_eq!(scheduler.take_due(1_500.0).unwrap(), "[]");
        assert!(scheduler.cancel("room:turn".to_string()));
        assert!(!scheduler.cancel("room:turn".to_string()));
        assert_eq!(scheduler.next_delay(1_500.0).unwrap(), -1.0);
        assert_eq!(scheduler.take_due(5_000.0).unwrap(), "[]");
        assert_eq!(scheduler.len(), 0);
    }

    #[test]
    fn batch_schedule_is_atomic_and_batch_cancel_is_deduplicated() {
        let mut scheduler = NativeGameTimerScheduler::new();
        let raw = r#"[{"key":"a","deadlineAt":1200},{"key":"b","deadlineAt":1100},{"key":"c","deadlineAt":1300}]"#;
        let scheduled: Value = serde_json::from_str(&scheduler.schedule_batch(raw.to_string()).unwrap()).unwrap();
        assert_eq!(scheduled.as_array().unwrap().len(), 3);
        assert_eq!(scheduled[0]["key"], "a");
        assert_eq!(scheduled[1]["key"], "b");
        assert!(scheduled[0]["generation"].as_u64().unwrap() < scheduled[2]["generation"].as_u64().unwrap());
        assert_eq!(scheduler.len(), 3);
        assert_eq!(scheduler.next_delay(1000.0).unwrap(), 100.0);

        let duplicate = r#"[{"key":"safe","deadlineAt":1400},{"key":"safe","deadlineAt":1500}]"#;
        assert!(scheduler.schedule_batch(duplicate.to_string()).is_err());
        let invalid = r#"[{"key":"safe","deadlineAt":1400},{"key":"","deadlineAt":1500}]"#;
        assert!(scheduler.schedule_batch(invalid.to_string()).is_err());
        assert_eq!(scheduler.len(), 3, "invalid batches must not partially mutate Rust state");
        assert!(!scheduler.is_pending("safe".to_string()));

        let removed = scheduler.cancel_batch(
            r#"["a","missing","b","a"]"#.to_string()
        ).unwrap();
        assert_eq!(removed, 2);
        assert_eq!(scheduler.len(), 1);
        assert!(scheduler.is_pending("c".to_string()));
        assert_eq!(scheduler.clear(), 1);
    }

    #[test]
    fn stale_heap_metadata_is_compacted_during_repeated_reschedules() {
        let mut scheduler = NativeGameTimerScheduler::new();
        for index in 0..20_000 {
            scheduler.schedule(
                "same-key".to_string(),
                10_000.0 + index as f64,
            ).unwrap();
        }

        assert_eq!(scheduler.len(), 1);
        assert!(scheduler.queued_count() <= 66);
        let due: Value = serde_json::from_str(&scheduler.take_due(30_000.0).unwrap()).unwrap();
        assert_eq!(due.as_array().unwrap().len(), 1);
        assert_eq!(due[0]["deadlineAt"], 29_999);
    }

    #[test]
    fn clear_removes_active_timers_and_all_heap_metadata() {
        let mut scheduler = NativeGameTimerScheduler::new();
        scheduler.schedule("a".to_string(), 10.0).unwrap();
        scheduler.schedule("b".to_string(), 20.0).unwrap();
        scheduler.schedule("a".to_string(), 30.0).unwrap();
        assert_eq!(scheduler.clear(), 2);
        assert_eq!(scheduler.len(), 0);
        assert_eq!(scheduler.queued_count(), 0);
        assert_eq!(scheduler.next_delay(0.0).unwrap(), -1.0);
    }
}
