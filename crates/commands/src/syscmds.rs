//! Nhóm lệnh hệ thống/thông tin còn lại: id, menu, stats, topchat, jobs,
//! card, welcome.
//!
//! Port y hệt `plugins/commands/{id,menu,stats,topchat,jobs,card,welcome}.js`
//! sang hàm Rust in-process theo quy ước `CmdCtx`/`CmdReply` trong `lib.rs`.
//! Giữ nguyên tên lệnh, alias, role, cooldown và câu trả lời y hệt bản JS.
//!
//! Nơi `CmdReply` không diễn đạt được kết quả (lệnh `id` cần gửi contact
//! card của Zalo), hàm chạy trả outcome enum riêng để router diễn giải,
//! theo mẫu `AdminStep` của `admin.rs`.
//!
//! Thẻ Canvas — trạng thái renderer Rust (`canvas::render_png`):
//! - `menu` — spec JSON đã đúng shape thiết kế MỚI (`core/canvas/menu.js`:
//!   theme Aurora `brandTheme`, nền ảnh photo, lưới 10 thẻ danh mục, header
//!   JOHNTRAN-RS + đồng hồ, footer avatar + "N DANH MỤC · M LỆNH"). Nhưng
//!   `render_menu_grid` trong `canvas` hiện vẫn vẽ theo layout CŨ (lưới
//!   lệnh, theme vàng `default_palette`) — worker Canvas phải port lại theo
//!   `core/canvas/menu.js` mới; việc của file này chỉ là build đúng spec.
//! - `stats`, `jobs`, `topchat`, `welcome`, `profile_card` (lệnh `card`) —
//!   ĐÃ CÓ nhánh trong `canvas::render::dispatch` (`render_stats`,
//!   `render_jobs`, `render_topchat`, `render_welcome_card`,
//!   `render_profile_card`). Hàm chạy vẫn build đúng spec JSON như JS đưa
//!   cho `renderCanvas`, gọi `render_png`, và khi render lỗi sẽ trả đúng
//!   text fallback như nhánh `catch` của JS.
//!
//! Dữ liệu chưa có nguồn trong Rust (router/các phase sau cung cấp):
//! - `menu`: danh sách nhóm lệnh + tên/avatar người gọi (router có registry).
//! - `stats`: số liệu thật từ `commands::metrics::Metrics` (instance dùng
//!   chung `shared_metrics()`, listen.rs đã ghi lệnh/lỗi/latency +
//!   first-response; router ghi thêm nhạc/TTS/AI — xem TÍCH HỢP trong
//!   `metrics.rs`); arm `"stats"` của router truyền
//!   `build_stats_snapshot(shared_metrics())`. `ai_requests` đếm mỗi lần
//!   gọi OpenAI Moderations để kiểm duyệt ảnh anti-nude (listen.rs ghi
//!   qua `record_ai_request`; JS không tăng bộ đếm này nên bản JS luôn 0);
//!   các mục còn lại (`event_loop`/`caches`/`slow_handlers`/
//!   `api_calls`/`sdk_phases`/`message_delivery_age`) đã có nguồn đo
//!   thật (xem TÍCH HỢP trong `metrics.rs`).
//! - `jobs`: RAM thật qua `build_jobs_snapshot` (đọc `/proc/self/status`);
//!   lane/worker/cache chưa có nguồn tương đương JS trong Rust — xem ghi
//!   chú ở `build_jobs_snapshot_with`.
//! - `topchat`: bảng đếm realtime đã có (pipeline event trong listen.rs +
//!   flush gộp 2.5s) + backfill lịch sử qua `old_messages` (listen.rs gộp
//!   tin nhóm trong ngày từ 00:00 vào cùng bảng đếm, persist
//!   `topchatHistory*` vào `ThreadData` — xem `metrics::TopchatHistory`
//!   và `markHistoryCoverage` của JS). Nhãn lịch sử hiện
//!   "ĐÃ QUÉT LỊCH SỬ TỪ 00:00" khi một trang lịch sử chứng minh đã quét
//!   đủ tới 00:00 hoặc server hết lịch sử để trả.
//! - `welcome`: công tắc master của JS ghi đủ 3 cờ `welcome` +
//!   `event_welcome` + `event_bye` trong `ThreadData` (xem `run_welcome`);
//!   gửi thẻ Canvas welcome/goodbye khi có người vào/ra là việc của
//!   router/listen (hiện `handle_group_event` mới gửi text).

use crate::{CmdCtx, CmdReply, Mention};
use store::ThreadData;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// Metadata — khớp đúng config từng lệnh JS
// ---------------------------------------------------------------------------

pub const ID_NAME: &str = "id";
pub const ID_ALIASES: &[&str] = &["uid"];
pub const ID_ROLE: u8 = 0;
pub const ID_COOLDOWN_SECS: u64 = 2;

pub const MENU_NAME: &str = "menu";
pub const MENU_ALIASES: &[&str] = &[];
pub const MENU_ROLE: u8 = 0;
pub const MENU_COOLDOWN_SECS: u64 = 0;

pub const STATS_NAME: &str = "stats";
pub const STATS_ALIASES: &[&str] = &["thongke", "metrics"];
pub const STATS_ROLE: u8 = 0;
pub const STATS_COOLDOWN_SECS: u64 = 5;

pub const TOPCHAT_NAME: &str = "topchat";
pub const TOPCHAT_ALIASES: &[&str] = &["topmsg"];
pub const TOPCHAT_ROLE: u8 = 0;
pub const TOPCHAT_COOLDOWN_SECS: u64 = 5;

pub const JOBS_NAME: &str = "jobs";
pub const JOBS_ALIASES: &[&str] = &["queue", "jobstatus"];
pub const JOBS_ROLE: u8 = 1;
pub const JOBS_COOLDOWN_SECS: u64 = 3;

pub const CARD_NAME: &str = "card";
pub const CARD_ALIASES: &[&str] = &["cardinfo", "userinfo", "info"];
pub const CARD_ROLE: u8 = 0;
pub const CARD_COOLDOWN_SECS: u64 = 5;

pub const WELCOME_NAME: &str = "welcome";
pub const WELCOME_ALIASES: &[&str] = &["wel"];
pub const WELCOME_ROLE: u8 = 2;
pub const WELCOME_COOLDOWN_SECS: u64 = 2;

// `Mention` (uid + tên + vị trí UTF-16) định nghĩa ở `lib.rs` — dùng chung
// cho mọi lệnh (id/card lấy uid/name; pos/len dùng khi cần cắt tên từ text).

// ---------------------------------------------------------------------------
// Helper dùng chung
// ---------------------------------------------------------------------------

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Ghi ảnh card render được ra file tạm (.jpg), trả đường dẫn (router gửi xong tự dọn).
fn write_png_temp(prefix: &str, thread_id: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let path =
        std::env::temp_dir().join(format!("{}-{}-{}.jpg", prefix, thread_id, now_millis()));
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

static CARD_BYTES_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, Vec<u8>)>>,
> = std::sync::OnceLock::new();

fn is_cacheable_card_type(kind: &str) -> bool {
    matches!(
        kind,
        "mybank"
            | "noitu-guide"
            | "noitu_guide"
            | "stk-categories"
            | "stk_categories"
            | "stk-category"
            | "stk_category"
            | "anti-panel"
            | "anti_panel"
            | "events"
            | "admin"
            | "menu-folder"
            | "menu_folder"
    )
}

/// Render card JPEG + ghi file tạm trên blocking pool thay vì trên executor
/// async: mọi lệnh vẽ thẻ (/menu, /stats, /topchat, /jobs, /card, /welcome)
/// đều qua đây; JPEG nhỏ hơn PNG 10-20x giúp upload Zalo < 1s.
pub(crate) async fn render_png_temp(
    prefix: &str,
    thread_id: &str,
    spec: serde_json::Value,
) -> Result<PathBuf, String> {
    // Apply group card selection before deriving the render cache key.
    let spec = crate::stylecmd::with_flat_for_group(spec, thread_id);
    let prefix = prefix.to_string();
    let thread_id = thread_id.to_string();
    // Đo thời gian vẽ (xem `metrics::note_render_ms`): wall time để
    // có file thẻ, gồm cả cache hit (≈ 0ms). Đường vẽ chính của các
    // lệnh hệ thống (/menu, /jobs, /stats, /topchat, ...).
    let kind = spec
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let render_started = std::time::Instant::now();
    let out = tokio::task::spawn_blocking(move || {
        let kind = spec.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let cache_key = if is_cacheable_card_type(kind) {
            serde_json::to_string(&spec).ok()
        } else {
            None
        };
        if let Some(ref key) = cache_key {
            let map = CARD_BYTES_CACHE
                .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
            if let Ok(guard) = map.lock() {
                if let Some((ts, bytes)) = guard.get(key) {
                    if ts.elapsed() < std::time::Duration::from_secs(30) {
                        return write_png_temp(&prefix, &thread_id, bytes);
                    }
                }
            }
        }
        let jpg = canvas::render_jpeg(&spec)?;
        if let Some(key) = cache_key {
            let map = CARD_BYTES_CACHE
                .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
            if let Ok(mut guard) = map.lock() {
                if guard.len() >= 32 {
                    guard.clear();
                }
                guard.insert(key, (std::time::Instant::now(), jpg.clone()));
            }
        }
        write_png_temp(&prefix, &thread_id, &jpg)
    })
    .await
    .map_err(|e| format!("render task lỗi: {e}"))?;
    crate::metrics::note_render_ms(&kind, render_started.elapsed().as_millis() as u64);
    out
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(|x| x.as_str()) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

/// Ngày theo lịch Gregorius từ số ngày kể từ epoch (thuật toán Howard Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Khóa ngày Việt Nam `YYYY-MM-DD` (UTC+7) từ unix seconds — port của
/// `vietnamDateKey` trong `core/topchat/stats.js`.
pub fn vietnam_date_key_from_unix(secs: u64) -> String {
    let days = (secs as i64 + 7 * 3600).div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// Khóa ngày Việt Nam hôm nay.
pub fn vietnam_date_key_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    vietnam_date_key_from_unix(secs)
}

/// Cắt nội dung tin nhắn cho log: gộp thành 1 dòng (xuống dòng/tab →
/// khoảng trắng), cắt ~200 ký tự (theo char, không cắt giữa ký tự
/// UTF-8), thêm "…" khi cắt. Trả "" khi nội dung rỗng.
/// Dùng cho khung log chat + các dòng log kỹ thuật (anti/latency/[slow]).
pub fn log_snippet(text: &str) -> String {
    const MAX_CHARS: usize = 200;
    let one_line: String = text
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let one_line = one_line.trim();
    if one_line.chars().count() <= MAX_CHARS {
        return one_line.to_string();
    }
    let mut s: String = one_line.chars().take(MAX_CHARS).collect();
    s.push('…');
    s
}

/// Giờ Việt Nam `HH:MM:SS` (UTC+7) từ unix seconds — cùng cách tính
/// offset như `vietnam_date_key_from_unix`, không cần chrono. Dùng cho
/// log để user đọc giờ local thay vì timestamp UTC của tracing.
pub fn vietnam_time_hms_from_unix(secs: u64) -> String {
    let s = (secs as i64 + 7 * 3600).rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// Giờ Việt Nam hiện tại `HH:MM:SS`.
pub fn vietnam_time_hms_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    vietnam_time_hms_from_unix(secs)
}

/// Số ngày kể từ epoch từ lịch Gregorius — nghịch đảo của
/// `civil_from_days` (thuật toán Howard Hinnant).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d as u64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe as i64 - 719468
}

/// Mốc 00:00 giờ Việt Nam (UTC+7) của ngày `YYYY-MM-DD`, tính bằng
/// mili-giây unix — port `vietnamDayStartMs` trong
/// `core/topchat/wsBackfill.js`. Khóa ngày sai định dạng -> 0
/// (như JS `Date.parse` trả NaN -> 0: trang lịch sử không bao giờ
/// được coi là chạm mốc ngày, xem `inspect_history_page`).
pub fn vietnam_day_start_ms(date_key: &str) -> u64 {
    let parts: Vec<&str> = date_key.split('-').collect();
    if parts.len() != 3 {
        return 0;
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        parts[0].parse::<i64>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return 0;
    };
    if !(1..=12).contains(&m) || d < 1 || d > 31 {
        return 0;
    }
    let days = days_from_civil(y, m, d);
    let ms = days * 86_400_000 - 7 * 3_600_000;
    if ms < 0 {
        0
    } else {
        ms as u64
    }
}

/// Unix seconds → `dd/mm/yyyy` (dùng cho ngày sinh của `card`).
pub fn format_unix_date(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:02}/{:02}/{:04}", d, m, y)
}

/// Lấy tên nhóm từ kết quả `get_group_info` — thử đúng các map mà JS đọc
/// (`gridInfoMap`, `groups`, `data.*`), khớp `extractGroupName` của JS.
pub fn extract_group_name(resp: &Value, thread_id: &str) -> String {
    let maps: Vec<Option<&Value>> = vec![
        resp.get("gridInfoMap"),
        resp.get("grid_info_map"),
        resp.get("data").and_then(|d| d.get("gridInfoMap")),
        resp.get("groups"),
        resp.get("data").and_then(|d| d.get("groups")),
    ];
    for map in maps.into_iter().flatten() {
        if let Some(info) = map.get(thread_id) {
            let name = match info {
                Value::String(s) => s.clone(),
                _ => str_field(info, &["name", "groupName", "title", "displayName"]),
            };
            if !name.is_empty() {
                return name;
            }
        }
    }
    str_field(resp, &["name", "groupName"])
}

/// Tên nhóm từ 1 object info của RIÊNG nhóm đó (đã bóc
/// `gridInfoMap[gid]` — dạng cache trong `group_info_cache` của router
/// và `group_info` của anti runtime). Khác `extract_group_name` (nhận
/// cả response `get_group_info` rồi tự tìm theo id).
pub fn group_name_of_info(info: &Value) -> String {
    match info {
        Value::String(s) => s.clone(),
        _ => str_field(info, &["name", "groupName", "title", "displayName"]),
    }
}

