#![recursion_limit = "256"]

use napi::Env;
use napi_derive::napi;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

mod noitu_room;
use noitu_room::NoituRoomStore;
mod noitu_service;
use noitu_service::NoituServiceStore;
mod noitu_quick_service;
use noitu_quick_service::NoituQuickServiceStore;
mod noitu_ai;
mod caro_service;
use caro_service::CaroServiceStore;
pub(crate) mod sam_settlement;
mod sam_service;
use sam_service::SamServiceStore;
mod tlmn_service;
use tlmn_service::TlmnServiceStore;
pub(crate) mod tlmn_parser;
mod ghepchu_service;
use ghepchu_service::GhepchuServiceStore;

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

        let removed = scheduler.cancel_batch(&[
            "a".to_string(), "missing".to_string(), "b".to_string(), "a".to_string()
        ]);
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

const BOARD_SIZE: usize = 16;
const CELL_COUNT: usize = BOARD_SIZE * BOARD_SIZE;
const WIN_LENGTH: usize = 5;
const DIRECTIONS: [(isize, isize); 4] = [(0, 1), (1, 0), (1, 1), (1, -1)];

#[napi(object)]
pub struct MoveEvaluation {
    pub won: bool,
    pub draw: bool,
}

fn valid_board(board: &[Option<String>]) -> bool {
    board.len() == CELL_COUNT
}

fn inside(row: isize, col: isize) -> bool {
    row >= 0 && row < BOARD_SIZE as isize && col >= 0 && col < BOARD_SIZE as isize
}

fn check_winner_inner(board: &[Option<String>], cell_index: usize, symbol: &str) -> bool {
    if !valid_board(board) || cell_index >= CELL_COUNT {
        return false;
    }
    let row = (cell_index / BOARD_SIZE) as isize;
    let col = (cell_index % BOARD_SIZE) as isize;
    for (dr, dc) in DIRECTIONS {
        let mut count = 1usize;
        for direction in [-1isize, 1isize] {
            let mut r = row + dr * direction;
            let mut c = col + dc * direction;
            while inside(r, c) {
                let index = r as usize * BOARD_SIZE + c as usize;
                if board[index].as_deref() != Some(symbol) { break; }
                count += 1;
                r += dr * direction;
                c += dc * direction;
            }
        }
        if count >= WIN_LENGTH { return true; }
    }
    false
}

fn windows() -> &'static [[usize; WIN_LENGTH]] {
    static WINDOWS: OnceLock<Vec<[usize; WIN_LENGTH]>> = OnceLock::new();
    WINDOWS.get_or_init(|| {
        let mut result = Vec::new();
        for (dr, dc) in DIRECTIONS {
            for row in 0..BOARD_SIZE {
                for col in 0..BOARD_SIZE {
                    let end_row = row as isize + dr * (WIN_LENGTH as isize - 1);
                    let end_col = col as isize + dc * (WIN_LENGTH as isize - 1);
                    if !inside(end_row, end_col) { continue; }
                    let mut cells = [0usize; WIN_LENGTH];
                    for offset in 0..WIN_LENGTH {
                        let r = row as isize + dr * offset as isize;
                        let c = col as isize + dc * offset as isize;
                        cells[offset] = r as usize * BOARD_SIZE + c as usize;
                    }
                    result.push(cells);
                }
            }
        }
        result
    }).as_slice()
}

pub(crate) fn check_winner_with_virtual_move(board: &[Option<String>], cell_index: usize, symbol: &str) -> bool {
    if !valid_board(board) || cell_index >= CELL_COUNT { return false; }
    let row = (cell_index / BOARD_SIZE) as isize;
    let col = (cell_index % BOARD_SIZE) as isize;
    for (dr, dc) in DIRECTIONS {
        let mut count = 1usize;
        for direction in [-1isize, 1isize] {
            let mut r = row + dr * direction;
            let mut c = col + dc * direction;
            while inside(r, c) {
                let index = r as usize * BOARD_SIZE + c as usize;
                if board[index].as_deref() != Some(symbol) { break; }
                count += 1;
                r += dr * direction;
                c += dc * direction;
            }
        }
        if count >= WIN_LENGTH { return true; }
    }
    false
}

fn find_immediate_move(board: &[Option<String>], symbol: &str) -> Option<u32> {
    (0..CELL_COUNT)
        .find(|&index| board[index].is_none() && check_winner_with_virtual_move(board, index, symbol))
        .map(|index| index as u32 + 1)
}

pub(crate) fn choose_ai_move_inner(board: &[Option<String>], ai_symbol: &str) -> Option<u32> {
    if !valid_board(board) || (ai_symbol != "X" && ai_symbol != "O") { return None; }
    let opponent = if ai_symbol == "X" { "O" } else { "X" };
    if let Some(cell) = find_immediate_move(board, ai_symbol) { return Some(cell); }
    if let Some(cell) = find_immediate_move(board, opponent) { return Some(cell); }

    let attack_weight = [0.0_f64, 4.0, 32.0, 300.0, 30000.0];
    let defence_weight = [0.0_f64, 6.0, 48.0, 420.0, 36000.0];
    let mut scores = [0.0_f64; CELL_COUNT];

    for window in windows() {
        let mut own = 0usize;
        let mut enemy = 0usize;
        let mut empty = [0usize; WIN_LENGTH];
        let mut empty_count = 0usize;
        for &index in window {
            match board[index].as_deref() {
                Some(value) if value == ai_symbol => own += 1,
                Some(value) if value == opponent => enemy += 1,
                _ => { empty[empty_count] = index; empty_count += 1; }
            }
        }
        if empty_count == 0 || (own > 0 && enemy > 0) { continue; }
        let weight = if own > 0 { attack_weight[own] } else { defence_weight[enemy] };
        for &index in &empty[..empty_count] { scores[index] += weight; }
    }

    let center = (BOARD_SIZE as f64 - 1.0) / 2.0;
    let mut best_index: Option<usize> = None;
    let mut best_score = f64::NEG_INFINITY;
    for index in 0..CELL_COUNT {
        if board[index].is_some() { continue; }
        let row = (index / BOARD_SIZE) as f64;
        let col = (index % BOARD_SIZE) as f64;
        let distance = (row - center).abs() + (col - center).abs();
        let mut neighbors = 0usize;
        for dr in -1isize..=1 {
            for dc in -1isize..=1 {
                if dr == 0 && dc == 0 { continue; }
                let r = row as isize + dr;
                let c = col as isize + dc;
                if !inside(r, c) { continue; }
                let neighbor = r as usize * BOARD_SIZE + c as usize;
                if board[neighbor].as_ref().is_some_and(|value| !value.is_empty()) {
                    neighbors += 1;
                }
            }
        }
        let score = scores[index] + neighbors as f64 * 1.5 - distance * 0.05;
        if score > best_score { best_score = score; best_index = Some(index); }
    }
    best_index.map(|index| index as u32 + 1)
}

#[napi]
pub fn caro_check_winner(board: Vec<Option<String>>, cell_index: u32, symbol: String) -> bool {
    check_winner_inner(&board, cell_index as usize, &symbol)
}

#[napi]
pub fn caro_evaluate_move(board: Vec<Option<String>>, cell_index: u32, symbol: String) -> MoveEvaluation {
    let index = cell_index as usize;
    if !valid_board(&board) || index >= CELL_COUNT || board[index].is_some() {
        return MoveEvaluation { won: false, draw: false };
    }
    let won = check_winner_with_virtual_move(&board, index, &symbol);
    let draw = !won && board.iter().enumerate().all(|(position, value)| position == index || value.is_some());
    MoveEvaluation { won, draw }
}

#[napi]
pub fn caro_choose_ai_move(board: Vec<Option<String>>, ai_symbol: String) -> Option<u32> {
    choose_ai_move_inner(&board, &ai_symbol)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty_board() -> Vec<Option<String>> { vec![None; CELL_COUNT] }
    fn put(board: &mut [Option<String>], cell: usize, symbol: &str) {
        board[cell - 1] = Some(symbol.to_string());
    }

    #[test]
    fn detects_horizontal_diagonal_wins_without_row_wrapping() {
        let mut horizontal = empty_board();
        for cell in [1, 2, 3, 4] { put(&mut horizontal, cell, "X"); }
        assert!(check_winner_inner(&horizontal, 4, "X"));

        let mut diagonal = empty_board();
        for cell in [18, 35, 52, 69, 86] { put(&mut diagonal, cell, "O"); }
        assert!(check_winner_inner(&diagonal, 85, "O"));

        let mut wrapped = empty_board();
        for cell in [15, 16, 17, 18, 19] { put(&mut wrapped, cell, "X"); }
        assert!(!check_winner_inner(&wrapped, 19, "X"));
    }

    #[test]
    fn ai_takes_an_immediate_win_and_blocks_an_open_four() {
        let mut winning = empty_board();
        for cell in [34, 35, 36, 37] { put(&mut winning, cell, "O"); }
        assert_eq!(choose_ai_move_inner(&winning, "O"), find_immediate_move(&winning, "O"));

        let mut blocking = empty_board();
        for cell in [50, 51, 52, 53] { put(&mut blocking, cell, "X"); }
        assert_eq!(choose_ai_move_inner(&blocking, "O"), Some(49));
    }

    #[test]
    fn empty_and_full_boards_return_a_valid_result() {
        let empty = empty_board();
        assert!(choose_ai_move_inner(&empty, "O").is_some());
        let full = vec![Some("X".to_string()); CELL_COUNT];
        assert_eq!(choose_ai_move_inner(&full, "O"), None);
    }

    #[test]
    fn move_evaluation_reports_wins() {
        let mut board = empty_board();
        for cell in [1, 2, 3, 4] { put(&mut board, cell, "X"); }
        let result = caro_evaluate_move(board, 4, "X".to_string());
        assert!(result.won);
        assert!(!result.draw);
    }
}


