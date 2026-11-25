use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_ENTRIES: usize = 50_000;
const EVICTION_BATCH: usize = 2_500;

#[derive(Debug)]
struct FlushResult {
    bytes: usize,
    entries: usize,
    revision: u64,
    persisted_revision: u64,
    dirty: bool,
    wrote: bool,
    file_synced: bool,
    directory_synced: bool,
    durable: bool,
}

struct CacheState {
    entries: Map<String, Value>,
    versions: HashMap<String, u64>,
    order: VecDeque<(String, u64)>,
    sequence: u64,
    revision: u64,
    persisted_revision: u64,
    dirty: bool,
    file_path: PathBuf,
}

impl CacheState {
    fn load(file_path: PathBuf) -> Self {
        let mut state = Self {
            entries: Map::new(),
            versions: HashMap::new(),
            order: VecDeque::new(),
            sequence: 0,
            revision: 0,
            persisted_revision: 0,
            dirty: false,
            file_path,
        };

        if let Ok(contents) = fs::read_to_string(&state.file_path) {
            if let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(&contents) {
                for (key, value) in entries {
                    state.insert_loaded(key, value);
                }
            }
        }

        if state.evict_to_limit() > 0 {
            // Startup trimming changes the snapshot and must be persisted.
            state.mark_dirty();
        }
        state
    }

    fn next_version(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    fn mark_dirty(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.dirty = true;
    }

    fn insert_loaded(&mut self, key: String, value: Value) {
        let version = self.next_version();
        self.entries.insert(key.clone(), value);
        self.versions.insert(key.clone(), version);
        self.order.push_back((key, version));
    }

    fn upsert(&mut self, key: String, value: Value) {
        let version = self.next_version();
        self.entries.insert(key.clone(), value);
        self.versions.insert(key.clone(), version);
        self.order.push_back((key, version));
        self.mark_dirty();
        self.evict_to_limit();
    }

    fn delete(&mut self, key: &str) {
        if self.entries.shift_remove(key).is_some() {
            self.versions.remove(key);
            self.mark_dirty();
        }
    }

    fn evict_to_limit(&mut self) -> usize {
        if self.entries.len() <= MAX_ENTRIES {
            return 0;
        }

        let remove_count = (self.entries.len() - MAX_ENTRIES)
            .max(EVICTION_BATCH.min((MAX_ENTRIES as f64 * 0.05).ceil() as usize));
        let mut removed = 0usize;

        while removed < remove_count {
            let Some((key, version)) = self.order.pop_front() else {
                break;
            };
            if self.versions.get(&key).copied() == Some(version) {
                self.entries.shift_remove(&key);
                self.versions.remove(&key);
                removed += 1;
            }
        }

        removed
    }

    fn flush(&mut self) -> Result<FlushResult, String> {
        // A clean flush is still acknowledged, but does not serialize and
        // rewrite a potentially large 50k-entry file.
        if !self.dirty {
            return Ok(FlushResult {
                bytes: 0,
                entries: self.entries.len(),
                revision: self.revision,
                persisted_revision: self.persisted_revision,
                dirty: false,
                wrote: false,
                file_synced: true,
                directory_synced: cfg!(unix),
                durable: true,
            });
        }

        let snapshot_revision = self.revision;
        let serialized = serde_json::to_vec(&Value::Object(self.entries.clone()))
            .map_err(|error| format!("serialize failed: {error}"))?;

        let parent = self.file_path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|error| format!("mkdir failed: {error}"))?;

        let temp_path = PathBuf::from(format!(
            "{}.{}.{}.rust-tmp",
            self.file_path.display(),
            std::process::id(),
            snapshot_revision
        ));

        let write_result = (|| -> Result<(), String> {
            let mut output = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temp_path)
                .map_err(|error| format!("create temp file failed: {error}"))?;

            output.write_all(&serialized)
                .map_err(|error| format!("write temp file failed: {error}"))?;
            output.sync_all()
                .map_err(|error| format!("sync temp file failed: {error}"))?;
            drop(output);

            fs::rename(&temp_path, &self.file_path)
                .map_err(|error| format!("atomic rename failed: {error}"))?;

            // On Unix, syncing the parent directory makes the rename durable
            // across a sudden power loss, not merely visible to this process.
            #[cfg(unix)]
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| format!("sync parent directory failed: {error}"))?;

            Ok(())
        })();

        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            // Keep dirty=true and persisted_revision unchanged so the caller
            // can retry; a failed write must never be acknowledged as saved.
            return Err(error);
        }

        self.persisted_revision = snapshot_revision;
        self.dirty = self.revision != snapshot_revision;

        Ok(FlushResult {
            bytes: serialized.len(),
            entries: self.entries.len(),
            revision: self.revision,
            persisted_revision: self.persisted_revision,
            dirty: self.dirty,
            wrote: true,
            file_synced: true,
            directory_synced: cfg!(unix),
            durable: !self.dirty,
        })
    }
}

fn response(id: u64, result: Result<FlushResult, String>, elapsed_ms: f64) {
    let payload = match result {
        Ok(result) => json!({
            "id": id,
            "ok": true,
            "bytes": result.bytes,
            "entries": result.entries,
            "revision": result.revision,
            "persistedRevision": result.persisted_revision,
            "dirty": result.dirty,
            "wrote": result.wrote,
            "fileSynced": result.file_synced,
            "directorySynced": result.directory_synced,
            "durable": result.durable,
            "durationMs": elapsed_ms
        }),
        Err(error) => json!({
            "id": id,
            "ok": false,
            "error": error,
            "durationMs": elapsed_ms
        }),
    };
    println!("{payload}");
    let _ = io::stdout().flush();
}

