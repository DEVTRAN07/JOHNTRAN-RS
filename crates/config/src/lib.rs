// Đọc config.yml tối thiểu, không cần serde_yaml.
// Bao phủ toàn bộ key trong config.yml + DEFAULTS của JS
// (core/config/index.js): prefix, name_bot, admin/support, allow_*,
// account_file, qrcode_path, login_qrcode, save_cookie, hot_reload,
// check_update, logging_level, device, admin (kể cả admin.users mà
// caro.js dùng), privacy, services, music, canvas, panel,
// zalo_client_config, ai, media, autodown.
// Thiếu field → giá trị mặc định (xem Default từng struct), không lỗi.
// Key lạ được bỏ qua, không crash.
// Env override kiểu JS: mọi biến JT_<SECTION>__<KEY> / JT_<KEY> thắng
// giá trị trong file; file .env cạnh config.yml được đọc như JS loadDotEnv
// (chỉ khi env thật chưa có key đó).

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct PrivacyConfig {
    pub allow_all_hosts: bool,
    pub allowed_hosts: Vec<String>,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            allow_all_hosts: false,
            allowed_hosts: vec![],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServicesConfig {
    pub media_downloader_url: String,
    pub tiktok_api_url: String,
    pub facebook_api_url: String,
    /// Token Graph API. Trong config.yml key thật là `facebook_access_token`
    /// (parser chấp nhận cả `facebook_api_token` làm alias).
    pub facebook_api_token: String,
    pub dpaste_url: String,
}

impl Default for ServicesConfig {
    fn default() -> Self {
        Self {
            media_downloader_url: String::new(),
            tiktok_api_url: String::new(),
            facebook_api_url: "https://graph.facebook.com/v19.0".to_string(),
            facebook_api_token: String::new(),
            dpaste_url: "https://dpaste.com/api/v2/".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MusicConfig {
    pub max_results: u32,
    /// Thời gian nhớ danh sách chọn bài (ms).
    pub cache_ttl: u64,
    pub soundcloud_client_id: String,
    pub soundcloud_client_secret: String,
}

impl Default for MusicConfig {
    fn default() -> Self {
        Self {
            max_results: 5,
            cache_ttl: 300_000,
            soundcloud_client_id: String::new(),
            soundcloud_client_secret: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CanvasConfig {
    pub theme: String,
    pub width: u32,
    pub quality: u32,
}

impl Default for CanvasConfig {
    fn default() -> Self {
        Self {
            theme: "photo-library".to_string(),
            width: 750,
            quality: 100,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PanelConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub token: String,
    pub bridge_token: String,
    pub allowed_origins: Vec<String>,
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "0.0.0.0".to_string(),
            port: 3000,
            token: String::new(),
            bridge_token: String::new(),
            allowed_origins: vec![],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ZaloClientConfig {
    /// Trong config.yml key là `selfListen` (camelCase); parser chấp nhận
    /// cả `self_listen`.
    pub self_listen: bool,
    /// Số lần thử lại khi gọi Zalo client lỗi. Không có trong config.yml
    /// hiện tại → mặc định 3.
    pub retry: u32,
    pub logging: String,
}

impl Default for ZaloClientConfig {
    fn default() -> Self {
        Self {
            self_listen: true,
            retry: 3,
            logging: "info".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MediaConfig {
    pub tiktok_cookies: String,
    pub facebook_cookies: String,
    pub youtube_cookies: String,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            tiktok_cookies: String::new(),
            facebook_cookies: String::new(),
            youtube_cookies: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AutodownConfig {
    pub enabled: bool,
    pub rate_limit_max: u32,
    pub rate_limit_window_ms: u64,
    pub circuit_fail_threshold: u32,
    pub circuit_cooldown_ms: u64,
    pub url_dedup_ttl_ms: u64,
    pub cache_ttl_ms: u64,
    pub max_concurrent_downloads: u32,
    pub max_video_mb: u32,
}

impl Default for AutodownConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rate_limit_max: 5,
            rate_limit_window_ms: 300_000,
            circuit_fail_threshold: 3,
            circuit_cooldown_ms: 600_000,
            url_dedup_ttl_ms: 120_000,
            cache_ttl_ms: 600_000,
            max_concurrent_downloads: 3,
            max_video_mb: 200,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub tts_enabled: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            tts_enabled: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub prefix: String,
    pub name_bot: String,
    pub admin_bot: Vec<String>,
    pub support_bot: Vec<String>,
    pub allow_private_command: bool,
    pub allow_self_command: bool,
    pub account_file: PathBuf,
    pub qrcode_path: PathBuf,
    pub login_qrcode: bool,
    pub user_agent: String,
    /// Có trong config.yml (`save_cookie: true`); trước đây parser bỏ qua.
    pub save_cookie: bool,
    pub allow_self_anti: bool,
    pub hot_reload: bool,
    /// JS DEFAULTS (core/config/index.js); chưa có consumer trong JS ngoài
    /// khai báo mặc định — giữ để sau này bật/tắt kiểm tra update.
    pub check_update: bool,
    /// JS DEFAULTS; utils/logger.js chỉ in debug khi = "debug".
    pub logging_level: String,
    /// JS `admin.users` (plugins/commands/caro.js isAdmin gộp với
    /// global.users.admin); không có trong DEFAULTS của JS nhưng được đọc
    /// khi có trong file.
    pub admin_users: Vec<String>,
    /// Lệnh nhạy (role 2) chỉ chạy trong nhóm admin đã đăng ký qua Panel.
    pub require_admin_group_for_sensitive: bool,
    pub privacy: PrivacyConfig,
    pub services: ServicesConfig,
    pub music: MusicConfig,
    pub canvas: CanvasConfig,
    pub panel: PanelConfig,
    pub zalo_client_config: ZaloClientConfig,
    pub ai: AiConfig,
    pub media: MediaConfig,
    pub autodown: AutodownConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            prefix: "/".to_string(),
            // JS DEFAULTS (core/config/index.js); config.yml trong repo ghi đè.
            name_bot: "JohnTran Bot".to_string(),
            admin_bot: vec![],
            support_bot: vec![],
            allow_private_command: false,
            // JS DEFAULTS = false; config.yml trong repo bật true.
            allow_self_command: false,
            account_file: PathBuf::from("account.json"),
            qrcode_path: PathBuf::from("qr.png"),
            login_qrcode: true,
            user_agent: "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0".to_string(),
            save_cookie: true,
            allow_self_anti: true,
            hot_reload: true,
            check_update: true,
            logging_level: "info".to_string(),
            admin_users: vec![],
            require_admin_group_for_sensitive: false,
            privacy: PrivacyConfig::default(),
            services: ServicesConfig::default(),
            music: MusicConfig::default(),
            canvas: CanvasConfig::default(),
            panel: PanelConfig::default(),
            zalo_client_config: ZaloClientConfig::default(),
            ai: AiConfig::default(),
            media: MediaConfig::default(),
            autodown: AutodownConfig::default(),
        }
    }
}

fn strip_inline_comment(s: &str) -> &str {
    // Bỏ " # comment" sau giá trị. Giá trị trong config này không chứa '#'
    // trong dấu ngoặc kép, nên cắt ở " # " đầu tiên là an toàn.
    match s.find(" #") {
        Some(idx) => s[..idx].trim(),
        None => s.trim(),
    }
}

fn strip_quotes(s: &str) -> String {
    let s = strip_inline_comment(s.trim());
    let s = s.strip_prefix('"').unwrap_or(s);
    let s = s.strip_suffix('"').unwrap_or(s);
    let s = s.strip_prefix('\'').unwrap_or(s);
    let s = s.strip_suffix('\'').unwrap_or(s);
    s.trim().to_string()
}

fn parse_bool(s: &str) -> bool {
    let first = strip_inline_comment(s)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    matches!(first.as_str(), "true" | "yes" | "1")
}

fn parse_u64(s: &str, fallback: u64) -> u64 {
    strip_inline_comment(s)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .parse::<u64>()
        .unwrap_or(fallback)
}

fn parse_u32(s: &str, fallback: u32) -> u32 {
    parse_u64(s, fallback as u64) as u32
}

fn parse_u16(s: &str, fallback: u16) -> u16 {
    parse_u64(s, fallback as u64) as u16
}

/// Bỏ cặp dấu ngoặc kép/đơn bao quanh giá trị env (không cắt comment như
/// strip_quotes — giá trị env có thể chứa '#').
fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 {
        let (first, last) = (s.as_bytes()[0], s.as_bytes()[s.len() - 1]);
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return s[1..s.len() - 1].to_string();
        }
    }
    s.to_string()
}

/// Tách giá trị env dạng danh sách theo dấu phẩy (kiểu JS parseEnvValue).
fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn parse_bool_env(s: &str) -> bool {
    matches!(s.trim().to_lowercase().as_str(), "true" | "yes" | "1")
}

fn parse_u64_env(s: &str, fallback: u64) -> u64 {
    s.trim().parse::<u64>().unwrap_or(fallback)
}

fn parse_u32_env(s: &str, fallback: u32) -> u32 {
    parse_u64_env(s, fallback as u64) as u32
}

fn parse_u16_env(s: &str, fallback: u16) -> u16 {
    parse_u64_env(s, fallback as u64) as u16
}

/// Đọc file `.env` cạnh config.yml, kiểu JS loadDotEnv
/// (core/config/index.js): bỏ dòng trống/comment, tách ở dấu `=` đầu tiên,
/// bỏ ngoặc kép quanh giá trị. Không chạm process.env — các cặp trả về chỉ
/// được dùng khi env thật chưa có key đó.
fn read_dotenv(dir: &std::path::Path) -> Vec<(String, String)> {
    let raw = match std::fs::read_to_string(dir.join(".env")) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_string();
        if key.is_empty() {
            continue;
        }
        out.push((key, unquote(v.trim())));
    }
    out
}

/// Env thật thắng, .env chỉ lấp chỗ trống (như JS: .env không ghi đè env).
fn env_or_dotenv(key: &str, dotenv: &[(String, String)]) -> Option<String> {
    match std::env::var(key) {
        Ok(v) if !v.is_empty() => Some(v),
        _ => dotenv
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty()),
    }
}

/// Gán một giá trị env vào đúng field theo đường dẫn đã lowercase, tách
/// theo `__` (JS: `JT_MUSIC__MAX_RESULTS` → music.max_results).
/// Đường dẫn không biết → bỏ qua (key lạ không crash).
fn apply_env_value(cfg: &mut Config, path: &[String], raw: &str) {
    let seg = |i: usize| path.get(i).map(|s| s.as_str()).unwrap_or("");
    match (seg(0), seg(1), path.len()) {
        ("prefix", "", 1) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.prefix = v;
            }
        }
        ("name_bot", "", 1) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.name_bot = v;
            }
        }
        ("account_file", "", 1) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.account_file = PathBuf::from(v);
            }
        }
        ("qrcode_path", "", 1) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.qrcode_path = PathBuf::from(v);
            }
        }
        ("login_qrcode", "", 1) => cfg.login_qrcode = parse_bool_env(raw),
        ("save_cookie", "", 1) => cfg.save_cookie = parse_bool_env(raw),
        ("allow_private_command", "", 1) => cfg.allow_private_command = parse_bool_env(raw),
        ("allow_self_command", "", 1) => cfg.allow_self_command = parse_bool_env(raw),
        ("allow_self_anti", "", 1) => cfg.allow_self_anti = parse_bool_env(raw),
        ("hot_reload", "", 1) => cfg.hot_reload = parse_bool_env(raw),
        ("check_update", "", 1) => cfg.check_update = parse_bool_env(raw),
        ("logging_level", "", 1) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.logging_level = v;
            }
        }
        ("device", "user_agent", 2) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.user_agent = v;
            }
        }
        ("admin", "require_admin_group_for_sensitive", 2) => {
            cfg.require_admin_group_for_sensitive = parse_bool_env(raw)
        }
        ("admin", "users", 2) => cfg.admin_users = split_list(raw),
        ("privacy", "allow_all_hosts", 2) => cfg.privacy.allow_all_hosts = parse_bool_env(raw),
        ("privacy", "allowed_hosts", 2) => cfg.privacy.allowed_hosts = split_list(raw),
        ("services", "media_downloader_url", 2) => {
            cfg.services.media_downloader_url = unquote(raw)
        }
        ("services", "tiktok_api_url", 2) => cfg.services.tiktok_api_url = unquote(raw),
        ("services", "facebook_api_url", 2) => cfg.services.facebook_api_url = unquote(raw),
        ("services", "facebook_api_token" | "facebook_access_token", 2) => {
            cfg.services.facebook_api_token = unquote(raw)
        }
        ("services", "dpaste_url", 2) => cfg.services.dpaste_url = unquote(raw),
        ("music", "max_results", 2) => {
            cfg.music.max_results = parse_u32_env(raw, cfg.music.max_results)
        }
        ("music", "cache_ttl", 2) => {
            cfg.music.cache_ttl = parse_u64_env(raw, cfg.music.cache_ttl)
        }
        ("music", "soundcloud_client_id", 2) => {
            cfg.music.soundcloud_client_id = unquote(raw)
        }
        ("music", "soundcloud_client_secret", 2) => {
            cfg.music.soundcloud_client_secret = unquote(raw)
        }
        ("canvas", "theme", 2) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.canvas.theme = v;
            }
        }
        ("canvas", "width", 2) => cfg.canvas.width = parse_u32_env(raw, cfg.canvas.width),
        ("canvas", "quality", 2) => cfg.canvas.quality = parse_u32_env(raw, cfg.canvas.quality),
        ("panel", "enabled", 2) => cfg.panel.enabled = parse_bool_env(raw),
        ("panel", "host", 2) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.panel.host = v;
            }
        }
        ("panel", "port", 2) => cfg.panel.port = parse_u16_env(raw, cfg.panel.port),
        ("panel", "token", 2) => cfg.panel.token = unquote(raw),
        ("panel", "bridge_token", 2) => cfg.panel.bridge_token = unquote(raw),
        ("panel", "allowed_origins", 2) => cfg.panel.allowed_origins = split_list(raw),
        ("zalo_client_config", "selflisten" | "self_listen", 2) => {
            cfg.zalo_client_config.self_listen = parse_bool_env(raw)
        }
        ("zalo_client_config", "retry", 2) => {
            cfg.zalo_client_config.retry = parse_u32_env(raw, cfg.zalo_client_config.retry)
        }
        ("zalo_client_config", "logging", 2) => {
            let v = unquote(raw);
            if !v.is_empty() {
                cfg.zalo_client_config.logging = v;
            }
        }
        ("ai", "tts_enabled", 2) => cfg.ai.tts_enabled = parse_bool_env(raw),
        ("media", "tiktok_cookies", 2) => cfg.media.tiktok_cookies = unquote(raw),
        ("media", "facebook_cookies", 2) => cfg.media.facebook_cookies = unquote(raw),
        ("media", "youtube_cookies", 2) => cfg.media.youtube_cookies = unquote(raw),
        ("autodown", "enabled", 2) => cfg.autodown.enabled = parse_bool_env(raw),
        ("autodown", "rate_limit_max", 2) => {
            cfg.autodown.rate_limit_max = parse_u32_env(raw, cfg.autodown.rate_limit_max)
        }
        ("autodown", "rate_limit_window_ms", 2) => {
            cfg.autodown.rate_limit_window_ms =
                parse_u64_env(raw, cfg.autodown.rate_limit_window_ms)
        }
        ("autodown", "circuit_fail_threshold", 2) => {
            cfg.autodown.circuit_fail_threshold =
                parse_u32_env(raw, cfg.autodown.circuit_fail_threshold)
        }
        ("autodown", "circuit_cooldown_ms", 2) => {
            cfg.autodown.circuit_cooldown_ms =
                parse_u64_env(raw, cfg.autodown.circuit_cooldown_ms)
        }
        ("autodown", "url_dedup_ttl_ms", 2) => {
            cfg.autodown.url_dedup_ttl_ms = parse_u64_env(raw, cfg.autodown.url_dedup_ttl_ms)
        }
        ("autodown", "cache_ttl_ms", 2) => {
            cfg.autodown.cache_ttl_ms = parse_u64_env(raw, cfg.autodown.cache_ttl_ms)
        }
        ("autodown", "max_concurrent_downloads", 2) => {
            cfg.autodown.max_concurrent_downloads =
                parse_u32_env(raw, cfg.autodown.max_concurrent_downloads)
        }
        ("autodown", "max_video_mb", 2) => {
            cfg.autodown.max_video_mb = parse_u32_env(raw, cfg.autodown.max_video_mb)
        }
        _ => {}
    }
}

