//! Paste riêng trên chính server HTTP của bot (thay dich vu paste ngoai).
//!
//! - `POST /paste` — body là text thuần (hoặc form `content=...`, hoặc
//!   JSON `{"content": "..."}`); trả JSON `{"id": "...", "url": "..."}`.
//! - `GET /paste` — JSON trạng thái (`{"status":"ok","service":"paste",...}`),
//!   để /checkapi probe liveness.
//! - `GET /paste/{id}` — trả raw text (`text/plain`); chấp nhận hậu tố
//!   `.txt`.
//!
//! Lưu trữ RAM-only (như token game 24h, mất khi restart), TTL 7 ngày,
//! tối đa 1 MiB/paste và 1000 paste.
//! Id 22 ký tự base64url từ `/dev/urandom` (khó đoán), không dùng dep mới.

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Nội dung tối đa mỗi paste: 1 MiB.
pub const PASTE_MAX_BYTES: usize = 1_048_576;
/// Paste sống 7 ngày rồi hết hạn.
pub const PASTE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Tối đa số paste giữ trong RAM; vượt thì xóa paste cũ nhất.
pub const PASTE_MAX_ENTRIES: usize = 1000;

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteError {
    TooLarge,
}

impl PasteError {
    pub fn message(self) -> &'static str {
        match self {
            PasteError::TooLarge => "Noi dung qua lon (toi da 1 MiB)",
        }
    }
}

struct PasteEntry {
    content: String,
    created: SystemTime,
}

/// Kho paste RAM-only, thread-safe (health server + lệnh /adc cùng process).
#[derive(Clone, Default)]
pub struct PasteStore {
    inner: Arc<Mutex<HashMap<String, PasteEntry>>>,
}

impl PasteStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lưu text, trả id mới. Quá 1 MiB → [`PasteError::TooLarge`].
    /// Trước khi lưu: xóa paste hết hạn; nếu vẫn đầy thì xóa paste cũ nhất.
    pub fn store(&self, content: String) -> Result<String, PasteError> {
        if content.len() > PASTE_MAX_BYTES {
            return Err(PasteError::TooLarge);
        }
        let id = new_paste_id();
        self.insert(
            id.clone(),
            PasteEntry {
                content,
                created: SystemTime::now(),
            },
        );
        Ok(id)
    }

    /// Chèn 1 entry (dùng chung cho `store` và test): xóa hết hạn trước,
    /// đầy thì xóa paste cũ nhất.
    fn insert(&self, id: String, entry: PasteEntry) {
        let mut map = lock(&self.inner);
        purge_expired(&mut map);
        if map.len() >= PASTE_MAX_ENTRIES {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, e)| e.created)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(id, entry);
    }

    /// Đọc paste theo id; hết hạn hoặc không có → `None`.
    pub fn get(&self, id: &str) -> Option<String> {
        let mut map = lock(&self.inner);
        let entry = map.get(id)?;
        if entry.created.elapsed().unwrap_or(Duration::ZERO) >= PASTE_TTL {
            map.remove(id);
            return None;
        }
        Some(entry.content.clone())
    }

    /// Số paste đang giữ (đã trừ hết hạn).
    pub fn len(&self) -> usize {
        let mut map = lock(&self.inner);
        purge_expired(&mut map);
        map.len()
    }

    #[cfg(test)]
    fn store_with_created(&self, content: String, created: SystemTime) -> String {
        let id = new_paste_id();
        self.insert(id.clone(), PasteEntry { content, created });
        id
    }
}

fn lock<'a, T>(m: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn purge_expired(map: &mut HashMap<String, PasteEntry>) {
    map.retain(|_, e| e.created.elapsed().unwrap_or(Duration::ZERO) < PASTE_TTL);
}

