use serde_json::json;
use std::collections::{HashMap, VecDeque};

struct ThreadQueueLane {
    active: Option<String>,
    pending: VecDeque<String>,
}

pub(super) struct ThreadQueueState {
    lanes: HashMap<String, ThreadQueueLane>,
    task_threads: HashMap<String, String>,
}

impl ThreadQueueState {
    pub(super) fn new() -> Self {
        Self {
            lanes: HashMap::new(),
            task_threads: HashMap::new(),
        }
    }

    pub(super) fn enqueue(&mut self, thread_id: String, task_id: String) -> String {
        if thread_id.trim().is_empty() || task_id.trim().is_empty() {
            return json!({
                "accepted": false,
                "reason": "empty-thread-or-task-id",
                "started": false
            }).to_string();
        }
        if self.task_threads.contains_key(&task_id) {
            return json!({
                "accepted": false,
                "reason": "duplicate-task-id",
                "started": false
            }).to_string();
        }

        let lane = self.lanes.entry(thread_id.clone()).or_insert_with(|| ThreadQueueLane {
            active: None,
            pending: VecDeque::new(),
        });
        let started = if lane.active.is_none() {
            lane.active = Some(task_id.clone());
            true
        } else {
            lane.pending.push_back(task_id.clone());
            false
        };
        self.task_threads.insert(task_id, thread_id);
        json!({ "accepted": true, "started": started }).to_string()
    }

    pub(super) fn finish(&mut self, task_id: &str) -> String {
        let Some(thread_id) = self.task_threads.get(task_id).cloned() else {
            return json!({
                "ok": false,
                "reason": "unknown-task",
                "started": null
            }).to_string();
        };
        let next = {
            let Some(lane) = self.lanes.get_mut(&thread_id) else {
                return json!({
                    "ok": false,
                    "reason": "thread-lane-missing",
                    "started": null
                }).to_string();
            };
            if lane.active.as_deref() != Some(task_id) {
                return json!({
                    "ok": false,
                    "reason": "task-not-active",
                    "started": null
                }).to_string();
            }
            lane.pending.pop_front()
        };

        self.task_threads.remove(task_id);
        if let Some(next) = next {
            if let Some(lane) = self.lanes.get_mut(&thread_id) {
                lane.active = Some(next.clone());
            }
            json!({ "ok": true, "threadId": thread_id, "started": next }).to_string()
        } else {
            self.lanes.remove(&thread_id);
            json!({ "ok": true, "threadId": thread_id, "started": null }).to_string()
        }
    }

    pub(super) fn cancel(&mut self, task_id: &str) -> String {
        let Some(thread_id) = self.task_threads.get(task_id).cloned() else {
            return json!({
                "ok": false,
                "canceled": false,
                "reason": "unknown-task"
            }).to_string();
        };

        let empty_lane = {
            let Some(lane) = self.lanes.get_mut(&thread_id) else {
                return json!({
                    "ok": false,
                    "canceled": false,
                    "reason": "thread-lane-missing"
                }).to_string();
            };

            if lane.active.as_deref() == Some(task_id) {
                return json!({
                    "ok": true,
                    "canceled": false,
                    "reason": "task-running",
                    "threadId": thread_id
                }).to_string();
            }

            let Some(index) = lane.pending.iter().position(|pending| pending == task_id) else {
                return json!({
                    "ok": false,
                    "canceled": false,
                    "reason": "task-not-pending"
                }).to_string();
            };

            let _ = lane.pending.remove(index);
            lane.active.is_none() && lane.pending.is_empty()
        };

        self.task_threads.remove(task_id);
        if empty_lane {
            self.lanes.remove(&thread_id);
        }

        json!({
            "ok": true,
            "canceled": true,
            "threadId": thread_id
        }).to_string()
    }

    pub(super) fn stats(&self) -> String {
        let active = self.lanes.values().filter(|lane| lane.active.is_some()).count();
        let pending: usize = self.lanes.values().map(|lane| lane.pending.len()).sum();
        json!({
            "threads": self.lanes.len(),
            "activeThreads": active,
            "pendingTasks": pending,
            "totalTasks": self.task_threads.len()
        }).to_string()
    }

