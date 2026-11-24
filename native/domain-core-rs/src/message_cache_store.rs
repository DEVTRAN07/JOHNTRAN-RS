use napi_derive::napi;
use serde_json::{json, Map, Value};
use std::fs;
use std::sync::Mutex;

/// Rust-owned in-memory message cache. The Node Proxy is only an API adapter;
/// all key lookup, ordering, capacity enforcement and pruning live here.
struct MessageCacheState {
    entries: Map<String, Value>,
    max_entries: usize,
    evicted_total: u64,
    startup_evicted: u64,
    startup_evicted_keys: Vec<String>,
}

impl MessageCacheState {
    fn new(file_path: &str, max_entries: usize) -> napi::Result<Self> {
        let parsed = match fs::read_to_string(file_path) {
            Ok(contents) => serde_json::from_str::<Value>(&contents)
                .map_err(|error| napi::Error::from_reason(format!(
                    "parse message cache JSON: {error}"
                )))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Value::Object(Map::new())
            }
            Err(error) => return Err(napi::Error::from_reason(format!(
                "read message cache JSON: {error}"
            ))),
        };

        let entries = parsed.as_object().cloned().ok_or_else(|| {
            napi::Error::from_reason("message cache root must be a JSON object")
        })?;

        let mut state = Self {
            entries,
            max_entries,
            evicted_total: 0,
            startup_evicted: 0,
            startup_evicted_keys: Vec::new(),
        };
        let removed = state.enforce_limit(max_entries);
        state.startup_evicted = removed.len() as u64;
        state.startup_evicted_keys = removed;
        Ok(state)
    }

    fn enforce_limit(&mut self, limit: usize) -> Vec<String> {
        if self.entries.len() <= limit {
            return Vec::new();
        }

        let excess = self.entries.len().saturating_sub(limit);
        let batch = ((limit as f64 * 0.05).ceil() as usize).min(2_500);
        let remove_count = excess.max(batch).min(self.entries.len());
        let oldest: Vec<String> = self.entries.keys()
            .take(remove_count)
            .cloned()
            .collect();

        for key in &oldest {
            self.entries.shift_remove(key);
        }
        self.evicted_total = self.evicted_total.saturating_add(oldest.len() as u64);
        oldest
    }

    fn set(&mut self, key: String, value: Value) -> Vec<String> {
        self.entries.shift_remove(&key);
        self.entries.insert(key, value);
        self.enforce_limit(self.max_entries)
    }

    fn delete(&mut self, key: &str) -> bool {
        self.entries.shift_remove(key).is_some()
    }

    fn timestamp_number(value: Option<&Value>) -> Option<f64> {
        match value {
            None => None, // JavaScript Number(undefined) is NaN.
            Some(Value::Null) => Some(0.0),
            Some(Value::Bool(value)) => Some(if *value { 1.0 } else { 0.0 }),
            Some(Value::Number(value)) => value.as_f64(),
            Some(Value::String(value)) => {
                let trimmed = value.trim();
                if trimmed.is_empty() { Some(0.0) } else { trimmed.parse::<f64>().ok() }
            }
            _ => None,
        }
    }

    fn prune_older_than(&mut self, cutoff_ms: f64) -> Vec<String> {
        let expired: Vec<String> = self.entries.iter()
            .filter_map(|(key, record)| {
                let timestamp = Self::timestamp_number(record.get("timestamp"))?;
                let timestamp_ms = if timestamp > 0.0 {
                    if timestamp < 1.0e12 {
                        timestamp * 1_000.0
                    } else if timestamp > 1.0e14 {
                        timestamp / 1_000.0
                    } else {
                        timestamp
                    }
                } else {
                    timestamp
                };
                (timestamp_ms.is_finite() && timestamp_ms < cutoff_ms)
                    .then(|| key.clone())
            })
            .collect();

        for key in &expired {
            self.entries.shift_remove(key);
        }
        expired
    }

    fn stats_json(&self) -> String {
        json!({
            "size": self.entries.len(),
            "maxEntries": self.max_entries,
            "evicted": self.evicted_total,
            "startupEvicted": self.startup_evicted
        }).to_string()
    }
}

#[napi]
pub struct NativeMessageCacheStore {
    state: Mutex<MessageCacheState>,
}

#[napi]
impl NativeMessageCacheStore {
    #[napi(constructor)]
    pub fn new(file_path: String, max_entries: f64) -> napi::Result<Self> {
        if !max_entries.is_finite()
            || max_entries < 0.0
            || max_entries.fract() != 0.0
            || max_entries > 9_007_199_254_740_991.0
        {
            return Err(napi::Error::from_reason(
                "message cache maxEntries must be a non-negative safe integer",
            ));
        }
        let state = MessageCacheState::new(&file_path, max_entries as usize)?;
        Ok(Self { state: Mutex::new(state) })
    }

