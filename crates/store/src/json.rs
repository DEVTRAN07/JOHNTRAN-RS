use crate::StoreError;
use std::collections::HashMap;
use std::fs;
use tokio::sync::RwLock;

pub struct JsonStore {
    path: String,
    data: RwLock<Option<HashMap<String, String>>>,
    // Khóa nối tiếp các lần ghi: 2 set()/delete() chạy song song không
    // được tính `updated` từ cùng 1 snapshot rồi ghi đè lẫn nhau (mất
    // update). Giữ khóa này trong suốt lần ghi, NHƯNG RwLock write chỉ
    // cầm lúc clone/swap nhanh — lúc ghi file (persist) thì RwLock đã
    // thả nên get()/all() vẫn đọc được, không bị 1 lần ghi cả file
    // chặn mọi lệnh khác (trước đây write guard giữ xuyên suốt cả
    // spawn_blocking ghi file; flush topchat mỗi 2.5s ghi lại cả file
    // cho từng nhóm active nên càng nghẽn).
    write_serial: tokio::sync::Mutex<()>,
    // Chữ ký (mtime, độ dài) của file hỏng đã báo + thông báo lỗi đã log.
    // File hỏng thì lần đọc sau KHÔNG đọc/log/backup lại nữa cho tới khi
    // file đổi — nếu không mỗi tin nhắn tới đều spam log + sinh thêm
    // bản .corrupt. Chỉ áp dụng cho lỗi parse JSON (xem load_locked).
    corrupt_sig: std::sync::Mutex<Option<((u64, u32, u64), String)>>,
}

