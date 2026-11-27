//! Nhóm hệ thống: id, menu, stats, status, theme, topchat, jobs, card,
//! welcome, autodown, autosend, autokick, delmsg, spam, spamsticker, stk.
//!
//! `status` đã port xong in-process (không spawn binary cho từng lệnh):
//! build spec JSON để canvas vẽ thẻ "status" — hình giữ nguyên,
//! phản hồi giữ nguyên.
//! Port từ plugins/commands/status.js (config: name "status",
//! aliases ["tinhtrang", "system"], role 0, cooldown 8s). Bản JS vẽ thẻ
//! Canvas "status" bằng renderCanvas; bản Rust build cùng dữ liệu thành
//! spec JSON để canvas vẽ — hình giữ nguyên như bản JS.
//! Khi vẽ lỗi, JS trả text "Không thể tạo bảng status: <lỗi>".

use serde_json::{json, Value};

/// Số liệu thiết bị — port từ core/runtime/deviceMetrics (JS).
/// Đọc trực tiếp /proc trên Linux, sysctl/vm_stat/netstat trên macOS,
/// không cần dependency ngoài std, để lệnh < 1s trên cả 2 hệ điều hành
/// bot đang chạy (macOS của user + Linux server).
#[derive(Debug, Clone, Default)]
pub struct DeviceMetrics {
    /// Tổng RAM (MB).
    pub total_mem_mb: u64,
    /// RAM còn trống (MB).
    pub free_mem_mb: u64,
    /// RAM đã dùng (MB).
    pub used_mem_mb: u64,
    /// Load trung bình 1 phút (/proc/loadavg trên Linux,
    /// `sysctl -n vm.loadavg` trên macOS).
    pub load_avg_1: f64,
    /// Số tiến trình đang chạy.
    pub process_count: u64,
    /// Ổ đĩa gốc (/): tổng dung lượng (byte, qua `df -k /` = statfs).
    pub disk_total_bytes: u64,
    /// Ổ đĩa gốc (/): đã dùng (byte).
    pub disk_used_bytes: u64,
    /// Tốc độ tải lên trung bình (byte/giây, đo 2 mẫu cách nhau 200ms).
    pub net_up_bps: u64,
    /// Tốc độ tải xuống trung bình (byte/giây).
    pub net_down_bps: u64,
    /// Tên hệ điều hành kiểu Node os.platform(): "linux" | "darwin".
    pub os: String,
    /// Release kernel (Linux: /proc/sys/kernel/osrelease;
    /// macOS: `sysctl -n kern.osrelease`).
    pub kernel: String,
    /// Kiến trúc kiểu Node os.arch(): "x64" | "arm64".
    pub arch: String,
}

/// Tên hệ điều hành kiểu Node os.platform(), từ target của Rust.
fn node_os() -> String {
    match std::env::consts::OS {
        "macos" => "darwin".to_string(),
        "windows" => "win32".to_string(),
        other => other.to_string(),
    }
}

/// Kiến trúc kiểu Node os.arch(), từ target của Rust.
fn node_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64".to_string(),
        "aarch64" => "arm64".to_string(),
        other => other.to_string(),
    }
}

/// Chạy 1 lệnh hệ thống, trả stdout (chuỗi rỗng khi lệnh lỗi/vắng).
/// Thử lần lượt các đường dẫn ứng viên (tên trong PATH rồi đường tuyệt đối).
fn cmd_out(candidates: &[&str], args: &[&str]) -> String {
    for prog in candidates {
        if let Ok(out) = std::process::Command::new(prog).args(args).output() {
            if out.status.success() {
                return String::from_utf8_lossy(&out.stdout).into_owned();
            }
        }
    }
    String::new()
}

/// Ổ đĩa gốc (/): (tổng byte, đã dùng byte) qua `df -k /`
/// (df đọc statfs; định dạng cột giống nhau trên Linux và macOS).
fn disk_root() -> (u64, u64) {
    let out = cmd_out(&["df", "/bin/df", "/usr/bin/df"], &["-k", "/"]);
    for line in out.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() >= 6 && f[f.len() - 1] == "/" {
            let total_kb: u64 = f[1].parse().unwrap_or(0);
            let used_kb: u64 = f[2].parse().unwrap_or(0);
            return (
                total_kb.saturating_mul(1024),
                used_kb.saturating_mul(1024),
            );
        }
    }
    (0, 0)
}

