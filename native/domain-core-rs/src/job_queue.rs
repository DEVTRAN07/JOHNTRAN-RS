use serde_json::{json, Map, Value};
use std::collections::HashMap;

// Persistent Rust scheduler for bounded job lanes. Node retains task callbacks,
// Promises, timers and workers; Rust owns admission, priority/FIFO ordering,
// lane/global counters and round-robin dispatch.
#[derive(Clone)]
struct NativeJobQueueEntry {
    id: String,
    priority: f64,
    order: u64,
}

struct NativeJobQueueLane {
    concurrency: usize,
    max_pending: usize,
    max_in_flight: usize,
    control_plane: bool,
    active: usize,
    pending: Vec<NativeJobQueueEntry>,
    retrying: Vec<NativeJobQueueEntry>,
}

pub(super) struct NativeJobQueueState {
    global_concurrency: usize,
    global_max_pending: usize,
    control_max_pending: usize,
    global_active: usize,
    control_active: usize,
    global_pending: usize,
    control_pending: usize,
    next_order: u64,
    round_robin_turn: u64,
    lane_order: Vec<String>,
    lanes: HashMap<String, NativeJobQueueLane>,
    lane_for_job: HashMap<String, String>,
    running_lane_for_job: HashMap<String, String>,
    entries_by_id: HashMap<String, NativeJobQueueEntry>,
}

fn job_queue_capacity(value: f64, fallback: usize) -> usize {
    if value.is_finite() && value > 0.0 {
        value.floor().min(1_000_000.0) as usize
    } else {
        fallback.max(1)
    }
}

pub(super) fn job_queue_mutation_json(accepted: Option<bool>, reason: &str, started: Vec<Value>) -> String {
    json!({ "accepted": accepted, "reason": reason, "started": started }).to_string()
}

impl NativeJobQueueState {
    pub(super) fn new(global_concurrency: f64, global_max_pending: f64, control_max_pending: f64) -> Self {
        Self {
            global_concurrency: job_queue_capacity(global_concurrency, 1),
            global_max_pending: job_queue_capacity(global_max_pending, 80),
            control_max_pending: job_queue_capacity(control_max_pending, 48),
            global_active: 0,
            control_active: 0,
            global_pending: 0,
            control_pending: 0,
            next_order: 0,
            round_robin_turn: 0,
            lane_order: Vec::new(),
            lanes: HashMap::new(),
            lane_for_job: HashMap::new(),
            running_lane_for_job: HashMap::new(),
            entries_by_id: HashMap::new(),
        }
    }

    pub(super) fn register_lane(
        &mut self, name: String, concurrency: f64, max_pending: f64,
        max_in_flight: f64, control_plane: bool,
    ) -> bool {
        if name.trim().is_empty() { return false; }
        if self.lanes.contains_key(&name) { return true; }
        self.lane_order.push(name.clone());
        self.lanes.insert(name, NativeJobQueueLane {
            concurrency: job_queue_capacity(concurrency, 1),
            max_pending: job_queue_capacity(max_pending, 20),
            max_in_flight: job_queue_capacity(max_in_flight, 21),
            control_plane,
            active: 0,
            pending: Vec::new(),
            retrying: Vec::new(),
        });
        true
    }

    fn insert_pending(lane: &mut NativeJobQueueLane, job: NativeJobQueueEntry) {
        let index = lane.pending.iter().position(|item| {
            item.priority < job.priority ||
            (item.priority == job.priority && item.order > job.order)
        });
        if let Some(index) = index { lane.pending.insert(index, job); }
        else { lane.pending.push(job); }
    }

    pub(super) fn drain_all(&mut self) -> Vec<Value> {
        let lane_count = self.lane_order.len();
        if lane_count == 0 { return Vec::new(); }
        let offset = (self.round_robin_turn as usize) % lane_count;
        self.round_robin_turn = self.round_robin_turn.wrapping_add(1);
        let order: Vec<String> = (0..lane_count)
            .map(|index| self.lane_order[(offset + index) % lane_count].clone())
            .collect();
        let mut started = Vec::<Value>::new();

        for name in order {
            loop {
                let control_plane = match self.lanes.get(&name) {
                    Some(lane) => {
                        if lane.pending.is_empty() || lane.active >= lane.concurrency ||
                            (!lane.control_plane && self.global_active >= self.global_concurrency) {
                            break;
                        }
                        lane.control_plane
                    }
                    None => break,
                };
                let job = match self.lanes.get_mut(&name) {
                    Some(lane) => {
                        let item = lane.pending.remove(0);
                        lane.active += 1;
                        item
                    }
                    None => break,
                };
                if control_plane {
                    self.control_pending = self.control_pending.saturating_sub(1);
                    self.control_active += 1;
                } else {
                    self.global_pending = self.global_pending.saturating_sub(1);
                    self.global_active += 1;
                }
                self.running_lane_for_job.insert(job.id.clone(), name.clone());
                started.push(json!({ "id": job.id, "lane": name }));
            }
        }
        started
    }

