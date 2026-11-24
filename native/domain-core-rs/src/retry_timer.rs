use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const HEAP_COMPACT_SLACK: usize = 64;

#[derive(Clone)]
struct RetryTimerEntry {
    deadline_at_ms: u64,
    generation: u64,
}

pub struct RetryTimerState {
    next_generation: u64,
    timers: HashMap<String, RetryTimerEntry>,
    deadlines: BinaryHeap<Reverse<(u64, u64, String)>>,
}

impl RetryTimerState {
    pub fn new() -> Self {
        Self {
            next_generation: 1,
            timers: HashMap::new(),
            deadlines: BinaryHeap::new(),
        }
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
            if self.is_current(*deadline, *generation, key) {
                break;
            }
            self.deadlines.pop();
        }
    }

    fn compact_if_needed(&mut self) {
        if self.timers.is_empty() {
            self.deadlines.clear();
            return;
        }
        let max_entries = self.timers.len()
            .saturating_mul(2)
            .saturating_add(HEAP_COMPACT_SLACK);
        if self.deadlines.len() <= max_entries {
            return;
        }
        self.deadlines = self.timers.iter()
            .map(|(key, entry)| Reverse((
                entry.deadline_at_ms, entry.generation, key.clone()
            )))
            .collect();
    }

    pub fn schedule(&mut self, key: String, deadline: u64) -> napi::Result<f64> {
        if key.trim().is_empty() {
            return Err(napi::Error::from_reason("retry timer key cannot be empty"));
        }
        if self.next_generation > MAX_SAFE_INTEGER {
            return Err(napi::Error::from_reason(
                "retry timer generation exhausted the JavaScript safe integer range",
            ));
        }
        let generation = self.next_generation;
        self.next_generation += 1;
        self.timers.insert(key.clone(), RetryTimerEntry {
            deadline_at_ms: deadline,
            generation,
        });
        self.deadlines.push(Reverse((deadline, generation, key)));
        self.compact_if_needed();
        Ok(generation as f64)
    }

    pub fn cancel(&mut self, key: &str) -> bool {
        let removed = self.timers.remove(key).is_some();
        if removed {
            self.compact_if_needed();
        }
        removed
    }

    pub fn next_delay(&mut self, now: u64) -> f64 {
        self.discard_stale_head();
        self.deadlines.peek()
            .map(|Reverse((deadline, _, _))| deadline.saturating_sub(now) as f64)
            .unwrap_or(-1.0)
    }

    pub fn take_due(&mut self, now: u64) -> Vec<Value> {
        let mut due = Vec::new();
        loop {
            self.discard_stale_head();
            let Some(Reverse((deadline, generation, key))) = self.deadlines.peek() else {
                break;
            };
            if *deadline > now {
                break;
            }

            let deadline = *deadline;
            let generation = *generation;
            let key = key.clone();
            self.deadlines.pop();
            if !self.is_current(deadline, generation, &key) {
                continue;
            }
            self.timers.remove(&key);
            due.push(json!({
                "key": key,
                "deadlineAt": deadline,
                "generation": generation,
            }));
        }
        self.compact_if_needed();
        due
    }

    pub fn len(&self) -> u32 {
        self.timers.len().min(u32::MAX as usize) as u32
    }

    pub fn queued_count(&self) -> u32 {
        self.deadlines.len().min(u32::MAX as usize) as u32
    }

    pub fn clear(&mut self) -> u32 {
        let removed = self.len();
        self.timers.clear();
        self.deadlines.clear();
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadlines_are_taken_only_when_due_and_in_deadline_order() {
        let mut timers = RetryTimerState::new();
        timers.schedule("later".to_string(), 1_500).unwrap();
        timers.schedule("first".to_string(), 1_100).unwrap();
        timers.schedule("second".to_string(), 1_100).unwrap();

        assert_eq!(timers.next_delay(1_000), 100.0);
        assert!(timers.take_due(1_099).is_empty());
        let due = timers.take_due(1_100);
        assert_eq!(due.len(), 2);
        assert_eq!(due[0]["key"], "first");
        assert_eq!(due[1]["key"], "second");
        assert_eq!(timers.next_delay(1_100), 400.0);

        let last = timers.take_due(1_500);
        assert_eq!(last.len(), 1);
        assert_eq!(last[0]["key"], "later");
        assert_eq!(timers.next_delay(1_500), -1.0);
        assert_eq!(timers.len(), 0);
    }

    #[test]
    fn reschedule_and_cancel_invalidate_old_heap_tickets() {
        let mut timers = RetryTimerState::new();
        let old = timers.schedule("job-7".to_string(), 1_000).unwrap();
        let latest = timers.schedule("job-7".to_string(), 2_000).unwrap();
        assert!(latest > old);
        assert!(timers.take_due(1_500).is_empty());
        assert!(timers.cancel("job-7"));
        assert!(!timers.cancel("job-7"));
        assert!(timers.take_due(3_000).is_empty());
        assert_eq!(timers.len(), 0);
    }

    #[test]
    fn stale_heap_entries_are_compacted_after_repeated_reschedules() {
        let mut timers = RetryTimerState::new();
        for index in 0..20_000 {
            timers.schedule("same-job".to_string(), 10_000 + index).unwrap();
        }
        assert_eq!(timers.len(), 1);
        assert!(timers.queued_count() <= 65);
        let due = timers.take_due(30_000);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0]["deadlineAt"], 29_999);
    }

    #[test]
    fn clear_removes_all_retry_deadlines_without_reusing_generations() {
        let mut timers = RetryTimerState::new();
        timers.schedule("a".to_string(), 10).unwrap();
        timers.schedule("b".to_string(), 20).unwrap();
        timers.schedule("a".to_string(), 30).unwrap();
        assert_eq!(timers.clear(), 2);
        assert_eq!(timers.len(), 0);
        assert_eq!(timers.queued_count(), 0);
        assert_eq!(timers.next_delay(0), -1.0);
        assert!(timers.schedule("a".to_string(), 40).unwrap() > 3.0);
    }
}