#[napi(object)]
pub struct ParsedNoituPhrase {
    pub display: String,
    pub normalized: String,
    pub first: String,
    pub last: String,
    pub syllables: Vec<String>,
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

fn normalize_syllable_inner(value: &str) -> String {
    value
        .to_lowercase()
        .nfd()
        .filter(|character| !('\u{0300}'..='\u{036F}').contains(character))
        .map(|character| if character == 'đ' { 'd' } else { character })
        .collect()
}

fn clean_phrase_display(value: &str, normalize_before_lowercase: bool) -> String {
    let source = if normalize_before_lowercase {
        value.nfc().collect::<String>().to_lowercase()
    } else {
        value.to_lowercase().nfc().collect::<String>()
    };
    let mut cleaned = String::with_capacity(source.len());
    for character in source.chars() {
        if character.is_alphabetic() || is_js_whitespace(character) {
            cleaned.push(character);
        } else {
            cleaned.push(' ');
        }
    }
    cleaned
        .split(is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_phrase_inner(value: &str) -> String {
    let display = clean_phrase_display(value, false);
    display
        .split(' ')
        .filter(|word| !word.is_empty())
        .map(normalize_syllable_inner)
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_phrase_inner(value: &str) -> Option<ParsedNoituPhrase> {
    let display = clean_phrase_display(value, true);
    if display.is_empty() {
        return None;
    }

    let words: Vec<&str> = display.split(' ').filter(|word| !word.is_empty()).collect();
    if !(2..=4).contains(&words.len()) {
        return None;
    }

    let syllables: Vec<String> = words.iter().map(|word| normalize_syllable_inner(word)).collect();
    if syllables.iter().any(|word| {
        word.is_empty() || !word.chars().all(|character| character.is_ascii_lowercase())
    }) {
        return None;
    }

    Some(ParsedNoituPhrase {
        display,
        normalized: syllables.join(" "),
        first: syllables.first()?.clone(),
        last: syllables.last()?.clone(),
        syllables,
    })
}

#[napi]
pub fn noitu_normalize_syllable(value: String) -> String {
    normalize_syllable_inner(&value)
}

#[napi]
pub fn noitu_normalize_phrase(value: String) -> String {
    normalize_phrase_inner(&value)
}

#[napi]
pub fn noitu_parse_phrase(value: String) -> Option<ParsedNoituPhrase> {
    parse_phrase_inner(&value)
}

#[napi]
pub fn noitu_ai_operation(operation: String, payload: String) -> napi::Result<String> {
    let input = serde_json::from_str::<Value>(&payload)
        .map_err(|error| napi::Error::from_reason(format!("invalid Nối Từ AI payload: {error}")))?;
    let output = noitu_ai::execute(&operation, input)
        .map_err(napi::Error::from_reason)?;
    serde_json::to_string(&output)
        .map_err(|error| napi::Error::from_reason(format!("serialize Nối Từ AI result failed: {error}")))
}

#[cfg(test)]
mod noitu_tests {
    use super::*;

    #[test]
    fn normalizes_vietnamese_diacritics_punctuation_and_spacing() {
        assert_eq!(normalize_phrase_inner("  VIÊN   CHỨC! "), "vien chuc");
        assert_eq!(normalize_syllable_inner("ĐIỆN"), "dien");
    }

    #[test]
    fn parses_valid_vietnamese_phrases_and_rejects_invalid_word_counts() {
        let parsed = parse_phrase_inner("ĐIỆN-thoại").unwrap();
        assert_eq!(parsed.display, "điện thoại");
        assert_eq!(parsed.normalized, "dien thoai");
        assert_eq!(parsed.first, "dien");
        assert_eq!(parsed.last, "thoai");
        assert_eq!(parsed.syllables, vec!["dien", "thoai"]);

        assert!(parse_phrase_inner("sinh").is_none());
        assert!(parse_phrase_inner("mot hai ba bon nam").is_none());
    }

    #[test]
    fn handles_unicode_whitespace_and_combining_marks() {
        assert_eq!(normalize_phrase_inner("\u{FEFF}VIÊN\u{00A0}CHỨC"), "vien chuc");
        assert_eq!(parse_phrase_inner("a\u{0085}b c").unwrap().normalized, "a b c");
        assert_eq!(normalize_syllable_inner("a\u{0301}"), "a");
    }

    #[test]
    fn rejects_non_ascii_syllables_for_game_phrases() {
        assert!(parse_phrase_inner("猫 猫").is_none());
        assert_eq!(normalize_phrase_inner("猫 猫"), "猫 猫");
    }
}


#[derive(Clone)]
#[napi(object)]
pub struct SamCard {
    pub rank: f64,
    pub suit: String,
    pub id: String,
}

#[derive(Clone)]
#[napi(object)]
pub struct SamCombo {
    pub combo_type: String,
    pub cards: Vec<SamCard>,
    pub length: u32,
    pub main_rank: f64,
    pub high_suit: i32,
    pub card_count: u32,
}

#[napi(object)]
pub struct SamValidationResult {
    pub ok: bool,
    pub code: Option<String>,
    pub combo: Option<SamCombo>,
    pub current_combo: Option<SamCombo>,
}

fn sam_suit_weight(suit: &str) -> i32 {
    match suit {
        "b" => 0,
        "ch" => 1,
        "r" => 2,
        "c" => 3,
        _ => -1,
    }
}

fn sam_valid_rank(rank: f64) -> bool {
    rank.is_finite() && rank.fract() == 0.0 && (3.0..=15.0).contains(&rank)
}

fn sam_sort_hand_inner(mut cards: Vec<SamCard>) -> Vec<SamCard> {
    cards.sort_by(|left, right| {
        left.rank.partial_cmp(&right.rank).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| sam_suit_weight(&left.suit).cmp(&sam_suit_weight(&right.suit)))
    });
    cards
}

fn sam_parse_card_code_inner(value: &str) -> Option<SamCard> {
    let source = value.trim_matches(is_js_whitespace).to_ascii_lowercase();
    let (rank_text, suit_text) = if let Some(rest) = source.strip_prefix("10") {
        ("10", rest)
    } else {
        let mut chars = source.chars();
        let rank = chars.next()?;
        let rest: String = chars.collect();
        if !matches!(rank, '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
            return None;
        }
        return sam_build_card(rank.to_string().as_str(), rest.as_str());
    };
    sam_build_card(rank_text, suit_text)
}

fn sam_build_card(rank_text: &str, suit_text: &str) -> Option<SamCard> {
    let rank = match rank_text {
        "j" => 11.0,
        "q" => 12.0,
        "k" => 13.0,
        "a" => 14.0,
        "2" => 15.0,
        _ => rank_text.parse::<f64>().ok()?,
    };
    let suit = match suit_text {
        "t" => "ch",
        "b" | "ch" | "r" | "c" => suit_text,
        _ => return None,
    };
    if !sam_valid_rank(rank) {
        return None;
    }
    Some(SamCard {
        rank,
        suit: suit.to_string(),
        id: format!("{}{}", rank as u32, suit),
    })
}

fn sam_analyze_combo_inner(input_cards: Vec<SamCard>) -> Option<SamCombo> {
    let cards = sam_sort_hand_inner(input_cards);
    if cards.is_empty() || cards.iter().any(|card| !sam_valid_rank(card.rank) || sam_suit_weight(&card.suit) < 0) {
        return None;
    }

    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);
    let ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();

    let max_card = cards.last()?;
    let mut combo_type = String::new();
    let mut main_rank = max_card.rank;
    if cards.len() == 1 {
        combo_type = "single".to_string();
    } else if cards.len() == 2 && counts.len() == 1 {
        combo_type = "pair".to_string();
    } else if cards.len() == 3 && counts.len() == 1 {
        combo_type = "triple".to_string();
    } else if cards.len() == 4 && counts.len() == 1 {
        combo_type = "fourKind".to_string();
    } else if cards.len() >= 3 && counts.len() == cards.len()
        && !ranks.contains(&15)
        && ranks.iter().enumerate().all(|(index, rank)| index == 0 || *rank == ranks[index - 1] + 1)
    {
        combo_type = "straight".to_string();
        main_rank = *ranks.last()? as f64;
    }
    if combo_type.is_empty() {
        return None;
    }

    let high_suit = cards.iter().map(|card| sam_suit_weight(&card.suit)).max().unwrap_or(-1);
    Some(SamCombo {
        combo_type,
        length: cards.len() as u32,
        main_rank,
        high_suit,
        card_count: cards.len() as u32,
        cards,
    })
}

fn sam_can_beat_inner(candidate: Option<&SamCombo>, current: Option<&SamCombo>) -> bool {
    let Some(candidate) = candidate else { return false; };
    let Some(current) = current else { return true; };

    if candidate.combo_type == "fourKind" && current.combo_type == "single" && current.main_rank == 15.0 {
        return true;
    }
    if candidate.combo_type == "fourKind" && current.combo_type == "fourKind" {
        return candidate.main_rank > current.main_rank;
    }
    if candidate.combo_type != current.combo_type || candidate.length != current.length {
        return false;
    }
    candidate.main_rank > current.main_rank
}

fn sam_validation_error(code: &str, combo: Option<SamCombo>, current_combo: Option<SamCombo>) -> SamValidationResult {
    SamValidationResult {
        ok: false,
        code: Some(code.to_string()),
        combo,
        current_combo,
    }
}

fn sam_validate_play_inner(
    hand: Vec<SamCard>,
    input_cards: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    must_contain_three_of_spades: bool,
) -> SamValidationResult {
    let selected = sam_sort_hand_inner(input_cards);
    if selected.is_empty() {
        return sam_validation_error("EMPTY_PLAY", None, None);
    }

    let mut ids = std::collections::HashSet::new();
    if selected.iter().any(|card| !ids.insert(card.id.clone())) {
        return sam_validation_error("DUPLICATE_CARD", None, None);
    }

    let hand_ids: std::collections::HashSet<String> = hand.into_iter().map(|card| card.id).collect();
    if selected.iter().any(|card| !hand_ids.contains(&card.id)) {
        return sam_validation_error("CARD_NOT_IN_HAND", None, None);
    }

    let Some(combo) = sam_analyze_combo_inner(selected.clone()) else {
        return sam_validation_error("INVALID_COMBINATION", None, None);
    };

    if must_contain_three_of_spades && !ids.contains("3b") {
        return sam_validation_error("MUST_PLAY_THREE_SPADES", None, None);
    }

    if let Some(current) = current_combo.as_ref() {
        if !sam_can_beat_inner(Some(&combo), Some(current)) {
            return SamValidationResult {
                ok: false,
                code: Some("CANNOT_BEAT".to_string()),
                combo: Some(combo),
                current_combo,
            };
        }
    }

    SamValidationResult {
        ok: true,
        code: None,
        combo: Some(combo),
        current_combo: None,
    }
}

fn sam_detect_white_hand_inner(input_hand: Vec<SamCard>) -> Option<String> {
    let cards = sam_sort_hand_inner(input_hand);
    if cards.len() != 10 {
        return None;
    }

    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);
    let ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();
    let mut priorities: Vec<&str> = Vec::new();

    if ranks.len() == 10 && !ranks.contains(&15)
        && ranks.iter().enumerate().all(|(index, rank)| index == 0 || *rank == ranks[index - 1] + 1)
    {
        priorities.push("longStraight");
    }
    if counts.iter().any(|(rank, count)| *rank == 15 && *count == 4) {
        priorities.push("fourTwos");
    }
    let is_red = |suit: &str| suit != "b" && suit != "ch";
    if cards.iter().all(|card| is_red(&card.suit)) || cards.iter().all(|card| !is_red(&card.suit)) {
        priorities.push("sameColor");
    }
    if counts.iter().filter(|(_, count)| *count == 3).count() >= 3 {
        priorities.push("threeTriples");
    }
    let pair_units: usize = counts.iter().map(|(_, count)| count / 2).sum();
    if pair_units >= 5 {
        priorities.push("fivePairs");
    }

    ["longStraight", "fourTwos", "sameColor", "threeTriples", "fivePairs"]
        .iter()
        .find(|kind| priorities.contains(kind))
        .map(|kind| (*kind).to_string())
}

fn sam_white_hand_priority(kind: &str) -> i32 {
    match kind {
        "longStraight" => 0,
        "fourTwos" => 1,
        "sameColor" => 2,
        "threeTriples" => 3,
        "fivePairs" => 4,
        _ => -1,
    }
}

fn sam_white_hand_score(hand: Vec<SamCard>, kind: &str) -> f64 {
    let cards = sam_sort_hand_inner(hand);
    let mut counts: Vec<(f64, usize)> = Vec::new();
    for card in &cards {
        if let Some((_, count)) = counts.iter_mut().find(|(rank, _)| *rank == card.rank) {
            *count += 1;
        } else {
            counts.push((card.rank, 1));
        }
    }
    cards.iter()
        .filter(|card| {
            let count = counts.iter().find(|(rank, _)| *rank == card.rank).map(|(_, count)| *count).unwrap_or(0);
            if kind == "threeTriples" { count == 3 }
            else if kind == "fivePairs" { count >= 2 }
            else { true }
        })
        .map(|card| card.rank)
        .fold(0.0_f64, f64::max)
}

fn sam_card_label_inner(card: &SamCard) -> String {
    let rank = match card.rank as i32 {
        3..=10 if sam_valid_rank(card.rank) => format!("{}", card.rank as i32),
        11 if card.rank == 11.0 => "J".to_string(),
        12 if card.rank == 12.0 => "Q".to_string(),
        13 if card.rank == 13.0 => "K".to_string(),
        14 if card.rank == 14.0 => "A".to_string(),
        15 if card.rank == 15.0 => "2".to_string(),
        _ => card.rank.to_string(),
    };
    let suit = match card.suit.as_str() {
        "b" => "♠",
        "ch" => "♣",
        "r" => "♦",
        "c" => "♥",
        _ => card.suit.as_str(),
    };
    format!("{}{}", rank, suit)
}


fn sam_cards_to_value(cards: &[SamCard]) -> Value {
    Value::Array(cards.iter().map(|card| json!({
        "rank": card.rank,
        "suit": card.suit,
        "id": card.id
    })).collect())
}

fn sam_parse_rank_token_inner(token: &str) -> Option<i64> {
    match token {
        "j" => Some(11),
        "q" => Some(12),
        "k" => Some(13),
        "a" => Some(14),
        "2" => Some(15),
        "10" => Some(10),
        _ => {
            let rank = token.parse::<i64>().ok()?;
            (3..=9).contains(&rank).then_some(rank)
        }
    }
}

fn sam_is_play_separator(character: char) -> bool {
    is_js_whitespace(character)
        || matches!(character, ',' | ';' | '.' | '+' | '/' | '|')
}

fn sam_is_sequence_separator(character: char) -> bool {
    is_js_whitespace(character) || matches!(character, ',' | '.' | '_' | '-')
}

fn sam_parse_command_rank(source: &str, aliases: &[&str]) -> Option<i64> {
    for alias in aliases {
        if let Some(rest) = source.strip_prefix(alias) {
            let token = rest.trim_matches(is_js_whitespace);
            if let Some(rank) = sam_parse_rank_token_inner(token) {
                return Some(rank);
            }
        }
    }
    None
}

fn sam_parse_selection_inner(hand: &[SamCard], source: &str) -> Option<Value> {
    let aliases = ["chon", "select", "vitri", "vi tri"];
    let mut remainder = None;
    for alias in aliases {
        if let Some(rest) = source.strip_prefix(alias) {
            if rest.chars().next().is_some_and(is_js_whitespace) {
                remainder = Some(rest);
                break;
            }
        }
    }
    let Some(remainder) = remainder else { return None; };

    let tokens: Vec<&str> = remainder
        .split(|character: char| is_js_whitespace(character) || matches!(character, ',' | ';'))
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return Some(json!({ "ok": false, "code": "INVALID_SELECTION" }));
    }

