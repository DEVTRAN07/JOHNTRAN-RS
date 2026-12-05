//! Serve file tĩnh: `GET /files/...` từ `JT_API_FILES_DIR`
//! (mặc định `data/jt-api-files`).
//!
//! Thư mục này chứa file mirror do nhóm F chuẩn bị (vd: ảnh/khung,
//! asset web game, file đính kèm bot cần phát qua HTTP) — service chỉ
//! phát file, không tự sinh nội dung. Chống path traversal: mọi đường
//! dẫn đều canonicalize rồi kiểm tra còn nằm trong root (kể cả symlink).

use std::path::{Component, Path, PathBuf};

pub fn content_type_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Ghép `rel` vào root, từ chối `..` / đường tuyệt đối / symlink thoát root.
/// Trả đường file đã canonicalize, hoặc None nếu không hợp lệ / không có.
pub fn resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut joined = root.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => joined.push(part),
            Component::CurDir => {}
            // `..`, RootDir, Prefix, ParentDir đều bị chặn.
            _ => return None,
        }
    }
    let root_canon = root.canonicalize().ok()?;
    let mut target = joined;
    if target.is_dir() {
        target.push("index.html");
    }
    let canon = target.canonicalize().ok()?;
    if canon.starts_with(&root_canon) {
        Some(canon)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chan_traversal() {
        let dir = std::env::temp_dir().join("jt-api-files-test");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("a.txt"), "hello").unwrap();
        std::fs::write(dir.join("secret.txt"), "no").unwrap();
        assert!(resolve(&dir, "a.txt").is_some());
        assert!(resolve(&dir, "../secret.txt").is_none());
        assert!(resolve(&dir, "/etc/passwd").is_none());
        assert!(resolve(&dir, "sub/../../etc/passwd").is_none());
        assert!(resolve(&dir, "khong-co.txt").is_none());
        assert_eq!(content_type_for(Path::new("x.png")), "image/png");
        assert_eq!(content_type_for(Path::new("x.html")), "text/html; charset=utf-8");
    }
}
