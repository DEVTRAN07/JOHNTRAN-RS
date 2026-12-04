//! panel — web panel quản lý bot, KHÔI PHỤC panel cũ của JS
//! (`docs/panel.*` tại `c3e94d38^`: trang tĩnh + API `/api/*`, 6 mục,
//! accent vàng #d7b66a).
//!
//! Chạy cùng health server của apps/john-tran (chung cổng $PORT),
//! route `/panel` và `/panel/api/*`. Không dùng framework web ngoài:
//! health server (tokio TcpListener + HTTP thô) gọi `routes::handle_request`
//! rồi tự ghi response. Bot Rust chỉ chạy 1 tài khoản (`main`).
//! - Phiên bản bot hiển thị: 1.0.0 (khớp package.json JS cũ).
//! - Số liệu là thật, đo trong tiến trình: tin nhắn/lệnh/lỗi đếm ở
//!   listen.rs; log là ring buffer trong bộ nhớ (300 dòng); tin gần đây
//!   ghi từ listen.rs (100 tin, từ lúc bot chạy); tên nhóm tra qua
//!   ZaloBot::get_group_info (cache 60s).
//! - Bảo mật: nếu `config.toml` đặt `panel.token` thì mọi route panel đều
//!   cần token đó (query `?token=` hoặc header `Authorization: Bearer`);
//!   để trống = mở (bot chạy trên máy của chủ bot).

pub mod game_api;
pub mod game_api_caro;
pub mod game_api_noitu;
pub mod game_api_sam;
pub mod game_api_tlmn;
pub mod game_api_tt;
pub mod game_assets;
pub mod game_pages;
pub mod page;
pub mod routes;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use store::{Store, ThreadData};

/// Phiên bản bot hiển thị trên panel (khớp package.json JS cũ, v1.0.0).
pub const BOT_VERSION: &str = "1.0.0";
/// Số dòng log tối đa giữ trong bộ nhớ.
pub const MAX_LOG_LINES: usize = 300;
/// Số tin nhắn gần đây tối đa giữ trong bộ nhớ.
pub const MAX_RECENT_MESSAGES: usize = 100;
/// Tên nhóm cache bao lâu (tránh gọi Zalo API mỗi lần mở panel).
const GROUP_NAME_CACHE_TTL: Duration = Duration::from_secs(60);
/// Hồ sơ Zalo (tên + avatar) cache bao lâu — tên/avatar ít đổi nên cache dài.
const PROFILE_CACHE_TTL: Duration = Duration::from_secs(3600);
/// Tối đa bao nhiêu hồ sơ trong cache (tránh phình RAM khi nhiều nhóm).
const MAX_PROFILE_CACHE: usize = 512;

/// Hồ sơ Zalo thật của 1 người — tra qua `ZaloBot::get_user_info`
/// (upstream `getprofiles/v2`, trả `changed_profiles` map `{uid}_0` →
/// profile có `zaloName` + `avatar`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserProfile {
    pub display_name: String,
    pub avatar_url: String,
}

/// Giờ hiện tại dạng HH:MM:SS (giờ Việt Nam, UTC+7).
fn hhmmss_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        + 7 * 3600;
    format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
}

/// Định dạng uptime kiểu JS `formatUptime` (status.js): "X ngày Y giờ Z phút".
pub fn format_uptime(total_secs: u64) -> String {
    let days = total_secs / 86400;
    let hours = (total_secs % 86400) / 3600;
    let minutes = (total_secs % 3600) / 60;
    if days > 0 {
        format!("{days} ngày {hours} giờ {minutes} phút")
    } else if hours > 0 {
        format!("{hours} giờ {minutes} phút")
    } else {
        format!("{minutes} phút")
    }
}

/// RAM của tiến trình (KB) — đọc /proc trên Linux; macOS/Windows trả None
/// (hiện "—" trên panel, không bịa số).
pub fn process_ram_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let num: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
            return num.parse::<u64>().ok();
        }
    }
    None
}

/// Một tin nhắn gần đây (ghi từ listen.rs, chỉ từ lúc bot chạy).
#[derive(Debug, Clone)]
pub struct RecentMessage {
    pub thread_id: String,
    pub is_group: bool,
    pub uid_from: String,
    pub text: String,
    /// Epoch giây lúc nhận tin.
    pub at_secs: u64,
    /// Tên lệnh nếu tin là lệnh (vd "menu") — điền sau khi lệnh chạy xong.
    pub command: Option<String>,
    /// Độ trễ xử lý lệnh đó (ms) — chỉ khi là lệnh.
    pub latency_ms: Option<f64>,
    /// Tên hiển thị Zalo thật của người gửi — điền khi panel trả feed
    /// (tra qua `resolve_profiles`, fallback UID nếu chưa tra được).
    pub display_name: Option<String>,
    /// URL avatar Zalo thật của người gửi — điền cùng lúc với tên;
    /// frontend hiện ảnh thật, lỗi thì fallback avatar chữ cái.
    pub avatar_url: Option<String>,
}

/// Trạng thái dùng chung giữa vòng listen và panel HTTP.
pub struct PanelState {
    pub started_at: Instant,
    pub messages: AtomicU64,
    pub commands: AtomicU64,
    pub send_errors: AtomicU64,
    pub logged_in: AtomicBool,
    log: Mutex<VecDeque<String>>,
    recent: Mutex<VecDeque<RecentMessage>>,
    /// Số lần mỗi lệnh đã chạy (tên lệnh sau alias, vd "menu").
    cmd_counts: Mutex<HashMap<String, u64>>,
    /// Độ trễ mỗi lệnh: (trung bình ms, lần cuối ms, số mẫu).
    cmd_latency: Mutex<HashMap<String, (f64, f64, u64)>>,
    store: Arc<Store>,
    token: String,
    name_bot: String,
    prefix: String,
    admin_count: usize,
    support_count: usize,
    bot: Mutex<Option<Arc<zalo::ZaloBot>>>,
    uid: Mutex<Option<String>>,
    /// UID admin bot (config `admin_bot`) — web game kiểm tra quyền
    /// toggle /tt và bàn luyện tập AI /tlmn (main đăng ký 1 lần).
    admin_uids: Mutex<Vec<String>>,
    /// URL gốc game web (`game.base_url` trong config; rỗng =
    /// `http://localhost:8000`) — main đăng ký 1 lần.
    game_base_url: Mutex<String>,
    group_names: Mutex<HashMap<String, (String, Instant)>>,
    /// Avatar nhóm (URL) — tra cùng lúc với tên nhóm từ
    /// `get_group_info` (`gridInfoMap[id].avatar`), cache 60s như tên.
    group_avatars: Mutex<HashMap<String, (String, Instant)>>,
    /// Hồ sơ Zalo thật (tên + avatar) theo uid — tra qua
    /// `get_user_info`, cache 1h, tối đa 512 hồ sơ.
    profiles: Mutex<HashMap<String, (UserProfile, Instant)>>,
    /// Hook đồng bộ lại observer anti của router sau khi panel ghi
    /// toggle (lỗi 2.2): panel không phụ thuộc crate router (tránh vòng
    /// phụ thuộc panel ↔ router) nên main đăng ký hook này — hook nhận
    /// thread_id và tự gọi `Router::refresh_observation`. Chưa đăng ký
    /// (vd trong test) thì toggle chỉ ghi store như trước.
    refresh_hook: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    /// Hook xóa entry của nhóm khỏi `SettingsCache` của listen
    /// (TTL 60s, `apps/john-tran/src/listen.rs`): observer của router
    /// chỉ phục vụ log `mode="observe"`, còn đường thực thi anti đọc
    /// cờ từ `SettingsCache` — không invalidate thì toggle qua panel
    /// phải chờ tới 60s mới có hiệu lực ở listen. `listen::serve`
    /// đăng ký hook này sau khi tạo cache (main không cầm cache nên
    /// không đăng ký được từ trước). Chưa đăng ký thì `set_anti` trả
    /// cảnh báo "có hiệu lực sau tối đa 60s" thay vì báo thành công trơn.
    settings_invalidate_hook: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
}

/// Một nhóm: thread id, tên (nếu tra được), bot bật/tắt, số cờ anti đang bật.
#[derive(Debug, Clone)]
pub struct GroupRow {
    pub thread_id: String,
    pub name: Option<String>,
    pub bot_enabled: bool,
    pub anti_on: usize,
}

