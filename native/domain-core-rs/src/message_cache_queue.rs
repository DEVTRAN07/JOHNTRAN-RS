use napi_derive::napi;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};

/// Coalesces message-cache mutations by message ID while preserving first-seen
/// FIFO order. Repeated updates replace the pending value without adding a
/// second queue ticket.
#[napi]
pub struct NativeMessageCacheMutationQueue {
    order: VecDeque<String>,
    pending: HashMap<String, Value>,
}

impl NativeMessageCacheMutationQueue {
    fn mutation(operation: &str, key: &str, value: Option<Value>) -> napi::Result<Value> {
        if key.trim().is_empty() {
            return Err(napi::Error::from_reason("message-cache mutation key cannot be empty"));
        }
        let mut payload = Map::new();
        payload.insert("key".to_string(), Value::String(key.to_string()));
        match operation {
            "upsert" => {
                payload.insert("op".to_string(), Value::String("upsert".to_string()));
                payload.insert("value".to_string(), value.unwrap_or(Value::Null));
            }
            "delete" => {
                payload.insert("op".to_string(), Value::String("delete".to_string()));
            }
            _ => {
                return Err(napi::Error::from_reason(format!(
                    "unsupported message-cache mutation: {operation}"
                )));
            }
        }
        Ok(Value::Object(payload))
    }

    fn insert(&mut self, key: String, payload: Value, front: bool) -> bool {
        if self.pending.contains_key(&key) {
            // A normal enqueue coalesces to the newest value. A retry restore
            // must never replace a newer mutation that arrived after the batch
            // was taken from the queue.
            if !front {
                self.pending.insert(key, payload);
            }
            return false;
        }
        if front {
            self.order.push_front(key.clone());
        } else {
            self.order.push_back(key.clone());
        }
        self.pending.insert(key, payload);
        true
    }
}

#[napi]
impl NativeMessageCacheMutationQueue {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            order: VecDeque::new(),
            pending: HashMap::new(),
        }
    }

    #[napi]
    pub fn enqueue(
        &mut self,
        operation: String,
        key: String,
        value: Option<Value>,
    ) -> napi::Result<bool> {
        let payload = Self::mutation(&operation, &key, value)?;
        self.insert(key, payload, false);
        Ok(true)
    }

    /// Restore a mutation which could not be sent. It is inserted before the
    /// remaining queue unless a newer mutation for the same key is already
    /// waiting, in which case that newer value wins.
    #[napi(js_name = "enqueueFrontIfAbsent")]
    pub fn enqueue_front_if_absent(
        &mut self,
        operation: String,
        key: String,
        value: Option<Value>,
    ) -> napi::Result<bool> {
        let payload = Self::mutation(&operation, &key, value)?;
        Ok(self.insert(key, payload, true))
    }

    #[napi]
    pub fn contains(&self, key: String) -> bool {
        self.pending.contains_key(&key)
    }

    #[napi]
    pub fn len(&self) -> u32 {
        self.pending.len().min(u32::MAX as usize) as u32
    }

    /// Returns a serialized JSON array so the Node adapter can write one
    /// bounded NDJSON frame without rebuilding a second mutation object map.
    #[napi(js_name = "takeBatch")]
    pub fn take_batch(&mut self, limit: u32) -> napi::Result<String> {
        let maximum = limit.max(1) as usize;
        let mut batch = Vec::with_capacity(maximum.min(self.pending.len()));
        for _ in 0..maximum {
            let Some(key) = self.order.pop_front() else {
                break;
            };
            if let Some(payload) = self.pending.remove(&key) {
                batch.push(payload);
            }
        }
        serde_json::to_string(&Value::Array(batch))
            .map_err(|error| napi::Error::from_reason(format!(
                "serialize message-cache mutation batch: {error}"
            )))
    }

    #[napi]
    pub fn clear(&mut self) -> u32 {
        let removed = self.pending.len().min(u32::MAX as usize) as u32;
        self.pending.clear();
        self.order.clear();
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(queue: &mut NativeMessageCacheMutationQueue, limit: u32) -> Value {
        serde_json::from_str(&queue.take_batch(limit).unwrap()).unwrap()
    }

    #[test]
    fn repeated_keys_coalesce_to_latest_value_without_changing_fifo_position() {
        let mut queue = NativeMessageCacheMutationQueue::new();
        queue.enqueue("upsert".into(), "message-a".into(), Some(json!({"v": 1}))).unwrap();
        queue.enqueue("upsert".into(), "message-b".into(), Some(json!({"v": 2}))).unwrap();
        queue.enqueue("upsert".into(), "message-a".into(), Some(json!({"v": 3}))).unwrap();

        assert_eq!(queue.len(), 2);
        let taken = batch(&mut queue, 64);
        assert_eq!(taken[0]["key"], "message-a");
        assert_eq!(taken[0]["value"]["v"], 3);
        assert_eq!(taken[1]["key"], "message-b");
        assert_eq!(taken[1]["value"]["v"], 2);
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn bounded_batches_preserve_fifo_across_drains() {
        let mut queue = NativeMessageCacheMutationQueue::new();
        for key in ["a", "b", "c"] {
            queue.enqueue("delete".into(), key.into(), None).unwrap();
        }

        let first = batch(&mut queue, 2);
        let second = batch(&mut queue, 2);
        assert_eq!(first[0]["key"], "a");
        assert_eq!(first[1]["key"], "b");
        assert_eq!(second[0]["key"], "c");
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn failed_mutations_restore_to_front_without_overwriting_newer_values() {
        let mut queue = NativeMessageCacheMutationQueue::new();
        queue.enqueue("upsert".into(), "later".into(), Some(json!({"v": 4}))).unwrap();
        queue.enqueue("upsert".into(), "same".into(), Some(json!({"v": 1}))).unwrap();
        queue.enqueue("upsert".into(), "same".into(), Some(json!({"v": 9}))).unwrap();
        assert!(queue.contains("same".to_string()));

        assert_eq!(
            queue.enqueue_front_if_absent(
                "upsert".into(),
                "same".into(),
                Some(json!({"v": 2}))
            ).unwrap(),
            false
        );
        assert_eq!(
            queue.enqueue_front_if_absent(
                "upsert".into(),
                "failed".into(),
                Some(json!({"v": 3}))
            ).unwrap(),
            true
        );

        let taken = batch(&mut queue, 64);
        assert_eq!(taken[0]["key"], "failed");
        assert_eq!(taken[1]["key"], "later");
        assert_eq!(taken[2]["key"], "same");
        assert_eq!(taken[2]["value"]["v"], 9);
    }

    #[test]
    fn empty_keys_and_unsupported_operations_are_rejected() {
        let mut queue = NativeMessageCacheMutationQueue::new();
        assert!(queue.enqueue("upsert".into(), "".into(), Some(json!(1))).is_err());
        assert!(queue.enqueue("replace".into(), "key".into(), Some(json!(1))).is_err());
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn clear_releases_all_queued_payloads() {
        let mut queue = NativeMessageCacheMutationQueue::new();
        queue.enqueue("upsert".into(), "a".into(), Some(json!({"value": 1}))).unwrap();
        queue.enqueue("delete".into(), "b".into(), None).unwrap();
        assert_eq!(queue.clear(), 2);
        assert_eq!(queue.len(), 0);
        assert_eq!(batch(&mut queue, 10), json!([]));
    }
}
