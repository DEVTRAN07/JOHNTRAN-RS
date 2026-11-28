//! Ghi log ra file theo ngày (`data/logs/YYYY-MM-DD.log`) — user
//! 2026-11-28: để tìm lại log sau. Ghi THÊM vào file, terminal vẫn in
//! như cũ; tạo thư mục nếu chưa có; append, không ghi đè file cũ.
//! Best-effort: mọi lỗi đều bỏ qua lặng — không được làm chậm hay rớt
//! bot vì ghi file. Đường dẫn lấy từ env `JOHNTRAN_LOG_DIR` nếu đặt
//! (dùng cho test), mặc định `data/logs` (tương đối theo thư mục chạy bot).
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

fn log_dir() -> PathBuf {
    if let Ok(d) = std::env::var("JOHNTRAN_LOG_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    PathBuf::from("data/logs")
}

/// Ghi 1 khối log (1 dòng hoặc 1 khung nhiều dòng) vào file ngày VN hôm
/// nay. Không thêm timestamp (khối đã có giờ riêng). Mở file 1 lần cho
/// mỗi lần ghi; chỉ tạo thư mục khi mở file lỗi vì thiếu thư mục.
pub fn append_daily_log(block: &str) {
    let path = log_dir().join(format!("{}.log", crate::syscmds::vietnam_date_key_now()));
    let mut f = match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => f,
        Err(_) => {
            if std::fs::create_dir_all(log_dir()).is_err() {
                return;
            }
            match OpenOptions::new().create(true).append(true).open(&path) {
                Ok(f) => f,
                Err(_) => return,
            }
        }
    };
    let _ = writeln!(f, "{block}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_daily_log_ghi_va_append_duoc() {
        let dir = std::env::temp_dir().join(format!(
            "jt-daily-log-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::env::set_var("JOHNTRAN_LOG_DIR", &dir);
        append_daily_log("dong 1");
        append_daily_log("dong 2");
        let path = dir.join(format!(
            "{}.log",
            crate::syscmds::vietnam_date_key_now()
        ));
        let content = std::fs::read_to_string(&path).expect("phai doc duoc file log");
        assert!(content.contains("dong 1\n"));
        assert!(content.contains("dong 2\n"));
        // Không ghi đè: cả 2 dòng đều còn.
        assert_eq!(content.lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
        std::env::remove_var("JOHNTRAN_LOG_DIR");
    }
}
