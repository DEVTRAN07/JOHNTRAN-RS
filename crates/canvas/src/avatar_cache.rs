//! Avatar download cache — port của JS `avatarCache` (core/canvas/menu.js).
//!
//! # Vấn đề nó sửa (audit Phase 2, lệch 1.4)
//! `menu_spec` đưa URL avatar (`"requesterAvatarUrl"`), nhưng `render.rs`
//! chỉ đọc đường dẫn file local (`"requesterAvatarPath"`) và không code Rust
//! nào điền trường đó, nên `draw_avatar` luôn rơi về monogram. Bản JS thì
//! tải thật qua `avatarCache.getAvatar(url)` (chỉ fallback monogram khi
//! không có ảnh). Module này là phần tải ảnh còn thiếu đó.
//!
//! # API
//! ```rust
//! use canvas::avatar_cache::avatar_path_for_url;
//!
//! // Trả `Some(path)` tới file ảnh local trong thư mục cache, hoặc `None`
//! // khi URL sai / tải lỗi / nội dung không phải ảnh (bên gọi giữ nguyên
//! // fallback monogram như hiện tại).
//! let path = avatar_path_for_url("https://example.com/avatar.jpg");
//! ```
//!
//! # Cách worker Wave 2 nối vào (router / requester_profile)
//! Trong chỗ build spec (nơi hiện điền `"requesterAvatarUrl"`), gọi helper
//! này rồi điền thêm trường `*AvatarPath` tương ứng:
//!
//! ```text
//! requesterAvatarUrl -> avatar_path_for_url(url) -> "requesterAvatarPath"
//! member avatar URL  -> avatar_path_for_url(url) -> "memberAvatarPath"
//! bot avatar URL     -> avatar_path_for_url(url) -> "botAvatar" (đường dẫn local)
//! ```
//!
//! Nghĩa là: URL vẫn giữ trong spec để debug, còn trường `*Path` mới là
//! thứ `render.rs` (`draw_avatar` / `load_local_image`) đọc. Không sửa
//! `render.rs` trong bước này.
//!
//! # Chi tiết vận hành
//! - Thư mục cache: `std::env::temp_dir()/johntran-avatar-cache`
//!   (VD macOS `~/Library/Caches/...` qua `$TMPDIR`, Linux `/tmp/...`).
//!   Chọn `temp_dir()` vì avatar là dữ liệu phái sinh, tải lại được, không
//!   cần backup cùng `data/` của bot.
//! - Key cache: FNV-1a 64-bit hex của URL (ổn định, không cần thêm dep).
//!   File cache: `<hash>.<ext>` với ext suy từ magic bytes (`jpg`/`png`/
//!   `webp`/`gif`).
//! - TTL: file cache còn hạn 24h thì trả lại ngay, không tải lại.
//! - Timeout tải: 8s (`--max-time`), connect tối đa 3s.
//! - Giới hạn kích thước: 2 MiB (`curl --max-filesize` + kiểm tra lại sau
//!   khi tải).
//! - Chỉ chấp nhận nội dung ảnh: kiểm tra magic bytes JPEG/PNG/WebP/GIF,
//!   và với PNG/JPEG decode thử bằng crate `image` đã có trong workspace.
//!   WebP/GIF chỉ kiểm tra magic bytes (crate `image` ở đây chưa bật
//!   feature `webp`/`gif`, và `render.rs` cũng chưa decode được chúng —
//!   avatar WebP/GIF vẫn fallback monogram ở bước render cho tới khi bật
//!   feature; xem mục "Giới hạn" dưới).
//! - Lỗi bất kỳ (URL sai, mạng lỗi, hết timeout, sai định dạng, quá lớn)
//!   đều trả `None`, không panic, không treo.
//!
//! # Transport: `curl` subprocess — vì sao không phải reqwest
//! Task bước này chỉ cho tạo file này + 1 dòng `pub mod` trong `lib.rs`,
//! không được sửa `Cargo.toml`, nên không thể khai báo thêm dependency
//! Rust (dù `reqwest` đã có sẵn trong workspace). HTTPS bằng std thuần
//! là không thể (cần TLS), nên tải qua binary `curl` hệ thống
//! (`curl -fsSL --proto =http,https --max-time 8 --max-filesize 2M`).
//! macOS kèm sẵn `curl`; VPS Linux thường có sẵn (nếu chưa có: cài
//! `curl` rồi chạy bot). Nếu máy không có `curl` thì helper trả `None`
//! (bot vẫn chạy, avatar fallback monogram). Follow-up nên làm: thêm
//! `reqwest` (blocking, rustls-tls — đã có trong workspace) vào
//! `crates/canvas/Cargo.toml` và thay transport bằng reqwest để bỏ phụ
//! thuộc vào binary ngoài.
//!
//! # Giới hạn đã biết
//! - `image` trong crate `canvas` chỉ bật feature `png` + `jpeg`, nên
//!   avatar WebP/GIF tuy được cache nhưng `load_local_image` ở `render.rs`
//!   vẫn decode lỗi -> monogram. Avatar Zalo thực tế thường là JPEG nên
//!   trường hợp này hiếm; muốn hết hẳn thì bật thêm feature `webp` cho
//!   crate `image` trong `crates/canvas/Cargo.toml` (follow-up).
//! - Cache không tự dọn theo lịch: gọi [`prune_avatar_cache`] định kỳ
//!   (VD mỗi lần bot khởi động) để xóa file hết hạn và giữ tổng dung
//!   lượng <= 50 MiB (xóa file cũ nhất trước).
//! - `file://` URL được hỗ trợ (copy file local vào cache) — chủ yếu để
//!   test offline và để dùng avatar local nếu sau này cần.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Thư mục cache avatar (con của `std::env::temp_dir()`).
pub const AVATAR_CACHE_DIR_NAME: &str = "johntran-avatar-cache";

