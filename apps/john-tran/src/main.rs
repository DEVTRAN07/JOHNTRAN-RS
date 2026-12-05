// Entry point thuần Rust — không spawn Node nữa.
//   config.toml -> login cookie, fail thì QR (tối đa 8 lần như JS cũ)
//   -> sync Supabase (best-effort) -> listen WebSocket qua zalo
//   -> router Rust xử lý lệnh -> gửi lại qua Zalo API.
// Health server mở trước login để Render/Koyeb thấy port ngay.
// Bridge binary (axum) vẫn được spawn nếu có, để phục vụ /render, /image, /media.
// Vòng listen/reconnect/watchdog/dedup/replay nằm ở listen.rs (sơ đồ §3.2).

mod health;
mod listen;
mod paste;
mod self_update;
mod update_report;

use health::HealthState;
use commands::metrics::shared_metrics;
use config::Config;
use router::Router;
use store::Store;
use zalo::ZaloBot;
use std::path::PathBuf;
use std::process::exit;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// --- Banner + log khởi động, chuẩn JS (utils/logger.js + printBanner) ---
// Màu ANSI khớp mã hex của JS: warn #FFD700, error #FF0000,
// info/mặc định #00BFFF, debug #888888. Dùng truecolor cho khớp hẳn.
const C_RESET: &str = "\x1b[0m";
const C_CYAN_BRIGHT: &str = "\x1b[1;96m"; // chalk.cyanBright
const C_GREEN: &str = "\x1b[32m";
const C_WHITE: &str = "\x1b[37m";
const C_GRAY: &str = "\x1b[90m"; // chalk.gray
const C_UNDERLINE: &str = "\x1b[4m";
const C_WARN: &str = "\x1b[1;38;2;255;215;0m"; // #FFD700
const C_ERROR: &str = "\x1b[1;38;2;255;0;0m"; // #FF0000
const C_INFO: &str = "\x1b[1;38;2;0;191;255m"; // #00BFFF
const C_DEBUG: &str = "\x1b[1;38;2;136;136;136m"; // #888888

/// `[HH:mm:ss]` múi Asia/Ho_Chi_Minh (UTC+7, không có DST) — khớp JS (luxon).
/// Chỉ dùng std, không cần chrono (Việt Nam luôn UTC+7).
fn hcm_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let local = secs + 7 * 3600;
    format!("[{:02}:{:02}:{:02}]", (local / 3600) % 24, (local / 60) % 60, local % 60)
}