/// Áp dụng mọi biến `JT_*` trong env thật + các cặp từ .env (chỉ khi env
/// thật chưa có key đó), kiểu JS applyEnvOverrides. Chạy sau khi parse file
/// nên env thắng file — đúng thứ tự của JS.
fn apply_env_overrides(cfg: &mut Config, dotenv: &[(String, String)]) {
    let mut vars: Vec<(String, String)> =
        std::env::vars().filter(|(k, _)| k.starts_with("JT_")).collect();
    for (k, v) in dotenv {
        if std::env::var(k).is_err() {
            vars.push((k.clone(), v.clone()));
        }
    }
    for (k, v) in &vars {
        let Some(rest) = k.strip_prefix("JT_") else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let path: Vec<String> = rest
            .to_lowercase()
            .split("__")
            .map(|s| s.to_string())
            .collect();
        apply_env_value(cfg, &path, v);
    }
}

pub fn load(path: &str) -> Config {
    let mut cfg = Config::default();
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return cfg,
    };
    let mut section = "";
    for line in raw.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        // Key: value ở top-level (indent 0).
        if indent == 0 {
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                // Key có giá trị rỗng = mở section/list mới; có giá trị =
                // scalar top-level (và đóng section đang mở).
                section = if val.is_empty() { key } else { "" };
                match key {
                    "prefix" => {
                        if !val.is_empty() {
                            cfg.prefix = strip_quotes(val);
                        }
                    }
                    "name_bot" => {
                        if !val.is_empty() {
                            cfg.name_bot = strip_quotes(val);
                        }
                    }
                    "account_file" => {
                        if !val.is_empty() {
                            cfg.account_file = PathBuf::from(strip_quotes(val));
                        }
                    }
                    "qrcode_path" => {
                        if !val.is_empty() {
                            cfg.qrcode_path = PathBuf::from(strip_quotes(val));
                        }
                    }
                    "login_qrcode" => cfg.login_qrcode = parse_bool(val),
                    "save_cookie" => cfg.save_cookie = parse_bool(val),
                    "allow_private_command" => cfg.allow_private_command = parse_bool(val),
                    "allow_self_command" => cfg.allow_self_command = parse_bool(val),
                    "allow_self_anti" => cfg.allow_self_anti = parse_bool(val),
                    "hot_reload" => cfg.hot_reload = parse_bool(val),
                    "check_update" => cfg.check_update = parse_bool(val),
                    "logging_level" => {
                        let l = strip_quotes(val);
                        if !l.is_empty() {
                            cfg.logging_level = l;
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        // List item "- xxx" trong section đang mở.
        if trimmed.starts_with("- ") {
            let item = strip_quotes(trimmed.trim_start_matches("- ").trim());
            if item.is_empty() {
                continue;
            }
            match section {
                "admin_bot" => cfg.admin_bot.push(item),
                "support_bot" => cfg.support_bot.push(item),
                // List con của section admin: `admin:\n  users:\n    - "uid"`.
                // (Section vẫn là "admin" vì dòng `users:` rỗng không đổi
                // section — xem nhánh key: value trong section.)
                "admin" => cfg.admin_users.push(item),
                "privacy" => cfg.privacy.allowed_hosts.push(item),
                "panel" => cfg.panel.allowed_origins.push(item),
                _ => {}
            }
            continue;
        }
        // Key: value trong section (indent >= 2).
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match (section, key) {
                ("device", "user_agent") => {
                    let ua = strip_quotes(val);
                    if !ua.is_empty() {
                        cfg.user_agent = ua;
                    }
                }
                ("admin", "require_admin_group_for_sensitive") => {
                    cfg.require_admin_group_for_sensitive = parse_bool(val)
                }
                ("privacy", "allow_all_hosts") => cfg.privacy.allow_all_hosts = parse_bool(val),
                ("services", "media_downloader_url") => {
                    cfg.services.media_downloader_url = strip_quotes(val)
                }
                ("services", "tiktok_api_url") => cfg.services.tiktok_api_url = strip_quotes(val),
                ("services", "facebook_api_url") => {
                    cfg.services.facebook_api_url = strip_quotes(val)
                }
                ("services", "facebook_api_token" | "facebook_access_token") => {
                    cfg.services.facebook_api_token = strip_quotes(val)
                }
                ("services", "dpaste_url") => cfg.services.dpaste_url = strip_quotes(val),
                ("music", "max_results") => {
                    cfg.music.max_results = parse_u32(val, cfg.music.max_results)
                }
                ("music", "cache_ttl") => {
                    cfg.music.cache_ttl = parse_u64(val, cfg.music.cache_ttl)
                }
                ("music", "soundcloud_client_id") => {
                    cfg.music.soundcloud_client_id = strip_quotes(val)
                }
                ("music", "soundcloud_client_secret") => {
                    cfg.music.soundcloud_client_secret = strip_quotes(val)
                }
                ("canvas", "theme") => {
                    let t = strip_quotes(val);
                    if !t.is_empty() {
                        cfg.canvas.theme = t;
                    }
                }
                ("canvas", "width") => cfg.canvas.width = parse_u32(val, cfg.canvas.width),
                ("canvas", "quality") => {
                    cfg.canvas.quality = parse_u32(val, cfg.canvas.quality)
                }
                ("panel", "enabled") => cfg.panel.enabled = parse_bool(val),
                ("panel", "host") => {
                    let h = strip_quotes(val);
                    if !h.is_empty() {
                        cfg.panel.host = h;
                    }
                }
                ("panel", "port") => cfg.panel.port = parse_u16(val, cfg.panel.port),
                ("panel", "token") => cfg.panel.token = strip_quotes(val),
                ("panel", "bridge_token") => cfg.panel.bridge_token = strip_quotes(val),
                ("zalo_client_config", "selfListen" | "self_listen") => {
                    cfg.zalo_client_config.self_listen = parse_bool(val)
                }
                ("zalo_client_config", "retry") => {
                    cfg.zalo_client_config.retry = parse_u32(val, cfg.zalo_client_config.retry)
                }
                ("zalo_client_config", "logging") => {
                    let l = strip_quotes(val);
                    if !l.is_empty() {
                        cfg.zalo_client_config.logging = l;
                    }
                }
                ("ai", "tts_enabled") => cfg.ai.tts_enabled = parse_bool(val),
                ("media", "tiktok_cookies") => cfg.media.tiktok_cookies = strip_quotes(val),
                ("media", "facebook_cookies") => cfg.media.facebook_cookies = strip_quotes(val),
                ("media", "youtube_cookies") => cfg.media.youtube_cookies = strip_quotes(val),
                ("autodown", "enabled") => cfg.autodown.enabled = parse_bool(val),
                ("autodown", "rate_limit_max") => {
                    cfg.autodown.rate_limit_max = parse_u32(val, cfg.autodown.rate_limit_max)
                }
                ("autodown", "rate_limit_window_ms") => {
                    cfg.autodown.rate_limit_window_ms =
                        parse_u64(val, cfg.autodown.rate_limit_window_ms)
                }
                ("autodown", "circuit_fail_threshold") => {
                    cfg.autodown.circuit_fail_threshold =
                        parse_u32(val, cfg.autodown.circuit_fail_threshold)
                }
                ("autodown", "circuit_cooldown_ms") => {
                    cfg.autodown.circuit_cooldown_ms =
                        parse_u64(val, cfg.autodown.circuit_cooldown_ms)
                }
                ("autodown", "url_dedup_ttl_ms") => {
                    cfg.autodown.url_dedup_ttl_ms = parse_u64(val, cfg.autodown.url_dedup_ttl_ms)
                }
                ("autodown", "cache_ttl_ms") => {
                    cfg.autodown.cache_ttl_ms = parse_u64(val, cfg.autodown.cache_ttl_ms)
                }
                ("autodown", "max_concurrent_downloads") => {
                    cfg.autodown.max_concurrent_downloads =
                        parse_u32(val, cfg.autodown.max_concurrent_downloads)
                }
                ("autodown", "max_video_mb") => {
                    cfg.autodown.max_video_mb = parse_u32(val, cfg.autodown.max_video_mb)
                }
                _ => {}
            }
        }
    }
    // Env override kiểu JS (core/config/index.js applyEnvOverrides + loadDotEnv):
    // - File .env cạnh config.yml được đọc trước (chỉ có tác dụng khi env thật
    //   chưa có key đó, như JS loadDotEnv).
    // - Mọi biến JT_<SECTION>__<KEY> / JT_<KEY> thắng giá trị trong file
    //   (JS chạy applyEnvOverrides sau khi nạp file; trước đây JT_PREFIX bị
    //   file ghi đè do áp dụng trước khi parse — đã sửa).
    // - Cookie không có tiền tố JT_ (TIKTOK_COOKIES...) vẫn được chấp nhận
    //   như cũ, kể cả khi khai trong .env.
    let config_dir = std::path::Path::new(path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let dotenv = read_dotenv(&config_dir);
    if let Some(v) = env_or_dotenv("TIKTOK_COOKIES", &dotenv) {
        cfg.media.tiktok_cookies = v;
    }
    if let Some(v) = env_or_dotenv("FACEBOOK_COOKIES", &dotenv) {
        cfg.media.facebook_cookies = v;
    }
    if let Some(v) = env_or_dotenv("YOUTUBE_COOKIES", &dotenv) {
        cfg.media.youtube_cookies = v;
    }
    apply_env_overrides(&mut cfg, &dotenv);
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn load_from_str(yaml: &str) -> Config {
        let mut f = tempfile_path();
        {
            let mut file = std::fs::File::create(&f).unwrap();
            file.write_all(yaml.as_bytes()).unwrap();
        }
        let cfg = load(f.to_str().unwrap());
        std::fs::remove_file(&f).ok();
        cfg
    }

    fn tempfile_path() -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "jt-config-test-{}-{}.yml",
            std::process::id(),
            n
        ))
    }

    #[test]
    fn loads_full_config_yml() {
        let path = format!("{}/../../config.yml", env!("CARGO_MANIFEST_DIR"));
        let cfg = load(&path);
        assert_eq!(cfg.prefix, "/");
        assert_eq!(cfg.admin_bot, vec!["418669971689260834"]);
        assert!(!cfg.privacy.allow_all_hosts);
        assert_eq!(cfg.privacy.allowed_hosts.len(), 51);
        assert!(cfg.privacy.allowed_hosts.contains(&"soundcloud.com".to_string()));
        assert_eq!(
            cfg.services.facebook_api_url,
            "https://graph.facebook.com/v19.0"
        );
        assert_eq!(cfg.services.dpaste_url, "https://dpaste.com/api/v2/");
        assert_eq!(cfg.music.max_results, 5);
        assert_eq!(cfg.music.cache_ttl, 300_000);
        assert_eq!(cfg.canvas.theme, "photo-library");
        assert_eq!(cfg.canvas.width, 750);
        assert_eq!(cfg.canvas.quality, 100);
        assert!(!cfg.panel.enabled);
        assert_eq!(cfg.panel.port, 3000);
        assert!(!cfg.require_admin_group_for_sensitive);
        assert!(cfg.hot_reload);
        assert!(cfg.zalo_client_config.self_listen);
        assert_eq!(cfg.zalo_client_config.logging, "info");
        assert!(cfg.allow_self_anti);
        assert!(cfg.ai.tts_enabled);
        assert!(cfg.autodown.enabled);
        assert_eq!(cfg.autodown.rate_limit_max, 5);
        assert_eq!(cfg.autodown.max_video_mb, 200);
        assert!(cfg.save_cookie);
        // Field mới (JS DEFAULTS / admin.users): file không có → default.
        assert!(cfg.admin_users.is_empty());
        assert!(cfg.check_update);
        assert_eq!(cfg.logging_level, "info");
        // Giá trị từ file thắng default JS.
        assert!(cfg.allow_self_command);
        assert_eq!(cfg.name_bot, "ᴶᴼᴴᴺ ᵀᴿᴬᴺ");
    }

    #[test]
    fn missing_fields_use_defaults_and_unknown_keys_ignored() {
        let cfg = load_from_str(
            "prefix: \"!\"\nunknown_section:\n  weird_key: 1\n  nested:\n    x: y\nprivacy:\n  allow_all_hosts: true\n",
        );
        assert_eq!(cfg.prefix, "!");
        assert!(cfg.privacy.allow_all_hosts);
        assert!(cfg.privacy.allowed_hosts.is_empty());
        // Default còn nguyên cho các field không có trong file.
        assert_eq!(cfg.music.max_results, 5);
        assert_eq!(cfg.canvas.theme, "photo-library");
        assert_eq!(cfg.autodown.max_video_mb, 200);
        assert_eq!(cfg.zalo_client_config.retry, 3);
        assert!(cfg.hot_reload);
        assert!(cfg.admin_users.is_empty());
        assert!(cfg.check_update);
        assert_eq!(cfg.logging_level, "info");
        // Default theo JS DEFAULTS (core/config/index.js).
        assert!(!cfg.allow_self_command);
        assert_eq!(cfg.name_bot, "JohnTran Bot");
    }

    #[test]
    fn danh_sach_admin_bo_chuoi_rong() {
        // config.yml ship sẵn `- ""` trong admin_bot/support_bot:
        // chuỗi rỗng phải bị lọc, không lọt vào danh sách.
        let cfg = load_from_str(
            "admin_bot:\n  - \"111\"\n  - \"\"\n  - \"222\"\nsupport_bot:\n  - \"\"\n",
        );
        assert_eq!(cfg.admin_bot, vec!["111", "222"]);
        assert!(cfg.support_bot.is_empty());
    }

    #[test]
    fn section_lists_and_scalars() {
        let cfg = load_from_str(
            "admin_bot:\n  - \"111\"\n  - \"222\"\nprivacy:\n  allowed_hosts:\n    - example.com\n    - api.example.com\npanel:\n  token: secret\n  allowed_origins:\n    - https://a.example\nservices:\n  facebook_access_token: tok123\nmusic:\n  max_results: 10\n",
        );
        assert_eq!(cfg.admin_bot, vec!["111", "222"]);
        assert_eq!(
            cfg.privacy.allowed_hosts,
            vec!["example.com", "api.example.com"]
        );
        assert_eq!(cfg.panel.token, "secret");
        assert_eq!(cfg.panel.allowed_origins, vec!["https://a.example"]);
        assert_eq!(cfg.services.facebook_api_token, "tok123");
        assert_eq!(cfg.music.max_results, 10);
    }

    fn tempdir_path() -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(1000);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "jt-config-testdir-{}-{}",
            std::process::id(),
            n
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_new_fields_from_file() {
        let cfg = load_from_str(
            "admin:\n  require_admin_group_for_sensitive: true\n  users:\n    - \"111\"\n    - \"222\"\ncheck_update: false\nlogging_level: debug\n",
        );
        assert!(cfg.require_admin_group_for_sensitive);
        assert_eq!(cfg.admin_users, vec!["111", "222"]);
        assert!(!cfg.check_update);
        assert_eq!(cfg.logging_level, "debug");
    }

    #[test]
    fn env_overrides_apply_to_known_paths() {
        let mut cfg = Config::default();
        let set = |cfg: &mut Config, key: &str, val: &str| {
            let path: Vec<String> = key.split("__").map(|s| s.to_string()).collect();
            apply_env_value(cfg, &path, val);
        };
        set(&mut cfg, "prefix", "!");
        set(&mut cfg, "music__max_results", "10");
        set(&mut cfg, "music__cache_ttl", "60000");
        set(&mut cfg, "panel__port", "4001");
        set(&mut cfg, "panel__enabled", "true");
        set(&mut cfg, "privacy__allow_all_hosts", "true");
        set(&mut cfg, "privacy__allowed_hosts", "a.com, b.com");
        set(&mut cfg, "admin__users", "111,222");
        set(&mut cfg, "services__facebook_access_token", "tok");
        set(&mut cfg, "zalo_client_config__selflisten", "false");
        set(&mut cfg, "logging_level", "debug");
        // Đường dẫn không biết → bỏ qua, không crash, không đổi gì.
        set(&mut cfg, "unknown__key", "x");
        set(&mut cfg, "bogus", "y");
        assert_eq!(cfg.prefix, "!");
        assert_eq!(cfg.music.max_results, 10);
        assert_eq!(cfg.music.cache_ttl, 60_000);
        assert_eq!(cfg.panel.port, 4001);
        assert!(cfg.panel.enabled);
        assert!(cfg.privacy.allow_all_hosts);
        assert_eq!(cfg.privacy.allowed_hosts, vec!["a.com", "b.com"]);
        assert_eq!(cfg.admin_users, vec!["111", "222"]);
        assert_eq!(cfg.services.facebook_api_token, "tok");
        assert!(!cfg.zalo_client_config.self_listen);
        assert_eq!(cfg.logging_level, "debug");
    }

    #[test]
    fn dotenv_file_is_read_next_to_config() {
        let dir = tempdir_path();
        std::fs::write(
            dir.join(".env"),
            "# comment\nJT_LOGGING_LEVEL=debug\nQUOTED='a b'\nEMPTY=\n",
        )
        .unwrap();
        let pairs = read_dotenv(&dir);
        assert!(pairs.contains(&("JT_LOGGING_LEVEL".to_string(), "debug".to_string())));
        assert!(pairs.contains(&("QUOTED".to_string(), "a b".to_string())));
        assert!(pairs.contains(&("EMPTY".to_string(), String::new())));
        // load() áp dụng .env khi env thật chưa có key đó.
        std::fs::write(dir.join("config.yml"), "prefix: \"/\"\n").unwrap();
        let cfg = load(dir.join("config.yml").to_str().unwrap());
        assert_eq!(cfg.prefix, "/");
        assert_eq!(cfg.logging_level, "debug");
        std::fs::remove_dir_all(&dir).ok();
    }
}
