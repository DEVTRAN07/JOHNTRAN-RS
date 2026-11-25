#![recursion_limit = "256"]

use napi::Env;
use napi_derive::napi;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

mod noitu_engine;
mod caro_engine;
mod sam_engine;
mod tlmn_engine;
pub(crate) use noitu_engine::{normalize_phrase_inner, parse_phrase_inner};
pub(crate) use caro_engine::{check_winner_with_virtual_move, choose_ai_move_inner};
pub(crate) use sam_engine::*;
pub(crate) use tlmn_engine::*;
mod noitu_room;
use noitu_room::NoituRoomStore;
mod noitu_service;
use noitu_service::NoituServiceStore;
mod noitu_ranking;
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

#[napi(object)]
pub struct MoveEvaluation {
    pub won: bool,
    pub draw: bool,
}

#[napi]
pub fn caro_check_winner(board: Vec<Option<String>>, cell_index: u32, symbol: String) -> bool {
    caro_engine::check_winner_inner(&board, cell_index as usize, &symbol)
}

#[napi]
pub fn caro_evaluate_move(board: Vec<Option<String>>, cell_index: u32, symbol: String) -> MoveEvaluation {
    caro_engine::evaluate_move_inner(&board, cell_index as usize, &symbol)
}

#[napi]
pub fn caro_choose_ai_move(board: Vec<Option<String>>, ai_symbol: String) -> Option<u32> {
    caro_engine::choose_ai_move_inner(&board, &ai_symbol)
}
#[napi(object)]
pub struct ParsedNoituPhrase {
    pub display: String,
    pub normalized: String,
    pub first: String,
    pub last: String,
    pub syllables: Vec<String>,
}

#[napi]
pub fn noitu_normalize_syllable(value: String) -> String {
    noitu_engine::normalize_syllable_inner(&value)
}

#[napi]
pub fn noitu_normalize_phrase(value: String) -> String {
    noitu_engine::normalize_phrase_inner(&value)
}

#[napi]
pub fn noitu_parse_phrase(value: String) -> Option<ParsedNoituPhrase> {
    noitu_engine::parse_phrase_inner(&value)
}

#[napi]
pub fn noitu_ai_operation(operation: String, payload: Value) -> napi::Result<Value> {
    noitu_ai::execute(&operation, payload)
        .map_err(napi::Error::from_reason)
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

#[napi]
pub fn sam_parse_play_text(hand: Vec<SamCard>, input: String) -> napi::Result<String> {
    let parsed = sam_parse_play_text_inner(&hand, &input);
    serde_json::to_string(&parsed)
        .map_err(|error| napi::Error::from_reason(format!("serialize Sâm parsed play failed: {error}")))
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


#[napi]
pub fn sam_normalize_text(value: String) -> String {
    sam_normalize_text_inner(&value)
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

#[napi]
pub fn tlmn_choose_ai_move(
    hand: Vec<SamCard>,
    current_combo: Option<SamCombo>,
    passed: bool,
    quick: bool,
) -> Option<TlmnAiMove> {
    tlmn_engine::tlmn_choose_ai_move_inner(hand, current_combo, passed, quick)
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

// Backward-compatible internal entry point used by NoituServiceStore.
pub(crate) fn noitu_session_operation_inner(operation: &str, payload: Value) -> Result<Value, String> {
    noitu_engine::noitu_session_operation_inner(operation, payload)
}

#[napi]
pub fn noitu_session_operation(operation: String, payload: Value) -> napi::Result<Value> {
    noitu_session_operation_inner(&operation, payload)
        .map_err(napi::Error::from_reason)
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
    }
}

#[napi]
pub fn sam_calculate_settlement(room: Value, now: f64) -> napi::Result<Value> {
    Ok(sam_settlement::calculate_settlement(&room, now as i64))
}

#[napi]
pub fn sam_finish_room(room: Value, winner_uid: String, reason: String, now: f64) -> napi::Result<Value> {
    Ok(sam_settlement::finish_room(&room, &winner_uid, &reason, now as i64))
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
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
    pub fn execute(&self, operation: String, payload: Value) -> napi::Result<Value> {
        let mut state = self.state.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.execute(&operation, payload)
            .map_err(napi::Error::from_reason)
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