    pub(super) fn enqueue(&mut self, lane_name: &str, job_id: String, priority: f64) -> String {
        if self.lane_for_job.contains_key(&job_id) {
            return job_queue_mutation_json(Some(false), "duplicate-job-id", Vec::new());
        }
        let Some(lane) = self.lanes.get(lane_name) else {
            return job_queue_mutation_json(Some(false), "lane-not-registered", Vec::new());
        };
        let control_plane = lane.control_plane;
        let lane_pending = lane.pending.len() + lane.retrying.len();
        let lane_active = lane.active;
        let max_pending = lane.max_pending;
        let max_in_flight = lane.max_in_flight;
        let pending_count = if control_plane { self.control_pending } else { self.global_pending };
        let pending_limit = if control_plane { self.control_max_pending } else { self.global_max_pending };
        if pending_count >= pending_limit {
            return job_queue_mutation_json(Some(false), "global-pending-limit", Vec::new());
        }
        if lane_pending >= max_pending {
            return job_queue_mutation_json(Some(false), "lane-pending-limit", Vec::new());
        }
        if lane_active + lane_pending >= max_in_flight {
            return job_queue_mutation_json(Some(false), "lane-inflight-limit", Vec::new());
        }

        self.next_order = self.next_order.wrapping_add(1);
        let job = NativeJobQueueEntry {
            id: job_id.clone(),
            priority: if priority.is_finite() { priority } else { 0.0 },
            order: self.next_order,
        };
        self.entries_by_id.insert(job_id.clone(), job.clone());
        if let Some(lane) = self.lanes.get_mut(lane_name) {
            Self::insert_pending(lane, job);
        }
        self.lane_for_job.insert(job_id, lane_name.to_string());
        if control_plane { self.control_pending += 1; }
        else { self.global_pending += 1; }
        let started = self.drain_all();
        job_queue_mutation_json(Some(true), "", started)
    }

    pub(super) fn finish_job(&mut self, job_id: &str) -> String {
        let Some(lane_name) = self.running_lane_for_job.remove(job_id) else {
            return job_queue_mutation_json(None, "job-not-running", Vec::new());
        };
        let control_plane = if let Some(lane) = self.lanes.get_mut(&lane_name) {
            lane.active = lane.active.saturating_sub(1);
            lane.control_plane
        } else { false };
        if control_plane { self.control_active = self.control_active.saturating_sub(1); }
        else { self.global_active = self.global_active.saturating_sub(1); }
        self.lane_for_job.remove(job_id);
        self.entries_by_id.remove(job_id);
        let started = self.drain_all();
        job_queue_mutation_json(None, "", started)
    }

    pub(super) fn defer_retry(&mut self, job_id: &str) -> String {
        let Some(lane_name) = self.running_lane_for_job.get(job_id).cloned() else {
            return job_queue_mutation_json(None, "job-not-running", Vec::new());
        };
        let Some(job) = self.entries_by_id.get(job_id).cloned() else {
            // Validate the job before mutating the running counters/maps. A
            // damaged mirror must not silently release a slot and strand work.
            return job_queue_mutation_json(None, "job-entry-missing", Vec::new());
        };
        let Some(control_plane) = self.lanes.get(&lane_name).map(|lane| lane.control_plane) else {
            return job_queue_mutation_json(None, "job-lane-missing", Vec::new());
        };
        self.running_lane_for_job.remove(job_id);
        let control_plane = if let Some(lane) = self.lanes.get_mut(&lane_name) {
            lane.active = lane.active.saturating_sub(1);
            lane.control_plane
        } else { false };
        if control_plane { self.control_active = self.control_active.saturating_sub(1); }
        else { self.global_active = self.global_active.saturating_sub(1); }
        if let Some(lane) = self.lanes.get_mut(&lane_name) { lane.retrying.push(job); }
        if control_plane { self.control_pending += 1; }
        else { self.global_pending += 1; }
        let started = self.drain_all();
        job_queue_mutation_json(None, "", started)
    }