fn extract_uid_from_find_user(v: &Value) -> Option<String> {
    for key in ["uid", "userId", "user_id", "id"] {
        if let Some(s) = v.get(key).and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        if let Some(n) = v.get(key).and_then(|x| x.as_u64()) {
            return Some(n.to_string());
        }
    }
    for parent in ["data", "user", "profile"] {
        if let Some(inner) = v.get(parent) {
            if let Some(u) = extract_uid_from_find_user(inner) {
                return Some(u);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// id — port plugins/commands/id.js (commandPlan + run)
// ---------------------------------------------------------------------------

/// Kết quả của lệnh `id`. `SendContactCard` là thao tác gửi contact card
/// của Zalo (`api.sendCard`) mà `CmdReply` không diễn đạt được; router
/// gửi text `message` trước rồi gọi `sendCard(user_id, phone)` sau.
#[derive(Debug, Clone)]
pub enum IdOutcome {
    Text(String),
    SendContactCard {
        user_id: String,
        phone: String,
        message: String,
    },
}

fn id_text(msg: impl Into<String>) -> IdOutcome {
    IdOutcome::Text(msg.into())
}

/// Nhánh `id box` — port `commandPlan({mode: "box"})`.
pub fn plan_id_box(is_group: bool, thread_id: &str, group_name: &str) -> IdOutcome {
    if !is_group {
        return id_text("Lệnh này chỉ sử dụng trong nhóm.");
    }
    let name = if group_name.is_empty() {
        "Nhóm hiện tại"
    } else {
        group_name
    };
    id_text(format!(
        "🆔 THÔNG TIN NHÓM\nTên: {}\nID nhóm: {}",
        name, thread_id
    ))
}

/// Nhánh mentions — port `commandPlan({mode: "mentions"})`.
/// Trả `Some` khi có mention hợp lệ, `None` để chạy tiếp nhánh mặc định.
pub fn plan_id_mentions(mentions: &[Mention]) -> Option<IdOutcome> {
    let rows: Vec<String> = mentions
        .iter()
        .filter(|m| !m.uid.is_empty())
        .map(|m| {
            if m.name.is_empty() {
                format!("👤 {}", m.uid)
            } else {
                format!("👤 {} — {}", m.name, m.uid)
            }
        })
        .collect();
    if rows.is_empty() {
        None
    } else {
        let mut lines = vec!["🆔 DANH SÁCH ID".to_string()];
        lines.extend(rows);
        Some(id_text(lines.join("\n")))
    }
}

/// Nhánh mặc định — port `commandPlan({mode: "default"})`.
/// Không có args → text thông tin tài khoản; có args → tra cứu SĐT.
pub enum IdDefaultPlan {
    Text(String),
    LookupPhone(String),
}

pub fn plan_id_default(args: &[String], sender_id: &str, sender_name: &str) -> IdDefaultPlan {
    if args.is_empty() {
        let name = if sender_name.is_empty() {
            "Người dùng"
        } else {
            sender_name
        };
        let id = if sender_id.is_empty() {
            "Không xác định"
        } else {
            sender_id
        };
        return IdDefaultPlan::Text(format!(
            "🆔 THÔNG TIN TÀI KHOẢN\nTên: {}\nID: {}",
            name, id
        ));
    }
    IdDefaultPlan::LookupPhone(args[0].clone())
}

/// Nhánh kết quả tra SĐT — port `commandPlan({mode: "phone_result"})`.
pub fn plan_id_phone_result(phone: &str, user_id: Option<&str>) -> IdOutcome {
    match user_id {
        None | Some("") => id_text(format!(
            "Không tìm thấy người dùng với số điện thoại \"{}\".",
            phone
        )),
        Some(uid) => IdOutcome::SendContactCard {
            user_id: uid.to_string(),
            phone: phone.to_string(),
            message: format!("Đã tìm thấy người dùng\nSĐT: {}\nID: {}", phone, uid),
        },
    }
}

/// Chạy lệnh `id`. `sender_name` là tên hiển thị của người gửi (router lấy
/// từ event `dName`/`senderName`); `mentions` là danh sách tag trong tin nhắn.
pub async fn run_id(ctx: &CmdCtx<'_>, mentions: &[Mention], sender_name: &str) -> IdOutcome {
    // Nhánh `id box`.
    if ctx
        .args
        .first()
        .map(|a| a.to_lowercase())
        .as_deref()
        == Some("box")
    {
        if !ctx.is_group {
            return plan_id_box(false, ctx.thread_id, "");
        }
        let mut group_name = String::new();
        if let Some(bot) = ctx.bot {
            if let Ok(resp) = bot
                .get_group_info(vec![ctx.thread_id.to_string()])
                .await
            {
                group_name = extract_group_name(&resp, ctx.thread_id);
            }
        }
        return plan_id_box(true, ctx.thread_id, &group_name);
    }

    // Nhánh mentions.
    if let Some(outcome) = plan_id_mentions(mentions) {
        return outcome;
    }

    // Nhánh mặc định / tra SĐT.
    match plan_id_default(&ctx.args, ctx.uid_from, sender_name) {
        IdDefaultPlan::Text(msg) => id_text(msg),
        IdDefaultPlan::LookupPhone(phone) => {
            let Some(bot) = ctx.bot else {
                return id_text("Có lỗi xảy ra khi tìm kiếm số điện thoại.");
            };
            match bot.find_user(&phone).await {
                Ok(raw) => {
                    let uid = extract_uid_from_find_user(&raw);
                    plan_id_phone_result(&phone, uid.as_deref())
                }
                Err(_) => id_text("Có lỗi xảy ra khi tìm kiếm số điện thoại."),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// menu — port plugins/commands/menu.js
// ---------------------------------------------------------------------------

/// Thứ tự ưu tiên hiển thị nhóm menu — y hệt `menuOrder` trong
/// `core/canvas/menu.js` (renderer mới): info, public, music, game, tools,
/// test, anti, manager, admin, bot/mybot, hidden.
pub const MENU_PRIORITY: &[&str] = &[
    "info", "public", "music", "game", "tools", "test", "anti", "manager", "admin", "bot",
    "mybot", "hidden",
];

/// Chuẩn hóa slug nhóm menu — port `resolveFolderIconSlug` trong
/// `core/canvas/menu.js`: `utility` → `public`, `group` → `manager`,
/// `bot` → `mybot`, `special` → `hidden`.
pub fn resolve_menu_slug(slug_or_name: &str) -> String {
    let key = slug_or_name.trim().to_lowercase();
    match key.as_str() {
        "utility" => "public".to_string(),
        "group" => "manager".to_string(),
        "bot" => "mybot".to_string(),
        "special" => "hidden".to_string(),
        _ => key,
    }
}

/// Bảng 11 nhóm menu — port `MENU_GROUPS` trong `core/runtime/folderMenu.js`
/// (thiết kế menu mới: lưới thẻ danh mục trên nền ảnh Aurora, header
/// JOHNTRAN-RS + "DANH SÁCH TÍNH NĂNG" + đồng hồ, footer avatar người gọi).
/// Mỗi mục: (tên hiển thị, slug, icon, mô tả).
pub const MENU_GROUPS: &[(&str, &str, &str, &str)] = &[
    ("Info", "info", "💡", "Thông tin tài khoản & hướng dẫn"),
    ("Utility", "public", "🌐", "Tiện ích dùng chung cho mọi người"),
    ("Music", "music", "🎵", "Tìm kiếm và nghe nhạc"),
    ("Game", "game", "🎮", "Game và hoạt động giải trí"),
    ("Tools", "tools", "🧰", "Công cụ tự động và xử lý tác vụ"),
    ("Anti", "anti", "🛡️", "Bảo vệ nhóm và chống spam"),
    ("Group", "manager", "👥", "Quản lý thành viên và tin nhắn"),
    ("Admin", "admin", "👑", "Lệnh dành cho quản trị viên"),
    ("Bot", "bot", "🤖", "Theo dõi và điều khiển hoạt động bot"),
    ("Special", "hidden", "🔒", "Các lệnh đặc biệt, không hiển thị công khai"),
    ("Test", "test", "🧪", "Các lệnh đang thử nghiệm"),
];

/// Meta hiển thị của một nhóm menu theo slug — tra `MENU_GROUPS`.
/// Trả `(tên, icon, mô tả)`; slug lạ → `None` (router tự đặt tên).
pub fn menu_group_meta(slug: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let key = resolve_menu_slug(slug);
    MENU_GROUPS
        .iter()
        .find(|(_, s, _, _)| *s == key || resolve_menu_slug(s) == key)
        .map(|(name, _, icon, desc)| (*name, *icon, *desc))
}

/// Phụ đề của thẻ danh mục theo slug — port `MAIN_MENU_SUBTITLES` trong
/// `core/canvas/menu.js` (renderer dùng khi vẽ từng thẻ).
pub fn menu_subtitle(slug: &str) -> &'static str {
    match resolve_menu_slug(slug).as_str() {
        "info" => "Thông tin tài khoản",
        "public" => "Tiện ích dùng chung",
        "music" => "Nghe nhạc trực tuyến",
        "game" => "Trò chơi giải trí",
        "tools" => "Tự động hóa tác vụ",
        "test" => "Lệnh thử nghiệm",
        "anti" => "Bảo vệ nhóm",
        "manager" => "Quản lý thành viên",
        "admin" => "Quản trị bot",
        "mybot" => "Theo dõi bot",
        "hidden" => "Lệnh đặc biệt",
        _ => "Chức năng khả dụng",
    }
}

/// Một nhóm lệnh trong menu (router gom từ registry lệnh; xem
/// `core/runtime/folderMenu.js` — `collectMenuGroups`).
#[derive(Debug, Clone)]
pub struct MenuGroup {
    pub name: String,
    /// VD: `"12 lệnh"` — JS dùng `${group.count} lệnh`.
    pub usage: String,
    /// Mô tả nhóm (VD: `"Công cụ hỗ trợ"`).
    pub category: String,
    pub slug: String,
}

/// Sắp xếp nhóm menu theo `MENU_PRIORITY` (chuẩn hóa slug trước như
/// renderer JS làm); slug lạ xếp cuối, giữ thứ tự cũ.
pub fn sort_menu_groups(groups: &mut [MenuGroup]) {
    groups.sort_by_key(|g| {
        let key = resolve_menu_slug(&g.slug);
        MENU_PRIORITY
            .iter()
            .position(|s| *s == key)
            .unwrap_or(MENU_PRIORITY.len())
    });
}

/// Nhóm thư mục cũ (`collectFolders`: "Tiện ích", "Hệ thống", ...) thuộc
/// về lệnh `/folder`, không dùng cho `/menu` nữa — menu mới dùng
/// `MENU_GROUPS`/`menu_group_meta` ở trên. Không giữ hàm map cũ ở đây để
/// tránh nhầm slug (`tienich`, `hethong`, ...) với slug menu mới.

/// Vai trò người gọi để chọn câu chào — port `getRequesterRole` trong
/// `src/domain/users/requesterGreeting.js` (owner = admin đầu tiên).
pub fn requester_role(uid: &str, config: &config::Config) -> &'static str {
    if config
        .admin_bot
        .first()
        .map(|a| a.as_str())
        .is_some_and(|a| a == uid)
    {
        "owner"
    } else if config.admin_bot.iter().any(|a| a == uid) {
        "admin"
    } else if config.support_bot.iter().any(|s| s == uid) {
        "support"
    } else {
        "user"
    }
}

/// Câu chào theo vai trò — y hệt `getRequesterGreeting` của JS.
pub fn requester_greeting(role: &str) -> &'static str {
    match role {
        "owner" => "🤖 Chào chủ nhân!",
        "admin" => "🛡️ Chào quản trị viên!",
        "support" => "✨ Chào trợ lý!",
        _ => "🤖 Chào bạn!",
    }
}

/// Câu gợi ý theo vai trò — y hệt `getRequesterPrompt` của JS.
pub fn requester_prompt(role: &str) -> &'static str {
    match role {
        "owner" => "👉 Rất vui được đồng hành, chủ nhân muốn khám phá tính năng nào? 🚀",
        "admin" => "👉 Mời quản trị viên chọn chức năng cần quản lý.",
        "support" => "👉 Bạn cần hỗ trợ tính năng nào? ✨",
        _ => "👉 Bạn muốn khám phá tính năng nào? 🚀",
    }
}

/// Caption gửi kèm ảnh menu — y hệt JS: `@Tên\n<câu chào>\n<câu gợi ý>`.
pub fn menu_caption(requester_name: &str, role: &str) -> String {
    format!(
        "@{}\n{}\n{}",
        requester_name,
        requester_greeting(role),
        requester_prompt(role)
    )
}

/// Nhét mẫu menu của nhóm vào spec menu — worker canvas (`render.rs`,
/// `render_menu_grid`) đọc field `"menuStyle"` (1–6, mặc định 1) để chọn
/// một trong sáu mẫu vẽ. Số ngoài khoảng → clamp về 1 (Aurora hiện tại).
/// `run_menu` gọi hàm này sau `menu_spec` để chữ ký `menu_spec` (đã chốt
/// trên main) không đổi.
pub fn with_menu_style(mut spec: Value, menu_style: u8) -> Value {
    spec["menuStyle"] = json!(canvas::style_picker::clamp_menu_style(menu_style));
    spec
}

/// Spec JSON cho renderer menu — đúng shape JS đưa cho
/// `renderCanvas("menu", {...})` trong `menu.js` và đúng shape
/// `renderMenuGrid` trong `core/canvas/menu.js` (thiết kế mới) đọc:
/// `requesterName`, `requesterAvatarUrl`, `requesterAvatarPath`,
/// `botVersion`, `prefix`, `totalCommands`, `commands: [{name, usage,
/// category, slug}]` — `usage` là `"N lệnh"` (renderer `parseInt` lấy
/// số), `category` là mô tả nhóm (renderer dùng làm phụ đề khi không có
/// trong `MAIN_MENU_SUBTITLES`). `requesterAvatarPath` là đường dẫn file
/// local đã tải qua `canvas::avatar_cache` (renderer chỉ đọc file local,
/// URL trong `requesterAvatarUrl` chỉ để debug — lệch 1.4: trước đây
/// spec chỉ có URL nên avatar luôn monogram).
pub fn menu_spec(
    requester_name: &str,
    requester_avatar_url: &str,
    requester_avatar_path: &str,
    bot_version: &str,
    prefix: &str,
    groups: &[MenuGroup],
    total_commands: usize,
) -> Value {
    let commands: Vec<Value> = groups
        .iter()
        .map(|g| {
            json!({
                "name": g.name,
                "usage": g.usage,
                "category": g.category,
                "slug": g.slug,
            })
        })
        .collect();
    let avatar_path = if !requester_avatar_url.is_empty()
        && !requester_avatar_url.starts_with("http://")
        && !requester_avatar_url.starts_with("https://")
    {
        requester_avatar_url
    } else {
        ""
    };
    json!({
        "type": "menu",
        "theme": "Aurora Cyber",
        "requesterName": requester_name,
        "requesterAvatarUrl": requester_avatar_url,
        "requesterAvatarPath": if !requester_avatar_path.is_empty() {
            requester_avatar_path
        } else {
            avatar_path
        },
        "botVersion": bot_version,
        "prefix": prefix,
        "page": 1,
        "totalPages": 1,
        "commands": commands,
        "totalCommands": total_commands,
    })
}

/// Chạy lệnh `menu`. `groups = None` khi registry lệnh chưa khởi tạo xong
/// (JS: `global.client.commands` không phải Map → text chờ).
/// Caption đi kèm ảnh; mention `@tên` JS gắn trong tin nhắn — `CmdReply`
/// không mang mention nên router tự gắn mention khi gửi (pos 0,
/// len = tên + 1) nếu cần.
pub async fn run_menu(
    ctx: &CmdCtx<'_>,
    groups: Option<&[MenuGroup]>,
    total_commands: usize,
    requester_name: &str,
    requester_avatar_url: &str,
    requester_avatar_path: &str,
) -> CmdReply {
    let Some(groups) = groups else {
        return CmdReply::Text(
            "📂 Danh mục đang được khởi tạo, vui lòng thử lại.\n💡 gõ next / prev để chuyển trang."
                .to_string(),
        );
    };
    let role = requester_role(ctx.uid_from, ctx.config);
    let caption = menu_caption(requester_name, role);
    let mut spec = menu_spec(
        requester_name,
        requester_avatar_url,
        requester_avatar_path,
        "1.0.0",
        &ctx.config.prefix,
        groups,
        total_commands,
    );
    // /style: menu vẽ theo mẫu nhóm đã chọn (mặc định 1 = Aurora hiện tại
    // khi nhóm chưa chọn gì); worker canvas đọc `spec["menuStyle"]`.
    let style = crate::stylecmd::read_group_style(
        &crate::stylecmd::style_dir(),
        ctx.thread_id,
    );
    spec = with_menu_style(spec, style.menu_style);
    match render_png_temp("menu", ctx.thread_id, spec).await {
        Ok(path) => CmdReply::Attachment {
            text: caption,
            file: path,
        },
        Err(e) => CmdReply::Text(format!(
            "⚠️ Không thể tạo menu dạng Card. Vui lòng thử lại. ({})",
            e
        )),
    }
}

// ---------------------------------------------------------------------------
// stats — port plugins/commands/stats.js (buildText + spec + run)
// ---------------------------------------------------------------------------

/// Một mốc độ trễ P50/P95/TB — các trường của JS đều là số ms.
#[derive(Debug, Clone, Default)]
pub struct LatencyStat {
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub avg_ms: f64,
    pub last_ms: Option<f64>,
    pub count: Option<u64>,
}

/// Độ trễ theo từng lệnh (P95 + TB) — các mảng `slow*` của JS.
#[derive(Debug, Clone, Default)]
pub struct CmdLatency {
    pub command: String,
    pub p95_ms: f64,
    pub avg_ms: f64,
}

/// Một cache trong bảng thống kê — `hit_rate` giữ nguyên chuỗi như JS in.
#[derive(Debug, Clone, Default)]
pub struct CacheStat {
    pub name: String,
    pub size: u64,
    pub max: u64,
    pub hit_rate: String,
}

/// Số liệu ngày của bot — port `createEmptyStats`/`getDayStats` của JS.
#[derive(Debug, Clone, Default)]
pub struct DayStats {
    pub day: String,
    pub commands: u64,
    pub errors: u64,
    pub music_search: u64,
    pub music_download: u64,
    pub ai_requests: u64,
    pub tts_requests: u64,
}

#[derive(Debug, Clone, Default)]
pub struct EventLoopStat {
    pub p95_ms: f64,
    pub p99_ms: f64,
}

/// Toàn bộ dữ liệu lệnh `stats` cần. Router điền từ `Metrics` dùng chung
/// (`commands::metrics::build_stats_snapshot(shared_metrics())` — xem
/// TÍCH HỢP trong `metrics.rs`); snapshot `Default` chỉ còn dùng cho test
/// (cho ra đúng các dòng "Chưa có dữ liệu" như JS khi chưa có mẫu).
#[derive(Debug, Clone, Default)]
pub struct StatsSnapshot {
    pub daily: DayStats,
    pub caches: Vec<CacheStat>,
    pub top_commands: Vec<(String, u64)>,
    pub latency: Option<LatencyStat>,
    pub slow_commands: Vec<CmdLatency>,
    pub slow_handlers: Vec<CmdLatency>,
    pub first_response: Option<LatencyStat>,
    pub first_response_start: Option<LatencyStat>,
    pub message_delivery_age: Option<LatencyStat>,
    pub listener_stages: Vec<CmdLatency>,
    pub api_calls: Vec<CmdLatency>,
    pub first_response_start_by_command: Vec<CmdLatency>,
    pub first_response_by_command: Vec<CmdLatency>,
    /// Thời gian nhận tin → gửi xong kết quả cuối (không tính ACK trung gian).
    pub final_response_by_command: Vec<CmdLatency>,
    pub sdk_phases: Vec<CmdLatency>,
    pub event_loop: Option<EventLoopStat>,
    pub uptime_minutes: u64,
}

fn latency_lines(items: &[CmdLatency], empty_text: &str) -> Vec<String> {
    if items.is_empty() {
        return vec![empty_text.to_string()];
    }
    items
        .iter()
        .map(|v| {
            format!(
                "{}: P95 {} ms · TB {} ms",
                v.command,
                fmt_num(v.p95_ms),
                fmt_num(v.avg_ms)
            )
        })
        .collect()
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{:.1}", v)
    }
}

fn fmt_latency_full(s: &LatencyStat) -> String {
    let base = format!(
        "P50: {} ms · P95: {} ms · TB: {} ms",
        fmt_num(s.p50_ms),
        fmt_num(s.p95_ms),
        fmt_num(s.avg_ms)
    );
    match s.count {
        Some(c) => format!("{} ({} mẫu)", base, c),
        None => base,
    }
}

/// Text fallback của `stats` — port y hệt `buildText` trong `stats.js`.
/// Đây cũng là nội dung trả về khi vẽ Canvas lỗi (nhánh `catch` của JS).
pub fn build_stats_text(s: &StatsSnapshot) -> String {
    let daily = &s.daily;
    let top_lines: Vec<String> = if s.top_commands.is_empty() {
        vec!["Chưa có dữ liệu".to_string()]
    } else {
        s.top_commands
            .iter()
            .enumerate()
            .map(|(i, (name, count))| format!("{}. {}: {} lần", i + 1, name, count))
            .collect()
    };
    let cache_lines: Vec<String> = s
        .caches
        .iter()
        .map(|c| format!("{}: {}/{} (hit {})", c.name, c.size, c.max, c.hit_rate))
        .collect();
    let latency_line = match &s.latency {
        Some(l) => format!(
            "P50: {} ms  •  P95: {} ms  •  Gần nhất: {} ms",
            fmt_num(l.p50_ms),
            fmt_num(l.p95_ms),
            fmt_num(l.last_ms.unwrap_or(0.0))
        ),
        None => "Chưa có dữ liệu".to_string(),
    };
    let first_response_line = match &s.first_response {
        Some(f) => fmt_latency_full(f),
        None => "Chưa có mẫu phản hồi đầu tiên".to_string(),
    };
    let first_response_start_line = match &s.first_response_start {
        Some(f) => fmt_latency_full(f),
        None => "Chưa có mẫu bắt đầu gửi".to_string(),
    };
    let message_delivery_age_line = match &s.message_delivery_age {
        Some(f) => fmt_latency_full(f),
        None => "Chưa có mẫu độ trễ nhận tin".to_string(),
    };
    let event_loop_line = match &s.event_loop {
        Some(e) => format!(
            "P95: {} ms · P99: {} ms",
            fmt_num(e.p95_ms),
            fmt_num(e.p99_ms)
        ),
        None => "Chưa có mẫu event-loop".to_string(),
    };
    let mut lines: Vec<String> = vec![
        "📊 THỐNG KÊ HOẠT ĐỘNG".to_string(),
        format!("Ngày: {}", daily.day),
        String::new(),
        format!("Lệnh: {}  •  Lỗi: {}", daily.commands, daily.errors),
        format!(
            "Nhạc: {} tìm kiếm / {} tải",
            daily.music_search, daily.music_download
        ),
        format!("AI: {}  •  TTS: {}", daily.ai_requests, daily.tts_requests),
        String::new(),
        "🏆 TOP LỆNH".to_string(),
    ];
    lines.extend(top_lines);
    lines.push(String::new());
    lines.push("⚡ ĐỘ TRỄ LỆNH".to_string());
    lines.push(latency_line);
    lines.push("⚡ NHẬN TIN → BẮT ĐẦU GỬI".to_string());
    lines.push(first_response_start_line);
    lines.push("🚀 NHẬN TIN → GỬI XONG".to_string());
    lines.push(first_response_line);
    lines.push("📨 ĐỘ TRỄ TIN ZALO TRƯỚC KHI TỚI BOT".to_string());
    lines.push(message_delivery_age_line);
    lines.push("🧭 CÁC CHẶNG LISTENER".to_string());
    lines.extend(latency_lines(&s.listener_stages, "Chưa đủ dữ liệu"));
    lines.push("📡 THỜI GIAN API ZALO".to_string());
    lines.extend(latency_lines(&s.api_calls, "Chưa đủ dữ liệu"));
    lines.push("🚦 LỆNH → BẮT ĐẦU GỬI (P95)".to_string());
    lines.extend(latency_lines(
        &s.first_response_start_by_command,
        "Chưa đủ mẫu",
    ));
    lines.push("📨 PHẢN HỒI ĐẦU TIÊN (ACK HOẶC KẾT QUẢ) (P95)".to_string());
    lines.extend(latency_lines(&s.first_response_by_command, "Chưa đủ mẫu"));
    lines.push("✅ KẾT QUẢ CUỐI ĐÃ GỬI XONG (P95)".to_string());
    lines.extend(latency_lines(&s.final_response_by_command, "Chưa đủ mẫu"));
    lines.push("🔬 CÁC GIAI ĐOẠN SDK ZALO (P95)".to_string());
    lines.extend(latency_lines(&s.sdk_phases, "Chưa đủ mẫu"));
    lines.push("🧠 EVENT LOOP".to_string());
    lines.push(event_loop_line);
    lines.push(String::new());
    lines.push("🐢 LỆNH CHẬM (TOÀN BỘ ĐƯỜNG XỬ LÝ)".to_string());
    lines.extend(latency_lines(&s.slow_commands, "Chưa đủ dữ liệu"));
    lines.push("⚙️ HANDLER CHẬM (CHỈ PHẦN COMMAND.RUN)".to_string());
    lines.extend(latency_lines(&s.slow_handlers, "Chưa đủ dữ liệu"));
    lines.push(String::new());
    lines.push("🧠 CACHE".to_string());
    lines.extend(cache_lines);
    lines.push(String::new());
    lines.push(format!("JOHNTRAN • uptime {} phút", s.uptime_minutes));
    lines.join("\n")
}

fn cmd_latency_json(items: &[CmdLatency]) -> Vec<Value> {
    items
        .iter()
        .map(|v| {
            json!({
                "command": v.command,
                "p95Ms": v.p95_ms,
                "avgMs": v.avg_ms,
            })
        })
        .collect()
}

fn latency_json(l: &Option<LatencyStat>) -> Value {
    match l {
        Some(v) => json!({
            "p50Ms": v.p50_ms,
            "p95Ms": v.p95_ms,
            "avgMs": v.avg_ms,
            "lastMs": v.last_ms,
            "count": v.count,
        }),
        None => json!({}),
    }
}

/// Spec JSON cho renderer stats — đúng shape JS đưa cho
/// `renderCanvas("stats", {...})`. Renderer Rust `"stats"` đã có
/// (`render_stats` trong `canvas::render::dispatch`).
pub fn stats_spec(s: &StatsSnapshot) -> Value {
    json!({
        "type": "stats",
        "theme": "Aurora Cyber",
        "daily": {
            "day": s.daily.day,
            "commands": s.daily.commands,
            "errors": s.daily.errors,
            "musicSearch": s.daily.music_search,
            "musicDownload": s.daily.music_download,
            "aiRequests": s.daily.ai_requests,
            "ttsRequests": s.daily.tts_requests,
        },
        "latency": latency_json(&s.latency),
        "firstResponse": latency_json(&s.first_response),
        "firstResponseStart": latency_json(&s.first_response_start),
        "messageDeliveryAge": latency_json(&s.message_delivery_age),
        "firstResponseStartByCommand": cmd_latency_json(&s.first_response_start_by_command),
        "firstResponseByCommand": cmd_latency_json(&s.first_response_by_command),
        "finalResponseByCommand": cmd_latency_json(&s.final_response_by_command),
        "sdkPhases": cmd_latency_json(&s.sdk_phases),
        "listenerStages": cmd_latency_json(&s.listener_stages),
        "apiCalls": cmd_latency_json(&s.api_calls),
        "eventLoop": match &s.event_loop {
            Some(e) => json!({"p95Ms": e.p95_ms, "p99Ms": e.p99_ms}),
            None => Value::Null,
        },
        "topCommands": s.top_commands.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "slowCommands": cmd_latency_json(&s.slow_commands),
        "slowHandlers": cmd_latency_json(&s.slow_handlers),
        "caches": s.caches.iter().map(|c| json!({
            "name": c.name, "size": c.size, "max": c.max, "hitRate": c.hit_rate,
        })).collect::<Vec<_>>(),
        "uptime": format!("{} phút", s.uptime_minutes),
    })
}

/// Chạy lệnh `stats`: vẽ thẻ Canvas, lỗi thì trả text fallback (nhánh
/// `catch` của JS).
pub async fn run_stats(ctx: &CmdCtx<'_>, snapshot: &StatsSnapshot) -> CmdReply {
    let spec = stats_spec(snapshot);
    match render_png_temp("stats", ctx.thread_id, spec).await {
        Ok(path) => CmdReply::Attachment {
            text: String::new(),
            file: path,
        },
        Err(_) => CmdReply::Text(build_stats_text(snapshot)),
    }
}

// ---------------------------------------------------------------------------
// topchat — port plugins/commands/topchat.js + core/topchat/stats.js
// ---------------------------------------------------------------------------

/// Một thành viên trong bảng đếm topchat — đúng shape `counts[uid]` của JS
/// (`{count, name, avatar}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TopchatMember {
    pub uid: String,
    pub name: String,
    pub avatar: String,
    pub count: u64,
}

/// Bảng đếm tin nhắn theo ngày của nhóm: `uid -> TopchatMember`.
/// (Nguồn đếm là pipeline event realtime trong listen.rs + flush gộp
/// 2.5s vào `ThreadData`, CỘNG backfill lịch sử qua `old_messages`
/// — listen.rs gộp tin nhóm trong ngày từ 00:00 vào cùng bảng đếm
/// qua `metrics::TopchatPending::note_history`.)
pub type TopchatCounts = HashMap<String, TopchatMember>;

/// Chẩn đoán realtime của bộ đếm — port `getRuntimeDiagnostics` mà JS
/// truyền vào `emptyRankingMessage`.
#[derive(Debug, Clone, Default)]
pub struct TopchatDiagnostics {
    pub received: u64,
    pub counted: u64,
    pub rejected: u64,
    pub duplicates: u64,
    pub events: u64,
    pub groups: u64,
    pub self_count: u64,
    pub other: u64,
    pub last_type: String,
    pub last_message_type: String,
}

/// Trạng thái quét lịch sử của nhóm — đọc từ `ThreadData`
/// (`topchatHistoryDate` / `topchatHistoryComplete` /
/// `topchatHistoryVersion` / `topchatHistoryReason`, do pipeline
/// backfill `old_messages` trong listen.rs ghi qua
/// `metrics::apply_history_mark`, port `markHistoryCoverage` của JS).
/// Router KHÔNG truyền `default()` nữa: `metrics::build_topchat_state`
/// dựng struct này từ đúng các field đã persist, nên nhãn
/// "ĐÃ QUÉT LỊCH SỬ TỪ 00:00" tới được khi đồng bộ xong.
#[derive(Debug, Clone, Default)]
pub struct TopchatHistory {
    pub date: String,
    pub complete: bool,
    pub version: u32,
    pub reason: String,
}

/// Toàn bộ đầu vào lệnh `topchat` mà router phải cung cấp.
#[derive(Debug, Clone, Default)]
pub struct TopchatState {
    pub counts: TopchatCounts,
    /// Ngày của bảng đếm (`topchatDate` của JS). Khác ngày hôm nay → đếm rỗng.
    pub counts_date: String,
    pub history: TopchatHistory,
    pub diagnostics: TopchatDiagnostics,
}

/// Xếp hạng top N — port `buildRanking` trong `core/topchat/stats.js`:
/// số tin giảm dần, hòa thì tên tăng dần.
pub fn build_ranking(counts: &TopchatCounts, limit: usize) -> Vec<TopchatMember> {
    let mut items: Vec<TopchatMember> = counts
        .values()
        .filter(|m| m.count > 0)
        .map(|m| TopchatMember {
            uid: m.uid.clone(),
            name: if m.name.is_empty() {
                "Thành viên".to_string()
            } else {
                m.name.clone()
            },
            avatar: m.avatar.clone(),
            count: m.count,
        })
        .collect();
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    items.truncate(limit);
    items
}

/// Đọc bảng đếm của hôm nay — port `readDailyCounts` của JS: khác ngày
/// thì trả bảng rỗng.
pub fn read_daily_counts<'a>(
    state: &'a TopchatState,
    today: &str,
) -> (String, &'a TopchatCounts) {
    if state.counts_date != today {
        (today.to_string(), &EMPTY_COUNTS)
    } else {
        (today.to_string(), &state.counts)
    }
}

static EMPTY_COUNTS: LazyLock<TopchatCounts> = LazyLock::new(HashMap::new);

/// Nhãn trạng thái quét lịch sử — port đúng 3 nhánh của JS.
pub fn topchat_history_label(history: &TopchatHistory, today: &str) -> &'static str {
    if history.date == today && history.complete {
        "ĐÃ QUÉT LỊCH SỬ TỪ 00:00"
    } else if history.date == today && !history.reason.is_empty() {
        "LỊCH SỬ CHƯA ĐẦY ĐỦ"
    } else {
        "ĐANG ĐỒNG BỘ LỊCH SỬ"
    }
}

