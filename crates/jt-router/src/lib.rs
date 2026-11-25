// Router lệnh Rust — port logic từ core/handle/handleCommand.js và
// core/listen.js, nhưng dùng code Rust đã có thay vì plugin JS.
// (Đã dời từ apps cũ john-tran sang crates/jt-router; chỉ đổi tên crate.)
//
// - Lệnh thư viện (dùng trực tiếp, in-process): /scl qua jt-music,
//   /lyric + /noi qua jt-commands::music, /status qua
//   jt-commands::system + jt-canvas, thread data qua jt-store.
// - Lệnh admin (role 2, jt-commands::admin): restart, adduser, bot,
//   update, reloadconfig — map AdminStep sang Reply + hiệu ứng.
// - Lệnh anti (jt-anti): hub `anti` + 22 toggle ghi cờ vào ThreadData.
// - Lệnh binary (spawn binary cùng thư mục như bridge làm): tiktok,
//   infofb, getavt, getvd, getvoice, girl, hon, vdgirl, autodown,
//   autosend, adc, getlink, card. Mỗi binary in JSON ra stdout, router
//   parse JSON và trả text / file đính kèm.
// - Lệnh tự có trong router: menu, id, upt, stats, help.
// - Chưa port xong trong bản Rust: autokick, cmd, delmsg, events, spam,
//   spamsticker, stk — trả lời rõ là chưa hỗ trợ thay vì báo
//   "lệnh không tồn tại" sai sự thật.
// - Chống spam như JS: tối đa 12 lệnh / 10 giây / user.
// - Thoát process (restart exit 2, update exit 3): router KHÔNG exit ngay
//   trong handle_command vì listen.rs gửi Reply sau đó — router hẹn
//   thoát sau 1.5s (schedule_exit) để tin nhắn kịp gửi đi như JS.
// - ZaloBot gắn sau khi login (set_bot, main gọi sau login); trước đó
//   lệnh cần API Zalo trả text lỗi rõ ràng, không panic.

use jt_config::Config;
use jt_music::command::{parse_args, MusicAction};
use jt_music::models::{pick_prompt, track_card, track_header};
use jt_music::{MusicEngine, Pending};
use jt_zalo::{SendMention, ZaloBot};
use rand::seq::SliceRandom;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use jt_store::{Store, ThreadData, ThreadStore};
use tokio::sync::{Mutex, RwLock};

pub enum Reply {
    Text(String),
    Attachment { text: String, file: PathBuf },
    None,
}

pub struct Router {
    /// Config lúc khởi động (listen.rs đọc trực tiếp field này).
    pub config: Config,
    pub thread_store: ThreadStore,
    music: Mutex<MusicEngine>,
    pending_music: Mutex<HashMap<String, Pending>>,
    spam: Mutex<HashMap<String, Vec<Instant>>>,
    started_at: Instant,
    /// ZaloBot đã login — main gắn bằng set_bot() sau khi login xong.
    /// None cho tới lúc đó; lệnh cần API Zalo trả text lỗi rõ ràng.
    bot: Mutex<Option<Arc<ZaloBot>>>,
    /// HTTP client dùng chung cho lyric/noi (LRCLIB, Google TTS).
    http: reqwest::Client,
    /// Đường dẫn config.yml để /reloadconfig đọc lại (mặc định
    /// "config.yml"; main có thể đổi qua set_config_path theo JT_CONFIG).
    config_path: Mutex<String>,
    /// Cờ chống /update chạy chồng (JS: biến `requested` trong update.js).
    update_requested: Mutex<bool>,
    /// Config sau /reloadconfig (ưu tiên hơn `config` khi có).
    config_override: RwLock<Option<Config>>,
}

const SPAM_WINDOW: Duration = Duration::from_secs(10);
const SPAM_MAX: usize = 12;

/// Câu từ chối khi không đủ quyền admin bot — y hệt JS
/// (core/runtime/middleware/permissions.js: ROLE_DENIED_MESSAGE).
const ROLE_DENIED: &str = "🚫 Bạn không có quyền sử dụng lệnh này.";

fn binary_path(name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join(name);
            if cand.exists() {
                return cand;
            }
        }
    }
    PathBuf::from(name)
}

async fn run_binary(name: &str, args: &[String]) -> Result<serde_json::Value, String> {
    let path = binary_path(name);
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(&path)
            .args(args)
            .output(),
    )
    .await
    .map_err(|_| format!("{name} timeout sau 30s"))?
    .map_err(|e| format!("không chạy được {name}: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|_| format!("{name} trả về không phải JSON: {}", stdout.trim().chars().take(200).collect::<String>()))?;
    if let Some(err) = parsed.get("error").and_then(|v| v.as_str()) {
        if !err.is_empty() {
            return Err(err.to_string());
        }
    }
    // Một số binary trả {"error": null} — coi là ok.
    if parsed.get("error").is_some_and(|v| !v.is_null()) {
        if let Some(err) = parsed.get("error").and_then(|v| v.as_str()) {
            return Err(err.to_string());
        }
    }
    Ok(parsed)
}

/// Từ JSON của binary, rút ra (text, file đính kèm nếu có).
fn reply_from_json(cmd: &str, v: &serde_json::Value) -> Reply {
    // Ưu tiên file đính kèm.
    for key in ["audioPath", "imagePath", "gifPath", "pngPath", "canvasPath"] {
        if let Some(p) = v.get(key).and_then(|x| x.as_str()) {
            if !p.is_empty() {
                let text = v
                    .get("text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                return Reply::Attachment {
                    text,
                    file: PathBuf::from(p),
                };
            }
        }
    }
    // Media URL -> trả link dạng text.
    for key in ["mediaUrl", "videoUrl", "play", "hdplay", "wmplay"] {
        if let Some(u) = v.get(key).and_then(|x| x.as_str()) {
            if !u.is_empty() {
                let title = v
                    .get("title")
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if title.is_empty() {
                    return Reply::Text(u.to_string());
                }
                return Reply::Text(format!("{title}\n{u}"));
            }
        }
    }
    // Text trực tiếp.
    for key in ["lyrics", "lyric", "text", "code", "link", "url", "result"] {
        if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
            if !s.is_empty() {
                return Reply::Text(s.to_string());
            }
        }
    }
    // Còn lại: in JSON gọn, cắt 2000 ký tự.
    let s = serde_json::to_string_pretty(v).unwrap_or_default();
    let short: String = s.chars().take(2000).collect();
    Reply::Text(format!("{cmd}: {short}"))
}

/// Bảng alias của JS (plugins/commands/*/config.aliases), đối chiếu trực tiếp
/// từ file JS. Trả về tên lệnh gốc; lệnh không có alias thì trả lại chính nó.
/// Áp dụng ngay sau khi tách lệnh, trước mọi kiểm tra (disabled/admin/spam),
/// để /tt chạy y như /tiktok kể cả khi nhóm tắt "tiktok".
fn resolve_alias(cmd: &str) -> &str {
    match cmd {
        "getcode" | "upcode" => "adc",
        "autodl" => "autodown",
        "kick" | "tucam" => "autokick",
        "cardinfo" | "userinfo" | "info" => "card",
        "command" => "cmd",
        "event" | "sk" => "events",
        "avt" | "avatar" => "getavt",
        "link" | "gl" => "getlink",
        "vd" | "getvideo" => "getvd",
        "gvo" | "voice" => "getvoice",
        "gai" => "girl",
        "kiss" | "hôn" => "hon",
        "uid" => "id",
        "fbinfo" | "fb" => "infofb",
        "queue" | "jobstatus" => "jobs",
        "loibaihat" | "lrc" => "lyric",
        "tts" | "doc" => "noi",
        "nt" => "noitu",
        "reset" | "reboot" => "reloadconfig",
        "rs" => "restart",
        "saml" | "samloc" => "sam",
        "sp" | "chui" | "tag" => "spam",
        "sst" | "sticker" => "spamsticker",
        "thongke" | "metrics" => "stats",
        "tinhtrang" | "system" => "status",
        "menutheme" | "doimau" | "wallpaper" => "theme",
        "tt" | "tik" => "tiktok",
        "tienlen" | "tienlenmiennam" => "tlmn",
        "topmsg" => "topchat",
        "up" | "capnhat" => "update",
        "vdgai" => "vdgirl",
        "wel" => "welcome",
        _ => cmd,
    }
}