/// File cache còn hạn trong 24h thì dùng lại, không tải lại.
pub const CACHE_TTL_SECS: u64 = 24 * 3600;

/// Timeout tải một avatar (giây).
pub const DOWNLOAD_TIMEOUT_SECS: u64 = 8;

/// Kích thước tối đa của một file avatar (2 MiB).
pub const MAX_AVATAR_BYTES: u64 = 2 * 1024 * 1024;

/// Tổng dung lượng tối đa của cả thư mục cache (50 MiB).
pub const MAX_CACHE_BYTES: u64 = 50 * 1024 * 1024;

/// Số đếm để đặt tên file tạm duy nhất trong cùng tiến trình.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Thư mục cache avatar mặc định.
pub fn avatar_cache_dir() -> PathBuf {
    std::env::temp_dir().join(AVATAR_CACHE_DIR_NAME)
}

/// Tải avatar từ `url` về file local (có cache), trả đường dẫn file.
///
/// - `http://` / `https://`: tải qua `curl` (xem doc đầu file).
/// - `file://`: copy file local vào cache (hữu ích cho test/offline).
/// - URL sai / tải lỗi / không phải ảnh / quá lớn -> `None`.
///
/// Hàm sync, tự quản lý thư mục cache, không panic với input xấu.
pub fn avatar_path_for_url(url: &str) -> Option<PathBuf> {
    avatar_path_for_url_in(url, &avatar_cache_dir())
}

/// Xóa toàn bộ file trong thư mục cache avatar. Bỏ qua lỗi.
pub fn clear_avatar_cache() {
    clear_avatar_cache_in(&avatar_cache_dir());
}

/// Dọn cache: xóa file hết hạn (quá [`CACHE_TTL_SECS`]) và, nếu tổng dung
/// lượng còn vượt [`MAX_CACHE_BYTES`], xóa file cũ nhất trước cho tới khi
/// vừa giới hạn. Bỏ qua lỗi. Nên gọi mỗi lần bot khởi động.
pub fn prune_avatar_cache() {
    prune_avatar_cache_in(&avatar_cache_dir(), CACHE_TTL_SECS, MAX_CACHE_BYTES);
}

/// Tổng dung lượng (byte) hiện tại của thư mục cache. Lỗi -> 0.
pub fn avatar_cache_size_bytes() -> u64 {
    cache_size_bytes(&avatar_cache_dir())
}