    let mut indexes = Vec::with_capacity(tokens.len());
    for token in tokens {
        let parsed = token.parse::<f64>().ok();
        let Some(number) = parsed.filter(|number| number.is_finite() && number.fract() == 0.0
            && *number >= 1.0 && *number <= hand.len() as f64) else {
            return Some(json!({ "ok": false, "code": "INVALID_SELECTION" }));
        };
        let index = number as usize - 1;
        if indexes.contains(&index) {
            return Some(json!({ "ok": false, "code": "INVALID_SELECTION" }));
        }
        indexes.push(index);
    }
    let cards = sam_sort_hand_inner(indexes.into_iter().map(|index| hand[index].clone()).collect());
    Some(json!({ "ok": true, "cards": sam_cards_to_value(&cards) }))
}

fn sam_parse_rank_group_inner(hand: &[SamCard], source: &str) -> Option<Value> {
    let commands: [(&[&str], usize, bool); 4] = [
        (&["doi", "pair"], 2, false),
        (&["samco", "sam co", "sam", "triple"], 3, false),
        (&["tuquy", "tu quy", "four"], 4, true),
        (&[], 0, false),
    ];
    for (aliases, required, exact_count) in commands {
        if aliases.is_empty() { continue; }
        if let Some(rank) = sam_parse_command_rank(source, aliases) {
            let mut cards: Vec<SamCard> = sam_sort_hand_inner(hand.to_vec())
                .into_iter().filter(|card| card.rank == rank as f64).collect();
            let valid = if exact_count { cards.len() == required } else { cards.len() >= required };
            if !valid {
                return Some(json!({ "ok": false, "code": "NOT_ENOUGH_CARDS" }));
            }
            if !exact_count {
                cards = cards.into_iter().rev().take(required).collect();
                cards.reverse();
            }
            let cards = sam_sort_hand_inner(cards);
            return Some(json!({ "ok": true, "cards": sam_cards_to_value(&cards) }));
        }
    }
    None
}

fn sam_parse_straight_inner(hand: &[SamCard], source: &str) -> Option<Value> {
    let rest = if let Some(rest) = source.strip_prefix("sanh") {
        rest
    } else if let Some(rest) = source.strip_prefix("straight") {
        rest
    } else {
        return None;
    };
    if !rest.chars().next().is_some_and(is_js_whitespace) {
        return None;
    }
    let compact: String = rest.chars()
        .filter(|character| !sam_is_sequence_separator(*character))
        .flat_map(char::to_lowercase)
        .collect();

    let chars: Vec<char> = compact.chars().collect();
    let mut index = 0usize;
    let mut ranks: Vec<i64> = Vec::new();
    let mut invalid = false;
    while index < chars.len() {
        let token = if chars[index] == '1' && chars.get(index + 1) == Some(&'0') {
            index += 2;
            "10".to_string()
        } else {
            let token = chars[index].to_string();
            index += 1;
            token
        };
        if let Some(rank) = sam_parse_rank_token_inner(&token) {
            ranks.push(rank);
        } else {
            invalid = true;
            break;
        }
    }

    let invalid_sequence = invalid || ranks.len() < 3 || ranks.contains(&15)
        || ranks.iter().enumerate().any(|(position, rank)| {
            position > 0 && *rank != ranks[position - 1] + 1
        });
    if invalid_sequence {
        return Some(json!({ "ok": false, "code": "INVALID_STRAIGHT" }));
    }

    let sorted = sam_sort_hand_inner(hand.to_vec());
    let mut selected = Vec::with_capacity(ranks.len());
    for rank in ranks {
        let Some(card) = sorted.iter().rev().find(|card| card.rank == rank as f64) else {
            return Some(json!({ "ok": false, "code": "NOT_ENOUGH_CARDS" }));
        };
        selected.push(card.clone());
    }
    let selected = sam_sort_hand_inner(selected);
    Some(json!({ "ok": true, "cards": sam_cards_to_value(&selected) }))
}

fn sam_parse_card_tokens_inner(source: &str) -> Value {
    let characters: Vec<char> = source.chars().collect();
    let mut index = 0usize;
    let mut cards = Vec::new();

    while index < characters.len() {
        if sam_is_play_separator(characters[index]) {
            index += 1;
            continue;
        }

        let rank_token = if characters[index] == '1'
            && characters.get(index + 1) == Some(&'0')
        {
            index += 2;
            "10".to_string()
        } else if matches!(characters[index], '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
            let token = characters[index].to_string();
            index += 1;
            token
        } else {
            return json!({ "ok": false, "code": "UNRECOGNIZED_PLAY" });
        };

        let suit_token = if characters.get(index) == Some(&'c')
            && characters.get(index + 1) == Some(&'h')
        {
            index += 2;
            "ch".to_string()
        } else if characters.get(index).is_some_and(|character| matches!(character, 'b' | 'r' | 'c' | 't')) {
            let token = characters[index].to_string();
            index += 1;
            token
        } else {
            return json!({ "ok": false, "code": "UNRECOGNIZED_PLAY" });
        };

        let code = format!("{rank_token}{suit_token}");
        let Some(card) = sam_parse_card_code_inner(&code) else {
            return json!({ "ok": false, "code": "INVALID_CARD" });
        };
        cards.push(card);
    }

    if cards.is_empty() {
        return json!({ "ok": false, "code": "UNRECOGNIZED_PLAY" });
    }

    let mut seen = std::collections::HashSet::new();
    if cards.iter().any(|card| !seen.insert(card.id.clone())) {
        return json!({ "ok": false, "code": "DUPLICATE_CARD" });
    }
    let cards = sam_sort_hand_inner(cards);
    json!({ "ok": true, "cards": sam_cards_to_value(&cards) })
}

fn sam_parse_play_text_inner(hand: &[SamCard], input: &str) -> Value {
    let normalized = sam_normalize_text_inner(input);
    let mut source = normalized.as_str();
    for prefix in ["danh", "play"] {
        if let Some(rest) = source.strip_prefix(prefix) {
            if rest.chars().next().is_some_and(is_js_whitespace) {
                source = rest.trim_start_matches(is_js_whitespace);
                break;
            }
        }
    }
    source = source.trim_matches(is_js_whitespace);
    if source.is_empty() {
        return json!({ "ok": false, "code": "EMPTY_PLAY" });
    }

    if let Some(selection) = sam_parse_selection_inner(hand, source) {
        return selection;
    }
    if let Some(group) = sam_parse_rank_group_inner(hand, source) {
        return group;
    }
    if let Some(straight) = sam_parse_straight_inner(hand, source) {
        return straight;
    }

    let parsed = sam_parse_card_tokens_inner(source);
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return parsed;
    }
    let cards = parsed.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
    let ids: std::collections::HashSet<&str> = hand.iter().map(|card| card.id.as_str()).collect();
    if cards.iter().any(|card| card.get("id").and_then(Value::as_str)
        .is_none_or(|id| !ids.contains(id)))
    {
        return json!({ "ok": false, "code": "CARD_NOT_IN_HAND" });
    }
    json!({ "ok": true, "cards": Value::Array(cards) })
}

#[napi]
pub fn sam_parse_play_text(hand: Vec<SamCard>, input: String) -> napi::Result<String> {
    let parsed = sam_parse_play_text_inner(&hand, &input);
    serde_json::to_string(&parsed)
        .map_err(|error| napi::Error::from_reason(format!("serialize Sâm parsed play failed: {error}")))
}


fn sam_random_index_inner(sample: f64, maximum: usize) -> usize {
    let scaled = (sample * (maximum as f64 + 1.0)).floor();
    if scaled.is_nan() { 0 } else { scaled.max(0.0).min(maximum as f64) as usize }
}

fn sam_shuffle_deck_with_samples(mut deck: Vec<SamCard>, random_values: &[f64]) -> Vec<SamCard> {
    let mut sample_index = 0usize;
    for index in (1..deck.len()).rev() {
        let sample = random_values.get(sample_index).copied().unwrap_or(0.0);
        let next = sam_random_index_inner(sample, index);
        deck.swap(index, next);
        sample_index += 1;
    }
    deck
}