impl Router {
    pub fn new(config: Config, store: Arc<Store>) -> Self {
        let thread_store = ThreadStore {
            store: Store {
                backend: match &store.backend {
                    jt_store::StoreBackend::Json(p) => {
                        jt_store::StoreBackend::Json(p.clone())
                    }
                    jt_store::StoreBackend::Supabase(c) => {
                        jt_store::StoreBackend::Supabase(c.clone())
                    }
                },
            },
        };
        // ThreadStore cần Store riêng; dùng chung backend qua clone ở trên.
        // Lưu ý: Store không Clone, nên thread_store giữ một Store mới
        // cùng backend — mirror Supabase là Arc nên vẫn chung dữ liệu.
        Self {
            config,
            thread_store,
            music: Mutex::new(MusicEngine::new(vec![])),
            pending_music: Mutex::new(HashMap::new()),
            spam: Mutex::new(HashMap::new()),
            started_at: Instant::now(),
            bot: Mutex::new(None),
            http: reqwest::Client::new(),
            config_path: Mutex::new("config.yml".to_string()),
            update_requested: Mutex::new(false),
            config_override: RwLock::new(None),
        }
    }

    /// Gắn ZaloBot đã login để các lệnh cần API Zalo (adduser, anti,
    /// /bot status) hoạt động. Main gọi sau khi login xong; trước đó
    /// các lệnh đó trả text lỗi rõ ràng thay vì panic.
    pub async fn set_bot(&self, bot: Arc<ZaloBot>) {
        *self.bot.lock().await = Some(bot);
    }

    /// Đổi đường dẫn config.yml cho /reloadconfig (mặc định "config.yml";
    /// main nên gọi với giá trị JT_CONFIG nếu có).
    pub async fn set_config_path(&self, path: String) {
        *self.config_path.lock().await = path;
    }

    /// Config đang có hiệu lực: bản /reloadconfig (nếu có) ưu tiên hơn
    /// config lúc khởi động. Lưu ý listen.rs vẫn đọc `router.config`
    /// trực tiếp (config lúc khởi động) cho prefix/allow ở vòng ngoài —
    /// đổi listen.rs để đọc effective config là việc của phase sau.
    async fn effective_config(&self) -> Config {
        if let Some(c) = self.config_override.read().await.clone() {
            return c;
        }
        self.config.clone()
    }

    fn is_admin(cfg: &Config, uid: &str) -> bool {
        cfg.admin_bot.iter().any(|x| x == uid)
    }

    fn is_support(cfg: &Config, uid: &str) -> bool {
        Self::is_admin(cfg, uid) || cfg.support_bot.iter().any(|x| x == uid)
    }

    async fn check_spam(&self, uid: &str) -> bool {
        let now = Instant::now();
        let mut map = self.spam.lock().await;
        let hist = map.entry(uid.to_string()).or_default();
        hist.retain(|t| now.duration_since(*t) <= SPAM_WINDOW);
        hist.push(now);
        hist.len() <= SPAM_MAX
    }

    pub fn menu_text(&self, cfg: &Config) -> String {
        format!(
            "🤖 {name} — Menu lệnh\nPrefix: {prefix}\n\n\
            🎵 /scl <tên bài> — tìm nhạc SoundCloud\n\
            🎵 /lyric <nghệ sĩ> <bài> — lời bài hát\n\
            📱 /tiktok <link> — tải video TikTok\n\
            🗣️ /noi <text> — đọc giọng nói\n\
            👤 /infofb <tên/link fb> — info Facebook\n\
            🖼️ /getavt <link avatar> — lấy avatar\n\
            🎬 /getvd <link video> — lấy video\n\
            🎙️ /getvoice <link video> — tách voice\n\
            👧 /girl — ảnh gái ngẫu nhiên\n\
            😂 /hon — gif ngẫu nhiên\n\
            📹 /vdgirl <link> — video gái\n\
            ⬇️ /autodown <link> — tải media\n\
            🎁 /autosend — gif ngẫu nhiên\n\
            📋 /adc get <link> | /adc upload <code>\n\
            🔗 /getlink <text> — trích link\n\
            🪪 /card <avatar> <tên> <fl> <tim> <vid> <flw> <verified> <user> <bio>\n\
            🆔 /id — lấy id nhóm / user\n\
            ⏱️ /upt — thời gian chạy\n\
            📊 /stats — thống kê bot\n\
            ❓ /menu — menu này\n\n\
            Gõ số hoặc next / prev / out để chọn bài nhạc đang chờ.",
            name = cfg.name_bot,
            prefix = cfg.prefix,
        )
    }

    /// Xử lý tin nhắn đã có prefix. Trả Reply để main gửi đi.
    pub async fn handle_command(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        text: &str,
    ) -> Reply {
        // Config đang có hiệu lực (bản /reloadconfig nếu có).
        let cfg = self.effective_config().await;
        let prefix = cfg.prefix.clone();
        // Prefix riêng của nhóm (lưu trong storage) nếu có.
        let thread_prefix = self
            .thread_store
            .get_data(thread_id)
            .await
            .ok()
            .and_then(|d| d.prefix)
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| prefix.clone());
        if !text.starts_with(&thread_prefix) {
            return Reply::None;
        }
        if !self.check_spam(uid_from).await {
            return Reply::Text(
                "⚠️ Bạn gửi lệnh quá nhanh, chờ 10 giây rồi thử lại.".to_string(),
            );
        }
        let rest = text[thread_prefix.len()..].trim().to_string();
        if rest.is_empty() {
            return Reply::None;
        }
        let mut parts = rest.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_lowercase();
        // Alias JS → tên lệnh gốc (vd /tt chạy y như /tiktok, kể cả kiểm tra
        // lệnh bị tắt trong nhóm và quyền admin).
        let cmd = resolve_alias(&cmd).to_string();
        let args: Vec<String> = parts.map(|s| s.to_string()).collect();
        let args_str = args.join(" ");

        // Kiểm tra lệnh bị tắt trong nhóm / chỉ admin.
        if let Ok(td) = self.thread_store.get_data(thread_id).await {
            if let Some(disabled) = td.disabled_commands {
                if disabled.iter().any(|c| c == &cmd) {
                    return Reply::Text(format!("🚫 Lệnh '{cmd}' đã bị tắt trong nhóm này."));
                }
            }
            if td.admin_only.unwrap_or(false) && !Self::is_admin(&cfg, uid_from) {
                return Reply::Text(
                    "❌ Nhóm đã bật chế độ chỉ admin bot được dùng lệnh.".to_string(),
                );
            }
            if td.support_only.unwrap_or(false) && !Self::is_support(&cfg, uid_from) {
                return Reply::Text(
                    "❌ Nhóm đã bật chế độ chỉ support bot hoặc admin bot được dùng lệnh."
                        .to_string(),
                );
            }
        }

        // 22 lệnh toggle anti: tên lệnh tra trong bảng FEATURES của jt-anti
        // (không qua match bên dưới để khỏi liệt kê 22 nhánh). Hub `anti`
        // không nằm trong FEATURES nên không đụng nhánh "anti" ở dưới.
        if jt_anti::feature(&cmd).is_some() {
            return self
                .handle_anti_toggle(thread_id, is_group, uid_from, &cmd, &args, &cfg)
                .await;
        }

