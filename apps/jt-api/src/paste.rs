//! Paste: `POST /paste` -> `{id, url}`, `GET /p/:id` -> raw text.
//! RAM-only (mất khi restart), id ngẫu nhiên 24 ký tự hex (đoán không nổi),
//! giới hạn kích thước + TTL + số mục tối đa.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_id() -> String {
    // /dev/urandom có sẵn trên macOS + Linux (máy chủ + VM).
    let mut buf = [0u8; 12];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| {
            use std::io::Read;
            f.read_exact(&mut buf)
        })
        .is_ok();
    if !ok {
        // Fallback: nanos + pid (vẫn đủ khó đoán cho paste nội bộ).
        let n = now_unix().wrapping_mul(1_000_000_000)
            ^ (std::process::id() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        buf[..8].copy_from_slice(&n.to_le_bytes());
        buf[8..].copy_from_slice(&(n >> 32).to_le_bytes()[..4]);
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

struct Entry {
    text: String,
    expires_at: u64,
    inserted_at: u64,
}

pub struct PasteStore {
    map: Mutex<HashMap<String, Entry>>,
    max_entries: usize,
    default_ttl_secs: u64,
    max_ttl_secs: u64,
}

impl PasteStore {
    pub fn new(max_entries: usize, default_ttl_secs: u64, max_ttl_secs: u64) -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            max_entries,
            default_ttl_secs,
            max_ttl_secs,
        }
    }

    /// Lưu text, trả (id, expires_at). TTL yêu cầu vượt max thì kẹp về max.
    pub fn save(&self, text: String, ttl_secs: Option<u64>) -> (String, u64) {
        let ttl = ttl_secs
            .unwrap_or(self.default_ttl_secs)
            .clamp(60, self.max_ttl_secs);
        let expires_at = now_unix() + ttl;
        let id = random_id();
        let mut map = self.map.lock().unwrap();
        // Dọn hết hạn trước, rồi đuổi mục cũ nhất nếu đầy.
        map.retain(|_, e| e.expires_at > now_unix());
        if map.len() >= self.max_entries {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, e)| e.inserted_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(
            id.clone(),
            Entry { text, expires_at, inserted_at: now_unix() },
        );
        (id, expires_at)
    }

    pub fn get(&self, id: &str) -> Option<String> {
        let mut map = self.map.lock().unwrap();
        match map.get(id) {
            Some(e) if e.expires_at > now_unix() => Some(e.text.clone()),
            Some(_) => {
                map.remove(id);
                None
            }
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_get_va_id_kho_doan() {
        let s = PasteStore::new(10, 3600, 86400);
        let (id, exp) = s.save("hello paste".to_string(), None);
        assert_eq!(id.len(), 24);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(exp > now_unix());
        assert_eq!(s.get(&id).as_deref(), Some("hello paste"));
        assert!(s.get("000000000000000000000000").is_none());
    }

    #[test]
    fn het_han_thi_404() {
        let s = PasteStore::new(10, 3600, 86400);
        // TTL yêu cầu 1s -> clamp tối thiểu 60s nên không test hết hạn
        // bằng save(); chèn trực tiếp entry đã hết hạn qua save + sửa map.
        let (id, _) = s.save("x".to_string(), Some(60));
        {
            let mut map = s.map.lock().unwrap();
            map.get_mut(&id).unwrap().expires_at = now_unix() - 1;
        }
        assert!(s.get(&id).is_none());
    }
}
