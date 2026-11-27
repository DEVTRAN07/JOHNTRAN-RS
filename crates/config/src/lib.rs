// Đọc config.toml tối thiểu, không cần serde (parser TOML viết tay).
// Tương thích ngược: file config.yml cũ vẫn đọc được (fallback khi
// không có config.toml) để máy đang chạy file cũ không chết.
// Bao phủ toàn bộ key trong config.toml + DEFAULTS của JS
// (core/config/index.js): prefix, name_bot, admin/support, allow_*,
// account_file, qrcode_path, login_qrcode, save_cookie, hot_reload,
// check_update, logging_level, device, admin (kể cả admin.users mà
// caro.js dùng), privacy, services, music, canvas, panel,
// zalo_client_config, ai, media, autodown.
// Thiếu field → giá trị mặc định (xem Default từng struct), không lỗi.
// Key lạ được bỏ qua, không crash.
// Env override kiểu JS: mọi biến <SECTION>__<KEY> / <KEY> thắng
// giá trị trong file; file .env cạnh config.toml được đọc như JS loadDotEnv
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
    /// Token Graph API. Trong config.toml key thật là `facebook_access_token`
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
/// theo `__` (JS: `MUSIC__MAX_RESULTS` → music.max_results).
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

/// Áp dụng mọi biến env override trong env thật + các cặp từ .env (chỉ
/// khi env thật chưa có key đó), kiểu JS applyEnvOverrides. Chạy sau khi
/// parse file nên env thắng file — đúng thứ tự của JS.
///
/// Tên MỚI không tiền tố (vd `PANEL__TOKEN`, `PREFIX`, `LOGGING_LEVEL`)
/// thắng tên cũ `JT_*` (vd `JT_PANEL__TOKEN`): máy cũ đã export `JT_*`
/// vẫn chạy nhờ fallback. Tên mới dạng `SECTION__KEY` (chứa `__`) hoặc
/// key đơn trong danh sách đã biết mới được nhận — hẹp để không nuốt
/// nhầm biến của phần mềm khác (vd `PATH`).
fn apply_env_overrides(cfg: &mut Config, dotenv: &[(String, String)]) {
    use std::collections::HashMap;
    // Đường dẫn (đã lowercase, tách theo `__`) -> giá trị; tên mới ghi
    // đè tên cũ khi cả hai cùng tồn tại.
    let mut by_path: HashMap<String, String> = HashMap::new();
    // 1. Tên cũ `JT_*` (fallback).
    for (k, v) in std::env::vars().filter(|(k, _)| k.starts_with("JT_")) {
        if let Some(rest) = k.strip_prefix("JT_") {
            if !rest.is_empty() {
                by_path.insert(rest.to_lowercase(), v);
            }
        }
    }
    for (k, v) in dotenv {
        if std::env::var(k).is_err() {
            if let Some(rest) = k.strip_prefix("JT_") {
                if !rest.is_empty() {
                    by_path.entry(rest.to_lowercase()).or_insert_with(|| v.clone());
                }
            }
        }
    }
    // 2. Tên mới không tiền tố thắng tên cũ.
    for (k, v) in std::env::vars().filter(|(k, _)| is_bare_config_env(k)) {
        by_path.insert(k.to_lowercase(), v);
    }
    for (k, v) in dotenv {
        if std::env::var(k).is_err() && is_bare_config_env(k) {
            // Tên mới trong .env cũng thắng tên cũ (ghi đè, không or_insert).
            by_path.insert(k.to_lowercase(), v.clone());
        }
    }
    for (path, v) in &by_path {
        let segments: Vec<String> = path.split("__").map(|s| s.to_string()).collect();
        apply_env_value(cfg, &segments, v);
    }
}

/// Biến env không tiền tố có được coi là override config không: dạng
/// `SECTION__KEY` (chứa `__`, toàn chữ hoa/số/`_`) hoặc key đơn nằm
/// trong danh sách đã biết (các key 1 đoạn mà `apply_env_value` nhận).
fn is_bare_config_env(k: &str) -> bool {
    if k.contains("__") {
        return !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    }
    matches!(
        k,
        "PREFIX"
            | "NAME_BOT"
            | "ACCOUNT_FILE"
            | "QRCODE_PATH"
            | "LOGIN_QRCODE"
            | "SAVE_COOKIE"
            | "ALLOW_PRIVATE_COMMAND"
            | "ALLOW_SELF_COMMAND"
            | "ALLOW_SELF_ANTI"
            | "HOT_RELOAD"
            | "CHECK_UPDATE"
            | "LOGGING_LEVEL"
    )
}