/// Text khi chưa có bảng xếp hạng — port `emptyRankingMessage` của JS.
pub fn empty_ranking_message(
    history: &TopchatHistory,
    today: &str,
    diagnostics: &TopchatDiagnostics,
) -> String {
    let realtime = format!(
        "\n📡 Realtime: nhận {}, ghi nhận {}, bị lọc {}, trùng {} tin.",
        diagnostics.received, diagnostics.counted, diagnostics.rejected, diagnostics.duplicates
    );
    let listener_line = format!(
        "\n🎧 Listener: {} event, nhóm {}, tự gửi {}, người khác {}, type={}, msgType={}.",
        diagnostics.events,
        diagnostics.groups,
        diagnostics.self_count,
        diagnostics.other,
        if diagnostics.last_type.is_empty() {
            "none"
        } else {
            &diagnostics.last_type
        },
        if diagnostics.last_message_type.is_empty() {
            "none"
        } else {
            &diagnostics.last_message_type
        },
    );
    let history_complete_v2 = history.date == today && history.complete && history.version == 2;

    if history_complete_v2 {
        return format!(
            "📊 Đã quét đủ lịch sử nhóm. Hôm nay chưa có tin nhắn phù hợp để xếp hạng.{}{}",
            realtime, listener_line
        );
    }
    if history.date == today && history.complete {
        return format!(
            "📥 Trạng thái quét lịch sử cũ không còn được tin cậy; bot đang chờ đồng bộ lại. Tin nhắn mới vẫn được ghi nhận qua realtime.{}{}",
            realtime, listener_line
        );
    }
    match history.reason.as_str() {
        "response-timeout" | "request-error" | "empty-page" | "missing-timestamps" => {
            format!(
                "⚠️ Zalo chưa trả dữ liệu lịch sử nhóm qua WebSocket. Bot vẫn ghi nhận tin nhắn mới theo thời gian thực.{}{}",
                realtime, listener_line
            )
        }
        _ => {
            if diagnostics.received == 0 {
                format!(
                    "📥 Chưa ghi nhận event tin nhắn nhóm nào trong ngày. Hãy gửi tin nhắn thường từ một thành viên khác rồi chạy lại /topchat để kiểm tra realtime.{}{}",
                    realtime, listener_line
                )
            } else if diagnostics.counted == 0 {
                format!(
                    "📥 Bot đã nhận event nhóm nhưng chưa có tin nào đủ điều kiện xếp hạng (tin nhắn lệnh, tin bot hoặc dữ liệu không hợp lệ sẽ bị bỏ qua).{}{}",
                    realtime, listener_line
                )
            } else {
                format!(
                    "📥 Đã nhận event realtime nhưng bộ đếm chưa tạo được bảng xếp hạng. Cần kiểm tra trạng thái lưu dữ liệu nhóm.{}{}",
                    realtime, listener_line
                )
            }
        }
    }
}