fn sam_deal_cards_inner(player_ids: &[String], random_values: &[f64]) -> Result<Value, String> {
    if player_ids.len() < 2 || player_ids.len() > 4 {
        return Err("Sâm cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }
    let unique: std::collections::HashSet<&str> = player_ids.iter().map(String::as_str).collect();
    if unique.len() != player_ids.len() || player_ids.iter().any(String::is_empty) {
        return Err("Sâm cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }

    let deck = sam_shuffle_deck_with_samples(sam_create_deck(), random_values);
    let dealt_count = player_ids.len() * 10;
    let mut hands: Vec<Vec<SamCard>> = vec![Vec::with_capacity(10); player_ids.len()];
    for index in 0..dealt_count {
        hands[index % player_ids.len()].push(deck[index].clone());
    }

    let mut output_hands = serde_json::Map::new();
    for (uid, hand) in player_ids.iter().zip(hands.iter_mut()) {
        let sorted = sam_sort_hand_inner(std::mem::take(hand));
        output_hands.insert(uid.clone(), sam_cards_to_value(&sorted));
    }

    let first_sample = random_values.get(51).copied().unwrap_or(0.0);
    let first_index = sam_random_index_inner(first_sample, player_ids.len() - 1);
    Ok(json!({
        "hands": Value::Object(output_hands),
        "firstPlayerId": player_ids[first_index],
        "remainingDeck": sam_cards_to_value(&deck[dealt_count..])
    }))
}

#[napi]
pub fn sam_shuffle_deck(random_values: Vec<f64>) -> napi::Result<String> {
    let deck = sam_shuffle_deck_with_samples(sam_create_deck(), &random_values);
    serde_json::to_string(&sam_cards_to_value(&deck))
        .map_err(|error| napi::Error::from_reason(format!("serialize Rust Sâm shuffled deck failed: {error}")))
}

#[napi]
pub fn sam_deal_cards(player_ids: Vec<String>, random_values: Vec<f64>) -> napi::Result<String> {
    let result = sam_deal_cards_inner(&player_ids, &random_values)
        .map_err(napi::Error::from_reason)?;
    serde_json::to_string(&result)
        .map_err(|error| napi::Error::from_reason(format!("serialize Rust Sâm deal result failed: {error}")))
}

#[napi]
pub fn sam_create_deck() -> Vec<SamCard> {
    let mut deck = Vec::with_capacity(52);
    for rank in 3..=15 {
        for suit in ["b", "ch", "r", "c"] {
            deck.push(SamCard { rank: rank as f64, suit: suit.to_string(), id: format!("{}{}", rank, suit) });
        }
    }
    deck
}

#[napi]
pub fn sam_sort_hand(cards: Vec<SamCard>) -> Vec<SamCard> {
    sam_sort_hand_inner(cards)
}

#[napi]
pub fn sam_parse_card_code(value: String) -> Option<SamCard> {
    sam_parse_card_code_inner(&value)
}

#[napi]
pub fn sam_analyze_combo(cards: Vec<SamCard>) -> Option<SamCombo> {
    sam_analyze_combo_inner(cards)
}

#[napi]
pub fn sam_can_beat(candidate: Option<SamCombo>, current: Option<SamCombo>) -> bool {
    sam_can_beat_inner(candidate.as_ref(), current.as_ref())
}

#[napi]
pub fn sam_validate_play(
    hand: Vec<SamCard>,
    input_cards: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    must_contain_three_of_spades: bool,
) -> SamValidationResult {
    sam_validate_play_inner(hand, input_cards, current_combo, must_contain_three_of_spades)
}

#[napi]
pub fn sam_remove_cards(hand: Vec<SamCard>, played_cards: Vec<SamCard>) -> Vec<SamCard> {
    let removed: std::collections::HashSet<String> = played_cards.into_iter().map(|card| card.id).collect();
    hand.into_iter().filter(|card| !removed.contains(&card.id)).collect()
}

#[napi]
pub fn sam_detect_white_hand(hand: Vec<SamCard>) -> Option<String> {
    sam_detect_white_hand_inner(hand)
}

#[napi]
pub fn sam_compare_white_hands(hand_a: Vec<SamCard>, type_a: String, hand_b: Vec<SamCard>, type_b: String) -> i32 {
    let priority = sam_white_hand_priority(&type_a) - sam_white_hand_priority(&type_b);
    if priority != 0 { return priority; }
    let score_a = sam_white_hand_score(hand_a, &type_a);
    let score_b = sam_white_hand_score(hand_b, &type_b);
    (score_b - score_a) as i32
}

#[napi]
pub fn sam_card_label(card: SamCard) -> String {
    sam_card_label_inner(&card)
}

#[napi]
pub fn sam_format_cards(cards: Vec<SamCard>) -> String {
    sam_sort_hand_inner(cards)
        .iter()
        .map(sam_card_label_inner)
        .collect::<Vec<_>>()
        .join("  ")
}


fn sam_normalize_text_inner(value: &str) -> String {
    value
        .nfd()
        .filter(|character| !('\u{0300}'..='\u{036F}').contains(character))
        .map(|character| if character == 'đ' || character == 'Đ' { 'd' } else { character })
        .collect::<String>()
        .to_lowercase()
        .trim_matches(is_js_whitespace)
        .to_string()
}

#[napi]
pub fn sam_normalize_text(value: String) -> String {
    sam_normalize_text_inner(&value)
}

#[cfg(test)]
mod sam_tests {
    use super::*;

    fn card(rank: f64, suit: &str) -> SamCard {
        SamCard { rank, suit: suit.to_string(), id: format!("{}{}", rank as u32, suit) }
    }

    #[test]
    fn creates_and_sorts_the_standard_deck() {
        let deck = sam_create_deck();
        assert_eq!(deck.len(), 52);
        let mut sorted = deck.clone();
        sorted.reverse();
        sorted = sam_sort_hand_inner(sorted);
        assert_eq!(sorted.first().unwrap().id, "3b");
        assert_eq!(sorted.last().unwrap().id, "15c");
    }

    #[test]
    fn parses_card_codes_and_normalizes_vietnamese_text() {
        assert_eq!(sam_parse_card_code_inner("10CH").unwrap().id, "10ch");
        assert_eq!(sam_parse_card_code_inner("At").unwrap().id, "14ch");
        assert!(sam_parse_card_code_inner("16b").is_none());
        assert_eq!(sam_normalize_text_inner("  ĐIỆN THOẠI! "), "dien thoai!");
    }

    #[test]
    fn analyzes_combinations_and_compares_four_of_a_kind() {
        let pair = sam_analyze_combo_inner(vec![card(3.0, "b"), card(3.0, "r")]).unwrap();
        assert_eq!(pair.combo_type, "pair");
        let four = sam_analyze_combo_inner(vec![
            card(7.0, "b"), card(7.0, "ch"), card(7.0, "r"), card(7.0, "c")
        ]).unwrap();
        let two = sam_analyze_combo_inner(vec![card(15.0, "c")]).unwrap();
        assert!(sam_can_beat_inner(Some(&four), Some(&two)));
        assert!(!sam_can_beat_inner(Some(&pair), Some(&two)));
    }

    #[test]
    fn white_hand_tiebreak_returns_the_full_rank_difference() {
        let low = vec![card(5.0, "b")];
        let high = vec![card(8.0, "b")];
        assert_eq!(sam_compare_white_hands(low, "sameColor".to_string(), high, "sameColor".to_string()), 3);
    }

    #[test]
    fn detects_white_hand_priorities() {
        let long_straight: Vec<SamCard> = (3..=12).map(|rank| card(rank as f64, "b")).collect();
        assert_eq!(sam_detect_white_hand_inner(long_straight), Some("longStraight".to_string()));
        let five_pairs: Vec<SamCard> = (3..=7).flat_map(|rank| {
            vec![card(rank as f64, "b"), card(rank as f64, "c")]
        }).collect();
        assert_eq!(sam_detect_white_hand_inner(five_pairs), Some("fivePairs".to_string()));
    }
}


fn tlmn_suit_weight(suit: &str) -> Option<i32> {
    match suit {
        "b" => Some(0),
        "ch" | "t" => Some(1),
        "r" => Some(2),
        "c" => Some(3),
        _ => None,
    }
}

fn tlmn_compare_cards_inner(left: &SamCard, right: &SamCard) -> f64 {
    let rank_difference = left.rank - right.rank;
    if rank_difference != 0.0 {
        return rank_difference;
    }
    match (tlmn_suit_weight(&left.suit), tlmn_suit_weight(&right.suit)) {
        (Some(left), Some(right)) => (left - right) as f64,
        _ => f64::NAN,
    }
}

fn tlmn_sort_hand_inner(mut cards: Vec<SamCard>) -> Vec<SamCard> {
    cards.sort_by(|left, right| {
        let difference = tlmn_compare_cards_inner(left, right);
        if difference.is_nan() || difference == 0.0 {
            std::cmp::Ordering::Equal
        } else if difference < 0.0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    cards
}

fn tlmn_create_deck_inner() -> Vec<SamCard> {
    let mut deck = Vec::with_capacity(52);
    for rank in 3..=15 {
        for suit in ["b", "ch", "r", "c"] {
            deck.push(SamCard {
                rank: rank as f64,
                suit: suit.to_string(),
                id: format!("{}{}", rank, suit),
            });
        }
    }
    deck
}

fn tlmn_normalize_text_inner(value: &str) -> String {
    value.nfd()
        .filter(|character| !('\u{0300}'..='\u{036F}').contains(character))
        .map(|character| if character == 'đ' || character == 'Đ' { 'd' } else { character })
        .collect::<String>()
        .to_lowercase()
        .trim_matches(is_js_whitespace)
        .to_string()
}

fn tlmn_rank_label_inner(rank: f64) -> String {
    match rank as i32 {
        3..=10 if sam_valid_rank(rank) => format!("{}", rank as i32),
        11 if rank == 11.0 => "J".to_string(),
        12 if rank == 12.0 => "Q".to_string(),
        13 if rank == 13.0 => "K".to_string(),
        14 if rank == 14.0 => "A".to_string(),
        15 if rank == 15.0 => "2".to_string(),
        _ => rank.to_string(),
    }
}

fn tlmn_card_code_inner(card: &SamCard) -> String {
    format!("{}{}", tlmn_rank_label_inner(card.rank).to_lowercase(), card.suit)
}

fn tlmn_build_card(rank_text: &str, suit_text: &str) -> Option<SamCard> {
    let rank = match rank_text {
        "j" => 11.0,
        "q" => 12.0,
        "k" => 13.0,
        "a" => 14.0,
        "2" => 15.0,
        _ => rank_text.parse::<f64>().ok()?,
    };
    let suit = match suit_text {
        "t" | "dt" => "ch",
        "b" | "ch" | "r" | "c" => suit_text,
        _ => return None,
    };
    if !sam_valid_rank(rank) {
        return None;
    }
    Some(SamCard {
        rank,
        suit: suit.to_string(),
        id: format!("{}{}", rank as u32, suit),
    })
}

fn tlmn_parse_card_code_inner(value: &str) -> Option<SamCard> {
    let source = value.trim_matches(is_js_whitespace).to_ascii_lowercase();
    let (rank_text, suit_text) = if let Some(rest) = source.strip_prefix("10") {
        ("10", rest)
    } else {
        let mut chars = source.chars();
        let rank = chars.next()?;
        let rest: String = chars.collect();
        if !matches!(rank, '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
            return None;
        }
        return tlmn_build_card(rank.to_string().as_str(), rest.as_str());
    };
    tlmn_build_card(rank_text, suit_text)
}

fn tlmn_parse_rank_inner(value: &str) -> Option<u32> {
    let raw = value.to_lowercase();
    let rank = match raw.as_str() {
        "j" => 11,
        "q" => 12,
        "k" => 13,
        "a" => 14,
        "2" => 15,
        _ => raw.parse::<u32>().ok()?,
    };
    if (3..=15).contains(&rank) { Some(rank) } else { None }
}

fn tlmn_parse_rank_sequence_inner(value: &str) -> Vec<u32> {
    let source: String = value.chars()
        .filter(|character| !(is_js_whitespace(*character) || matches!(*character, ',' | '.' | '_' | '-')))
        .flat_map(|character| character.to_lowercase())
        .collect();
    let chars: Vec<char> = source.chars().collect();
    let mut result = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let (token, consumed) = if chars[index] == '1' && index + 1 < chars.len() && chars[index + 1] == '0' {
            ("10".to_string(), 2)
        } else {
            (chars[index].to_string(), 1)
        };
        let Some(rank) = tlmn_parse_rank_inner(&token) else { return Vec::new(); };
        result.push(rank);
        index += consumed;
    }
    result
}

fn tlmn_analyze_combo_inner(input_cards: Vec<SamCard>) -> Option<SamCombo> {
    let cards = tlmn_sort_hand_inner(input_cards);
    if cards.is_empty() || cards.iter().any(|card| !sam_valid_rank(card.rank) || tlmn_suit_weight(&card.suit).is_none()) {
        return None;
    }

    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);
    let unique_ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();
    let rank_counts: Vec<usize> = counts.iter().map(|(_, count)| *count).collect();
    let top = cards.last()?;
    let mut combo_type = String::new();
    let mut main_rank = top.rank;
    let mut length = cards.len();

    if cards.len() == 1 {
        combo_type = "single".to_string();
    } else if cards.len() == 2 && counts.len() == 1 && rank_counts[0] == 2 {
        combo_type = "pair".to_string();
    } else if cards.len() == 3 && counts.len() == 1 && rank_counts[0] == 3 {
        combo_type = "triple".to_string();
    } else if cards.len() == 4 && counts.len() == 1 && rank_counts[0] == 4 {
        combo_type = "fourKind".to_string();
    } else if cards.len() >= 3 && unique_ranks.len() == cards.len()
        && !unique_ranks.contains(&15)
        && unique_ranks.iter().enumerate().all(|(index, rank)| index == 0 || *rank == unique_ranks[index - 1] + 1)
    {
        combo_type = "straight".to_string();
        main_rank = *unique_ranks.last()? as f64;
    } else if cards.len() >= 6 && cards.len() <= 8 && cards.len() % 2 == 0
        && unique_ranks.len() == cards.len() / 2
        && rank_counts.iter().all(|count| *count == 2)
        && unique_ranks.iter().enumerate().all(|(index, rank)| *rank != 15 && (index == 0 || *rank == unique_ranks[index - 1] + 1))
    {
        combo_type = "pairRun".to_string();
        main_rank = *unique_ranks.last()? as f64;
        length = unique_ranks.len();
    }

    if combo_type.is_empty() {
        return None;
    }

    Some(SamCombo {
        combo_type,
        cards: cards.clone(),
        length: length as u32,
        main_rank,
        high_suit: tlmn_suit_weight(&top.suit).unwrap_or(-1),
        card_count: cards.len() as u32,
    })
}

fn tlmn_can_beat_inner(candidate: Option<&SamCombo>, current: Option<&SamCombo>) -> bool {
    let Some(candidate) = candidate else { return false; };
    let Some(current) = current else { return true; };

    if candidate.combo_type == current.combo_type && candidate.length == current.length {
        return candidate.main_rank > current.main_rank
            || (candidate.main_rank == current.main_rank && candidate.high_suit > current.high_suit);
    }
    if candidate.combo_type == "fourKind" && current.combo_type == "fourKind" {
        return candidate.main_rank > current.main_rank;
    }

    let target_is_two = current.combo_type == "single" && current.main_rank == 15.0;
    let target_is_two_pair = current.combo_type == "pair" && current.main_rank == 15.0;

    if candidate.combo_type == "pairRun" && candidate.length == 3
        && (target_is_two || (current.combo_type == "pairRun" && current.length == 3)) {
        return true;
    }
    if candidate.combo_type == "fourKind" && (target_is_two
        || (current.combo_type == "pairRun" && current.length == 3)) {
        return true;
    }
    if candidate.combo_type == "pairRun" && candidate.length >= 4
        && (target_is_two || target_is_two_pair || current.combo_type == "fourKind"
            || (current.combo_type == "pairRun" && current.length >= 3)) {
        return true;
    }
    false
}

fn tlmn_validation_error(code: &str, combo: Option<SamCombo>, current_combo: Option<SamCombo>) -> SamValidationResult {
    SamValidationResult {
        ok: false,
        code: Some(code.to_string()),
        combo,
        current_combo,
    }
}

fn tlmn_validate_play_inner(
    hand: Vec<SamCard>,
    input_cards: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    must_contain_three_of_spades: bool,
) -> SamValidationResult {
    let selected = tlmn_sort_hand_inner(input_cards);
    if selected.is_empty() {
        return tlmn_validation_error("EMPTY_PLAY", None, None);
    }

    let mut ids = std::collections::HashSet::new();
    if selected.iter().any(|card| !ids.insert(card.id.clone())) {
        return tlmn_validation_error("DUPLICATE_CARD", None, None);
    }

    let hand_ids: std::collections::HashSet<String> = hand.into_iter().map(|card| card.id).collect();
    if selected.iter().any(|card| !hand_ids.contains(&card.id)) {
        return tlmn_validation_error("CARD_NOT_IN_HAND", None, None);
    }

    let Some(combo) = tlmn_analyze_combo_inner(selected.clone()) else {
        return tlmn_validation_error("INVALID_COMBINATION", None, None);
    };
    if must_contain_three_of_spades && !ids.contains("3b") {
        return tlmn_validation_error("MUST_PLAY_THREE_SPADES", None, None);
    }
    if let Some(current) = current_combo.as_ref() {
        if !tlmn_can_beat_inner(Some(&combo), Some(current)) {
            return SamValidationResult {
                ok: false,
                code: Some("CANNOT_BEAT".to_string()),
                combo: Some(combo),
                current_combo,
            };
        }
    }
    SamValidationResult {
        ok: true,
        code: None,
        combo: Some(combo),
        current_combo: None,
    }
}

fn tlmn_detect_white_hand_inner(hand: Vec<SamCard>) -> Option<String> {
    let cards = tlmn_sort_hand_inner(hand);
    if cards.len() != 13 { return None; }

    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);
    let ranks: Vec<i64> = counts.iter().map(|(rank, _)| *rank).collect();

    let has_run = |length: usize| -> bool {
        let paired: Vec<i64> = counts.iter()
            .filter(|(rank, count)| *rank != 15 && *count >= 2)
            .map(|(rank, _)| *rank)
            .collect();
        (0..=paired.len().saturating_sub(length))
            .any(|index| index + length <= paired.len()
                && paired[index..index + length].iter().enumerate()
                    .all(|(offset, rank)| offset == 0 || *rank == paired[index + offset - 1] + 1))
    };

    let mut priorities: Vec<&str> = Vec::new();
    let has_dragon = (3..=14).all(|rank| ranks.contains(&rank));
    if has_dragon { priorities.push("dragonStraight"); }
    if has_run(6) { priorities.push("sixPairRun"); }
    if counts.iter().filter(|(_, count)| *count >= 3).count() >= 4 { priorities.push("fourTriples"); }
    if counts.iter().filter(|(_, count)| *count == 4).count() >= 2 { priorities.push("twoFourKinds"); }
    if ["b", "ch", "r", "c"].iter().any(|suit| cards.iter().filter(|card| card.suit == suit.to_string()).count() >= 12) {
        priorities.push("twelveSameSuit");
    }
    if has_run(5) { priorities.push("fivePairRun"); }
    if counts.iter().any(|(rank, count)| *rank == 15 && *count == 4) { priorities.push("fourTwos"); }
    if counts.iter().map(|(_, count)| count / 2).sum::<usize>() >= 6 { priorities.push("sixPairs"); }

    [
        "dragonStraight", "sixPairRun", "fourTriples", "twoFourKinds",
        "twelveSameSuit", "fivePairRun", "fourTwos", "sixPairs"
    ].iter().find(|kind| priorities.contains(kind)).map(|kind| (*kind).to_string())
}

fn tlmn_white_hand_high_card_inner(hand: Vec<SamCard>, kind: &str) -> Option<SamCard> {
    let cards = tlmn_sort_hand_inner(hand);
    let mut counts: Vec<(i64, usize)> = Vec::new();
    for card in &cards {
        let rank = card.rank as i64;
        if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == rank) {
            *count += 1;
        } else {
            counts.push((rank, 1));
        }
    }
    counts.sort_by_key(|(rank, _)| *rank);

    let pick_highest_card_of_rank = |rank: i64| -> Option<SamCard> {
        cards.iter().filter(|card| card.rank as i64 == rank).last().cloned()
    };

    if kind == "dragonStraight" { return pick_highest_card_of_rank(14); }
    if kind == "fourTwos" { return pick_highest_card_of_rank(15); }
    if kind == "twelveSameSuit" {
        let suit = ["b", "ch", "r", "c"].iter().find(|suit| cards.iter().filter(|card| card.suit == suit.to_string()).count() >= 12)?;
        return cards.iter().filter(|card| card.suit == suit.to_string()).last().cloned();
    }
    if kind == "fourTriples" || kind == "twoFourKinds" {
        let minimum = if kind == "fourTriples" { 3 } else { 4 };
        let rank = counts.iter().filter(|(_, count)| *count >= minimum).map(|(rank, _)| *rank).max()?;
        return pick_highest_card_of_rank(rank);
    }
    if kind == "sixPairs" {
        let rank = counts.iter().filter(|(_, count)| *count >= 2).map(|(rank, _)| *rank).max()?;
        return pick_highest_card_of_rank(rank);
    }
    if kind == "sixPairRun" || kind == "fivePairRun" {
        let length = if kind == "sixPairRun" { 6 } else { 5 };
        let paired: Vec<i64> = counts.iter().filter(|(rank, count)| *rank != 15 && *count >= 2).map(|(rank, _)| *rank).collect();
        let mut highest: Option<i64> = None;
        for index in 0..paired.len() {
            if index + length > paired.len() { break; }
            let run = &paired[index..index + length];
            if run.iter().enumerate().all(|(offset, rank)| offset == 0 || *rank == run[offset - 1] + 1) {
                highest = Some(highest.map_or(run[length - 1], |value| value.max(run[length - 1])));
            }
        }
        if let Some(rank) = highest { return pick_highest_card_of_rank(rank); }
    }
    cards.last().cloned()
}

fn tlmn_white_hand_priority(kind: &str) -> i32 {
    match kind {
        "dragonStraight" => 0,
        "sixPairRun" => 1,
        "fourTriples" => 2,
        "twoFourKinds" => 3,
        "twelveSameSuit" => 4,
        "fivePairRun" => 5,
        "fourTwos" => 6,
        "sixPairs" => 7,
        _ => -1,
    }
}

fn tlmn_compare_white_hands_inner(hand_a: Vec<SamCard>, type_a: &str, hand_b: Vec<SamCard>, type_b: &str) -> f64 {
    let priority = tlmn_white_hand_priority(type_a) - tlmn_white_hand_priority(type_b);
    if priority != 0 { return priority as f64; }
    let a = tlmn_white_hand_high_card_inner(hand_a, type_a);
    let b = tlmn_white_hand_high_card_inner(hand_b, type_b);
    match (a.as_ref(), b.as_ref()) {
        (None, None) => 0.0,
        (None, Some(_)) => 1.0,
        (Some(_), None) => -1.0,
        (Some(a), Some(b)) => tlmn_compare_cards_inner(b, a),
    }
}

fn tlmn_card_label_inner(card: &SamCard) -> String {
    let suit = match card.suit.as_str() {
        "b" => "♠",
        "ch" => "♣",
        "r" => "♦",
        "c" => "♥",
        _ => card.suit.as_str(),
    };
    format!("{}{}", tlmn_rank_label_inner(card.rank), suit)
}

fn tlmn_random_index_inner(sample: f64, maximum: usize) -> usize {
    let scaled = (sample * (maximum as f64 + 1.0)).floor();
    if scaled.is_nan() { 0 } else { scaled.max(0.0).min(maximum as f64) as usize }
}

fn tlmn_shuffle_deck_with_samples(mut deck: Vec<SamCard>, random_values: &[f64]) -> Vec<SamCard> {
    let mut sample_index = 0usize;
    for index in (1..deck.len()).rev() {
        let sample = random_values.get(sample_index).copied().unwrap_or(0.0);
        let next = tlmn_random_index_inner(sample, index);
        deck.swap(index, next);
        sample_index += 1;
    }
    deck
}

fn tlmn_deal_cards_inner(player_ids: &[String], random_values: &[f64]) -> Result<Value, String> {
    if player_ids.len() < 2 || player_ids.len() > 4 {
        return Err("Tiến Lên cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }
    let unique: std::collections::HashSet<&str> = player_ids.iter().map(String::as_str).collect();
    if unique.len() != player_ids.len() || player_ids.iter().any(String::is_empty) {
        return Err("Tiến Lên cần từ 2 đến 4 người chơi riêng biệt.".to_string());
    }
    let deck = tlmn_shuffle_deck_with_samples(tlmn_create_deck_inner(), random_values);
    let dealt_count = player_ids.len() * 13;
    let mut hands: Vec<Vec<SamCard>> = vec![Vec::with_capacity(13); player_ids.len()];
    for index in 0..dealt_count {
        hands[index % player_ids.len()].push(deck[index].clone());
    }
    let mut output_hands = serde_json::Map::new();
    for (uid, hand) in player_ids.iter().zip(hands.iter_mut()) {
        let sorted = tlmn_sort_hand_inner(std::mem::take(hand));
        output_hands.insert(uid.clone(), sam_cards_to_value(&sorted));
    }
    let first_sample = random_values.get(51).copied().unwrap_or(0.0);
    let first_index = tlmn_random_index_inner(first_sample, player_ids.len() - 1);
    Ok(json!({
        "hands": Value::Object(output_hands),
        "firstPlayerId": player_ids[first_index],
        "remainingDeck": sam_cards_to_value(&deck[dealt_count..])
    }))
}

#[napi]
pub fn tlmn_shuffle_deck(random_values: Vec<f64>) -> napi::Result<String> {
    let deck = tlmn_shuffle_deck_with_samples(tlmn_create_deck_inner(), &random_values);
    serde_json::to_string(&sam_cards_to_value(&deck))
        .map_err(|error| napi::Error::from_reason(format!("serialize Rust Tiến Lên shuffled deck failed: {error}")))
}

#[napi]
pub fn tlmn_deal_cards(player_ids: Vec<String>, random_values: Vec<f64>) -> napi::Result<String> {
    let result = tlmn_deal_cards_inner(&player_ids, &random_values)
        .map_err(napi::Error::from_reason)?;
    serde_json::to_string(&result)
        .map_err(|error| napi::Error::from_reason(format!("serialize Rust Tiến Lên deal result failed: {error}")))
}

#[napi]
pub fn tlmn_create_deck() -> Vec<SamCard> { tlmn_create_deck_inner() }

#[napi]
pub fn tlmn_normalize_text(value: String) -> String { tlmn_normalize_text_inner(&value) }

#[napi]
pub fn tlmn_card_code(card: SamCard) -> String { tlmn_card_code_inner(&card) }

#[napi]
pub fn tlmn_parse_card_code(value: String) -> Option<SamCard> { tlmn_parse_card_code_inner(&value) }

#[napi]
pub fn tlmn_compare_cards(left: SamCard, right: SamCard) -> f64 {
    tlmn_compare_cards_inner(&left, &right)
}

#[napi]
pub fn tlmn_sort_hand(cards: Vec<SamCard>) -> Vec<SamCard> { tlmn_sort_hand_inner(cards) }

#[napi]
pub fn tlmn_parse_rank(value: String) -> Option<u32> { tlmn_parse_rank_inner(&value) }

#[napi]
pub fn tlmn_parse_rank_sequence(value: String) -> Vec<u32> { tlmn_parse_rank_sequence_inner(&value) }

#[napi]
pub fn tlmn_parse_play_text(hand: Vec<SamCard>, input: String) -> napi::Result<String> {
    let parsed = tlmn_parser::parse_play_text(&hand, &input);
    serde_json::to_string(&parsed)
        .map_err(|error| napi::Error::from_reason(format!("serialize Rust Tiến Lên parsed play failed: {error}")))
}

#[napi]
pub fn tlmn_analyze_combo(cards: Vec<SamCard>) -> Option<SamCombo> { tlmn_analyze_combo_inner(cards) }

#[napi]
pub fn tlmn_can_beat(candidate: Option<SamCombo>, current: Option<SamCombo>) -> bool {
    tlmn_can_beat_inner(candidate.as_ref(), current.as_ref())
}

#[napi]
pub fn tlmn_validate_play(
    hand: Vec<SamCard>,
    input_cards: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    must_contain_three_of_spades: bool,
) -> SamValidationResult {
    tlmn_validate_play_inner(hand, input_cards, current_combo, must_contain_three_of_spades)
}

#[napi(object)]
pub struct TlmnAiMove {
    pub cards: Vec<SamCard>,
    pub input: String,
    pub combo: SamCombo,
    pub score: f64,
}

fn tlmn_ai_combo_priority(combo_type: &str) -> f64 {
    match combo_type {
        "pairRun" => 90.0,
        "straight" => 75.0,
        "fourKind" => 70.0,
        "triple" => 45.0,
        "pair" => 30.0,
        "single" => 10.0,
        _ => 0.0,
    }
}

#[napi]
pub fn tlmn_choose_ai_move(
    hand: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    passed: bool,
    quick: bool,
) -> Option<TlmnAiMove> {
    if hand.is_empty() || hand.len() > 13 {
        return None;
    }
    let limit = 1_usize.checked_shl(hand.len() as u32)?;
    let mut best: Option<TlmnAiMove> = None;
    let mut best_score = if quick { f64::NEG_INFINITY } else { f64::INFINITY };

    // A maximum 13-card hand has 8,191 non-empty subsets. Rust validates and
    // scores all candidates in one native call, avoiding thousands of JS↔N-API calls.
    for mask in 1..limit {
        let cards: Vec<SamCard> = hand.iter().enumerate()
            .filter_map(|(index, card)| {
                if mask & (1_usize << index) != 0 { Some(card.clone()) } else { None }
            })
            .collect();

        let validation = tlmn_validate_play_inner(
            hand.clone(),
            cards,
            current_combo.clone(),
            false,
        );
        if !validation.ok {
            continue;
        }
        let Some(combo) = validation.combo else { continue; };
        if passed && !(combo.combo_type == "pairRun" && combo.length >= 4) {
            continue;
        }

        let card_count = combo.cards.len() as f64;
        let score = if quick {
            card_count * 1_000.0
                + tlmn_ai_combo_priority(&combo.combo_type) * 10.0
                - combo.main_rank * 2.0
                - f64::from(combo.high_suit)
        } else {
            let lead_penalty = if current_combo.is_some() {
                0.0
            } else if combo.cards.len() == 1 {
                0.0
            } else {
                card_count * 100.0
            };
            lead_penalty
                + card_count * 10.0
                + combo.main_rank * 3.0
                + f64::from(combo.high_suit)
        };

        let is_better = if quick { score > best_score } else { score < best_score };
        if !is_better {
            continue;
        }

        let input = combo.cards.iter()
            .map(tlmn_card_code_inner)
            .collect::<Vec<_>>()
            .join(" ");
        best_score = score;
        best = Some(TlmnAiMove {
            cards: combo.cards.clone(),
            input,
            combo,
            score,
        });
    }
    best
}

#[napi]
pub fn tlmn_remove_cards(hand: Vec<SamCard>, played_cards: Vec<SamCard>) -> Vec<SamCard> {
    let removed: std::collections::HashSet<String> = played_cards.into_iter().map(|card| card.id).collect();
    hand.into_iter().filter(|card| !removed.contains(&card.id)).collect()
}

#[napi]
pub fn tlmn_detect_white_hand(hand: Vec<SamCard>) -> Option<String> { tlmn_detect_white_hand_inner(hand) }

#[napi]
pub fn tlmn_white_hand_high_card(hand: Vec<SamCard>, kind: String) -> Option<SamCard> {
    tlmn_white_hand_high_card_inner(hand, &kind)
}

#[napi]
pub fn tlmn_white_hand_compare_cards(hand: Vec<SamCard>, kind: String) -> Vec<SamCard> {
    tlmn_white_hand_high_card_inner(hand, &kind).into_iter().collect()
}

#[napi]
pub fn tlmn_compare_white_hands(hand_a: Vec<SamCard>, type_a: String, hand_b: Vec<SamCard>, type_b: String) -> f64 {
    tlmn_compare_white_hands_inner(hand_a, &type_a, hand_b, &type_b)
}

#[napi]
pub fn tlmn_rank_label(rank: f64) -> String { tlmn_rank_label_inner(rank) }

#[napi]
pub fn tlmn_card_label(card: SamCard) -> String { tlmn_card_label_inner(&card) }

#[napi]
pub fn tlmn_format_cards(cards: Vec<SamCard>) -> String {
    tlmn_sort_hand_inner(cards).iter().map(tlmn_card_label_inner).collect::<Vec<_>>().join("  ")
}

#[cfg(test)]
mod tlmn_tests {
    use super::*;

    fn card(rank: f64, suit: &str) -> SamCard {
        SamCard { rank, suit: suit.to_string(), id: format!("{}{}", rank as u32, suit) }
    }

    #[test]
    fn creates_a_deck_and_parses_aliases() {
        let deck = tlmn_create_deck_inner();
        assert_eq!(deck.len(), 52);
        assert_eq!(tlmn_parse_card_code_inner("10dt").unwrap().id, "10ch");
        assert_eq!(tlmn_parse_card_code_inner("At").unwrap().id, "14ch");
        assert_eq!(tlmn_normalize_text_inner("  ĐIỆN THOẠI! "), "dien thoai!");
    }

    #[test]
    fn parses_rank_sequences_and_compares_high_card_suits() {
        assert_eq!(tlmn_parse_rank_inner("j"), Some(11));
        assert_eq!(tlmn_parse_rank_sequence_inner("10JQKA"), vec![10, 11, 12, 13, 14]);
        assert!(tlmn_parse_rank_sequence_inner("345x").is_empty());
        assert!(tlmn_parse_rank_sequence_inner("2 3 4").iter().eq([15, 3, 4].iter()));

        let low = card(9.0, "b");
        let high = card(9.0, "c");
        assert!(tlmn_compare_cards_inner(&high, &low) > 0.0);
    }

    #[test]
    fn analyzes_pair_runs_and_gamevh_chop_rules() {
        let three_pairs: Vec<SamCard> = (3..=5).flat_map(|rank| vec![card(rank as f64, "b"), card(rank as f64, "c")]).collect();
        let four_pairs: Vec<SamCard> = (4..=7).flat_map(|rank| vec![card(rank as f64, "b"), card(rank as f64, "c")]).collect();
        let pair_run_3 = tlmn_analyze_combo_inner(three_pairs).unwrap();
        let pair_run_4 = tlmn_analyze_combo_inner(four_pairs).unwrap();
        let two = tlmn_analyze_combo_inner(vec![card(15.0, "b")]).unwrap();
        assert_eq!(pair_run_3.combo_type, "pairRun");
        assert_eq!(pair_run_3.length, 3);
        assert!(tlmn_can_beat_inner(Some(&pair_run_3), Some(&two)));
        assert_eq!(pair_run_4.length, 4);
        assert!(tlmn_can_beat_inner(Some(&pair_run_4), Some(&two)));
    }

    #[test]
    fn white_hand_detector_prioritizes_dragon_and_pair_runs() {
        let dragon: Vec<SamCard> = (3..=14).map(|rank| card(rank as f64, "b")).chain(vec![card(15.0, "c")]).collect();
        assert_eq!(tlmn_detect_white_hand_inner(dragon.clone()), Some("dragonStraight".to_string()));
        let high = tlmn_white_hand_high_card_inner(dragon, "dragonStraight").unwrap();
        assert_eq!(high.rank, 14.0);

        let six_pair_run: Vec<SamCard> = (3..=8).flat_map(|rank| vec![card(rank as f64, "b"), card(rank as f64, "c")])
            .chain(vec![card(9.0, "b")]).collect();
        assert_eq!(tlmn_detect_white_hand_inner(six_pair_run), Some("sixPairRun".to_string()));
    }
}


// Nối Từ room state machine. The N-API boundary receives a compact JSON
// snapshot so the existing JavaScript Map/Set API remains backward compatible.
fn noitu_session_string(value: &Value, key: &str, default: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
}

fn noitu_session_players(session: &Value) -> Vec<Value> {
    session.get("players")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn noitu_find_player(players: &[Value], uid: &str) -> Option<usize> {
    players.iter().position(|player| {
        player.get("uid").and_then(Value::as_str) == Some(uid)
    })
}

fn noitu_player(uid: &str, name: &str, points: u64) -> Value {
    json!({ "uid": uid, "name": name, "points": points })
}

fn noitu_phrase_value(phrase: &ParsedNoituPhrase) -> Value {
    json!({
        "display": phrase.display,
        "normalized": phrase.normalized,
        "first": phrase.first,
        "last": phrase.last,
        "syllables": phrase.syllables
    })
}

fn noitu_session_error(session: Value, code: &str) -> Value {
    json!({
        "session": session,
        "result": { "ok": false, "code": code }
    })
}

fn noitu_rotate_turn(session: &mut Value) -> Option<Value> {
    let players = noitu_session_players(session);
    if players.is_empty() {
        session["turnUid"] = Value::Null;
        return None;
    }

    let current_uid = session.get("turnUid").and_then(Value::as_str).unwrap_or("");
    let current_index = noitu_find_player(&players, current_uid);
    let next_index = current_index.map(|index| (index + 1) % players.len()).unwrap_or(0);
    let next = players[next_index].clone();
    session["turnUid"] = next.get("uid").cloned().unwrap_or(Value::Null);
    Some(next)
}

fn noitu_find_successor(
    previous_players: &[Value],
    removed_index: usize,
    remaining_players: &[Value]
) -> Option<Value> {
    previous_players
        .iter()
        .skip(removed_index + 1)
        .find(|candidate| {
            candidate.get("uid")
                .and_then(Value::as_str)
                .is_some_and(|uid| noitu_find_player(remaining_players, uid).is_some())
        })
        .cloned()
        .or_else(|| remaining_players.first().cloned())
}


const NOITU_START_PHRASES: [&str; 15] = [
    "học sinh", "bông hoa", "bầu trời", "máy tính", "mặt trời",
    "đường phố", "trường học", "sách vở", "bóng đá", "điện thoại",
    "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học",
];

fn noitu_select_start_phrase(payload: &Value) -> Result<String, String> {
    if let Some(phrase) = payload
        .get("startPhrase")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|phrase| !phrase.is_empty())
    {
        return Ok(phrase.to_string());
    }

    if let Some(sample) = payload.get("randomValue").and_then(Value::as_f64) {
        if sample.is_finite() {
            let normalized = sample.clamp(0.0, 1.0 - f64::EPSILON);
            let index = (normalized * NOITU_START_PHRASES.len() as f64).floor() as usize;
            return Ok(NOITU_START_PHRASES[index].to_string());
        }
    }

    // Rejection sampling avoids modulo bias while keeping phrase selection in Rust.
    let phrase_count = NOITU_START_PHRASES.len() as u32;
    let accepted_limit = u32::MAX - (u32::MAX % phrase_count);
    loop {
        let mut bytes = [0_u8; 4];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("không thể chọn cụm từ Nối Từ ngẫu nhiên: {error}"))?;
        let sample = u32::from_ne_bytes(bytes);
        if sample < accepted_limit {
            let index = (sample % phrase_count) as usize;
            return Ok(NOITU_START_PHRASES[index].to_string());
        }
    }
}

pub(crate) fn noitu_session_operation_inner(operation: &str, payload: Value) -> Result<Value, String> {
    if operation == "create" {
        let start_phrase = noitu_select_start_phrase(&payload)?;
        let phrase = parse_phrase_inner(&start_phrase)
            .ok_or_else(|| "invalid Nối Từ starter phrase".to_string())?;
        let uid = noitu_session_string(&payload, "ownerId", "");
        let name = noitu_session_string(&payload, "ownerName", "Player");
        let thread_id = noitu_session_string(&payload, "threadId", "");
        let now = payload.get("now").cloned().unwrap_or_else(|| json!(0));
        let phrase_value = noitu_phrase_value(&phrase);
        let session = json!({
            "threadId": thread_id,
            "ownerId": uid,
            "ownerName": name,
            "players": [noitu_player(&uid, &name, 0)],
            "turnUid": uid,
            "currentPhrase": phrase_value,
            "used": [phrase.normalized],
            "history": [phrase.display],
            "moves": 0,
            "startedAt": now,
            "lastMoveAt": now,
            "status": "active"
        });
        return Ok(json!({ "session": session }));
    }

    let mut session = payload.get("session").cloned().unwrap_or(Value::Null);
    if !session.is_object()
        || session.get("status").and_then(Value::as_str) != Some("active")
    {
        return Ok(noitu_session_error(session, "NO_GAME"));
    }

    let uid = noitu_session_string(&payload, "uid", "");
    let mut players = noitu_session_players(&session);
    let player_index = noitu_find_player(&players, &uid);

    match operation {
        "join" => {
            if player_index.is_some() {
                return Ok(noitu_session_error(session, "ALREADY_JOINED"));
            }
            let name = noitu_session_string(&payload, "name", "Player");
            let player = noitu_player(&uid, &name, 0);
            players.push(player.clone());
            session["players"] = Value::Array(players.clone());
            Ok(json!({
                "session": session,
                "result": { "ok": true, "count": players.len(), "player": player }
            }))
        }
        "leave" => {
            let Some(index) = player_index else {
                return Ok(noitu_session_error(session, "NOT_JOINED"));
            };
            let previous_players = players.clone();
            let removed_player = players.remove(index);
            let successor = noitu_find_successor(&previous_players, index, &players);

            if session.get("ownerId").and_then(Value::as_str) == Some(uid.as_str()) {
                if let Some(next_owner) = successor.as_ref() {
                    session["ownerId"] = next_owner.get("uid").cloned().unwrap_or(Value::Null);
                    session["ownerName"] = next_owner.get("name").cloned().unwrap_or_else(|| json!(""));
                } else {
                    session["ownerId"] = Value::Null;
                    session["ownerName"] = json!("");
                }
            }

            if session.get("turnUid").and_then(Value::as_str) == Some(uid.as_str()) {
                session["turnUid"] = successor.as_ref()
                    .and_then(|player| player.get("uid").cloned())
                    .unwrap_or(Value::Null);
            }

            session["players"] = Value::Array(players.clone());
            let turn_uid = session.get("turnUid").and_then(Value::as_str);
            let next_player = turn_uid
                .and_then(|current| noitu_find_player(&players, current))
                .map(|index| players[index].clone())
                .unwrap_or(Value::Null);

            Ok(json!({
                "session": session,
                "result": {
                    "ok": true,
                    "empty": players.is_empty(),
                    "player": removed_player,
                    "nextPlayer": next_player
                }
            }))
        }
        "play" => {
            let Some(index) = player_index else {
                return Ok(noitu_session_error(session, "NOT_JOINED"));
            };
            let current_uid = session.get("turnUid").and_then(Value::as_str);
            if current_uid != Some(uid.as_str()) {
                return Ok(json!({
                    "session": session,
                    "result": {
                        "ok": false,
                        "code": "NOT_TURN",
                        "currentUid": session.get("turnUid").cloned().unwrap_or(Value::Null)
                    }
                }));
            }

            let value = noitu_session_string(&payload, "value", "");
            let Some(phrase) = parse_phrase_inner(&value) else {
                return Ok(noitu_session_error(session, "INVALID_PHRASE"));
            };
            let expected = session.get("currentPhrase")
                .and_then(|current| current.get("last"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if phrase.first != expected {
                return Ok(json!({
                    "session": session,
                    "result": { "ok": false, "code": "WRONG_LINK", "expected": expected }
                }));
            }

            let normalized = Value::String(phrase.normalized.clone());
            let mut used = session.get("used")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if used.contains(&normalized) {
                return Ok(noitu_session_error(session, "DUPLICATE"));
            }

            let points = players[index]
                .get("points")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .saturating_add(1);
            players[index]["points"] = json!(points);
            session["players"] = Value::Array(players);
            session["currentPhrase"] = noitu_phrase_value(&phrase);
            used.push(normalized);
            session["used"] = Value::Array(used);

            let mut history = session.get("history")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            history.push(json!(phrase.display));
            if history.len() > 100 {
                history.remove(0);
            }
            session["history"] = Value::Array(history);

            let moves = session.get("moves")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .saturating_add(1);
            session["moves"] = json!(moves);
            session["lastMoveAt"] = payload.get("now").cloned()
                .unwrap_or_else(|| session.get("lastMoveAt").cloned().unwrap_or_else(|| json!(0)));

            let next_player = noitu_rotate_turn(&mut session).unwrap_or(Value::Null);
            Ok(json!({
                "session": session,
                "result": {
                    "ok": true,
                    "phrase": noitu_phrase_value(&phrase),
                    "points": points,
                    "moves": moves,
                    "nextPlayer": next_player
                }
            }))
        }
        "pass" => {
            if player_index.is_none() {
                return Ok(noitu_session_error(session, "NOT_JOINED"));
            }
            if session.get("turnUid").and_then(Value::as_str) != Some(uid.as_str()) {
                return Ok(json!({
                    "session": session,
                    "result": {
                        "ok": false,
                        "code": "NOT_TURN",
                        "currentUid": session.get("turnUid").cloned().unwrap_or(Value::Null)
                    }
                }));
            }
            let next_player = noitu_rotate_turn(&mut session).unwrap_or(Value::Null);
            Ok(json!({
                "session": session,
                "result": { "ok": true, "nextPlayer": next_player }
            }))
        }
        _ => Err(format!("unknown Nối Từ session operation: {operation}"))
    }
}

#[napi]
pub fn noitu_session_operation(operation: String, payload: String) -> napi::Result<String> {
    let value = serde_json::from_str::<Value>(&payload)
        .map_err(|error| napi::Error::from_reason(format!("invalid Nối Từ payload: {error}")))?;
    let result = noitu_session_operation_inner(&operation, value)
        .map_err(napi::Error::from_reason)?;
    serde_json::to_string(&result)
        .map_err(|error| napi::Error::from_reason(format!("serialize Nối Từ result failed: {error}")))
}

#[cfg(test)]
mod noitu_session_tests {
    use super::*;

    fn create_test_session() -> Value {
        noitu_session_operation_inner("create", json!({
            "threadId": "group-1",
            "ownerId": "user-1",
            "ownerName": "A",
            "startPhrase": "học sinh",
            "now": 100
        }))
        .expect("session creation should succeed")["session"].clone()
    }

    #[test]
    fn starter_phrase_selection_is_owned_by_rust_and_supports_deterministic_injection() {
        assert_eq!(noitu_select_start_phrase(&json!({ "randomValue": 0.0 })).unwrap(), "học sinh");
        assert_eq!(noitu_select_start_phrase(&json!({ "randomValue": 1.0 })).unwrap(), "bàn học");
        assert_eq!(
            noitu_select_start_phrase(&json!({ "startPhrase": "  cụm từ thử  " })).unwrap(),
            "cụm từ thử"
        );

        let generated = noitu_select_start_phrase(&json!({})).unwrap();
        assert!(NOITU_START_PHRASES.contains(&generated.as_str()));
        assert!(parse_phrase_inner(&generated).is_some());
    }


    #[test]
    fn creates_session_and_rotates_turns_after_valid_moves() {
        let session = create_test_session();
        let joined = noitu_session_operation_inner("join", json!({
            "session": session, "uid": "user-2", "name": "B"
        })).unwrap();
        let session = joined["session"].clone();
        assert_eq!(joined["result"]["ok"], true);
        assert_eq!(joined["result"]["count"], 2);

        let first = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-1", "value": "sinh viên", "now": 101
        })).unwrap();
        let session = first["session"].clone();
        assert_eq!(first["result"]["ok"], true);
        assert_eq!(first["result"]["nextPlayer"]["uid"], "user-2");
        assert_eq!(session["moves"], 1);
        assert_eq!(session["players"][0]["points"], 1);

        let second = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-2", "value": "viên chức", "now": 102
        })).unwrap();
        assert_eq!(second["result"]["ok"], true);
        assert_eq!(second["result"]["nextPlayer"]["uid"], "user-1");
        assert_eq!(second["session"]["moves"], 2);
        assert_eq!(second["session"]["currentPhrase"]["normalized"], "vien chuc");
    }

    #[test]
    fn rejects_wrong_turn_invalid_link_and_duplicate_phrases() {
        let session = create_test_session();
        let joined = noitu_session_operation_inner("join", json!({
            "session": session, "uid": "user-2", "name": "B"
        })).unwrap();
        let session = joined["session"].clone();

        let wrong_turn = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-2", "value": "sinh viên", "now": 101
        })).unwrap();
        assert_eq!(wrong_turn["result"]["code"], "NOT_TURN");

        let wrong_link = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-1", "value": "bàn ghế", "now": 101
        })).unwrap();
        assert_eq!(wrong_link["result"]["code"], "WRONG_LINK");

        let invalid = noitu_session_operation_inner("play", json!({
            "session": session, "uid": "user-1", "value": "sinh", "now": 101
        })).unwrap();
        assert_eq!(invalid["result"]["code"], "INVALID_PHRASE");

        let mut duplicate_session = session;
        duplicate_session["used"] = json!(["hoc sinh", "sinh vien"]);
        let duplicate = noitu_session_operation_inner("play", json!({
            "session": duplicate_session, "uid": "user-1", "value": "sinh viên", "now": 101
        })).unwrap();
        assert_eq!(duplicate["result"]["code"], "DUPLICATE");
    }

    #[test]
    fn leaving_owner_hands_ownership_and_turn_to_next_remaining_player() {
        let session = create_test_session();
        let joined_2 = noitu_session_operation_inner("join", json!({
            "session": session, "uid": "user-2", "name": "B"
        })).unwrap();
        let joined_3 = noitu_session_operation_inner("join", json!({
            "session": joined_2["session"], "uid": "user-3", "name": "C"
        })).unwrap();

        let left = noitu_session_operation_inner("leave", json!({
            "session": joined_3["session"], "uid": "user-1"
        })).unwrap();
        assert_eq!(left["result"]["ok"], true);
        assert_eq!(left["session"]["ownerId"], "user-2");
        assert_eq!(left["session"]["ownerName"], "B");
        assert_eq!(left["session"]["turnUid"], "user-2");

        let passed = noitu_session_operation_inner("pass", json!({
            "session": left["session"], "uid": "user-2"
        })).unwrap();
        assert_eq!(passed["result"]["nextPlayer"]["uid"], "user-3");
        assert_eq!(passed["session"]["turnUid"], "user-3");
    }
}