/// Đếm (byte nhận, byte gửi) tích lũy của mọi giao diện trừ loopback.
/// Linux: /proc/net/dev. macOS: `netstat -ib` (1 dòng/giao diện-địa chỉ,
/// cùng 1 bộ đếm lặp lại nên chỉ lấy dòng đầu của mỗi giao diện).
fn net_counters() -> (u64, u64) {
    #[cfg(target_os = "linux")]
    {
        let mut rx = 0u64;
        let mut tx = 0u64;
        if let Ok(dev) = std::fs::read_to_string("/proc/net/dev") {
            for line in dev.lines().skip(2) {
                if let Some((iface, rest)) = line.split_once(':') {
                    if iface.trim() == "lo" {
                        continue;
                    }
                    let f: Vec<&str> = rest.split_whitespace().collect();
                    if f.len() >= 9 {
                        rx += f[0].parse().unwrap_or(0);
                        tx += f[8].parse().unwrap_or(0);
                    }
                }
            }
        }
        (rx, tx)
    }
    #[cfg(target_os = "macos")]
    {
        let out = cmd_out(
            &["netstat", "/usr/sbin/netstat"],
            &["-ib"],
        );
        let mut seen: Vec<String> = Vec::new();
        let mut rx = 0u64;
        let mut tx = 0u64;
        for line in out.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 || f[0] == "lo0" {
                continue;
            }
            if seen.iter().any(|n| n == f[0]) {
                continue;
            }
            seen.push(f[0].to_string());
            // Cột: Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes …
            rx += f[6].parse().unwrap_or(0);
            tx += f[9].parse().unwrap_or(0);
        }
        (rx, tx)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        (0, 0)
    }
}

/// Tốc độ mạng (byte/giây): chênh lệch 2 mẫu bộ đếm cách nhau 200ms.
/// 200ms vẫn giữ lệnh /status dưới 1s.
fn net_rates() -> (u64, u64) {
    let (rx0, tx0) = net_counters();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let (rx1, tx1) = net_counters();
    (
        tx1.saturating_sub(tx0).saturating_mul(5),
        rx1.saturating_sub(rx0).saturating_mul(5),
    )
}

/// "1536 B/s" -> "1.5 KB/s" — cùng cách làm tròn của formatBytes JS.
fn format_rate(bps: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bps as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bps} {}/s", UNITS[i])
    } else {
        format!("{v:.1} {}/s", UNITS[i])
    }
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