/// Text fallback khi vẽ thẻ topchat lỗi — đúng nhánh `catch` của JS.
pub fn topchat_text_fallback(today: &str, total_messages: u64, ranking: &[TopchatMember]) -> String {
    let lines: Vec<String> = ranking
        .iter()
        .enumerate()
        .map(|(i, item)| format!("{}. {} — {} tin", i + 1, item.name, item.count))
        .collect();
    format!(
        "📊 TOP CHAT HÔM NAY · {}\nTổng {} tin nhắn\n{}",
        today,
        total_messages,
        lines.join("\n")
    )
}

/// Spec JSON cho renderer topchat — đúng shape JS đưa cho
/// `renderCanvas("topchat", {...})`. Renderer Rust `"topchat"` đã có
/// (`render_topchat` trong `canvas::render::dispatch`).
pub fn topchat_spec(
    title: &str,
    subtitle: &str,
    ranking: &[TopchatMember],
    total_messages: u64,
    empty_message: Option<&str>,
) -> Value {
    json!({
        "type": "topchat",
        "theme": "Aurora Cyber",
        "title": title,
        "subtitle": subtitle,
        "ranking": ranking.iter().map(|m| json!({
            "uid": m.uid,
            "name": m.name,
            "avatar": m.avatar,
            "count": m.count,
        })).collect::<Vec<_>>(),
        "totalMessages": total_messages,
        "totalMembers": ranking.len(),
        "emptyMessage": empty_message.unwrap_or(""),
    })
}

/// Chạy lệnh `topchat`. Ảnh đại diện + tên thành viên trong bảng đếm do
/// router truyền sẵn qua `state.counts[].name/avatar` (router tra cứu
/// bằng `get_user_info` như JS `hydrateRankingAvatars` rồi mới gọi hàm
/// này; thiếu tên thì `build_ranking` hiển thị "Thành viên").
pub async fn run_topchat(ctx: &CmdCtx<'_>, state: &TopchatState) -> CmdReply {
    if !ctx.is_group {
        return CmdReply::Text("Lệnh /topchat chỉ dùng được trong nhóm.".to_string());
    }
    let today = vietnam_date_key_now();
    let (_today, counts) = read_daily_counts(state, &today);
    let ranking = build_ranking(counts, 10);
    let total_messages: u64 = counts.values().map(|m| m.count).sum();
    let history_label = topchat_history_label(&state.history, &today);

    if ranking.is_empty() {
        let message = empty_ranking_message(&state.history, &today, &state.diagnostics);
        let spec = topchat_spec(
            "TOP CHAT HÔM NAY",
            &format!("{} · {} · CHƯA CÓ TIN NHẮN", history_label, today),
            &[],
            0,
            Some(&message),
        );
        return match render_png_temp("topchat", ctx.thread_id, spec).await {
            Ok(path) => CmdReply::Attachment {
                text: String::new(),
                file: path,
            },
            Err(_) => CmdReply::Text(message),
        };
    }

    let spec = topchat_spec(
        "TOP CHAT HÔM NAY",
        &format!(
            "{} · {} · {} TIN NHẮN",
            history_label, today, total_messages
        ),
        &ranking,
        total_messages,
        None,
    );
    match render_png_temp("topchat", ctx.thread_id, spec).await {
        Ok(path) => CmdReply::Attachment {
            text: String::new(),
            file: path,
        },
        Err(_) => CmdReply::Text(topchat_text_fallback(&today, total_messages, &ranking)),
    }
}

// ---------------------------------------------------------------------------
// jobs — port plugins/commands/jobs.js (formatLane + buildText + spec + run)
// ---------------------------------------------------------------------------

/// Một tác vụ đang chạy/chờ trong lane — JS: `{label, runningForMs}` hoặc
/// `{label, waitingForMs}`.
#[derive(Debug, Clone, Default)]
pub struct JobRef {
    pub label: String,
    /// Số giây đã chạy (running) hoặc đã chờ (pending).
    pub secs: f64,
}

/// Một lane trong job queue — port đúng các field JS đọc trong `formatLane`.
#[derive(Debug, Clone, Default)]
pub struct LaneStat {
    pub active: u64,
    pub pending: u64,
    pub concurrency: u64,
    pub max_pending: u64,
    pub completed: u64,
    pub failed: u64,
    pub retried: u64,
    pub rejected: u64,
    pub wait_count: u64,
    pub run_count: u64,
    pub avg_wait_ms: f64,
    pub avg_run_ms: f64,
    pub max_wait_ms: f64,
    pub oldest_pending_ms: u64,
    pub running_jobs: Vec<JobRef>,
    pub pending_jobs: Vec<JobRef>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkerPoolStat {
    pub name: String,
    pub busy: u64,
    pub workers: u64,
    pub pending: u64,
    pub max_pending: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Default)]
pub struct MediaCacheStat {
    pub local_files: u64,
    pub hit_rate: f64,
    pub uploads: u64,
    pub r2_configured: bool,
}

/// Toàn bộ dữ liệu lệnh `jobs` cần. Dựng bằng `build_jobs_snapshot` /
/// `build_jobs_snapshot_with` (xem dưới) thay vì `Default` — `Default`
/// chỉ còn dùng cho test (RAM = 0, cho ra đúng các dòng "Chưa có tác
/// vụ..." như JS khi queue trống).
#[derive(Debug, Clone, Default)]
pub struct JobsSnapshot {
    pub global: LaneStat,
    pub lanes: Vec<(String, LaneStat)>,
    pub workers: Vec<WorkerPoolStat>,
    pub caches: Vec<CacheStat>,
    pub media: MediaCacheStat,
    pub memory_rss_mb: f64,
    pub memory_heap_mb: f64,
    pub uptime_minutes: u64,
    /// Breakdown pipeline thật (TB/P95/gần nhất từng chặng) — số liệu
    /// từ `Metrics::pipeline_stats`, rỗng khi chưa có lệnh nào chạy
    /// xong (lúc đó `/jobs` in "Chưa có dữ liệu timing").
    pub pipeline: Vec<crate::metrics::PipelineStageStat>,
    /// Breakdown đầy đủ của vài lệnh gần nhất (mới nhất trước).
    pub pipeline_recent: Vec<crate::metrics::PipelineSample>,
}

impl JobsSnapshot {
    /// Gắn số liệu pipeline thật vào snapshot (router gọi sau
    /// `build_jobs_snapshot_with` — không đổi chữ ký builder cũ để
    /// các caller khác (test, đường gọi trực tiếp) không vỡ).
    pub fn with_pipeline(mut self, stats: crate::metrics::PipelineStats) -> Self {
        self.pipeline = stats.stages;
        self.pipeline_recent = stats.recent;
        self
    }
}

/// Dựng `JobsSnapshot` khi gọi trực tiếp ngoài router.
///
/// - RAM: đọc từ `/proc/self/status` (RSS + VmData; VmData không phải
///   heap allocator chính xác như V8, chỉ là số gần đúng).
/// - Router cung cấp lane `listener` bằng atomic counters từ listen.rs:
///   số handler đang giữ slot, số job đang chờ trong bounded queues và
///   số worker nhóm còn sống. Queue capacity tối đa tính từ số worker
///   nhóm hiện có × (128 command + 64 plain/game).
/// - Các counters không lưu nhãn từng job, thời gian chờ/chạy trung bình,
///   lỗi/retry theo lane; những trường đó giữ 0/empty, không suy diễn.
/// - Cache message lấy từ Metrics snapshot. Worker cache không đo hit/miss;
///   media cache chưa có số file/upload nên MediaCacheStat vẫn mặc định.
pub fn build_jobs_snapshot(uptime_minutes: u64) -> JobsSnapshot {
    build_jobs_snapshot_with(
        uptime_minutes,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        MediaCacheStat::default(),
    )
}