        match cmd.as_str() {
            "menu" | "help" => Reply::Text(self.menu_text(&cfg)),
            "id" => Reply::Text(format!(
                "🆔 Thread: {thread_id}\n👤 Bạn: {uid_from}\n👥 Nhóm: {}",
                if is_group { "có" } else { "không (chat riêng)" }
            )),
            "upt" => {
                let secs = self.started_at.elapsed().as_secs();
                let h = secs / 3600;
                let m = (secs % 3600) / 60;
                let s = secs % 60;
                Reply::Text(format!(
                    "⏱️ Bot đã chạy {h}h {m}m {s}s\n🤖 {} v1.2.0 (Rust)",
                    cfg.name_bot
                ))
            }
            "stats" => Reply::Text(format!(
                "📊 {}\n⏱️ Uptime: {}s\n👑 Admin: {}\n🛠️ Support: {}",
                cfg.name_bot,
                self.started_at.elapsed().as_secs(),
                cfg.admin_bot.len(),
                cfg.support_bot.len()
            )),
            "status" | "tinhtrang" | "system" => {
                // Như status.js: chat riêng luôn bật; nhóm chỉ bật khi
                // bot_enabled=true trong ThreadData (mặc định tắt).
                // Tên nhóm: router không có nguồn tên nhóm (không có
                // ZaloBot / cache group info) nên dùng tên mặc định như JS.
                let group_name = if is_group {
                    "Nhóm hiện tại".to_string()
                } else {
                    "Tin nhắn riêng".to_string()
                };
                let group_enabled = if is_group {
                    self.thread_store
                        .get_data(thread_id)
                        .await
                        .ok()
                        .and_then(|td| td.bot_enabled)
                        .unwrap_or(false)
                } else {
                    true
                };
                let device = jt_commands::system::collect_device_metrics();
                let spec = jt_commands::system::status_spec(
                    &cfg.name_bot,
                    "", // bot_avatar: router chưa có ZaloBot để lấy avatar bot.
                    "4.0.0",
                    self.started_at.elapsed().as_secs(),
                    &group_name,
                    group_enabled,
                    &device,
                );
                match jt_canvas::render_png(&spec) {
                    Ok(png) => {
                        let path = std::env::temp_dir().join(format!(
                            "jt-status-{thread_id}-{}.png",
                            SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis())
                                .unwrap_or(0)
                        ));
                        match std::fs::write(&path, &png) {
                            Ok(()) => {
                                // JS xóa ảnh Canvas sau 60s (bot.js/antiToggle.js
                                // đều hẹn 60s) — dọn file tạm tương tự.
                                schedule_cleanup(path.clone());
                                Reply::Attachment {
                                    text: String::new(),
                                    file: path,
                                }
                            }
                            Err(e) => Reply::Text(
                                jt_commands::system::status_error_text(&e.to_string()),
                            ),
                        }
                    }
                    Err(e) => Reply::Text(jt_commands::system::status_error_text(&e)),
                }
            }
            "scl" | "music" | "nhac" => self.handle_music(thread_id, &args).await,
            "lyric" => {
                // In-process qua jt-commands::music (không spawn binary nữa).
                // Không nhập tên bài thì lấy bài SoundCloud vừa tìm gần nhất
                // trong nhóm (pending của engine); không có thì run_lyric
                // trả đúng câu lỗi của JS.
                let pending_track = {
                    let pending = self.pending_music.lock().await;
                    pending
                        .get(thread_id)
                        .and_then(|p| p.tracks.first().cloned())
                };
                let mut engine = self.music.lock().await;
                match jt_commands::music::run_lyric(
                    &self.http,
                    &mut engine,
                    pending_track.as_ref(),
                    &args,
                )
                .await
                {
                    Ok(text) => Reply::Text(text),
                    // Err đã là câu lỗi y hệt bản JS, trả nguyên văn.
                    Err(e) => Reply::Text(e),
                }
            }
            "tiktok" => {
                if args.is_empty() {
                    return Reply::Text("Dùng: /tiktok <link TikTok>".to_string());
                }
                match run_binary("tiktok", &vec![args_str.clone()]).await {
                    Ok(v) => reply_from_json("tiktok", &v),
                    Err(e) => Reply::Text(format!("❌ tiktok lỗi: {e}")),
                }
            }
            "infofb" => {
                if args.is_empty() {
                    return Reply::Text("Dùng: /infofb <tên/link Facebook>".to_string());
                }
                match run_binary("infofb", &vec![args_str.clone()]).await {
                    Ok(v) => reply_from_json("infofb", &v),
                    Err(e) => Reply::Text(format!("❌ infofb lỗi: {e}")),
                }
            }
            "noi" => {
                // In-process qua jt-commands::music (không spawn binary nữa).
                // quoted_text: router chưa có nội dung tin được reply từ
                // parse_message_event nên truyền None (phase sau bổ sung).
                match jt_commands::music::run_noi(
                    &self.http,
                    &args,
                    None,
                    cfg.ai.tts_enabled,
                    &cfg.prefix,
                )
                .await
                {
                    jt_commands::music::NoiOutcome::Text(text) => Reply::Text(text),
                    jt_commands::music::NoiOutcome::Voice { audio_path, text } => {
                        // Như khối finally của JS: dọn file mp3 tạm sau khi
                        // gửi (hẹn 60s như JS dọn ảnh Canvas).
                        schedule_cleanup(audio_path.clone());
                        Reply::Attachment {
                            text,
                            file: audio_path,
                        }
                    }
                }
            }
            "getavt" => {
                if args.is_empty() {
                    return Reply::Text("Dùng: /getavt <link avatar>".to_string());
                }
                match run_binary("getavt", &vec![args_str.clone()]).await {
                    Ok(v) => reply_from_json("getavt", &v),
                    Err(e) => Reply::Text(format!("❌ getavt lỗi: {e}")),
                }
            }
            "getvd" | "getvoice" | "vdgirl" => {
                if args.is_empty() {
                    return Reply::Text(format!("Dùng: /{cmd} <link video>"));
                }
                match run_binary(&cmd, &vec![args_str.clone()]).await {
                    Ok(v) => reply_from_json(&cmd, &v),
                    Err(e) => Reply::Text(format!("❌ {cmd} lỗi: {e}")),
                }
            }
            "girl" | "hon" | "autosend" => {
                match run_binary(&cmd, &[]).await {
                    Ok(v) => reply_from_json(&cmd, &v),
                    Err(e) => Reply::Text(format!("❌ {cmd} lỗi: {e}")),
                }
            }
            "autodown" => {
                if args.is_empty() {
                    return Reply::Text("Dùng: /autodown <link>".to_string());
                }
                match run_binary("autodown", &vec![args_str.clone()]).await {
                    Ok(v) => reply_from_json("autodown", &v),
                    Err(e) => Reply::Text(format!("❌ autodown lỗi: {e}")),
                }
            }
            "adc" => {
                if args.len() < 2 {
                    return Reply::Text(
                        "Dùng: /adc get <link pastebin/dpaste> | /adc upload <code>"
                            .to_string(),
                    );
                }
                match run_binary("adc", &args).await {
                    Ok(v) => reply_from_json("adc", &v),
                    Err(e) => Reply::Text(format!("❌ adc lỗi: {e}")),
                }
            }
            "getlink" => {
                if args.is_empty() {
                    return Reply::Text("Dùng: /getlink <text chứa link>".to_string());
                }
                match run_binary("getlink", &vec![args_str.clone()]).await {
                    Ok(v) => reply_from_json("getlink", &v),
                    Err(e) => Reply::Text(format!("❌ getlink lỗi: {e}")),
                }
            }
            "card" => {
                if args.len() < 9 {
                    return Reply::Text(
                        "Dùng: /card <avatar> <tên> <followers> <hearts> <videos> <following> <verified> <username> <bio>"
                            .to_string(),
                    );
                }
                match run_binary("card", &args).await {
                    Ok(v) => reply_from_json("card", &v),
                    Err(e) => Reply::Text(format!("❌ card lỗi: {e}")),
                }
            }
            // /admin quản lý danh sách admin/support (plugins/commands/admin.js).
            // Không args → thẻ hướng dẫn (RenderAdminHelpCard), đúng JS.
            "admin" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                // mention_uids: router chưa có mentions từ parse_message_event
                // nên truyền rỗng — parse_admin_targets dùng args[1..] thay thế.
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let step = jt_commands::admin::admin_cmd_step(
                    &args,
                    &[],
                    &cfg.admin_bot,
                    &cfg.support_bot,
                    thread_id,
                    &data,
                    &cfg.name_bot,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // ── Lệnh admin role 2 (jt-commands::admin) ──
            // Role 2 kiểm tra TRƯỚC khi gọi, câu từ chối y hệt JS
            // (ROLE_DENIED). AdminStep quyết định hiệu ứng tiếp theo.
            "restart" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                self.apply_admin_step(
                    thread_id,
                    is_group,
                    jt_commands::admin::restart(),
                    &cfg,
                )
                .await
            }
            "adduser" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let step = jt_commands::admin::adduser_start(is_group, &args);
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            "bot" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let currently =
                    jt_commands::admin::is_group_bot_enabled(data.bot_enabled);
                let step = jt_commands::admin::bot_step(
                    is_group,
                    thread_id,
                    &args,
                    &cfg.prefix,
                    currently,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            "update" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let already = *self.update_requested.lock().await;
                // JS: JT_UPDATE_SUPERVISOR=1 hoặc JT_PANEL_CHILD=1 (kèm
                // process.send). Rust không có IPC tới giám sát nên chỉ
                // kiểm tra được biến môi trường; file update-request.json
                // là kênh thật để giám sát đọc (xem apply_admin_step).
                let supervisor_managed = std::env::var("JT_UPDATE_SUPERVISOR")
                    .map(|v| v == "1")
                    .unwrap_or(false)
                    || std::env::var("JT_PANEL_CHILD")
                        .map(|v| v == "1")
                        .unwrap_or(false);
                let git_dir_exists = std::path::Path::new(".git").exists();
                let step = jt_commands::admin::update_start(
                    already,
                    supervisor_managed,
                    git_dir_exists,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            "reloadconfig" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text("❌ Chỉ admin bot mới reload được config.".to_string());
                }
                let path = self.config_path.lock().await.clone();
                let step = jt_commands::admin::reloadconfig(&path);
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // /events bật/tắt sự kiện tự động (plugins/commands/events.js).
            "events" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let step = jt_commands::admin::events_step(
                    is_group,
                    thread_id,
                    &data,
                    &args,
                    &cfg.prefix,
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // /cmd trung tâm lệnh (plugins/commands/cmd.js) — chỉ đọc danh
            // sách (list/folders/info); load/reload/unload bản Rust biên
            // dịch sẵn không hỗ trợ (cmd_step trả câu rõ ràng).
            "cmd" => {
                if !Self::is_admin(&cfg, uid_from) {
                    return Reply::Text(ROLE_DENIED.to_string());
                }
                let step = jt_commands::admin::cmd_step(
                    &args,
                    &cfg.prefix,
                    &cfg.name_bot,
                    "4.0.0",
                    Self::is_admin(&cfg, uid_from),
                    Self::is_support(&cfg, uid_from),
                );
                self.apply_admin_step(thread_id, is_group, step, &cfg)
                    .await
            }
            // Hub anti: action link|undo|spam + on|off, không có thì menu.
            "anti" => {
                self.handle_anti_hub(thread_id, is_group, uid_from, &args, &cfg)
                    .await
            }
            // Đã biết lệnh nhưng chưa port xong sang Rust — nói rõ, không báo sai.
            "autokick" | "delmsg" | "spam" | "spamsticker" | "stk" => Reply::Text(format!(
                "ℹ️ Lệnh /{cmd} đã biết nhưng chưa port xong sang Rust, đang làm tiếp. Dùng /menu để xem lệnh đã chạy được."
            )),
            "" => Reply::None,
            _ => Reply::Text("⚠️ Lệnh không tồn tại! Gõ /menu để xem danh sách.".to_string()),
        }
    }