    pub(super) fn resume_retry(&mut self, job_id: &str) -> String {
        let Some(lane_name) = self.lane_for_job.get(job_id).cloned() else {
            return job_queue_mutation_json(None, "job-not-retrying", Vec::new());
        };
        let job = match self.lanes.get_mut(&lane_name) {
            Some(lane) => {
                let index = lane.retrying.iter().position(|item| item.id == job_id);
                index.map(|index| lane.retrying.remove(index))
            }
            None => None,
        };
        let Some(mut job) = job else {
            return job_queue_mutation_json(None, "job-not-retrying", Vec::new());
        };
        self.next_order = self.next_order.wrapping_add(1);
        job.order = self.next_order;
        self.entries_by_id.insert(job_id.to_string(), job.clone());
        if let Some(lane) = self.lanes.get_mut(&lane_name) { Self::insert_pending(lane, job); }
        let started = self.drain_all();
        job_queue_mutation_json(None, "", started)
    }

    pub(super) fn cancel_pending(&mut self, job_id: &str) -> String {
        let Some(lane_name) = self.lane_for_job.get(job_id).cloned() else {
            let reason = if self.running_lane_for_job.contains_key(job_id) {
                "job-running"
            } else {
                "job-not-pending"
            };
            return job_queue_mutation_json(Some(false), reason, Vec::new());
        };

        let Some(control_plane) = self.lanes.get(&lane_name).map(|lane| lane.control_plane) else {
            return job_queue_mutation_json(Some(false), "job-lane-missing", Vec::new());
        };

        let removed = if let Some(lane) = self.lanes.get_mut(&lane_name) {
            if let Some(index) = lane.pending.iter().position(|entry| entry.id == job_id) {
                lane.pending.remove(index);
                true
            } else if let Some(index) = lane.retrying.iter().position(|entry| entry.id == job_id) {
                lane.retrying.remove(index);
                true
            } else {
                false
            }
        } else {
            false
        };

        if !removed {
            let reason = if self.running_lane_for_job.contains_key(job_id) {
                "job-running"
            } else {
                "job-not-pending"
            };
            return job_queue_mutation_json(Some(false), reason, Vec::new());
        }

        if control_plane {
            self.control_pending = self.control_pending.saturating_sub(1);
        } else {
            self.global_pending = self.global_pending.saturating_sub(1);
        }
        self.lane_for_job.remove(job_id);
        self.entries_by_id.remove(job_id);

        let started = self.drain_all();
        job_queue_mutation_json(Some(true), "cancelled", started)
    }

    pub(super) fn stats_json(&self) -> String {
        let mut lanes = Map::new();
        for name in &self.lane_order {
            let Some(lane) = self.lanes.get(name) else { continue; };
            let pending_ids: Vec<Value> = lane.pending.iter().map(|job| json!(job.id)).collect();
            let retrying_ids: Vec<Value> = lane.retrying.iter().map(|job| json!(job.id)).collect();
            lanes.insert(name.clone(), json!({
                "active": lane.active,
                "pending": lane.pending.len() + lane.retrying.len(),
                "retrying": lane.retrying.len(),
                "concurrency": lane.concurrency,
                "maxPending": lane.max_pending,
                "maxInFlight": lane.max_in_flight,
                "controlPlane": lane.control_plane,
                "pendingIds": pending_ids,
                "retryingIds": retrying_ids
            }));
        }
        json!({
            "lanes": lanes,
            "global": {
                "active": self.global_active,
                "controlActive": self.control_active,
                "totalActive": self.global_active + self.control_active,
                "pending": self.global_pending + self.control_pending,
                "mediaPending": self.global_pending,
                "controlPending": self.control_pending,
                "concurrency": self.global_concurrency,
                "maxPending": self.global_max_pending,
                "controlMaxPending": self.control_max_pending
            }
        }).to_string()
    }

    pub(super) fn clear(&mut self) {
        self.global_active = 0; self.control_active = 0;
        self.global_pending = 0; self.control_pending = 0;
        self.running_lane_for_job.clear(); self.lane_for_job.clear(); self.entries_by_id.clear();
        for lane in self.lanes.values_mut() {
            lane.active = 0; lane.pending.clear(); lane.retrying.clear();
        }
    }
}