#[napi]
pub struct NativeNoituRoomManager {
    state: Mutex<NoituRoomStore>,
}

#[napi]
impl NativeNoituRoomManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(NoituRoomStore::default()),
        }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Nối Từ room payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input)
            .map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Nối Từ room result failed: {error}")))
    }
}


#[napi]
pub struct NativeCaroServiceManager {
    state: Mutex<CaroServiceStore>,
}

#[napi]
impl NativeCaroServiceManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(CaroServiceStore::default()),
        }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Caro service payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input)
            .map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Caro service result failed: {error}")))
    }
}


#[napi]
pub struct NativeNoituServiceManager {
    state: Mutex<NoituServiceStore>,
}

#[napi]
impl NativeNoituServiceManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(NoituServiceStore::default()),
        }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Nối Từ service payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input)
            .map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Nối Từ service result failed: {error}")))
    }
}

#[napi]
pub struct NativeNoituQuickServiceManager {
    state: Mutex<NoituQuickServiceStore>,
}

#[napi]
impl NativeNoituQuickServiceManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(NoituQuickServiceStore::default()),
        }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Nối Từ Tốc Độ payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input)
            .map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Nối Từ Tốc Độ result failed: {error}")))
    }
}

#[napi]
pub fn sam_calculate_settlement(room_json: String, now: f64) -> napi::Result<String> {
    let room = serde_json::from_str::<Value>(&room_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid Sâm settlement room: {error}")))?;
    let output = sam_settlement::calculate_settlement(&room, now as i64);
    serde_json::to_string(&output)
        .map_err(|error| napi::Error::from_reason(format!("serialize Sâm settlement failed: {error}")))
}

#[napi]
pub fn sam_finish_room(room_json: String, winner_uid: String, reason: String, now: f64) -> napi::Result<String> {
    let room = serde_json::from_str::<Value>(&room_json)
        .map_err(|error| napi::Error::from_reason(format!("invalid Sâm finish room: {error}")))?;
    let output = sam_settlement::finish_room(&room, &winner_uid, &reason, now as i64);
    serde_json::to_string(&output)
        .map_err(|error| napi::Error::from_reason(format!("serialize Sâm finish result failed: {error}")))
}

#[napi]
pub struct NativeSamServiceManager {
    state: Mutex<SamServiceStore>,
}

#[napi]
impl NativeSamServiceManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SamServiceStore::default()),
        }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Sâm service payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input)
            .map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Sâm service result failed: {error}")))
    }
}