    /// Điều hướng không cần prefix: số / next / prev / out cho nhạc đang chờ.
    pub async fn handle_nav(&self, thread_id: &str, text: &str) -> Reply {
        let nav = text.trim().to_lowercase();
        let is_number = !nav.is_empty() && nav.chars().all(|c| c.is_ascii_digit());
        let is_word = matches!(nav.as_str(), "next" | "prev" | "previous" | "back" | "out" | "exit" | "close");
        if !is_number && !is_word {
            return Reply::None;
        }
        let mut pending = self.pending_music.lock().await;
        let Some(p) = pending.get_mut(thread_id) else {
            return Reply::None;
        };
        let action = parse_args(&[nav.clone()]);
        match action {
            MusicAction::Pick(idx) => {
                if idx == 0 || idx > p.tracks.len() {
                    return Reply::Text(format!(
                        "⚠️ Chọn số từ 1 đến {}.",
                        p.tracks.len()
                    ));
                }
                let track = p.tracks[idx - 1].clone();
                let total = p.tracks.len();
                pending.remove(thread_id);
                Reply::Text(format!(
                    "🎵 Đã chọn:\n{}\n\nLink: {}",
                    track_card(&track, idx - 1, total),
                    track.source_url.clone().unwrap_or_default()
                ))
            }
            MusicAction::Next => {
                p.page += 1;
                Reply::Text(format!("➡️ Trang nhạc {}", p.page))
            }
            MusicAction::Prev => {
                if p.page > 1 {
                    p.page -= 1;
                }
                Reply::Text(format!("⬅️ Trang nhạc {}", p.page))
            }
            MusicAction::Close => {
                pending.remove(thread_id);
                Reply::Text("👋 Đã đóng kết quả nhạc.".to_string())
            }
            _ => Reply::None,
        }
    }

    async fn handle_music(&self, thread_id: &str, args: &[String]) -> Reply {
        // Nếu đã có pending và args là số/next/prev/out thì xử lý như nav.
        if !args.is_empty() {
            let first = args[0].to_lowercase();
            let is_nav = first.chars().all(|c| c.is_ascii_digit())
                || matches!(
                    first.as_str(),
                    "next" | "prev" | "previous" | "back" | "out" | "exit" | "close"
                );
            if is_nav {
                return self.handle_nav(thread_id, &first).await;
            }
        }
        let query = args.join(" ");
        if query.is_empty() {
            return Reply::Text(
                "Dùng: /scl <tên bài> — ví dụ: /scl see tình\nGõ số để chọn bài, next/prev để lật trang, out để đóng."
                    .to_string(),
            );
        }
        let mut engine = self.music.lock().await;
        match engine.search("scl", &query, Some(10)).await {
            Ok(tracks) => {
                if tracks.is_empty() {
                    return Reply::Text(format!("😔 Không tìm thấy bài nào cho \"{query}\"."));
                }
                let pending = Pending {
                    provider_name: "scl".to_string(),
                    tracks: tracks.clone(),
                    query: query.clone(),
                    page: 1,
                    quality: None,
                };
                self.pending_music
                    .lock()
                    .await
                    .insert(thread_id.to_string(), pending);
                let total = tracks.len();
                let mut text = track_header(&query, &tracks, "SoundCloud");
                for (i, t) in tracks.iter().enumerate() {
                    text.push('\n');
                    text.push_str(&track_card(t, i, total));
                }
                text.push('\n');
                text.push_str(&pick_prompt());
                Reply::Text(text)
            }
            Err(e) => Reply::Text(format!("❌ scl lỗi: {e}")),
        }
    }

    /// Lấy bot đã login + group info của nhóm (None nếu chưa login hoặc
    /// gọi API lỗi). Dùng chung cho anti toggle/hub.
    async fn bot_and_group_info(
        &self,
        thread_id: &str,
    ) -> Option<(Arc<ZaloBot>, Option<serde_json::Value>)> {
        let bot = self.bot.lock().await.clone()?;
        let info = bot
            .get_group_info(vec![thread_id.to_string()])
            .await
            .ok()
            .and_then(|v| group_info_of(&v, thread_id));
        Some((bot, info))
    }

