use crate::StoreError;
use std::collections::HashMap;
use std::fs;
use tokio::sync::RwLock;

pub struct JsonStore {
    path: String,
    data: RwLock<Option<HashMap<String, String>>>,
}

impl JsonStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            data: RwLock::new(None),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    async fn load_locked(
        &self,
        data: &mut Option<HashMap<String, String>>,
    ) -> Result<(), StoreError> {
        if data.is_none() {
            let path = self.path.clone();
            let loaded = tokio::task::spawn_blocking(move || read_file(&path))
                .await
                .map_err(|e| StoreError::Other(format!("JSON store load task failed: {e}")))?;
            *data = Some(loaded);
        }
        Ok(())
    }

    async fn persist(&self, data: HashMap<String, String>) -> Result<(), StoreError> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || write_file(&path, &data))
            .await
            .map_err(|e| StoreError::Other(format!("JSON store write task failed: {e}")))??;
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        if self.data.read().await.is_none() {
            let mut data = self.data.write().await;
            self.load_locked(&mut data).await?;
        }
        Ok(self
            .data
            .read()
            .await
            .as_ref()
            .and_then(|data| data.get(key).cloned()))
    }

    pub async fn set(&self, key: &str, value: &str) -> Result<(), StoreError> {
        let mut data = self.data.write().await;
        self.load_locked(&mut data).await?;
        let mut updated = data.as_ref().cloned().unwrap_or_default();
        updated.insert(key.to_string(), value.to_string());
        self.persist(updated.clone()).await?;
        *data = Some(updated);
        Ok(())
    }

    pub async fn delete(&self, key: &str) -> Result<(), StoreError> {
        let mut data = self.data.write().await;
        self.load_locked(&mut data).await?;
        let mut updated = data.as_ref().cloned().unwrap_or_default();
        updated.remove(key);
        self.persist(updated.clone()).await?;
        *data = Some(updated);
        Ok(())
    }

    pub async fn all(&self) -> Result<HashMap<String, String>, StoreError> {
        if self.data.read().await.is_none() {
            let mut data = self.data.write().await;
            self.load_locked(&mut data).await?;
        }
        Ok(self.data.read().await.as_ref().cloned().unwrap_or_default())
    }
}

fn read_file(path: &str) -> HashMap<String, String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_file(path: &str, data: &HashMap<String, String>) -> Result<(), StoreError> {
    let text = serde_json::to_string_pretty(data).map_err(StoreError::Json)?;
    // Tạo thư mục cha nếu chưa có (vd bản cài mới chưa có data/) —
    // không thì mọi lần ghi đầu tiên đều lỗi "No such file or directory".
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let temp_path = format!("{path}.tmp");
    fs::write(&temp_path, text)?;
    fs::rename(temp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Store;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_path() -> PathBuf {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "jt-json-store-{}-{}.json",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[tokio::test]
    async fn set_get_and_fresh_store_use_persisted_cache() {
        let path = test_path();
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        store.set("key", "value").await.unwrap();
        assert_eq!(store.get("key").await.unwrap().as_deref(), Some("value"));

        let fresh_store = Store::new_json(&path_string);
        assert_eq!(
            fresh_store.get("key").await.unwrap().as_deref(),
            Some("value")
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn corrupt_file_loads_as_empty() {
        let path = test_path();
        std::fs::write(&path, "{corrupt").unwrap();
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        assert_eq!(store.get("key").await.unwrap(), None);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn set_creates_missing_parent_directories() {
        let base = test_path();
        let dir = base.with_extension("dir");
        let path = dir.join("nested").join("store.json");
        let path_string = path.to_string_lossy().to_string();
        assert!(!dir.exists());

        Store::new_json(&path_string).set("key", "value").await.unwrap();

        assert_eq!(
            Store::new_json(&path_string)
                .get("key")
                .await
                .unwrap()
                .as_deref(),
            Some("value")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
