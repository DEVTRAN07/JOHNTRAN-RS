use crate::{Store, ThreadData, StoreError};
use std::collections::HashMap;
pub async fn get_data(store: &Store, thread_id: &str) -> Result<ThreadData, StoreError> {
    match store.get(thread_id).await? {
        Some(v) => serde_json::from_str(&v).map_err(StoreError::Json),
        None => Ok(ThreadData::default()),
    }
}
pub async fn set_data(store: &Store, thread_id: &str, data: &ThreadData) -> Result<(), StoreError> {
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
            "jt-threads-test-{}-{}",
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