    /// Gửi thẻ thông báo sau khi đổi cờ anti (JS sendAntiToggleNotice):
    /// vẽ Canvas "card", lỗi thì gửi text dự phòng.
    async fn send_anti_notice(&self, notice: &jt_anti::ToggleNotice) -> Reply {
        let spec = serde_json::json!({
            "type": "card",
            "title": "THÔNG BÁO HỆ THỐNG",
            "subtitle": notice.text(),
            "theme": "success",
            "rows": [{
                "label": "CẬP NHẬT BẢO VỆ NHÓM",
                "lines": [notice.label, notice.status_line(), notice.detail]
            }],
            "footer": "JOHNTRAN • GROUP SECURITY"
        });
        match jt_canvas::render_png(&spec) {
            Ok(png) => {
                let path = std::env::temp_dir().join(format!(
                    "jt-anti-{}.png",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &png) {
                    Ok(()) => {
                        schedule_cleanup(path.clone());
                        Reply::Attachment {
                            text: "ℹ️ THÔNG BÁO HỆ THỐNG".to_string(),
                            file: path,
                        }
                    }
                    Err(_) => Reply::Text(notice.fallback()),
                }
            }
            Err(_) => Reply::Text(notice.fallback()),
        }
    }

    /// Một lệnh toggle anti (22 lệnh trong jt_anti::FEATURES).
    async fn handle_anti_toggle(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        cmd: &str,
        args: &[String],
        cfg: &Config,
    ) -> Reply {
        let Some(feature) = jt_anti::feature(cmd) else {
            return Reply::Text("⚠️ Lệnh không tồn tại! Gõ /menu để xem danh sách.".to_string());
        };
        let has_ai_key = std::env::var("OPENAI_API_KEY")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
            || std::env::var("JT_ANTINUDE_OPENAI_API_KEY")
                .map(|v| !v.is_empty())
                .unwrap_or(false);
        // Không phải nhóm: plan_toggle trả ngay câu "chỉ sử dụng được
        // trong nhóm", không cần bot hay group info.
        if !is_group {
            let input = jt_anti::ToggleInput {
                is_group: false,
                is_group_admin: false,
                bot_role: jt_anti::BotRole::Unknown,
                has_ai_key,
                prefix: &cfg.prefix,
                mode: args.first().map(|s| s.as_str()).unwrap_or(""),
                enabled_before: false,
            };
            return match jt_anti::plan_toggle(feature, &input) {
                jt_anti::ToggleOutcome::Send(text) => Reply::Text(text),
                // Không tới được đây: plan_toggle với is_group=false luôn Send.
                jt_anti::ToggleOutcome::Save { notice, .. } => {
                    Reply::Text(notice.fallback())
                }
            };
        }
        let Some((bot, info)) = self.bot_and_group_info(thread_id).await else {
            return Reply::Text(
                "⚠️ Lệnh anti cần bot đã đăng nhập Zalo để kiểm tra quyền nhóm."
                    .to_string(),
            );
        };
        let is_group_admin = group_admin_state(info.as_ref(), uid_from).unwrap_or(false);
        let bot_role = bot_role_of(info.as_ref(), &bot.uid);
        let data = self
            .thread_store
            .get_data(thread_id)
            .await
            .unwrap_or_default();
        let enabled_before = anti_flag(&data, feature.key);
        let input = jt_anti::ToggleInput {
            is_group,
            is_group_admin,
            bot_role,
            has_ai_key,
            prefix: &cfg.prefix,
            mode: args.first().map(|s| s.as_str()).unwrap_or(""),
            enabled_before,
        };
        match jt_anti::plan_toggle(feature, &input) {
            jt_anti::ToggleOutcome::Send(text) => Reply::Text(text),
            jt_anti::ToggleOutcome::Save {
                key,
                enabled,
                notice,
            } => {
                let mut data = data;
                set_anti_flag(&mut data, key, enabled);
                if let Err(e) = self.thread_store.set_data(thread_id, &data).await {
                    return Reply::Text(format!("❌ Không lưu được thiết lập anti: {e}"));
                }
                self.send_anti_notice(&notice).await
            }
        }
    }

    /// Hub `anti`: action link|undo|spam + on|off, không có thì menu.
    async fn handle_anti_hub(
        &self,
        thread_id: &str,
        is_group: bool,
        uid_from: &str,
        args: &[String],
        cfg: &Config,
    ) -> Reply {
        let action = args.first().map(|s| s.as_str()).unwrap_or("");
        let mode = args.get(1).map(|s| s.as_str()).unwrap_or("");
        if !is_group {
            let input = jt_anti::HubInput {
                is_group: false,
                is_group_admin: false,
                bot_role: jt_anti::BotRole::Unknown,
                action,
                mode,
                enabled_before: false,
            };
            return match jt_anti::hub::plan_hub(&input) {
                jt_anti::HubOutcome::Send(text) => Reply::Text(text),
                jt_anti::HubOutcome::ShowMenu => Reply::Text(jt_anti::build_menu_text(
                    &|_| false,
                    &cfg.prefix,
                )),
                // Không tới được đây: plan_hub với is_group=false luôn Send.
                jt_anti::HubOutcome::Save { notice, .. } => {
                    Reply::Text(notice.fallback())
                }
            };
        }
        let Some((bot, info)) = self.bot_and_group_info(thread_id).await else {
            return Reply::Text(
                "⚠️ Lệnh anti cần bot đã đăng nhập Zalo để kiểm tra quyền nhóm."
                    .to_string(),
            );
        };
        let is_group_admin = group_admin_state(info.as_ref(), uid_from).unwrap_or(false);
        let bot_role = bot_role_of(info.as_ref(), &bot.uid);
        let data = self
            .thread_store
            .get_data(thread_id)
            .await
            .unwrap_or_default();
        let key = jt_anti::hub_key(action);
        let enabled_before = key.map(|k| anti_flag(&data, k)).unwrap_or(false);
        let input = jt_anti::HubInput {
            is_group,
            is_group_admin,
            bot_role,
            action,
            mode,
            enabled_before,
        };
        match jt_anti::hub::plan_hub(&input) {
            jt_anti::HubOutcome::Send(text) => Reply::Text(text),
            jt_anti::HubOutcome::ShowMenu => {
                // Menu bảo vệ nhóm dạng text y hệt JS (build_menu_text).
                // Bản Canvas của menu là việc của jt-canvas (phase sau).
                Reply::Text(jt_anti::build_menu_text(
                    &|k| anti_flag(&data, k),
                    &cfg.prefix,
                ))
            }
            jt_anti::HubOutcome::Save {
                key,
                enabled,
                notice,
            } => {
                let mut data = data;
                set_anti_flag(&mut data, key, enabled);
                if let Err(e) = self.thread_store.set_data(thread_id, &data).await {
                    return Reply::Text(format!("❌ Không lưu được thiết lập anti: {e}"));
                }
                self.send_anti_notice(&notice).await
            }
        }
    }

    /// Thực thi một AdminStep: trả Reply để listen.rs gửi; các hiệu ứng
    /// (ghi cờ, thoát, ghi file update) làm đúng thứ tự như JS.
    async fn apply_admin_step(
        &self,
        thread_id: &str,
        is_group: bool,
        step: jt_commands::admin::AdminStep,
        cfg: &Config,
    ) -> Reply {
        use jt_commands::admin::AdminStep;
        match step {
            AdminStep::Reply(text) => Reply::Text(text),
            AdminStep::ReplyThenExit { text, code } => {
                // Hẹn thoát sau 1.5s để listen.rs kịp gửi reply trước;
                // exit ngay trong handle_command sẽ làm mất tin nhắn.
                schedule_exit(code);
                Reply::Text(text)
            }
            AdminStep::SetBotEnabledThenReply {
                thread_id: tid,
                enabled,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                data.bot_enabled = Some(enabled);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => Reply::Text(format!("❌ Không lưu được thiết lập bot: {e}")),
                }
            }
            AdminStep::FindUserByPhone { phone } => {
                self.handle_adduser_find(thread_id, &phone).await
            }
            AdminStep::AddUserToGroup { uid } => {
                self.handle_adduser_add(thread_id, &uid).await
            }
            AdminStep::ReloadConfigThenReply { config_path, text } => {
                // jt_config::load không bao giờ lỗi (đọc lỗi trả defaults)
                // trong khi JS load lỗi thì exit(1) — kiểm tra đọc được
                // file trước khi swap để không swap nhầm config rỗng.
                match std::fs::read_to_string(&config_path) {
                    Err(e) => Reply::Text(format!(
                        "❌ Không đọc được config {config_path}: {e}. Giữ config cũ."
                    )),
                    Ok(_) => {
                        let new_cfg = jt_config::load(&config_path);
                        *self.config_override.write().await = Some(new_cfg);
                        Reply::Text(text)
                    }
                }
            }
            AdminStep::RenderBotGroupsCard => self.handle_bot_status(cfg).await,
            AdminStep::RequestUpdateThenExit { ack_text, code } => {
                let bot_name =
                    std::env::var("JT_BOT_NAME").unwrap_or_else(|_| "main".to_string());
                match write_update_request(&bot_name, thread_id, is_group) {
                    Ok(()) => {
                        *self.update_requested.lock().await = true;
                        schedule_exit(code);
                        Reply::Text(ack_text)
                    }
                    Err(e) => {
                        Reply::Text(jt_commands::admin::update_write_error_text(&e))
                    }
                }
            }
            // ── /events: cờ sự kiện + danh sách host guard ──
            AdminStep::SetEventFlagThenReply {
                thread_id: tid,
                field,
                enabled,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                set_event_flag(&mut data, field, enabled);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => {
                        Reply::Text(format!("❌ Không lưu được thiết lập sự kiện: {e}"))
                    }
                }
            }
            AdminStep::SetEventFlagThenGuardNotice {
                thread_id: tid,
                enabled,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                set_event_flag(&mut data, jt_commands::admin::EventField::Guard, enabled);
                if let Err(e) = self.thread_store.set_data(&tid, &data).await {
                    return Reply::Text(format!(
                        "❌ Không lưu được thiết lập sự kiện: {e}"
                    ));
                }
                // Thẻ thông báo "Anti-Guard" (sendAntiToggleNotice của JS).
                let spec = jt_commands::admin::guard_notice_spec(enabled);
                render_card_or_fallback(
                    &spec,
                    jt_commands::admin::guard_notice_fallback_text(enabled),
                )
            }
            AdminStep::SetEventHostsThenReply {
                thread_id: tid,
                hosts,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                data.guard_allowed_hosts = Some(hosts);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => {
                        Reply::Text(format!("❌ Không lưu được danh sách host: {e}"))
                    }
                }
            }
            AdminStep::RenderEventsStatusCard { spec } => {
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                render_card_or_fallback(
                    &spec,
                    jt_commands::admin::events_status_text(&data, &cfg.prefix),
                )
            }
            AdminStep::RenderEventsHostsCard { spec } => {
                let data = self
                    .thread_store
                    .get_data(thread_id)
                    .await
                    .unwrap_or_default();
                let hosts = jt_commands::admin::event_hosts(&data);
                render_card_or_fallback(
                    &spec,
                    jt_commands::admin::events_hosts_text(&hosts, &cfg.prefix),
                )
            }
            // ── /admin: quản lý danh sách admin/support ──
            AdminStep::UpdateAdminList {
                list,
                key,
                updated,
                changed,
                action,
            } => {
                // Ghi mảng mới vào config.yml (port updateConfigArray của
                // utils/config.js) rồi reload để có hiệu lực ngay.
                let path = self.config_path.lock().await.clone();
                let yaml = match std::fs::read_to_string(&path) {
                    Ok(y) => y,
                    Err(e) => {
                        return Reply::Text(format!(
                            "❌ Không đọc được config {path}: {e}."
                        ))
                    }
                };
                let new_text =
                    jt_commands::admin::update_config_array_text(&yaml, key, &updated);
                if let Err(e) = std::fs::write(&path, &new_text) {
                    return Reply::Text(format!(
                        "❌ Không ghi được config {path}: {e}."
                    ));
                }
                *self.config_override.write().await = Some(jt_config::load(&path));
                let entries = self.admin_entries(&changed).await;
                let spec = jt_commands::admin::admin_update_spec(
                    list,
                    action,
                    &entries,
                    &cfg.name_bot,
                );
                render_card_or_fallback(
                    &spec,
                    jt_commands::admin::admin_update_fallback_text(
                        list,
                        action,
                        &entries,
                        &cfg.name_bot,
                    ),
                )
            }
            AdminStep::RenderAdminListCard { admins, supports } => {
                let admin_entries = self.admin_entries(&admins).await;
                let support_entries = self.admin_entries(&supports).await;
                let spec = jt_commands::admin::admin_list_spec(
                    &admin_entries,
                    &support_entries,
                    &cfg.name_bot,
                );
                render_card_or_fallback(
                    &spec,
                    jt_commands::admin::admin_list_fallback_text(
                        &admin_entries,
                        &support_entries,
                        &cfg.name_bot,
                    ),
                )
            }
            AdminStep::SetThreadBoolThenReply {
                thread_id: tid,
                key,
                enabled,
                text,
            } => {
                let mut data = self
                    .thread_store
                    .get_data(&tid)
                    .await
                    .unwrap_or_default();
                set_thread_bool(&mut data, key, enabled);
                match self.thread_store.set_data(&tid, &data).await {
                    Ok(()) => Reply::Text(text),
                    Err(e) => {
                        Reply::Text(format!("❌ Không lưu được thiết lập nhóm: {e}"))
                    }
                }
            }
            AdminStep::RenderAdminHelpCard { bot_name } => {
                let spec = jt_commands::admin::admin_help_spec(&bot_name);
                render_card_or_fallback(
                    &spec,
                    jt_commands::admin::admin_help_fallback_text(&bot_name),
                )
            }
        }
    }

    /// Lấy tên hiển thị cho danh sách UID qua getUserInfo — port mapEntries
    /// của admin.js ("(Không rõ)" khi không lấy được). Chưa có bot thì
    /// trả toàn "(Không rõ)" để thẻ vẫn vẽ được với UID.
    async fn admin_entries(&self, uids: &[String]) -> Vec<jt_commands::admin::AdminEntry> {
        let mut out: Vec<jt_commands::admin::AdminEntry> = uids
            .iter()
            .map(|uid| jt_commands::admin::AdminEntry {
                name: "(Không rõ)".to_string(),
                uid: uid.clone(),
            })
            .collect();
        if uids.is_empty() {
            return out;
        }
        let Some(bot) = self.bot.lock().await.clone() else {
            return out;
        };
        let refs: Vec<&str> = uids.iter().map(|s| s.as_str()).collect();
        let Ok(v) = bot.get_user_info(&refs).await else {
            return out;
        };
        for entry in out.iter_mut() {
            if let Some(name) = user_display_name(&v, &entry.uid) {
                entry.name = name;
            }
        }
        out
    }

    /// Bước tra SĐT thành UID của /adduser (AdminStep::FindUserByPhone).
    async fn handle_adduser_find(&self, thread_id: &str, phone: &str) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("⚠️ Lệnh adduser cần bot đã đăng nhập Zalo.".to_string());
        };
        match bot.find_user(phone).await {
            Ok(v) => {
                // FindUserResponse flatten data: uid ở cấp cao nhất,
                // phòng khi lồng trong "data" thì thử thêm một cấp.
                let found_uid = v
                    .get("uid")
                    .and_then(|x| x.as_str())
                    .or_else(|| {
                        v.get("data").and_then(|d| d.get("uid")).and_then(|x| x.as_str())
                    });
                let step = jt_commands::admin::adduser_on_find_user(phone, found_uid);
                // adduser_on_find_user chỉ trả AddUserToGroup hoặc Reply.
                // Xử lý trực tiếp thay vì gọi lại apply_admin_step: 2 hàm
                // async gọi lẫn nhau sẽ thành đệ quy vô hạn (E0733).
                match step {
                    jt_commands::admin::AdminStep::AddUserToGroup { uid } => {
                        self.handle_adduser_add(thread_id, &uid).await
                    }
                    jt_commands::admin::AdminStep::Reply(text) => Reply::Text(text),
                    _ => Reply::Text(
                        "Không tìm thấy tài khoản Zalo nào với số điện thoại đó."
                            .to_string(),
                    ),
                }
            }
            Err(e) => Reply::Text(jt_commands::admin::adduser_on_find_user_error(
                zalo_error_code(&e),
            )),
        }
    }

    /// Bước thêm UID vào nhóm của /adduser (AdminStep::AddUserToGroup).
    async fn handle_adduser_add(&self, thread_id: &str, uid: &str) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text("⚠️ Lệnh adduser cần bot đã đăng nhập Zalo.".to_string());
        };
        match bot.add_user_to_group(vec![uid.to_string()], thread_id).await {
            Ok(resp) => Reply::Text(jt_commands::admin::adduser_on_add_result(
                uid,
                &resp.error_members,
            )),
            Err(e) => Reply::Text(jt_commands::admin::adduser_on_add_error(
                zalo_error_code(&e),
                &e,
            )),
        }
    }

    /// /bot status: thu thập nhóm đang bật rồi vẽ thẻ Canvas "bot-groups"
    /// (port từ plugins/commands/bot.js collectEnabledGroups +
    /// sendStatusCard). Nhóm lấy theo lô 20 như JS collectBotGroupKeys.
    async fn handle_bot_status(&self, cfg: &Config) -> Reply {
        let Some(bot) = self.bot.lock().await.clone() else {
            return Reply::Text(jt_commands::admin::bot_status_error_text(
                "bot chưa đăng nhập Zalo",
            ));
        };
        let all = match bot.get_all_groups().await {
            Ok(r) => r,
            Err(e) => return Reply::Text(jt_commands::admin::bot_status_error_text(&e)),
        };
        let all_ids: Vec<String> = all.grid_ver_map.keys().cloned().collect();
        let stored = match jt_store::threads::get_all_thread_data(&self.thread_store.store)
            .await
        {
            Ok(m) => m,
            Err(e) => {
                return Reply::Text(jt_commands::admin::bot_status_error_text(
                    &e.to_string(),
                ))
            }
        };
        // Group info cho tất cả nhóm (dùng chung cho cả danh sách nhóm
        // đang bật lẫn bảng quyền QTV).
        let mut info_by_id: HashMap<String, serde_json::Value> = HashMap::new();
        for batch in all_ids.chunks(20) {
            if let Ok(v) = bot.get_group_info(batch.to_vec()).await {
                if let Some(map) = v.get("gridInfoMap").and_then(|x| x.as_object()) {
                    for (gid, g) in map {
                        info_by_id.insert(gid.clone(), g.clone());
                    }
                }
            }
        }
        let mut summary = jt_commands::admin::BotGroupKeySummary {
            total_groups: all_ids.len(),
            ..Default::default()
        };
        let mut groups: Vec<jt_commands::admin::EnabledGroup> = Vec::new();
        for gid in &all_ids {
            let info = info_by_id.get(gid);
            let role = bot_role_of(info, &bot.uid);
            let raw_name = info
                .and_then(|x| x.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let name = if raw_name.is_empty() {
                format!("Nhóm {}", &gid[gid.len().saturating_sub(6)..])
            } else {
                raw_name.to_string()
            };
            let key_group = jt_commands::admin::BotKeyGroup {
                gid: gid.clone(),
                name: name.clone(),
                role: role.as_str().to_string(),
            };
            match role {
                jt_anti::BotRole::Owner => {
                    summary.owner_count += 1;
                    summary.key_groups.push(key_group);
                }
                jt_anti::BotRole::Deputy => {
                    summary.deputy_count += 1;
                    summary.key_groups.push(key_group);
                }
                jt_anti::BotRole::Member => summary.no_key_groups.push(key_group),
                jt_anti::BotRole::Unknown => summary.unknown_groups.push(key_group),
            }
            let enabled = stored
                .get(gid)
                .map(|d| jt_commands::admin::is_group_bot_enabled(d.bot_enabled))
                .unwrap_or(false);
            if enabled {
                // JS: avatar = avt || fullAvt.
                let avatar = info
                    .and_then(|x| x.get("avt"))
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        info.and_then(|x| x.get("fullAvt"))
                            .and_then(|x| x.as_str())
                    })
                    .unwrap_or("")
                    .to_string();
                groups.push(jt_commands::admin::EnabledGroup {
                    gid: gid.clone(),
                    name,
                    avatar,
                    total_member: info
                        .and_then(|x| x.get("totalMember"))
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0) as u64,
                });
            }
        }
        let spec = jt_commands::admin::bot_status_spec(&cfg.name_bot, "", "4.0.0", &groups);
        match jt_canvas::render_png(&spec) {
            Ok(png) => {
                let path = std::env::temp_dir().join(format!(
                    "jt-bot-groups-{}.png",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                ));
                match std::fs::write(&path, &png) {
                    Ok(()) => {
                        schedule_cleanup(path.clone());
                        Reply::Attachment {
                            text: String::new(),
                            file: path,
                        }
                    }
                    Err(e) => {
                        Reply::Text(jt_commands::admin::bot_status_error_text(&e.to_string()))
                    }
                }
            }
            // jt-canvas chưa có renderer "bot-groups": gửi bảng text quyền
            // QTV thay vì chỉ báo lỗi (JS khi render lỗi thì báo lỗi;
            // bảng text vẫn đúng dữ liệu đã thu thập).
            Err(_) => Reply::Text(jt_commands::admin::build_bot_group_key_status(&summary)),
        }
    }
}