#[cfg(test)]
mod native_job_queue_scheduler_tests {
    use super::*;

    fn manager(global: f64) -> NativeJobQueueState {
        let mut state = NativeJobQueueState::new(global, 80.0, 48.0);
        state.register_lane("media".to_string(), 1.0, 20.0, 21.0, false);
        state.register_lane("control".to_string(), 2.0, 20.0, 21.0, true);
        state
    }

    fn started_ids(raw: &str) -> Vec<String> {
        let value: Value = serde_json::from_str(raw).unwrap();
        value["started"].as_array().unwrap().iter()
            .filter_map(|item| item["id"].as_str().map(str::to_string)).collect()
    }

    #[test]
    fn priority_is_descending_and_equal_priority_is_fifo() {
        let mut state = manager(1.0);
        assert_eq!(started_ids(&state.enqueue("media", "active".into(), 0.0)), vec!["active"]);
        assert!(started_ids(&state.enqueue("media", "low".into(), -1.0)).is_empty());
        assert!(started_ids(&state.enqueue("media", "normal-a".into(), 0.0)).is_empty());
        assert!(started_ids(&state.enqueue("media", "high".into(), 10.0)).is_empty());
        assert!(started_ids(&state.enqueue("media", "normal-b".into(), 0.0)).is_empty());
        assert_eq!(started_ids(&state.finish_job("active")), vec!["high"]);
        assert_eq!(started_ids(&state.finish_job("high")), vec!["normal-a"]);
        assert_eq!(started_ids(&state.finish_job("normal-a")), vec!["normal-b"]);
        assert_eq!(started_ids(&state.finish_job("normal-b")), vec!["low"]);
    }