/// Giá trị TOML tối thiểu mà config dùng: chuỗi, bool, số nguyên,
/// mảng chuỗi. Không cần crate `toml` — file config chỉ dùng các
/// dạng này (bảng [section], `key = value`, mảng trải nhiều dòng).
#[derive(Debug, Clone, PartialEq)]
enum TomlValue {
    Str(String),
    Bool(bool),
    Int(u64),
}

/// Tìm file config thật: dùng đúng đường dẫn nếu file có; nếu không,
/// thử file anh em đổi đuôi (.toml ↔ .yml/.yaml) để máy đang chạy
/// config.yml cũ vẫn chạy được sau khi repo chuyển sang config.toml
/// (và ngược lại nếu ai đó trỏ CONFIG sang file .yml cũ).
fn resolve_config_path(path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    if p.exists() {
        return p;
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_string();
    let swap: &[&str] = match ext.as_str() {
        "toml" => &["yml", "yaml"],
        "yml" | "yaml" => &["toml"],
        _ => &["toml", "yml", "yaml"],
    };
    if let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().into_owned()) {
        let parent = p.parent().map(|x| x.to_path_buf());
        for e in swap {
            let mut c = parent.clone().unwrap_or_else(|| PathBuf::from("."));
            c.push(format!("{stem}.{e}"));
            if c.exists() {
                return c;
            }
        }
    }
    p
}

/// Bỏ comment `# ...` ngoài chuỗi trong một dòng TOML.
fn strip_toml_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_basic = false;
    let mut in_literal = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_basic {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_basic = false;
            }
        } else if in_literal {
            if c == b'\'' {
                in_literal = false;
            }
        } else if c == b'"' {
            in_basic = true;
        } else if c == b'\'' {
            in_literal = true;
        } else if c == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return s[..i].trim_end();
        }
        i += 1;
    }
    s.trim_end()
}

/// Vị trí byte của `=` đầu tiên ngoài chuỗi (None nếu không có).
fn find_eq_outside_string(s: &str) -> Option<usize> {
    let mut in_basic = false;
    let mut in_literal = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if in_basic {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_basic = false;
            }
        } else if in_literal {
            if c == '\'' {
                in_literal = false;
            }
        } else if c == '"' {
            in_basic = true;
        } else if c == '\'' {
            in_literal = true;
        } else if c == '=' {
            return Some(i);
        }
    }
    None
}

/// Bỏ escape trong chuỗi TOML "..." (chỉ các escape config này dùng).
fn unescape_toml_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Ok(n) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(n) {
                        out.push(ch);
                    }
                }
            }
            Some('U') => {
                let hex: String = chars.by_ref().take(8).collect();
                if let Ok(n) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(n) {
                        out.push(ch);
                    }
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Parse một giá trị TOML scalar (chuỗi "..." / '...', bool, số nguyên).
fn parse_toml_scalar(s: &str) -> Option<TomlValue> {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        return Some(TomlValue::Str(unescape_toml_basic(&s[1..s.len() - 1])));
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return Some(TomlValue::Str(s[1..s.len() - 1].to_string()));
    }
    match s {
        "true" => return Some(TomlValue::Bool(true)),
        "false" => return Some(TomlValue::Bool(false)),
        _ => {}
    }
    let cleaned: String = s.chars().filter(|c| *c != '_').collect();
    if let Ok(n) = cleaned.parse::<i64>() {
        if n >= 0 {
            return Some(TomlValue::Int(n as u64));
        }
    }
    None
}

/// Mảng TOML đã đóng chưa (đếm [ ] ngoài chuỗi; cần ít nhất 1 ']').
fn toml_array_closed(s: &str) -> bool {
    let mut depth: i32 = 0;
    let mut closed = false;
    let mut in_basic = false;
    let mut in_literal = false;
    let mut escaped = false;
    for c in s.chars() {
        if in_basic {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_basic = false;
            }
        } else if in_literal {
            if c == '\'' {
                in_literal = false;
            }
        } else if c == '"' {
            in_basic = true;
        } else if c == '\'' {
            in_literal = true;
        } else if c == '[' {
            depth += 1;
        } else if c == ']' {
            depth -= 1;
            closed = true;
        }
    }
    closed && depth <= 0
}