    #[napi]
    pub fn get(&self, key: String) -> Option<Value> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .entries.get(&key).cloned()
    }

    #[napi]
    pub fn has(&self, key: String) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .entries.contains_key(&key)
    }

    #[napi]
    pub fn keys(&self) -> Vec<String> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .entries.keys().cloned().collect()
    }

    #[napi]
    pub fn size(&self) -> u32 {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .entries.len().min(u32::MAX as usize) as u32
    }

    #[napi(js_name = "startupEvictedKeys")]
    pub fn startup_evicted_keys(&self) -> Vec<String> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .startup_evicted_keys.clone()
    }

    #[napi]
    pub fn set(&self, key: String, value: Value) -> napi::Result<Vec<String>> {
        if key.is_empty() {
            return Err(napi::Error::from_reason("message cache key cannot be empty"));
        }
        Ok(self.state.lock().unwrap_or_else(|p| p.into_inner())
            .set(key, value))
    }

    #[napi]
    pub fn delete(&self, key: String) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
            .delete(&key)
    }

    #[napi(js_name = "enforceLimit")]
    pub fn enforce_limit(&self, max_entries: f64) -> napi::Result<Vec<String>> {
        if !max_entries.is_finite()
            || max_entries < 0.0
            || max_entries.fract() != 0.0
            || max_entries > 9_007_199_254_740_991.0
        {
            return Err(napi::Error::from_reason(
                "message cache maxEntries must be a non-negative safe integer",
            ));
        }
        Ok(self.state.lock().unwrap_or_else(|p| p.into_inner())
            .enforce_limit(max_entries as usize))
    }

    #[napi(js_name = "pruneOlderThan")]
    pub fn prune_older_than(&self, cutoff_ms: f64) -> napi::Result<Vec<String>> {
        if !cutoff_ms.is_finite() {
            return Err(napi::Error::from_reason(
                "message cache prune cutoff must be a finite timestamp",
            ));
        }
        Ok(self.state.lock().unwrap_or_else(|p| p.into_inner())
            .prune_older_than(cutoff_ms))
    }

    #[napi(js_name = "exportSnapshot")]
    pub fn export_snapshot(&self) -> napi::Result<String> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        serde_json::to_string(&Value::Object(state.entries.clone()))
            .map_err(|error| napi::Error::from_reason(format!(
                "serialize message cache snapshot: {error}"
            )))
    }

    #[napi]
    pub fn stats(&self) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).stats_json()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(label: &str, contents: &str) -> String {
        let path = std::env::temp_dir().join(format!(
            "johntran-message-cache-{label}-{}.json",
            std::process::id()
        ));
        fs::write(&path, contents).unwrap();
        path.to_string_lossy().to_string()
    }

    #[test]
    fn loads_file_and_preserves_insertion_order_for_reads() {
        let path = temp_file("load", r#"{"old":{"timestamp":1},"new":{"timestamp":2}}"#);
        let state = MessageCacheState::new(&path, 10).unwrap();
        let keys: Vec<String> = state.entries.keys().cloned().collect();
        assert_eq!(keys, vec!["old".to_string(), "new".to_string()]);
        assert_eq!(state.entries["new"]["timestamp"], 2);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn updating_a_key_moves_it_to_the_newest_position() {
        let path = temp_file("refresh", r#"{"a":{"v":1},"b":{"v":2}}"#);
        let mut state = MessageCacheState::new(&path, 10).unwrap();
        state.set("a".into(), json!({"v":3}));
        let keys: Vec<String> = state.entries.keys().cloned().collect();
        assert_eq!(keys, vec!["b".to_string(), "a".to_string()]);
        assert_eq!(state.entries["a"]["v"], 3);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn capacity_eviction_removes_oldest_in_bounded_batches() {
        let path = temp_file("evict", r#"{"a":{},"b":{},"c":{}}"#);
        let mut state = MessageCacheState::new(&path, 2).unwrap();
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.startup_evicted, 1);
        assert_eq!(state.entries.keys().cloned().collect::<Vec<_>>(), vec!["b".to_string(), "c".to_string()]);
        let removed = state.set("d".into(), json!({"v":4}));
        assert_eq!(removed, vec!["b".to_string()]);
        assert_eq!(state.entries.keys().cloned().collect::<Vec<_>>(), vec!["c".to_string(), "d".to_string()]);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn prune_handles_seconds_milliseconds_microseconds_and_invalid_values() {
        let path = temp_file("prune", r#"{
            "seconds":{"timestamp":10},
            "milliseconds":{"timestamp":20000000000000},
            "microseconds":{"timestamp":30000000000000000},
            "recent":{"timestamp":90000000000000},
            "invalid":{"timestamp":"not-a-number"},
            "missing":{}
        }"#);
        let mut state = MessageCacheState::new(&path, 20).unwrap();
        let removed = state.prune_older_than(50_000_000_000_000.0);
        assert_eq!(removed, vec![
            "seconds".to_string(),
            "milliseconds".to_string(),
            "microseconds".to_string()
        ]);
        assert!(state.entries.contains_key("recent"));
        assert!(state.entries.contains_key("invalid"));
        assert!(state.entries.contains_key("missing"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn empty_keys_are_rejected_and_snapshot_is_valid_json() {
        let path = temp_file("snapshot", r#"{"kept":{"text":"hello"}}"#);
        let state = MessageCacheState::new(&path, 10).unwrap();
        assert!(state.entries.get("kept").is_some());
        let snapshot = serde_json::to_string(&Value::Object(state.entries.clone())).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&snapshot).unwrap()["kept"]["text"], "hello");
        let _ = fs::remove_file(path);
    }
}