    #[test]
    fn control_plane_runs_even_when_media_uses_the_global_slot() {
        let mut state = manager(1.0);
        assert_eq!(started_ids(&state.enqueue("media", "media-1".into(), 0.0)), vec!["media-1"]);
        assert_eq!(started_ids(&state.enqueue("control", "http-1".into(), 1.0)), vec!["http-1"]);
        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(1));
        assert_eq!(stats["global"]["controlActive"], json!(1));
    }

    #[test]
    fn delayed_retry_holds_pending_capacity_but_releases_active_slot() {
        let mut state = manager(1.0);
        state.enqueue("media", "retry".into(), 0.0);
        assert!(started_ids(&state.defer_retry("retry")).is_empty());
        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(0));
        assert_eq!(stats["global"]["pending"], json!(1));
        assert_eq!(stats["lanes"]["media"]["retrying"], json!(1));
        assert_eq!(started_ids(&state.resume_retry("retry")).len(), 1);
        assert_eq!(serde_json::from_str::<Value>(&state.stats_json()).unwrap()["global"]["pending"], json!(0));
    }

    #[test]
    fn admission_enforces_pending_lane_and_inflight_caps() {
        let mut state = NativeJobQueueState::new(1.0, 1.0, 1.0);
        state.register_lane("media".to_string(), 1.0, 1.0, 1.0, false);
        let ok: Value = serde_json::from_str(&state.enqueue("media", "one".into(), 0.0)).unwrap();
        let rejected: Value = serde_json::from_str(&state.enqueue("media", "two".into(), 0.0)).unwrap();
        assert_eq!(ok["accepted"], json!(true));
        assert_eq!(rejected["accepted"], json!(false));
        assert_eq!(rejected["reason"], json!("lane-inflight-limit"));
    }

    #[test]
    fn rejects_duplicate_ids_and_unknown_lanes_without_mutating_state() {
        let mut state = manager(1.0);
        let unknown: Value = serde_json::from_str(
            &state.enqueue("missing", "unknown".into(), 0.0)
        ).unwrap();
        assert_eq!(unknown["accepted"], json!(false));
        assert_eq!(unknown["reason"], json!("lane-not-registered"));

        assert_eq!(started_ids(&state.enqueue("media", "same".into(), 0.0)), vec!["same"]);
        let duplicate: Value = serde_json::from_str(
            &state.enqueue("media", "same".into(), 10.0)
        ).unwrap();
        assert_eq!(duplicate["accepted"], json!(false));
        assert_eq!(duplicate["reason"], json!("duplicate-job-id"));

        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(1));
        assert_eq!(stats["global"]["pending"], json!(0));
    }

    #[test]
    fn control_plane_pending_capacity_isolated_from_media_backlog() {
        let mut state = NativeJobQueueState::new(1.0, 1.0, 1.0);
        state.register_lane("media".to_string(), 1.0, 3.0, 4.0, false);
        state.register_lane("control".to_string(), 1.0, 3.0, 4.0, true);

        assert_eq!(started_ids(&state.enqueue("media", "media-running".into(), 0.0)), vec!["media-running"]);
        assert!(started_ids(&state.enqueue("media", "media-pending".into(), 0.0)).is_empty());
        assert_eq!(started_ids(&state.enqueue("control", "control-request".into(), 0.0)), vec!["control-request"]);

        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(1));
        assert_eq!(stats["global"]["pending"], json!(1));
        assert_eq!(stats["global"]["controlActive"], json!(1));
        assert_eq!(stats["global"]["controlPending"], json!(0));
    }

    #[test]
    fn cancellation_removes_pending_job_and_releases_admission_capacity() {
        let mut state = NativeJobQueueState::new(1.0, 1.0, 1.0);
        state.register_lane("media".to_string(), 1.0, 2.0, 3.0, false);

        assert_eq!(started_ids(&state.enqueue("media", "running".into(), 0.0)), vec!["running"]);
        assert!(started_ids(&state.enqueue("media", "cancel-me".into(), 0.0)).is_empty());

        let cancelled: Value = serde_json::from_str(&state.cancel_pending("cancel-me")).unwrap();
        assert_eq!(cancelled["accepted"], json!(true));
        assert_eq!(cancelled["reason"], json!("cancelled"));

        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(1));
        assert_eq!(stats["global"]["pending"], json!(0));

        let blocked = serde_json::from_str::<Value>(&state.enqueue("media", "next".into(), 0.0)).unwrap();
        assert_eq!(blocked["accepted"], json!(true));
        assert_eq!(blocked["reason"], json!(""));
    }

    #[test]
    fn cancellation_removes_delayed_retry_but_never_cancels_running_work() {
        let mut state = manager(1.0);
        assert_eq!(started_ids(&state.enqueue("media", "running".into(), 0.0)), vec!["running"]);
        assert!(started_ids(&state.enqueue("media", "retry".into(), 0.0)).is_empty());

        let running: Value = serde_json::from_str(&state.cancel_pending("running")).unwrap();
        assert_eq!(running["accepted"], json!(false));
        assert_eq!(running["reason"], json!("job-running"));

        state.finish_job("running");
        assert_eq!(started_ids(&state.enqueue("media", "retry".into(), 0.0)), vec!["retry"]);
        state.defer_retry("retry");

        let cancelled: Value = serde_json::from_str(&state.cancel_pending("retry")).unwrap();
        assert_eq!(cancelled["accepted"], json!(true));

        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(0));
        assert_eq!(stats["global"]["pending"], json!(0));
        assert_eq!(stats["lanes"]["media"]["retrying"], json!(0));
    }

    #[test]
    fn clear_keeps_lane_configuration_and_accepts_new_jobs() {
        let mut state = manager(1.0);
        assert_eq!(started_ids(&state.enqueue("media", "before-clear".into(), 0.0)), vec!["before-clear"]);
        state.clear();

        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(0));
        assert_eq!(stats["global"]["pending"], json!(0));
        assert!(stats["lanes"]["media"].is_object());

        assert_eq!(started_ids(&state.enqueue("media", "after-clear".into(), 0.0)), vec!["after-clear"]);
    }

    #[test]
    fn missing_job_entry_does_not_release_running_capacity_during_retry() {
        let mut state = manager(1.0);
        assert_eq!(started_ids(&state.enqueue("media", "orphaned".into(), 0.0)), vec!["orphaned"]);
        state.entries_by_id.remove("orphaned");

        let result: Value = serde_json::from_str(&state.defer_retry("orphaned")).unwrap();
        assert_eq!(result["reason"], json!("job-entry-missing"));
        assert!(state.running_lane_for_job.contains_key("orphaned"));

        let stats: Value = serde_json::from_str(&state.stats_json()).unwrap();
        assert_eq!(stats["global"]["active"], json!(1));
        assert_eq!(stats["global"]["pending"], json!(0));
    }
}