/// Tách các phần tử trong `[...]` theo dấu phẩy ngoài chuỗi.
fn split_toml_array_items(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_basic = false;
    let mut in_literal = false;
    let mut escaped = false;
    let flush = |cur: &mut String, items: &mut Vec<String>| {
        let item = cur.trim().to_string();
        if !item.is_empty() {
            match parse_toml_scalar(&item) {
                Some(TomlValue::Str(s)) => items.push(s),
                _ => items.push(item),
            }
        }
        cur.clear();
    };
    for c in inner.chars() {
        if in_basic {
            cur.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_basic = false;
            }
        } else if in_literal {
            cur.push(c);
            if c == '\'' {
                in_literal = false;
            }
        } else if c == '"' {
            in_basic = true;
            cur.push(c);
        } else if c == '\'' {
            in_literal = true;
            cur.push(c);
        } else if c == ',' {
            flush(&mut cur, &mut items);
        } else {
            cur.push(c);
        }
    }
    flush(&mut cur, &mut items);
    items
}

/// Đọc mảng TOML có thể trải nhiều dòng: gom dòng cho tới khi gặp `]`.
fn parse_toml_array(
    first_rest: &str,
    lines: &mut std::iter::Peekable<std::str::Lines<'_>>,
) -> Vec<String> {
    let mut buf = first_rest.to_string();
    while !toml_array_closed(&buf) {
        match lines.next() {
            Some(l) => {
                buf.push('\n');
                buf.push_str(strip_toml_comment(l));
            }
            None => break,
        }
    }
    let start = buf.find('[').map(|i| i + 1).unwrap_or(0);
    let end = buf.rfind(']').unwrap_or(buf.len());
    split_toml_array_items(&buf[start..end])
}

fn toml_str(v: &TomlValue) -> String {
    match v {
        TomlValue::Str(s) => s.clone(),
        TomlValue::Bool(b) => b.to_string(),
        TomlValue::Int(n) => n.to_string(),
    }
}

fn toml_bool(v: &TomlValue, fallback: bool) -> bool {
    match v {
        TomlValue::Bool(b) => *b,
        _ => fallback,
    }
}

fn toml_u64(v: &TomlValue, fallback: u64) -> u64 {
    match v {
        TomlValue::Int(n) => *n,
        _ => fallback,
    }
}

