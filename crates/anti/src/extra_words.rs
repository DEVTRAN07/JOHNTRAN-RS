//! Từ cấm bổ sung qua lệnh `/add word` — overlay runtime trên danh sách
//! tĩnh của anti.
//!
//! | Lớp | Nguồn | Ghi chú |
//! |---|---|
//! | Mặc định | `default_badwords()` (11 từ) | hằng trong `handle.rs` |
//! | File repo | `assets/spam/badwords.txt` | `load_badwords_file`, đọc 1 lần lúc khởi động |
//! | Overlay | `data/anti_words_extra.json` | `/add word` ghi vào đây; router tải lại vào observer đang chạy, không cần restart |
//!
//! File overlay là JSON mảng chuỗi (từ đã normalize). File thiếu/hỏng
//! → coi như rỗng, không crash lệnh. File nằm dưới `data/*` nên
//! gitignored, không vào commit — giống khung Discord local.

use std::path::{Path, PathBuf};

use crate::handle::{default_badwords, load_badwords_file, normalize_anti_word};

/// Tên file overlay (JSON: mảng chuỗi).
pub const EXTRA_WORDS_FILE_NAME: &str = "anti_words_extra.json";
/// Đường dẫn file `badwords.txt` của repo (tính từ thư mục chạy bot).
pub const BADWORDS_TXT_PATH: &str = "assets/spam/badwords.txt";

/// Kết quả thêm 1 từ cấm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddWordResult {
    /// Đã thêm mới (từ đã normalize + tổng số từ cấm sau khi thêm).
    Added { word: String, total: usize },
    /// Từ đã có sẵn trong danh sách gộp (từ đã normalize + tổng số hiện có).
    AlreadyExists { word: String, total: usize },
}

