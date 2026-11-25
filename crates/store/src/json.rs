use std::collections::HashMap;
use std::fs;
use crate::StoreError;

fn read_file(path: &str) -> HashMap<String,String> {
    fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}
fn write_file(path: &str, data: &HashMap<String,String>) -> Result<(), StoreError> {
    let s = serde_json::to_string_pretty(data).map_err(StoreError::Json)?;
    // Tạo thư mục cha nếu chưa có (vd bản cài mới chưa có data/) —
    // không thì mọi lần ghi đầu tiên đều lỗi "No such file or directory"
    // (panel toggle anti/bot, /bot on, topchat đều ghi qua đây).
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, s)?;
    Ok(())
}
pub async fn get(path: &str, key: &str) -> Result<Option<String>, StoreError> { Ok(read_file(path).get(key).cloned()) }
pub async fn set(path: &str, key: &str, value: &str) -> Result<(), StoreError> { let mut d=read_file(path); d.insert(key.to_string(),value.to_string()); write_file(path,&d) }
pub async fn delete(path: &str, key: &str) -> Result<(), StoreError> { let mut d=read_file(path); d.remove(key); write_file(path,&d) }
pub async fn all(path: &str) -> Result<HashMap<String,String>, StoreError> { Ok(read_file(path)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn set_tao_thu_muc_cha_khi_chua_co() {
        let dir = std::env::temp_dir().join(format!(
            "store-json-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("sub").join("store.json");
        let p = path.to_str().unwrap();
        assert!(!dir.exists());
        set(p, "k", "v").await.unwrap();
        assert_eq!(get(p, "k").await.unwrap().as_deref(), Some("v"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