#[cfg(test)]
mod sam_play_text_tests {
    use super::*;

    fn card(rank: f64, suit: &str) -> SamCard {
        SamCard { rank, suit: suit.to_string(), id: format!("{}{}", rank as u32, suit) }
    }

    fn hand() -> Vec<SamCard> {
        vec![
            card(3.0, "b"), card(4.0, "b"), card(5.0, "b"), card(6.0, "b"),
            card(7.0, "ch"), card(7.0, "r"), card(9.0, "b"),
            card(9.0, "c"), card(9.0, "r"),
            card(12.0, "b"), card(12.0, "r"), card(12.0, "c"), card(12.0, "ch")
        ]
    }

    #[test]
    fn parses_rank_groups_and_vietnamese_command_aliases() {
        let cards = hand();
        assert_eq!(sam_parse_play_text_inner(&cards, "doi 7")["cards"].as_array().unwrap().len(), 2);
        assert_eq!(sam_parse_play_text_inner(&cards, "samco 9")["cards"].as_array().unwrap().len(), 3);
        assert_eq!(sam_parse_play_text_inner(&cards, "sam co 9")["cards"].as_array().unwrap().len(), 3);
        assert_eq!(sam_parse_play_text_inner(&cards, "tuquy Q")["cards"].as_array().unwrap().len(), 4);
        assert_eq!(sam_parse_play_text_inner(&cards, "pair 7")["ok"], true);
    }