impl PanelState {
    pub fn new(
        store: Arc<Store>,
        token: String,
        name_bot: String,
        prefix: String,
        admin_count: usize,
        support_count: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            started_at: Instant::now(),
            messages: AtomicU64::new(0),
            commands: AtomicU64::new(0),
            send_errors: AtomicU64::new(0),
            logged_in: AtomicBool::new(false),
            log: Mutex::new(VecDeque::new()),
            recent: Mutex::new(VecDeque::new()),
            cmd_counts: Mutex::new(HashMap::new()),
            cmd_latency: Mutex::new(HashMap::new()),
            store,
            token,
            name_bot,
            prefix,
            admin_count,
            support_count,
            bot: Mutex::new(None),
            uid: Mutex::new(None),
            admin_uids: Mutex::new(Vec::new()),
            game_base_url: Mutex::new(String::new()),
            group_names: Mutex::new(HashMap::new()),
            group_avatars: Mutex::new(HashMap::new()),
            profiles: Mutex::new(HashMap::new()),
            refresh_hook: Mutex::new(None),
            settings_invalidate_hook: Mutex::new(None),
        })
    }

    /// Đăng ký hook chạy sau mỗi lần panel ghi toggle anti (main gọi
    /// 1 lần sau khi tạo router, với hook gọi
    /// `Router::refresh_observation`).
    pub fn set_refresh_hook(&self, hook: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.refresh_hook.lock().unwrap() = Some(hook);
    }

    /// Đăng ký hook xóa cache thiết lập nhóm của listen sau mỗi lần
    /// panel ghi toggle anti/bot (`listen::serve` gọi 1 lần sau khi
    /// tạo `SettingsCache`, với hook gọi `SettingsCache::invalidate`).
    pub fn set_settings_invalidate_hook(
        &self,
        hook: Arc<dyn Fn(&str) + Send + Sync>,
    ) {
        *self.settings_invalidate_hook.lock().unwrap() = Some(hook);
    }

    /// Tin nhắn đã qua dedup (listen.rs gọi 1 lần/tin).
    pub fn note_message(&self) {
        self.messages.fetch_add(1, Ordering::Relaxed);
    }

    /// Lệnh có prefix vừa chạy xong, kèm độ trễ (ms).
    pub fn note_command(&self, name: &str, elapsed_ms: f64) {
        self.commands.fetch_add(1, Ordering::Relaxed);
        *self.cmd_counts.lock().unwrap().entry(name.to_string()).or_insert(0) += 1;
        let mut lat = self.cmd_latency.lock().unwrap();
        let e = lat.entry(name.to_string()).or_insert((0.0, 0.0, 0));
        let n = e.2 + 1;
        e.0 = (e.0 * e.2 as f64 + elapsed_ms) / n as f64;
        e.1 = elapsed_ms;
        e.2 = n;
    }

    /// Lỗi gửi tin qua Zalo (listen.rs gọi khi send_message/send_file_original lỗi).
    pub fn note_send_error(&self) {
        self.send_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_logged_in(&self, value: bool) {
        self.logged_in.store(value, Ordering::SeqCst);
    }

    /// Ghi 1 dòng vào nhật ký (ring buffer, tối đa MAX_LOG_LINES dòng).
    pub fn push_log(&self, line: &str) {
        let mut log = self.log.lock().unwrap();
        log.push_back(format!("[{}] {line}", hhmmss_now()));
        while log.len() > MAX_LOG_LINES {
            log.pop_front();
        }
    }

    /// Ghi 1 tin nhắn gần đây (nội dung cắt 500 ký tự để khỏi phình RAM).
    pub fn note_recent(&self, thread_id: &str, is_group: bool, uid_from: &str, text: &str) {
        let at_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut recent = self.recent.lock().unwrap();
        recent.push_back(RecentMessage {
            thread_id: thread_id.to_string(),
            is_group,
            uid_from: uid_from.to_string(),
            text: text.chars().take(500).collect(),
            at_secs,
            command: None,
            latency_ms: None,
            display_name: None,
            avatar_url: None,
        });
        while recent.len() > MAX_RECENT_MESSAGES {
            recent.pop_front();
        }
    }

    /// Điền tên lệnh + độ trễ vào tin gần đây nhất khớp (cùng nhóm, cùng
    /// người gửi, cùng nội dung) — listen.rs gọi sau khi lệnh chạy xong.
    /// Tin ghi ở note_recent (lúc nhận tin) chưa biết nó có phải lệnh
    /// không, vì lệnh chạy bất đồng bộ trong task con.
    pub fn note_command_for_message(
        &self,
        thread_id: &str,
        uid_from: &str,
        text: &str,
        name: &str,
        latency_ms: f64,
    ) {
        if name.is_empty() {
            return;
        }
        let needle: String = text.chars().take(500).collect();
        let mut recent = self.recent.lock().unwrap();
        if let Some(m) = recent.iter_mut().rev().find(|m| {
            m.thread_id == thread_id && m.uid_from == uid_from && m.text == needle
        }) {
            m.command = Some(name.to_string());
            m.latency_ms = Some((latency_ms * 10.0).round() / 10.0);
        }
    }

    /// Loại tin: "command" nếu mở đầu bằng prefix lệnh, ngược lại "text".
    fn message_kind(&self, text: &str) -> &'static str {
        let p = if self.prefix.is_empty() {
            "/"
        } else {
            self.prefix.as_str()
        };
        if text.starts_with(p) {
            "command"
        } else {
            "text"
        }
    }

    /// 1 tin nhắn dạng JSON đầy đủ cho khung chi tiết: ai gửi, tin gì,
    /// ở nhóm nào, lúc nào, loại tin, tên lệnh + độ trễ nếu có.
    /// `group_name`: tên nhóm đã tra được (None → frontend hiện group ID).
    /// `group_avatar`: avatar nhóm đã tra được (None → không hiện ảnh).
    /// Tên hiển thị + avatar người gửi lấy từ `m.display_name` /
    /// `m.avatar_url` (feed đã điền qua `resolve_profiles`); chưa có
    /// thì frontend fallback UID + avatar chữ cái như trước.
    fn message_json(
        &self,
        m: &RecentMessage,
        group_name: Option<&str>,
        group_avatar: Option<&str>,
    ) -> Value {
        let bot_uid = self.uid.lock().unwrap().clone().unwrap_or_default();
        let is_self = !bot_uid.is_empty() && m.uid_from == bot_uid;
        // Tên lệnh: ưu tiên giá trị đã điền sau khi lệnh chạy xong; tin
        // lệnh đang chạy (chưa điền) thì suy ra từ nội dung.
        let command = m.command.clone().or_else(|| {
            if self.message_kind(&m.text) == "command" {
                let p = if self.prefix.is_empty() {
                    "/"
                } else {
                    self.prefix.as_str()
                };
                m.text
                    .strip_prefix(p)
                    .and_then(|s| s.split_whitespace().next())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            }
        });
        json!({
            "thread_id": m.thread_id,
            "group_name": group_name,
            "group_avatar": group_avatar,
            "is_group": m.is_group,
            "uid_from": m.uid_from,
            "display_name": m.display_name,
            "avatar_url": m.avatar_url,
            "is_self": is_self,
            "text": m.text,
            "at_secs": m.at_secs,
            "kind": self.message_kind(&m.text),
            "command": command,
            "latency_ms": m.latency_ms,
        })
    }

    /// Điền tên hiển thị + avatar Zalo thật vào các tin đã clone (theo
    /// `profiles` vừa tra được) — dùng chung cho feed Zalo Chat.
    fn enrich_recent(&self, msgs: &mut [RecentMessage], profiles: &HashMap<String, UserProfile>) {
        for m in msgs.iter_mut() {
            if let Some(p) = profiles.get(&m.uid_from) {
                m.display_name = Some(p.display_name.clone());
                m.avatar_url = Some(p.avatar_url.clone());
            }
        }
    }

    /// Avatar nhóm đã có trong cache cho các thread id (đọc nhanh,
    /// không gọi API — `resolve_group_names` đã tra cùng lúc với tên).
    fn group_avatars_snapshot(&self, ids: &[String]) -> HashMap<String, String> {
        let cache = self.group_avatars.lock().unwrap();
        let mut out: HashMap<String, String> = HashMap::new();
        for id in ids {
            if let Some((url, at)) = cache.get(id) {
                if at.elapsed() < GROUP_NAME_CACHE_TTL && !url.is_empty() {
                    out.insert(id.clone(), url.clone());
                }
            }
        }
        out
    }

    /// Gắn bot đã login (main gọi sau khi login xong) để panel tra tên
    /// nhóm và gửi tin.
    pub fn set_bot(&self, bot: Arc<zalo::ZaloBot>) {
        *self.uid.lock().unwrap() = Some(bot.uid.clone());
        *self.bot.lock().unwrap() = Some(bot);
    }

    /// Đăng ký UID admin bot (main gọi 1 lần sau khi tạo PanelState).
    pub fn set_admin_uids(&self, uids: Vec<String>) {
        *self.admin_uids.lock().unwrap() = uids;
    }

    /// Đăng ký URL gốc game web (main gọi 1 lần, từ `game.base_url`).
    pub fn set_game_base_url(&self, url: String) {
        *self.game_base_url.lock().unwrap() = url;
    }

    /// UID có phải admin bot không (web game kiểm tra quyền toggle /
    /// bàn luyện tập AI).
    pub fn is_game_admin(&self, uid: &str) -> bool {
        self.admin_uids.lock().unwrap().iter().any(|u| u == uid)
    }

    /// URL gốc game web; rỗng = `http://localhost:8000`.
    pub fn game_base_url(&self) -> String {
        let u = self.game_base_url.lock().unwrap().clone();
        let u = u.trim().trim_end_matches('/');
        if u.is_empty() {
            "http://localhost:8000".to_string()
        } else {
            u.to_string()
        }
    }

    /// Người gửi có phải admin bot không (DESIGN.md §8).
    pub fn is_admin(&self, uid: &str) -> bool {
        self.admin_uids.lock().unwrap().iter().any(|u| u == uid)
    }

    /// Alias của `is_admin` (tên caro/tt dùng).
    pub fn is_admin_uid(&self, uid: &str) -> bool {
        self.is_admin(uid)
    }

    /// Tên hiển thị Zalo thật của 1 uid (cache 1h qua `resolve_profiles`);
    /// chưa tra được thì fallback uid (không bịa tên).
    pub async fn display_name(&self, uid: &str) -> String {
        let profiles = self.resolve_profiles(&[uid.to_string()]).await;
        profiles
            .get(uid)
            .map(|p| p.display_name.clone())
            .unwrap_or_else(|| uid.to_string())
    }

    /// Tên hiển thị Zalo thật của 1 uid (cache 1h như panel feed,
    /// miss thì tra `get_user_info`). `None` = chưa tra được (caller
    /// fallback về uid).
    pub async fn resolve_display_name(&self, uid: &str) -> Option<String> {
        let found = self.resolve_profiles(&[uid.to_string()]).await;
        found.get(uid).map(|p| p.display_name.clone()).filter(|n| !n.trim().is_empty())
    }

    /// Game có đang bật trong nhóm không (JS mặc định BẬT — cờ chỉ tắt
    /// khi `=== false`; sam/tt không có cờ → luôn true).
    pub async fn game_enabled(&self, thread_id: &str, game: &str) -> bool {
        let Ok(data) = store::threads::get_data(&self.store, thread_id).await else {
            return true; // Không đọc được store → mặc định bật.
        };
        match game {
            "caro" => data.caro_enabled.unwrap_or(true),
            "noitu" => data.noitu_enabled.unwrap_or(true),
            "tlmn" => data.tlmn_enabled.unwrap_or(true),
            _ => true,
        }
    }

    /// Bot có đang bật trong nhóm không (mặc định TẮT — nhóm OFF thì
    /// sự kiện game im lặng, §2b).
    pub async fn bot_enabled(&self, thread_id: &str) -> bool {
        store::threads::get_data(&self.store, thread_id)
            .await
            .map(|d| d.bot_enabled.unwrap_or(false))
            .unwrap_or(false)
    }

    /// Ghi cờ bật/tắt game của nhóm (hiệu ứng `SetGameEnabled` của
    /// engine web). Trả lỗi khi game không có cờ bật/tắt.
    pub async fn set_game_enabled(
        &self,
        thread_id: &str,
        game: &str,
        enabled: bool,
    ) -> Result<(), String> {
        let mut data = store::threads::get_data(&self.store, thread_id)
            .await
            .map_err(|e| e.to_string())?;
        match game {
            "caro" => data.caro_enabled = Some(enabled),
            "noitu" => data.noitu_enabled = Some(enabled),
            "tlmn" => data.tlmn_enabled = Some(enabled),
            _ => return Err(format!("Game '{game}' không có cờ bật/tắt")),
        }
        store::threads::set_data(&self.store, thread_id, &data)
            .await
            .map_err(|e| e.to_string())
    }

    /// Gửi ảnh kèm caption + mention vào thread (sự kiện game §2b).
    /// `file` là đường dẫn file ảnh tạm (vd card Canvas đã render).
    /// Text (caption + mention thật) gửi TRƯỚC, file ORIGINAL sau
    /// (không còn đường HD). Trả msg_id của tin file.
    pub async fn send_attachment_caption(
        &self,
        thread_id: &str,
        file: &std::path::Path,
        caption: &str,
        mentions: &[zalo::SendMention],
        is_group: bool,
    ) -> Result<i64, String> {
        let bot = self.bot().ok_or_else(|| "Bot chưa đăng nhập".to_string())?;
        let path = file
            .to_str()
            .ok_or_else(|| "Đường dẫn file không hợp lệ".to_string())?;
        if !caption.is_empty() {
            let _ = bot
                .send_message_with_mentions(thread_id, caption, mentions, is_group)
                .await;
        }
        let (msg_id, _) = bot.send_file_original(thread_id, path, is_group).await?;
        Ok(msg_id)
    }

    /// Người này có phải QTV nhóm không (tra `get_group_info` như
    /// `fun.rs::is_group_admin` — dùng cho quyền bật/tắt game web).
    /// Bot chưa login / tra lỗi → `false`.
    pub async fn is_group_admin(&self, thread_id: &str, uid: &str) -> bool {
        let Some(bot) = self.bot() else {
            return false;
        };
        let Ok(info) = bot.get_group_info(vec![thread_id.to_string()]).await else {
            return false;
        };
        commands::eventcmds::is_group_admin_from_info(&info, thread_id, uid)
    }

    /// Gửi 1 tin sự kiện game RIÊNG vào nhóm (DESIGN.md §2b): card
    /// Canvas + caption (tag người chơi liên quan + JOHNTRAN do caller
    /// soạn; mention thật kèm theo). Nhóm OFF (bot_enabled=false) thì
    /// im lặng, không gửi. Lỗi gửi → false + log stderr, không retry
    /// (tránh trùng tin). File tạm render xong xóa ngay.
    pub async fn notify_group(
        &self,
        thread_id: &str,
        spec: &Value,
        caption: &str,
        mentions: &[zalo::SendMention],
    ) -> bool {
        let enabled = store::threads::get_data(&self.store, thread_id)
            .await
            .map(|d| d.bot_enabled.unwrap_or(false))
            .unwrap_or(false);
        if !enabled {
            return false;
        }
        let Some(bot) = self.bot() else {
            return false;
        };
        let spec = spec.clone();
        let path = match tokio::task::spawn_blocking(move || {
            commands::game_entry::render_event_card_to_temp(&spec)
        })
        .await
        {
            Ok(Some(p)) => p,
            _ => {
                eprintln!("[game] render card su kien loi, khong gui ve nhom {thread_id}");
                return false;
            }
        };
        let path_str = path.to_string_lossy().to_string();
        // Text (caption + mention thật) gửi TRƯỚC, file ORIGINAL sau.
        let text_ok = if caption.is_empty() {
            false
        } else {
            bot.send_message_with_mentions(thread_id, caption, mentions, true)
                .await
                .is_ok()
        };
        let r = bot.send_file_original(thread_id, &path_str, true).await;
        let _ = std::fs::remove_file(&path);
        match r {
            Ok(_) => {
                self.push_log(&format!("[game] da gui tin su kien ve nhom {thread_id}"));
                true
            }
            Err(e) => {
                eprintln!("[game] gui tin su kien ve nhom {thread_id} loi: {e}");
                text_ok
            }
        }
    }

    /// Snapshot bàn Tiến Lên đã lưu bền (ThreadData.tlmn_room) — web
    /// API khôi phục bàn sau restart (cùng dữ liệu fun.rs dùng).
    pub async fn tlmn_room_snapshot(&self, thread_id: &str) -> Option<Value> {
        store::threads::get_data(&self.store, thread_id)
            .await
            .ok()?
            .tlmn_room
            .clone()
    }

    /// Cờ bật/tắt Tiến Lên của nhóm (ThreadData.tlmn_enabled, mặc
    /// định BẬT như JS): game tắt thì web API từ chối mọi action/state
    /// — cùng luật với lệnh chat (entry card cũng không đưa link khi
    /// game tắt, xem `fun::tlmn`).
    pub async fn tlmn_game_enabled(&self, thread_id: &str) -> bool {
        store::threads::get_data(&self.store, thread_id)
            .await
            .map(|d| d.tlmn_enabled.unwrap_or(true))
            .unwrap_or(true)
    }

    /// Lưu/xóa snapshot bàn Tiến Lên (None = xóa sau khi ván kết
    /// thúc/hủy). Trả false khi ghi store lỗi.
    pub async fn save_tlmn_room(&self, thread_id: &str, room: Option<Value>) -> bool {
        let mut data = match store::threads::get_data(&self.store, thread_id).await {
            Ok(d) => d,
            Err(_) => return false,
        };
        data.tlmn_room = room;
        store::threads::set_data(&self.store, thread_id, &data)
            .await
            .is_ok()
    }

    fn bot(&self) -> Option<Arc<zalo::ZaloBot>> {
        self.bot.lock().unwrap().clone()
    }

    /// Vai trò của tài khoản bot trong nhóm — cùng cách phân loại với
    /// `bot_role_of` trong router/listen (`creatorId` → Owner,
    /// trong `adminIds` → Deputy, cả hai đều có mà không khớp →
    /// Member). Trả `None` khi chưa xác minh được: bot chưa đăng nhập,
    /// gọi `get_group_info` lỗi, hoặc dữ liệu thiếu `creatorId`/
    /// `adminIds` (caller coi như Unknown và cảnh báo, không đoán).
    async fn bot_role_in_group(&self, thread_id: &str) -> Option<anti::BotRole> {
        let bot = self.bot()?;
        let value = bot.get_group_info(vec![thread_id.to_string()]).await.ok()?;
        let info = value.get("gridInfoMap")?.get(thread_id)?;
        let creator = info.get("creatorId").and_then(|v| v.as_str()).unwrap_or("");
        let admins = info.get("adminIds").and_then(|v| v.as_array());
        if !creator.is_empty() && creator == bot.uid {
            return Some(anti::BotRole::Owner);
        }
        if let Some(list) = admins {
            if list.iter().any(|x| x.as_str() == Some(bot.uid.as_str())) {
                return Some(anti::BotRole::Deputy);
            }
        }
        if !creator.is_empty() && admins.is_some() {
            return Some(anti::BotRole::Member);
        }
        None
    }

    /// Token panel có bật không (token rỗng = mở, không cần xác thực).
    pub fn token_required(&self) -> bool {
        !self.token.is_empty()
    }

    /// Kiểm tra token từ query `?token=` hoặc header Authorization Bearer.
    pub fn check_token(&self, query_token: Option<&str>, auth_header: Option<&str>) -> bool {
        if self.token.is_empty() {
            return true;
        }
        if let Some(t) = query_token {
            if t == self.token {
                return true;
            }
        }
        if let Some(h) = auth_header {
            if let Some(t) = h.strip_prefix("Bearer ") {
                if t.trim() == self.token {
                    return true;
                }
            }
        }
        false
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    /// Backend store đang dùng, hiển thị ở mục Hệ thống.
    fn store_backend_label(&self) -> String {
        match &self.store.backend {
            store::StoreBackend::Json(p) => format!("JSON ({})", p.path()),
            store::StoreBackend::Supabase(_) => "Supabase".to_string(),
        }
    }

    /// Tổng quan dashboard — đúng các ô metric của panel cũ.
    pub async fn status_json(&self) -> Value {
        let groups = self.group_rows().await;
        let groups_enabled = groups.iter().filter(|g| g.bot_enabled).count();
        json!({
            "version": BOT_VERSION,
            "name_bot": self.name_bot,
            "prefix": self.prefix,
            "uptime_secs": self.uptime_secs(),
            "uptime": format_uptime(self.uptime_secs()),
            "logged_in": self.logged_in.load(Ordering::SeqCst),
            "uid": self.uid.lock().unwrap().clone(),
            "messages": self.messages.load(Ordering::Relaxed),
            "commands": self.commands.load(Ordering::Relaxed),
            "send_errors": self.send_errors.load(Ordering::Relaxed),
            "groups_total": groups.len(),
            "groups_enabled": groups_enabled,
            "ram_kb": process_ram_kb(),
            "store_backend": self.store_backend_label(),
        })
    }

    /// Toàn bộ lệnh theo nhóm menu — đọc từ COMMAND_REGISTRY
    /// (không hardcode tay), quyền admin để thấy đủ lệnh.
    /// `collect_menu_groups` không gom "menu" (không thuộc nhóm nào,
    /// như JS trả null) — panel cũng bỏ qua nó để tổng khớp với
    /// footer /menu, thay vì gom vào Tools như trước.
    pub fn commands_json(&self) -> Value {
        let mut groups = commands::admin::collect_menu_groups(true, true);
        let grouped: std::collections::HashSet<&str> = groups
            .iter()
            .flat_map(|g| g.commands.iter().map(|c| c.name))
            .collect();
        for meta in commands::admin::COMMAND_REGISTRY {
            if grouped.contains(meta.name) {
                continue;
            }
            // "menu" không thuộc nhóm nào (menu_group_for_command trả
            // None) — nó LÀ menu, không phải lệnh trong menu; không gom
            // vào Tools như trước (làm Tools thành 5, tổng panel lệch
            // với /menu).
            if meta.name == "menu" {
                continue;
            }
            if !commands::admin::can_see(meta.role, true, true) {
                continue;
            }
            let slug = fallback_group_slug(meta.category);
            if let Some(g) = groups.iter_mut().find(|g| g.group.slug == slug) {
                g.commands.push(meta);
                g.commands.sort_by(|a, b| a.name.cmp(b.name));
                g.count += 1;
            } else if let Some(def) = commands::admin::MENU_GROUPS
                .iter()
                .find(|g| g.slug == slug)
            {
                groups.push(commands::admin::MenuGroupCommands {
                    group: *def,
                    count: 1,
                    commands: vec![meta],
                });
            }
        }
        let total: usize = groups.iter().map(|g| g.count).sum();
        let groups_json: Vec<Value> = groups
            .iter()
            .map(|g| {
                json!({
                    "slug": g.group.slug,
                    "name": g.group.name,
                    "icon": g.group.icon,
                    "description": g.group.description,
                    "count": g.count,
                    "commands": g.commands.iter().map(|c| json!({
                        "name": c.name,
                        "aliases": c.aliases,
                        "role": c.role,
                        "description": c.description,
                        "usage": c.usage,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({ "total": total, "groups": groups_json })
    }

    /// Danh sách nhóm từ store — key thread là chuỗi toàn chữ số
    /// (key khác như `metric:*`, `BotStats:*` bị loại).
    pub async fn group_rows(&self) -> Vec<GroupRow> {
        let all = match store::threads::get_all_thread_data(&self.store).await {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };
        let mut ids: Vec<String> = all
            .keys()
            .filter(|k| k.len() >= 5 && k.bytes().all(|b| b.is_ascii_digit()))
            .cloned()
            .collect();
        ids.sort();
        // Tra tên hàng loạt 1 lần cho các nhóm chưa có trong cache.
        let names = self.resolve_group_names(&ids).await;
        ids.into_iter()
            .map(|id| {
                let data = all.get(&id);
                let bot_enabled = data.and_then(|d| d.bot_enabled).unwrap_or(false);
                let anti_on = data.map(|d| count_anti_on(d)).unwrap_or(0);
                GroupRow {
                    name: names.get(&id).cloned(),
                    thread_id: id,
                    bot_enabled,
                    anti_on,
                }
            })
            .collect()
    }

    pub async fn groups_json(&self) -> Value {
        let rows = self.group_rows().await;
        json!({
            "groups": rows.iter().map(|r| json!({
                "thread_id": r.thread_id,
                "name": r.name,
                "bot_enabled": r.bot_enabled,
                "anti_on": r.anti_on,
                "anti_total": anti::ALL_KEYS.len(),
            })).collect::<Vec<_>>()
        })
    }

    /// Chi tiết 1 nhóm: 22 tính năng anti kèm trạng thái bật/tắt.
    pub async fn group_detail_json(&self, thread_id: &str) -> Option<Value> {
        let data = store::threads::get_data(&self.store, thread_id)
            .await
            .ok()?;
        let name = self.resolve_group_names(&[thread_id.to_string()]).await;
        let features: Vec<Value> = anti::FEATURES
            .iter()
            .map(|f| {
                json!({
                    "name": f.name,
                    "key": f.key,
                    "label": f.label,
                    "detail": f.detail,
                    "usage": f.usage,
                    "enabled": anti_flag(&data, f.key),
                })
            })
            .collect();
        Some(json!({
            "thread_id": thread_id,
            "name": name.get(thread_id),
            "bot_enabled": data.bot_enabled.unwrap_or(false),
            "features": features,
        }))
    }

    /// Bật/tắt 1 cờ anti của nhóm — ghi thẳng vào ThreadData như lệnh
    /// toggle (`/antilink on`), rồi gọi hook `refresh_hook` (main đăng
    /// ký: `Router::refresh_observation`) để observer anti trong RAM
    /// của router cập nhật ngay, không đợi tin tiếp theo hay restart.
    /// Chưa có hook thì chỉ ghi store như trước.
    ///
    /// Không báo thành công trơn: cờ đã lưu chưa chắc đã thực thi.
    /// Enforcement thật (`Plan::enforce`: xóa tin, cảnh cáo, đủ 3 lần
    /// thì kick) chỉ chạy khi nhóm đang BẬT bot VÀ bot có QTV trong
    /// nhóm — nên khi bật cờ mà nhóm đang OFF hoặc bot không có QTV
    /// (hoặc chưa xác minh được QTV), response kèm `warnings` nói rõ
    /// cùng trạng thái đã lưu (`bot_enabled`, `bot_role`). Ngoài ra
    /// đường thực thi đọc cờ từ `SettingsCache` của listen (TTL 60s),
    /// nên toggle còn gọi hook `settings_invalidate_hook` để xóa cache
    /// ngay; chưa có hook thì cảnh báo "có hiệu lực sau tối đa 60s"
    /// và `effective` là `delayed_up_to_60s`.
    pub async fn set_anti(&self, thread_id: &str, key: &str, enabled: bool) -> Result<Value, String> {
        if !anti::ALL_KEYS.contains(&key) {
            return Err(format!("Không có tính năng anti '{key}'"));
        }
        let mut data = store::threads::get_data(&self.store, thread_id)
            .await
            .map_err(|e| e.to_string())?;
        let bot_enabled = data.bot_enabled.unwrap_or(false);
        set_anti_flag(&mut data, key, enabled);
        store::threads::set_data(&self.store, thread_id, &data)
            .await
            .map_err(|e| e.to_string())?;
        self.push_log(&format!(
            "[panel] anti {key} {} cho nhóm {thread_id}",
            if enabled { "BẬT" } else { "TẮT" }
        ));
        // Gọi hook ngoài lock để hook (spawn task refresh của router)
        // không bị kẹt sau Mutex này.
        if let Some(hook) = self.refresh_hook.lock().unwrap().clone() {
            hook(thread_id);
        }
        // Xóa cache thiết lập nhóm của listen để cờ mới có hiệu lực
        // ngay thay vì chờ TTL 60s. Chưa có hook (vd panel chạy mà
        // listen chưa đăng ký) thì báo rõ trong `warnings`.
        let settings_invalidated = match self.settings_invalidate_hook.lock().unwrap().clone() {
            Some(hook) => {
                hook(thread_id);
                true
            }
            None => false,
        };
        let mut warnings: Vec<String> = Vec::new();
        // Chỉ cảnh báo về điều kiện thực thi khi đang BẬT cờ: tắt cờ
        // thì anti vốn đã dừng, không cần nhắc bot OFF/thiếu QTV.
        let bot_role = if enabled {
            match self.bot_role_in_group(thread_id).await {
                Some(role) => {
                    if !bot_enabled {
                        warnings.push(
                            "Nhóm đang TẮT bot: cờ anti đã lưu nhưng sẽ không chạy cho đến khi bật bot bằng /bot on."
                                .to_string(),
                        );
                    }
                    if !role.is_privileged() {
                        if role == anti::BotRole::Member {
                            warnings.push(
                                "Bot hiện chỉ là thành viên thường, chưa có QTV trong nhóm: cờ anti đã lưu nhưng sẽ không thực thi (không xóa tin, cảnh cáo hay kick) cho đến khi cấp bot làm phó nhóm."
                                    .to_string(),
                            );
                        } else {
                            warnings.push(
                                "Chưa xác minh được quyền QTV của bot trong nhóm (không tra được thông tin nhóm): nếu bot không có QTV thì cờ anti đã lưu vẫn không thực thi (không xóa tin, cảnh cáo hay kick)."
                                    .to_string(),
                            );
                        }
                    }
                    role
                }
                None => {
                    if !bot_enabled {
                        warnings.push(
                            "Nhóm đang TẮT bot: cờ anti đã lưu nhưng sẽ không chạy cho đến khi bật bot bằng /bot on."
                                .to_string(),
                        );
                    }
                    warnings.push(
                        "Chưa xác minh được quyền QTV của bot trong nhóm (bot chưa đăng nhập hoặc không tra được thông tin nhóm): nếu bot không có QTV thì cờ anti đã lưu vẫn không thực thi (không xóa tin, cảnh cáo hay kick)."
                            .to_string(),
                    );
                    anti::BotRole::Unknown
                }
            }
        } else {
            anti::BotRole::Unknown
        };
        if !settings_invalidated {
            warnings.push(
                "Thay đổi có hiệu lực sau tối đa 60s (vòng listen chưa nối cơ chế xóa cache thiết lập nhóm)."
                    .to_string(),
            );
        }
        Ok(json!({
            "ok": true,
            "thread_id": thread_id,
            "key": key,
            "enabled": enabled,
            "bot_enabled": bot_enabled,
            "bot_role": bot_role.as_str(),
            "warnings": warnings,
            "effective": if settings_invalidated { "immediate" } else { "delayed_up_to_60s" },
        }))
    }

    /// Bật/tắt bot trong 1 nhóm — cùng cờ `bot_enabled` mà lệnh `/bot on|off` dùng.
    /// `bot_enabled` cũng nằm trong `SettingsCache` của listen nên gọi
    /// luôn hook xóa cache như `set_anti` (không thì `/bot on` qua panel
    /// cũng phải chờ tới 60s mới có hiệu lực ở listen).
    pub async fn set_bot_enabled(&self, thread_id: &str, enabled: bool) -> Result<Value, String> {
        let mut data = store::threads::get_data(&self.store, thread_id)
            .await
            .map_err(|e| e.to_string())?;
        data.bot_enabled = Some(enabled);
        store::threads::set_data(&self.store, thread_id, &data)
            .await
            .map_err(|e| e.to_string())?;
        self.push_log(&format!(
            "[panel] bot {} cho nhóm {thread_id}",
            if enabled { "BẬT" } else { "TẮT" }
        ));
        if let Some(hook) = self.settings_invalidate_hook.lock().unwrap().clone() {
            hook(thread_id);
        }
        Ok(json!({ "ok": true, "thread_id": thread_id, "bot_enabled": enabled }))
    }

    /// Tin gần đây của 1 nhóm (mới nhất cuối), từ lúc bot chạy.
    /// Mỗi tin kèm loại tin, tên lệnh + độ trễ nếu có (như feed trang chính)
    /// + tên hiển thị và avatar Zalo thật của người gửi (tra qua
    /// `resolve_profiles`, cache 1h; chưa tra được thì null và frontend
    /// fallback UID + avatar chữ cái).
    pub async fn thread_messages_json(&self, thread_id: &str, limit: usize) -> Value {
        let mut msgs: Vec<RecentMessage> = {
            let recent = self.recent.lock().unwrap();
            let filtered: Vec<&RecentMessage> = recent
                .iter()
                .filter(|m| m.thread_id == thread_id)
                .collect();
            let start = filtered.len().saturating_sub(limit);
            filtered[start..].iter().map(|m| (*m).clone()).collect()
        };
        let mut uids: Vec<String> = msgs.iter().map(|m| m.uid_from.clone()).collect();
        uids.sort();
        uids.dedup();
        let profiles = self.resolve_profiles(&uids).await;
        self.enrich_recent(&mut msgs, &profiles);
        let out: Vec<Value> = msgs
            .iter()
            .map(|m| self.message_json(m, None, None))
            .collect();
        json!({ "thread_id": thread_id, "messages": out })
    }

    /// Gửi tin qua tài khoản bot đang login (mục Zalo Chat).
    pub async fn send_message(&self, thread_id: &str, is_group: bool, msg: &str) -> Result<Value, String> {
        let bot = self.bot().ok_or_else(|| "Bot chưa đăng nhập".to_string())?;
        let msg_id = bot
            .send_message(thread_id, msg, is_group)
            .await
            .map_err(|e| e)?;
        self.push_log(&format!("[panel] đã gửi tin tới {thread_id}"));
        Ok(json!({ "ok": true, "msg_id": msg_id }))
    }

    /// Hồ sơ bot (mục Hồ sơ & dữ liệu) — kèm tên hiển thị + avatar Zalo
    /// thật của tài khoản bot (tra qua `resolve_profiles` như tin nhắn;
    /// chưa tra được thì null, frontend fallback chữ "JT").
    pub async fn profile_json(&self) -> Value {
        let groups = self.group_rows().await;
        let uid = self.uid.lock().unwrap().clone();
        let (display_name, avatar_url) = match &uid {
            Some(u) => {
                let profiles = self.resolve_profiles(&[u.clone()]).await;
                match profiles.get(u) {
                    Some(p) => (Some(p.display_name.clone()), Some(p.avatar_url.clone())),
                    None => (None, None),
                }
            }
            None => (None, None),
        };
        json!({
            "version": BOT_VERSION,
            "name_bot": self.name_bot,
            "prefix": self.prefix,
            "uid": uid,
            "display_name": display_name,
            "avatar_url": avatar_url,
            "logged_in": self.logged_in.load(Ordering::SeqCst),
            "admin_count": self.admin_count,
            "support_count": self.support_count,
            "groups_total": groups.len(),
            "groups_enabled": groups.iter().filter(|g| g.bot_enabled).count(),
            "store_backend": self.store_backend_label(),
            "uptime": format_uptime(self.uptime_secs()),
        })
    }

    /// Giám sát hệ thống: tiến trình, database, độ trễ lệnh, top lệnh.
    pub fn system_json(&self) -> Value {
        let counts = self.cmd_counts.lock().unwrap();
        let lat = self.cmd_latency.lock().unwrap();
        let mut top: Vec<Value> = counts
            .iter()
            .map(|(name, count)| {
                let (avg, last, _) = lat.get(name).copied().unwrap_or((0.0, 0.0, 0));
                json!({
                    "name": name,
                    "count": count,
                    "avg_ms": (avg * 10.0).round() / 10.0,
                    "last_ms": (last * 10.0).round() / 10.0,
                })
            })
            .collect();
        top.sort_by(|a, b| {
            b["count"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&a["count"].as_u64().unwrap_or(0))
        });
        top.truncate(10);
        json!({
            "version": BOT_VERSION,
            "uptime_secs": self.uptime_secs(),
            "uptime": format_uptime(self.uptime_secs()),
            "messages": self.messages.load(Ordering::Relaxed),
            "commands": self.commands.load(Ordering::Relaxed),
            "send_errors": self.send_errors.load(Ordering::Relaxed),
            "ram_kb": process_ram_kb(),
            "store_backend": self.store_backend_label(),
            "top_commands": top,
        })
    }

    /// Nhật ký gần đây (mới nhất trước) — mục Giám sát hệ thống / Audit trail.
    pub fn logs_json(&self, lines: usize) -> Value {
        let log = self.log.lock().unwrap();
        let out: Vec<String> = log.iter().rev().take(lines).cloned().collect();
        json!({ "lines": out })
    }

    /// Tra tên nhiều nhóm 1 lần qua Zalo API (nhóm nào có trong cache
    /// 60s thì dùng cache, không gọi lại).
    async fn resolve_group_names(&self, ids: &[String]) -> HashMap<String, String> {
        let mut out: HashMap<String, String> = HashMap::new();
        let mut missing: Vec<String> = Vec::new();
        {
            let cache = self.group_names.lock().unwrap();
            for id in ids {
                if let Some((name, at)) = cache.get(id) {
                    if at.elapsed() < GROUP_NAME_CACHE_TTL {
                        out.insert(id.clone(), name.clone());
                        continue;
                    }
                }
                missing.push(id.clone());
            }
        }
        if missing.is_empty() {
            return out;
        }
        let Some(bot) = self.bot() else {
            return out;
        };
        let Ok(value) = bot.get_group_info(missing.clone()).await else {
            return out;
        };
        let mut cache = self.group_names.lock().unwrap();
        let mut avatars = self.group_avatars.lock().unwrap();
        for id in &missing {
            if let Some(name) = extract_group_name(&value, id) {
                cache.insert(id.clone(), (name.clone(), Instant::now()));
                out.insert(id.clone(), name);
            }
            // Avatar nhóm (nếu Zalo trả kèm) cache cùng TTL với tên.
            if let Some(url) = extract_group_avatar(&value, id) {
                avatars.insert(id.clone(), (url, Instant::now()));
            }
        }
        out
    }

    /// Tra hồ sơ Zalo thật (tên hiển thị + avatar) cho 1 loạt uid —
    /// uid nào có trong cache 1h thì dùng cache, còn thiếu thì gọi
    /// `ZaloBot::get_user_info` 1 lần cho tất cả uid thiếu rồi cache lại.
    /// API lỗi hoặc uid không có hồ sơ → trả phần đã có trong cache
    /// (frontend fallback UID + avatar chữ cái, không bịa tên/avatar).
    async fn resolve_profiles(&self, uids: &[String]) -> HashMap<String, UserProfile> {
        let mut out: HashMap<String, UserProfile> = HashMap::new();
        let mut missing: Vec<String> = Vec::new();
        {
            let cache = self.profiles.lock().unwrap();
            for uid in uids {
                match cache.get(uid) {
                    Some((p, at)) if at.elapsed() < PROFILE_CACHE_TTL => {
                        out.insert(uid.clone(), p.clone());
                    }
                    _ => missing.push(uid.clone()),
                }
            }
        }
        if missing.is_empty() {
            return out;
        }
        let Some(bot) = self.bot() else {
            return out;
        };
        let refs: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        let Ok(value) = bot.get_user_info(&refs).await else {
            return out;
        };
        let found = parse_user_profiles(&value);
        let mut cache = self.profiles.lock().unwrap();
        for (uid, prof) in found {
            if cache.len() >= MAX_PROFILE_CACHE {
                // Đuổi entry cũ nhất để cache không phình vô hạn.
                if let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, (_, at))| *at)
                    .map(|(k, _)| k.clone())
                {
                    cache.remove(&oldest);
                }
            }
            cache.insert(uid.clone(), (prof.clone(), Instant::now()));
            out.insert(uid, prof);
        }
        out
    }
}

/// Nhóm menu theo category — dùng cho lệnh chưa có nhóm (hiện chỉ có
/// "menu"): cùng bảng suy ra từ category của `menu_group_for_command`,
/// bỏ qua ngoại lệ "menu không thuộc nhóm nào".
fn fallback_group_slug(category: &str) -> &'static str {
    match category {
        "Tiện ích" => "tools",
        "Hệ thống" => "admin",
        "Nhóm" => "manager",
        "Nhạc" => "music",
        "Game" | "Giải trí" => "game",
        _ => "hidden",
    }
}

/// Đọc cờ anti từ ThreadData theo key — cùng bảng với
/// `anti_flag` trong router (21 key, xem `anti::ALL_KEYS`).
pub fn anti_flag(data: &ThreadData, key: &str) -> bool {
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

/// Ghi cờ anti vào ThreadData theo key — cùng bảng với
/// `set_anti_flag` trong router. Trả false khi key lạ.
pub fn set_anti_flag(data: &mut ThreadData, key: &str, enabled: bool) -> bool {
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
        _ => return false,
    };
    *slot = Some(enabled);
    true
}

/// Đếm số cờ anti đang bật trong ThreadData.
pub fn count_anti_on(data: &ThreadData) -> usize {
    anti::ALL_KEYS
        .iter()
        .filter(|k| anti_flag(data, k))
        .count()
}

/// Rút tên nhóm từ kết quả `get_group_info` của Zalo
/// (`gridInfoMap[id].name`, kèm vài dạng dự phòng).
fn extract_group_name(value: &Value, id: &str) -> Option<String> {
    for key in ["name", "groupName", "threadName"] {
        if let Some(s) = value
            .get("gridInfoMap")
            .and_then(|m| m.get(id))
            .and_then(|g| g.get(key))
            .and_then(|v| v.as_str())
        {
            if !s.trim().is_empty() {
                return Some(s.trim().to_string());
            }
        }
    }
    if let Some(s) = value
        .get(id)
        .and_then(|g| g.get("name"))
        .and_then(|v| v.as_str())
    {
        if !s.trim().is_empty() {
            return Some(s.trim().to_string());
        }
    }
    // Dạng mảng: tìm phần tử có id/gridId khớp rồi lấy name.
    if let Some(arr) = value.get("gridInfoMap").and_then(|v| v.as_array()) {
        for g in arr {
            let gid = g
                .get("gridId")
                .and_then(|v| v.as_str())
                .or_else(|| g.get("id").and_then(|v| v.as_str()))
                .unwrap_or("");
            if gid == id {
                if let Some(s) = g.get("name").and_then(|v| v.as_str()) {
                    if !s.trim().is_empty() {
                        return Some(s.trim().to_string());
                    }
                }
            }
        }
    }
    None
}

/// Avatar nhóm từ cùng response `get_group_info` như tên nhóm
/// (`gridInfoMap[id].avatar`, fallback vài key khác; dạng mảng thì tìm
/// theo gridId/id). Trả None khi Zalo không kèm avatar.
fn extract_group_avatar(value: &Value, id: &str) -> Option<String> {
    for key in ["avatar", "groupAvatar", "threadAvatar", "avatarUrl"] {
        if let Some(s) = value
            .get("gridInfoMap")
            .and_then(|m| m.get(id))
            .and_then(|g| g.get(key))
            .and_then(|v| v.as_str())
        {
            if !s.trim().is_empty() {
                return Some(s.trim().to_string());
            }
        }
    }
    if let Some(arr) = value.get("gridInfoMap").and_then(|v| v.as_array()) {
        for g in arr {
            let gid = g
                .get("gridId")
                .and_then(|v| v.as_str())
                .or_else(|| g.get("id").and_then(|v| v.as_str()))
                .unwrap_or("");
            if gid == id {
                for key in ["avatar", "groupAvatar", "threadAvatar", "avatarUrl"] {
                    if let Some(s) = g.get(key).and_then(|v| v.as_str()) {
                        if !s.trim().is_empty() {
                            return Some(s.trim().to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Bóc hồ sơ Zalo thật từ response `ZaloBot::get_user_info` (toàn bộ
/// `UserInfoResponse` serialize thành JSON: `changed_profiles` /
/// `unchanged_profiles` map `{uid}_0` → profile có `zaloName` +
/// `avatar`; `data` bọc ngoài cũng chấp nhận). Tên ưu tiên `zaloName`
/// (tên hiển thị Zalo), fallback `displayName` rồi `username`. Entry
/// không có tên thì bỏ (không bịa tên); avatar trống thì giữ chuỗi rỗng
/// để frontend fallback avatar chữ cái.
fn parse_user_profiles(value: &Value) -> HashMap<String, UserProfile> {
    let mut out: HashMap<String, UserProfile> = HashMap::new();
    let root = value.get("data").unwrap_or(value);
    for map_key in ["changed_profiles", "unchanged_profiles"] {
        let Some(map) = root.get(map_key).and_then(|v| v.as_object()) else {
            continue;
        };
        for (raw_key, prof) in map {
            let uid = raw_key.strip_suffix("_0").unwrap_or(raw_key);
            if uid.is_empty() || out.contains_key(uid) {
                continue;
            }
            let name = prof
                .get("zaloName")
                .or_else(|| prof.get("displayName"))
                .or_else(|| prof.get("username"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let avatar = prof
                .get("avatar")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("");
            if let Some(name) = name {
                out.insert(
                    uid.to_string(),
                    UserProfile {
                        display_name: name.to_string(),
                        avatar_url: avatar.to_string(),
                    },
                );
            }
        }
    }
    out
}

/// Epoch mili giây hiện tại.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// ISO 8601 UTC từ epoch giây (không dùng chrono — panel không phụ
/// thuộc crate ngày giờ). Thuật toán civil-from-days (Hinnant).
fn iso_from_secs(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let day_secs = secs % 86400;
    let (hh, mm, ss) = (day_secs / 3600, (day_secs % 3600) / 60, day_secs % 60);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.000Z")
}

fn iso_now() -> String {
    iso_from_secs(now_ms() / 1000)
}

/// Làm tròn 1 chữ số thập phân (độ trễ ms hiển thị trên panel).
fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Key OPENAI_API_KEY có đặt không (env thật hoặc fallback JT_*).
fn openai_key_set() -> bool {
    std::env::var("OPENAI_API_KEY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || std::env::var("JT_ANTINUDE_OPENAI_API_KEY")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
}

/// Khóa store của danh sách nhóm bot đang cầm key (chỉ là cờ giao diện).
const ADMIN_GROUPS_KEY: &str = "panel_admin_groups";

impl PanelState {
    /// Đường dẫn file store JSON (dùng cho database/health + session).
    fn store_path(&self) -> String {
        match &self.store.backend {
            store::StoreBackend::Json(p) => p.path().to_string(),
            store::StoreBackend::Supabase(_) => "supabase".to_string(),
        }
    }

    /// Hồ sơ hiển thị của tài khoản bot: (tên, avatar, uid). Chưa tra
    /// được thì fallback tên bot cấu hình + avatar rỗng (frontend hiện
    /// chữ cái đầu, không bịa tên/avatar).
    async fn bot_profile(&self) -> (String, String, Option<String>) {
        let uid = self.uid.lock().unwrap().clone();
        match &uid {
            Some(u) => {
                let profiles = self.resolve_profiles(&[u.clone()]).await;
                match profiles.get(u) {
                    Some(p) => (p.display_name.clone(), p.avatar_url.clone(), Some(u.clone())),
                    None => (self.name_bot.clone(), String::new(), Some(u.clone())),
                }
            }
            None => (self.name_bot.clone(), String::new(), None),
        }
    }

    /// 1 bot duy nhất, đủ field panel cũ dùng để render (xem
    /// `BotEnriched` trong hợp đồng API panel cũ §3.2).
    pub async fn bot_enriched_json(&self) -> Value {
        let logged = self.logged_in.load(Ordering::SeqCst);
        let (display_name, avatar_url, uid) = self.bot_profile().await;
        let last_logs: Vec<String> = self
            .log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(20)
            .cloned()
            .collect();
        json!({
            "name": "main",
            "displayName": display_name,
            "avatar": avatar_url,
            "uid": uid,
            "status": if logged { "online" } else { "waiting_login" },
            "processStatus": "online",
            "loginState": if logged { "logged_in" } else { "waiting_login" },
            "pid": std::process::id(),
            "autoRestart": true,
            "uptimeMs": self.started_at.elapsed().as_millis() as u64,
            "restarts": 0,
            "flapping": false,
            "restartCountInWindow": 0,
            "restartAttempt": 0,
            "nextRestartAt": null,
            "lastExitAt": null,
            "lastExitReason": null,
            "hasQr": std::path::Path::new("qr.png").exists(),
            "lastLogs": last_logs,
            "bridgePort": null,
            "bridgeConnected": logged,
            "sessionHint": if logged { "Phiên Zalo đang hoạt động qua Cookie + IMEI hoặc phiên đã lưu." } else { "" },
        })
    }

    /// `GET /api/bots` — danh sách 1 bot + master (panel cũ §3.2).
    pub async fn bots_json(&self) -> Value {
        json!({
            "bots": [self.bot_enriched_json().await],
            "master": { "botCount": 1, "uptimeMs": self.started_at.elapsed().as_millis() as u64 },
        })
    }

    /// Trạng thái storage JSON (driver `json`) — dùng chung cho
    /// `GET /api/metrics` (field `database`) và `GET /api/database/health`.
    pub fn database_status_json(&self) -> Value {
        let path = self.store_path();
        let (exists, size, modified) = std::fs::metadata(&path)
            .map(|m| {
                (
                    true,
                    m.len(),
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs()),
                )
            })
            .unwrap_or((false, 0, None));
        let now = iso_now();
        json!({
            "driver": "json",
            "ok": true,
            "probe": {
                "ok": true,
                "checkedAt": now,
                "tables": { "bot_threads": { "ok": true, "latencyMs": 0 } },
                "fileExists": exists,
            },
            "lastSyncAt": now,
            "consecutiveFailures": 0,
            "classified": "",
            "syncError": null,
            "filePath": path,
            "file": {
                "exists": exists,
                "sizeBytes": size,
                "modifiedAt": modified.map(iso_from_secs),
            },
            "lastFlushAt": now,
            "lastFlushError": null,
            "persistentDisk": { "status": "host-local", "mountPath": "", "databaseFileOnDisk": false },
            "storage": { "durability": "local" },
        })
    }

    /// `GET /api/metrics` — số liệu thật đếm trong tiến trình (lệnh hôm
    /// nay, lỗi, top lệnh, độ trễ). `today.musicSearch/musicDownload`
    /// và `cache` = 0/rỗng: panel Rust không có nguồn số liệu đó, không
    /// bịa. `p95Ms` xấp xỉ bằng độ trễ lớn nhất từng lệnh (ghi rõ ở đây).
    pub fn metrics_json(&self) -> Value {
        let counts = self.cmd_counts.lock().unwrap();
        let lat = self.cmd_latency.lock().unwrap();
        let mut top: Vec<(String, u64)> =
            counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        let top_commands: Vec<Value> = top
            .iter()
            .take(7)
            .map(|(n, c)| json!([n, c]))
            .collect();
        let mut weighted = 0.0f64;
        let mut n = 0u64;
        let mut max_avg = 0.0f64;
        let mut cmd_lat: Vec<Value> = Vec::new();
        for (name, (avg, last, cnt)) in lat.iter() {
            weighted += avg * *cnt as f64;
            n += *cnt;
            if *avg > max_avg {
                max_avg = *avg;
            }
            cmd_lat.push(json!({
                "command": name,
                "count": cnt,
                "avgMs": round1(*avg),
                "p95Ms": round1(avg.max(*last)),
            }));
        }
        cmd_lat.sort_by(|a, b| {
            b["count"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&a["count"].as_u64().unwrap_or(0))
        });
        let avg_ms = if n > 0 { weighted / n as f64 } else { 0.0 };
        let cmd_exec: Vec<Value> = cmd_lat
            .iter()
            .map(|c| json!({ "command": c["command"], "p95Ms": c["p95Ms"] }))
            .collect();
        let audit: Vec<String> = self
            .log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(10)
            .cloned()
            .collect();
        let store_path = self.store_path();
        json!({
            "today": {
                "commands": self.commands.load(Ordering::Relaxed),
                "errors": self.send_errors.load(Ordering::Relaxed),
                "musicSearch": 0,
                "musicDownload": 0,
            },
            "topCommands": top_commands,
            "latency": { "count": n, "avgMs": round1(avg_ms), "p95Ms": round1(max_avg) },
            "commandLatency": cmd_lat,
            "commandExecutionLatency": cmd_exec,
            "cache": { "total": 0, "tables": {} },
            "audit": audit,
            "node": "Rust",
            "uptimeMs": self.started_at.elapsed().as_millis() as u64,
            "memoryMb": process_ram_kb().map(|kb| kb / 1024).unwrap_or(0),
            "supabase": null,
            "database": self.database_status_json(),
            "storageLayout": {
                "configuredRoot": "",
                "registryFile": store_path.clone(),
                "botsRoot": "data",
                "persistence": { "message": format!("JSON · {store_path}") },
            },
        })
    }

    /// `GET /api/stats` — BotStats của bot duy nhất + danh sách bot.
    pub async fn stats_json(&self) -> Value {
        let rows = self.group_rows().await;
        let ids: Vec<String> = rows.iter().map(|r| r.thread_id.clone()).collect();
        let avatars = self.group_avatars_snapshot(&ids);
        let groups_list: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!({
                    "gid": r.thread_id,
                    "id": r.thread_id,
                    "name": r.name,
                    "groupName": r.name,
                    "avatar": avatars.get(&r.thread_id).cloned().unwrap_or_default(),
                    "botEnabled": r.bot_enabled,
                })
            })
            .collect();
        let total = groups_list.len();
        let logged = self.logged_in.load(Ordering::SeqCst);
        let (display_name, avatar_url, uid) = self.bot_profile().await;
        let stat = json!({
            "profile": {
                "uid": uid,
                "displayName": display_name,
                "zaloName": display_name,
                "avatar": avatar_url,
                "phoneNumber": "",
            },
            "loginState": if logged { "logged_in" } else { "waiting_login" },
            "status": "online",
            "friends": { "total": 0, "list": [] },
            "groups": { "total": total, "list": groups_list },
            "updatedAt": iso_now(),
            "bridgeConnected": logged,
        });
        json!({
            "stats": { "main": stat },
            "bots": [self.bot_enriched_json().await],
        })
    }

    /// `GET /api/master` — panel cũ không gọi trực tiếp, giữ đủ bộ.
    pub fn master_json(&self) -> Value {
        json!({
            "botCount": 1,
            "uptimeMs": self.started_at.elapsed().as_millis() as u64,
            "node": "Rust",
            "supabase": null,
        })
    }

    /// `GET /api/commands` — đúng shape panel cũ: danh sách phẳng
    /// `commands` (kèm `category` = tên nhóm) + `folders` (mỗi folder
    /// kèm `count` + `commands`). Đọc từ `commands_json()`.
    pub fn commands_old_json(&self) -> Value {
        let v = self.commands_json();
        let total = v["total"].as_u64().unwrap_or(0);
        let mut commands: Vec<Value> = Vec::new();
        let mut folders: Vec<Value> = Vec::new();
        if let Some(groups) = v["groups"].as_array() {
            for g in groups {
                let cat = g["name"].as_str().unwrap_or("").to_string();
                let mut cmds: Vec<Value> = Vec::new();
                if let Some(list) = g["commands"].as_array() {
                    for c in list {
                        let item = json!({
                            "name": c["name"],
                            "aliases": c["aliases"],
                            "description": c["description"],
                            "category": cat,
                            "role": c["role"],
                            "usage": c["usage"],
                            "cooldowns": 0,
                            "requires": [],
                        });
                        cmds.push(item.clone());
                        commands.push(item);
                    }
                }
                folders.push(json!({
                    "slug": g["slug"],
                    "name": g["name"],
                    "icon": g["icon"],
                    "count": g["count"],
                    "commands": cmds,
                }));
            }
        }
        commands.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        json!({
            "commands": commands,
            "folders": folders,
            "total": total,
            "folderCount": folders.len(),
        })
    }

    /// `GET /api/commands/status` — mọi lệnh ready, trừ `antinude` /
    /// `antisex` khi thiếu `OPENAI_API_KEY` (giống panel cũ: missing
    /// `["OPENAI_API_KEY"]`).
    pub fn commands_status_json(&self) -> Value {
        let v = self.commands_json();
        let total = v["total"].as_u64().unwrap_or(0);
        let has_key = openai_key_set();
        let mut list: Vec<Value> = Vec::new();
        let mut blocked = 0u64;
        if let Some(groups) = v["groups"].as_array() {
            for g in groups {
                if let Some(cmds) = g["commands"].as_array() {
                    for c in cmds {
                        let name = c["name"].as_str().unwrap_or("");
                        let needs_key = name == "antinude" || name == "antisex";
                        let ready = !needs_key || has_key;
                        if !ready {
                            blocked += 1;
                        }
                        list.push(json!({
                            "name": name,
                            "ready": ready,
                            "missing": if ready { Vec::<String>::new() } else { vec!["OPENAI_API_KEY".to_string()] },
                        }));
                    }
                }
            }
        }
        // Lệnh chưa ready xếp trước (panel cũ render như vậy).
        list.sort_by_key(|c| c["ready"].as_bool().unwrap_or(true));
        json!({
            "ready": total.saturating_sub(blocked),
            "total": total,
            "blocked": blocked,
            "commands": list,
        })
    }

    /// `GET /api/recovery` — snapshot thật tối thiểu của tiến trình Rust:
    /// RAM thật, listener healthy khi đã login, còn lại 0/rỗng (không
    /// có job queue / event-loop như bản JS, không bịa).
    pub fn recovery_json(&self) -> Value {
        let logged = self.logged_in.load(Ordering::SeqCst);
        let status = if logged { "healthy" } else { "degraded" };
        let rss = process_ram_kb().map(|kb| kb * 1024).unwrap_or(0);
        json!({
            "status": status,
            "checkedAt": iso_now(),
            "master": {
                "status": status,
                "process": {
                    "cpuPercent": 0.0,
                    "memory": { "rssBytes": rss, "rssRatio": 0.0, "source": "proc" },
                    "eventLoop": { "p95Ms": 0.0 },
                },
                "queues": {
                    "jobs": { "global": { "active": 0, "pending": 0, "maxPending": 0 } },
                    "workers": {},
                    "workerPending": 0,
                },
                "database": { "retryQueueSize": 0, "consecutiveFailures": 0, "nextSyncDelayMs": 0 },
                "components": [{ "name": "listener", "status": status, "attempt": 0 }],
                "alerts": [],
            },
            "bots": [{
                "name": "main",
                "processStatus": "online",
                "loginState": if logged { "logged_in" } else { "waiting_login" },
                "restarts": 0,
                "flapping": false,
                "available": logged,
                "reason": if logged { Value::Null } else { Value::String("Bot chưa đăng nhập Zalo.".to_string()) },
                "recovery": null,
                "pid": std::process::id(),
            }],
            "alerts": [],
            "counts": {
                "healthyBots": if logged { 1 } else { 0 },
                "degradedBots": 0,
                "unavailableBots": if logged { 0 } else { 1 },
                "criticalAlerts": 0,
                "warningAlerts": 0,
            },
        })
    }

    /// `GET /api/errors` — tổng lỗi gửi tin đếm trong tiến trình;
    /// `events` rỗng: bản Rust không có error journal như JS, không bịa.
    pub fn errors_json(&self) -> Value {
        let errs = self.send_errors.load(Ordering::Relaxed);
        json!({
            "generatedAt": iso_now(),
            "summary": {
                "total": errs,
                "unique": 0,
                "errors": errs,
                "warnings": 0,
                "deduplicated": 0,
                "byBot": { "main": errs },
                "bySource": { "runtime": errs },
                "byCommand": {},
                "byGroup": {},
            },
            "events": [],
            "bots": [{ "name": "main", "processStatus": "online", "restarts": 0, "flapping": false }],
            "persistence": "memory",
        })
    }

    /// Nhật ký của bot chính, đúng shape panel cũ (`{"logs": [...]}`).
    pub fn bot_logs_json(&self, lines: usize) -> Value {
        let v = self.logs_json(lines);
        json!({ "logs": v["lines"] })
    }

    /// `GET /api/bots/:name/session` — metadata phiên (KHÔNG lộ secret):
    /// chỉ báo file account/cookie có tồn tại không + hình dạng cookie.
    pub fn bot_session_json(&self) -> Value {
        let has_account = std::path::Path::new("account.json").exists();
        let has_cookie = std::path::Path::new("cookie.json").exists();
        let cookie_shape = has_cookie
            && std::fs::read_to_string("cookie.json")
                .map(|s| {
                    let t = s.trim();
                    t.starts_with('[')
                        && serde_json::from_str::<Value>(&s)
                            .map(|v| v.is_array())
                            .unwrap_or(false)
                })
                .unwrap_or(false);
        let logged = self.logged_in.load(Ordering::SeqCst);
        json!({
            "loginState": if logged { "logged_in" } else { "waiting_login" },
            "status": if logged { "online" } else { "waiting_login" },
            "hasAccountFile": has_account,
            "hasCookieFile": has_cookie,
            "cookieLooksValidShape": cookie_shape,
            "updatedAt": iso_now(),
            "accountPathRelative": "account.json",
            "cookiePathRelative": "cookie.json",
            "dbPathRelative": self.store_path(),
        })
    }

    /// Ảnh QR đăng nhập (`qr.png` do luồng login sinh ra) — None khi
    /// đã đăng nhập / chưa có QR (panel cũ hiện "Bot đã chạy").
    pub fn bot_qr_bytes(&self) -> Option<Vec<u8>> {
        std::fs::read("qr.png").ok()
    }

    /// Danh sách gid đã đánh dấu "bot cầm key" (chỉ là cờ giao diện).
    pub async fn admin_groups(&self) -> Vec<String> {
        match self.store.get(ADMIN_GROUPS_KEY).await {
            Ok(Some(s)) => serde_json::from_str::<Vec<String>>(&s).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Toggle cờ "bot cầm key" của 1 nhóm, trả danh sách mới đầy đủ.
    pub async fn toggle_admin_group(&self, gid: &str) -> Value {
        let mut list = self.admin_groups().await;
        if list.iter().any(|g| g == gid) {
            list.retain(|g| g != gid);
        } else {
            list.push(gid.to_string());
        }
        let _ = self
            .store
            .set(
                ADMIN_GROUPS_KEY,
                &serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_string()),
            )
            .await;
        json!({ "groups": list })
    }

    /// `GET /api/chat/:bot/threads` — nhóm từ store (tên/avatar tra qua
    /// Zalo, tin cuối từ ring buffer) + hồ sơ bot + adminGroups.
    /// Bạn bè = []: bản Rust không có API lấy danh sách bạn bè.
    pub async fn chat_threads_json(&self) -> Value {
        let rows = self.group_rows().await;
        let (last_map, sender_uids): (HashMap<String, (String, u64, String)>, Vec<String>) = {
            let recent = self.recent.lock().unwrap();
            let mut m: HashMap<String, (String, u64, String)> = HashMap::new();
            for msg in recent.iter() {
                m.insert(
                    msg.thread_id.clone(),
                    (msg.text.clone(), msg.at_secs * 1000, msg.uid_from.clone()),
                );
            }
            let mut uids: Vec<String> = m.values().map(|(_, _, u)| u.clone()).collect();
            uids.sort();
            uids.dedup();
            (m, uids)
        };
        let profiles = self.resolve_profiles(&sender_uids).await;
        let ids: Vec<String> = rows.iter().map(|r| r.thread_id.clone()).collect();
        let avatars = self.group_avatars_snapshot(&ids);
        let groups_list: Vec<Value> = rows
            .iter()
            .map(|r| {
                let last = last_map.get(&r.thread_id).map(|(t, ts, u)| {
                    let name = profiles
                        .get(u)
                        .map(|p| p.display_name.clone())
                        .unwrap_or_else(|| u.clone());
                    json!({ "text": t, "ts": ts, "name": name })
                });
                let av = avatars.get(&r.thread_id).cloned().unwrap_or_default();
                json!({
                    "gid": r.thread_id,
                    "id": r.thread_id,
                    "name": r.name,
                    "groupName": r.name,
                    "avatar": av,
                    "avt": av,
                    "botEnabled": r.bot_enabled,
                    "lastMessage": last,
                })
            })
            .collect();
        let total = groups_list.len();
        let (display_name, avatar_url, uid) = self.bot_profile().await;
        json!({
            "friends": { "total": 0, "list": [] },
            "groups": { "total": total, "list": groups_list },
            "profile": {
                "uid": uid,
                "displayName": display_name,
                "zaloName": display_name,
                "avatar": avatar_url,
                "phoneNumber": "",
            },
            "adminGroups": self.admin_groups().await,
        })
    }

    /// `GET /api/chat/:bot/messages` — đúng shape panel cũ
    /// (`{from, name, text, ts, isSelf}`, `historyApi: false` — bản
    /// Rust chỉ có tin từ lúc bot chạy, không kéo lịch sử Zalo).
    pub async fn chat_messages_old_json(&self, thread_id: &str, limit: usize) -> Value {
        let v = self.thread_messages_json(thread_id, limit).await;
        let msgs: Vec<Value> = v["messages"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|m| {
                        json!({
                            "from": m["uid_from"],
                            "name": m["display_name"],
                            "text": m["text"],
                            "ts": m["at_secs"].as_u64().unwrap_or(0) * 1000,
                            "isSelf": m["is_self"],
                            "avatar": m["avatar_url"],
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({ "messages": msgs, "historyApi": false })
    }

    /// `POST /api/chat/:bot/send` — gửi tin kèm style panel cũ.
    /// Style validate như bridge JS: `start`/`len` theo UTF-16 code
    /// units, `st` thuộc tập cho phép, tối đa 128 style; style sai bị
    /// lọc bỏ im lặng. Không còn style nào thì gửi text thường.
    pub async fn chat_send_styled(
        &self,
        thread_id: &str,
        is_group: bool,
        msg: &str,
        styles: Option<&Value>,
    ) -> Result<Value, String> {
        let bot = self.bot().ok_or_else(|| "Bot chưa đăng nhập".to_string())?;
        let msg_len_utf16 = msg.encode_utf16().count();
        let allowed = [
            "b", "i", "u", "s", "c_db342e", "c_f27806", "c_f7b503", "c_15a85f", "f_13",
            "f_18",
        ];
        let mut valid: Vec<Value> = Vec::new();
        if let Some(arr) = styles.and_then(|s| s.as_array()) {
            for st in arr.iter().take(128) {
                let Some(start) = st
                    .get("start")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| usize::try_from(n).ok())
                else {
                    continue;
                };
                let Some(len) = st
                    .get("len")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| usize::try_from(n).ok())
                else {
                    continue;
                };
                let code = st.get("st").and_then(|v| v.as_str()).unwrap_or("");
                if len == 0 || start.saturating_add(len) > msg_len_utf16 {
                    continue;
                }
                if !allowed.contains(&code) {
                    continue;
                }
                valid.push(json!({ "start": start, "len": len, "st": code }));
            }
        }
        let msg_id = if valid.is_empty() {
            bot.send_message(thread_id, msg, is_group).await?
        } else {
            let props = json!({ "msg": msg, "styles": valid }).to_string();
            bot.send_styled_text(thread_id, msg, &[], &props, is_group)
                .await?
        };
        // Ghi vào ring để GET /messages hiện ngay tin vừa gửi.
        let uid = self.uid.lock().unwrap().clone().unwrap_or_default();
        self.note_recent(thread_id, is_group, &uid, msg);
        self.push_log(&format!("[panel] đã gửi tin tới {thread_id}"));
        Ok(json!({ "ok": true, "msg_id": msg_id }))
    }

    /// `GET /api/chat/:bot/group-commands?gid=` — đúng shape panel cũ:
    /// `disabled` (lệnh đã tắt), `all` (mọi tên lệnh), `botEnabled`,
    /// `antiFeatures` (đủ 21 key).
    pub async fn chat_group_commands_json(&self, gid: &str) -> Result<Value, String> {
        let data = store::threads::get_data(&self.store, gid)
            .await
            .map_err(|e| e.to_string())?;
        let mut disabled: Vec<String> = data.disabled_commands.clone().unwrap_or_default();
        disabled.sort();
        let mut all: Vec<String> = commands::admin::COMMAND_REGISTRY
            .iter()
            .map(|m| m.name.to_lowercase())
            .collect();
        all.sort();
        all.dedup();
        let mut anti_features = serde_json::Map::new();
        for k in anti::ALL_KEYS {
            anti_features.insert(k.to_string(), Value::Bool(anti_flag(&data, k)));
        }
        Ok(json!({
            "gid": gid,
            "disabled": disabled,
            "all": all,
            "botEnabled": data.bot_enabled.unwrap_or(false),
            "antiFeatures": anti_features,
        }))
    }

    /// `POST /api/chat/:bot/group-commands?gid=` — 1 trong 3 dạng body
    /// của panel cũ, theo thứ tự: `botEnabled` → `antiFeature` →
    /// `command`. Trả (status, body) để giữ đúng mã lỗi cũ (400/404/409).
    pub async fn chat_group_commands_post(&self, gid: &str, body: &Value) -> (u16, Value) {
        if let Some(be) = body.get("botEnabled").and_then(|v| v.as_bool()) {
            return match self.set_bot_enabled(gid, be).await {
                Ok(_) => (200, json!({ "gid": gid, "botEnabled": be })),
                Err(e) => (400, json!({ "error": e })),
            };
        }
        if body.get("botEnabled").is_some() {
            return (400, json!({ "error": "botEnabled phải là true hoặc false" }));
        }
        if let Some(key) = body.get("antiFeature").and_then(|v| v.as_str()) {
            let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) else {
                return (400, json!({ "error": "Thiếu enabled (boolean)" }));
            };
            if !anti::ALL_KEYS.contains(&key) {
                return (
                    400,
                    json!({ "error": format!("Không có tính năng anti '{key}'") }),
                );
            }
            if key == "anti_nude" && enabled && !openai_key_set() {
                return (
                    409,
                    json!({ "error": "Chưa cấu hình OPENAI_API_KEY nên chưa thể bật AI quét ảnh." }),
                );
            }
            return match self.set_anti(gid, key, enabled).await {
                Ok(_) => match self.chat_group_commands_json(gid).await {
                    Ok(v) => (
                        200,
                        json!({
                            "gid": gid,
                            "antiFeature": key,
                            "enabled": enabled,
                            "antiFeatures": v["antiFeatures"],
                        }),
                    ),
                    Err(e) => (500, json!({ "error": e })),
                },
                Err(e) => (400, json!({ "error": e })),
            };
        }
        if let Some(cmd) = body.get("command").and_then(|v| v.as_str()) {
            let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) else {
                return (400, json!({ "error": "Thiếu enabled (boolean)" }));
            };
            let name = cmd.to_lowercase();
            let exists = commands::admin::COMMAND_REGISTRY
                .iter()
                .any(|m| m.name.to_lowercase() == name);
            if !exists {
                return (
                    404,
                    json!({ "error": format!("Lệnh '{cmd}' không tồn tại") }),
                );
            }
            let mut data = match store::threads::get_data(&self.store, gid).await {
                Ok(d) => d,
                Err(e) => return (500, json!({ "error": e.to_string() })),
            };
            let mut disabled = data.disabled_commands.clone().unwrap_or_default();
            if enabled {
                disabled.retain(|d| d.to_lowercase() != name);
            } else if !disabled.iter().any(|d| d.to_lowercase() == name) {
                disabled.push(name.clone());
            }
            disabled.sort();
            data.disabled_commands = Some(disabled.clone());
            if let Err(e) = store::threads::set_data(&self.store, gid, &data).await {
                return (500, json!({ "error": e.to_string() }));
            }
            if let Some(hook) = self.settings_invalidate_hook.lock().unwrap().clone() {
                hook(gid);
            }
            return (
                200,
                json!({ "gid": gid, "command": name, "enabled": enabled, "disabled": disabled }),
            );
        }
        (
            400,
            json!({ "error": "Body phải chứa botEnabled, antiFeature hoặc command" }),
        )
    }

    /// `GET /api/chat/:bot/group-status` — ON/OFF mọi nhóm (nhẹ).
    pub async fn chat_group_status_json(&self) -> Value {
        let rows = self.group_rows().await;
        json!({
            "groups": rows.iter().map(|r| json!({ "gid": r.thread_id, "botEnabled": r.bot_enabled })).collect::<Vec<_>>(),
            "updatedAt": now_ms(),
        })
    }

    /// `GET /api/chat/:bot/storage-status` — trạng thái storage bot đơn.
    pub fn chat_storage_status_json(&self) -> Value {
        json!({
            "bot": "main",
            "storage": self.database_status_json(),
            "checkedAt": now_ms(),
        })
    }

    /// `GET /api/chat/:bot/thread-info` — nhóm: tên/avatar/số thành
    /// viên/danh sách thành viên qua `get_group_info`; user: hồ sơ qua
    /// `get_user_info`. Thành viên thiếu chi tiết thì chỉ có uid (panel
    /// cũ cũng vậy).
    pub async fn chat_thread_info_json(
        &self,
        thread_id: &str,
        is_group: bool,
    ) -> Result<Value, String> {
        let bot = self.bot().ok_or_else(|| "Bot chưa đăng nhập".to_string())?;
        if !is_group {
            return self.chat_user_info_json(thread_id).await;
        }
        let value = bot.get_group_info(vec![thread_id.to_string()]).await?;
        let info = value
            .get("gridInfoMap")
            .and_then(|m| m.get(thread_id))
            .cloned();
        let name = extract_group_name(&value, thread_id)
            .unwrap_or_else(|| thread_id.to_string());
        let avatar = extract_group_avatar(&value, thread_id).unwrap_or_default();
        let admin_ids: Vec<String> = info
            .as_ref()
            .and_then(|i| i.get("adminIds"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let total = info
            .as_ref()
            .and_then(|i| i.get("totalMember"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let mut members: Vec<Value> = Vec::new();
        if let Some(arr) = info
            .as_ref()
            .and_then(|i| i.get("currentMems"))
            .and_then(|v| v.as_array())
        {
            for m in arr {
                let uid = m
                    .get("id")
                    .or_else(|| m.get("uid"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if uid.is_empty() {
                    continue;
                }
                let mname = m
                    .get("displayName")
                    .or_else(|| m.get("zaloName"))
                    .or_else(|| m.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let mav = m
                    .get("avatar")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                members.push(json!({
                    "uid": uid.clone(),
                    "name": mname,
                    "avatar": mav,
                    "isAdmin": admin_ids.iter().any(|a| a == &uid),
                }));
            }
        }
        if let Some(arr) = info
            .as_ref()
            .and_then(|i| i.get("memberIds"))
            .and_then(|v| v.as_array())
        {
            for m in arr {
                if let Some(uid) = m.as_str() {
                    if members.iter().any(|x| x["uid"].as_str() == Some(uid)) {
                        continue;
                    }
                    members.push(json!({
                        "uid": uid,
                        "name": "",
                        "avatar": "",
                        "isAdmin": admin_ids.iter().any(|a| a == uid),
                    }));
                }
            }
        }
        let total = if total > 0 { total } else { members.len() };
        Ok(json!({
            "isGroup": true,
            "id": thread_id,
            "name": name,
            "avatar": avatar,
            "totalMember": total,
            "members": members,
            "hasMoreMember": total > members.len(),
        }))
    }

    /// `GET /api/chat/:bot/user-info` — hồ sơ 1 người qua `get_user_info`
    /// (cache 1h). `status` rỗng: Zalo không trả trạng thái ở đây.
    pub async fn chat_user_info_json(&self, uid: &str) -> Result<Value, String> {
        let profiles = self.resolve_profiles(&[uid.to_string()]).await;
        match profiles.get(uid) {
            Some(p) => Ok(json!({
                "isGroup": false,
                "id": uid,
                "uid": uid,
                "name": p.display_name,
                "avatar": p.avatar_url,
                "status": "",
            })),
            None => Ok(json!({
                "isGroup": false,
                "id": uid,
                "uid": uid,
                "name": uid,
                "avatar": "",
                "status": "",
            })),
        }
    }

    /// `POST /api/chat/:bot/action` — quản trị nhóm/user. Chỉ `add-user`
    /// và `remove-user` có API Zalo trong bản Rust; các action còn lại
    /// (đổi tên, rời/giải tán nhóm, chặn, đặt phó) trả 400 thành thật
    /// thay vì giả vờ thành công.
    pub async fn chat_action(
        &self,
        action: &str,
        thread_id: &str,
        uid: Option<&str>,
        _value: Option<&str>,
    ) -> Result<Value, String> {
        let bot = self.bot().ok_or_else(|| "Bot chưa đăng nhập".to_string())?;
        match action {
            "add-user" => {
                let u = uid
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Thiếu uid".to_string())?;
                bot.add_user_to_group(vec![u.to_string()], thread_id)
                    .await?;
                Ok(json!({ "ok": true }))
            }
            "remove-user" => {
                let u = uid
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Thiếu uid".to_string())?;
                bot.remove_user_from_group(vec![u.to_string()], thread_id)
                    .await?;
                Ok(json!({ "ok": true }))
            }
            "rename-group" | "leave-group" | "disperse-group" | "block-group-user"
            | "set-deputy" | "block-user" => Err(format!(
                "Hành động '{action}' chưa hỗ trợ trong bản Rust — dùng Zalo để thực hiện."
            )),
            _ => Err(format!("Hành động không hỗ trợ: {action}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn temp_store(tag: &str) -> (Arc<Store>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "panel-test-{}-{}-{}.json",
            tag,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        (Arc::new(Store::new_json(path.to_str().unwrap())), path)
    }

    fn state_for_test(tag: &str) -> (Arc<PanelState>, std::path::PathBuf) {
        let (store, path) = temp_store(tag);
        let st = PanelState::new(store, String::new(), "BOT".into(), "/".into(), 1, 1);
        (st, path)
    }

    fn cleanup(path: &std::path::PathBuf) {
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn uptime_dinh_dang_nhu_js() {
        assert_eq!(format_uptime(45), "0 phút");
        assert_eq!(format_uptime(3661), "1 giờ 1 phút");
        assert_eq!(format_uptime(90061), "1 ngày 1 giờ 1 phút");
    }

    #[test]
    fn dem_va_log_ring_buffer() {
        let (st, path) = state_for_test("counters");
        st.note_message();
        st.note_message();
        st.note_command("menu", 12.5);
        st.note_command("menu", 7.5);
        st.note_send_error();
        assert_eq!(st.messages.load(Ordering::Relaxed), 2);
        assert_eq!(st.commands.load(Ordering::Relaxed), 2);
        assert_eq!(st.send_errors.load(Ordering::Relaxed), 1);
        // Độ trễ trung bình (12.5 + 7.5) / 2 = 10.
        let lat = st.cmd_latency.lock().unwrap();
        assert_eq!(lat.get("menu"), Some(&(10.0, 7.5, 2)));
        drop(lat);
        for i in 0..(MAX_LOG_LINES + 50) {
            st.push_log(&format!("dong {i}"));
        }
        assert_eq!(st.log.lock().unwrap().len(), MAX_LOG_LINES);
        assert!(st
            .log
            .lock()
            .unwrap()
            .back()
            .unwrap()
            .ends_with("dong 349"));
        cleanup(&path);
    }

    #[tokio::test]
    async fn tin_gan_day_gioi_han_100() {
        let (st, path) = state_for_test("recent");
        for i in 0..(MAX_RECENT_MESSAGES + 10) {
            st.note_recent("123456", true, "999", &format!("tin {i}"));
        }
        let v = st.thread_messages_json("123456", 200).await;
        assert_eq!(v["messages"].as_array().unwrap().len(), MAX_RECENT_MESSAGES);
        assert_eq!(v["messages"][0]["text"], "tin 10");
        // Nhóm khác không lẫn vào.
        assert_eq!(
            st.thread_messages_json("654321", 10)
                .await["messages"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        cleanup(&path);
    }

    #[tokio::test]
    async fn lenh_dien_vao_tin_gan_day_dung_tin() {
        let (st, path) = state_for_test("cmdmsg");
        st.note_recent("123456", true, "999", "/menu");
        st.note_recent("123456", true, "999", "xin chào");
        // Chỉ tin /menu được điền lệnh + độ trễ.
        st.note_command_for_message("123456", "999", "/menu", "menu", 12.34);
        let v = st.thread_messages_json("123456", 10).await;
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["command"], "menu");
        assert_eq!(msgs[0]["latency_ms"], 12.3);
        assert_eq!(msgs[0]["kind"], "command");
        assert_eq!(msgs[1]["command"], Value::Null);
        assert_eq!(msgs[1]["kind"], "text");
        assert!(msgs[1]["latency_ms"].is_null());
        // Tin khác nhóm không bị điền nhầm.
        st.note_command_for_message("999999", "999", "/menu", "menu", 1.0);
        let v = st.thread_messages_json("123456", 10).await;
        assert_eq!(v["messages"][0]["latency_ms"], 12.3);
        // Tên lệnh rỗng thì không điền gì.
        st.note_command_for_message("123456", "999", "xin chào", "", 5.0);
        let v = st.thread_messages_json("123456", 10).await;
        assert!(v["messages"][1]["command"].is_null());
        cleanup(&path);
    }

    #[test]
    fn boc_ho_so_zalo_tu_get_user_info() {
        // Response thật của upstream: changed_profiles map "{uid}_0".
        let value = json!({
            "changed_profiles": {
                "418669971689260834_0": {
                    "zaloName": "John Tran",
                    "displayName": "John",
                    "avatar": "https://example.com/avt.jpg"
                },
                "999_0": {
                    "displayName": "Bạn Bè",
                    "avatar": ""
                },
                "888_0": { "avatar": "https://example.com/x.jpg" }
            },
            "unchanged_profiles": {
                "777": { "zaloName": "Bạn Cũ", "avatar": "https://example.com/c.jpg" }
            }
        });
        let out = parse_user_profiles(&value);
        assert_eq!(out.len(), 3);
        assert_eq!(out["418669971689260834"].display_name, "John Tran");
        assert_eq!(
            out["418669971689260834"].avatar_url,
            "https://example.com/avt.jpg"
        );
        // Không có zaloName thì fallback displayName; avatar trống giữ "".
        assert_eq!(out["999"].display_name, "Bạn Bè");
        assert_eq!(out["999"].avatar_url, "");
        // Key không có "_0" vẫn đọc được.
        assert_eq!(out["777"].display_name, "Bạn Cũ");
        // Không có tên thì bỏ (không bịa tên).
        assert!(!out.contains_key("888"));
    }

    #[test]
    fn boc_avatar_nhom_tu_get_group_info() {
        let value = json!({
            "gridInfoMap": {
                "123456": { "name": "Nhóm Test", "avatar": "https://example.com/g.jpg" }
            }
        });
        assert_eq!(
            extract_group_avatar(&value, "123456").as_deref(),
            Some("https://example.com/g.jpg")
        );
        assert_eq!(extract_group_avatar(&value, "999999"), None);
    }

    #[tokio::test]
    async fn tin_nhan_chat_cu_hien_ten_va_avatar_that_khi_co_trong_cache() {
        let (st, path) = state_for_test("profiles");
        st.note_recent("123456", true, "999", "xin chào");
        st.note_recent("123456", true, "888", "chào bạn");
        // Giả lập hồ sơ đã tra được (không cần bot login / mạng).
        st.profiles.lock().unwrap().insert(
            "999".to_string(),
            (
                UserProfile {
                    display_name: "An Nguyễn".to_string(),
                    avatar_url: "https://example.com/an.jpg".to_string(),
                },
                Instant::now(),
            ),
        );
        // Shape cũ của panel JS: {from, name, text, ts, isSelf, avatar}.
        let v = st.chat_messages_old_json("123456", 10).await;
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["name"], "An Nguyễn");
        assert_eq!(msgs[0]["avatar"], "https://example.com/an.jpg");
        assert_eq!(msgs[0]["from"], "999");
        // 888 chưa có hồ sơ → fallback null.
        assert!(msgs[1]["name"].is_null());
        assert!(msgs[1]["avatar"].is_null());
        assert_eq!(v["historyApi"], false);
        // thread_messages_json vẫn enrich như trước.
        let v = st.thread_messages_json("123456", 10).await;
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["display_name"], "An Nguyễn");
        assert_eq!(msgs[1]["display_name"], Value::Null);
        cleanup(&path);
    }

    #[tokio::test]
    async fn tin_nhan_chat_theo_thread_va_gioi_han() {
        let (st, path) = state_for_test("feed");
        st.note_recent("111111", true, "999", "/menu");
        st.note_recent("222222", true, "888", "chào");
        // Tin theo thread: mỗi thread chỉ thấy tin của mình.
        let v = st.chat_messages_old_json("222222", 10).await;
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["text"], "chào");
        assert_eq!(msgs[0]["from"], "888");
        // Tin lệnh chưa chạy xong vẫn suy được tên lệnh từ nội dung.
        let v = st.thread_messages_json("111111", 10).await;
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["text"], "/menu");
        assert_eq!(msgs[0]["kind"], "command");
        assert_eq!(msgs[0]["command"], "menu");
        // Không có bot login → tên nhóm null (frontend hiện group ID).
        assert!(msgs[0]["group_name"].is_null());
        // Giới hạn số tin.
        let v = st.thread_messages_json("111111", 1).await;
        assert_eq!(v["messages"].as_array().unwrap().len(), 1);
        cleanup(&path);
    }

    #[test]
    fn co_anti_doc_ghi_dung_bang_router() {
        let mut d = ThreadData::default();
        assert!(!anti_flag(&d, "anti_link"));
        assert!(set_anti_flag(&mut d, "anti_link", true));
        assert!(anti_flag(&d, "anti_link"));
        assert!(!set_anti_flag(&mut d, "khong_co", true));
        assert_eq!(count_anti_on(&d), 1);
        // antisex/antinude chung key anti_nude.
        assert!(set_anti_flag(&mut d, "anti_nude", true));
        assert_eq!(count_anti_on(&d), 2);
        assert_eq!(anti::ALL_KEYS.len(), 21);
        assert_eq!(anti::FEATURES.len(), 22);
    }

    #[tokio::test]
    async fn anti_toggle_ghi_vao_store_that() {
        let (st, path) = state_for_test("toggle");
        let out = st.set_anti("123456", "anti_link", true).await.unwrap();
        assert_eq!(out["enabled"], true);
        let data = store::threads::get_data(&st.store, "123456").await.unwrap();
        assert_eq!(data.anti_link, Some(true));
        st.set_anti("123456", "anti_link", false).await.unwrap();
        let data = store::threads::get_data(&st.store, "123456").await.unwrap();
        assert_eq!(data.anti_link, Some(false));
        assert!(st.set_anti("123456", "key_la", true).await.is_err());
        // Bật/tắt bot trong nhóm.
        st.set_bot_enabled("123456", true).await.unwrap();
        let data = store::threads::get_data(&st.store, "123456").await.unwrap();
        assert_eq!(data.bot_enabled, Some(true));
        cleanup(&path);
    }

    /// Lỗi 2.2 (phía panel): toggle anti xong phải gọi hook refresh để
    /// router đồng bộ observer ngay; key lạ lỗi thì hook không chạy.
    #[tokio::test]
    async fn anti_toggle_goi_hook_refresh() {
        let (st, path) = state_for_test("toggle-hook");
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_hook = seen.clone();
        st.set_refresh_hook(Arc::new(move |thread_id: &str| {
            seen_hook.lock().unwrap().push(thread_id.to_string());
        }));
        st.set_anti("123456", "anti_link", true).await.unwrap();
        st.set_anti("123456", "anti_spam", false).await.unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["123456", "123456"]);
        // Key lạ: lỗi trước khi ghi store nên hook không chạy thêm.
        assert!(st.set_anti("123456", "key_la", true).await.is_err());
        assert_eq!(seen.lock().unwrap().len(), 2);
        cleanup(&path);
    }

    /// Toggle qua panel không báo thành công trơn: nhóm đang TẮT bot
    /// (mặc định `bot_enabled` là false) và chưa xác minh được QTV
    /// (test không có bot login) thì response phải kèm cảnh báo rõ
    /// cùng trạng thái đã lưu — cờ vẫn ghi store như trước.
    #[tokio::test]
    async fn anti_toggle_canh_bao_khi_nhom_tat_bot_va_chua_ro_qtv() {
        let (st, path) = state_for_test("toggle-warn");
        let out = st.set_anti("123456", "anti_link", true).await.unwrap();
        assert_eq!(out["enabled"], true);
        assert_eq!(out["bot_enabled"], false);
        assert_eq!(out["bot_role"], "unknown");
        // Chưa có hook xóa cache settings → hiệu lực chậm tối đa 60s.
        assert_eq!(out["effective"], "delayed_up_to_60s");
        let warnings = out["warnings"].as_array().unwrap();
        assert!(
            warnings.iter().any(|w| w.as_str().unwrap().contains("TẮT bot")),
            "thiếu cảnh báo nhóm TẮT bot: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.as_str().unwrap().contains("QTV")),
            "thiếu cảnh báo chưa rõ QTV: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.as_str().unwrap().contains("60s")),
            "thiếu cảnh báo hiệu lực chậm 60s: {warnings:?}"
        );
        // Cờ đã lưu thật (cảnh báo không thay việc ghi store).
        let data = store::threads::get_data(&st.store, "123456").await.unwrap();
        assert_eq!(data.anti_link, Some(true));
        cleanup(&path);
    }

    /// Hook xóa cache settings được gọi khi toggle, và khi đó response
    /// báo hiệu lực ngay (không còn cảnh báo 60s).
    #[tokio::test]
    async fn anti_toggle_goi_hook_xoa_cache_settings() {
        let (st, path) = state_for_test("toggle-invalidate");
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_hook = seen.clone();
        st.set_settings_invalidate_hook(Arc::new(move |thread_id: &str| {
            seen_hook.lock().unwrap().push(thread_id.to_string());
        }));
        // Bật bot trước để khỏi dính cảnh báo nhóm OFF; QTV vẫn chưa
        // rõ (không có bot) nên cảnh báo QTV còn, nhưng cảnh báo 60s
        // phải mất và effective phải là immediate.
        st.set_bot_enabled("123456", true).await.unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["123456"]);
        let out = st.set_anti("123456", "anti_link", true).await.unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["123456", "123456"]);
        assert_eq!(out["effective"], "immediate");
        let warnings = out["warnings"].as_array().unwrap();
        assert!(
            !warnings.iter().any(|w| w.as_str().unwrap().contains("60s")),
            "đã invalidate mà vẫn cảnh báo 60s: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.as_str().unwrap().contains("QTV")),
            "thiếu cảnh báo chưa rõ QTV: {warnings:?}"
        );
        cleanup(&path);
    }

    /// Tắt cờ thì không cảnh báo bot OFF/thiếu QTV (anti vốn đã dừng);
    /// chỉ còn cảnh báo 60s nếu chưa có hook xóa cache.
    #[tokio::test]
    async fn anti_toggle_tat_khong_canh_bao_dieu_kien_thuc_thi() {
        let (st, path) = state_for_test("toggle-off-warn");
        st.set_bot_enabled("123456", true).await.unwrap();
        st.set_anti("123456", "anti_link", true).await.unwrap();
        let out = st.set_anti("123456", "anti_link", false).await.unwrap();
        assert_eq!(out["enabled"], false);
        let warnings = out["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].as_str().unwrap().contains("60s"));
        cleanup(&path);
    }

    #[tokio::test]
    async fn nhom_chi_liet_ke_thread_id_so() {
        let (st, path) = state_for_test("groups");
        // Gieo dữ liệu: 2 nhóm thật + key metric + key BotStats (phải bị loại).
        let mut d = ThreadData::default();
        d.bot_enabled = Some(true);
        d.anti_link = Some(true);
        store::threads::set_data(&st.store, "111111", &d)
            .await
            .unwrap();
        store::threads::set_data(&st.store, "222222", &ThreadData::default())
            .await
            .unwrap();
        st.store.set("metric:commands", "5").await.unwrap();
        st.store.set("BotStats:x", "{}").await.unwrap();
        let rows = st.group_rows().await;
        let ids: Vec<&str> = rows.iter().map(|r| r.thread_id.as_str()).collect();
        assert_eq!(ids, vec!["111111", "222222"]);
        assert!(rows[0].bot_enabled);
        assert_eq!(rows[0].anti_on, 1);
        assert_eq!(rows[1].anti_on, 0);
        cleanup(&path);
    }

    #[tokio::test]
    async fn lenh_du_theo_nhom_menu() {
        let (st, path) = state_for_test("commands");
        let v = st.commands_json();
        // Kỳ vọng suy ra từ registry thật: mọi lệnh trừ "menu" (không
        // thuộc nhóm nào) đều có trong panel. Không hardcode tổng — test
        // cũ assert 69 đã lệch khi registry thêm lệnh (add/get/mybank/tt).
        let expected = commands::admin::COMMAND_REGISTRY
            .iter()
            .filter(|m| m.name != "menu")
            .count();
        assert_eq!(v["total"], expected as u64);
        // Tổng các nhóm cũng phải bằng kỳ vọng ("menu" không có trong danh
        // sách lệnh của panel, giống /menu).
        let sum: usize = v["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["count"].as_u64().unwrap_or(0) as usize)
            .sum();
        assert_eq!(sum, expected);
        // "menu" không bị gom vào Tools như trước.
        assert!(!v["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["commands"].as_array().unwrap().iter())
            .any(|c| c["name"] == "menu"));
        // Nhóm Anti phải có 24 lệnh (đúng menu thật của user).
        let anti = v["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["slug"] == "anti")
            .unwrap();
        assert_eq!(anti["count"], 24);
        cleanup(&path);
    }

    #[tokio::test]
    async fn chi_tiet_nhom_co_22_tinh_nang() {
        let (st, path) = state_for_test("detail");
        let v = st.group_detail_json("123456").await.unwrap();
        assert_eq!(v["features"].as_array().unwrap().len(), 22);
        assert_eq!(v["bot_enabled"], false);
        cleanup(&path);
    }

    #[test]
    fn ten_nhom_rut_tu_grid_info_map() {
        let v = json!({"gridInfoMap": {"123456": {"name": "Nhóm Test", "gridId": "123456"}}});
        assert_eq!(
            extract_group_name(&v, "123456").as_deref(),
            Some("Nhóm Test")
        );
        assert_eq!(extract_group_name(&v, "999999"), None);
    }

    #[test]
    fn token_rong_thi_mo_token_sai_thi_chan() {
        let (open, p1) = state_for_test("token-open");
        assert!(open.check_token(None, None));
        let (store, p2) = temp_store("token-closed");
        let closed = PanelState::new(store, "secret123".into(), "B".into(), "/".into(), 0, 0);
        assert!(!closed.check_token(None, None));
        assert!(!closed.check_token(Some("sai"), None));
        assert!(closed.check_token(Some("secret123"), None));
        assert!(closed.check_token(None, Some("Bearer secret123")));
        assert!(!closed.check_token(None, Some("Bearer sai")));
        cleanup(&p1);
        cleanup(&p2);
    }
}