impl JsonStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            data: RwLock::new(None),
            write_serial: tokio::sync::Mutex::new(()),
            corrupt_sig: std::sync::Mutex::new(None),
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
            // File hỏng đã báo rồi và chưa đổi (cùng mtime + độ dài) thì
            // trả lại lỗi đã ghi, không đọc/log/backup lại lần nữa.
            if let Ok(meta) = fs::metadata(&path) {
                let sig = file_sig(&meta);
                let cached = self
                    .corrupt_sig
                    .lock()
                    .ok()
                    .and_then(|g| g.clone());
                if let Some((old_sig, msg)) = cached {
                    if old_sig == sig {
                        return Err(StoreError::Other(msg));
                    }
                }
            }
            let loaded = tokio::task::spawn_blocking(move || read_file(&path))
                .await
                .map_err(|e| StoreError::Other(format!("JSON store load task failed: {e}")))?;
            match loaded {
                Ok(map) => {
                    if let Ok(mut g) = self.corrupt_sig.lock() {
                        *g = None;
                    }
                    *data = Some(map);
                }
                Err(e) => {
                    // Chỉ ghi nhớ lỗi parse JSON: lỗi IO (vd mất quyền
                    // đọc) có thể hết khi sửa quyền mà mtime không đổi,
                    // nên lần sau vẫn phải thử đọc lại.
                    if let StoreError::Json(_) = e {
                        if let Ok(meta) = fs::metadata(&self.path) {
                            let msg = format!(
                                "JSON store file is corrupt and was preserved, refusing to load/overwrite it: {} ({e})",
                                self.path
                            );
                            if let Ok(mut g) = self.corrupt_sig.lock() {
                                *g = Some((file_sig(&meta), msg));
                            }
                        }
                    }
                    return Err(e);
                }
            }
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
        // Nối tiếp các lần ghi (xem write_serial) để không mất update;
        // RwLock write chỉ cầm lúc tính snapshot, thả ra trước khi ghi
        // file, cầm lại lúc swap — get() không bị chặn trong lúc persist.
        let _w = self.write_serial.lock().await;
        let updated = {
            let mut data = self.data.write().await;
            // load_locked lỗi (vd file hỏng) thì trả lỗi NGAY tại đây, chưa
            // ghi gì cả: không bao giờ ghi đè file hỏng bằng dữ liệu mới,
            // và cache trong RAM vẫn là None để lần sau thử đọc lại.
            self.load_locked(&mut data).await?;
            let mut updated = data.as_ref().cloned().unwrap_or_default();
            updated.insert(key.to_string(), value.to_string());
            updated
        };
        self.persist(updated.clone()).await?;
        *self.data.write().await = Some(updated);
        Ok(())
    }

    pub async fn delete(&self, key: &str) -> Result<(), StoreError> {
        // Như set(): ghi nối tiếp, RwLock write không giữ xuyên persist.
        let _w = self.write_serial.lock().await;
        let updated = {
            let mut data = self.data.write().await;
            // Như set(): load lỗi thì từ chối ghi, không ghi đè file hỏng.
            self.load_locked(&mut data).await?;
            let mut updated = data.as_ref().cloned().unwrap_or_default();
            updated.remove(key);
            updated
        };
        self.persist(updated.clone()).await?;
        *self.data.write().await = Some(updated);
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

/// Đọc toàn bộ file store.
///
/// Chính sách khi file có vấn đề — KHÔNG bao giờ lặng lẽ coi như rỗng:
/// - Chưa có file (lần chạy đầu): `Ok` rỗng, không báo lỗi giả.
/// - File rỗng / chỉ có khoảng trắng: `Ok` rỗng (như file mới tạo).
/// - File tồn tại nhưng đọc không được (vd mất quyền): `Err(Io)`, log
///   cảnh báo, file giữ nguyên, không ghi đè.
/// - File tồn tại nhưng parse JSON lỗi (vd ghi dở do crash, cắt ngang):
///   log cảnh báo rõ ràng, giữ lại bản hỏng thành
///   `<file>.corrupt.<unix-secs>` để cứu được, rồi `Err(Json)`.
///   Lỗi này lan lên `load_locked` nên `get`/`all` lỗi và `set`/`delete`
///   bị từ chối — lần ghi tiếp theo không bao giờ xuất phát từ dữ liệu
///   rỗng ghi đè lên file hỏng.
///
/// Lỗi ở MỘT thread riêng (giá trị của thread đó không phải JSON
/// ThreadData hợp lệ) không tới được đây: giá trị trong file là chuỗi
/// thô nên outer JSON vẫn parse được, `threads::get_data` của thread
/// đó lỗi riêng còn các thread khác đọc bình thường.
fn read_file(path: &str) -> Result<HashMap<String, String>, StoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => {
            eprintln!(
                "[store] WARNING: cannot read JSON store file {path}: {e}; refusing to treat it as empty (file left untouched, no data lost yet)"
            );
            return Err(StoreError::Io(e));
        }
    };
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(HashMap::new());
    }
    match serde_json::from_slice::<HashMap<String, String>>(&bytes) {
        Ok(map) => Ok(map),
        Err(e) => {
            match preserve_corrupt_file(path, &bytes) {
                Some(backup) => eprintln!(
                    "[store] WARNING: JSON store file is CORRUPT, refusing to load it as empty: {path}: {e}. Corrupt file preserved at {} — restore it (or delete it to start fresh) before the bot can write again.",
                    backup.display()
                ),
                None => eprintln!(
                    "[store] WARNING: JSON store file is CORRUPT, refusing to load it as empty: {path}: {e}. FAILED to preserve a backup copy — file left untouched, fix it manually."
                ),
            }
            Err(StoreError::Json(e))
        }
    }
}

/// Giữ lại bản hỏng thành `<file>.corrupt.<unix-secs>` (thêm `.N` nếu
/// trùng giây). Nếu đã có bản backup cùng nội dung thì dùng lại bản đó
/// để không sinh ra hàng loạt file giống nhau mỗi lần đọc lại.
fn preserve_corrupt_file(path: &str, bytes: &[u8]) -> Option<std::path::PathBuf> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let path = std::path::Path::new(path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let name = path.file_name()?.to_string_lossy().into_owned();
    let prefix = format!("{name}.corrupt.");
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            if fname.starts_with(&prefix) {
                if let Ok(existing) = fs::read(entry.path()) {
                    if existing == bytes {
                        return Some(entry.path());
                    }
                }
            }
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for n in 0..100u32 {
        let candidate = if n == 0 {
            parent.join(format!("{prefix}{secs}"))
        } else {
            parent.join(format!("{prefix}{secs}.{n}"))
        };
        if candidate.exists() {
            continue;
        }
        return match fs::write(&candidate, bytes) {
            Ok(()) => Some(candidate),
            Err(_) => None,
        };
    }
    None
}