/// Đọc số liệu thiết bị thật trên Linux và macOS.
/// Linux: /proc (meminfo/loadavg/số tiến trình/net/dev) + `df`.
/// macOS: sysctl (hw.memsize, vm.loadavg, kern.osrelease) + vm_stat
/// (số page trống) + ps (số tiến trình) + netstat + `df`.
/// Lệnh nào vắng/lỗi thì trường đó = 0 (renderer vẽ "N/A"), không crash.
pub fn collect_device_metrics() -> DeviceMetrics {
    let (disk_total, disk_used) = disk_root();
    let (net_up, net_down) = net_rates();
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
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        DeviceMetrics {
            total_mem_mb: total_mb,
            free_mem_mb: free_mb,
            used_mem_mb: total_mb.saturating_sub(free_mb),
            load_avg_1,
            process_count,
            disk_total_bytes: disk_total,
            disk_used_bytes: disk_used,
            net_up_bps: net_up,
            net_down_bps: net_down,
            os: "linux".to_string(),
            kernel,
            arch: node_arch(),
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Tổng RAM (byte) qua sysctl; RAM trống = số page trống × cỡ page.
        // (JS os.freemem() cũng chỉ đếm page trống, không cộng page inactive.)
        let total_bytes: u64 = cmd_out(&["sysctl", "/usr/sbin/sysctl"], &["-n", "hw.memsize"])
            .trim()
            .parse()
            .unwrap_or(0);
        let vmstat = cmd_out(&["vm_stat", "/usr/bin/vm_stat"], &[]);
        let mut page_size: u64 = 16384;
        let mut free_pages: u64 = 0;
        for line in vmstat.lines() {
            if line.contains("page size of") {
                if let Some(n) = line
                    .split("page size of")
                    .nth(1)
                    .and_then(|s| s.split_whitespace().next())
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    page_size = n;
                }
            }
            if let Some(rest) = line.strip_prefix("Pages free:") {
                free_pages = rest
                    .trim()
                    .trim_end_matches('.')
                    .parse()
                    .unwrap_or(0);
            }
        }
        let total_mb = total_bytes / 1024 / 1024;
        let free_mb = free_pages.saturating_mul(page_size) / 1024 / 1024;
        let load_avg_1 = cmd_out(&["sysctl", "/usr/sbin/sysctl"], &["-n", "vm.loadavg"])
            .trim()
            .trim_start_matches('{')
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0);
        let kernel = cmd_out(&["sysctl", "/usr/sbin/sysctl"], &["-n", "kern.osrelease"])
            .trim()
            .to_string();
        let process_count = cmd_out(&["ps", "/bin/ps"], &["-ax", "-o", "pid="])
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count() as u64;
        DeviceMetrics {
            total_mem_mb: total_mb,
            free_mem_mb: free_mb,
            used_mem_mb: total_mb.saturating_sub(free_mb),
            load_avg_1,
            process_count,
            disk_total_bytes: disk_total,
            disk_used_bytes: disk_used,
            net_up_bps: net_up,
            net_down_bps: net_down,
            os: "darwin".to_string(),
            kernel,
            arch: node_arch(),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        DeviceMetrics {
            disk_total_bytes: disk_total,
            disk_used_bytes: disk_used,
            net_up_bps: net_up,
            net_down_bps: net_down,
            os: node_os(),
            arch: node_arch(),
            ..DeviceMetrics::default()
        }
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

/// Spec JSON cho thẻ Canvas "status" — cùng shape renderer đọc
/// (crates/canvas/src/render.rs render_status): uptimeSecs, cpuLoad1m,
/// ramUsed/ramTotal + diskUsed/diskTotal (byte), netUp/netDown (chuỗi
/// "x KB/s"), os/kernel/arch, version, botName, botAvatar, group.
/// Các key "prefix", "threads", "users", "latencyMs" renderer có đọc
/// nhưng status_spec không có dữ liệu đầu vào nên KHÔNG đưa — router
/// (Wave 2) sẽ điền khi có; thiếu key thì renderer vẽ mặc định ("/"/"—").
/// "version" giữ nguyên "4.0.0" (không tự thêm "v") — renderer tự thêm
/// "v" khi vẽ, theo JS luôn vẽ "v"+botVersion.
pub fn status_spec(
    bot_name: &str,
    bot_avatar: &str,
    version: &str,
    uptime_secs: u64,
    group_name: &str,
    group_enabled: bool,
    device: &DeviceMetrics,
) -> Value {
    let os = if device.os.is_empty() {
        node_os()
    } else {
        device.os.clone()
    };
    let arch = if device.arch.is_empty() {
        node_arch()
    } else {
        device.arch.clone()
    };
    json!({
        "type": "status",
        "theme": "Aurora Cyber",
        "botName": bot_name,
        "botAvatar": bot_avatar,
        "version": version,
        "uptimeSecs": uptime_secs,
        "uptime": format_uptime(uptime_secs),
        "cpuLoad1m": device.load_avg_1,
        "ramUsed": device.used_mem_mb.saturating_mul(1024 * 1024),
        "ramTotal": device.total_mem_mb.saturating_mul(1024 * 1024),
        "diskUsed": device.disk_used_bytes,
        "diskTotal": device.disk_total_bytes,
        "netUp": format_rate(device.net_up_bps),
        "netDown": format_rate(device.net_down_bps),
        "os": os,
        "kernel": device.kernel,
        "arch": arch,
        "group": {
            "name": group_name,
            "enabled": group_enabled,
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
    fn format_rate_giong_format_bytes() {
        assert_eq!(format_rate(0), "0 B/s");
        assert_eq!(format_rate(512), "512 B/s");
        assert_eq!(format_rate(1024), "1.0 KB/s");
        assert_eq!(format_rate(1536), "1.5 KB/s");
        assert_eq!(format_rate(2048), "2.0 KB/s");
    }

    #[test]
    fn spec_du_key_renderer_doc() {
        let mut device = DeviceMetrics::default();
        device.total_mem_mb = 8192;
        device.used_mem_mb = 2048;
        device.load_avg_1 = 0.42;
        device.disk_total_bytes = 100 * 1024 * 1024 * 1024;
        device.disk_used_bytes = 10 * 1024 * 1024 * 1024;
        device.net_up_bps = 1536;
        device.net_down_bps = 2048;
        device.os = "darwin".to_string();
        device.kernel = "24.6.0".to_string();
        device.arch = "arm64".to_string();
        let spec = status_spec(
            "JOHN TRAN",
            "",
            "4.0.0",
            90061,
            "Nhóm hiện tại",
            true,
            &device,
        );
        assert_eq!(spec["type"], "status");
        assert_eq!(spec["uptimeSecs"], 90061);
        assert_eq!(spec["uptime"], "1 ngày 1 giờ 1 phút");
        assert_eq!(spec["cpuLoad1m"], 0.42);
        assert_eq!(spec["ramUsed"], 2048u64 * 1024 * 1024);
        assert_eq!(spec["ramTotal"], 8192u64 * 1024 * 1024);
        assert_eq!(spec["diskUsed"], 10u64 * 1024 * 1024 * 1024);
        assert_eq!(spec["diskTotal"], 100u64 * 1024 * 1024 * 1024);
        assert_eq!(spec["netUp"], "1.5 KB/s");
        assert_eq!(spec["netDown"], "2.0 KB/s");
        assert_eq!(spec["os"], "darwin");
        assert_eq!(spec["kernel"], "24.6.0");
        assert_eq!(spec["arch"], "arm64");
        assert_eq!(spec["version"], "4.0.0");
        assert_eq!(spec["group"]["name"], "Nhóm hiện tại");
        assert_eq!(spec["group"]["enabled"], true);
    }

    #[test]
    fn collect_tra_so_that_tren_may_chay() {
        let m = collect_device_metrics();
        assert!(m.total_mem_mb > 0, "phải đọc được tổng RAM thật");
        assert!(m.disk_total_bytes > 0, "phải đọc được dung lượng ổ đĩa thật");
        assert!(!m.os.is_empty());
        assert!(!m.arch.is_empty());
    }
}