/// Thư mục chứa file overlay — biến môi trường `JT_ANTI_WORDS_DIR` /
/// `ANTI_WORDS_DIR` trước, rồi đi ngược từ thư mục làm việc (tối đa
/// 8 cấp) tìm thư mục `data/` có sẵn; không thấy thì dùng `<cwd>/data`
/// (ghi overlay sẽ tạo thư mục này). Cùng mẫu với `mybank_template_dir`.
pub fn extra_words_dir() -> PathBuf {
    if let Ok(d) = std::env::var("JT_ANTI_WORDS_DIR")
        .or_else(|_| std::env::var("ANTI_WORDS_DIR"))
    {
        let d = d.trim();
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..8 {
        let cand = dir.join("data");
        if cand.is_dir() {
            return cand;
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
}

fn extra_words_file(dir: &Path) -> PathBuf {
    dir.join(EXTRA_WORDS_FILE_NAME)
}

/// Đọc từ overlay — file thiếu/hỏng/không phải mảng chuỗi → vec rỗng.
pub fn load_extra_words(dir: &Path) -> Vec<String> {
    let raw = match std::fs::read_to_string(extra_words_file(dir)) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let parsed: Vec<String> = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for w in parsed {
        let n = normalize_anti_word(&w);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// Ghi overlay (atom: file tạm + rename, như `write_selection` của theme).
pub fn save_extra_words(dir: &Path, words: &[String]) -> Result<(), String> {
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(format!("Không thể lưu từ cấm bổ sung: {e}"));
    }
    let path = extra_words_file(dir);
    let tmp_path = dir.join(format!("{EXTRA_WORDS_FILE_NAME}.{}.tmp", std::process::id()));
    let body = serde_json::to_string_pretty(words).unwrap_or_else(|_| "[]".to_string());
    let write_result = (|| -> std::io::Result<()> {
        std::fs::write(&tmp_path, body)?;
        std::fs::rename(&tmp_path, &path)?;
        Ok(())
    })();
    match write_result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(format!("Không thể lưu từ cấm bổ sung: {e}"))
        }
    }
}

/// Gộp danh sách tĩnh + overlay (normalize + dedup, giữ thứ tự: tĩnh
/// trước, overlay sau). Pure — dùng chung cho code chạy thật và test.
pub fn merge_word_lists(base: Vec<String>, extra: Vec<String>) -> Vec<String> {
    let mut out = base;
    for w in extra {
        let n = normalize_anti_word(&w);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// Thêm 1 từ vào danh sách overlay (logic thuần — test được không cần
/// đĩa): normalize trước khi so khớp; từ rỗng sau normalize → Err; từ
/// đã có trong danh sách gộp → AlreadyExists; còn lại đẩy vào `extra`
/// (caller tự ghi file khi kết quả là Added).
pub fn add_word_to(
    base: &[String],
    extra: &mut Vec<String>,
    raw: &str,
) -> Result<AddWordResult, String> {
    let word = normalize_anti_word(raw);
    if word.is_empty() {
        return Err("Từ cấm không được để trống.".to_string());
    }
    let merged = merge_word_lists(base.to_vec(), extra.clone());
    if merged.contains(&word) {
        return Ok(AddWordResult::AlreadyExists {
            word,
            total: merged.len(),
        });
    }
    extra.push(word.clone());
    let total = merge_word_lists(base.to_vec(), extra.clone()).len();
    Ok(AddWordResult::Added { word, total })
}

/// Danh sách từ cấm đầy đủ lúc chạy: mặc định + badwords.txt + overlay.
pub fn merged_badwords() -> Vec<String> {
    let base = load_badwords_file(BADWORDS_TXT_PATH);
    let extra = load_extra_words(&extra_words_dir());
    merge_word_lists(base, extra)
}

/// Thêm 1 từ cấm (đường chạy thật: đọc đĩa → logic → ghi file khi mới).
pub fn add_extra_word(raw: &str) -> Result<AddWordResult, String> {
    let dir = extra_words_dir();
    let base = load_badwords_file(BADWORDS_TXT_PATH);
    let mut extra = load_extra_words(&dir);
    match add_word_to(&base, &mut extra, raw)? {
        AddWordResult::Added { word, total } => {
            save_extra_words(&dir, &extra)?;
            Ok(AddWordResult::Added { word, total })
        }
        already => Ok(already),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fresh_dir() -> PathBuf {
        let n = TEST_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("jt-addword-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        dir
    }

    #[test]
    fn gop_danh_sach_dedup_giu_thu_tu() {
        let base = vec!["dit".to_string(), "fuck".to_string()];
        let extra = vec!["FUCK".to_string(), "ngu".to_string(), "  ".to_string()];
        assert_eq!(
            merge_word_lists(base, extra),
            vec!["dit".to_string(), "fuck".to_string(), "ngu".to_string()]
        );
    }

    #[test]
    fn overlay_luu_doc_tron_1_file() {
        let dir = fresh_dir();
        assert!(load_extra_words(&dir).is_empty(), "chưa có file -> rỗng");
        save_extra_words(&dir, &["ngu".to_string(), "dot".to_string()]).expect("ghi được");
        assert_eq!(
            load_extra_words(&dir),
            vec!["ngu".to_string(), "dot".to_string()]
        );
        std::fs::write(extra_words_file(&dir), "{hong").unwrap();
        assert!(load_extra_words(&dir).is_empty(), "file hỏng -> rỗng");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn them_tu_moi_trung_rong() {
        let base = default_badwords();
        let mut extra = Vec::new();
        // Từ mới (normalize chữ hoa + khoảng trắng thừa; "đồ" -> "dồ"
        // vì normalize đổi đ->d — đúng như danh sách mặc định vẫn lưu).
        let r = add_word_to(&base, &mut extra, "  Đồ NgU  ").expect("thêm được");
        assert!(matches!(r, AddWordResult::Added { total, .. } if total == base.len() + 1));
        assert_eq!(extra, vec!["dồ ngu".to_string()]);
        // Thêm lại chính từ đó -> AlreadyExists, không đẩy thêm.
        let r2 = add_word_to(&base, &mut extra, "đồ ngu").expect("không lỗi");
        assert!(matches!(r2, AddWordResult::AlreadyExists { total, .. } if total == base.len() + 1));
        assert_eq!(extra.len(), 1);
        // Từ đã có trong mặc định (vd "fuck") -> AlreadyExists.
        let r3 = add_word_to(&base, &mut extra, "FUCK").expect("không lỗi");
        assert!(matches!(r3, AddWordResult::AlreadyExists { .. }));
        // Từ rỗng / chỉ ký tự lạ -> Err.
        assert!(add_word_to(&base, &mut extra, "   ").is_err());
        assert!(add_word_to(&base, &mut extra, "!!!").is_err());
    }
}