// Giữ HashSet import dùng cho dedup ở main (tránh warning dead_code khi build riêng).
#[allow(dead_code)]
fn _dedup_hint(_: &HashSet<String>) {}

/// Hẹn thoát process sau 1.5s — đủ để listen.rs gửi reply trước.
/// Dùng cho restart (exit 2) và update (exit 3).
fn schedule_exit(code: i32) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        std::process::exit(code);
    });
}

/// Vẽ thẻ Canvas từ spec; lỗi ở bất kỳ bước nào thì gửi text dự phòng
/// (đúng hành vi fallback của JS reply.card). Dùng cho thẻ events,
/// admin, Anti-Guard.
fn render_card_or_fallback(spec: &serde_json::Value, fallback: String) -> Reply {
    let png = match jt_canvas::render_png(spec) {
        Ok(p) => p,
        Err(_) => return Reply::Text(fallback),
    };
    let path = std::env::temp_dir().join(format!(
        "jt-card-{}.png",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    match std::fs::write(&path, &png) {
        Ok(()) => {
            schedule_cleanup(path.clone());
            Reply::Attachment {
                text: String::new(),
                file: path,
            }
        }
        Err(_) => Reply::Text(fallback),
    }
}

/// Ghi 1 cờ sự kiện vào ThreadData (cờ nào theo EventField).
fn set_event_flag(
    data: &mut ThreadData,
    field: jt_commands::admin::EventField,
    enabled: bool,
) {
    use jt_commands::admin::EventField;
    match field {
        EventField::Welcome => data.event_welcome = Some(enabled),
        EventField::Bye => data.event_bye = Some(enabled),
        EventField::Rank => data.event_rank = Some(enabled),
        EventField::Guard => data.event_guard = Some(enabled),
    }
}

/// Ghi 1 cờ bool của nhóm vào ThreadData theo key
/// (admin_only / support_only / box_only).
fn set_thread_bool(data: &mut ThreadData, key: &str, enabled: bool) {
    match key {
        "admin_only" => data.admin_only = Some(enabled),
        "support_only" => data.support_only = Some(enabled),
        "box_only" => data.box_only = Some(enabled),
        _ => {}
    }
}

/// Tìm tên hiển thị của 1 UID trong kết quả get_user_info của jt-zalo
/// (UserInfoResponse: changed_profiles / unchanged_profiles là map
/// key "{uid}_0" → profile có displayName). Không thấy → None.
fn user_display_name(value: &serde_json::Value, uid: &str) -> Option<String> {
    for bucket in ["changed_profiles", "unchanged_profiles"] {
        if let Some(map) = value.get(bucket).and_then(|v| v.as_object()) {
            for key in [format!("{uid}_0"), uid.to_string()] {
                if let Some(profile) = map.get(&key) {
                    if let Some(name) = profile
                        .get("displayName")
                        .or_else(|| profile.get("display_name"))
                        .or_else(|| profile.get("name"))
                        .and_then(|v| v.as_str())
                    {
                        if !name.is_empty() {
                            return Some(name.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Hẹn xóa file tạm sau 60s — như JS xóa ảnh Canvas/mp3 sau 60s.
fn schedule_cleanup(path: PathBuf) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let _ = std::fs::remove_file(&path);
    });
}

/// Ghi data/update-request.json cho giám sát đọc (port từ
/// core/runtime/updateReport.js writeUpdateRequest): ghi qua file tạm
/// rồi rename (atomic). id dạng jt-<millis>-<pid>.
fn write_update_request(bot_name: &str, thread_id: &str, is_group: bool) -> Result<(), String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let req = serde_json::json!({
        "id": format!("jt-{millis}-{}", std::process::id()),
        "botName": bot_name,
        "threadId": thread_id,
        "threadType": if is_group { 1 } else { 0 },
        "createdAt": millis,
    });
    let dir = std::path::Path::new("data");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".update-request.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&req).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, format!("{text}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("update-request.json")).map_err(|e| e.to_string())?;
    Ok(())
}

/// Trích mã lỗi Zalo từ chuỗi lỗi upstream — Display của ZaloApiError
/// là "{message} (code {code})", vd "… (code 216)".
fn zalo_error_code(msg: &str) -> Option<i64> {
    let marker = "(code ";
    let start = msg.find(marker)? + marker.len();
    let rest = &msg[start..];
    let end = rest.find(')')?;
    rest[..end].trim().parse().ok()
}

/// Đọc gridInfoMap[gid] từ kết quả get_group_info của jt-zalo.
fn group_info_of(value: &serde_json::Value, gid: &str) -> Option<serde_json::Value> {
    value.get("gridInfoMap")?.get(gid).cloned()
}

/// Trạng thái QTV box của một uid — port từ core/runtime/groupAdmin.js
/// getGroupAdminState (đường fallback): creator hoặc trong adminIds →
/// true; cả hai đều có mà không khớp → false (thành viên thường);
/// thiếu dữ liệu → None (không xác minh được; JS coi như không phải admin).
fn group_admin_state(info: Option<&serde_json::Value>, uid: &str) -> Option<bool> {
    let info = info?;
    let creator = info.get("creatorId").and_then(|v| v.as_str());
    let admins = info.get("adminIds").and_then(|v| v.as_array());
    if let Some(c) = creator {
        if !c.is_empty() && c == uid {
            return Some(true);
        }
    }
    if let Some(list) = admins {
        if list.iter().any(|x| x.as_str() == Some(uid)) {
            return Some(true);
        }
    }
    let creator_present = creator.map(|c| !c.is_empty()).unwrap_or(false);
    if creator_present && admins.is_some() {
        return Some(false);
    }
    None
}

/// Vai trò của tài khoản bot trong nhóm — port từ
/// core/runtime/botGroupKey.js classifyBotGroupRole (đường fallback).
fn bot_role_of(info: Option<&serde_json::Value>, bot_uid: &str) -> jt_anti::BotRole {
    let Some(info) = info else {
        return jt_anti::BotRole::Unknown;
    };
    let creator = info.get("creatorId").and_then(|v| v.as_str()).unwrap_or("");
    let admins = info.get("adminIds").and_then(|v| v.as_array());
    if !creator.is_empty() && creator == bot_uid {
        return jt_anti::BotRole::Owner;
    }
    if let Some(list) = admins {
        if list.iter().any(|x| x.as_str() == Some(bot_uid)) {
            return jt_anti::BotRole::Deputy;
        }
    }
    if !creator.is_empty() && admins.is_some() {
        return jt_anti::BotRole::Member;
    }
    jt_anti::BotRole::Unknown
}

/// Đọc cờ anti trong ThreadData theo key (21 key trong jt_anti::ALL_KEYS).
fn anti_flag(data: &ThreadData, key: &str) -> bool {
    match key {
        "anti_card" => data.anti_card.unwrap_or(false),
        "anti_doodle" => data.anti_doodle.unwrap_or(false),
        "anti_file" => data.anti_file.unwrap_or(false),
        "anti_gif" => data.anti_gif.unwrap_or(false),
        "anti_danger_link" => data.anti_danger_link.unwrap_or(false),
        "anti_join" => data.anti_join.unwrap_or(false),
        "anti_link" => data.anti_link.unwrap_or(false),
        "anti_location" => data.anti_location.unwrap_or(false),
        "anti_nude" => data.anti_nude.unwrap_or(false),
        "anti_other" => data.anti_other.unwrap_or(false),
        "anti_photo" => data.anti_photo.unwrap_or(false),
        "anti_qr" => data.anti_qr.unwrap_or(false),
        "anti_reaction" => data.anti_reaction.unwrap_or(false),
        "anti_spam" => data.anti_spam.unwrap_or(false),
        "anti_undo" => data.anti_undo.unwrap_or(false),
        "anti_sticker" => data.anti_sticker.unwrap_or(false),
        "anti_sticker_spam" => data.anti_sticker_spam.unwrap_or(false),
        "anti_taghide" => data.anti_taghide.unwrap_or(false),
        "anti_video" => data.anti_video.unwrap_or(false),
        "anti_voice" => data.anti_voice.unwrap_or(false),
        "anti_word" => data.anti_word.unwrap_or(false),
        _ => false,
    }
}

/// Ghi cờ anti vào ThreadData theo key.
fn set_anti_flag(data: &mut ThreadData, key: &str, enabled: bool) {
    let slot = match key {
        "anti_card" => &mut data.anti_card,
        "anti_doodle" => &mut data.anti_doodle,
        "anti_file" => &mut data.anti_file,
        "anti_gif" => &mut data.anti_gif,
        "anti_danger_link" => &mut data.anti_danger_link,
        "anti_join" => &mut data.anti_join,
        "anti_link" => &mut data.anti_link,
        "anti_location" => &mut data.anti_location,
        "anti_nude" => &mut data.anti_nude,
        "anti_other" => &mut data.anti_other,
        "anti_photo" => &mut data.anti_photo,
        "anti_qr" => &mut data.anti_qr,
        "anti_reaction" => &mut data.anti_reaction,
        "anti_spam" => &mut data.anti_spam,
        "anti_undo" => &mut data.anti_undo,
        "anti_sticker" => &mut data.anti_sticker,
        "anti_sticker_spam" => &mut data.anti_sticker_spam,
        "anti_taghide" => &mut data.anti_taghide,
        "anti_video" => &mut data.anti_video,
        "anti_voice" => &mut data.anti_voice,
        "anti_word" => &mut data.anti_word,
        _ => return,
    };
    *slot = Some(enabled);
}

#[allow(dead_code)]
fn _now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_flag_va_thread_bool_ghi_dung_field() {
        let mut d = ThreadData::default();
        set_event_flag(&mut d, jt_commands::admin::EventField::Welcome, true);
        assert_eq!(d.event_welcome, Some(true));
        assert_eq!(d.event_guard, None);
        set_event_flag(&mut d, jt_commands::admin::EventField::Guard, true);
        assert_eq!(d.event_guard, Some(true));
        set_thread_bool(&mut d, "admin_only", true);
        assert_eq!(d.admin_only, Some(true));
        set_thread_bool(&mut d, "box_only", false);
        assert_eq!(d.box_only, Some(false));
        set_thread_bool(&mut d, "key_la", true);
        assert_eq!(d.admin_only, Some(true));
    }

    #[test]
    fn user_display_name_tim_dung_bucket() {
        let v = serde_json::json!({
            "changed_profiles": {
                "111_0": {"displayName": "An Nguyễn"},
                "222_0": {"displayName": ""}
            },
            "unchanged_profiles": {
                "333_0": {"displayName": "Bình Trần"}
            }
        });
        assert_eq!(user_display_name(&v, "111"), Some("An Nguyễn".to_string()));
        assert_eq!(user_display_name(&v, "222"), None);
        assert_eq!(user_display_name(&v, "333"), Some("Bình Trần".to_string()));
        assert_eq!(user_display_name(&v, "999"), None);
    }

    #[test]
    fn group_admin_state_giong_js() {
        let info = serde_json::json!({"creatorId": "111", "adminIds": ["222", "333"]});
        assert_eq!(group_admin_state(Some(&info), "111"), Some(true));
        assert_eq!(group_admin_state(Some(&info), "222"), Some(true));
        assert_eq!(group_admin_state(Some(&info), "999"), Some(false));
        assert_eq!(group_admin_state(None, "111"), None);
        let no_admins = serde_json::json!({"creatorId": "111"});
        assert_eq!(group_admin_state(Some(&no_admins), "111"), Some(true));
        assert_eq!(group_admin_state(Some(&no_admins), "999"), None);
    }

    #[test]
    fn bot_role_giong_js() {
        let info = serde_json::json!({"creatorId": "111", "adminIds": ["222"]});
        assert_eq!(bot_role_of(Some(&info), "111"), jt_anti::BotRole::Owner);
        assert_eq!(bot_role_of(Some(&info), "222"), jt_anti::BotRole::Deputy);
        assert_eq!(bot_role_of(Some(&info), "999"), jt_anti::BotRole::Member);
        assert_eq!(bot_role_of(None, "111"), jt_anti::BotRole::Unknown);
    }

    #[test]
    fn anti_flag_doc_ghi_dung_key() {
        let mut d = ThreadData::default();
        assert!(!anti_flag(&d, "anti_link"));
        set_anti_flag(&mut d, "anti_link", true);
        assert!(anti_flag(&d, "anti_link"));
        assert!(!anti_flag(&d, "anti_spam"));
        set_anti_flag(&mut d, "anti_nude", true);
        assert!(anti_flag(&d, "anti_nude"));
        assert!(!anti_flag(&d, "khong_co_key"));
    }

    #[test]
    fn zalo_error_code_trich_dung() {
        assert_eq!(
            zalo_error_code("Số điện thoại không hợp lệ (code 216)"),
            Some(216)
        );
        assert_eq!(
            zalo_error_code("Bot không có quyền (code 104)"),
            Some(104)
        );
        assert_eq!(zalo_error_code("lỗi mạng"), None);
    }

    #[test]
    fn alias_giong_js() {
        // Mỗi alias lấy trực tiếp từ plugins/commands/*/config.aliases.
        assert_eq!(resolve_alias("tt"), "tiktok");
        assert_eq!(resolve_alias("tik"), "tiktok");
        assert_eq!(resolve_alias("uid"), "id");
        assert_eq!(resolve_alias("lrc"), "lyric");
        assert_eq!(resolve_alias("loibaihat"), "lyric");
        assert_eq!(resolve_alias("tts"), "noi");
        assert_eq!(resolve_alias("doc"), "noi");
        assert_eq!(resolve_alias("gai"), "girl");
        assert_eq!(resolve_alias("kiss"), "hon");
        assert_eq!(resolve_alias("hôn"), "hon");
        assert_eq!(resolve_alias("nt"), "noitu");
        assert_eq!(resolve_alias("rs"), "restart");
        assert_eq!(resolve_alias("up"), "update");
        assert_eq!(resolve_alias("capnhat"), "update");
        assert_eq!(resolve_alias("gl"), "getlink");
        assert_eq!(resolve_alias("link"), "getlink");
        assert_eq!(resolve_alias("avt"), "getavt");
        assert_eq!(resolve_alias("avatar"), "getavt");
        assert_eq!(resolve_alias("vd"), "getvd");
        assert_eq!(resolve_alias("getvideo"), "getvd");
        assert_eq!(resolve_alias("gvo"), "getvoice");
        assert_eq!(resolve_alias("voice"), "getvoice");
        assert_eq!(resolve_alias("fb"), "infofb");
        assert_eq!(resolve_alias("fbinfo"), "infofb");
        assert_eq!(resolve_alias("sp"), "spam");
        assert_eq!(resolve_alias("chui"), "spam");
        assert_eq!(resolve_alias("tag"), "spam");
        assert_eq!(resolve_alias("sst"), "spamsticker");
        assert_eq!(resolve_alias("sticker"), "spamsticker");
        assert_eq!(resolve_alias("sk"), "events");
        assert_eq!(resolve_alias("event"), "events");
        assert_eq!(resolve_alias("wel"), "welcome");
        assert_eq!(resolve_alias("topmsg"), "topchat");
        assert_eq!(resolve_alias("menutheme"), "theme");
        assert_eq!(resolve_alias("doimau"), "theme");
        assert_eq!(resolve_alias("wallpaper"), "theme");
        assert_eq!(resolve_alias("tinhtrang"), "status");
        assert_eq!(resolve_alias("system"), "status");
        assert_eq!(resolve_alias("thongke"), "stats");
        assert_eq!(resolve_alias("metrics"), "stats");
        assert_eq!(resolve_alias("getcode"), "adc");
        assert_eq!(resolve_alias("upcode"), "adc");
        assert_eq!(resolve_alias("autodl"), "autodown");
        assert_eq!(resolve_alias("kick"), "autokick");
        assert_eq!(resolve_alias("tucam"), "autokick");
        assert_eq!(resolve_alias("cardinfo"), "card");
        assert_eq!(resolve_alias("userinfo"), "card");
        assert_eq!(resolve_alias("info"), "card");
        assert_eq!(resolve_alias("command"), "cmd");
        assert_eq!(resolve_alias("queue"), "jobs");
        assert_eq!(resolve_alias("jobstatus"), "jobs");
        assert_eq!(resolve_alias("reset"), "reloadconfig");
        assert_eq!(resolve_alias("reboot"), "reloadconfig");
        assert_eq!(resolve_alias("saml"), "sam");
        assert_eq!(resolve_alias("samloc"), "sam");
        assert_eq!(resolve_alias("tienlen"), "tlmn");
        assert_eq!(resolve_alias("tienlenmiennam"), "tlmn");
        assert_eq!(resolve_alias("vdgai"), "vdgirl");
        // Lệnh không có alias thì giữ nguyên.
        assert_eq!(resolve_alias("tiktok"), "tiktok");
        assert_eq!(resolve_alias("status"), "status");
        assert_eq!(resolve_alias("menu"), "menu");
        assert_eq!(resolve_alias(""), "");
        assert_eq!(resolve_alias("lenhkhongco"), "lenhkhongco");
    }
}
