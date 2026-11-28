use crate::{Store, StoreBackend, ThreadData, StoreError};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// Cache ThreadData 30s theo NGUỒN DỮ LIỆU + thread — KHÔNG key mỗi
// thread_id: nhiều Store khác nhau (vd các test trong cùng process,
// mỗi test một file store.json riêng) có thể cùng thread "g1" nhưng
// dữ liệu khác nhau; key trần theo thread sẽ đọc chéo store (test
// gate bot OFF đọc nhầm bot_enabled=true từ store của test khác).
// Hai Store cùng backend (Router::new giữ mirror Store chung Arc
// backend) có cùng source_id nên vẫn chung cache — đúng vì cùng dữ
// liệu. Sản xuất chỉ có một store nên hành vi không đổi.
static THREAD_CACHE: OnceLock<Mutex<HashMap<(String, String), (ThreadData, Instant)>>> =
    OnceLock::new();

fn cache() -> &'static Mutex<HashMap<(String, String), (ThreadData, Instant)>> {
    THREAD_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(store: &Store, thread_id: &str) -> (String, String) {
    let source = match &store.backend {
        StoreBackend::Json(j) => format!("json:{}", j.path()),
        StoreBackend::Supabase(c) => format!("supabase:{}", c.base_url()),
    };
    (source, thread_id.to_string())
}

/// Seed một ThreadData đã được đọc/parse từ cùng record ở tầng gọi.
/// Tránh đọc store lần hai khi listener cần cả field có kiểu lẫn key JSON thô.
pub fn cache_data(store: &Store, thread_id: &str, data: ThreadData) {
    if let Ok(mut guard) = cache().lock() {
        guard.insert(cache_key(store, thread_id), (data, Instant::now()));
    }
}

pub async fn get_data(store: &Store, thread_id: &str) -> Result<ThreadData, StoreError> {
    let key = cache_key(store, thread_id);
    {
        if let Ok(guard) = cache().lock() {
            if let Some((data, instant)) = guard.get(&key) {
                if instant.elapsed() < Duration::from_secs(30) {
                    return Ok(data.clone());
                }
            }
        }
    }
    let data = match store.get(thread_id).await? {
        Some(v) => serde_json::from_str(&v).map_err(StoreError::Json)?,
        None => ThreadData::default(),
    };
    if let Ok(mut guard) = cache().lock() {
        guard.insert(key, (data.clone(), Instant::now()));
    }
    Ok(data)
}

pub async fn set_data(store: &Store, thread_id: &str, data: &ThreadData) -> Result<(), StoreError> {
    if let Ok(mut guard) = cache().lock() {
        guard.insert(cache_key(store, thread_id), (data.clone(), Instant::now()));
    }
    // Ghi đè toàn bộ record bằng ThreadData đã serialize sẽ XÓA SẠCH các
    // key thô mà ThreadData không có field (`auto_kick`, `autodown`,
    // `auto_send`, `auto_send_hour` — xem ThreadData trong lib.rs): vd
    // /autokick ghi key thô xong, lệnh khác gọi set_data là mất lặng
    // cấu hình đó. Nên merge các field của ThreadData lên JSON cũ để
    // giữ lại mọi key thô chưa biết.
    // Lưu ý: ThreadData serialize cả field None thành null — merge null
    // lên key đã có cũng đọc lại thành None như cũ, không đổi ngữ nghĩa.
    let mut merged: serde_json::Value = match store.get(thread_id).await? {
        Some(s) => serde_json::from_str(&s)
            .unwrap_or(serde_json::Value::Object(Default::default())),
        None => serde_json::Value::Object(Default::default()),
    };
    if !merged.is_object() {
        merged = serde_json::Value::Object(Default::default());
    }
    let fresh = serde_json::to_value(data).map_err(StoreError::Json)?;
    if let (Some(obj), Some(fresh_obj)) = (merged.as_object_mut(), fresh.as_object()) {
        for (k, v) in fresh_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    let v = serde_json::to_string(&merged).map_err(StoreError::Json)?;
    store.set(thread_id, &v).await
}

pub async fn get_all_thread_data(store: &Store) -> Result<HashMap<String, ThreadData>, StoreError> {
    let all = store.all().await?;
    let mut out = HashMap::new();
    for (k,v) in all { if let Ok(d) = serde_json::from_str(&v) { out.insert(k,d); } }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "threads-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("store.json");
        (Store::new_json(path.to_str().unwrap()), dir)
    }

    /// set_data không được xóa các key thô (auto_kick/autodown/
    /// auto_send/auto_send_hour) đã có trong record.
    #[tokio::test]
    async fn set_data_giu_lai_key_tho() {
        let (store, dir) = temp_store("raw-keys");
        store
            .set(
                "g1",
                r#"{"bot_enabled":true,"auto_kick":{"enabled":true,"words":["x"],"violations":{}},"autodown":{"enabled":true},"auto_send":true,"auto_send_hour":"2026-11-25-10"}"#,
            )
            .await
            .unwrap();
        // Lệnh khác đọc ThreadData rồi ghi lại (vd /bot off/on,
        // toggle anti, save_observation_settings).
        let mut data = get_data(&store, "g1").await.unwrap();
        assert_eq!(data.bot_enabled, Some(true));
        data.bot_enabled = Some(false);
        set_data(&store, "g1", &data).await.unwrap();
        let raw: serde_json::Value =
            serde_json::from_str(&store.get("g1").await.unwrap().unwrap()).unwrap();
        assert_eq!(raw.get("bot_enabled"), Some(&serde_json::json!(false)));
        assert_eq!(
            raw.get("auto_kick"),
            Some(&serde_json::json!({"enabled":true,"words":["x"],"violations":{}}))
        );
        assert_eq!(
            raw.get("autodown"),
            Some(&serde_json::json!({"enabled":true}))
        );
        assert_eq!(raw.get("auto_send"), Some(&serde_json::json!(true)));
        assert_eq!(
            raw.get("auto_send_hour"),
            Some(&serde_json::json!("2026-11-25-10"))
        );
        // Đọc lại qua ThreadData vẫn đúng cờ đã đổi.
        assert_eq!(
            get_data(&store, "g1").await.unwrap().bot_enabled,
            Some(false)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Listener có thể parse ThreadData và key JSON thô từ cùng một GET;
    /// cache_data phải giúp router/lệnh dùng lại dữ liệu mà không GET lần hai.
    #[tokio::test]
    async fn cache_data_seed_duoc_get_data() {
        let (store, dir) = temp_store("seed-cache");
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        data.prefix = Some("!".to_string());
        cache_data(&store, "g-seed", data);

        let cached = get_data(&store, "g-seed").await.unwrap();
        assert_eq!(cached.bot_enabled, Some(true));
        assert_eq!(cached.prefix.as_deref(), Some("!"));
        // Seed cache không ghi ngược store và cũng không cần request đọc thứ hai.
        assert!(store.get("g-seed").await.unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Record hỏng (không phải object JSON) thì set_data ghi mới sạch
    /// thay vì lỗi.
    #[tokio::test]
    async fn set_data_ghi_de_record_hong() {
        let (store, dir) = temp_store("corrupt");
        store.set("g1", "[1, 2, 3]").await.unwrap();
        let mut data = ThreadData::default();
        data.bot_enabled = Some(true);
        set_data(&store, "g1", &data).await.unwrap();
        let back = get_data(&store, "g1").await.unwrap();
        assert_eq!(back.bot_enabled, Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