/// Như `build_jobs_snapshot` nhưng nhận sẵn lane/worker/cache/media thật
/// (router/listen truyền vào khi có nguồn). `global` = tổng cộng dồn
/// các lane (active/pending/completed/failed/retried/rejected/wait/run
/// count, concurrency, max_pending); lane rỗng thì `global` toàn 0.
pub fn build_jobs_snapshot_with(
    uptime_minutes: u64,
    lanes: Vec<(String, LaneStat)>,
    workers: Vec<WorkerPoolStat>,
    caches: Vec<CacheStat>,
    media: MediaCacheStat,
) -> JobsSnapshot {
    let (memory_rss_mb, memory_heap_mb) = read_process_memory_mb();
    let global = lanes.iter().fold(LaneStat::default(), |mut acc, (_, lane)| {
        acc.active += lane.active;
        acc.pending += lane.pending;
        acc.concurrency += lane.concurrency;
        acc.max_pending += lane.max_pending;
        acc.completed += lane.completed;
        acc.failed += lane.failed;
        acc.retried += lane.retried;
        acc.rejected += lane.rejected;
        acc.wait_count += lane.wait_count;
        acc.run_count += lane.run_count;
        acc
    });
    JobsSnapshot {
        global,
        lanes,
        workers,
        caches,
        media,
        memory_rss_mb,
        memory_heap_mb,
        uptime_minutes,
        // Số liệu pipeline gắn sau qua `with_pipeline` (router) —
        // builder này giữ chữ ký cũ, mặc định rỗng.
        pipeline: Vec::new(),
        pipeline_recent: Vec::new(),
    }
}

/// Một lane dạng text — port y hệt `formatLane` trong `jobs.js`.
pub fn format_lane(name: &str, lane: &LaneStat) -> String {
    // Queue lane có max_pending riêng; worker/handler lane dùng concurrency.
    // Ưu tiên capacity hàng chờ để /jobs không hiện "tối đa 0" cho queue.
    let limit = if lane.max_pending > 0 {
        lane.max_pending
    } else {
        lane.concurrency
    };
    let mut lines = vec![
        format!(
            "• {}: {} chạy / {} chờ (tối đa {})",
            name, lane.active, lane.pending, limit
        ),
        format!(
            "  Hoàn tất {} · lỗi {} · retry {} · từ chối {}",
            lane.completed, lane.failed, lane.retried, lane.rejected
        ),
    ];
    if lane.wait_count > 0 || lane.run_count > 0 {
        lines.push(format!(
            "  ⚡ Chờ TB {:.1} ms · xử lý TB {:.1} ms · max chờ {:.1} ms",
            lane.avg_wait_ms, lane.avg_run_ms, lane.max_wait_ms
        ));
    }
    for job in &lane.running_jobs {
        lines.push(format!("  ↳ Đang chạy: {} · {:.1}s", job.label, job.secs));
    }
    for job in &lane.pending_jobs {
        lines.push(format!("  ↳ Đang chờ: {} · {:.1}s", job.label, job.secs));
    }
    if lane.oldest_pending_ms > 0 {
        lines.push(format!(
            "  ⏱️ Tác vụ chờ lâu nhất: {:.1}s",
            lane.oldest_pending_ms as f64 / 1000.0
        ));
    }
    lines.join("\n")
}

/// Text fallback của `jobs` — port y hệt `buildText` trong `jobs.js`.
pub fn build_jobs_text(s: &JobsSnapshot) -> String {
    let g = &s.global;
    let mut lines: Vec<String> = vec![
        "⚡ SPEED ENGINE · TRẠNG THÁI TÁC VỤ".to_string(),
        String::new(),
        format!(
            "🌐 Tổng: {}/{} tác vụ chạy · {}/{} tác vụ chờ",
            g.active, g.concurrency, g.pending, g.max_pending
        ),
        String::new(),
        "📦 HÀNG ĐỢI".to_string(),
    ];
    if s.lanes.is_empty() {
        lines.push("• Chưa có tác vụ nào được đưa vào queue.".to_string());
    } else {
        let mut lanes: Vec<&(String, LaneStat)> = s.lanes.iter().collect();
        lanes.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, lane) in lanes {
            lines.push(format_lane(name, lane));
        }
    }
    lines.push(String::new());
    lines.push("🧵 WORKER POOL".to_string());
    if s.workers.is_empty() {
        lines.push("• Worker chưa được khởi tạo.".to_string());
    } else {
        for w in &s.workers {
            lines.push(format!(
                "• {}: {}/{} worker bận · {}/{} chờ · lỗi {}",
                w.name, w.busy, w.workers, w.pending, w.max_pending, w.failed
            ));
        }
    }
    lines.push(String::new());
    lines.push("🗃️ CACHE".to_string());
    if s.caches.is_empty() {
        lines.push("• Cache chưa có dữ liệu.".to_string());
    } else {
        for c in &s.caches {
            let hit_pct = c
                .hit_rate
                .parse::<f64>()
                .map(|h| (h * 100.0).round() as i64)
                .unwrap_or(0);
            lines.push(format!(
                "• {}: {}/{} entries · hit {}%",
                c.name, c.size, c.max, hit_pct
            ));
        }
    }
    lines.push(format!(
        "• MediaCache: {} file local · {}% hit · {} lần ghi · R2 {}",
        s.media.local_files,
        (s.media.hit_rate * 100.0).round() as i64,
        s.media.uploads,
        if s.media.r2_configured {
            "đã bật"
        } else {
            "local-only"
        }
    ));
    lines.push(String::new());
    // Breakdown pipeline thật (nhận → queue → route → handler → vẽ →
    // gửi): TB/P95/gần nhất từng chặng + vài lệnh gần nhất. Rỗng thì
    // in đúng dòng "Chưa có dữ liệu" như JS khi chưa có số liệu.
    lines.push("⏱️ PIPELINE (NHẬN → ROUTE → HANDLER → VẼ → GỬI)".to_string());
    if s.pipeline.is_empty() {
        lines.push("• Chưa có dữ liệu timing — chạy vài lệnh rồi xem lại.".to_string());
    } else {
        for st in &s.pipeline {
            let label = match st.stage {
                "recv" => "Nhận tin",
                "queue" => "Chờ queue",
                "route" => "Route",
                "handler" => "Handler",
                "render" => "Vẽ Canvas",
                "upload" => "Upload",
                "send" => "Gửi",
                "total" => "Tổng",
                other => other,
            };
            lines.push(format!(
                "• {}: TB {:.1} ms · P95 {:.1} ms · gần nhất {:.1} ms ({} mẫu)",
                label, st.avg_ms, st.p95_ms, st.last_ms, st.count
            ));
        }
        for r in &s.pipeline_recent {
            let t = &r.timing;
            lines.push(format!(
                "  ↳ /{}: nhận {} · chờ {} · route {} · handler {} · vẽ {} · gửi {} · tổng {} ms",
                r.command,
                t.recv_ms,
                t.queue_ms,
                t.route_ms,
                t.handler_ms,
                t.render_ms,
                t.send_ms,
                t.total_ms
            ));
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "🧠 RAM: {:.1} MB · Heap: {:.1} MB",
        s.memory_rss_mb, s.memory_heap_mb
    ));
    lines.push(String::new());
    lines.push(
        "Retry chỉ áp dụng cho tác vụ an toàn đã được cấu hình; bot không tự gửi lại tin nhắn Zalo để tránh gửi trùng."
            .to_string(),
    );
    lines.join("\n")
}

fn lane_json(name: &str, lane: &LaneStat) -> Value {
    json!({
        "name": name,
        "active": lane.active,
        "pending": lane.pending,
        "concurrency": lane.concurrency,
        "maxPending": lane.max_pending,
        "completed": lane.completed,
        "failed": lane.failed,
        "retried": lane.retried,
        "rejected": lane.rejected,
        "waitCount": lane.wait_count,
        "runCount": lane.run_count,
        "avgWaitMs": lane.avg_wait_ms,
        "avgRunMs": lane.avg_run_ms,
        "maxWaitMs": lane.max_wait_ms,
        "oldestPendingMs": lane.oldest_pending_ms,
        "runningJobs": lane.running_jobs.iter().map(|j| json!({"label": j.label, "runningForMs": j.secs * 1000.0})).collect::<Vec<_>>(),
        "pendingJobs": lane.pending_jobs.iter().map(|j| json!({"label": j.label, "waitingForMs": j.secs * 1000.0})).collect::<Vec<_>>(),
    })
}

/// Spec JSON cho renderer jobs — đúng shape JS đưa cho
/// `renderCanvas("jobs", {...})`. Renderer Rust `"jobs"` đã có
/// (`render_jobs` trong `canvas::render::dispatch`).
pub fn jobs_spec(s: &JobsSnapshot) -> Value {
    json!({
        "type": "jobs",
        "theme": "Aurora Cyber",
        "global": lane_json("global", &s.global),
        "lanes": s.lanes.iter().map(|(n, l)| lane_json(n, l)).collect::<Vec<_>>(),
        "workers": s.workers.iter().map(|w| json!({
            "name": w.name, "busy": w.busy, "workers": w.workers,
            "pending": w.pending, "maxPending": w.max_pending, "failed": w.failed,
        })).collect::<Vec<_>>(),
        "caches": s.caches.iter().map(|c| json!({
            "name": c.name, "size": c.size, "max": c.max, "hitRate": c.hit_rate,
        })).collect::<Vec<_>>(),
        "media": {
            "localFiles": s.media.local_files,
            "hitRate": s.media.hit_rate,
            "uploads": s.media.uploads,
            "r2Configured": s.media.r2_configured,
        },
        "memory": { "rssMb": s.memory_rss_mb, "heapMb": s.memory_heap_mb },
        "uptime": format!("{} phút", s.uptime_minutes),
        "pipeline": s.pipeline.iter().map(|st| json!({
            "stage": st.stage,
            "avgMs": st.avg_ms,
            "p95Ms": st.p95_ms,
            "lastMs": st.last_ms,
            "count": st.count,
        })).collect::<Vec<_>>(),
        "pipelineRecent": s.pipeline_recent.iter().map(|r| json!({
            "command": r.command,
            "recvMs": r.timing.recv_ms,
            "queueMs": r.timing.queue_ms,
            "routeMs": r.timing.route_ms,
            "handlerMs": r.timing.handler_ms,
            "renderMs": r.timing.render_ms,
            "uploadMs": r.timing.upload_ms,
            "sendMs": r.timing.send_ms,
            "firstTextMs": r.timing.first_text_ms,
            "totalMs": r.timing.total_ms,
        })).collect::<Vec<_>>(),
    })
}

/// Đọc RAM tiến trình hiện tại từ `/proc/self/status`: `(VmRSS, VmData)`
/// theo MB. JS dùng `process.memoryUsage()` (rss + heapUsed của V8) — Rust
/// không có heap V8 nên lấy `VmData` làm số gần nhất, đã ghi rõ ở đây.
pub fn read_process_memory_mb() -> (f64, f64) {
    let mut rss_mb = 0.0;
    let mut data_mb = 0.0;
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(v) = line.strip_prefix("VmRSS:") {
                rss_mb = v
                    .trim()
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<f64>().ok())
                    .map(|kb| kb / 1024.0)
                    .unwrap_or(0.0);
            }
            if let Some(v) = line.strip_prefix("VmData:") {
                data_mb = v
                    .trim()
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<f64>().ok())
                    .map(|kb| kb / 1024.0)
                    .unwrap_or(0.0);
            }
        }
    }
    (rss_mb, data_mb)
}

/// Chạy lệnh `jobs`: vẽ thẻ Canvas, lỗi thì trả text fallback (nhánh
/// `catch` của JS).
pub async fn run_jobs(ctx: &CmdCtx<'_>, snapshot: &JobsSnapshot) -> CmdReply {
    let spec = jobs_spec(snapshot);
    match render_png_temp("jobs", ctx.thread_id, spec).await {
        Ok(path) => CmdReply::Attachment {
            text: String::new(),
            file: path,
        },
        Err(_) => CmdReply::Text(build_jobs_text(snapshot)),
    }
}

// ---------------------------------------------------------------------------
// card — port plugins/commands/card.js (thẻ hồ sơ, layout Kenne400k)
// ---------------------------------------------------------------------------

/// Giới tính Zalo (1 = Nam, 2 = Nữ) → text — port `genderText` của JS.
pub fn gender_text(gender: Option<i64>) -> &'static str {
    match gender {
        Some(1) => "Nam",
        Some(2) => "Nữ",
        _ => "Không công khai",
    }
}

/// Ngày sinh: ưu tiên `sdob` (chuỗi có sẵn), rồi `dob` unix seconds,
/// không có → "không công khai" — port `dobText` của JS.
pub fn dob_text(dob_secs: Option<i64>, sdob: Option<&str>) -> String {
    if let Some(s) = sdob.filter(|s| !s.is_empty()) {
        return s.to_string();
    }
    match dob_secs {
        Some(secs) if secs > 0 => format_unix_date(secs),
        _ => "không công khai".to_string(),
    }
}

/// Hồ sơ người dùng đã trích từ `get_user_info` — các field JS đọc trong
/// `card.js` (`displayName`/`zaloName`, `avatar`, `dob`, `sdob`, `gender`,
/// `isFr`, `status`, `username`).
#[derive(Debug, Clone, Default)]
pub struct CardUser {
    pub uid: String,
    pub name: String,
    pub avatar_url: String,
    pub dob: Option<i64>,
    pub sdob: Option<String>,
    pub gender: Option<i64>,
    pub is_friend: bool,
    pub status: String,
    pub username: String,
}

fn parse_card_user(entry: &Value, uid: &str) -> Option<CardUser> {
    if !entry.is_object() {
        return None;
    }
    let dob = entry
        .get("dob")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let gender = entry
        .get("gender")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let name = str_field(entry, &["displayName", "zaloName", "name"]);
    if name.is_empty() && str_field(entry, &["avatar"]).is_empty() && dob.is_none() {
        return None;
    }
    Some(CardUser {
        uid: uid.to_string(),
        name: if name.is_empty() {
            "—".to_string()
        } else {
            name
        },
        avatar_url: str_field(entry, &["avatar", "avatarUrl", "photoUrl"]),
        dob,
        sdob: entry
            .get("sdob")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        gender,
        is_friend: entry.get("isFr").and_then(|v| v.as_i64()) == Some(1)
            || entry.get("isFr").and_then(|v| v.as_bool()) == Some(true),
        status: str_field(entry, &["status"]),
        username: str_field(entry, &["username", "userName"]),
    })
}