/// Thay giá trị ngay sau `pat` bằng `***`, dừng ở ký tự phân cách
/// (`&`, khoảng trắng, `"`, `'`). Dùng cho `?token=...`, `&imei=...`.
fn mask_value_after(s: &str, pat: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find(pat) {
        let after = &rest[idx + pat.len()..];
        let end = after
            .find(|c: char| c == '&' || c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(after.len());
        out.push_str(&rest[..idx]);
        out.push_str(pat);
        out.push_str("***");
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// `KEY=value` / `KEY: value` (khoảng trắng quanh dấu tùy ý) -> `KEY=***`.
/// Chỉ nhận khi sau key đúng là `=`/`:` để không che chữ thường.
fn mask_env_value(s: &str, key: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find(key) {
        let mut pos = idx + key.len();
        let bytes = rest.as_bytes();
        while pos < bytes.len() && (bytes[pos] as char).is_whitespace() {
            pos += 1;
        }
        if pos < bytes.len() && (bytes[pos] == b'=' || bytes[pos] == b':') {
            pos += 1;
            while pos < bytes.len() && (bytes[pos] as char).is_whitespace() {
                pos += 1;
            }
            let mut end = pos;
            while end < bytes.len() {
                let c = bytes[end] as char;
                if c.is_whitespace() || c == ',' || c == ';' || c == '"' || c == '\'' {
                    break;
                }
                end += 1;
            }
            out.push_str(&rest[..idx]);
            out.push_str(key);
            out.push_str("=***");
            rest = &rest[end..];
        } else {
            out.push_str(&rest[..idx + key.len()]);
            rest = &rest[idx + key.len()..];
        }
    }
    out.push_str(rest);
    out
}

/// `cookie: ...` / `authorization = ...` (không phân biệt hoa thường)
/// -> che tới cuối dòng (hoặc dấu phẩy), khớp JS.
fn mask_header_value(s: &str, key: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(idx) = lower.find(key) else {
            break;
        };
        let mut pos = idx + key.len();
        let bytes = rest.as_bytes();
        while pos < bytes.len() && (bytes[pos] as char).is_whitespace() {
            pos += 1;
        }
        if pos < bytes.len() && (bytes[pos] == b':' || bytes[pos] == b'=') {
            pos += 1;
            while pos < bytes.len() && (bytes[pos] as char).is_whitespace() {
                pos += 1;
            }
            let mut end = pos;
            while end < bytes.len() && bytes[end] != b',' && bytes[end] != b'\n' && bytes[end] != b'\r'
            {
                end += 1;
            }
            out.push_str(&rest[..idx]);
            out.push_str(&rest[idx..idx + key.len()]);
            out.push_str(": ***");
            rest = &rest[end..];
        } else {
            out.push_str(&rest[..idx + key.len()]);
            rest = &rest[idx + key.len()..];
        }
    }
    out.push_str(rest);
    out
}

/// `Bearer <token>` (không phân biệt hoa thường) -> `Bearer ***`.
fn mask_bearer(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(idx) = lower.find("bearer ") else {
            break;
        };
        let start = idx + "bearer ".len();
        let after = &rest[start..];
        let end = after
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(after.len());
        out.push_str(&rest[..start]);
        out.push_str("***");
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// Google API key `AIza...` (20+ ký tự) -> `***`, khớp JS.
fn mask_google_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find("AIza") {
        let after = &rest[idx + 4..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(after.len());
        if end >= 20 {
            out.push_str(&rest[..idx]);
            out.push_str("***");
            rest = &after[end..];
        } else {
            out.push_str(&rest[..idx + 4]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Che bí mật trước khi in log, khớp JS `redact()` (utils/logger.js):
/// token/cookie/imei trong URL, `Authorization: ...`, `Bearer ...`,
/// `AIza...`, và các biến nhạy cảm dạng `KEY=value`.
fn redact(input: &str) -> String {
    let mut out = input.to_string();
    // 1. Tham số nhạy cảm trong URL: ?key=... / &key=... -> key=***
    const QUERY_KEYS: [&str; 13] = [
        "st", "e", "sig", "sign", "token", "key", "apiKey", "api_key", "secret",
        "password", "client_secret", "access_token", "imei",
    ];
    for key in QUERY_KEYS {
        for sep in ['?', '&'] {
            let pat = format!("{sep}{key}=");
            out = mask_value_after(&out, &pat);
        }
    }
    // 2. Biến nhạy cảm dạng KEY=value / KEY: value
    const ENV_KEYS: [&str; 9] = [
        "SUPABASE_SERVICE_KEY",
        "BRIDGE_TOKEN",
        "PANEL__TOKEN",
        "JT_BRIDGE_TOKEN",
        "JT_PANEL__TOKEN",
        "API_KEY",
        "SECRET_KEY",
        "ACCESS_TOKEN",
        "REFRESH_TOKEN",
    ];
    for key in ENV_KEYS {
        out = mask_env_value(&out, key);
    }
    // 3. Cookie / Authorization: ... -> che tới cuối dòng
    for key in ["cookie", "set-cookie", "authorization"] {
        out = mask_header_value(&out, key);
    }
    // 4. Bearer <token> -> Bearer ***
    out = mask_bearer(&out);
    // 5. Google API key AIza... -> ***
    out = mask_google_key(&out);
    out
}

/// Logger khởi động, khớp JS `log()` (utils/logger.js):
/// `[HH:mm:ss] » message`, màu theo cấp, redact bí mật trước khi in.
/// Chỉ in debug khi config `logging_level: debug` hoặc `DEBUG=1`.
struct StartupLog {
    debug: bool,
}

impl StartupLog {
    fn new(debug: bool) -> Self {
        Self { debug }
    }

    fn info(&self, msg: &str) {
        println!("{C_INFO}{} » {}{C_RESET}", hcm_timestamp(), redact(msg));
    }

    fn warn(&self, msg: &str) {
        println!("{C_WARN}{} » {}{C_RESET}", hcm_timestamp(), redact(msg));
    }

    fn error(&self, msg: &str) {
        eprintln!("{C_ERROR}{} » {}{C_RESET}", hcm_timestamp(), redact(msg));
    }

    fn debug(&self, msg: &str) {
        if self.debug {
            println!("{C_DEBUG}{} » [DEBUG] {}{C_RESET}", hcm_timestamp(), redact(msg));
        }
    }
}

fn banner() {
    // Chữ ASCII "JOHN TRAN" y hệt JS printBanner (chalk.cyanBright).
    println!("{C_CYAN_BRIGHT}");
    println!("     ██╗ ██████╗ ██╗  ██╗███╗   ██╗    ████████╗██████╗  █████╗ ███╗   ██╗");
    println!("     ██║██╔═══██╗██║  ██║████╗  ██║    ╚══██╔══╝██╔══██╗██╔══██╗████╗  ██║");
    println!("     ██║██║   ██║███████║██╔██╗ ██║       ██║   ██████╔╝███████║██╔██╗ ██║");
    println!("██   ██║██║   ██║██╔══██║██║╚██╗██║       ██║   ██╔══██╗██╔══██║██║╚██╗██║");
    println!("╚█████╔╝╚██████╔╝██║  ██║██║ ╚████║       ██║   ██║  ██║██║  ██║██║ ╚████║");
    println!(" ╚════╝  ╚═════╝ ╚═╝  ╚═╝╚═╝  ╚═══╝       ╚═╝   ╚═╝  ╚═╝╚═╝  ╚═══╝{C_RESET}");
    println!("{C_GRAY}═══════════════════════════════════════════════════════════════════{C_RESET}");
    println!("» {C_GREEN}Version: {C_RESET}{C_WHITE}{}{C_RESET}", env!("CARGO_PKG_VERSION"));
    println!("» {C_GREEN}Author : {C_RESET}{C_WHITE}John Tran{C_RESET}");
    println!("» {C_GREEN}Github : {C_RESET}{C_UNDERLINE}https://github.com/DEVTRAN07/JOHNTRAN-RS{C_RESET}");
    println!("{C_GRAY}═══════════════════════════════════════════════════════════════════{C_RESET}");
    println!();
}

/// Lấy `version = "x.y.z"` trong khối `[package]` của một Cargo.toml.
fn parse_package_version(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_package = t == "[package]";
            continue;
        }
        if in_package && t.starts_with("version") {
            let Some(eq) = t.find('=') else {
                continue;
            };
            let after = t[eq + 1..].trim();
            let after = after.strip_prefix('"').unwrap_or(after);
            let end = after.find('"').unwrap_or(after.len());
            let v = &after[..end];
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// So sánh semver `a.b.c` — chỉ dùng để biết bản remote có mới hơn không
/// (tránh warn nhầm khi bản local mới hơn remote, vd trước lúc push).
fn version_newer(remote: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };
    let (r, c) = (parse(remote), parse(current));
    let n = r.len().max(c.len());
    for i in 0..n {
        let (rv, cv) = (r.get(i).copied().unwrap_or(0), c.get(i).copied().unwrap_or(0));
        if rv != cv {
            return rv > cv;
        }
    }
    false
}

/// Kiểm tra version mới như JS printBanner, nhưng ở repo Rust thì đọc
/// `apps/john-tran/Cargo.toml` trên nhánh main của JOHNTRAN-RS.
/// Chạy nền sau banner, timeout 10s, lỗi/mất mạng thì im lặng —
/// không bao giờ làm crash bot hay chậm khởi động.
async fn check_new_version() {
    let current = env!("CARGO_PKG_VERSION");
    let url = "https://raw.githubusercontent.com/DEVTRAN07/JOHNTRAN-RS/main/apps/john-tran/Cargo.toml";
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    else {
        return;
    };
    let Ok(resp) = client.get(url).send().await else {
        return;
    };
    let Ok(text) = resp.text().await else {
        return;
    };
    let Some(remote) = parse_package_version(&text) else {
        return;
    };
    if version_newer(&remote, current) {
        // Đúng format warn của JS: "New version: X".
        println!(
            "{C_WARN}{} » New version: {remote} (đang dùng {current}) — git pull để cập nhật{C_RESET}",
            hcm_timestamp()
        );
    }
}

fn bridge_bin() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default()
        .join("bridge")
}

fn make_store(log: &StartupLog) -> Arc<Store> {
    let supabase_url = std::env::var("SUPABASE_URL").unwrap_or_default();
    let supabase_key = std::env::var("SUPABASE_SERVICE_KEY")
        .or_else(|_| std::env::var("SUPABASE_ANON_KEY"))
        .unwrap_or_default();
    let force_json = std::env::var("DB_DRIVER").or_else(|_| std::env::var("JT_DB_DRIVER"))
        .map(|v| v.to_lowercase() == "json")
        .unwrap_or(false)
        || std::env::var("SUPABASE_DISABLE")
            .map(|v| v.to_lowercase() == "true")
            .unwrap_or(false);
    if !force_json && !supabase_url.is_empty() && !supabase_key.is_empty() {
        log.info("[db] Database: Supabase");
        return Arc::new(Store::new_supabase(&supabase_url, &supabase_key));
    }
    let db_file = std::env::var("DB_FILE").or_else(|_| std::env::var("JT_DB_FILE")).unwrap_or_else(|_| "data/store.json".to_string());
    log.info(&format!("[db] Database: JSON store ({db_file})"));
    Arc::new(Store::new_json(&db_file))
}

async fn login_with_retry(
    cfg: &Config,
    health_state: &Arc<HealthState>,
    log: &StartupLog,
) -> Result<ZaloBot, String> {
    // Thử cookie trước như JS cũ.
    let self_listen = cfg.zalo_client_config.self_listen;
    // Giai đoạn SDK "login_cookie" cho /stats (khớp JS
    // `trackZaloSdkPhaseLatency` — đo cả lần thành công lẫn thất bại).
    let login_started = Instant::now();
    let cookie_result = ZaloBot::login_cookie(&cfg.account_file, self_listen).await;
    shared_metrics().record_sdk_phase(
        "login_cookie",
        login_started.elapsed().as_secs_f64() * 1000.0,
    );
    match cookie_result {
        Ok(bot) => {
            log.info(&format!("[zalo] Đã đăng nhập bằng cookie, uid={}", bot.uid));
            return Ok(bot);
        }
        Err(e) => {
            log.warn(&format!("[zalo] Login bằng cookie thất bại: {e}, chuyển sang QR..."));
        }
    }
    if !cfg.login_qrcode {
        return Err("Cookie không hợp lệ và đăng nhập QR bị tắt".to_string());
    }
    // QR tối đa 8 lần, backoff 1s -> 15s như JS cũ.
    let mut attempts = 0;
    loop {
        attempts += 1;
        {
            let mut msg = health_state.login_message.write().await;
            *msg = "Đang chờ quét mã QR — mở /qr để xem".to_string();
        }
        // Giai đoạn SDK "login_qr" cho /stats (mỗi lần thử quét đều
        // đo 1 mẫu — lần chờ user quét có thể kéo dài, đúng bản chất
        // "giai đoạn login" của JS).
        let qr_started = Instant::now();
        let qr_result = ZaloBot::login_qr(
            &cfg.user_agent,
            &cfg.account_file,
            Some(&cfg.qrcode_path),
            self_listen,
        )
        .await;
        shared_metrics().record_sdk_phase(
            "login_qr",
            qr_started.elapsed().as_secs_f64() * 1000.0,
        );
        match qr_result {
            Ok(bot) => {
                log.info(&format!("[zalo] Đã đăng nhập bằng QR, uid={}", bot.uid));
                return Ok(bot);
            }
            Err(e) => {
                log.warn(&format!("[zalo] QR lần {attempts} thất bại: {e}"));
                if attempts >= 8 {
                    return Err(format!("QR thất bại quá 8 lần: {e}"));
                }
                let delay = std::cmp::min(1000u64 * (1 << (attempts - 1)), 15000);
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
    }
}

#[tokio::main]
async fn main() {
    // Chế độ updater tách riêng cho /update trực tiếp (không supervisor):
    // không login, không mở health server — pull + build + exec bot mới
    // rồi thoát. Cờ sai cú pháp thì báo usage và exit 2 thay vì boot
    // bot thường (tránh chạy 2 bot chồng nhau).
    let argv: Vec<String> = std::env::args().collect();
    if self_update::is_self_update_invocation(&argv) {
        match self_update::parse_self_update_args(&argv) {
            Some((repo_dir, bot_args)) => self_update::run_self_update(&repo_dir, &bot_args),
            None => {
                eprintln!("usage: john-tran --jt-self-update <repo_dir> [-- <argv bot>]");
                exit(2);
            }
        }
    }
    tracing_subscriber::fmt::init();
    banner();
    // Kiểm tra version mới ở nền (như JS) — lỗi/mất mạng thì im lặng.
    tokio::spawn(check_new_version());

    let config_path = std::env::var("CONFIG").or_else(|_| std::env::var("JT_CONFIG")).unwrap_or_else(|_| "config.toml".to_string());
    let cfg = config::load(&config_path);
    // Debug chỉ in khi logging_level: debug hoặc DEBUG=1 — khớp JS.
    let log = StartupLog::new(
        cfg.logging_level.eq_ignore_ascii_case("debug")
            || std::env::var("DEBUG").map(|v| v == "1").unwrap_or(false),
    );
    log.info(&format!(
        "[config] prefix={} name={} admin={} support={} self_cmd={} self_listen={}",
        cfg.prefix,
        cfg.name_bot,
        cfg.admin_bot.len(),
        cfg.support_bot.len(),
        cfg.allow_self_command,
        cfg.zalo_client_config.self_listen
    ));
    for (i, id) in cfg.admin_bot.iter().enumerate() {
        log.info(&format!(
            "[config]  ID ADMIN {}: {}",
            i + 1,
            if id.is_empty() { "Trống" } else { id }
        ));
    }
    // Chi tiết hơn JS: JS không in số lệnh đã nạp. Số nhóm lấy từ đúng
    // bảng menu (/menu dùng collect_menu_groups) — 10 nhóm, 64 lệnh.
    let command_total = commands::admin::COMMAND_REGISTRY.len();
    let group_total = commands::admin::collect_menu_groups(true, true).len();
    log.info(&format!(
        "[boot] Đã nạp {command_total} lệnh trong {group_total} nhóm · Rust {} · prefix {}",
        env!("CARGO_PKG_VERSION"),
        cfg.prefix
    ));
    log.debug(&format!(
        "[boot] config={config_path} · logging_level={} · account_file={}",
        cfg.logging_level,
        cfg.account_file.display()
    ));

    // Health server trước login.
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8000);
    let health_state = HealthState::new(cfg.qrcode_path.clone());
    let health_handle = tokio::spawn(health::start(port, health_state.clone()));
    // Chi tiết hơn JS: panel có URL mở trực tiếp (JS không in dòng này).
    log.info(&format!(
        "[panel] Panel quản lý: http://localhost:{port}/panel · Health: http://localhost:{port}/health"
    ));

    // Bridge (canvas/image/media) nếu có binary cùng thư mục.
    let mut bridge = if bridge_bin().exists() {
        match tokio::process::Command::new(bridge_bin()).spawn() {
            Ok(child) => {
                log.info("[rust] bridge đã chạy");
                Some(child)
            }
            Err(e) => {
                log.warn(&format!("[rust] không chạy được bridge: {e}"));
                None
            }
        }
    } else {
        None
    };

    let store = make_store(&log);
    // Panel quản lý bot (crates/panel): chung cổng health ($PORT),
    // route /panel + /panel/api/*. Token lấy từ config.toml (panel.token).
    let panel_state = panel::PanelState::new(
        store.clone(),
        cfg.panel.token.clone(),
        cfg.name_bot.clone(),
        cfg.prefix.clone(),
        cfg.admin_bot.len(),
        cfg.support_bot.len(),
    );
    // Game web (DESIGN.md §3/§8): admin bot để kiểm tra quyền on/off/reset
    // trên web; base_url để mint link game (rỗng = http://localhost:8000).
    panel_state.set_admin_uids(cfg.admin_bot.clone());
    panel_state.set_game_base_url(cfg.game.base_url.clone());
    panel_state.push_log("[rust] Panel đã khởi động — mở /panel trên cổng health");
    health_state.set_panel(panel_state.clone()).await;
    // Supabase: đợi sync xong mới xử lý tin (best-effort, như JS cũ).
    if let Err(e) = store.sync().await {
        log.warn(&format!(
            "[db] Chưa đồng bộ được database: {e} (vẫn chạy tiếp với mirror/cache)"
        ));
    }
    let router = Arc::new(Router::new(cfg.clone(), store.clone()));
    // Lỗi 2.2 (phía panel): panel ghi toggle anti thẳng vào store nên
    // observer anti trong RAM của router sẽ cũ nếu không refresh — nối
    // panel vào Router::refresh_observation: mỗi lần panel ghi toggle
    // xong, hook spawn task refresh cho đúng nhóm đó. Spawn thay vì
    // await để không chặn response HTTP của panel; lỗi refresh chỉ log
    // ra stderr (observer sẽ đồng bộ lại ở lần refresh sau).
    // Lưu ý: hook này chỉ refresh observer (phục vụ log
    // `mode="observe"`); cache thiết lập nhóm mà đường thực thi anti
    // đọc (`SettingsCache`, TTL 60s) được xóa bởi hook riêng mà
    // `listen::serve` đăng ký sau khi tạo cache
    // (`PanelState::set_settings_invalidate_hook`).
    {
        let router_for_panel = router.clone();
        panel_state.set_refresh_hook(Arc::new(move |thread_id: &str| {
            let router = router_for_panel.clone();
            let thread_id = thread_id.to_string();
            tokio::spawn(async move {
                if let Err(e) = router.refresh_observation(&thread_id).await {
                    eprintln!("[panel] refresh_observation {thread_id} lỗi: {e}");
                }
            });
        }));
    }

    // Login (cookie -> QR).
    let bot = match login_with_retry(&cfg, &health_state, &log).await {
        Ok(b) => b,
        Err(e) => {
            log.error(&format!("[zalo] Lỗi đăng nhập: {e}"));
            let mut msg = health_state.login_message.write().await;
            *msg = format!("Đăng nhập thất bại: {e}");
            health_handle.abort();
            if let Some(mut b) = bridge.take() {
                let _ = b.kill().await;
            }
            exit(1);
        }
    };
    let bot = Arc::new(bot);
    // Gắn bot đã login vào router để các lệnh cần API Zalo (adduser,
    // /bot status, anti, spam, delmsg...) hoạt động; đồng thời cho
    // router biết đường dẫn config.toml (CONFIG) để /reloadconfig
    // đọc đúng file.
    router.set_bot(bot.clone()).await;
    // Seed tên của chính acc bot (tag @tên): lookup tên cho uid của bot
    // hay trượt nên tag hiện số UID — lấy 1 lần sau login, chạy nền.
    {
        let bot_seed = bot.clone();
        let router_seed = router.clone();
        tokio::spawn(async move {
            router_seed.seed_own_name(&bot_seed).await;
        });
    }
    router.set_config_path(config_path).await;
    // Làm ấm client_id SoundCloud ở nền để lệnh /scl đầu tiên sau
    // restart không phải chờ discovery (~10s trên log live 19:04).
    router.spawn_music_warmup();
    // Render trước bảng mục /stk lúc boot (chỉ render, không upload)
    // để làm ấm font + cache render — xem `spawn_render_warmup`.
    router.spawn_render_warmup();
    // Làm ấm cache preview khung Premium ở nền để lệnh /stk premium
    // đầu tiên sau restart không phải tải 20 preview (~10s trên log
    // live 2026-12-03 15:38). Best-effort, không chặn boot.
    router.spawn_stk_preview_warmup();
    // Gắn bot vào panel (tra tên nhóm + gửi tin từ mục Zalo Chat).
    panel_state.set_bot(bot.clone());
    panel_state.set_logged_in(true);
    panel_state.push_log(&format!("[zalo] Đã đăng nhập, uid={}", bot.uid));
    health_state
        .logged_in
        .store(true, std::sync::atomic::Ordering::SeqCst);
    {
        let mut msg = health_state.login_message.write().await;
        *msg = "Đã đăng nhập, đang lắng nghe tin nhắn".to_string();
    }
    log.info(&format!("[zalo] Đã đăng nhập thành công, uid={}", bot.uid));

    // Báo cáo kết quả /update từ lần chạy trước (nếu supervisor đã
    // ghi data/update-result.json): gửi về đúng nhóm rồi xóa file.
    // Best-effort — gửi lỗi thì chỉ log, không làm hỏng boot.
    // Gọi TRƯỚC listen::serve để báo cáo gửi ngay khi bot lên.
    // repo_dir() (REPO_DIR rồi cwd, tuyệt đối) — cùng chuẩn với
    // router::write_update_request, để bot chạy từ thư mục khác repo
    // vẫn đọc được file supervisor ghi.
    let repo_dir = router::repo_dir();
    if let Some(report) = update_report::read_pending_update_report(&repo_dir, &cfg.name_bot) {
        if let Err(e) = bot
            .send_message(&report.thread_id, &report.text, report.thread_type == 1)
            .await
        {
            log.warn(&format!("[update] Không gửi được báo cáo cập nhật: {e}"));
        }
    }

    // Giữ ấm connection pool HTTP (slow3): reqwest pool hết hạn sau 90s
    // idle (Zalo-RS http.rs `pool_idle_timeout`), mà lệnh cách nhau hàng
    // phút nên POST đầu tiên của mỗi lệnh luôn phải mở lại DNS+TCP+TLS —
    // log live 20:45: /bot on 1 POST text mất 1958ms (queue_ms=1, không
    // phải hàng đợi). Task nền gọi keep_alive() mỗi 45s (< 90s) để giữ 1
    // kết nối sống tới host chat (wpa.chat.zalo.me).
    // QUAN TRỌNG sau head mới (fast-ack): listen.rs mới gửi ACK sau 250ms
    // với timeout chỉ 500ms — POST lạnh ~2s thì ACK timeout, user không
    // thấy gì; chỉ khi pool ấm thì ACK mới về kịp 500ms. Warmer này là
    // điều kiện để fast-ack hoạt động, không phải tối ưu phụ.
    // Giới hạn đã biết: tin nhóm gửi qua service "group"
    // (/api/group/sendmsg), keep_alive chỉ ấm service "chat" — nếu 2
    // service khác host thì ACK nhóm vẫn lạnh; đo live sẽ quyết định
    // (log "fast ACK timeout" + first-response stats trên head mới).
    // Best-effort: lỗi chỉ log, không ảnh hưởng listen.
    {
        let warm_bot = bot.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(45));
            loop {
                tick.tick().await;
                if let Err(e) = warm_bot.keep_alive().await {
                    eprintln!("[warm] keep_alive lỗi: {e}");
                }
            }
        });
    }

    // Vòng listen chính (tách sang listen.rs): tự reconnect như JS cũ
    // (delay 5s -> 60s, tối đa 3 lần fail liên tiếp thì thoát code 2
    // để supervisor restart). Trả về khi vòng listen kết thúc.
    // panel_state đi kèm để đếm tin/lệnh/lỗi + ghi log cho panel.
    listen::serve(bot, router, panel_state).await;

    health_handle.abort();
    if let Some(mut b) = bridge.take() {
        let _ = b.kill().await;
        let _ = b.wait().await;
    }
    log.info("[rust] Shutdown complete");
    exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_format() {
        let ts = hcm_timestamp();
        assert_eq!(ts.len(), 10, "timestamp phải là [HH:mm:ss], got {ts}");
        assert!(ts.starts_with('[') && ts.ends_with(']'));
        assert_eq!(&ts[3..4], ":");
        assert_eq!(&ts[6..7], ":");
    }

    #[test]
    fn redact_secrets() {
        // Tham số nhạy cảm trong URL -> che, tham số thường giữ nguyên.
        assert_eq!(
            redact("https://x.test/?token=abc123&ok=1"),
            "https://x.test/?token=***&ok=1"
        );
        assert_eq!(
            redact("https://x.test/?imei=1234567890&ok=1"),
            "https://x.test/?imei=***&ok=1"
        );
        // Authorization / Bearer -> che tới cuối dòng.
        assert_eq!(
            redact("Authorization: Bearer abc.def.ghi"),
            "Authorization: ***"
        );
        // Google API key AIza... -> che.
        assert_eq!(
            redact("key=AIzaSyAbcdefghij1234567890"),
            "key=***"
        );
        // Văn bản thường không bị đụng.
        assert_eq!(redact("hello world"), "hello world");
        assert_eq!(
            redact("[zalo] Đã đăng nhập bằng cookie, uid=123"),
            "[zalo] Đã đăng nhập bằng cookie, uid=123"
        );
    }

    #[test]
    fn version_newer_cases() {
        assert!(version_newer("4.0.1", "4.0.0"));
        assert!(version_newer("5.0.0", "4.0.0"));
        assert!(!version_newer("4.0.0", "4.0.0"));
        // Remote cũ hơn local thì không warn.
        assert!(!version_newer("1.2.0", "4.0.0"));
        assert!(!version_newer("3.9.9", "4.0.0"));
    }

    #[test]
    fn parse_version() {
        let toml = "[package]\nname = \"john-tran\"\nversion = \"4.0.0\"\n";
        assert_eq!(parse_package_version(toml).as_deref(), Some("4.0.0"));
        // version ở section khác thì không lấy.
        assert_eq!(
            parse_package_version("[dependencies]\nversion = \"9.9.9\"\n"),
            None
        );
        assert_eq!(parse_package_version(""), None);
    }
}