/// Id 22 ký tự base64url (16 byte ngẫu nhiên = 128 bit, khó đoán).
/// Nguồn entropy: `/dev/urandom`; đọc lỗi thì trộn thời gian + pid +
/// counter rồi băm (fallback, vẫn khác nhau mỗi lần gọi).
pub fn new_paste_id() -> String {
    let mut bytes = [0u8; 16];
    // File::open + read_exact: chỉ đọc đúng 16 byte. (fs::read sẽ đọc
    // tới EOF mà /dev/urandom không bao giờ EOF → treo/ăn RAM.)
    let got = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes).map(|()| 16))
        .unwrap_or(0);
    if got < 16 {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let c = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut seed = nanos as u64 ^ ((std::process::id() as u64) << 32) ^ c.wrapping_mul(0x9e3779b97f4a7c15);
        for b in bytes.iter_mut().skip(got) {
            // xorshift64* — đủ trộn cho fallback, không dùng làm mật mã.
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            seed = seed.wrapping_mul(0x2545F4914F6CDD1D);
            *b = (seed >> 32) as u8;
        }
    }
    base64url_22(&bytes)
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Mã hóa 16 byte thành 22 ký tự base64url (không padding).
fn base64url_22(bytes: &[u8; 16]) -> String {
    let mut out = String::with_capacity(22);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        let take = match chunk.len() {
            1 => 2,
            2 => 3,
            _ => 4,
        };
        for i in 0..take {
            out.push(B64URL[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

/// Giải mã body POST: form `content=...` (url-encoded) hoặc JSON
/// `{"content": "..."}`; còn lại coi toàn bộ body là text thuần.
pub fn decode_paste_body(content_type: &str, body: &[u8]) -> Option<String> {
    let ct = content_type.to_lowercase();
    if ct.contains("application/x-www-form-urlencoded") {
        let text = String::from_utf8_lossy(body);
        for pair in text.split('&') {
            if let Some(v) = pair.strip_prefix("content=") {
                return Some(percent_decode(v));
            }
        }
        return None;
    }
    if ct.contains("application/json") {
        let v: serde_json::Value = serde_json::from_slice(body).ok()?;
        return v.get("content")?.as_str().map(|s| s.to_string());
    }
    Some(String::from_utf8_lossy(body).into_owned())
}

/// Giải mã percent-encoding (`%XX`, `+` → space) cho form POST.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = |c: u8| match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    b'A'..=b'F' => Some(c - b'A' + 10),
                    _ => None,
                };
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h << 4) | l);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luu_va_doc_lai_1_paste() {
        let store = PasteStore::new();
        let id = store.store("hello paste".to_string()).unwrap();
        assert_eq!(id.len(), 22);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_eq!(store.get(&id).as_deref(), Some("hello paste"));
        assert_eq!(store.len(), 1);
        assert_eq!(store.get("khong-co-id-nay"), None);
    }

    #[test]
    fn id_ngau_nhien_khac_nhau() {
        let store = PasteStore::new();
        let a = store.store("a".to_string()).unwrap();
        let b = store.store("b".to_string()).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn qua_1mib_bi_tu_choi() {
        let store = PasteStore::new();
        let big = "x".repeat(PASTE_MAX_BYTES + 1);
        assert_eq!(store.store(big), Err(PasteError::TooLarge));
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn het_han_7_ngay_doc_lai_none() {
        let store = PasteStore::new();
        let old = SystemTime::now() - PASTE_TTL - Duration::from_secs(1);
        let id = store.store_with_created("cu".to_string(), old);
        assert_eq!(store.get(&id), None);
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn vuot_1000_paste_xoa_cu_nhat() {
        let store = PasteStore::new();
        let base = SystemTime::now() - Duration::from_secs(10);
        let first = store.store_with_created("dau".to_string(), base);
        for i in 0..PASTE_MAX_ENTRIES {
            let t = base + Duration::from_secs(i as u64 + 1);
            store.store_with_created(format!("p{i}"), t);
        }
        assert_eq!(store.len(), PASTE_MAX_ENTRIES);
        assert_eq!(store.get(&first), None, "paste cu nhat phai bi xoa");
    }

    #[test]
    fn decode_body_3_dang() {
        assert_eq!(
            decode_paste_body("text/plain", b"abc"),
            Some("abc".to_string())
        );
        assert_eq!(
            decode_paste_body(
                "application/x-www-form-urlencoded",
                b"content=hello+world%21&syntax=text"
            ),
            Some("hello world!".to_string())
        );
        assert_eq!(
            decode_paste_body("application/json", br#"{"content": "x"}"#),
            Some("x".to_string())
        );
        assert_eq!(
            decode_paste_body("application/x-www-form-urlencoded", b"syntax=text"),
            None
        );
    }
}