/// Gán một giá trị TOML scalar vào đúng field — cùng bảng field và
/// cùng quy tắc "chuỗi rỗng không ghi đè default" như parser YAML.
fn apply_toml_scalar(cfg: &mut Config, section: &str, key: &str, val: &TomlValue) {
    match (section, key) {
        ("", "prefix") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.prefix = v;
            }
        }
        ("", "name_bot") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.name_bot = v;
            }
        }
        ("", "account_file") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.account_file = PathBuf::from(v);
            }
        }
        ("", "qrcode_path") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.qrcode_path = PathBuf::from(v);
            }
        }
        ("", "login_qrcode") => cfg.login_qrcode = toml_bool(val, cfg.login_qrcode),
        ("", "save_cookie") => cfg.save_cookie = toml_bool(val, cfg.save_cookie),
        ("", "allow_private_command") => {
            cfg.allow_private_command = toml_bool(val, cfg.allow_private_command)
        }
        ("", "allow_self_command") => {
            cfg.allow_self_command = toml_bool(val, cfg.allow_self_command)
        }
        ("", "allow_self_anti") => cfg.allow_self_anti = toml_bool(val, cfg.allow_self_anti),
        ("", "hot_reload") => cfg.hot_reload = toml_bool(val, cfg.hot_reload),
        ("", "check_update") => cfg.check_update = toml_bool(val, cfg.check_update),
        ("", "logging_level") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.logging_level = v;
            }
        }
        ("device", "user_agent") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.user_agent = v;
            }
        }
        ("admin", "require_admin_group_for_sensitive") => {
            cfg.require_admin_group_for_sensitive = toml_bool(val, cfg.require_admin_group_for_sensitive)
        }
        ("privacy", "allow_all_hosts") => {
            cfg.privacy.allow_all_hosts = toml_bool(val, cfg.privacy.allow_all_hosts)
        }
        ("services", "media_downloader_url") => {
            cfg.services.media_downloader_url = toml_str(val)
        }
        ("services", "tiktok_api_url") => cfg.services.tiktok_api_url = toml_str(val),
        ("services", "facebook_api_url") => cfg.services.facebook_api_url = toml_str(val),
        ("services", "facebook_api_token" | "facebook_access_token") => {
            cfg.services.facebook_api_token = toml_str(val)
        }
        ("services", "dpaste_url") => cfg.services.dpaste_url = toml_str(val),
        ("music", "max_results") => {
            cfg.music.max_results = toml_u64(val, cfg.music.max_results as u64) as u32
        }
        ("music", "cache_ttl") => cfg.music.cache_ttl = toml_u64(val, cfg.music.cache_ttl),
        ("music", "soundcloud_client_id") => {
            cfg.music.soundcloud_client_id = toml_str(val)
        }
        ("music", "soundcloud_client_secret") => {
            cfg.music.soundcloud_client_secret = toml_str(val)
        }
        ("canvas", "theme") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.canvas.theme = v;
            }
        }
        ("canvas", "width") => cfg.canvas.width = toml_u64(val, cfg.canvas.width as u64) as u32,
        ("canvas", "quality") => {
            cfg.canvas.quality = toml_u64(val, cfg.canvas.quality as u64) as u32
        }
        ("panel", "enabled") => cfg.panel.enabled = toml_bool(val, cfg.panel.enabled),
        ("panel", "host") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.panel.host = v;
            }
        }
        ("panel", "port") => cfg.panel.port = toml_u64(val, cfg.panel.port as u64) as u16,
        ("panel", "token") => cfg.panel.token = toml_str(val),
        ("panel", "bridge_token") => cfg.panel.bridge_token = toml_str(val),
        ("zalo_client_config", "selfListen" | "self_listen") => {
            cfg.zalo_client_config.self_listen = toml_bool(val, cfg.zalo_client_config.self_listen)
        }
        ("zalo_client_config", "retry") => {
            cfg.zalo_client_config.retry = toml_u64(val, cfg.zalo_client_config.retry as u64) as u32
        }
        ("zalo_client_config", "logging") => {
            let v = toml_str(val);
            if !v.is_empty() {
                cfg.zalo_client_config.logging = v;
            }
        }
        ("ai", "tts_enabled") => cfg.ai.tts_enabled = toml_bool(val, cfg.ai.tts_enabled),
        ("media", "tiktok_cookies") => cfg.media.tiktok_cookies = toml_str(val),
        ("media", "facebook_cookies") => cfg.media.facebook_cookies = toml_str(val),
        ("media", "youtube_cookies") => cfg.media.youtube_cookies = toml_str(val),
        ("autodown", "enabled") => cfg.autodown.enabled = toml_bool(val, cfg.autodown.enabled),
        ("autodown", "rate_limit_max") => {
            cfg.autodown.rate_limit_max = toml_u64(val, cfg.autodown.rate_limit_max as u64) as u32
        }
        ("autodown", "rate_limit_window_ms") => {
            cfg.autodown.rate_limit_window_ms = toml_u64(val, cfg.autodown.rate_limit_window_ms)
        }
        ("autodown", "circuit_fail_threshold") => {
            cfg.autodown.circuit_fail_threshold =
                toml_u64(val, cfg.autodown.circuit_fail_threshold as u64) as u32
        }
        ("autodown", "circuit_cooldown_ms") => {
            cfg.autodown.circuit_cooldown_ms = toml_u64(val, cfg.autodown.circuit_cooldown_ms)
        }
        ("autodown", "url_dedup_ttl_ms") => {
            cfg.autodown.url_dedup_ttl_ms = toml_u64(val, cfg.autodown.url_dedup_ttl_ms)
        }
        ("autodown", "cache_ttl_ms") => {
            cfg.autodown.cache_ttl_ms = toml_u64(val, cfg.autodown.cache_ttl_ms)
        }
        ("autodown", "max_concurrent_downloads") => {
            cfg.autodown.max_concurrent_downloads =
                toml_u64(val, cfg.autodown.max_concurrent_downloads as u64) as u32
        }
        ("autodown", "max_video_mb") => {
            cfg.autodown.max_video_mb = toml_u64(val, cfg.autodown.max_video_mb as u64) as u32
        }
        _ => {}
    }
}