fn search_profile(value: &Value, uid: &str) -> Option<CardUser> {
    if let Some(obj) = value.as_object() {
        // Object khớp uid trực tiếp (VD: {"userId": "123", ...}).
        let entry_uid = value
            .get("userId")
            .or_else(|| value.get("uid"))
            .or_else(|| value.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if entry_uid == uid {
            if let Some(user) = parse_card_user(value, uid) {
                return Some(user);
            }
        }
        for child in obj.values() {
            if let Some(user) = search_profile(child, uid) {
                return Some(user);
            }
        }
    } else if let Some(arr) = value.as_array() {
        for child in arr {
            if let Some(user) = search_profile(child, uid) {
                return Some(user);
            }
        }
    }
    None
}

/// Trích hồ sơ từ kết quả `get_user_info` — port `pickUser` trong
/// `core/zaloProfile.js`: ưu tiên map `changed_profiles`/`unchanged_profiles`
/// theo đúng uid (kể cả key dạng `{uid}_0`), rồi tìm đệ quy.
pub fn pick_user_profile(raw: &Value, uid: &str) -> Option<CardUser> {
    for map_key in ["changed_profiles", "unchanged_profiles"] {
        if let Some(map) = raw.get(map_key) {
            if let Some(entry) = map.get(uid) {
                if let Some(user) = parse_card_user(entry, uid) {
                    return Some(user);
                }
            }
            if let Some(entry) = map.get(format!("{}_0", uid)) {
                if let Some(user) = parse_card_user(entry, uid) {
                    return Some(user);
                }
            }
        }
    }
    search_profile(raw, uid)
}

/// Chọn uid làm thẻ — đúng thứ tự JS: mention → arg số → reply → chính mình.
/// `quoted_uid` là uid của tin nhắn được reply (router trích từ event).
pub fn resolve_card_uid(
    args: &[String],
    mentions: &[Mention],
    quoted_uid: Option<&str>,
    sender_uid: &str,
) -> String {
    if let Some(m) = mentions.iter().find(|m| !m.uid.is_empty()) {
        return m.uid.clone();
    }
    if let Some(arg) = args.first() {
        if arg.len() >= 6 && arg.chars().all(|c| c.is_ascii_digit()) {
            return arg.clone();
        }
    }
    if let Some(q) = quoted_uid.filter(|q| !q.is_empty()) {
        return q.to_string();
    }
    sender_uid.to_string()
}

/// Spec JSON cho renderer thẻ hồ sơ — đúng shape JS đưa cho
/// `profileCard.render({name, avatarBuffer, rows, link})`. Renderer Rust
/// cho layout Kenne400k này CHƯA CÓ (renderer `"card"` của `canvas` là
/// thẻ vip chung, không phải layout hồ sơ) nên hiện tại `run_card` trả lỗi
/// đúng như nhánh `catch` của JS.
pub fn card_spec(user: &CardUser) -> Value {
    let rows = vec![
        vec!["» Sinh nhật".to_string(), dob_text(user.dob, user.sdob.as_deref())],
        vec!["» Giới tính".to_string(), gender_text(user.gender).to_string()],
        vec![
            "» Bạn bè".to_string(),
            if user.is_friend {
                "Có".to_string()
            } else {
                "Chưa kết bạn".to_string()
            },
        ],
        vec![
            "» Trạng thái".to_string(),
            if user.status.is_empty() {
                "Không có".to_string()
            } else {
                user.status.chars().take(22).collect()
            },
        ],
        vec!["» UID".to_string(), user.uid.clone()],
    ];
    json!({
        "type": "profile_card",
        "theme": "Aurora Cyber",
        "name": user.name,
        "avatarUrl": user.avatar_url,
        "rows": rows,
        "link": if user.username.is_empty() {
            user.uid.clone()
        } else {
            format!("@{}", user.username)
        },
    })
}

/// Chạy lệnh `card`. Ảnh đại diện thật cần tải trước rồi đưa bytes vào
/// spec — renderer Rust chưa có nên spec chỉ mang `avatarUrl` (nhánh JS
/// khi thiếu ảnh cũng vẽ fallback chữ cái đầu).
fn shared_avatar_http() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(1500))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

pub async fn run_card(
    ctx: &CmdCtx<'_>,
    mentions: &[Mention],
    quoted_uid: Option<&str>,
) -> CmdReply {
    let uid = resolve_card_uid(&ctx.args, mentions, quoted_uid, ctx.uid_from);
    let Some(bot) = ctx.bot else {
        return CmdReply::Text(format!("Không đọc được hồ sơ của {}.", uid));
    };
    let user = match bot.get_user_info(&[uid.as_str()]).await {
        Ok(raw) => pick_user_profile(&raw, &uid),
        Err(_) => None,
    };
    let Some(user) = user else {
        return CmdReply::Text(format!("Không đọc được hồ sơ của {}.", uid));
    };

    let mut spec = card_spec(&user);
    if user.avatar_url.starts_with("http://") || user.avatar_url.starts_with("https://") {
        let avt_path = std::env::temp_dir().join(format!("avt-{uid}.img"));
        let need_download = !avt_path.exists()
            || std::fs::metadata(&avt_path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map(|e| e > std::time::Duration::from_secs(15 * 60))
                .unwrap_or(true);
        if need_download {
            if let Ok(resp) = shared_avatar_http().get(&user.avatar_url).send().await {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        if !bytes.is_empty() {
                            let _ = std::fs::write(&avt_path, &bytes);
                        }
                    }
                }
            }
        }
        if avt_path.exists() {
            spec["avatarPath"] = json!(avt_path.to_string_lossy().to_string());
        }
    }
    match render_png_temp("card", ctx.thread_id, spec).await {
        Ok(path) => CmdReply::Attachment {
            text: String::new(),
            file: path,

        },
        Err(e) => CmdReply::Text(format!("Tạo thẻ thất bại: {}", e)),
    }
}

// ---------------------------------------------------------------------------
// welcome — port plugins/commands/welcome.js
// ---------------------------------------------------------------------------