/// Chữ ký để nhận ra "vẫn đúng file hỏng đã báo": (mtime secs, nanos,
/// độ dài). Operator sửa/khôi phục file thì mtime hoặc độ dài đổi nên
/// lần đọc sau sẽ thử lại thay vì trả lỗi đã ghi nhớ.
fn file_sig(meta: &fs::Metadata) -> (u64, u32, u64) {
    match meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    {
        Some(d) => (d.as_secs(), d.subsec_nanos(), meta.len()),
        None => (0, 0, meta.len()),
    }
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
    async fn corrupt_file_errors_and_is_preserved() {
        let path = test_path();
        std::fs::write(&path, "{corrupt").unwrap();
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        // Đọc phải LỖI, không được lặng lẽ coi như rỗng.
        assert!(store.get("key").await.is_err());
        assert!(store.all().await.is_err());
        // File hỏng vẫn nguyên vẹn, không bị ghi đè...
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{corrupt");
        // ...và đã có đúng 1 bản backup .corrupt giữ đúng nội dung
        // (lần đọc thứ 2 ở trên không được sinh thêm bản nữa).
        let parent = path.parent().unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let backups: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{name}.corrupt."))
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(backups[0].path()).unwrap(), b"{corrupt");
        // Ghi tiếp phải bị TỪ CHỐI, không được ghi đè file hỏng bằng
        // dữ liệu mới (đó là lúc mất toàn bộ cờ bot_enabled/anti).
        assert!(store.set("key", "value").await.is_err());
        assert!(store.delete("key").await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{corrupt");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(backups[0].path()).unwrap();
    }

    #[tokio::test]
    async fn corrupt_file_recovers_after_operator_restores_it() {
        let path = test_path();
        std::fs::write(&path, "{corrupt").unwrap();
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        assert!(store.get("key").await.is_err());
        // Operator khôi phục file hợp lệ (mtime/độ dài đổi) -> đọc lại được.
        std::fs::write(&path, r#"{"key": "value"}"#).unwrap();
        assert_eq!(
            store.get("key").await.unwrap().as_deref(),
            Some("value")
        );
        store.set("key2", "v2").await.unwrap();
        assert_eq!(
            store.get("key2").await.unwrap().as_deref(),
            Some("v2")
        );
        // Dọn file hỏng đã backup.
        let parent = path.parent().unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        for e in std::fs::read_dir(parent).unwrap().flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{name}.corrupt."))
            {
                std::fs::remove_file(e.path()).unwrap();
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn missing_file_starts_empty_without_error() {
        let path = test_path();
        assert!(!path.exists());
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        assert_eq!(store.get("key").await.unwrap(), None);
        assert!(!path.exists(), "doc khong duoc tu tao file");
        store.set("key", "value").await.unwrap();
        assert_eq!(
            store.get("key").await.unwrap().as_deref(),
            Some("value")
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn empty_file_starts_empty() {
        let path = test_path();
        std::fs::write(&path, "").unwrap();
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        assert_eq!(store.get("key").await.unwrap(), None);
        store.set("key", "value").await.unwrap();
        assert_eq!(
            store.get("key").await.unwrap().as_deref(),
            Some("value")
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn one_bad_thread_value_does_not_poison_other_threads() {
        // 1 thread có giá trị không phải JSON ThreadData hợp lệ: outer
        // JSON vẫn đọc được, thread đó lỗi riêng, thread khác bình thường.
        let path = test_path();
        std::fs::write(
            &path,
            r#"{"good": "{\"bot_enabled\":true}", "bad": "{oops"}"#,
        )
        .unwrap();
        let path_string = path.to_string_lossy().to_string();
        let store = Store::new_json(&path_string);
        assert_eq!(store.all().await.unwrap().len(), 2);
        assert_eq!(
            crate::threads::get_data(&store, "good")
                .await
                .unwrap()
                .bot_enabled,
            Some(true)
        );
        assert!(crate::threads::get_data(&store, "bad").await.is_err());
        // Thread tốt vẫn đọc được sau khi thread hỏng lỗi.
        assert_eq!(
            crate::threads::get_data(&store, "good")
                .await
                .unwrap()
                .bot_enabled,
            Some(true)
        );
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
