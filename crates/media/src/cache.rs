//! Media cache trên đĩa — cache bytes media theo hash SHA-256 của URL.
//!
//! Dùng lại cho các lệnh tải media (hiện tại: /tiktok). JS có mediaCache
//! (core/mediaCache.js, cache theo content-hash, TTL mặc định 24h); bản
//! Rust này đơn giản hơn: key = SHA-256 của URL, file dữ liệu + file
//! metadata JSON (`<hex>` và `<hex>.json`) nằm cạnh nhau trong 1 thư mục.
//!
//! - TTL mặc định 24h (khớp JS `DEFAULT_TTL` 86400000ms).
//! - Giới hạn tổng dung lượng mặc định 500MB; khi vượt thì xóa file cũ
//!   nhất (theo thời gian tải) cho tới khi vừa.
//! - Ghi file kiểu temp + rename nên reader không bao giờ thấy file dở;
//!   lỗi cache (đĩa đầy, quyền...) không bao giờ làm hỏng lệnh gọi —
//!   `store` nuốt lỗi và vẫn trả đường dẫn dữ liệu.
//! - Thư mục mặc định: `$MEDIA_CACHE_DIR` nếu đặt, nếu không thì
//!   `temp_dir()/media_cache`.
//! - Đồng thời: nhiều task cùng store/lookup 1 URL chỉ ghi đè cùng 1
//!   file qua rename nguyên tử; dọn dẹp khi vượt giới hạn là best-effort.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// TTL mặc định: 24h — khớp JS `DEFAULT_TTL`.
pub const DEFAULT_TTL: Duration = Duration::from_secs(24 * 3600);
/// Giới hạn tổng dung lượng mặc định: 500MB.
pub const DEFAULT_MAX_BYTES: u64 = 500 * 1024 * 1024;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Thời điểm hiện tại (unix millis).
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Metadata 1 entry cache — lưu cạnh file dữ liệu (`<hex>.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CacheMeta {
    pub url: String,
    /// Thời điểm tải (unix millis) — dùng kiểm tra TTL + chọn file cũ nhất.
    pub downloaded_at_ms: u64,
    pub content_type: String,
    pub size: u64,
}

/// Cache media trên đĩa.
#[derive(Debug)]
pub struct MediaCache {
    root: PathBuf,
    ttl: Duration,
    max_bytes: u64,
}

impl MediaCache {
    /// Cache mới với thư mục `root`, TTL 24h, tối đa 500MB.
    pub fn new(root: PathBuf) -> Self {
        Self::with_config(root, DEFAULT_TTL, DEFAULT_MAX_BYTES)
    }

    /// Cache mới với TTL + giới hạn dung lượng tự chọn.
    pub fn with_config(root: PathBuf, ttl: Duration, max_bytes: u64) -> Self {
        Self {
            root,
            ttl,
            max_bytes,
        }
    }

    /// Thư mục gốc của cache.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Thư mục cache mặc định: `$MEDIA_CACHE_DIR` nếu đặt, nếu không
    /// thì `temp_dir()/media_cache`.
    pub fn default_root() -> PathBuf {
        match std::env::var("MEDIA_CACHE_DIR").or_else(|_| std::env::var("JT_MEDIA_CACHE_DIR")) {
            Ok(v) if !v.trim().is_empty() => PathBuf::from(v.trim()),
            _ => std::env::temp_dir().join("media_cache"),
        }
    }

    /// Key cache của 1 URL: SHA-256 hex (chữ thường) của chuỗi URL.
    pub fn key_for_url(url: &str) -> String {
        let mut h = Sha256::new();
        h.update(url.as_bytes());
        format!("{:x}", h.finalize())
    }

    fn data_path(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.root.join(format!("{key}.json"))
    }

    fn remove(&self, key: &str) {
        let _ = fs::remove_file(self.data_path(key));
        let _ = fs::remove_file(self.meta_path(key));
    }

    /// Tra cache: trúng và còn hạn thì trả đường dẫn file dữ liệu.
    /// Trượt (chưa có / hết hạn / meta hỏng / sai URL / thiếu file /
    /// sai dung lượng) thì xóa entry hỏng nếu có và trả `None`.
    pub fn lookup(&self, url: &str) -> Option<PathBuf> {
        let key = Self::key_for_url(url);
        let data = self.data_path(&key);
        // Meta đọc lỗi (chưa có / hỏng) → dọn cả entry mồ côi nếu có.
        let meta_raw = match fs::read(self.meta_path(&key)) {
            Ok(v) => v,
            Err(_) => {
                self.remove(&key);
                return None;
            }
        };
        let meta: CacheMeta = match serde_json::from_slice(&meta_raw) {
            Ok(m) => m,
            Err(_) => {
                self.remove(&key);
                return None;
            }
        };
        // Meta phải đúng URL (phòng va chạm hash / file bị sửa tay).
        if meta.url != url {
            self.remove(&key);
            return None;
        }
        // Hết hạn: downloaded_at + TTL < bây giờ.
        if meta
            .downloaded_at_ms
            .saturating_add(self.ttl.as_millis() as u64)
            < now_ms()
        {
            self.remove(&key);
            return None;
        }
        match fs::metadata(&data) {
            Ok(m) if m.len() == meta.size && meta.size > 0 => Some(data),
            _ => {
                self.remove(&key);
                None
            }
        }
    }

    /// Lưu bytes vào cache, trả đường dẫn file dữ liệu (dù ghi có lỗi
    /// hay không — caller vẫn dùng bytes trong bộ nhớ, cache chỉ là
    /// tối ưu phụ). Sau khi lưu thì dọn file cũ nhất nếu vượt giới hạn.
    pub fn store(&self, url: &str, bytes: &[u8], content_type: &str) -> PathBuf {
        let key = Self::key_for_url(url);
        let data = self.data_path(&key);
        if !bytes.is_empty() {
            let _ = fs::create_dir_all(&self.root);
            // Ghi file tạm rồi rename để reader không thấy file dở.
            let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let tmp = self
                .root
                .join(format!(".{key}.tmp-{}-{n}", std::process::id()));
            if fs::write(&tmp, bytes).is_ok() {
                if fs::rename(&tmp, &data).is_ok() {
                    let meta = CacheMeta {
                        url: url.to_string(),
                        downloaded_at_ms: now_ms(),
                        content_type: content_type.to_string(),
                        size: bytes.len() as u64,
                    };
                    let _ = fs::write(
                        self.meta_path(&key),
                        serde_json::to_vec(&meta).unwrap_or_default(),
                    );
                } else {
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
        self.enforce_limit();
        data
    }

    /// Tổng dung lượng các file dữ liệu trong thư mục cache (bỏ qua
    /// file meta `.json` và file tạm `.tmp-*`).
    pub fn total_bytes(&self) -> u64 {
        let mut total = 0u64;
        let Ok(entries) = fs::read_dir(&self.root) else {
            return 0;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".json") || name.contains(".tmp-") {
                continue;
            }
            if let Ok(m) = entry.metadata() {
                total = total.saturating_add(m.len());
            }
        }
        total
    }

    /// Xóa entry cũ nhất (theo `downloaded_at_ms`, hòa thì theo key).
    /// Trả `false` khi không còn entry nào để xóa.
    fn evict_oldest(&self) -> bool {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return false;
        };
        let mut oldest: Option<(u64, String)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy().to_string();
            let Some(key) = name.strip_suffix(".json") else {
                continue;
            };
            let Ok(meta_raw) = fs::read(entry.path()) else {
                continue;
            };
            let Ok(meta) = serde_json::from_slice::<CacheMeta>(&meta_raw) else {
                continue;
            };
            let cand = (meta.downloaded_at_ms, key.to_string());
            if oldest.as_ref().map_or(true, |o| cand < *o) {
                oldest = Some(cand);
            }
        }
        match oldest {
            Some((_, key)) => {
                self.remove(&key);
                true
            }
            None => false,
        }
    }

    /// Dọn file cũ nhất cho tới khi tổng dung lượng vừa giới hạn.
    fn enforce_limit(&self) {
        while self.total_bytes() > self.max_bytes {
            if !self.evict_oldest() {
                break;
            }
        }
    }
}

/// Cache mặc định toàn cục (thư mục `MediaCache::default_root()`).
/// `run_tiktok` dùng cache này; test/router muốn thư mục riêng thì
/// tự tạo `MediaCache` và gọi `run_tiktok_with_cache`.
static DEFAULT_CACHE: OnceLock<MediaCache> = OnceLock::new();

pub fn default_cache() -> &'static MediaCache {
    DEFAULT_CACHE.get_or_init(|| MediaCache::new(MediaCache::default_root()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "media_cache_test_{}_{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn read_meta(cache: &MediaCache, url: &str) -> CacheMeta {
        let key = MediaCache::key_for_url(url);
        let raw = fs::read(cache.meta_path(&key)).expect("phải có file meta");
        serde_json::from_slice(&raw).expect("meta phải parse được")
    }

    fn write_meta(cache: &MediaCache, meta: &CacheMeta) {
        let key = MediaCache::key_for_url(&meta.url);
        fs::write(
            cache.meta_path(&key),
            serde_json::to_vec(meta).expect("meta phải serialize được"),
        )
        .expect("phải ghi được meta");
    }

    #[test]
    fn key_for_url_khop_sha256_chuan() {
        // Vector kiểm tra chuẩn của SHA-256.
        assert_eq!(
            MediaCache::key_for_url(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            MediaCache::key_for_url("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 2 URL khác nhau → 2 key khác nhau, key chỉ gồm hex chữ thường.
        let a = MediaCache::key_for_url("https://cdn/v.mp4");
        let b = MediaCache::key_for_url("https://cdn/m.mp3");
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn store_roi_lookup_trung() {
        let root = tmp_root("hit");
        let cache = MediaCache::with_config(root.clone(), Duration::from_secs(3600), 1024 * 1024);
        let url = "https://cdn/v.mp4";
        let path = cache.store(url, b"VIDEO BYTES", "video/mp4");
        assert!(path.exists(), "file dữ liệu phải tồn tại");
        assert_eq!(fs::read(&path).unwrap(), b"VIDEO BYTES");
        let meta = read_meta(&cache, url);
        assert_eq!(meta.url, url);
        assert_eq!(meta.content_type, "video/mp4");
        assert_eq!(meta.size, 11);
        assert_eq!(cache.lookup(url), Some(path));
        assert_eq!(cache.total_bytes(), 11);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lookup_truot_khi_chua_co() {
        let root = tmp_root("miss");
        let cache = MediaCache::new(root.clone());
        assert_eq!(cache.lookup("https://cdn/chua-co.mp4"), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lookup_truot_khi_het_han_va_don_file_cu() {
        let root = tmp_root("expired");
        let cache = MediaCache::with_config(root.clone(), Duration::from_secs(3600), 1024 * 1024);
        let url = "https://cdn/cu.mp4";
        let path = cache.store(url, b"OLD", "video/mp4");
        // Giả lập entry quá hạn bằng cách sửa meta về quá khứ.
        let mut meta = read_meta(&cache, url);
        meta.downloaded_at_ms = now_ms().saturating_sub(3600 * 1000 + 1000);
        write_meta(&cache, &meta);
        assert_eq!(cache.lookup(url), None);
        assert!(!path.exists(), "file hết hạn phải bị dọn");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lookup_truot_khi_meta_hong() {
        let root = tmp_root("badmeta");
        let cache = MediaCache::with_config(root.clone(), Duration::from_secs(3600), 1024 * 1024);
        let url = "https://cdn/hong.mp4";
        let path = cache.store(url, b"DATA", "video/mp4");
        let key = MediaCache::key_for_url(url);
        fs::write(cache.meta_path(&key), b"{khong-phai-json").unwrap();
        assert_eq!(cache.lookup(url), None);
        assert!(!path.exists(), "file có meta hỏng phải bị dọn");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn vuot_dung_luong_thi_don_file_cu_nhat() {
        let root = tmp_root("evict");
        let cache = MediaCache::with_config(root.clone(), Duration::from_secs(3600), 100);
        let url_a = "https://cdn/a.mp4";
        let url_b = "https://cdn/b.mp4";
        cache.store(url_a, &[b'a'; 60], "video/mp4");
        // Đặt a già hơn b 60s để thứ tự "cũ nhất" chắc chắn.
        let mut meta_a = read_meta(&cache, url_a);
        meta_a.downloaded_at_ms = now_ms().saturating_sub(60_000);
        write_meta(&cache, &meta_a);
        cache.store(url_b, &[b'b'; 60], "video/mp4");
        // Tổng 120 > 100 → a (cũ nhất) bị xóa, b còn lại.
        assert_eq!(cache.lookup(url_a), None);
        assert!(cache.lookup(url_b).is_some());
        assert!(cache.total_bytes() <= 100);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn store_bytes_rong_khong_tao_file() {
        let root = tmp_root("empty");
        let cache = MediaCache::with_config(root.clone(), Duration::from_secs(3600), 1024 * 1024);
        let url = "https://cdn/rong.mp4";
        let path = cache.store(url, b"", "video/mp4");
        assert!(!path.exists(), "bytes rỗng không được cache");
        assert_eq!(cache.lookup(url), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn default_root_ton_trong_env() {
        // MEDIA_CACHE_DIR không đặt trong test → về temp_dir.
        let root = MediaCache::default_root();
        assert!(root.ends_with("media_cache"));
    }
}