/// Gán một mảng TOML vào đúng field (chuỗi rỗng bị lọc như YAML).
fn apply_toml_list(cfg: &mut Config, section: &str, key: &str, items: Vec<String>) {
    let items: Vec<String> = items.into_iter().filter(|s| !s.is_empty()).collect();
    match (section, key) {
        ("", "admin_bot") => cfg.admin_bot = items,
        ("", "support_bot") => cfg.support_bot = items,
        ("admin", "users") => cfg.admin_users = items,
        ("privacy", "allowed_hosts") => cfg.privacy.allowed_hosts = items,
        ("panel", "allowed_origins") => cfg.panel.allowed_origins = items,
        _ => {}
    }
}

/// Parse toàn bộ nội dung TOML vào cfg (key lạ bỏ qua, không crash).
fn parse_toml_into(cfg: &mut Config, raw: &str) {
    let mut section = String::new();
    let mut lines = raw.lines().peekable();
    while let Some(line) = lines.next() {
        let line = strip_toml_comment(line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // [section]
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[[") {
            section = trimmed[1..trimmed.len() - 1].trim().to_string();
            continue;
        }
        let Some(eq) = find_eq_outside_string(trimmed) else {
            continue;
        };
        let key = trimmed[..eq].trim();
        let rest = trimmed[eq + 1..].trim();
        if rest.starts_with('[') {
            let items = parse_toml_array(rest, &mut lines);
            apply_toml_list(cfg, &section, key, items);
            continue;
        }
        let Some(val) = parse_toml_scalar(rest) else {
            continue;
        };
        apply_toml_scalar(cfg, &section, key, &val);
    }
}

/// Nội dung có phải TOML không — theo đuôi file, nếu không rõ thì
/// sniff: header [table] hoặc dòng `key = value` là TOML, `key:` là YAML.
fn is_toml_path_or_text(path: &std::path::Path, raw: &str) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some("toml") => return true,
        Some("yml") | Some("yaml") => return false,
        _ => {}
    }
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            return true;
        }
        if find_eq_outside_string(t).is_some() {
            return true;
        }
        return false;
    }
    false
}