    #[test]
    fn parses_straights_selection_and_multiple_card_codes() {
        let cards = hand();
        assert_eq!(sam_parse_play_text_inner(&cards, "sanh 3456")["cards"].as_array().unwrap().len(), 4);
        assert_eq!(sam_parse_play_text_inner(&cards, "straight 3-4-5-6")["ok"], true);
        assert_eq!(sam_parse_play_text_inner(&cards, "chon 1,2")["cards"].as_array().unwrap().len(), 2);
        assert_eq!(sam_parse_play_text_inner(&cards, "vi tri 1;2")["ok"], true);
        assert_eq!(sam_parse_play_text_inner(&cards, "3b,4b")["cards"].as_array().unwrap().len(), 2);
        assert_eq!(sam_parse_play_text_inner(&cards, "danh 3b + 4b")["ok"], true);
    }

    #[test]
    fn returns_compatible_codes_for_invalid_sam_inputs() {
        let cards = hand();
        assert_eq!(sam_parse_play_text_inner(&cards, "")["code"], "EMPTY_PLAY");
        assert_eq!(sam_parse_play_text_inner(&cards, "chon 1,1")["code"], "INVALID_SELECTION");
        assert_eq!(sam_parse_play_text_inner(&cards, "sanh 3458")["code"], "INVALID_STRAIGHT");
        assert_eq!(sam_parse_play_text_inner(&cards, "3b,3b")["code"], "DUPLICATE_CARD");
        assert_eq!(sam_parse_play_text_inner(&cards, "8b")["code"], "CARD_NOT_IN_HAND");
        assert_eq!(sam_parse_play_text_inner(&cards, "unknown")["code"], "UNRECOGNIZED_PLAY");
    }