/// Dọn text — port `cleanText` của JS: bỏ ký tự điều khiển, gộp khoảng trắng.
pub fn clean_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_space = true; // bỏ khoảng trắng đầu như .trim()
    for ch in value.chars() {
        if ch.is_control() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Độ dài chuỗi theo đơn vị UTF-16 — đúng `string.length` của JS, dùng
/// cho vị trí mention (Zalo tính pos theo UTF-16, khác byte của Rust).
fn utf16_len(s: &str) -> usize {
    s.chars().map(|c| c.len_utf16()).sum()
}

/// Câu chào/thông báo cá nhân kèm mention — port `makePersonalMessage`
/// của JS. Trả `(msg, mention)`; mention là `(pos, uid)` — JS gắn mention
/// `{pos, uid, len: 2}` vào tin nhắn. Nhánh test của `run_welcome` gói
/// mention này thành `CmdReply::AttachmentWithMentions` (xem
/// `welcome_test_reply`) để router gửi kèm caption; thẻ goodbye thứ hai
/// router gửi trực tiếp cũng mang mentions (xem
/// `send_welcome_test_goodbye` trong router).
pub fn make_personal_message(uid: &str, name: &str, goodbye: bool) -> (String, Option<(usize, String)>) {
    let name = clean_text(name);
    let name = if name.is_empty() { "bạn".to_string() } else { name };
    if goodbye {
        let prefix = format!("👋 Tạm biệt {}", if uid.is_empty() { name.clone() } else { "@.".to_string() });
        let msg = format!("{} Chúc bạn mọi điều tốt đẹp!", prefix);
        let mention = if uid.is_empty() {
            None
        } else {
            Some((utf16_len("👋 Tạm biệt "), uid.to_string()))
        };
        (msg, mention)
    } else {
        let prefix = format!("👋 Chào mừng {}", if uid.is_empty() { name.clone() } else { "@.".to_string() });
        let msg = format!(
            "{} đến với nhóm!\n🎉 Rất vui được gặp bạn. Chúc bạn có những phút giây vui vẻ cùng mọi người!",
            prefix
        );
        let mention = if uid.is_empty() {
            None
        } else {
            Some((utf16_len("👋 Chào mừng "), uid.to_string()))
        };
        (msg, mention)
    }
}

/// Cách dùng — đúng chuỗi `usage` JS build khi sai action.
pub fn welcome_usage(prefix: &str) -> String {
    format!(
        "{}welcome | {}welcome on|off (JOIN + OUT) | {}welcome test",
        prefix, prefix, prefix
    )
}

/// Spec JSON cho renderer welcome (trạng thái) — đúng shape JS đưa cho
/// `welcomeCanvas.renderWelcomeCard({prefix, groupName, botName, mode:
/// "status", enabled, goodbyeEnabled})`. Renderer Rust `"welcome"` đã có
/// (`render_welcome_card` trong `canvas::render::dispatch`).
pub fn welcome_status_spec(
    prefix: &str,
    group_name: &str,
    bot_name: &str,
    enabled: bool,
    goodbye_enabled: bool,
) -> Value {
    json!({
        "type": "welcome",
        "mode": "status",
        "prefix": prefix,
        "groupName": group_name,
        "botName": bot_name,
        "enabled": enabled,
        "goodbyeEnabled": goodbye_enabled,
    })
}

/// Spec JSON cho renderer welcome (thẻ chào/tạm biệt một thành viên) —
/// đúng shape JS (`mode: "welcome" | "goodbye"`, `member: {uid, name,
/// avatarUrl}`). Renderer Rust đọc thêm 2 key top-level `memberName` /
/// `memberAvatarPath` (đường dẫn file local, như `requesterAvatarPath`
/// của menu — `memberAvatarPath` rỗng thì vẽ monogram như trước).
pub fn welcome_card_spec(
    prefix: &str,
    group_name: &str,
    bot_name: &str,
    member_uid: &str,
    member_name: &str,
    member_avatar_url: &str,
    member_avatar_path: &str,
    mode: &str,
) -> Value {
    json!({
        "type": "welcome",
        "mode": mode,
        "prefix": prefix,
        "groupName": group_name,
        "botName": bot_name,
        "memberName": member_name,
        "memberAvatarPath": member_avatar_path,
        "member": {
            "uid": member_uid,
            "name": member_name,
            "avatarUrl": member_avatar_url,
        },
    })
}

async fn render_welcome_or_text(
    ctx: &CmdCtx<'_>,
    spec: &Value,
    caption: Option<String>,
) -> CmdReply {
    match render_png_temp("welcome", ctx.thread_id, spec.clone()).await {
        Ok(path) => CmdReply::Attachment {
            text: caption.unwrap_or_default(),
            file: path,
        },
        Err(e) => render_welcome_error(caption, &e),
    }
}

fn render_welcome_error(caption: Option<String>, err: &str) -> CmdReply {
    // JS: có caption (test/preview) thì gửi text caption dù vẽ lỗi;
    // không caption thì trả lỗi vẽ.
    match caption {
        Some(msg) => CmdReply::Text(msg),
        None => CmdReply::Text(format!("Không thể tạo Canvas welcome: {}", err)),
    }
}

/// Đóng gói kết quả render thẻ test của `/welcome test`: có mention thật
/// thì trả `AttachmentWithMentions` để Zalo tag tên người gọi trên
/// caption (JS gắn `{pos, uid, len: 2}` vào tin nhắn); không mention
/// (uid trống) thì trả `Attachment` thường. Trước đây nhánh test bỏ
/// mention (`let (caption, _) = ...`) nên caption chỉ còn chữ "@." trơ
/// — Zalo không tag ai.
fn welcome_test_reply(
    caption: String,
    mention: Option<(usize, String)>,
    file: PathBuf,
) -> CmdReply {
    match mention {
        Some((pos, uid)) => CmdReply::AttachmentWithMentions {
            text: caption,
            file,
            mentions: vec![zalo::SendMention {
                uid,
                pos: pos as i64,
                len: 2,
            }],
        },
        None => CmdReply::Attachment {
            text: caption,
            file,
        },
    }
}

/// Như `render_welcome_or_text` nhưng giữ mention thật của người gọi
/// cho thẻ test (xem `welcome_test_reply`). Render lỗi thì trả text
/// caption như JS (`sendPreview` gửi caption dù vẽ lỗi) — tag kèm text
/// lúc này mất vì `CmdReply::Text` không mang mention, chỉ thẻ render
/// được mới tag đúng.
async fn render_welcome_test_or_text(
    ctx: &CmdCtx<'_>,
    spec: &Value,
    caption: String,
    mention: Option<(usize, String)>,
) -> CmdReply {
    match render_png_temp("welcome", ctx.thread_id, spec.clone()).await {
        Ok(path) => welcome_test_reply(caption, mention, path),
        Err(e) => render_welcome_error(Some(caption), &e),
    }
}

/// Ghi công tắc master của JS: `/welcome on|off` bật/tắt CẢ chào mừng
/// lẫn tạm biệt — ghi đủ 3 cờ `welcome` + `event_welcome` + `event_bye`
/// (JS `plugins/commands/welcome.js`: "single master switch"). Giữ
/// `welcome` (field cũ) đồng bộ để dữ liệu cũ / code đọc field cũ
/// không lệch.
fn set_welcome_master(thread: &mut ThreadData, enabled: bool) {
    thread.welcome = Some(enabled);
    thread.event_welcome = Some(enabled);
    thread.event_bye = Some(enabled);
}

/// Đọc trạng thái hiển thị: `enabled` ưu tiên `event_welcome` rồi mới
/// `welcome` (dữ liệu cũ chỉ có `welcome`); `goodbye_enabled` ưu tiên
/// `event_bye`, chưa từng ghi thì mặc định theo `enabled` (nhóm bật
/// welcome trước bản ghi đủ 3 cờ vẫn thấy tạm biệt đang bật, khớp
/// invariant cũ "goodbyeEnabled luôn đồng bộ với enabled").
fn welcome_display_state(thread: &ThreadData) -> (bool, bool) {
    let enabled = thread
        .event_welcome
        .or(thread.welcome)
        .unwrap_or(false);
    let goodbye_enabled = thread.event_bye.unwrap_or(enabled);
    (enabled, goodbye_enabled)
}

/// Chạy lệnh `welcome` (role 2 — router kiểm tra role trước khi gọi).
/// Công tắc master ghi đủ 3 cờ (xem `set_welcome_master`); đọc trạng
/// thái qua `welcome_display_state`.
pub async fn run_welcome(ctx: &CmdCtx<'_>) -> CmdReply {
    if !ctx.is_group {
        return CmdReply::Text("Lệnh /welcome chỉ dùng trong nhóm.".to_string());
    }
    let prefix = ctx.config.prefix.clone();
    let bot_name = ctx.config.name_bot.clone();
    let mut thread: ThreadData = match ctx.thread_store.get_data(ctx.thread_id).await {
        Ok(t) => t,
        Err(_) => {
            return CmdReply::Text("Không truy cập được cấu hình nhóm.".to_string());
        }
    };

    // Tên nhóm: gọi get_group_info (timeout không có trong CmdCtx — gọi
    // trực tiếp, lỗi thì dùng fallback như JS).
    let mut group_name = String::new();
    if let Some(bot) = ctx.bot {
        if let Ok(resp) = bot
            .get_group_info(vec![ctx.thread_id.to_string()])
            .await
        {
            group_name = extract_group_name(&resp, ctx.thread_id);
        }
    }
    if group_name.is_empty() || group_name == "Nhóm hiện tại" {
        group_name = if ctx.thread_id.len() > 8 {
            format!(
                "Nhóm Zalo · {}",
                &ctx.thread_id[ctx.thread_id.len() - 8..]
            )
        } else {
            "Nhóm Zalo".to_string()
        };
    }

    let action = ctx
        .args
        .first()
        .map(|a| a.to_lowercase())
        .unwrap_or_else(|| "status".to_string());

    // Bật/tắt: /welcome on|off — ghi đủ 3 cờ master rồi gửi thẻ trạng thái.
    if action == "on" || action == "off" {
        let next_enabled = action == "on";
        set_welcome_master(&mut thread, next_enabled);
        if ctx.thread_store.set_data(ctx.thread_id, &thread).await.is_err() {
            return CmdReply::Text("Không truy cập được cấu hình nhóm.".to_string());
        }
        let spec = welcome_status_spec(&prefix, &group_name, &bot_name, next_enabled, next_enabled);
        return render_welcome_or_text(ctx, &spec, None).await;
    }

    // Tương thích cũ: /welcome out on|off.
    if action == "out" || action == "leave" || action == "goodbye" {
        let legacy = ctx
            .args
            .get(1)
            .map(|a| a.to_lowercase())
            .unwrap_or_else(|| "status".to_string());
        if legacy == "on" || legacy == "off" {
            let next_enabled = legacy == "on";
            set_welcome_master(&mut thread, next_enabled);
            if ctx.thread_store.set_data(ctx.thread_id, &thread).await.is_err() {
                return CmdReply::Text("Không truy cập được cấu hình nhóm.".to_string());
            }
        }
        let (enabled, goodbye_enabled) = welcome_display_state(&thread);
        let spec = welcome_status_spec(&prefix, &group_name, &bot_name, enabled, goodbye_enabled);
        return render_welcome_or_text(ctx, &spec, None).await;
    }

    // Xem trước: /welcome test — JS gửi 2 thẻ (welcome + goodbye). CmdReply
    // chỉ mang 1 tin nên hàm này trả thẻ welcome kèm mention thật của
    // người gọi; router gọi thêm `welcome_card_spec(..., "goodbye")` +
    // render để gửi thẻ thứ hai (cũng kèm mention — xem
    // `send_welcome_test_goodbye`).
    if action == "test" || action == "preview" || action == "xem" || action == "demo" {
        let (member_name, member_avatar) = match ctx.bot {
            Some(bot) => match bot.get_user_info(&[ctx.uid_from]).await {
                Ok(raw) => match pick_user_profile(&raw, ctx.uid_from) {
                    Some(u) => (u.name, u.avatar_url),
                    None => (ctx.uid_from.to_string(), String::new()),
                },
                Err(_) => (ctx.uid_from.to_string(), String::new()),
            },
            None => (ctx.uid_from.to_string(), String::new()),
        };
        // Avatar local cho renderer (tải qua cache, chạy blocking để
        // khỏi giữ executor — như render_png sync ngay dưới).
        let member_avatar_path = if member_avatar.is_empty() {
            String::new()
        } else {
            let url = member_avatar.clone();
            tokio::task::spawn_blocking(move || {
                canvas::avatar_cache::avatar_path_for_url(&url)
            })
            .await
            .ok()
            .flatten()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
        };
        let spec = welcome_card_spec(
            &prefix,
            &group_name,
            &bot_name,
            ctx.uid_from,
            &member_name,
            &member_avatar,
            &member_avatar_path,
            "welcome",
        );
        let (caption, mention) = make_personal_message(ctx.uid_from, &member_name, false);
        return render_welcome_test_or_text(ctx, &spec, caption, mention).await;
    }

    if action == "status" || action == "help" {
        let (enabled, goodbye_enabled) = welcome_display_state(&thread);
        let spec = welcome_status_spec(&prefix, &group_name, &bot_name, enabled, goodbye_enabled);
        return render_welcome_or_text(ctx, &spec, None).await;
    }

    CmdReply::Text(format!("Cách dùng: {}", welcome_usage(&prefix)))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_for_test() -> CmdCtx<'static> {
        // Chỉ dùng cho test các hàm thuần; các runner async cần store/bot thật
        // nên không test ở đây.
        let config = Box::leak(Box::new(config::Config::default()));
        // Store::new_json chỉ giữ đường dẫn, không chạm đĩa khi khởi tạo.
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/syscmds-test-store.json"),
        }));
        CmdCtx {
            thread_id: "123",
            is_group: true,
            uid_from: "100",
            args: vec![],
            config,
            thread_store,
            bot: None,
            started_at: std::time::Instant::now(),
            mentions: vec![],
            quoted: None,
            quoted_uid: None,
            msg_id: None,
            cli_msg_id: None,
            // Chỉ test helper: thêm field mới của CmdCtx (sender_name)
            // để literal đủ field — không đổi hành vi test nào.
            sender_name: String::new(),
            plain_game_move: false,
        }
    }

    #[test]
    fn id_box_nhom_va_rieng() {
        match plan_id_box(true, "999", "Nhóm A") {
            IdOutcome::Text(t) => {
                assert!(t.contains("Nhóm A"));
                assert!(t.contains("999"));
            }
            _ => panic!("box nhóm phải trả Text"),
        }
        match plan_id_box(false, "999", "") {
            IdOutcome::Text(t) => assert_eq!(t, "Lệnh này chỉ sử dụng trong nhóm."),
            _ => panic!("box riêng phải trả lỗi"),
        }
        // Tên nhóm trống → mặc định như JS.
        match plan_id_box(true, "999", "") {
            IdOutcome::Text(t) => assert!(t.contains("Nhóm hiện tại")),
            _ => panic!("thiếu tên nhóm phải dùng mặc định"),
        }
    }

    #[test]
    fn id_mentions_va_mac_dinh() {
        let ms = plan_id_mentions(&[
            Mention { uid: "1".into(), name: "An".into(), ..Default::default() },
            Mention { uid: "2".into(), name: "".into(), ..Default::default() },
        ]);
        let text = match ms {
            Some(IdOutcome::Text(t)) => t,
            _ => panic!("có mention phải trả text"),
        };
        assert!(text.starts_with("🆔 DANH SÁCH ID"));
        assert!(text.contains("An — 1"));
        assert!(text.contains("👤 2"));
        assert!(plan_id_mentions(&[]).is_none());

        match plan_id_default(&[], "100", "Bình") {
            IdDefaultPlan::Text(t) => {
                assert!(t.contains("Bình"));
                assert!(t.contains("100"));
            }
            _ => panic!("không args phải trả text tài khoản"),
        }
        match plan_id_default(&["0901234567".to_string()], "100", "Bình") {
            IdDefaultPlan::LookupPhone(p) => assert_eq!(p, "0901234567"),
            _ => panic!("có args phải tra SĐT"),
        }
    }

    #[test]
    fn id_phone_result() {
        match plan_id_phone_result("0901", None) {
            IdOutcome::Text(t) => assert!(t.contains("Không tìm thấy")),
            _ => panic!("không tìm thấy phải trả lỗi"),
        }
        match plan_id_phone_result("0901", Some("777")) {
            IdOutcome::SendContactCard { user_id, phone, message } => {
                assert_eq!(user_id, "777");
                assert_eq!(phone, "0901");
                assert!(message.contains("777"));
            }
            _ => panic!("tìm thấy phải trả SendContactCard"),
        }
    }

    #[test]
    fn vietnam_date_key_dung_gio_viet() {
        // 1764003600 = 2025-11-25 00:00 +07 (đã kiểm bằng `date`).
        assert_eq!(vietnam_date_key_from_unix(1764003600), "2025-11-25");
        assert_eq!(vietnam_date_key_from_unix(1764003599), "2025-11-24");
        assert_eq!(format_unix_date(946684800), "01/01/2000");
    }

    #[test]
    fn vietnam_time_hms_dung_gio_viet() {
        // Unix 0 = 07:00:00 giờ VN; 1764003600 = 2025-11-25 00:00:00 +07.
        assert_eq!(vietnam_time_hms_from_unix(0), "07:00:00");
        assert_eq!(vietnam_time_hms_from_unix(1764003600), "00:00:00");
        assert_eq!(vietnam_time_hms_from_unix(1764003600 + 3661), "01:01:01");
        // Hết ngày vẫn quay về 00:00 (không tràn sang 24:xx).
        assert_eq!(vietnam_time_hms_from_unix(1764089999), "23:59:59");
    }

    #[test]
    fn group_name_of_info_doc_ten_nhom() {
        let info = serde_json::json!({"name": "Nhóm test", "groupId": "123"});
        assert_eq!(group_name_of_info(&info), "Nhóm test");
        let info2 = serde_json::json!({"groupName": "Nhóm B"});
        assert_eq!(group_name_of_info(&info2), "Nhóm B");
        let info3 = serde_json::json!({"adminIds": ["1"]});
        assert_eq!(group_name_of_info(&info3), "");
    }

    #[test]
    fn log_snippet_gop_dong_va_cat_200_ky_tu() {
        assert_eq!(log_snippet("  /stk 1\nstk 2\t"), "/stk 1 stk 2");
        assert_eq!(log_snippet(""), "");
        let long = "a".repeat(250);
        let got = log_snippet(&long);
        assert_eq!(got.chars().count(), 201); // 200 ký tự + "…"
        assert!(got.ends_with('…'));
        // Không cắt giữa ký tự UTF-8 (emoji tính 1 char).
        let emoji = "😀".repeat(250);
        let got2 = log_snippet(&emoji);
        assert_eq!(got2.chars().count(), 201);
        assert!(got2.is_char_boundary(got2.len()));
    }

    #[test]
    fn vietnam_day_start_ms_la_00h00_gio_vn() {
        // 2025-11-25 00:00:00+07:00 = 2025-11-24 17:00:00Z
        // = 1764003600s = 1764003600000ms (đã kiểm bằng `date`).
        assert_eq!(vietnam_day_start_ms("2025-11-25"), 1_764_003_600_000);
        assert_eq!(vietnam_day_start_ms("2026-11-27"), 1_795_712_400_000);
        // Khóa sai định dạng -> 0 (không bao giờ chạm mốc ngày).
        assert_eq!(vietnam_day_start_ms(""), 0);
        assert_eq!(vietnam_day_start_ms("2025-13-40"), 0);
        assert_eq!(vietnam_day_start_ms("25/11/2025"), 0);
        // Mốc ngày phải khớp vietnam_date_key_from_unix tại đúng 00:00.
        assert_eq!(
            vietnam_date_key_from_unix(vietnam_day_start_ms("2025-11-25") / 1000),
            "2025-11-25"
        );
        assert_eq!(
            vietnam_date_key_from_unix(vietnam_day_start_ms("2025-11-25") / 1000 - 1),
            "2025-11-24"
        );
    }

    #[test]
    fn menu_spec_du_truong_js() {
        let groups = vec![MenuGroup {
            name: "Nhạc".to_string(),
            usage: "3 lệnh".to_string(),
            category: "Âm nhạc trực tuyến".to_string(),
            slug: "nhac".to_string(),
        }];
        let spec = menu_spec("JOHNTRAN", "", "", "1.0.0", "/", &groups, 3);
        assert_eq!(spec["type"], "menu");
        assert_eq!(spec["prefix"], "/");
        assert_eq!(spec["totalCommands"], 3);
        assert_eq!(spec["commands"][0]["name"], "Nhạc");
        assert_eq!(spec["commands"][0]["usage"], "3 lệnh");
        let caption = menu_caption("An", "user");
        assert!(caption.starts_with("@An\n🤖 Chào bạn!"));
        assert!(caption.contains("Bạn muốn khám phá tính năng nào?"));
    }

    #[test]
    fn with_menu_style_nhét_menu_style_vao_spec() {
        let groups: Vec<MenuGroup> = vec![];
        let spec = menu_spec("JOHNTRAN", "", "", "1.0.0", "/", &groups, 0);
        // menu_spec gốc KHÔNG có menuStyle (chữ ký đã chốt trên main).
        assert!(spec.get("menuStyle").is_none());
        // run_menu nhét qua with_menu_style: giữ nguyên các field khác.
        let spec = with_menu_style(spec, 5);
        assert_eq!(spec["menuStyle"], 5);
        assert_eq!(spec["type"], "menu");
        // Mẫu 7 đã bị loại: giá trị ngoài phạm vi quay về Aurora (1).
        let spec = with_menu_style(menu_spec("JOHNTRAN", "", "", "1.0.0", "/", &groups, 0), 7);
        assert_eq!(spec["menuStyle"], 1);
        // Số ngoài khoảng → clamp về 1 (Aurora hiện tại).
        let spec = with_menu_style(menu_spec("JOHNTRAN", "", "", "1.0.0", "/", &groups, 0), 9);
        assert_eq!(spec["menuStyle"], 1);
        let spec = with_menu_style(menu_spec("JOHNTRAN", "", "", "1.0.0", "/", &groups, 0), 0);
        assert_eq!(spec["menuStyle"], 1);
    }

    #[test]
    fn menu_nhom_moi_du_11_nhom_va_alias_slug() {
        // Bảng MENU_GROUPS port từ folderMenu.js: 11 nhóm, slug duy nhất.
        assert_eq!(MENU_GROUPS.len(), 11);
        let mut slugs: Vec<&str> = MENU_GROUPS.iter().map(|g| g.1).collect();
        slugs.sort();
        slugs.dedup();
        assert_eq!(slugs.len(), 11);
        // Alias slug như resolveFolderIconSlug của core/canvas/menu.js.
        assert_eq!(resolve_menu_slug("utility"), "public");
        assert_eq!(resolve_menu_slug("group"), "manager");
        assert_eq!(resolve_menu_slug("bot"), "mybot");
        assert_eq!(resolve_menu_slug("special"), "hidden");
        assert_eq!(resolve_menu_slug("anti"), "anti");
        // Meta + phụ đề của nhóm Anti.
        let (name, _, desc) = menu_group_meta("anti").expect("anti phải có meta");
        assert_eq!(name, "Anti");
        assert!(desc.contains("Bảo vệ nhóm"));
        assert_eq!(menu_subtitle("anti"), "Bảo vệ nhóm");
        assert_eq!(menu_subtitle("manager"), "Quản lý thành viên");
        assert_eq!(menu_subtitle("mybot"), "Theo dõi bot");
    }

    #[test]
    fn menu_sort_theo_priority() {
        let mut groups = vec![
            MenuGroup { name: "B".into(), usage: "1 lệnh".into(), category: "".into(), slug: "bot".into() },
            MenuGroup { name: "A".into(), usage: "1 lệnh".into(), category: "".into(), slug: "music".into() },
            MenuGroup { name: "C".into(), usage: "1 lệnh".into(), category: "".into(), slug: "khong-biet".into() },
        ];
        sort_menu_groups(&mut groups);
        assert_eq!(groups[0].slug, "music");
        assert_eq!(groups[1].slug, "bot");
        assert_eq!(groups[2].slug, "khong-biet");
    }

    #[test]
    fn stats_text_khi_chua_co_du_lieu() {
        let snap = StatsSnapshot {
            daily: DayStats { day: "2025-11-25".into(), ..Default::default() },
            ..Default::default()
        };
        let text = build_stats_text(&snap);
        assert!(text.starts_with("📊 THỐNG KÊ HOẠT ĐỘNG"));
        assert!(text.contains("Ngày: 2025-11-25"));
        assert!(text.contains("Chưa có dữ liệu"));
        assert!(text.contains("Chưa có mẫu phản hồi đầu tiên"));
        assert!(text.contains("JOHNTRAN • uptime 0 phút"));
    }

    #[test]
    fn stats_spec_mang_so_lieu_that_khi_snapshot_co_du_lieu() {
        // Hồi quy /stats thẻ toàn rỗng: snapshot có số liệu thật thì spec
        // JSON cho renderer (và text fallback) phải mang đúng các số đó.
        let snap = StatsSnapshot {
            daily: DayStats {
                day: "2026-11-27".into(),
                commands: 12,
                errors: 1,
                music_search: 3,
                music_download: 2,
                ai_requests: 0,
                tts_requests: 1,
            },
            top_commands: vec![("menu".to_string(), 5), ("stats".to_string(), 3)],
            latency: Some(LatencyStat {
                p50_ms: 20.0,
                p95_ms: 90.0,
                avg_ms: 30.0,
                last_ms: Some(25.0),
                count: Some(12),
            }),
            final_response_by_command: vec![CmdLatency {
                command: "scl".to_string(),
                p95_ms: 1_800.0,
                avg_ms: 1_200.0,
            }],
            uptime_minutes: 42,
            ..Default::default()
        };
        let spec = stats_spec(&snap);
        assert_eq!(spec["daily"]["commands"].as_u64(), Some(12));
        assert_eq!(spec["daily"]["errors"].as_u64(), Some(1));
        assert_eq!(spec["daily"]["musicSearch"].as_u64(), Some(3));
        assert_eq!(spec["daily"]["musicDownload"].as_u64(), Some(2));
        assert_eq!(spec["daily"]["ttsRequests"].as_u64(), Some(1));
        assert_eq!(spec["topCommands"][0][0].as_str(), Some("menu"));
        assert_eq!(spec["topCommands"][0][1].as_u64(), Some(5));
        assert_eq!(spec["latency"]["p95Ms"].as_f64(), Some(90.0));
        assert_eq!(
            spec["finalResponseByCommand"][0]["p95Ms"].as_f64(),
            Some(1_800.0)
        );
        assert_eq!(spec["uptime"].as_str(), Some("42 phút"));
        let text = build_stats_text(&snap);
        assert!(text.contains("1. menu: 5 lần"));
        assert!(text.contains("Nhạc: 3 tìm kiếm / 2 tải"));
        assert!(text.contains("KẾT QUẢ CUỐI ĐÃ GỬI XONG"));
        assert!(text.contains("scl: P95 1800 ms"));
        assert!(!text.contains("Chưa có dữ liệu"));
    }

    #[test]
    fn topchat_ranking_sap_xep() {
        let mut counts = TopchatCounts::new();
        counts.insert("1".into(), TopchatMember { uid: "1".into(), name: "B".into(), count: 5, ..Default::default() });
        counts.insert("2".into(), TopchatMember { uid: "2".into(), name: "A".into(), count: 10, ..Default::default() });
        counts.insert("3".into(), TopchatMember { uid: "3".into(), name: "C".into(), count: 0, ..Default::default() });
        let ranking = build_ranking(&counts, 10);
        assert_eq!(ranking.len(), 2);
        assert_eq!(ranking[0].uid, "2");
        assert_eq!(ranking[1].uid, "1");
    }

    #[test]
    fn jobs_text_khi_queue_trong() {
        let snap = JobsSnapshot::default();
        let text = build_jobs_text(&snap);
        assert!(text.contains("⚡ SPEED ENGINE · TRẠNG THÁI TÁC VỤ"));
        assert!(text.contains("Chưa có tác vụ nào được đưa vào queue."));
        assert!(text.contains("Worker chưa được khởi tạo."));
        assert!(text.contains("R2 local-only"));
        // Chưa có lệnh nào chạy xong → pipeline rỗng, in đúng dòng
        // "Chưa có dữ liệu" thay vì số 0 giả.
        assert!(text.contains("Chưa có dữ liệu timing"));
    }

    #[test]
    fn jobs_text_va_spec_hien_pipeline_that() {
        let stats = crate::metrics::PipelineStats {
            stages: vec![
                crate::metrics::PipelineStageStat {
                    stage: "handler",
                    avg_ms: 210.0,
                    p95_ms: 300.0,
                    last_ms: 250.0,
                    count: 2,
                },
                crate::metrics::PipelineStageStat {
                    stage: "total",
                    avg_ms: 871.0,
                    p95_ms: 1000.0,
                    last_ms: 900.0,
                    count: 2,
                },
            ],
            recent: vec![crate::metrics::PipelineSample {
                command: "menu".to_string(),
                timing: crate::metrics::PipelineTiming {
                    recv_ms: 12,
                    queue_ms: 1,
                    route_ms: 8,
                    handler_ms: 210,
                    render_ms: 180,
                    upload_ms: 0,
                    send_ms: 640,
                    first_text_ms: 0,
                    total_ms: 871,
                },
            }],
        };
        let snap = JobsSnapshot::default().with_pipeline(stats);
        let text = build_jobs_text(&snap);
        assert!(text.contains("⏱️ PIPELINE"));
        assert!(text.contains("Handler: TB 210.0 ms · P95 300.0 ms"));
        assert!(text.contains("/menu: nhận 12 · chờ 1 · route 8 · handler 210 · vẽ 180 · gửi 640 · tổng 871 ms"));
        let spec = jobs_spec(&snap);
        let pipeline = spec.get("pipeline").expect("jobs_spec phải có pipeline");
        assert_eq!(pipeline.as_array().unwrap().len(), 2);
        assert_eq!(pipeline[0].get("stage").unwrap(), "handler");
        let recent = spec.get("pipelineRecent").expect("jobs_spec phải có pipelineRecent");
        assert_eq!(recent.as_array().unwrap().len(), 1);
        assert_eq!(recent[0].get("command").unwrap(), "menu");
        assert_eq!(recent[0].get("totalMs").unwrap(), 871);
    }

    #[test]
    fn build_jobs_snapshot_ram_that_va_global_cong_lane() {
        // /proc/self/status có trên Linux (CI + máy chạy bot Linux);
        // macOS không có file này nên RSS về 0 — test chỉ assert trên Linux.
        let snap = build_jobs_snapshot(42);
        assert_eq!(snap.uptime_minutes, 42);
        assert!(snap.lanes.is_empty());
        assert!(snap.workers.is_empty());
        #[cfg(target_os = "linux")]
        assert!(snap.memory_rss_mb > 0.0, "RSS phải > 0 trên Linux");

        let lane = LaneStat {
            active: 2,
            pending: 3,
            concurrency: 5,
            max_pending: 10,
            completed: 7,
            failed: 1,
            ..Default::default()
        };
        let snap2 = build_jobs_snapshot_with(
            7,
            vec![("music".to_string(), lane)],
            vec![],
            vec![CacheStat {
                name: "message-cache".to_string(),
                size: 12,
                max: 0,
                hit_rate: String::new(),
            }],
            MediaCacheStat::default(),
        );
        assert_eq!(snap2.global.active, 2);
        assert_eq!(snap2.global.pending, 3);
        assert_eq!(snap2.global.concurrency, 5);
        assert_eq!(snap2.global.completed, 7);
        assert_eq!(snap2.global.failed, 1);
        assert_eq!(snap2.caches.len(), 1);
        assert_eq!(snap2.caches[0].name, "message-cache");
        let text = build_jobs_text(&snap2);
        // format_lane ưu tiên max_pending (10) làm "tối đa", không phải
        // concurrency (5) — xem jobs_lane_hien_dung_capacity_queue_thay_vi_concurrency.
        assert!(text.contains("music: 2 chạy / 3 chờ (tối đa 10)"));
    }

    #[test]
    fn jobs_lane_hien_dung_capacity_queue_thay_vi_concurrency() {
        let lane = LaneStat {
            pending: 4,
            concurrency: 0,
            max_pending: 192,
            ..Default::default()
        };
        assert!(format_lane("command", &lane).contains("0 chạy / 4 chờ (tối đa 192)"));

        let handler = LaneStat {
            active: 3,
            concurrency: 64,
            max_pending: 0,
            ..Default::default()
        };
        assert!(format_lane("handler-slots", &handler).contains("3 chạy / 0 chờ (tối đa 64)"));
    }

    #[test]
    fn welcome_master_ghi_du_3_co_va_doc_dung() {
        let mut thread = ThreadData::default();
        set_welcome_master(&mut thread, true);
        assert_eq!(thread.welcome, Some(true));
        assert_eq!(thread.event_welcome, Some(true));
        assert_eq!(thread.event_bye, Some(true));
        assert_eq!(welcome_display_state(&thread), (true, true));
        set_welcome_master(&mut thread, false);
        assert_eq!(welcome_display_state(&thread), (false, false));

        // Dữ liệu cũ chỉ có `welcome` (trước bản ghi đủ 3 cờ): hiển thị
        // tạm biệt theo master (không tắt goodbye oan).
        let mut old = ThreadData::default();
        old.welcome = Some(true);
        assert_eq!(welcome_display_state(&old), (true, true));
        // event_bye đã ghi false thì tôn trọng, dù welcome đang true.
        old.event_bye = Some(false);
        assert_eq!(welcome_display_state(&old), (true, false));
        // event_welcome đã ghi false thì enabled false, goodbye theo master.
        let mut old2 = ThreadData::default();
        old2.welcome = Some(true);
        old2.event_welcome = Some(false);
        assert_eq!(welcome_display_state(&old2), (false, false));
    }

    #[test]
    fn card_gender_va_dob() {
        assert_eq!(gender_text(Some(1)), "Nam");
        assert_eq!(gender_text(Some(2)), "Nữ");
        assert_eq!(gender_text(None), "Không công khai");
        assert_eq!(dob_text(None, Some("01/01/2000")), "01/01/2000");
        assert_eq!(dob_text(Some(946684800), None), "01/01/2000");
        assert_eq!(dob_text(None, None), "không công khai");
    }

    #[test]
    fn welcome_clean_va_tin_nhan() {
        assert_eq!(clean_text("  chào   \n bạn  "), "chào bạn");
        assert_eq!(welcome_usage("/"), "/welcome | /welcome on|off (JOIN + OUT) | /welcome test");
        let (msg, mention) = make_personal_message("100", "An", false);
        assert!(msg.starts_with("👋 Chào mừng @."));
        assert!(msg.contains("đến với nhóm!"));
        // pos tính theo đơn vị UTF-16 như JS: "👋 Chào mừng " = 13.
        assert_eq!(mention, Some((13, "100".to_string())));
        // Thẻ goodbye cũng tag đúng người gọi ở pos 12 ("👋 Tạm biệt ").
        let (bye_msg, bye_mention) = make_personal_message("100", "An", true);
        assert!(bye_msg.starts_with("👋 Tạm biệt @."));
        assert_eq!(bye_mention, Some((12, "100".to_string())));
        let (bye, _) = make_personal_message("", "", true);
        assert!(bye.contains("Tạm biệt bạn"));
    }

    #[test]
    fn welcome_test_reply_giu_mention_that() {
        // Thẻ test phải tag đúng người gọi ở pos 13, len 2 (như JS gắn
        // `{pos, uid, len: 2}`); không mention thì trả Attachment thường.
        let path = PathBuf::from("welcome-test.png");
        match welcome_test_reply(
            "👋 Chào mừng @. đến với nhóm!".to_string(),
            Some((13, "100".to_string())),
            path.clone(),
        ) {
            CmdReply::AttachmentWithMentions {
                text,
                file,
                mentions,
            } => {
                assert!(text.starts_with("👋 Chào mừng @."));
                assert_eq!(file, path);
                assert_eq!(mentions.len(), 1);
                assert_eq!(mentions[0].uid, "100");
                assert_eq!(mentions[0].pos, 13);
                assert_eq!(mentions[0].len, 2);
            }
            _ => panic!("thẻ test có mention phải trả AttachmentWithMentions"),
        }
        match welcome_test_reply("👋 Chào mừng bạn đến với nhóm!".to_string(), None, path.clone())
        {
            CmdReply::Attachment { text, file } => {
                assert_eq!(file, path);
                assert!(text.contains("Chào mừng bạn"));
            }
            _ => panic!("thẻ test không mention phải trả Attachment thường"),
        }
    }

    #[test]
    fn ctx_for_test_compile() {
        // Giữ test này để chắc chắn CmdCtx dựng được với field hiện tại.
        let ctx = ctx_for_test();
        assert_eq!(ctx.thread_id, "123");
        assert!(ctx.is_group);
    }
}
