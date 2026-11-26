//! Nhóm hệ thống: id, menu, stats, status, theme, topchat, jobs, card,
//! welcome, autodown, autosend, autokick, delmsg, spam, spamsticker, stk.
//!
//! Đã port xong (in-process, không spawn binary): `status`.
//! Menu/card/autosend vẫn qua binary src/bin/* (phase sau).
//!
//! `status` port từ plugins/commands/status.js (config: name "status",
//! aliases ["tinhtrang", "system"], role 0, cooldown 8s). Bản JS vẽ thẻ
//! Canvas "status" bằng renderCanvas; bản Rust build cùng dữ liệu thành
//! spec JSON để canvas vẽ — hình giữ nguyên, phản hồi giữ nguyên.
//! Khi vẽ lỗi, JS trả text "Không thể tạo bảng status: <lỗi>".

use serde_json::{json, Value};

/// Số liệu thiết bị — port từ core/runtime/deviceMetrics (JS).
/// Đọc trực tiếp /proc, không spawn process, để lệnh < 1s.
#[derive(Debug, Clone, Default)]
pub struct DeviceMetrics {
    /// Tổng RAM (MB).
    pub total_mem_mb: u64,
    /// RAM còn trống (MB).
    pub free_mem_mb: u64,
    /// RAM đã dùng (MB).
    pub used_mem_mb: u64,
    /// Load trung bình 1 phút (/proc/loadavg).
    pub load_avg_1: f64,
    /// Số tiến trình đang chạy.
    pub process_count: u64,
}

#[allow(dead_code)]
fn parse_meminfo_kb(meminfo: &str, key: &str) -> u64 {
    meminfo
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}

/// Đọc số liệu thiết bị. Trên Linux đọc /proc; hệ khác trả giá trị 0
/// (bot chạy trên Render/Docker Linux nên đường này là đường chính).
pub fn collect_device_metrics() -> DeviceMetrics {
    #[cfg(target_os = "linux")]
    {
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let total_kb = parse_meminfo_kb(&meminfo, "MemTotal:");
        let avail_kb = parse_meminfo_kb(&meminfo, "MemAvailable:");
        let total_mb = total_kb / 1024;
        let free_mb = avail_kb / 1024;
        let load_avg_1 = std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| {
                s.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .unwrap_or(0.0);
        let process_count = std::fs::read_dir("/proc")
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| {
                        e.file_name()
                            .to_str()
                            .map(|n| n.chars().all(|c| c.is_ascii_digit()))
                            .unwrap_or(false)
                    })
                    .count() as u64
            })
            .unwrap_or(0);
        DeviceMetrics {
            total_mem_mb: total_mb,
            free_mem_mb: free_mb,
            used_mem_mb: total_mb.saturating_sub(free_mb),
            load_avg_1,
            process_count,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        DeviceMetrics::default()
    }
}

/// Port y hệt JS formatUptime: "X ngày Y giờ Z phút" (bỏ phần ngày khi = 0).
/// JS: formatUptime(process.uptime()) — uptime tính bằng giây.
pub fn format_uptime(seconds: u64) -> String {
    let mut value = seconds;
    let days = value / 86400;
    value %= 86400;
    let hours = value / 3600;
    let minutes = (value % 3600) / 60;
    format!(
        "{}{} giờ {} phút",
        if days > 0 {
            format!("{days} ngày ")
        } else {
            String::new()
        },
        hours,
        minutes
    )
}

/// Spec JSON cho thẻ Canvas "status" — cùng dữ liệu như JS gọi
/// renderCanvas("status", { botName, botAvatar, device, group, uptime, version }).
/// canvas vẽ spec này thành ảnh; hình giữ nguyên như bản JS.
pub fn status_spec(
    bot_name: &str,
    bot_avatar: &str,
    version: &str,
    uptime_secs: u64,
    group_name: &str,
    group_enabled: bool,
    device: &DeviceMetrics,
) -> Value {
    json!({
        "type": "status",
        "theme": "Aurora Cyber",
        "botName": bot_name,
        "botAvatar": bot_avatar,
        "version": version,
        "uptime": format_uptime(uptime_secs),
        "group": {
            "name": group_name,
            "enabled": group_enabled,
        },
        "device": {
            "totalMemMb": device.total_mem_mb,
            "freeMemMb": device.free_mem_mb,
            "usedMemMb": device.used_mem_mb,
            "loadAvg1": device.load_avg_1,
            "processes": device.process_count,
        },
        "rows": [
            { "lines": [format!("Uptime: {}", format_uptime(uptime_secs))] },
            { "lines": [format!("RAM: {} MB / {} MB", device.used_mem_mb, device.total_mem_mb)] },
            { "lines": [format!("Load: {:.2}", device.load_avg_1)] },
            { "lines": [format!("Tiến trình: {}", device.process_count)] },
            { "lines": [format!("Nhóm: {} ({})", group_name, if group_enabled { "bot đang bật" } else { "bot đang tắt" })] },
        ],
    })
}

/// Câu trả lời text khi vẽ Canvas lỗi — y hệt nhánh catch của JS:
// "Không thể tạo bảng status: <lỗi>".
pub fn status_error_text(err: &str) -> String {
    format!("Không thể tạo bảng status: {err}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_giong_js() {
        assert_eq!(format_uptime(0), "0 giờ 0 phút");
        assert_eq!(format_uptime(59), "0 giờ 0 phút");
        assert_eq!(format_uptime(3600), "1 giờ 0 phút");
        assert_eq!(format_uptime(86400), "1 ngày 0 giờ 0 phút");
        assert_eq!(format_uptime(90061), "1 ngày 1 giờ 1 phút");
    }

    #[test]
    fn spec_co_du_truong_js() {
        let spec = status_spec(
            "JOHN TRAN",
            "",
            "4.0.0",
            90061,
            "Nhóm hiện tại",
            true,
            &DeviceMetrics::default(),
        );
        assert_eq!(spec["type"], "status");
        assert_eq!(spec["uptime"], "1 ngày 1 giờ 1 phút");
        assert_eq!(spec["group"]["name"], "Nhóm hiện tại");
    }
}