/// Đọc .env + áp dụng env override (*) lên cfg đã parse xong.
/// Dùng chung cho cả hai định dạng (đường dẫn là file đã resolve).
fn finish_load(mut cfg: Config, resolved: &std::path::Path) -> Config {
    // Env override kiểu JS (core/config/index.js applyEnvOverrides + loadDotEnv):
    // - File .env cạnh config được đọc trước (chỉ có tác dụng khi env thật
    //   chưa có key đó, như JS loadDotEnv).
    // - Mọi biến <SECTION>__<KEY> / <KEY> thắng giá trị trong file
    //   (JS chạy applyEnvOverrides sau khi nạp file; trước đây PREFIX bị
    //   file ghi đè do áp dụng trước khi parse — đã sửa).
    // - Cookie không có tiền tố  (TIKTOK_COOKIES...) vẫn được chấp nhận
    //   như cũ, kể cả khi khai trong .env.
    let config_dir = resolved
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

pub fn load(path: &str) -> Config {
    let mut cfg = Config::default();
    let resolved = resolve_config_path(path);
    let raw = match std::fs::read_to_string(&resolved) {
        Ok(s) => s,
        Err(_) => return cfg,
    };
    if is_toml_path_or_text(&resolved, &raw) {
        parse_toml_into(&mut cfg, &raw);
        return finish_load(cfg, &resolved);
    }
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
    finish_load(cfg, &resolved)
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
            "config-test-{}-{}.yml",
            std::process::id(),
            n
        ))
    }

    fn load_from_str_toml(toml: &str) -> Config {
        let mut f = tempfile_path();
        f.set_extension("toml");
        {
            let mut file = std::fs::File::create(&f).unwrap();
            file.write_all(toml.as_bytes()).unwrap();
        }
        let cfg = load(f.to_str().unwrap());
        std::fs::remove_file(&f).ok();
        cfg
    }

    #[test]
    fn loads_full_config_toml() {
        let path = format!("{}/../../config.toml", env!("CARGO_MANIFEST_DIR"));
        let cfg = load(&path);
        assert_eq!(cfg.prefix, "/");
        assert_eq!(cfg.name_bot, "ᴶᴼᴴᴺ ᵀᴿᴬᴺ");
        assert_eq!(cfg.admin_bot, vec!["418669971689260834"]);
        assert_eq!(cfg.support_bot, vec!["418669971689260834"]);
        assert!(!cfg.allow_private_command);
        assert!(cfg.allow_self_command);
        assert!(cfg.allow_self_anti);
        assert_eq!(cfg.account_file, PathBuf::from("account.json"));
        assert_eq!(cfg.qrcode_path, PathBuf::from("qr.png"));
        assert!(cfg.login_qrcode);
        assert!(cfg.save_cookie);
        assert!(cfg.hot_reload);
        // user_agent trong file là "" → giữ default.
        assert_eq!(
            cfg.user_agent,
            "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0"
        );
        assert!(!cfg.privacy.allow_all_hosts);
        assert_eq!(cfg.privacy.allowed_hosts.len(), 51);
        assert!(cfg.privacy.allowed_hosts.contains(&"soundcloud.com".to_string()));
        assert!(cfg
            .privacy
            .allowed_hosts
            .contains(&"dict.minhqnd.com".to_string()));
        assert_eq!(cfg.services.media_downloader_url, "");
        assert_eq!(cfg.services.tiktok_api_url, "");
        assert_eq!(
            cfg.services.facebook_api_url,
            "https://graph.facebook.com/v19.0"
        );
        assert_eq!(cfg.services.facebook_api_token, "");
        assert_eq!(cfg.services.dpaste_url, "https://dpaste.com/api/v2/");
        assert_eq!(cfg.music.max_results, 5);
        assert_eq!(cfg.music.cache_ttl, 300_000);
        assert_eq!(cfg.music.soundcloud_client_id, "");
        assert_eq!(cfg.music.soundcloud_client_secret, "");
        assert_eq!(cfg.canvas.theme, "photo-library");
        assert_eq!(cfg.canvas.width, 750);
        assert_eq!(cfg.canvas.quality, 100);
        assert!(!cfg.panel.enabled);
        assert_eq!(cfg.panel.host, "0.0.0.0");
        assert_eq!(cfg.panel.port, 3000);
        assert_eq!(cfg.panel.token, "");
        assert_eq!(cfg.panel.bridge_token, "");
        assert!(cfg.panel.allowed_origins.is_empty());
        assert!(!cfg.require_admin_group_for_sensitive);
        assert!(cfg.zalo_client_config.self_listen);
        assert_eq!(cfg.zalo_client_config.retry, 3);
        assert_eq!(cfg.zalo_client_config.logging, "info");
        assert!(cfg.ai.tts_enabled);
        assert_eq!(cfg.media.tiktok_cookies, "");
        assert_eq!(cfg.media.facebook_cookies, "");
        assert_eq!(cfg.media.youtube_cookies, "");
        assert!(cfg.autodown.enabled);
        assert_eq!(cfg.autodown.rate_limit_max, 5);
        assert_eq!(cfg.autodown.rate_limit_window_ms, 300_000);
        assert_eq!(cfg.autodown.circuit_fail_threshold, 3);
        assert_eq!(cfg.autodown.circuit_cooldown_ms, 600_000);
        assert_eq!(cfg.autodown.url_dedup_ttl_ms, 120_000);
        assert_eq!(cfg.autodown.cache_ttl_ms, 600_000);
        assert_eq!(cfg.autodown.max_concurrent_downloads, 3);
        assert_eq!(cfg.autodown.max_video_mb, 200);
        // Field mới (JS DEFAULTS / admin.users): file không có → default.
        assert!(cfg.admin_users.is_empty());
        assert!(cfg.check_update);
        assert_eq!(cfg.logging_level, "info");
    }

    #[test]
    fn toml_matches_yaml_for_same_values() {
        // Cùng nội dung ở hai định dạng phải cho ra Config giống hệt nhau
        // (so sánh qua Debug vì Config chưa derive PartialEq).
        let yaml = "prefix: \"!\"\nname_bot: \"BOT\"\nadmin_bot:\n  - \"111\"\n  - \"\"\n  - \"222\"\nadmin:\n  require_admin_group_for_sensitive: true\n  users:\n    - \"333\"\nprivacy:\n  allow_all_hosts: false\n  allowed_hosts:\n    - example.com\n    - api.example.com\npanel:\n  enabled: true\n  port: 4001\n  allowed_origins:\n    - https://a.example\nmusic:\n  max_results: 10\n  cache_ttl: 60000\nzalo_client_config:\n  selfListen: false\n  retry: 5\n  logging: debug\nautodown:\n  max_video_mb: 42\nunknown_section:\n  weird_key: 1\n";
        let toml = "prefix = \"!\"\nname_bot = \"BOT\"\nadmin_bot = [\"111\", \"\", \"222\"]\n[admin]\nrequire_admin_group_for_sensitive = true\nusers = [\"333\"]\n[privacy]\nallow_all_hosts = false\nallowed_hosts = [\"example.com\", \"api.example.com\"]\n[panel]\nenabled = true\nport = 4001\nallowed_origins = [\"https://a.example\"]\n[music]\nmax_results = 10\ncache_ttl = 60000\n[zalo_client_config]\nselfListen = false\nretry = 5\nlogging = \"debug\"\n[autodown]\nmax_video_mb = 42\n[unknown_section]\nweird_key = 1\n";
        let a = load_from_str(yaml);
        let b = load_from_str_toml(toml);
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
    }

    #[test]
    fn fallback_reads_sibling_when_preferred_missing() {
        // Máy user vẫn chạy config.yml cũ: load("config.toml") phải đọc
        // được file .yml anh em thay vì trả defaults.
        let dir = tempdir_path();
        std::fs::write(
            dir.join("config.yml"),
            "prefix: \"!\"\nadmin_bot:\n  - \"111\"\n",
        )
        .unwrap();
        let cfg = load(dir.join("config.toml").to_str().unwrap());
        assert_eq!(cfg.prefix, "!");
        assert_eq!(cfg.admin_bot, vec!["111"]);
        std::fs::remove_dir_all(&dir).ok();
        // Ngược lại: trỏ sang .yml khi chỉ có .toml cũng đọc được.
        let dir2 = tempdir_path();
        std::fs::write(dir2.join("config.toml"), "prefix = \"?\"\n").unwrap();
        let cfg2 = load(dir2.join("config.yml").to_str().unwrap());
        assert_eq!(cfg2.prefix, "?");
        std::fs::remove_dir_all(&dir2).ok();
    }

    #[test]
    fn toml_inline_comments_and_multiline_arrays() {
        let cfg = load_from_str_toml(
            "# comment đầu file\nprefix = \"!\" # comment cuối dòng\n[privacy] # comment sau header\nallowed_hosts = [\n  \"a.com\", # comment trong mảng\n  \"b.com\",\n]\n[panel]\nallowed_origins = [] # mảng rỗng\nunknown_key = 123\n",
        );
        assert_eq!(cfg.prefix, "!");
        assert_eq!(
            cfg.privacy.allowed_hosts,
            vec!["a.com".to_string(), "b.com".to_string()]
        );
        assert!(cfg.panel.allowed_origins.is_empty());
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
            "config-testdir-{}-{}",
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
            "# comment\nLOGGING_LEVEL=debug\nQUOTED='a b'\nEMPTY=\n",
        )
        .unwrap();
        let pairs = read_dotenv(&dir);
        assert!(pairs.contains(&("LOGGING_LEVEL".to_string(), "debug".to_string())));
        assert!(pairs.contains(&("QUOTED".to_string(), "a b".to_string())));
        assert!(pairs.contains(&("EMPTY".to_string(), String::new())));
        // load() áp dụng .env khi env thật chưa có key đó.
        std::fs::write(dir.join("config.yml"), "prefix: \"/\"\n").unwrap();
        let cfg = load(dir.join("config.yml").to_str().unwrap());
        assert_eq!(cfg.prefix, "/");
        assert_eq!(cfg.logging_level, "debug");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn env_override_ten_moi_thang_ten_cu_jt() {
        // Tên mới không tiền tố thắng tên cũ JT_*; chỉ có tên cũ thì
        // tên cũ vẫn áp dụng (fallback cho máy đã export JT_*).
        let mut cfg = Config::default();
        apply_env_overrides(
            &mut cfg,
            &[
                ("PANEL__TOKEN".to_string(), "moi".to_string()),
                ("JT_PANEL__TOKEN".to_string(), "cu".to_string()),
                ("JT_LOGGING_LEVEL".to_string(), "warn".to_string()),
            ],
        );
        assert_eq!(cfg.panel.token, "moi");
        assert_eq!(cfg.logging_level, "warn");
    }
}