    pub(super) fn clear(&mut self) {
        self.lanes.clear();
        self.task_threads.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn parse(raw: &str) -> Value {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn tasks_are_started_fifo_and_only_one_is_active_per_thread() {
        let mut state = ThreadQueueState::new();
        assert_eq!(parse(&state.enqueue("group-a".into(), "a1".into()))["started"], true);
        assert_eq!(parse(&state.enqueue("group-a".into(), "a2".into()))["started"], false);
        assert_eq!(parse(&state.enqueue("group-a".into(), "a3".into()))["started"], false);

        assert_eq!(parse(&state.finish("a1"))["started"], "a2");
        assert_eq!(parse(&state.finish("a2"))["started"], "a3");
        assert_eq!(parse(&state.finish("a3"))["started"], Value::Null);
        assert_eq!(parse(&state.stats())["threads"], 0);
    }

    #[test]
    fn different_threads_can_progress_independently() {
        let mut state = ThreadQueueState::new();
        assert_eq!(parse(&state.enqueue("group-a".into(), "a1".into()))["started"], true);
        assert_eq!(parse(&state.enqueue("group-a".into(), "a2".into()))["started"], false);
        assert_eq!(parse(&state.enqueue("group-b".into(), "b1".into()))["started"], true);

        assert_eq!(parse(&state.finish("b1"))["threadId"], "group-b");
        assert_eq!(parse(&state.finish("a1"))["started"], "a2");
        assert_eq!(parse(&state.finish("a2"))["ok"], true);
    }

    #[test]
    fn duplicate_or_empty_task_ids_are_rejected_without_changing_the_queue() {
        let mut state = ThreadQueueState::new();
        assert_eq!(parse(&state.enqueue("".into(), "bad".into()))["accepted"], false);
        assert_eq!(parse(&state.enqueue("group".into(), "".into()))["accepted"], false);
        assert_eq!(parse(&state.enqueue("group-a".into(), "same".into()))["accepted"], true);
        let duplicate = parse(&state.enqueue("group-b".into(), "same".into()));
        assert_eq!(duplicate["accepted"], false);
        assert_eq!(duplicate["reason"], "duplicate-task-id");

        let stats = parse(&state.stats());
        assert_eq!(stats["threads"], 1);
        assert_eq!(stats["totalTasks"], 1);
    }

    #[test]
    fn inactive_or_unknown_tasks_cannot_advance_a_thread() {
        let mut state = ThreadQueueState::new();
        state.enqueue("group".into(), "first".into());
        state.enqueue("group".into(), "second".into());

        let wrong = parse(&state.finish("second"));
        assert_eq!(wrong["ok"], false);
        assert_eq!(wrong["reason"], "task-not-active");
        assert_eq!(parse(&state.stats())["pendingTasks"], 1);

        let unknown = parse(&state.finish("missing"));
        assert_eq!(unknown["reason"], "unknown-task");
        assert_eq!(parse(&state.finish("first"))["started"], "second");
    }

    #[test]
    fn cancel_removes_only_the_requested_pending_task_and_preserves_fifo() {
        let mut state = ThreadQueueState::new();
        state.enqueue("group".into(), "active".into());
        state.enqueue("group".into(), "cancel-me".into());
        state.enqueue("group".into(), "next".into());

        let canceled = parse(&state.cancel("cancel-me"));
        assert_eq!(canceled["ok"], true);
        assert_eq!(canceled["canceled"], true);
        assert_eq!(parse(&state.stats())["totalTasks"], 2);
        assert_eq!(parse(&state.finish("active"))["started"], "next");
        assert_eq!(parse(&state.finish("next"))["ok"], true);
        assert_eq!(parse(&state.stats())["threads"], 0);
    }

    #[test]
    fn active_and_unknown_tasks_are_never_reported_as_canceled() {
        let mut state = ThreadQueueState::new();
        state.enqueue("group".into(), "active".into());

        let active = parse(&state.cancel("active"));
        assert_eq!(active["ok"], true);
        assert_eq!(active["canceled"], false);
        assert_eq!(active["reason"], "task-running");

        let unknown = parse(&state.cancel("missing"));
        assert_eq!(unknown["ok"], false);
        assert_eq!(unknown["canceled"], false);
        assert_eq!(unknown["reason"], "unknown-task");
        assert_eq!(parse(&state.stats())["totalTasks"], 1);
    }

    #[test]
    fn canceled_task_id_can_be_reused_after_removal() {
        let mut state = ThreadQueueState::new();
        state.enqueue("group".into(), "active".into());
        state.enqueue("group".into(), "reusable".into());
        assert_eq!(parse(&state.cancel("reusable"))["canceled"], true);
        assert_eq!(parse(&state.enqueue("group".into(), "reusable".into()))["accepted"], true);
        assert_eq!(parse(&state.finish("active"))["started"], "reusable");
    }

    #[test]
    fn clear_resets_pending_and_active_threads() {
        let mut state = ThreadQueueState::new();
        state.enqueue("group-a".into(), "a1".into());
        state.enqueue("group-a".into(), "a2".into());
        state.enqueue("group-b".into(), "b1".into());
        state.clear();
        assert_eq!(parse(&state.stats())["totalTasks"], 0);
        assert_eq!(parse(&state.stats())["threads"], 0);
    }
}