fn stats_response(id: u64, cache: &CacheState, elapsed_ms: f64) {
    let payload = json!({
        "id": id,
        "ok": true,
        "entries": cache.entries.len(),
        "revision": cache.revision,
        "persistedRevision": cache.persisted_revision,
        "dirty": cache.dirty,
        "durationMs": elapsed_ms
    });
    println!("{payload}");
    let _ = io::stdout().flush();
}

fn main() {
    let Some(file_arg) = env::args_os().nth(1) else {
        eprintln!("usage: jt-message-cache <cache-file>");
        std::process::exit(2);
    };

    let mut cache = CacheState::load(PathBuf::from(file_arg));
    let stdin = io::stdin();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }

        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            eprintln!("ignored malformed cache command");
            continue;
        };

        match request.get("op").and_then(Value::as_str).unwrap_or("") {
            "batch" => {
                if let Some(mutations) = request.get("mutations").and_then(Value::as_array) {
                    for mutation in mutations {
                        let key = mutation.get("key").and_then(Value::as_str);
                        match (mutation.get("op").and_then(Value::as_str).unwrap_or(""), key) {
                            ("upsert", Some(key)) => {
                                if let Some(value) = mutation.get("value") {
                                    cache.upsert(key.to_string(), value.clone());
                                }
                            }
                            ("delete", Some(key)) => cache.delete(key),
                            _ => {}
                        }
                    }
                }
            }
            "upsert" => {
                let key = request.get("key").and_then(Value::as_str);
                let value = request.get("value");
                if let (Some(key), Some(value)) = (key, value) {
                    cache.upsert(key.to_string(), value.clone());
                }
            }
            "delete" => {
                if let Some(key) = request.get("key").and_then(Value::as_str) {
                    cache.delete(key);
                }
            }
            "flush" => {
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                let result = cache.flush();
                response(id, result, started.elapsed().as_secs_f64() * 1000.0);
            }
            "stats" => {
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let started = Instant::now();
                stats_response(id, &cache, started.elapsed().as_secs_f64() * 1000.0);
            }
            _ => {
                eprintln!("ignored unknown cache command");
            }
        }
    }

    // The Node process writes its authoritative in-memory snapshot during its
    // exit handler. Do not write again here: a late sidecar snapshot must never
    // overwrite that newer shutdown snapshot.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jt-message-cache-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("test directory should be created");
        dir
    }

    #[test]
    fn upsert_refreshes_key_and_eviction_is_bounded() {
        let dir = test_dir("eviction");
        let file = dir.join("cache.json");
        let mut cache = CacheState::load(file);
        for index in 0..(MAX_ENTRIES + 1) {
            cache.upsert(format!("message-{index}"), json!({"id": index}));
        }
        assert!(cache.entries.len() <= MAX_ENTRIES);
        assert!(!cache.entries.contains_key("message-0"));
        assert!(cache.entries.contains_key(&format!("message-{}", MAX_ENTRIES)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn latest_update_survives_old_lru_ticket() {
        let dir = test_dir("latest");
        let mut cache = CacheState::load(dir.join("cache.json"));
        cache.upsert("same".to_string(), json!({"value": 1}));
        cache.upsert("same".to_string(), json!({"value": 2}));
        let result = cache.flush().expect("flush should succeed");
        assert_eq!(result.entries, 1);
        assert_eq!(result.revision, result.persisted_revision);
        assert_eq!(cache.entries.get("same").and_then(|v| v.get("value")).and_then(Value::as_i64), Some(2));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn durable_flush_acknowledges_the_exact_revision_and_skips_clean_rewrites() {
        let dir = test_dir("durable");
        let file = dir.join("cache.json");
        let mut cache = CacheState::load(file.clone());

        cache.upsert("first".to_string(), json!({"value": 1}));
        cache.upsert("second".to_string(), json!({"value": 2}));
        cache.delete("missing");
        assert_eq!(cache.revision, 2);
        assert!(cache.dirty);

        let result = cache.flush().expect("durable flush should succeed");
        assert!(result.wrote);
        assert!(result.file_synced);
        assert!(result.durable);
        assert!(!result.dirty);
        assert_eq!(result.revision, 2);
        assert_eq!(result.persisted_revision, 2);

        let persisted: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(persisted["first"]["value"], 1);
        assert_eq!(persisted["second"]["value"], 2);

        let clean = cache.flush().expect("clean flush should be acknowledged");
        assert!(!clean.wrote);
        assert_eq!(clean.bytes, 0);
        assert_eq!(clean.revision, result.revision);
        assert_eq!(clean.persisted_revision, result.persisted_revision);
        assert!(clean.durable);

        let reloaded = CacheState::load(file);
        assert_eq!(reloaded.entries.len(), 2);
        assert!(!reloaded.dirty);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_atomic_write_keeps_revision_dirty_for_retry() {
        let dir = test_dir("failed-write");
        let file_path = dir.join("cache.json");
        fs::create_dir_all(&file_path).expect("target directory should be created");
        fs::write(file_path.join("keep.txt"), "keep").unwrap();

        let mut cache = CacheState::load(file_path.clone());
        cache.upsert("pending".to_string(), json!({"value": true}));
        let revision = cache.revision;

        assert!(cache.flush().is_err());
        assert!(cache.dirty, "failed persistence must remain dirty");
        assert_eq!(cache.persisted_revision, 0);
        assert_eq!(cache.revision, revision);
        assert!(file_path.join("keep.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }
}