    #[test]
    fn accepts_high_card_rank_and_club_aliases() {
        let cards = vec![card(10.0, "ch"), card(11.0, "ch"), card(12.0, "ch")];
        let result = sam_parse_play_text_inner(&cards, "10t");
        assert_eq!(result["ok"], true);
        assert_eq!(result["cards"][0]["id"], "10ch");
    }
}

#[cfg(test)]
mod sam_deal_tests {
    use super::*;

    #[test]
    fn shuffle_is_deterministic_for_the_same_random_samples() {
        let samples = vec![0.42; 51];
        let first = sam_shuffle_deck_with_samples(sam_create_deck(), &samples);
        let second = sam_shuffle_deck_with_samples(sam_create_deck(), &samples);
        assert_eq!(first.iter().map(|card| card.id.clone()).collect::<Vec<_>>(),
            second.iter().map(|card| card.id.clone()).collect::<Vec<_>>());
        assert_eq!(first.len(), 52);
        assert_eq!(first.iter().map(|card| card.id.as_str()).collect::<std::collections::HashSet<_>>().len(), 52);
    }

    #[test]
    fn deals_ten_sorted_cards_per_player_and_returns_remaining_deck() {
        for player_count in 2..=4 {
            let ids: Vec<String> = (0..player_count).map(|index| format!("p{index}")).collect();
            let result = sam_deal_cards_inner(&ids, &vec![0.42; 52]).unwrap();
            assert_eq!(result["hands"].as_object().unwrap().len(), player_count);
            for uid in &ids {
                let hand = result["hands"][uid].as_array().unwrap();
                assert_eq!(hand.len(), 10);
                for pair in hand.windows(2) {
                    let left = &pair[0];
                    let right = &pair[1];
                    assert!(left["rank"].as_f64().unwrap() < right["rank"].as_f64().unwrap()
                        || (left["rank"] == right["rank"] && sam_suit_weight(left["suit"].as_str().unwrap()) <= sam_suit_weight(right["suit"].as_str().unwrap())));
                }
            }
            assert_eq!(result["remainingDeck"].as_array().unwrap().len(), 52 - player_count * 10);
            assert!(ids.contains(&result["firstPlayerId"].as_str().unwrap().to_string()));
        }
    }

    #[test]
    fn rejects_duplicate_or_unsupported_player_counts() {
        assert!(sam_deal_cards_inner(&["p1".to_string()], &vec![0.5; 52]).is_err());
        assert!(sam_deal_cards_inner(&["p1".to_string(), "p1".to_string()], &vec![0.5; 52]).is_err());
        let ids: Vec<String> = (0..5).map(|index| format!("p{index}")).collect();
        assert!(sam_deal_cards_inner(&ids, &vec![0.5; 52]).is_err());
    }
}

#[napi]
pub struct NativeTlmnServiceManager {
    state: Mutex<TlmnServiceStore>,
}

#[napi]
impl NativeTlmnServiceManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(TlmnServiceStore::default()),
        }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Tiến Lên service payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input)
            .map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Tiến Lên service result failed: {error}")))
    }
}

#[napi]
pub struct NativeGhepchuServiceManager {
    state: Mutex<GhepchuServiceStore>,
}

#[napi]
impl NativeGhepchuServiceManager {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { state: Mutex::new(GhepchuServiceStore::default()) }
    }

    #[napi]
    pub fn execute(&self, operation: String, payload: String) -> napi::Result<String> {
        let input = serde_json::from_str::<Value>(&payload)
            .map_err(|error| napi::Error::from_reason(format!("invalid Ghép Chữ service payload: {error}")))?;
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let output = state.execute(&operation, input).map_err(napi::Error::from_reason)?;
        serde_json::to_string(&output)
            .map_err(|error| napi::Error::from_reason(format!("serialize Ghép Chữ service result failed: {error}")))
    }
}


#[cfg(test)]
mod tlmn_ai_move_tests {
    use super::*;

    fn thirteen_card_hand() -> Vec<SamCard> {
        let mut cards = Vec::with_capacity(13);
        for rank in 3..=6 {
            cards.push(SamCard { rank: rank as f64, suit: "b".into(), id: format!("{rank}b") });
            cards.push(SamCard { rank: rank as f64, suit: "c".into(), id: format!("{rank}c") });
        }
        for rank in [9_u32, 10_u32] {
            cards.push(SamCard { rank: rank as f64, suit: "b".into(), id: format!("{rank}b") });
            cards.push(SamCard { rank: rank as f64, suit: "c".into(), id: format!("{rank}c") });
        }
        cards.push(SamCard { rank: 15.0, suit: "b".into(), id: "15b".into() });
        cards
    }

    #[test]
    fn ordinary_ai_keeps_the_lowest_scoring_legal_lead() {
        let hand = thirteen_card_hand();
        let selected = tlmn_choose_ai_move(hand.clone(), None, false, false).unwrap();
        assert_eq!(selected.combo.combo_type, "single");
        assert_eq!(selected.input, "3b");
        assert_eq!(selected.cards.len(), 1);

        let validation = tlmn_validate_play_inner(hand, selected.cards.clone(), None, false);
        assert!(validation.ok);
    }

    #[test]
    fn quick_ai_sheds_the_most_cards_and_prefers_a_four_pair_run() {
        let hand = thirteen_card_hand();
        let selected = tlmn_choose_ai_move(hand, None, false, true).unwrap();
        assert_eq!(selected.combo.combo_type, "pairRun");
        assert_eq!(selected.combo.length, 4);
        assert_eq!(selected.cards.len(), 8);
        assert_eq!(selected.input.split_whitespace().count(), 8);
    }

    #[test]
    fn passed_player_can_only_receive_four_pair_run_or_better_suggestions() {
        let hand = thirteen_card_hand();
        let selected = tlmn_choose_ai_move(hand.clone(), None, true, false).unwrap();
        assert_eq!(selected.combo.combo_type, "pairRun");
        assert!(selected.combo.length >= 4);

        let no_run = vec![
            SamCard { rank: 3.0, suit: "b".into(), id: "3b".into() },
            SamCard { rank: 5.0, suit: "c".into(), id: "5c".into() },
            SamCard { rank: 7.0, suit: "r".into(), id: "7r".into() },
            SamCard { rank: 9.0, suit: "ch".into(), id: "9ch".into() },
        ];
        assert!(tlmn_choose_ai_move(no_run, None, true, false).is_none());
    }
}