/// FNV-1a 64-bit hex của URL — key cache ổn định, không cần thêm dep.
/// (Dùng FNV thay `DefaultHasher` vì hash của std không đảm bảo ổn định
/// giữa các phiên bản Rust; key cache đổi cũng chỉ gây miss cache.)
fn cache_key(url: &str) -> String {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let mut hash = FNV_OFFSET;
    for b in url.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!("{hash:016x}")
}

/// Kiểm tra URL hợp lệ cho việc tải: chỉ `http(s)://` hoặc `file://`,
/// phần còn lại không rỗng, không chứa ký tự trắng/ký tự điều khiển
/// (chống option-injection khi truyền cho `curl`).
fn normalize_url(url: &str) -> Option<&str> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("file://"))?;
    if rest.is_empty() || !rest.chars().all(|c| !c.is_whitespace() && !c.is_control()) {
        return None;
    }
    Some(url)
}

/// Magic bytes -> (định dạng, đuôi file). Chỉ chấp nhận nội dung ảnh.
fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("jpg")
    } else if bytes.len() >= 8 && bytes[..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A] {
        Some("png")
    } else if bytes.len() >= 12
        && &bytes[..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP"
    {
        Some("webp")
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some("gif")
    } else {
        None
    }
}

/// Kiểm tra bytes có phải ảnh hợp lệ không: magic bytes đúng định dạng,
/// và với PNG/JPEG thì decode thử bằng crate `image` (đã có sẵn).
/// WebP/GIF chỉ kiểm tra magic bytes (xem "Giới hạn" ở doc đầu file).
fn valid_image_bytes(bytes: &[u8]) -> Option<&'static str> {
    let ext = image_extension(bytes)?;
    match ext {
        "png" | "jpg" => {
            // Decode thử: ảnh hỏng header thì loại ngay tại đây.
            if image::load_from_memory(bytes).is_err() {
                return None;
            }
            Some(ext)
        }
        _ => Some(ext),
    }
}

/// File cache còn hạn không (mtime trong TTL).
fn is_fresh(path: &Path, ttl_secs: u64) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(mtime) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(mtime)
        .map(|age| age.as_secs() < ttl_secs)
        .unwrap_or(false)
}

/// Tìm file cache còn hạn cho `key` trong `dir` (tên `<key>.<ext>`).
fn find_fresh_cached(dir: &Path, key: &str, ttl_secs: u64) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some((stem, _ext)) = name.rsplit_once('.') {
            if stem == key {
                let path = entry.path();
                if is_fresh(&path, ttl_secs) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Tên file tạm duy nhất trong `dir` (ghi xong rồi rename về tên cuối).
fn tmp_path(dir: &Path) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{n}", std::process::id()))
}

/// Tải URL http(s) bằng `curl` vào `dest`. Trả `true` khi curl exit 0
/// và file đích tồn tại, không rỗng.
fn curl_download(url: &str, dest: &Path) -> bool {
    let status = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "--connect-timeout",
            "3",
            "--max-time",
            &DOWNLOAD_TIMEOUT_SECS.to_string(),
            "--max-filesize",
            &MAX_AVATAR_BYTES.to_string(),
            "-A",
            "johntran-bot/1.0",
            "-o",
        ])
        .arg(dest)
        .arg("--")
        .arg(url)
        .status();
    match status {
        Ok(s) if s.success() => dest
            .metadata()
            .map(|m| m.len() > 0)
            .unwrap_or(false),
        _ => false,
    }
}

/// Ghi `bytes` đã validate vào cache (qua file tạm + rename atomically).
/// Trả đường dẫn file cache, hoặc `None` khi ghi/validate lỗi.
fn store_bytes(dir: &Path, key: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_AVATAR_BYTES {
        return None;
    }
    let ext = valid_image_bytes(bytes)?;
    if fs::create_dir_all(dir).is_err() {
        return None;
    }
    let dest = dir.join(format!("{key}.{ext}"));
    let tmp = tmp_path(dir);
    let stored = (|| {
        let mut f = fs::File::create(&tmp).ok()?;
        f.write_all(bytes).ok()?;
        f.sync_all().ok()?;
        drop(f);
        fs::rename(&tmp, &dest).ok()?;
        Some(dest.clone())
    })();
    if stored.is_none() {
        let _ = fs::remove_file(&tmp);
    }
    stored
}

/// Đọc file local (dùng cho `file://`): trả bytes nếu đọc được.
/// `file:///abs/path` -> `/abs/path`.
fn read_local_file(url: &str) -> Option<Vec<u8>> {
    let raw = url.strip_prefix("file://")?;
    if raw.is_empty() {
        return None;
    }
    fs::read(raw).ok()
}

/// Core logic với thư mục cache chỉ định (public API dùng thư mục mặc
/// định; test dùng thư mục riêng để không đụng cache thật).
fn avatar_path_for_url_in(url: &str, dir: &Path) -> Option<PathBuf> {
    let url = normalize_url(url)?;
    let key = cache_key(url);
    if let Some(hit) = find_fresh_cached(dir, &key, CACHE_TTL_SECS) {
        return Some(hit);
    }
    if url.starts_with("file://") {
        let bytes = read_local_file(url)?;
        return store_bytes(dir, &key, &bytes);
    }
    if fs::create_dir_all(dir).is_err() {
        return None;
    }
    let tmp = tmp_path(dir);
    let ok = curl_download(url, &tmp);
    if !ok {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    let bytes = fs::read(&tmp).ok();
    let _ = fs::remove_file(&tmp);
    let bytes = bytes?;
    store_bytes(dir, &key, &bytes)
}

fn clear_avatar_cache_in(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn cache_size_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

fn prune_avatar_cache_in(dir: &Path, ttl_secs: u64, max_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let expired = now
            .duration_since(mtime)
            .map(|age| age.as_secs() >= ttl_secs)
            .unwrap_or(true);
        if expired {
            let _ = fs::remove_file(&path);
        } else {
            files.push((path, meta.len(), mtime));
        }
    }
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= max_bytes {
        return;
    }
    // Xóa file cũ nhất trước.
    files.sort_by_key(|(_, _, mtime)| *mtime);
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration as StdDuration;

    /// Thư mục cache riêng cho từng test (không đụng cache thật).
    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("johntran-avatar-cache-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    /// Ghi ảnh 2x2 hợp lệ (PNG hoặc JPEG) bằng crate `image` đã có sẵn.
    /// JPEG không hỗ trợ kênh alpha nên test JPEG dùng ảnh RGB.
    fn write_test_image(dir: &Path, name: &str, fmt: image::ImageFormat) -> PathBuf {
        let path = dir.join(name);
        match fmt {
            image::ImageFormat::Jpeg => {
                let img = image::RgbImage::new(2, 2);
                img.save_with_format(&path, fmt).expect("write test image");
            }
            _ => {
                let img = image::RgbaImage::new(2, 2);
                img.save_with_format(&path, fmt).expect("write test image");
            }
        }
        path
    }

    #[test]
    fn invalid_urls_return_none_fast() {
        let dir = test_dir("invalid");
        for bad in [
            "",
            "   ",
            "notaurl",
            "ftp://example.com/a.png",
            "javascript:alert(1)",
            "http://",
            "https://",
            "file://",
            "http://exa mple.com/a.png",
            "https://example.com/a b.png",
            "//example.com/a.png",
        ] {
            assert_eq!(
                avatar_path_for_url_in(bad, &dir),
                None,
                "URL sai phải trả None ngay, không tải: {bad:?}"
            );
        }
        // Không tạo file cache nào.
        assert_eq!(cache_size_bytes(&dir), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_url_png_is_cached_and_hit_without_reload() {
        let dir = test_dir("png-hit");
        let src = write_test_image(&dir, "src.png", image::ImageFormat::Png);
        let url = format!("file://{}", src.display());

        let first = avatar_path_for_url_in(&url, &dir).expect("lần 1 phải tải được PNG");
        assert!(first.exists(), "file cache phải tồn tại");
        assert_eq!(first.extension().and_then(|e| e.to_str()), Some("png"));
        // Ảnh cache decode được (đúng thứ render.rs/load_local_image cần).
        let bytes = fs::read(&first).expect("đọc file cache");
        assert!(image::load_from_memory(&bytes).is_ok(), "PNG cache phải decode được");
        let mtime1 = fs::metadata(&first).unwrap().modified().unwrap();

        // Xóa file nguồn: lần 2 vẫn phải trả cùng path từ cache (không tải lại).
        fs::remove_file(&src).unwrap();
        let second = avatar_path_for_url_in(&url, &dir).expect("lần 2 phải hit cache");
        assert_eq!(first, second, "cache hit phải trả cùng path");
        let mtime2 = fs::metadata(&second).unwrap().modified().unwrap();
        assert_eq!(mtime1, mtime2, "cache hit không được ghi lại file");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_url_jpeg_is_cached_and_decodes() {
        let dir = test_dir("jpeg");
        let src = write_test_image(&dir, "src.jpg", image::ImageFormat::Jpeg);
        let url = format!("file://{}", src.display());
        let cached = avatar_path_for_url_in(&url, &dir).expect("JPEG phải tải được");
        assert_eq!(cached.extension().and_then(|e| e.to_str()), Some("jpg"));
        let bytes = fs::read(&cached).unwrap();
        assert!(image::load_from_memory(&bytes).is_ok(), "JPEG cache phải decode được");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_image_file_returns_none() {
        let dir = test_dir("non-image");
        let src = dir.join("note.txt");
        fs::write(&src, b"hello, this is not an image at all").unwrap();
        let url = format!("file://{}", src.display());
        assert_eq!(avatar_path_for_url_in(&url, &dir), None);
        // Không có file cache nào được tạo cho nội dung không phải ảnh.
        let cached: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name() != "note.txt")
            .collect();
        assert!(cached.is_empty(), "file không phải ảnh không được cache");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn http_connection_refused_returns_none() {
        // Port 1 trên loopback luôn bị từ chối kết nối -> curl fail nhanh,
        // không cần mạng ngoài, vẫn đi qua đúng đường tải http.
        let dir = test_dir("refused");
        let got = avatar_path_for_url_in("http://127.0.0.1:1/avatar.png", &dir);
        assert_eq!(got, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_removes_expired_and_enforces_size_cap() {
        let dir = test_dir("prune");
        let old = dir.join("old.png");
        let fresh = dir.join("fresh.png");
        fs::write(&old, vec![0u8; 10]).unwrap();
        fs::write(&fresh, vec![1u8; 10]).unwrap();
        // Đặt mtime file cũ về quá khứ (quá TTL) bằng API std.
        let past = SystemTime::now() - StdDuration::from_secs(CACHE_TTL_SECS + 100);
        let times = fs::FileTimes::new().set_modified(past);
        fs::File::open(&old).unwrap().set_times(times).unwrap();

        prune_avatar_cache_in(&dir, CACHE_TTL_SECS, MAX_CACHE_BYTES);
        assert!(!old.exists(), "file hết hạn phải bị xóa");
        assert!(fresh.exists(), "file còn hạn phải giữ lại");

        // Cap dung lượng: tổng 20 byte, cap 15 -> xóa file cũ nhất (chỉ còn fresh).
        let older = dir.join("older.png");
        fs::write(&older, vec![2u8; 10]).unwrap();
        let past2 = SystemTime::now() - StdDuration::from_secs(60);
        let times2 = fs::FileTimes::new().set_modified(past2);
        fs::File::open(&older).unwrap().set_times(times2).unwrap();
        prune_avatar_cache_in(&dir, CACHE_TTL_SECS, 15);
        assert!(!older.exists(), "quá cap thì file cũ nhất bị xóa trước");
        assert!(fresh.exists(), "file mới nhất được giữ lại trong cap");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_key_is_stable_for_same_url() {
        assert_eq!(cache_key("https://example.com/a.png"), cache_key("https://example.com/a.png"));
        assert_ne!(cache_key("https://example.com/a.png"), cache_key("https://example.com/b.png"));
    }

    #[test]
    fn clear_removes_cached_files() {
        let dir = test_dir("clear");
        let src = write_test_image(&dir, "src.png", image::ImageFormat::Png);
        let url = format!("file://{}", src.display());
        assert!(avatar_path_for_url_in(&url, &dir).is_some());
        clear_avatar_cache_in(&dir);
        assert_eq!(cache_size_bytes(&dir), 0, "clear phải xóa hết file cache");
        let _ = fs::remove_dir_all(&dir);
    }
}
